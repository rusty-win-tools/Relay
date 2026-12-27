use anyhow::{Result, ensure};
use if_addrs::IfAddr;
use std::{
    collections::BTreeSet,
    io,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub const MAGIC: &[u8; 8] = b"RELAYv1\n";
const DISCOVERY: u16 = 45439;
pub fn local(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local() || ip.is_loopback()
}
pub fn adapter_ips() -> Vec<Ipv4Addr> {
    let mut ips = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|nic| match nic.addr {
            IfAddr::V4(v4) if local(v4.ip) && !v4.ip.is_loopback() => Some(v4.ip),
            _ => None,
        })
        .collect::<Vec<_>>();
    ips.sort_unstable_by_key(|ip| (ip.is_link_local(), *ip));
    ips.dedup();
    ips.push(Ipv4Addr::LOCALHOST);
    ips
}
pub fn endpoint(s: &str) -> Result<SocketAddrV4> {
    let addr = s
        .trim()
        .parse::<SocketAddrV4>()
        .map_err(|_| anyhow::anyhow!("Enter the IPv4 address and port from Receive."))?;
    ensure!(
        local(*addr.ip()) && addr.port() != 0,
        "Use a local IPv4 address with a valid port."
    );
    Ok(addr)
}
pub struct Announce {
    socket: UdpSocket,
    destination: SocketAddrV4,
    message: [u8; 10],
}
impl Announce {
    pub fn new(ip: Ipv4Addr, port: u16) -> Option<Self> {
        if ip.is_loopback() {
            return None;
        }
        let broadcast =
            if_addrs::get_if_addrs()
                .ok()?
                .into_iter()
                .find_map(|nic| match nic.addr {
                    IfAddr::V4(a) if a.ip == ip && a.prefixlen < 31 => a.broadcast,
                    _ => None,
                })?;
        let socket = UdpSocket::bind((ip, 0)).ok()?;
        socket.set_broadcast(true).ok()?;
        let mut message = [0; 10];
        message[..8].copy_from_slice(MAGIC);
        message[8..].copy_from_slice(&port.to_be_bytes());
        Some(Self {
            socket,
            destination: SocketAddrV4::new(broadcast, DISCOVERY),
            message,
        })
    }
    pub fn send(&self) {
        let _ = self.socket.send_to(&self.message, self.destination);
    }
}
pub fn nearby(cancel: &AtomicBool) -> Result<Vec<SocketAddrV4>> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, DISCOVERY))?;
    socket.set_read_timeout(Some(Duration::from_millis(220)))?;
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut peers = BTreeSet::new();
    let mut data = [0; 64];
    while Instant::now() < deadline && peers.len() < 32 {
        ensure!(!cancel.load(Ordering::Relaxed), "Cancelled.");
        match socket.recv_from(&mut data) {
            Ok((10, SocketAddr::V4(address))) if local(*address.ip()) && &data[..8] == MAGIC => {
                let port = u16::from_be_bytes([data[8], data[9]]);
                if port > 0 {
                    peers.insert(SocketAddrV4::new(*address.ip(), port));
                }
            }
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(peers.into_iter().collect())
}
