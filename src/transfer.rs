use crate::{
    batch::{self, Item, Source, Staging},
    lan,
    nearby::Incoming,
    resume, tls,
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
const RECEIPT_WAIT: Duration = Duration::from_secs(3);
const READY: u8 = 1;
const VERIFIED: u8 = 2;
const COMPARE: u8 = 3;
const REJECTED: u8 = 0;
const CHUNK: usize = 256 << 10;
const WINDOW: usize = 16 * CHUNK;
const NEED: u8 = b'D';
const HAVE: u8 = b'H';
const RECEIPT_ACK: u8 = b'R';
const RESUME_UNAVAILABLE: u8 = b'U';
#[derive(Default)]
pub struct Control {
    pub cancel: AtomicBool,
    pub resumable: AtomicBool,
    answer: Mutex<Option<bool>>,
    decision: Condvar,
    socket: Mutex<Option<TcpStream>>,
}
impl Control {
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.decide(false);
        let _ = self.disconnect();
    }
    fn disconnect(&self) -> io::Result<()> {
        if let Some(socket) = self.socket.lock().unwrap().as_ref() {
            socket.shutdown(Shutdown::Both)?;
        }
        Ok(())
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
    pub fn wait_for_decision(&self, timeout: Duration) -> Result<Option<bool>> {
        let (answer, _) = self
            .decision
            .wait_timeout_while(self.answer.lock().unwrap(), timeout, |answer| {
                answer.is_none()
            })
            .unwrap();
        self.check()?;
        Ok(*answer)
    }
    fn approved(&self, expires: Instant) -> Result<bool> {
        loop {
            let remaining = expires.saturating_duration_since(Instant::now());
            let answer = self.wait_for_decision(remaining.min(Duration::from_millis(250)))?;
            if Instant::now() >= expires {
                return Ok(false);
            }
            if let Some(value) = answer {
                return Ok(value);
            }
            // During a decision the peer is waiting, not sending. Detect a
            // cancelled request without consuming TLS bytes or blocking the UI.
            if let Some(socket) = self.socket.lock().unwrap().as_ref() {
                socket.set_nonblocking(true)?;
                let result = socket.peek(&mut [0]);
                socket.set_nonblocking(false)?;
                match result {
                    Ok(0) => bail!("The other PC cancelled the request."),
                    Err(e) if e.kind() != io::ErrorKind::WouldBlock => return Err(e.into()),
                    _ => {}
                }
            }
        }
    }
}
struct Watch<'a>(&'a Control);
impl Drop for Watch<'_> {
    fn drop(&mut self) {
        self.0
            .socket
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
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
    Comparing {
        peer: SocketAddr,
        name: String,
        compare: String,
        sending: bool,
        expires: Instant,
    },
    Waiting {
        compare: String,
        resumable: bool,
    },
    Approval {
        peer: SocketAddr,
        name: Option<String>,
        items: Arc<Vec<Item>>,
        total: u64,
        compare: String,
        resumable: bool,
        expires: Instant,
    },
    Progress {
        file: String,
        done: u64,
        total: u64,
        rate: f64,
        index: usize,
        count: usize,
        resumed: Option<Resumed>,
    },
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Resumed {
    pub bytes: u64,
    pub files: usize,
}
pub struct Receipt {
    pub saved: Option<PathBuf>,
    pub total: u64,
    pub count: usize,
    pub elapsed: Duration,
    pub peer: SocketAddr,
    pub resumed: Option<Resumed>,
    pub cleanup_incomplete: bool,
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
    resumed: Option<Resumed>,
    link: &'a Link<'a>,
    buffer: Vec<u8>,
}
impl<'a> Meter<'a> {
    fn new(link: &'a Link<'a>, total: u64, count: usize, resumable: bool) -> Self {
        let start = Instant::now();
        link.control.resumable.store(resumable, Ordering::Relaxed);
        Self {
            start,
            last: start - Duration::from_secs(1),
            done: 0,
            total,
            count,
            resumed: resumable.then(Resumed::default),
            link,
            buffer: vec![0; if resumable { WINDOW } else { CHUNK }],
        }
    }
    fn progress(&mut self, item: &Item, index: usize) {
        let sent = self.done - self.resumed.unwrap_or_default().bytes;
        let rate = sent as f64 / self.start.elapsed().as_secs_f64().max(0.001);
        (self.link.update)(Stage::Progress {
            file: item.name(),
            done: self.done,
            total: self.total,
            rate,
            index: index + 1,
            count: self.count,
            resumed: self.resumed,
        });
        self.last = Instant::now();
    }
    fn copy(
        &mut self,
        item: &Item,
        index: usize,
        mut transfer: impl FnMut(&mut [u8]) -> Result<bool>,
    ) -> Result<[u8; 32]> {
        self.link.control.check()?;
        if self.resumed.is_some() && index == 0 {
            self.progress(item, index);
        }
        let mut hash = Sha256::new();
        let mut left = item.bytes;
        let mut all_restored = true;
        while left != 0 {
            self.link.control.check()?;
            let first = left == item.bytes;
            let length = left.min(self.buffer.len() as u64) as usize;
            let bytes = &mut self.buffer[..length];
            let restored = transfer(bytes)?;
            hash.update(&*bytes);
            left -= length as u64;
            self.done += length as u64;
            all_restored &= restored;
            if let Some(resumed) = &mut self.resumed
                && restored
            {
                resumed.bytes += length as u64;
                if left == 0 && all_restored {
                    resumed.files += 1;
                }
            }
            if first || self.last.elapsed().as_millis() >= 125 {
                self.progress(item, index);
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
            resumed: self.resumed,
            cleanup_incomplete: false,
        }
    }
}

// Only negotiated peers exchange hashes and HAVE/NEED, and only after READY.
// Window lengths come from the reviewed offer, never from peer-supplied offsets.
fn send_block(
    stream: &mut (impl Read + Write),
    control: &Control,
    bytes: &[u8],
    resumable: bool,
) -> Result<bool> {
    if resumable {
        stream.write_all(&Sha256::digest(bytes))?;
        stream.flush()?;
        let mut response = [0];
        stream.read_exact(&mut response)?;
        match response[0] {
            HAVE => return Ok(true),
            NEED => {}
            _ => bail!("Unexpected resume response."),
        }
    }
    for chunk in bytes.chunks(CHUNK) {
        control.check()?;
        stream.write_all(chunk)?;
    }
    Ok(false)
}

fn receive_block(
    stream: &mut (impl Read + Write),
    control: &Control,
    bytes: &mut [u8],
    parts: Option<&mut resume::Parts>,
) -> Result<bool> {
    let missing = if let Some(parts) = parts {
        let mut hash = resume::Hash::default();
        stream.read_exact(&mut hash)?;
        let have = parts.restore(hash, bytes);
        stream.write_all(&[if have { HAVE } else { NEED }])?;
        stream.flush()?;
        if have {
            return Ok(true);
        }
        Some((parts, hash))
    } else {
        None
    };
    for chunk in bytes.chunks_mut(CHUNK) {
        control.check()?;
        stream.read_exact(chunk)?;
    }
    if let Some((parts, hash)) = missing {
        parts
            .save(hash, bytes)
            .context("Cannot checkpoint this block")?;
    }
    Ok(false)
}

// Winsock can reset a pending read if the last writer drops its socket right
// after flush. Allow the peer to consume VERIFIED (legacy) or the resume ACK
// and return its close alert. Publication is already final at this point.
fn finish<C, D>(stream: &mut rustls::StreamOwned<C, TcpStream>)
where
    C: std::ops::DerefMut<Target = rustls::ConnectionCommon<D>>,
    D: rustls::SideData,
{
    stream.conn.send_close_notify();
    if stream.flush().is_ok() && stream.sock.set_read_timeout(Some(RECEIPT_WAIT)).is_ok() {
        let _ = stream.read(&mut [0]);
    }
}

pub enum Target<'a> {
    Invitation(SocketAddrV4, &'a str),
    Nearby(&'a lan::Device, &'a str),
}

pub fn send(
    link: &Link<'_>,
    target: Target<'_>,
    files: &[Source],
    allow_resume: bool,
) -> Result<Receipt> {
    let (addr, check) = match target {
        Target::Invitation(addr, code) => (addr, tls::Check::Invitation(code)),
        Target::Nearby(device, sender) => {
            ensure!(!device.busy, "The selected PC is busy.");
            ensure!(lan::valid_name(sender), "Invalid sender name.");
            (
                device.addr,
                tls::Check::Nearby(
                    device
                        .pin
                        .as_ref()
                        .context("Use the invitation code for this device.")?,
                ),
            )
        }
    };
    ensure!(lan::local(*addr.ip()), "Choose a local address.");
    let (total, manifest) = batch::validate(files.iter().map(|file| &file.item))?;
    link.control.check()?;
    let peer = SocketAddr::V4(addr);
    let socket = TcpStream::connect_timeout(&peer, Duration::from_secs(8))
        .context("Cannot reach the receiver. Check its address, invitation and network.")?;
    let _guard = link.control.watch(&socket)?;
    let (mut stream, compare) = tls::connect(socket, check, allow_resume)?;
    let resumable = stream.conn.alpn_protocol() == Some(tls::RESUME);
    if let Target::Nearby(device, sender) = target {
        tls::write_frame(&mut stream, sender.as_bytes())?;
        let mut status = [0];
        stream.read_exact(&mut status)?;
        ensure!(
            status == [COMPARE],
            "The receiver is not ready for comparison."
        );
        // A broadcast pin binds this connection to the selection, not to a person.
        // Authenticate the live channel on both screens before disclosing the manifest.
        let expires = Instant::now() + TIME_TO_DECIDE;
        (link.update)(Stage::Comparing {
            peer,
            name: device.name.clone(),
            compare: compare.clone(),
            sending: true,
            expires,
        });
        ensure!(
            link.control.approved(expires)?,
            "Comparison cancelled or expired. No file names were sent."
        );
    }
    link.control.check()?;
    tls::write_frame(&mut stream, &manifest)?;
    drop(manifest);
    (link.update)(Stage::Waiting { compare, resumable });
    stream
        .sock
        .set_read_timeout(Some(TIME_TO_DECIDE + IO_WAIT))?;
    let mut status = [0];
    stream.read_exact(&mut status)?;
    ensure!(
        !resumable || status != [RESUME_UNAVAILABLE],
        "Receiver cannot save resume data. Choose a different destination or turn off resume."
    );
    ensure!(
        status == [READY],
        "Receiver declined or the invitation expired."
    );
    stream.sock.set_read_timeout(Some(IO_WAIT))?;
    let mut meter = Meter::new(link, total, files.len(), resumable);
    for (index, source) in files.iter().enumerate() {
        let mut file = source.open()?;
        let digest = meter.copy(&source.item, index, |bytes| {
            file.read_exact(bytes)?;
            send_block(&mut stream, link.control, bytes, resumable)
        })?;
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
    if resumable {
        let _ = stream.write_all(&[RECEIPT_ACK]);
    }
    finish(&mut stream);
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
pub fn receive(
    link: &Link<'_>,
    ip: Ipv4Addr,
    announce: bool,
    dest: &Path,
    allow_resume: bool,
) -> Result<Receipt> {
    batch::space(dest, 0)?;
    let identity = tls::Identity::create(allow_resume)?;
    let (socket, _) = accept(link, ip, announce, &identity.code)?;
    receive_offer(link, socket, &identity, dest, false)
}

pub fn receive_nearby(link: &Link<'_>, incoming: Incoming, dest: &Path) -> Result<Receipt> {
    receive_offer(link, incoming.stream, &incoming.identity, dest, true)
}

fn receive_offer(
    link: &Link<'_>,
    socket: TcpStream,
    identity: &tls::Identity,
    dest: &Path,
    nearby: bool,
) -> Result<Receipt> {
    let peer = socket.peer_addr()?;
    let _guard = link.control.watch(&socket)?;
    (link.update)(Stage::Working("Checking the encrypted connection".into()));
    if nearby {
        socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    }
    let (mut stream, compare) = identity.accept(socket, nearby)?;
    let resumable = stream.conn.alpn_protocol() == Some(tls::RESUME);
    let sender = if nearby {
        let name = String::from_utf8(tls::read_frame(&mut stream, lan::MAX_NAME)?)?;
        ensure!(lan::valid_name(&name), "Invalid sender name.");
        stream.write_all(&[COMPARE])?;
        stream.flush()?;
        let expires = Instant::now() + TIME_TO_DECIDE;
        (link.update)(Stage::Comparing {
            peer,
            name: name.clone(),
            compare: compare.clone(),
            sending: false,
            expires,
        });
        stream.sock.set_read_timeout(Some(TIME_TO_DECIDE))?;
        Some((name, expires))
    } else {
        None
    };
    let bytes = tls::read_frame(&mut stream, batch::MAX_MANIFEST)?;
    if let Some((_, expires)) = &sender {
        ensure!(Instant::now() < *expires, "Comparison expired.");
    }
    stream.sock.set_read_timeout(Some(IO_WAIT))?;
    let items: Vec<Item> = serde_json::from_slice(&bytes)?;
    let (total, _) = batch::validate(&items)?;
    batch::space(dest, total)?;
    let items = Arc::new(items);
    let expires = Instant::now() + TIME_TO_DECIDE;
    (link.update)(Stage::Approval {
        peer,
        name: sender.map(|(name, _)| name),
        items: items.clone(),
        total,
        compare,
        resumable,
        expires,
    });
    if !link.control.approved(expires)? {
        stream.write_all(&[REJECTED])?;
        stream.flush()?;
        bail!("Offer declined or expired. Nothing was saved.");
    }
    link.control.check()?;
    batch::space(dest, total)?;
    let staging = Staging::new(dest)?;
    let mut cache = if resumable && total > 0 {
        match resume::Cache::open(dest) {
            Ok(cache) => Some(cache),
            Err(error) => {
                let _ = stream.write_all(&[RESUME_UNAVAILABLE]);
                let _ = stream.flush();
                return Err(error).context(
                    "Cannot use the resume folder. Choose another destination or disable resume",
                );
            }
        }
    } else {
        None
    };
    stream.write_all(&[READY])?;
    stream.flush()?;
    (link.update)(Stage::Working(if resumable {
        "Checking for matching resume data".into()
    } else {
        "Receiving files".into()
    }));
    let mut meter = Meter::new(link, total, items.len(), resumable);
    for (index, item) in items.iter().enumerate() {
        let mut file = staging.file(item)?;
        let mut parts = cache
            .as_mut()
            .filter(|_| item.bytes > 0)
            .map(|c| c.file(item))
            .transpose()?;
        let digest = meter.copy(item, index, |bytes| {
            let restored = receive_block(&mut stream, link.control, bytes, parts.as_deref_mut())?;
            file.write_all(bytes)?;
            Ok(restored)
        })?;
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
    // Publication is final even if the connection drops. Keep checkpoints if
    // the sender did not confirm receiving our receipt.
    let delivered = stream
        .write_all(&[VERIFIED])
        .and_then(|_| stream.flush())
        .is_ok();
    let mut ack = [0];
    let confirmed = !resumable
        || (delivered
            && stream.sock.set_read_timeout(Some(RECEIPT_WAIT)).is_ok()
            && stream.read_exact(&mut ack).is_ok()
            && ack == [RECEIPT_ACK]);
    finish(&mut stream);
    let mut receipt = meter.receipt(peer, Some(saved));
    if let Some(cache) = cache {
        if confirmed {
            (link.update)(Stage::Working("Clearing verified resume data".into()));
            receipt.cleanup_incomplete = !cache.retire(&link.control.cancel);
        } else {
            receipt.cleanup_incomplete = true;
        }
    }
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, sync::mpsc};
    #[derive(Clone, Copy)]
    enum Scenario {
        Accept,
        Reject,
        WrongCode,
        Changed,
        Disconnect(u64),
    }
    fn children(dir: &Path) -> Vec<PathBuf> {
        let mut paths: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        paths.sort();
        paths
    }
    fn with_receiver<T>(
        scenario: Scenario,
        dest: &Path,
        sender_resume: bool,
        receiver_resume: bool,
        run_sender: impl FnOnce(SocketAddrV4, String, mpsc::SyncSender<String>) -> T,
    ) -> (T, Result<Receipt>) {
        let (tx, rx) = mpsc::sync_channel(1);
        let (codes, code_rx) = mpsc::sync_channel(1);
        let accept = !matches!(scenario, Scenario::Reject);
        let root = dest.to_owned();
        let before = children(dest);
        let negotiated = sender_resume && receiver_resume;
        let worker = thread::spawn(move || {
            let receiver = Control::default();
            let update = |s| match s {
                Stage::Listening {
                    endpoint: SocketAddr::V4(addr),
                    code,
                    ..
                } => tx.send((addr, code)).unwrap(),
                Stage::Approval {
                    compare, resumable, ..
                } => {
                    assert_eq!(resumable, negotiated);
                    assert_eq!(
                        code_rx.recv_timeout(Duration::from_secs(4)).unwrap(),
                        compare
                    );
                    assert_eq!(children(&root), before);
                    receiver.decide(accept);
                }
                Stage::Progress { done, .. } if matches!(scenario, Scenario::Disconnect(at) if at == done) =>
                {
                    // Drop the live socket, not the user's cancel flag or a fabricated error.
                    receiver.disconnect().unwrap();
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
                receiver_resume,
            )
        });
        let (addr, mut code) = rx.recv_timeout(Duration::from_secs(8)).unwrap();
        if matches!(scenario, Scenario::WrongCode) {
            code = "invalid".into();
        }
        (run_sender(addr, code, codes), worker.join().unwrap())
    }
    fn exchange(
        scenario: Scenario,
        dest: &Path,
        files: &[Source],
        sender_resume: bool,
        receiver_resume: bool,
    ) -> (Result<Receipt>, Result<Receipt>) {
        with_receiver(
            scenario,
            dest,
            sender_resume,
            receiver_resume,
            |addr, code, codes| {
                send(
                    &Link {
                        control: &Control::default(),
                        update: &|s| {
                            if let Stage::Waiting { compare, resumable } = s {
                                assert_eq!(resumable, sender_resume && receiver_resume);
                                codes.send(compare).unwrap();
                            }
                        },
                    },
                    Target::Invitation(addr, &code),
                    files,
                    sender_resume,
                )
            },
        )
    }
    fn pair(scenario: Scenario) {
        let dest = batch::fixture();
        let source = batch::fixture();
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
        let resume = matches!(scenario, Scenario::Reject | Scenario::WrongCode);
        let (result, received) = exchange(scenario, dest.path(), &batch, true, resume);
        if matches!(scenario, Scenario::Accept) {
            assert_eq!(result.unwrap().total, contents.len() as u64);
            let received = received.unwrap();
            assert_eq!(received.resumed, None);
            let path = received.saved.unwrap().join("Sample");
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

    fn offer(source: &Path) -> Vec<Source> {
        batch::collect(children(source), &[], &AtomicBool::new(false))
            .unwrap()
            .0
    }
    #[test]
    fn nearby_listener_reuses_its_address_but_never_an_approval() {
        let source = batch::fixture();
        let dest = batch::fixture();
        fs::write(source.path().join("plans.txt"), b"review").unwrap();
        let files = offer(source.path());
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let SocketAddr::V4(addr) = listener.local_addr().unwrap() else {
            unreachable!()
        };
        let identity = Arc::new(tls::Identity::create(true).unwrap());
        let pin = identity.pin();
        for (bad_pin, confirm, accept) in [
            (true, true, true),
            (false, false, true),
            (false, true, false),
            (false, true, true),
            (false, true, false),
        ] {
            let before = children(dest.path());
            let (tx, rx) = mpsc::sync_channel(1);
            let device = lan::Device {
                addr,
                name: "Office".into(),
                pin: Some(if bad_pin { [0; 32] } else { pin }),
                busy: false,
            };
            let compared = AtomicBool::new(false);
            let reviewed = AtomicBool::new(false);
            let (sent, received) = thread::scope(|scope| {
                let client = scope.spawn(|| {
                    let sender = Control::default();
                    let update = |stage| match stage {
                        Stage::Comparing {
                            sending: true,
                            name,
                            compare,
                            ..
                        } => {
                            assert_eq!(name, "Office");
                            tx.send(compare).unwrap();
                            sender.decide(confirm);
                        }
                        Stage::Waiting { .. } => assert!(confirm && !bad_pin),
                        Stage::Progress { .. } => assert!(confirm && accept && !bad_pin),
                        _ => {}
                    };
                    send(
                        &Link {
                            control: &sender,
                            update: &update,
                        },
                        Target::Nearby(&device, "Laptop"),
                        &files,
                        true,
                    )
                });
                let receiver = Control::default();
                let update = |stage| match stage {
                    Stage::Comparing {
                        sending: false,
                        name,
                        compare,
                        ..
                    } => {
                        assert_eq!(name, "Laptop");
                        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), compare);
                        compared.store(true, Ordering::Relaxed);
                    }
                    Stage::Approval {
                        items,
                        total,
                        resumable,
                        ..
                    } => {
                        assert!(confirm && !bad_pin && resumable);
                        assert_eq!(items[0].name(), "plans.txt");
                        assert_eq!(total, 6);
                        assert_eq!(before, children(dest.path()));
                        reviewed.store(true, Ordering::Relaxed);
                        receiver.decide(accept);
                    }
                    _ => {}
                };
                let incoming = Incoming {
                    stream: listener.accept().unwrap().0,
                    identity: identity.clone(),
                };
                let result = receive_nearby(
                    &Link {
                        control: &receiver,
                        update: &update,
                    },
                    incoming,
                    dest.path(),
                );
                (client.join().unwrap(), result)
            });
            assert_eq!(compared.load(Ordering::Relaxed), !bad_pin);
            assert_eq!(reviewed.load(Ordering::Relaxed), !bad_pin && confirm);
            if !bad_pin && confirm && accept {
                assert_eq!(sent.unwrap().total, 6);
                let folder = received.unwrap().saved.unwrap();
                assert_eq!(fs::read(folder.join("plans.txt")).unwrap(), b"review");
            } else {
                assert!(sent.is_err() && received.is_err());
                assert_eq!(before, children(dest.path()));
            }
        }
    }

    fn interrupt(dest: &Path, files: &[Source]) -> Resumed {
        let bytes = files[0].item.bytes + WINDOW as u64;
        let (sent, received) = exchange(Scenario::Disconnect(bytes), dest, files, true, true);
        assert!(sent.is_err() && received.is_err());
        assert_eq!(children(dest), [dest.join(batch::PARTS_DIR)]);
        Resumed { bytes, files: 1 }
    }
    fn retry(dest: &Path, files: &[Source], expected: Resumed) {
        let (sent, received) = exchange(Scenario::Accept, dest, files, true, true);
        let saved = received.unwrap();
        assert_eq!(sent.unwrap().resumed, Some(expected));
        assert_eq!(saved.resumed, Some(expected));
        assert!(!saved.cleanup_incomplete);
        let root = saved.saved.unwrap();
        for file in files {
            assert_eq!(
                fs::read(root.join(file.item.name())).unwrap(),
                fs::read(&file.path).unwrap()
            );
        }
    }
    #[test]
    fn disconnect_then_reapprove_restores_whole_file_and_large_file_prefix_only_here() {
        let source = batch::fixture();
        let dest = batch::fixture();
        let other = batch::fixture();
        fs::write(source.path().join("first"), b"complete").unwrap();
        fs::write(source.path().join("large"), vec![37; WINDOW + CHUNK + 89]).unwrap();
        let restored = interrupt(dest.path(), &offer(source.path()));
        let cache = dest.path().join(batch::PARTS_DIR);
        assert_eq!(children(&cache).iter().filter(|p| p.is_dir()).count(), 2);

        // Fresh controls, a fresh invitation and a rebuilt queue on every connection.
        let (sent, received) = exchange(
            Scenario::Reject,
            dest.path(),
            &offer(source.path()),
            true,
            true,
        );
        assert!(sent.is_err() && received.is_err());
        retry(other.path(), &offer(source.path()), Resumed::default());
        retry(dest.path(), &offer(source.path()), restored);
        assert!(!cache.exists());
        assert_eq!(children(dest.path()).len(), 1);
    }
    #[test]
    fn stale_source_and_damaged_blocks_are_refetched_without_replacing_conflicts() {
        let source = batch::fixture();
        let dest = batch::fixture();
        let first = source.path().join("first");
        fs::write(&first, b"old").unwrap();
        fs::write(source.path().join("large"), vec![87; WINDOW + 7]).unwrap();
        interrupt(dest.path(), &offer(source.path()));
        let cache = dest.path().join(batch::PARTS_DIR);
        let mut blocks: Vec<_> = children(&cache)
            .iter()
            .filter(|p| p.is_dir())
            .flat_map(|dir| children(dir))
            .collect();
        blocks.sort_by_key(|p| fs::metadata(p).unwrap().len());
        let stale = fs::read(&blocks[0]).unwrap();
        let mut corrupt = fs::read(&blocks[1]).unwrap();
        *corrupt.last_mut().unwrap() ^= 1;
        fs::write(&blocks[1], &corrupt).unwrap();
        fs::write(&first, b"new").unwrap();
        let restored = interrupt(dest.path(), &offer(source.path()));
        retry(dest.path(), &offer(source.path()), restored);
        assert_eq!(fs::read(&blocks[0]).unwrap(), stale);
        assert_eq!(fs::read(&blocks[1]).unwrap(), corrupt);
        let cancel = AtomicBool::new(false);
        assert!(batch::collect(vec![blocks[0].clone()], &[], &cancel).is_err());
        let (public, _) = batch::collect(vec![dest.path().to_owned()], &[], &cancel).unwrap();
        assert_eq!(public.len(), 2);
    }
    #[test]
    fn unacknowledged_receipt_retains_progress_without_replacing_published_files() {
        let source = batch::fixture();
        let dest = batch::fixture();
        fs::write(source.path().join("first"), b"original").unwrap();
        let files = offer(source.path());
        let (_, received) = with_receiver(
            Scenario::Accept,
            dest.path(),
            true,
            true,
            |addr, code, codes| {
                // A real peer that receives VERIFIED, then closes instead of acknowledging.
                let sender = Control::default();
                let socket = TcpStream::connect_timeout(&addr.into(), IO_WAIT).unwrap();
                let _guard = sender.watch(&socket).unwrap();
                let (mut stream, compare) =
                    tls::connect(socket, tls::Check::Invitation(&code), true).unwrap();
                let (_, manifest) = batch::validate([&files[0].item]).unwrap();
                tls::write_frame(&mut stream, &manifest).unwrap();
                codes.send(compare).unwrap();
                let mut status = [0];
                stream.read_exact(&mut status).unwrap();
                assert_eq!(status, [READY]);
                let bytes = fs::read(&files[0].path).unwrap();
                assert!(!send_block(&mut stream, &sender, &bytes, true).unwrap());
                stream.write_all(&Sha256::digest(&bytes)).unwrap();
                stream.flush().unwrap();
                stream.read_exact(&mut status).unwrap();
                assert_eq!(status, [VERIFIED]);
                stream.conn.send_close_notify();
                stream.flush().unwrap();
            },
        );
        let received = received.unwrap();
        assert!(received.cleanup_incomplete);
        let original = received.saved.unwrap().join("first");
        fs::write(&original, b"user edit").unwrap();
        retry(dest.path(), &files, Resumed { files: 1, bytes: 8 });
        assert_eq!(fs::read(original).unwrap(), b"user edit");
        assert_eq!(children(dest.path()).len(), 2);
    }
    #[test]
    fn occupied_resume_path_never_overwrites_and_legacy_sender_can_still_transfer() {
        let source = batch::fixture();
        let dest = batch::fixture();
        let conflict = dest.path().join(batch::PARTS_DIR);
        fs::write(&conflict, b"unrelated").unwrap();
        fs::write(source.path().join("sample"), b"new data").unwrap();
        let files = offer(source.path());
        let (sent, received) = exchange(Scenario::Accept, dest.path(), &files, true, true);
        assert!(sent.is_err() && received.is_err());
        assert_eq!(children(dest.path()), std::slice::from_ref(&conflict));
        let (sent, received) = exchange(Scenario::Accept, dest.path(), &files, false, true);
        let received = received.unwrap();
        assert_eq!(sent.unwrap().resumed, None);
        assert_eq!(received.resumed, None);
        assert_eq!(
            fs::read(received.saved.unwrap().join("sample")).unwrap(),
            b"new data"
        );
        assert_eq!(fs::read(conflict).unwrap(), b"unrelated");
    }
    #[test]
    fn a_disconnected_peer_releases_the_pending_prompt() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        let control = Arc::new(Control::default());
        let _guard = control.watch(&server).unwrap();
        let worker = control.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let expires = Instant::now() + TIME_TO_DECIDE;
        let pending = thread::spawn(move || tx.send(worker.approved(expires)).unwrap());
        drop(client);
        let outcome = rx.recv_timeout(Duration::from_secs(4));
        control.stop();
        pending.join().unwrap();
        assert!(outcome.unwrap().is_err());
    }

    #[test]
    fn expired_or_declined_offers_cannot_be_approved_and_cancel_unblocks_the_wait() {
        let expired = Control::default();
        let deadline = Instant::now();
        expired.decide(true);
        assert!(!expired.approved(deadline).unwrap());

        let expires = Instant::now() + TIME_TO_DECIDE;
        let declined = Control::default();
        declined.decide(false);
        declined.decide(true);
        assert!(!declined.approved(expires).unwrap());

        let pending = Arc::new(Control::default());
        let worker = pending.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let waiting = thread::spawn(move || tx.send(worker.approved(expires)).unwrap());
        pending.stop();
        assert!(rx.recv_timeout(Duration::from_secs(3)).unwrap().is_err());
        waiting.join().unwrap();
    }
}
