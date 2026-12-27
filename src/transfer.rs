use crate::{
    batch::{self, Item, Source, Staging},
    lan, tls,
};
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const IO_WAIT: Duration = Duration::from_secs(25);
const TIME_TO_DECIDE: Duration = Duration::from_secs(120);
const READY: u8 = 1;
const VERIFIED: u8 = 2;
const REJECTED: u8 = 0;
const CHUNK: usize = 256 << 10;
#[derive(Default)]
pub struct Control {
    pub cancel: AtomicBool,
    answer: Mutex<Option<bool>>,
    decision: Condvar,
    socket: Mutex<Option<TcpStream>>,
}
impl Control {
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.decide(false);
        if let Some(socket) = self.socket.lock().unwrap().as_ref() {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
    fn check(&self) -> Result<()> {
        ensure!(!self.cancel.load(Ordering::Relaxed), "Cancelled.");
        Ok(())
    }
    fn watch(&self, socket: &TcpStream) -> Result<Watch<'_>> {
        socket.set_nonblocking(false)?;
        socket.set_nodelay(true)?;
        socket.set_read_timeout(Some(IO_WAIT))?;
        socket.set_write_timeout(Some(IO_WAIT))?;
        let guard = Watch(self);
        *self.socket.lock().unwrap() = Some(socket.try_clone()?);
        self.check()?;
        Ok(guard)
    }
    pub fn decide(&self, accept: bool) {
        self.answer.lock().unwrap().get_or_insert(accept);
        self.decision.notify_one();
    }
    fn approved(&self) -> Result<bool> {
        let answer = self.answer.lock().unwrap();
        let (answer, _) = self
            .decision
            .wait_timeout_while(answer, TIME_TO_DECIDE, |answer| answer.is_none())
            .unwrap();
        self.check()?;
        Ok(answer.unwrap_or(false))
    }
}
struct Watch<'a>(&'a Control);
impl Drop for Watch<'_> {
    fn drop(&mut self) {
        self.0.socket.lock().unwrap().take();
    }
}
pub enum Stage {
    Working(String),
    Listening {
        endpoint: SocketAddr,
        code: String,
        nearby: bool,
        expires: Instant,
    },
    Waiting(String),
    Approval {
        peer: SocketAddr,
        items: Arc<Vec<Item>>,
        total: u64,
        compare: String,
    },
    Progress {
        file: String,
        done: u64,
        total: u64,
        rate: f64,
        index: usize,
        count: usize,
    },
}
pub struct Receipt {
    pub saved: Option<PathBuf>,
    pub total: u64,
    pub count: usize,
    pub elapsed: Duration,
    pub peer: SocketAddr,
}
pub struct Link<'a> {
    pub control: &'a Control,
    pub update: &'a dyn Fn(Stage),
}
struct Meter<'a> {
    start: Instant,
    last: Instant,
    done: u64,
    total: u64,
    count: usize,
    link: &'a Link<'a>,
    buffer: Vec<u8>,
}
impl<'a> Meter<'a> {
    fn new(link: &'a Link<'a>, total: u64, count: usize) -> Self {
        let start = Instant::now();
        Self {
            start,
            last: start - Duration::from_secs(1),
            done: 0,
            total,
            count,
            link,
            buffer: vec![0; CHUNK],
        }
    }
    fn copy(
        &mut self,
        from: &mut impl Read,
        to: &mut impl Write,
        item: &Item,
        index: usize,
    ) -> Result<[u8; 32]> {
        self.link.control.check()?;
        let mut hash = Sha256::new();
        let mut left = item.bytes;
        while left != 0 {
            self.link.control.check()?;
            let length = left.min(self.buffer.len() as u64) as usize;
            let bytes = &mut self.buffer[..length];
            from.read_exact(bytes)?;
            hash.update(&*bytes);
            to.write_all(bytes)?;
            left -= length as u64;
            self.done += length as u64;
            if self.last.elapsed().as_millis() >= 125 {
                let rate = self.done as f64 / self.start.elapsed().as_secs_f64().max(0.001);
                (self.link.update)(Stage::Progress {
                    file: item.name(),
                    done: self.done,
                    total: self.total,
                    rate,
                    index: index + 1,
                    count: self.count,
                });
                self.last = Instant::now();
            }
        }
        Ok(hash.finalize().into())
    }
    fn receipt(&self, peer: SocketAddr, saved: Option<PathBuf>) -> Receipt {
        Receipt {
            saved,
            peer,
            count: self.count,
            total: self.total,
            elapsed: self.start.elapsed(),
        }
    }
}
pub fn send(
    link: &Link<'_>,
    target: SocketAddrV4,
    code: &str,
    files: &[Source],
) -> Result<Receipt> {
    ensure!(lan::local(*target.ip()), "Choose a local address.");
    let (total, manifest) = batch::validate(files.iter().map(|file| &file.item))?;
    link.control.check()?;
    let peer = SocketAddr::V4(target);
    let socket = TcpStream::connect_timeout(&peer, Duration::from_secs(8))
        .context("Cannot reach the receiver. Check its address, invitation and network.")?;
    let _guard = link.control.watch(&socket)?;
    let (mut stream, compare) = tls::connect(socket, code)?;
    tls::write_frame(&mut stream, &manifest)?;
    drop(manifest);
    (link.update)(Stage::Waiting(compare));
    stream
        .sock
        .set_read_timeout(Some(TIME_TO_DECIDE + IO_WAIT))?;
    let mut status = [0];
    stream.read_exact(&mut status)?;
    ensure!(
        status == [READY],
        "Receiver declined or the invitation expired."
    );
    stream.sock.set_read_timeout(Some(IO_WAIT))?;
    let mut meter = Meter::new(link, total, files.len());
    for (index, source) in files.iter().enumerate() {
        let mut file = source.open()?;
        let digest = meter.copy(&mut file, &mut stream, &source.item, index)?;
        stream.write_all(&digest)?;
    }
    stream.flush()?;
    (link.update)(Stage::Working(
        "Waiting for the receiver to verify and save".into(),
    ));
    stream
        .read_exact(&mut status)
        .context("No final receipt. Check the destination before retrying.")?;
    ensure!(
        status == [VERIFIED],
        "The receiver did not confirm the transfer."
    );
    stream.conn.send_close_notify();
    let _ = stream.flush();
    Ok(meter.receipt(peer, None))
}

