mod server;

use anyhow::{Context, Result, bail, ensure};
use rusty_relay_engine::{
    batch::{self, Item, Source, Staging},
    transfer::{Link, Receipt, Stage},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::{Cursor, Read, Write},
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

use server::Call;
pub use server::Host;

const BLOCK: usize = 1 << 20;
const REVIEW: Duration = Duration::from_secs(120);
const IDLE: Duration = Duration::from_secs(45);
const BROWSER_LIMIT: u64 = 512 << 20;

pub enum Offer {
    Send(Arc<Vec<Source>>),
    Text(String),
    Receive(PathBuf),
}

impl Offer {
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Send(files) => {
                let (total, _) = batch::validate(files.iter().map(|s| &s.item))?;
                ensure!(
                    total <= BROWSER_LIMIT,
                    "Send up to 512 MiB per browser invitation. Split the queue or use Relay on both PCs."
                );
            }
            Self::Text(text) => ensure!(
                !text.trim().is_empty() && text.len() <= BLOCK,
                "Enter up to 1 MiB of text."
            ),
            Self::Receive(folder) => batch::space(folder, 0)?,
        }
        Ok(())
    }
}

struct Session<'a> {
    link: &'a Link<'a>,
    inbox: mpsc::Receiver<Call>,
    peer: Option<SocketAddr>,
    code: String,
}

impl Session<'_> {
    async fn next(&mut self, expected: &str, until: Instant) -> Result<Call> {
        loop {
            let remaining = until.saturating_duration_since(Instant::now());
            let received =
                tokio::time::timeout(remaining.min(Duration::from_millis(100)), self.inbox.recv())
                    .await;
            ensure!(
                !self.link.control.cancel.load(Ordering::Relaxed),
                "Transfer cancelled."
            );
            ensure!(
                Instant::now() < until,
                "The browser session expired. Create a new invitation."
            );
            let Ok(call) = received else {
                continue;
            };
            let call = call.context("Browser disconnected.")?;
            if self.peer.is_some_and(|peer| peer.ip() != call.peer.ip()) {
                call.reply(403, Value::Null)?;
                continue;
            }
            if self.peer.is_some() && call.path == "/remaining" {
                let remaining = until.saturating_duration_since(Instant::now());
                call.reply(200, json!({"ms":remaining.as_millis()}))?;
                continue;
            }
            if call.path == "/cancel" {
                call.reply(200, Value::Null)?;
                bail!("The browser cancelled the transfer.");
            }
            ensure!(
                call.path == expected,
                "The browser transfer was interrupted. Start again."
            );
            return Ok(call);
        }
    }

    async fn approve(&mut self, expires: Instant, manifest: Value) -> Result<()> {
        loop {
            let poll = self.next("/status", expires).await?;
            match self.link.control.wait_for_decision(Duration::ZERO)? {
                None => poll.reply(202, Value::Null)?,
                Some(true) => return poll.reply(200, manifest),
                Some(false) => {
                    poll.reply(403, Value::Null)?;
                    self.wait_for_ack().await;
                    bail!("Offer declined.");
                }
            }
        }
    }

    async fn wait_for_ack(&mut self) {
        // Publication is final. Give the browser time to confirm it saw our reply
        // without turning a lost acknowledgement into a second copy on retry.
        if let Ok(ack) = self
            .next("/ack", Instant::now() + Duration::from_secs(3))
            .await
        {
            let _ = ack.reply(200, Value::Null);
        }
    }

    async fn transfer(
        &mut self,
        offer: Offer,
        peer: SocketAddr,
        items: &[Item],
    ) -> Result<Receipt> {
        let total = items.iter().map(|item| item.bytes).sum();
        let stage = if let Offer::Receive(dir) = &offer {
            batch::space(dir, total)?;
            Some(Staging::new(dir)?)
        } else {
            None
        };
        let start = Instant::now();
        let mut done = 0;
        let mut sequence = 0u64;
        for (i, item) in items.iter().enumerate() {
            ensure!(
                !self.link.control.cancel.load(Ordering::Relaxed),
                "Transfer cancelled."
            );
            let mut source: Option<Box<dyn Read>> = match &offer {
                Offer::Send(files) => Some(Box::new(files[i].open()?)),
                Offer::Text(text) => Some(Box::new(Cursor::new(text.as_bytes()))),
                Offer::Receive(_) => None,
            };
            let mut target = stage.as_ref().map(|dir| dir.file(item)).transpose()?;
            let mut left = item.bytes;
            while left > 0 {
                let size = left.min(BLOCK as u64) as usize;
                let until = Instant::now() + IDLE;
                if let Some(output) = &mut target {
                    let call = self.next(&format!("/write/{sequence}"), until).await?;
                    ensure!(
                        call.body.len() == size,
                        "An upload block had the wrong length."
                    );
                    let digest = format!("{:x}", Sha256::digest(&call.body));
                    ensure!(
                        call.digest.as_deref() == Some(&digest),
                        "An upload block failed verification."
                    );
                    output.write_all(&call.body)?;
                    call.reply(200, Value::Null)?;
                } else if let Some(input) = &mut source {
                    let call = self.next(&format!("/read/{sequence}"), until).await?;
                    let mut data = vec![0; size];
                    input.read_exact(&mut data)?;
                    call.block(data)?;
                }
                sequence += 1;
                done += size as u64;
                left -= size as u64;
                (self.link.update)(Stage::Progress {
                    file: item.name(),
                    done,
                    total,
                    rate: done as f64 / start.elapsed().as_secs_f64().max(0.001),
                    index: i + 1,
                    count: items.len(),
                    resumed: None,
                });
            }
            if let Some(output) = target {
                output.sync_all()?;
            }
        }
        // A lost last block or a failed browser digest must not produce a receipt.
        let finish = self.next("/finish", Instant::now() + IDLE).await?;
        ensure!(
            !self.link.control.cancel.load(Ordering::Relaxed),
            "Cancelled."
        );
        let saved = stage.map(Staging::publish).transpose()?;
        // A disconnected browser cannot undo a folder already published on this PC.
        match finish.reply(200, json!({"complete":true})) {
            Ok(()) => self.wait_for_ack().await,
            Err(error) if saved.is_none() => return Err(error),
            Err(_) => {}
        }
        Ok(Receipt {
            saved,
            total,
            count: items.len(),
            elapsed: start.elapsed(),
            peer,
            resumed: None,
            cleanup_incomplete: false,
        })
    }
}

