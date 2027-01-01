use crate::web;
use anyhow::{Context, Result, bail, ensure};
use rusty_relay_engine::{
    batch::{self, Item, Source},
    lan::{self, Roster},
    nearby::Incoming,
    resume, tls,
    transfer::{self, Control, Link, Receipt, Stage, Target},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    fs::{self, File},
    io::{self, Read},
    net::{Ipv4Addr, SocketAddr, TcpListener, UdpSocket},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::Ordering},
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime},
};
use windows_sys::Win32::Storage::FileSystem::QueryDosDeviceW;

#[derive(Default)]
pub struct Engine {
    files: Arc<Vec<Source>>,
    version: u64,
    serial: u64,
    task: Option<Task>,
    radar: Option<Radar>,
    history: VecDeque<Value>,
    result: Option<Value>,
}

struct Radar {
    socket: UdpSocket,
    roster: Roster,
    expires: Instant,
}

enum Outcome {
    Added(Vec<Source>),
    Transferred(Receipt),
}

enum Purpose {
    Queue,
    Send,
    Receive(PathBuf),
    Browser {
        card: Value,
        folder: Option<PathBuf>,
        from_queue: bool,
    },
}

impl Purpose {
    fn destination(&self) -> Option<&Path> {
        match self {
            Self::Receive(path) => Some(path),
            Self::Browser { folder, .. } => folder.as_deref(),
            _ => None,
        }
    }
}

struct Task {
    id: u64,
    control: Arc<Control>,
    stage: Arc<Mutex<Stage>>,
    worker: Option<JoinHandle<Result<Outcome>>>,
    purpose: Purpose,
    decided: bool,
}

impl Drop for Task {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.control.stop();
            let _ = worker.join();
        }
    }
}

fn text<'a>(r: &'a Value, key: &str) -> Result<&'a str> {
    r[key].as_str().with_context(|| format!("Missing {key}."))
}

fn validate_path(path: &Path) -> Result<()> {
    ensure!(
        crate::store::local(path)
            && path.to_str().is_some_and(|v| {
                !v.contains('/')
                    && !v.split('\\').any(|p| {
                        matches!(p, "." | "..") || p.eq_ignore_ascii_case(batch::PARTS_DIR)
                    })
            }),
        "Use a local or mapped path, outside Relay’s private resume folder."
    );
    Ok(())
}

fn handoff(path: &Path) -> Result<()> {
    validate_path(path)?;
    let letter = path.to_str().context("Choose a local drive.")?.as_bytes()[0];
    let name = [u16::from(letter.to_ascii_uppercase()), u16::from(b':'), 0];
    let mut device = [0u16; 2048];
    let count = unsafe { QueryDosDeviceW(name.as_ptr(), device.as_mut_ptr(), device.len() as u32) };
    ensure!(count != 0, "Cannot identify the selected drive.");
    let target = String::from_utf16(device.split(|n| *n == 0).next().unwrap_or_default())?;
    ensure!(
        target
            .strip_prefix(r"\Device\HarddiskVolume")
            .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())),
        "Choose local disk files or folders for handoff."
    );
    Ok(())
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Receiver {
    folder: PathBuf,
    name: String,
}

impl Receiver {
    fn validated(self) -> Result<Self> {
        validate_path(&self.folder)?;
        ensure!(
            lan::valid_name(&self.name),
            "Use a short display name (32 bytes max)."
        );
        Ok(self)
    }
}