fn accept(
    link: &Link<'_>,
    ip: Ipv4Addr,
    announce: bool,
    code: &str,
) -> Result<(TcpStream, SocketAddr)> {
    ensure!(lan::local(ip), "Choose a local network interface.");
    let socket = TcpListener::bind((ip, 0))?;
    socket.set_nonblocking(true)?;
    let endpoint = socket.local_addr()?;
    let nearby = if announce {
        lan::Announce::new(ip, endpoint.port())
    } else {
        None
    };
    let expires = Instant::now() + Duration::from_secs(300);
    (link.update)(Stage::Listening {
        endpoint,
        code: code.into(),
        nearby: nearby.is_some(),
        expires,
    });
    let mut next = Instant::now();
    while Instant::now() < expires {
        link.control.check()?;
        if Instant::now() >= next
            && let Some(announcer) = &nearby
        {
            announcer.send();
            next = Instant::now() + Duration::from_millis(1200);
        }
        match socket.accept() {
            Ok((stream, SocketAddr::V4(address))) if lan::local(*address.ip()) => {
                return Ok((stream, SocketAddr::V4(address)));
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(125))
            }
            Err(e) => return Err(e.into()),
        }
    }
    bail!("Invitation expired. Create a new one to receive files.");
}
pub fn receive(link: &Link<'_>, ip: Ipv4Addr, announce: bool, dest: &Path) -> Result<Receipt> {
    batch::space(dest, 0)?;
    let identity = tls::Identity::create()?;
    let (socket, peer) = accept(link, ip, announce, &identity.code)?;
    let _guard = link.control.watch(&socket)?;
    (link.update)(Stage::Working("Checking the encrypted connection".into()));
    let (mut stream, compare) = identity.accept(socket)?;
    let bytes = tls::read_frame(&mut stream, batch::MAX_MANIFEST)?;
    let items: Vec<Item> = serde_json::from_slice(&bytes)?;
    let (total, _) = batch::validate(&items)?;
    batch::space(dest, total)?;
    let items = Arc::new(items);
    (link.update)(Stage::Approval {
        peer,
        items: items.clone(),
        total,
        compare,
    });
    if !link.control.approved()? {
        stream.write_all(&[REJECTED])?;
        stream.flush()?;
        bail!("Offer declined or expired. Nothing was saved.");
    }
    link.control.check()?;
    batch::space(dest, total)?;
    let staging = Staging::new(dest)?;
    stream.write_all(&[READY])?;
    stream.flush()?;
    (link.update)(Stage::Working("Receiving files".into()));
    let mut meter = Meter::new(link, total, items.len());
    for (index, item) in items.iter().enumerate() {
        let mut file = staging.file(item)?;
        let digest = meter.copy(&mut stream, &mut file, item, index)?;
        let mut expected = [0; 32];
        stream.read_exact(&mut expected)?;
        ensure!(
            digest == expected,
            "Content verification failed for {}.",
            item.name()
        );
        file.sync_all()?;
    }
    link.control.check()?;
    let saved = staging.publish()?;
    // Once published the local receipt is valid even if the peer disconnects.
    let _ = stream.write_all(&[VERIFIED]);
    stream.conn.send_close_notify();
    let _ = stream.flush();
    Ok(meter.receipt(peer, Some(saved)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, sync::mpsc};
    enum Scenario {
        Accept,
        Reject,
        WrongCode,
        Changed,
    }
    fn pair(scenario: Scenario) {
        let dest = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        let folder = source.path().join("Sample");
        fs::create_dir(&folder).unwrap();
        let file = folder.join("data.bin");
        let contents = vec![42; CHUNK * 3 + 89];
        fs::write(&file, &contents).unwrap();
        fs::write(folder.join("empty.txt"), []).unwrap();
        let (batch, _) = batch::collect(vec![folder], &[], &AtomicBool::new(false)).unwrap();
        if matches!(scenario, Scenario::Changed) {
            fs::write(file, [1, 2, 3]).unwrap();
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let (codes, code_rx) = mpsc::sync_channel(1);
        let accept = !matches!(scenario, Scenario::Reject);
        let root = dest.path().to_owned();
        let worker = thread::spawn(move || {
            let receiver = Control::default();
            let update = |s| match s {
                Stage::Listening {
                    endpoint: SocketAddr::V4(addr),
                    code,
                    ..
                } => tx.send((addr, code)).unwrap(),
                Stage::Approval { compare, .. } => {
                    assert_eq!(
                        code_rx.recv_timeout(Duration::from_secs(4)).unwrap(),
                        compare
                    );
                    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
                    receiver.decide(accept);
                }
                _ => {}
            };
            receive(
                &Link {
                    control: &receiver,
                    update: &update,
                },
                Ipv4Addr::LOCALHOST,
                false,
                &root,
            )
        });
        let (addr, mut code) = rx.recv_timeout(Duration::from_secs(8)).unwrap();
        if matches!(scenario, Scenario::WrongCode) {
            code = "invalid".into();
        }
        let sender = Control::default();
        let result = send(
            &Link {
                control: &sender,
                update: &|s| {
                    if let Stage::Waiting(key) = s {
                        codes.send(key).unwrap();
                    }
                },
            },
            addr,
            &code,
            &batch,
        );
        let received = worker.join().unwrap();
        if matches!(scenario, Scenario::Accept) {
            assert_eq!(result.unwrap().total, contents.len() as u64);
            let path = received.unwrap().saved.unwrap().join("Sample");
            assert_eq!(fs::read(path.join("data.bin")).unwrap(), contents);
            assert_eq!(fs::metadata(path.join("empty.txt")).unwrap().len(), 0);
        } else {
            assert!(result.is_err() && received.is_err());
            assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 0);
        }
    }
    #[test]
    fn verified_batch_publishes_only_after_approval() {
        pair(Scenario::Accept)
    }
    #[test]
    fn declined_offer_creates_nothing() {
        pair(Scenario::Reject)
    }
    #[test]
    fn wrong_invitation_discloses_no_manifest() {
        pair(Scenario::WrongCode)
    }
    #[test]
    fn changed_source_rolls_back_partial_batch() {
        pair(Scenario::Changed)
    }
    #[test]
    fn a_decline_is_final_and_cancellation_unblocks_approval() {
        let declined = Control::default();
        declined.decide(false);
        declined.decide(true);
        assert!(!declined.approved().unwrap());

        let pending = Arc::new(Control::default());
        let worker = pending.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let waiting = thread::spawn(move || tx.send(worker.approved()).unwrap());
        pending.stop();
        assert!(rx.recv_timeout(Duration::from_secs(3)).unwrap().is_err());
        waiting.join().unwrap();
    }
}