async fn exchange(
    link: &Link<'_>,
    offer: Offer,
    inbox: mpsc::Receiver<Call>,
    key: String,
    expires: Instant,
) -> Result<Receipt> {
    let mut session = Session {
        link,
        inbox,
        peer: None,
        code: server::secret()?[..8].to_ascii_uppercase(),
    };
    let join = session.next("/join", expires).await?;
    let peer = join.peer;
    session.peer = Some(peer);
    let sending = !matches!(offer, Offer::Receive(_));
    let until = Instant::now() + REVIEW;
    (link.update)(Stage::Comparing {
        peer,
        name: "Web browser".into(),
        compare: session.code.clone(),
        sending,
        expires: until,
    });
    join.reply(
        200,
        json!({
            "key":key, "code":session.code, "block":BLOCK, "receive":sending,
            "maxFiles":batch::MAX_FILES, "maxManifest":batch::MAX_MANIFEST
        }),
    )?;

    let items = match &offer {
        Offer::Receive(folder) => {
            let request = session.next("/offer", until).await?;
            let items = serde_json::from_slice::<Vec<Item>>(&request.body)
                .context("Invalid browser file list.")?;
            let (total, _) = batch::validate(&items)?;
            batch::space(folder, total)?;
            let items = Arc::new(items);
            let expires = Instant::now() + REVIEW;
            (link.update)(Stage::Approval {
                peer,
                name: Some("Web browser".into()),
                items: items.clone(),
                total,
                compare: session.code.clone(),
                resumable: false,
                expires,
            });
            request.reply(200, Value::Null)?;
            session.approve(expires, json!({"approved":true})).await?;
            items
        }
        _ => {
            let items: Vec<Item> = match &offer {
                Offer::Send(files) => files.iter().map(|f| f.item.clone()).collect(),
                Offer::Text(text) => vec![Item {
                    parts: vec!["Shared text.txt".into()],
                    bytes: text.len() as u64,
                }],
                _ => unreachable!(),
            };
            session.approve(until, json!({"items":items})).await?;
            (link.update)(Stage::Waiting {
                compare: session.code.clone(),
                resumable: false,
            });
            session
                .next("/accept", Instant::now() + REVIEW)
                .await?
                .reply(200, Value::Null)?;
            Arc::new(items)
        }
    };
    session.transfer(offer, peer, &items).await
}