// Remember only the label and folder. Reading the profile must not touch the destination.
fn receiver(dir: &Path, r: &Value) -> Result<Value> {
    let lock = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("receiver.lock"))?;
    lock.try_lock()
        .context("Receiver settings are busy. Try again.")?;
    let path = dir.join("receiver.json");
    let current = match File::open(&path) {
        Ok(file) => {
            let mut data = Vec::new();
            file.take(16385).read_to_end(&mut data)?;
            ensure!(data.len() <= 16384, "Receiver settings are too large.");
            Some(serde_json::from_slice::<Receiver>(&data)?.validated()?)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let Some(save) = r["save"].as_bool() else {
        return Ok(json!(current));
    };
    ensure!(
        r["confirmed"] == true && r["previous"] == json!(current),
        "Review the latest receiver settings before changing them."
    );
    if save {
        let next = Receiver::deserialize(&r["receiver"])?.validated()?;
        crate::store::save(&path, serde_json::to_vec(&next)?)?;
        Ok(json!(next))
    } else {
        if current.is_some() {
            fs::remove_file(path)?;
        }
        Ok(Value::Null)
    }
}

fn remaining(expires: Instant) -> u128 {
    expires
        .saturating_duration_since(Instant::now())
        .as_millis()
        .div_ceil(1000)
}

fn manifest<'a>(items: impl Iterator<Item = &'a Item>) -> Vec<Value> {
    items
        .map(|item| json!({"name":item.name(),"bytes":item.bytes}))
        .collect()
}

fn invitation(r: &Value) -> Result<(std::net::SocketAddrV4, String)> {
    let endpoint = lan::endpoint(text(r, "address")?)?;
    let code = tls::normalize(text(r, "code")?);
    ensure!(
        code.len() == 16 && code.bytes().all(|b| b.is_ascii_hexdigit()),
        "Enter all four groups of the invitation code."
    );
    Ok((endpoint, code))
}

fn device_id(device: &lan::Device) -> String {
    format!("{}|{}|{:x?}", device.addr, device.name, device.pin)
}

