use crate::{
    batch,
    lan::{self, Announce, Network, Roster},
    tls::Identity,
};
use anyhow::{Context as _, Result, ensure};
use pulse_ui::{self as p, egui::Context};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const PREFS: &str = "nearby.json";
const REFRESH: Duration = Duration::from_secs(3);
const INTERVAL: Duration = Duration::from_millis(1200);

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Sharing {
    pub name: String,
    pub folder: PathBuf,
}
impl Sharing {
    pub fn load(dir: &Path) -> Result<Option<Self>> {
        let path = dir.join(PREFS);
        if !path.try_exists()? {
            return Ok(None);
        }
        let prefs: Self = serde_json::from_slice(&fs::read(path)?)?;
        prefs.validate()?;
        Ok(Some(prefs))
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            lan::valid_name(&self.name),
            "Use a short device name with letters, numbers, spaces, dots, underscores or dashes (32 bytes max)."
        );
        batch::space(&self.folder, 0).context("Choose an available receive folder")
    }
    pub fn save(&self, dir: &Path) -> Result<()> {
        self.validate()?;
        p::save(&dir.join(PREFS), serde_json::to_vec(self)?)?;
        Ok(())
    }
    pub fn forget(dir: &Path) -> io::Result<()> {
        match fs::remove_file(dir.join(PREFS)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

pub fn default_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .filter(|s| lan::valid_name(s))
        .unwrap_or_else(|| "Windows PC".into())
}

pub struct Incoming {
    pub stream: TcpStream,
    pub identity: Arc<Identity>,
}

#[derive(Default)]
pub struct Snapshot {
    pub roster: Roster,
    pub networks: usize,
    pub visible: usize,
    pub issue: Option<String>,
}

struct Listener {
    network: Network,
    tcp: TcpListener,
    announce: Announce,
}
impl Listener {
    fn open(network: Network) -> io::Result<Self> {
        let tcp = TcpListener::bind((network.ip, 0))?;
        tcp.set_nonblocking(true)?;
        let announce = Announce::bind(network, tcp.local_addr()?.port())?;
        Ok(Self {
            network,
            tcp,
            announce,
        })
    }
}

pub struct Service {
    pub snapshots: Arc<p::Latest<Snapshot>>,
    pub incoming: Arc<p::Latest<Incoming>>,
    lease: Option<fs::File>,
    busy: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}
impl Service {
    pub fn open(ctx: &Context, dir: &Path) -> Self {
        // Relay allows additional windows for manual loopback transfers.
        let lease = fs::File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join("nearby.lock"))
            .ok()
            .filter(|f| f.try_lock().is_ok());
        Self {
            snapshots: p::Latest::new(ctx),
            incoming: p::Latest::new(ctx),
            lease,
            busy: Arc::default(),
            stop: Arc::default(),
            worker: None,
        }
    }
    pub fn primary(&self) -> bool {
        self.lease.is_some()
    }
    pub fn restore(&mut self, dir: &Path) -> Result<Option<Sharing>> {
        if !self.primary() {
            return Ok(None);
        }
        let saved = Sharing::load(dir)?;
        let identity = if let Some(prefs) = &saved {
            Some((prefs.name.clone(), Arc::new(Identity::create(false)?)))
        } else {
            None
        };
        self.restart(identity);
        Ok(saved)
    }
    pub fn set_busy(&self, busy: bool) {
        if let Some(worker) = &self.worker
            && self.busy.swap(busy, Ordering::AcqRel) != busy
        {
            worker.thread().unpark();
        }
    }
    pub fn restart(&mut self, sharing: Option<(String, Arc<Identity>)>) {
        if !self.primary() {
            return;
        }
        self.shutdown();
        self.snapshots.take();
        self.incoming.take();
        self.stop.store(false, Ordering::Release);
        self.busy.store(false, Ordering::Release);
        let (out, offers) = (self.snapshots.clone(), self.incoming.clone());
        let (shutdown, occupied) = (self.stop.clone(), self.busy.clone());
        self.worker = Some(thread::spawn(move || {
            listen(sharing, &out, &offers, &shutdown, &occupied)
        }));
    }
    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn udp() -> io::Result<UdpSocket> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, lan::DISCOVERY))?;
    socket.set_nonblocking(true)?;
    Ok(socket)
}

fn collect(
    socket: &UdpSocket,
    nets: &[Network],
    own_pin: Option<&crate::tls::Pin>,
    roster: &mut Roster,
    now: Instant,
) -> io::Result<bool> {
    let mut received = false;
    let mut buf = [0; 256];
    for _ in 0..32 {
        match socket.recv_from(&mut buf) {
            Ok((size, SocketAddr::V4(addr))) => {
                roster.observe(nets, own_pin, *addr.ip(), &buf[..size], now);
                received = true;
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
            // Winsock reports truncated datagrams as WSAEMSGSIZE.
            Err(e) if e.raw_os_error() == Some(10040) => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(received)
}

fn listen(
    sharing: Option<(String, Arc<Identity>)>,
    out: &p::Latest<Snapshot>,
    offers: &p::Latest<Incoming>,
    stop: &AtomicBool,
    busy: &AtomicBool,
) {
    let pin = sharing.as_ref().map(|(_, id)| id.pin());
    let mut socket = None;
    let mut nets = Vec::new();
    let mut listeners: Vec<Listener> = Vec::new();
    let mut roster = Roster::default();
    let mut refresh = Instant::now();
    let mut announce = refresh;
    let mut was_busy = false;
    let mut visible = 0;
    let mut issue = None;
    while !stop.load(Ordering::Acquire) {
        let now = Instant::now();
        let mut changed = false;
        if now >= refresh {
            refresh = now + REFRESH;
            issue = None;
            let current = lan::networks().unwrap_or_else(|e| {
                issue = Some(format!("Cannot read networks: {e}"));
                vec![]
            });
            if current != nets {
                nets = current;
                roster = Roster::default();
                listeners.retain(|l| nets.contains(&l.network));
            }
            if socket.is_none() {
                match udp() {
                    Ok(s) => socket = Some(s),
                    Err(e) => issue = Some(format!("Cannot listen on UDP {}: {e}", lan::DISCOVERY)),
                }
            }
            if sharing.is_some() && socket.is_some() {
                for &net in &nets {
                    if !listeners.iter().any(|l| l.network == net) {
                        match Listener::open(net) {
                            Ok(listener) => listeners.push(listener),
                            Err(e) => issue = Some(format!("Cannot listen on {}: {e}", net.ip)),
                        }
                    }
                }
            } else {
                listeners.clear();
            }
            announce = now;
            changed = true;
        }
        let count = roster.devices().len();
        roster.expire(now);
        changed |= count != roster.devices().len();
        if let Some(s) = &socket {
            match collect(s, &nets, pin.as_ref(), &mut roster, now) {
                Ok(received) => changed |= received,
                Err(e) => {
                    socket = None;
                    listeners.clear();
                    visible = 0;
                    issue = Some(format!("Discovery interrupted: {e}"));
                    changed = true;
                }
            }
        }
        if let (Some((name, identity)), Some(pin)) = (&sharing, &pin) {
            for listener in &listeners {
                if let Ok((stream, SocketAddr::V4(peer))) = listener.tcp.accept()
                    && listener.network.contains(*peer.ip())
                    && !nets.iter().any(|net| net.ip == *peer.ip())
                    && !busy.swap(true, Ordering::AcqRel)
                {
                    offers.post(Incoming {
                        stream,
                        identity: identity.clone(),
                    });
                }
            }
            let occupied = busy.load(Ordering::Acquire);
            if now >= announce || occupied != was_busy {
                was_busy = occupied;
                announce = now + INTERVAL;
                visible = 0;
                for listener in &listeners {
                    match listener.announce.advertise(name, pin, occupied) {
                        Ok(()) => visible += 1,
                        Err(e) => {
                            issue = Some(format!("Cannot announce on {}: {e}", listener.network.ip))
                        }
                    }
                }
                changed = true;
            }
        }
        if changed {
            out.post(Snapshot {
                roster: roster.clone(),
                networks: nets.len(),
                visible,
                issue: issue.clone(),
            });
        }
        thread::park_timeout(Duration::from_millis(150));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::batch::fixture;

    #[test]
    fn only_one_window_owns_nearby_preferences_and_listeners() {
        let dir = fixture();
        let ctx = Context::default();
        let first = Service::open(&ctx, dir.path());
        assert!(first.primary());
        let second = Service::open(&ctx, dir.path());
        assert!(!second.primary());
        drop(first);
        assert!(Service::open(&ctx, dir.path()).primary());
    }

    #[test]
    fn opt_in_survives_restart_but_missing_destinations_and_invalid_settings_fail_closed() {
        let dir = fixture();
        let destination = fixture();
        let prefs = Sharing {
            name: "Office PC".into(),
            folder: destination.path().into(),
        };
        assert_eq!(Sharing::load(dir.path()).unwrap(), None);
        prefs.save(dir.path()).unwrap();
        assert_eq!(Sharing::load(dir.path()).unwrap().as_ref(), Some(&prefs));
        drop(destination);
        assert!(Sharing::load(dir.path()).is_err());
        fs::write(dir.path().join(PREFS), b"{}").unwrap();
        assert!(Sharing::load(dir.path()).is_err());
        Sharing::forget(dir.path()).unwrap();
        assert_eq!(Sharing::load(dir.path()).unwrap(), None);
    }
}