impl Radar {
    fn listen() -> Result<Self> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, lan::DISCOVERY))
            .context("Cannot listen for Relay announcements. Try a one-time invitation.")?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            roster: Roster::default(),
            expires: Instant::now() + Duration::from_secs(60),
        })
    }

    fn refresh(&mut self) -> Result<()> {
        let nets = lan::networks()?;
        let now = Instant::now();
        self.roster.expire(now);
        let mut buf = [0; 256];
        for _ in 0..64 {
            match self.socket.recv_from(&mut buf) {
                Ok((size, SocketAddr::V4(addr))) => {
                    self.roster
                        .observe(&nets, None, *addr.ip(), &buf[..size], now)
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.raw_os_error() == Some(10040) => continue,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
}

// Share on exactly the chosen adapter, for at most one connection or five minutes.
fn share(link: &Link<'_>, ip: Ipv4Addr, name: &str, dest: &Path, resume: bool) -> Result<Receipt> {
    let net = lan::networks()?
        .into_iter()
        .find(|n| n.ip == ip)
        .context("Choose a private LAN interface for nearby sharing.")?;
    let listener = TcpListener::bind((ip, 0))?;
    listener.set_nonblocking(true)?;
    let endpoint = listener.local_addr()?;
    let announce = lan::Announce::bind(net, endpoint.port())?;
    let identity = Arc::new(tls::Identity::create(resume)?);
    let expires = Instant::now() + Duration::from_secs(300);
    (link.update)(Stage::Listening {
        endpoint,
        code: name.to_owned(),
        nearby: true,
        expires,
    });
    let mut due = Instant::now();
    while Instant::now() < expires {
        ensure!(!link.control.cancel.load(Ordering::Relaxed), "Cancelled.");
        if Instant::now() >= due {
            ensure!(
                lan::networks()?.contains(&net),
                "The selected network changed. Sharing stopped."
            );
            announce.advertise(name, &identity.pin(), false)?;
            due = Instant::now() + Duration::from_millis(1200);
        }
        match listener.accept() {
            Ok((stream, SocketAddr::V4(peer))) if net.contains(*peer.ip()) => {
                drop(listener);
                return transfer::receive_nearby(link, Incoming { stream, identity }, dest);
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(100))
            }
            Err(e) => return Err(e.into()),
        }
    }
    bail!("Sharing expired. Start again to receive a new offer.")
}

impl Task {
    fn snapshot(&self, seen: Option<u64>) -> Result<Value> {
        let stage = self
            .stage
            .lock()
            .map_err(|_| anyhow::anyhow!("Transfer interrupted."))?;
        let mut state = match &*stage {
            Stage::Working(label) => json!({"kind":"working","label":label}),
            Stage::Listening {
                endpoint,
                code,
                nearby,
                expires,
            } => json!({
                "kind": if *nearby {"sharing"} else {"invitation"}, "endpoint":endpoint,
                "code":code,"seconds":remaining(*expires)
            }),
            Stage::Comparing {
                peer,
                name,
                compare,
                sending,
                expires,
            } => json!({
                "kind":if *sending {"compare"} else {"checking"},"peer":peer,"name":name,
                "code":compare,"seconds":remaining(*expires)
            }),
            Stage::Waiting { compare, resumable } => json!({
                "kind":"waiting","code":compare,"resume":resumable
            }),
            Stage::Approval {
                peer,
                name,
                items,
                total,
                compare,
                resumable,
                expires,
            } => {
                let mut value = json!({"kind":"review","peer":peer,"name":name,"total":total,
                    "code":compare,"resume":resumable,"seconds":remaining(*expires)});
                if seen != Some(self.id) {
                    value["items"] = json!(manifest(items.iter()));
                }
                value
            }
            Stage::Progress {
                file,
                done,
                total,
                rate,
                index,
                count,
                resumed,
            } => json!({
                "kind":"progress","file":file,"done":done,"total":total,"rate":rate,
                "index":index,"count":count,"reused":resumed.map(|r|r.bytes),
                "skipped":resumed.map(|r|r.files)
            }),
        };
        state["id"] = json!(self.id);
        state["destination"] = json!(self.purpose.destination());
        state["decided"] = json!(self.decided);
        if let Purpose::Browser {
            card, from_queue, ..
        } = &self.purpose
        {
            state["browser"] = json!(true);
            state["fromQueue"] = json!(from_queue);
            if matches!(&*stage, Stage::Listening { .. }) {
                state["kind"] = json!("browser");
                state["card"] = card.clone();
            }
        }
        Ok(state)
    }

    fn decide(&mut self, r: &Value) -> Result<()> {
        let stage = self
            .stage
            .lock()
            .map_err(|_| anyhow::anyhow!("Transfer interrupted."))?;
        let (compare, expires) = match &*stage {
            Stage::Approval {
                compare, expires, ..
            }
            | Stage::Comparing {
                compare,
                expires,
                sending: true,
                ..
            } => (compare, expires),
            _ => bail!("No decision is pending."),
        };
        ensure!(
            !self.decided && *expires > Instant::now(),
            "This decision expired."
        );
        ensure!(
            text(r, "compare")? == compare,
            "The comparison changed. Check both screens again."
        );
        self.control
            .decide(r["accept"].as_bool().context("Choose accept or decline.")?);
        self.decided = true;
        Ok(())
    }
}

impl Engine {
    fn start(
        &mut self,
        label: &str,
        purpose: Purpose,
        task: impl FnOnce(&Link<'_>) -> Result<Outcome> + Send + 'static,
    ) -> Result<()> {
        let stage = Arc::new(Mutex::new(Stage::Working(label.to_owned())));
        let control = Arc::new(Control::default());
        let shared = control.clone();
        let status = stage.clone();
        let worker = thread::Builder::new().spawn(move || {
            task(&Link {
                control: &shared,
                update: &|s| *status.lock().unwrap() = s,
            })
        })?;
        self.radar = None;
        self.serial += 1;
        self.result = None;
        self.task = Some(Task {
            id: self.serial,
            control,
            stage,
            purpose,
            worker: Some(worker),
            decided: false,
        });
        Ok(())
    }

    fn remember(&mut self, mut item: Value) {
        item["time"] = json!(
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
        );
        self.history.push_front(item);
        self.history.truncate(30);
    }

    fn finish(&mut self) {
        if !self
            .task
            .as_ref()
            .and_then(|t| t.worker.as_ref())
            .is_some_and(JoinHandle::is_finished)
        {
            return;
        }
        let mut task = self.task.take().unwrap();
        let result = task
            .worker
            .take()
            .unwrap()
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("The transfer worker stopped.")));
        self.result = Some(match result {
            Ok(Outcome::Added(files)) => {
                let count = files.len();
                Arc::make_mut(&mut self.files).extend(files);
                self.version += 1;
                json!({"ok":true,"message":format!("Added {count} file(s). Review the queue before sending.")})
            }
            Ok(Outcome::Transferred(receipt)) => {
                if matches!(
                    task.purpose,
                    Purpose::Send
                        | Purpose::Browser {
                            from_queue: true,
                            ..
                        }
                ) {
                    self.files = Arc::default();
                    self.version += 1;
                }
                self.remember(json!({
                    "ok":true, "folder":task.purpose.destination(),
                    "saved":receipt.saved,"peer":receipt.peer,"seconds":receipt.elapsed.as_secs_f64(),
                    "count":receipt.count,"total":receipt.total,"reused":receipt.resumed.map(|r|r.bytes),
                    "skipped":receipt.resumed.map(|r|r.files),"cleanup":receipt.cleanup_incomplete
                }));
                json!({"ok":true,"message":"Transfer verified. See the receipt below."})
            }
            Err(e) => {
                let cancelled = task.control.cancel.load(Ordering::Relaxed);
                let resumable = task.control.resumable.load(Ordering::Relaxed);
                if !matches!(task.purpose, Purpose::Queue) {
                    // Do not retain invitations, comparison codes, offers or raw error strings.
                    let mut record = json!({"ok":false, "folder":task.purpose.destination(),
                        "cancelled":cancelled,"resumable":resumable});
                    if let Ok(stage) = task.stage.lock()
                        && let Stage::Progress { done, total, .. } = &*stage
                    {
                        record["done"] = json!(done);
                        record["total"] = json!(total);
                    }
                    self.remember(record);
                }
                let mut message = if cancelled {
                    if matches!(task.purpose, Purpose::Queue) {
                        "Selection cancelled. The previous queue is unchanged.".to_owned()
                    } else {
                        "Transfer cancelled. Check the destination before retrying.".to_owned()
                    }
                } else {
                    format!("{e:#}")
                };
                if resumable {
                    message.push_str(" To resume, choose the same files and destination with resume enabled and approve again.");
                }
                json!({"ok":false,"message":message})
            }
        });
    }

    fn browser(&mut self, r: &Value) -> Result<()> {
        ensure!(
            r["confirmed"] == true,
            "Confirm the browser invitation first."
        );
        let ip = text(r, "ip")?.parse()?;
        let offer = match text(r, "mode")? {
            "send" => {
                ensure!(
                    r["version"] == self.version,
                    "The queue changed. Review it again."
                );
                web::Offer::Send(self.files.clone())
            }
            "text" => web::Offer::Text(text(r, "text")?.to_owned()),
            "receive" => {
                let folder = PathBuf::from(text(r, "path")?);
                handoff(&folder)?;
                web::Offer::Receive(folder)
            }
            _ => bail!("Choose what to share."),
        };
        offer.validate()?;
        let folder = match &offer {
            web::Offer::Receive(path) => Some(path.clone()),
            _ => None,
        };
        let (host, card) = web::Host::open(ip)?;
        self.start(
            "Creating a private QR invitation",
            Purpose::Browser {
                card,
                folder,
                from_queue: matches!(offer, web::Offer::Send(_)),
            },
            move |link| host.run(link, offer).map(Outcome::Transferred),
        )
    }

    fn receive(&mut self, r: &Value) -> Result<()> {
        let dest = PathBuf::from(text(r, "path")?);
        validate_path(&dest)?;
        batch::space(&dest, 0)?;
        let ip: Ipv4Addr = text(r, "ip")?.parse()?;
        ensure!(
            lan::adapter_ips().contains(&ip),
            "Choose an available local adapter."
        );
        let resume = r["resume"] == true;
        let name = r["name"].as_str().map(str::trim).map(str::to_owned);
        if let Some(name) = &name {
            ensure!(
                lan::valid_name(name),
                "Use a name with letters, digits, dots, spaces, underscores or dashes (32 bytes max)."
            );
        }
        self.start(
            "Preparing an encrypted connection",
            Purpose::Receive(dest.clone()),
            move |link| {
                if let Some(name) = name {
                    share(link, ip, &name, &dest, resume)
                } else {
                    transfer::receive(link, ip, false, &dest, resume)
                }
                .map(Outcome::Transferred)
            },
        )
    }

    fn send(&mut self, r: &Value) -> Result<()> {
        ensure!(!self.files.is_empty(), "Add files first.");
        ensure!(
            r["version"] == self.version,
            "The queue changed. Review the files again."
        );
        let files = self.files.clone();
        let resume = r["resume"] == true;
        if let Some(id) = r["device"].as_str() {
            let radar = self
                .radar
                .as_mut()
                .context("Listen for nearby PCs first.")?;
            radar.refresh()?;
            let device = radar
                .roster
                .devices()
                .iter()
                .map(|s| &s.device)
                .find(|d| {
                    d.pin.is_some()
                        && device_id(d) == id
                        && radar.roster.available(d, Instant::now())
                })
                .context("That PC changed, went offline or is busy. Select it again.")?
                .clone();
            self.start("Connecting to nearby PC", Purpose::Send, move |link| {
                transfer::send(link, Target::Nearby(&device, "Windows PC"), &files, resume)
                    .map(Outcome::Transferred)
            })
        } else {
            let (addr, code) = invitation(r)?;
            self.start("Checking the invitation", Purpose::Send, move |link| {
                transfer::send(link, Target::Invitation(addr, &code), &files, resume)
                    .map(Outcome::Transferred)
            })
        }
    }

    pub fn handle(&mut self, r: &Value) -> Result<Value> {
        self.finish();
        if self
            .radar
            .as_ref()
            .is_some_and(|radar| Instant::now() >= radar.expires)
        {
            self.radar = None;
        }
        let op = text(r, "op")?;
        match op {
            "poll" => {
                return Ok(json!({
                    "task":self.task.as_ref().map(|t| t.snapshot(r["seen"].as_u64())).transpose()?,
                    "version":self.version, "result":self.result
                }));
            }
            "history" => return Ok(json!(self.history)),
            "receiver" => return receiver(&crate::data_dir()?, r),
            "queue" => {
                return Ok(json!({"version":self.version,
                "items":manifest(self.files.iter().map(|s|&s.item)),
                "total":self.files.iter().map(|f|f.item.bytes).sum::<u64>()}));
            }
            "cancel" | "decide" => {
                let task = self
                    .task
                    .as_mut()
                    .filter(|t| r["id"] == t.id)
                    .context("That transfer ended.")?;
                if op == "cancel" {
                    task.control.stop();
                } else {
                    task.decide(r)?;
                }
                return Ok(Value::Null);
            }
            _ => ensure!(
                self.task.is_none(),
                "Finish or cancel the current transfer first."
            ),
        }
        match op {
            "clearHistory" => {
                ensure!(r["confirmed"] == true, "Confirm clearing session activity.");
                self.history.clear();
                self.result = None;
            }
            "resumeFolder" => {
                let path = Path::new(text(r, "path")?);
                validate_path(path)?;
                return Ok(json!(resume::folder(path)?));
            }
            "adapters" => return Ok(json!(lan::adapter_ips())),
            "browser" => self.browser(r)?,
            "browserAdapters" => {
                let mut addresses: Vec<_> =
                    lan::networks()?.into_iter().map(|net| net.ip).collect();
                addresses.push(Ipv4Addr::LOCALHOST);
                return Ok(json!(addresses));
            }
            "listen" => {
                self.radar = if r["enabled"] == true {
                    Some(Radar::listen()?)
                } else {
                    None
                }
            }
            "nearby" => {
                let Some(radar) = &mut self.radar else {
                    return Ok(Value::Null);
                };
                radar.refresh()?;
                return Ok(json!({"seconds":remaining(radar.expires),
                    "devices":radar.roster.devices().iter().map(|s|{
                        let d=&s.device;
                        json!({"id":device_id(d),"name":d.name,"address":d.addr,
                            "busy":d.busy,"invitation":d.pin.is_none()})
                    }).collect::<Vec<_>>() }));
            }
            "add" => {
                let paths = match r.get("paths") {
                    Some(paths) => Vec::<PathBuf>::deserialize(paths)?,
                    None => vec![PathBuf::from(text(r, "path")?)],
                };
                ensure!(
                    (1..=batch::MAX_FILES).contains(&paths.len()),
                    "Choose 1 to 2,048 files or folders."
                );
                let imported = r["handoff"] == true;
                ensure!(
                    !imported || paths.len() <= 64,
                    "Use at most 64 handoff paths."
                );
                for path in &paths {
                    if imported {
                        handoff(path)?;
                    } else {
                        validate_path(path)?;
                    }
                }
                let files = self.files.clone();
                self.start(
                    "Checking file names and sizes",
                    Purpose::Queue,
                    move |link| {
                        batch::collect(paths, &files, &link.control.cancel)
                            .map(|(files, _)| Outcome::Added(files))
                    },
                )?;
            }
            "remove" | "clear" => {
                ensure!(
                    r["version"] == self.version,
                    "The queue changed. Review it again."
                );
                if op == "remove" {
                    let index = r["index"].as_u64().context("Choose a file.")? as usize;
                    ensure!(index < self.files.len(), "Choose a file.");
                    Arc::make_mut(&mut self.files).remove(index);
                } else {
                    self.files = Arc::default();
                }
                self.version += 1;
                self.result = None;
            }
            "receive" | "send" => {
                ensure!(
                    r["confirmed"] == true,
                    "Review and confirm this connection first."
                );
                if op == "send" {
                    self.send(r)?;
                } else {
                    self.receive(r)?;
                }
            }
            _ => bail!("Unknown Relay command."),
        }
        Ok(Value::Null)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invitation_is_local_and_complete_before_connecting() {
        assert!(
            invitation(&json!({"address":"203.0.113.8:80","code":"ABCD-ABCD-ABCD-ABCD"})).is_err()
        );
        assert!(invitation(&json!({"address":"192.168.1.2:9999","code":"A12B"})).is_err());
        assert_eq!(
            invitation(&json!({"address":"192.168.1.2:9999","code":"ABCD-EF01-2345-6789"}))
                .unwrap()
                .1,
            "ABCDEF0123456789"
        );
    }

    #[test]
    fn approval_must_match_current_offer_once() {
        let mut engine = Engine {
            task: Some(Task {
                id: 3,
                control: Arc::default(),
                worker: None,
                decided: false,
                purpose: Purpose::Receive(PathBuf::from(r"Z:\Synthetic")),
                stage: Arc::new(Mutex::new(Stage::Approval {
                    peer: "127.0.0.1:22".parse().unwrap(),
                    name: None,
                    total: 1,
                    compare: "ABCD-1234".into(),
                    resumable: false,
                    expires: Instant::now() + Duration::from_secs(5),
                    items: Arc::new(vec![Item {
                        parts: vec!["test.txt".into()],
                        bytes: 1,
                    }]),
                })),
            }),
            ..Engine::default()
        };
        let mut decision = json!({"op":"decide","id":1,"compare":"ABCD-1234","accept":true});
        assert!(engine.handle(&decision).is_err());
        decision["id"] = json!(3);
        decision["compare"] = json!("0000-0000");
        assert!(engine.handle(&decision).is_err());
        decision["compare"] = json!("ABCD-1234");
        engine.handle(&decision).unwrap();
        assert!(engine.handle(&decision).is_err());
    }

    #[test]
    fn queue_excludes_resume_cache_and_rejects_stale_commands() {
        let dir = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
        let cache = dir.path().join(batch::PARTS_DIR);
        std::fs::create_dir(&cache).unwrap();
        std::fs::write(cache.join("part"), [1; 10]).unwrap();
        std::fs::write(dir.path().join("sample.txt"), b"sample").unwrap();
        let mut engine = Engine::default();
        engine
            .handle(&json!({"op":"add","path":dir.path()}))
            .unwrap();
        while engine.task.is_some() {
            thread::yield_now();
            engine.finish();
        }
        let queue = engine.handle(&json!({"op":"queue"})).unwrap();
        assert_eq!(queue["total"], 6);
        assert!(engine.handle(&json!({"op":"clear","version":0})).is_err());
        engine
            .handle(&json!({"op":"clear","version":queue["version"]}))
            .unwrap();
        assert!(engine.files.is_empty());
    }

    #[test]
    fn receiver_is_explicit_offline_and_does_not_restore_access() -> Result<()> {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
        let profile = json!({"folder":r"Z:\Synthetic","name":"Test PC"});
        let mut request = json!({"save":true,"receiver":profile,"previous":null});
        assert!(receiver(dir.path(), &request).is_err());
        request["confirmed"] = json!(true);
        assert_eq!(receiver(dir.path(), &request)?, profile);
        assert_eq!(receiver(dir.path(), &json!({}))?, profile);
        assert!(receiver(dir.path(), &request).is_err());
        request["previous"] = profile.clone();
        request["receiver"]["resume"] = json!(true);
        assert!(receiver(dir.path(), &request).is_err());
        request["save"] = json!(false);
        receiver(dir.path(), &request)?;
        assert!(receiver(dir.path(), &json!({}))?.is_null());
        Ok(())
    }

    #[test]
    fn selection_is_atomic_and_interruption_history_is_not_a_retry_command() -> Result<()> {
        let mut e = Engine::default();
        assert!(
            e.handle(&json!({"op":"add","paths":[r"Z:\Synthetic", r"Z:\..\Other"]}))
                .is_err()
        );
        assert!(e.task.is_none());
        e.start("Synthetic", Purpose::Send, |link| {
            (link.update)(Stage::Waiting {
                compare: "private-marker".into(),
                resumable: false,
            });
            bail!("private-marker")
        })?;
        while e.task.is_some() {
            thread::yield_now();
            e.finish();
        }
        let history = e.handle(&json!({"op":"history"}))?;
        assert_eq!(history[0]["ok"], false);
        assert!(!history.to_string().contains("private-marker"));
        assert!(e.handle(&json!({"op":"clearHistory"})).is_err());
        e.handle(&json!({"op":"clearHistory","confirmed":true}))?;
        assert!(e.history.is_empty() && e.task.is_none());
        Ok(())
    }

    #[test]
    fn reviewed_inputs_do_not_authorize_a_connection_or_replace_a_queue_on_failure() -> Result<()> {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        fs::write(&first, b"first")?;
        fs::write(&second, b"second")?;
        let mut engine = Engine::default();
        for paths in [json!([first]), json!([second, dir.path().join("missing")])] {
            engine.handle(&json!({"op":"add","handoff":true,"paths":paths}))?;
            while engine.task.is_some() {
                thread::yield_now();
                engine.finish();
            }
        }
        let queue = engine.handle(&json!({"op":"queue"}))?;
        assert_eq!(queue["items"].as_array().unwrap().len(), 1);
        assert_eq!(queue["items"][0]["name"], "first");
        assert_eq!(queue["version"], 1);
        for op in ["send", "receive"] {
            assert!(
                engine
                    .handle(&json!({"op":op,"version":1}))
                    .unwrap_err()
                    .to_string()
                    .contains("confirm")
            );
        }
        assert!(engine.task.is_none() && engine.radar.is_none());
        Ok(())
    }
}
