use crate::tls::Pin;
use anyhow::{Result, ensure};
use if_addrs::IfAddr;
use std::{
    io,
    net::{Ipv4Addr, SocketAddrV4, UdpSocket},
    time::{Duration, Instant},
};

pub const MAGIC: &[u8; 8] = b"RELAYv1\n";
pub const NEARBY: &[u8; 8] = b"RELAYv2\n";
pub const DISCOVERY: u16 = 45439;
pub const MAX_NAME: usize = 32;
const EXPIRY: Duration = Duration::from_secs(6);
const MAX_DEVICES: usize = 32;

pub fn local(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local() || ip.is_loopback()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Network {
    pub ip: Ipv4Addr,
    mask: Ipv4Addr,
    broadcast: Ipv4Addr,
}
impl Network {
    fn new(ip: Ipv4Addr, prefix: u8) -> Option<Self> {
        if !local(ip) || ip.is_loopback() || !(8..=30).contains(&prefix) {
            return None;
        }
        // Windows can list the host /32 before the on-link prefix.
        let mask = Ipv4Addr::from(u32::MAX << (32 - prefix));
        let broadcast = ip | !mask;
        (ip != broadcast && ip != ip & mask).then_some(Self {
            ip,
            mask,
            broadcast,
        })
    }
    pub fn contains(self, ip: Ipv4Addr) -> bool {
        local(ip)
            && !ip.is_loopback()
            && ip != self.ip
            && ip != self.broadcast
            && ip != self.ip & self.mask
            && ip & self.mask == self.ip & self.mask
    }
}

pub fn networks() -> io::Result<Vec<Network>> {
    let mut result = Vec::new();
    for nic in if_addrs::get_if_addrs()? {
        if nic.is_oper_up()
            && let IfAddr::V4(addr) = nic.addr
            && let Some(net) = Network::new(addr.ip, addr.prefixlen)
        {
            result.push(net);
        }
    }
    result.sort_unstable_by_key(|a| (a.ip.is_link_local(), a.ip));
    result.dedup_by_key(|a| a.ip);
    Ok(result)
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
    port: u16,
}
impl Announce {
    pub fn new(ip: Ipv4Addr, port: u16) -> Option<Self> {
        let network = networks().ok()?.into_iter().find(|net| net.ip == ip)?;
        Self::bind(network, port).ok()
    }
    pub fn bind(network: Network, port: u16) -> io::Result<Self> {
        let socket = UdpSocket::bind((network.ip, 0))?;
        socket.set_broadcast(true)?;
        socket.set_ttl(1)?;
        Ok(Self {
            socket,
            destination: SocketAddrV4::new(network.broadcast, DISCOVERY),
            port,
        })
    }
    pub fn send(&self) {
        let message = [MAGIC.as_slice(), &self.port.to_be_bytes()].concat();
        let _ = self.socket.send_to(&message, self.destination);
    }
    pub fn advertise(&self, name: &str, pin: &Pin, busy: bool) -> io::Result<()> {
        let message = beacon(self.port, name, pin, busy);
        self.socket.send_to(&message, self.destination)?;
        Ok(())
    }
}

pub fn valid_name(name: &str) -> bool {
    (1..=MAX_NAME).contains(&name.len())
        && name.trim() == name
        && name.chars().any(char::is_alphanumeric)
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || " ._-".contains(c))
}

fn beacon(port: u16, name: &str, pin: &Pin, busy: bool) -> Vec<u8> {
    [
        NEARBY.as_slice(),
        &port.to_be_bytes(),
        pin,
        &[u8::from(busy)],
        name.as_bytes(),
    ]
    .concat()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub addr: SocketAddrV4,
    pub name: String,
    pub pin: Option<Pin>,
    pub busy: bool,
}
impl Device {
    // Use the datagram source, never an address supplied in its payload.
    fn parse(ip: Ipv4Addr, data: &[u8]) -> Option<Self> {
        let port = u16::from_be_bytes(data.get(8..10)?.try_into().ok()?);
        if port == 0 {
            return None;
        }
        let addr = SocketAddrV4::new(ip, port);
        if data.len() == 10 && data.starts_with(MAGIC) {
            return Some(Self {
                addr,
                name: "Invitation".into(),
                pin: None,
                busy: false,
            });
        }
        if !data.starts_with(NEARBY) || *data.get(42)? > 1 {
            return None;
        }
        let name = std::str::from_utf8(&data[43..]).ok()?;
        valid_name(name).then(|| Self {
            addr,
            name: name.to_owned(),
            pin: Some(data[10..42].try_into().unwrap()),
            busy: data[42] == 1,
        })
    }
}

#[derive(Clone, Debug)]
pub struct Sighting {
    pub device: Device,
    pub first: Instant,
    last: Instant,
}
impl Sighting {
    pub fn new(device: Device, now: Instant) -> Self {
        Self {
            device,
            first: now,
            last: now,
        }
    }
}

#[derive(Clone, Default)]
pub struct Roster(Vec<Sighting>);
impl Roster {
    pub fn devices(&self) -> &[Sighting] {
        &self.0
    }
    pub fn available(&self, device: &Device, now: Instant) -> bool {
        !device.busy
            && self
                .0
                .iter()
                .any(|s| s.device == *device && now.duration_since(s.last) < EXPIRY)
    }
    pub fn expire(&mut self, now: Instant) {
        self.0.retain(|s| now.duration_since(s.last) < EXPIRY);
    }
    pub fn observe(
        &mut self,
        nets: &[Network],
        own_pin: Option<&Pin>,
        source: Ipv4Addr,
        data: &[u8],
        now: Instant,
    ) {
        if nets.iter().any(|net| net.ip == source) || !nets.iter().any(|net| net.contains(source)) {
            return;
        }
        let Some(device) = Device::parse(source, data) else {
            return;
        };
        if device.pin.is_some() && device.pin.as_ref() == own_pin {
            return;
        }
        if let Some(sighting) = self.0.iter_mut().find(|s| {
            if device.pin.is_some() {
                s.device.pin == device.pin
            } else {
                s.device.pin.is_none() && s.device.addr == device.addr
            }
        }) {
            // One PC may be visible on Ethernet and Wi-Fi. Keep a live route stable.
            if sighting.device.addr.ip() == device.addr.ip()
                || now.duration_since(sighting.last) > EXPIRY / 2
            {
                sighting.device = device;
                sighting.last = now;
            }
            return;
        }
        self.0.retain(|s| s.device.addr != device.addr);
        if self.0.len() < MAX_DEVICES {
            self.0.push(Sighting::new(device, now));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const NET: Network = Network {
        ip: Ipv4Addr::new(192, 168, 1, 2),
        mask: Ipv4Addr::new(255, 255, 255, 0),
        broadcast: Ipv4Addr::new(192, 168, 1, 255),
    };
    const PEER: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 3);

    #[test]
    fn announces_only_on_usable_local_subnets() {
        let net = Network::new(Ipv4Addr::new(172, 19, 7, 2), 21).unwrap();
        assert_eq!(net.broadcast, Ipv4Addr::new(172, 19, 7, 255));
        assert!(net.contains(Ipv4Addr::new(172, 19, 0, 90)));
        assert!(!net.contains(Ipv4Addr::new(172, 19, 8, 1)));
        for (ip, prefix) in [
            (PEER, 0),
            (PEER, 31),
            (PEER, 32),
            (NET.broadcast, 24),
            (Ipv4Addr::LOCALHOST, 8),
            (Ipv4Addr::new(203, 0, 113, 4), 24),
        ] {
            assert!(Network::new(ip, prefix).is_none());
        }
    }

    #[test]
    fn live_announcements_update_one_entry_from_ready_to_busy_and_back() {
        let receiver = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        receiver
            .set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        let announcer = Announce {
            socket: UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap(),
            destination: SocketAddrV4::new(
                Ipv4Addr::LOCALHOST,
                receiver.local_addr().unwrap().port(),
            ),
            port: 50221,
        };
        let pin = crate::tls::Identity::create(false).unwrap().pin();
        let mut roster = Roster::default();
        let mut packet = [0; 256];
        for busy in [false, true, false] {
            // Like the live service, repeat the beacon if UDP drops a packet.
            let deadline = Instant::now() + Duration::from_secs(3);
            let n = loop {
                announcer.advertise("Studio PC", &pin, busy).unwrap();
                match receiver.recv_from(&mut packet) {
                    Ok((n, _)) => break n,
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                        ) && Instant::now() < deadline => {}
                    Err(e) => panic!("No Relay announcement: {e}"),
                }
            };
            let now = Instant::now();
            // Keep packets on loopback, then model the address of a second PC.
            roster.observe(&[NET], None, PEER, &packet[..n], now);
            assert_eq!(roster.devices().len(), 1);
            let device = &roster.devices()[0].device;
            assert_eq!(device.addr, SocketAddrV4::new(PEER, 50221));
            assert_eq!(device.pin, Some(pin));
            assert_eq!(device.busy, busy);
            assert_eq!(roster.available(device, now), !busy);
        }
    }

    #[test]
    fn radar_filters_local_off_link_and_invalid_announcements() {
        let mut roster = Roster::default();
        let now = Instant::now();
        let bytes = beacon(50223, "Studio", &[5; 32], false);
        for ip in [
            NET.ip,
            NET.broadcast,
            Ipv4Addr::LOCALHOST,
            Ipv4Addr::new(192, 168, 2, 4),
            Ipv4Addr::new(192, 168, 1, 0),
            Ipv4Addr::new(203, 0, 113, 1),
        ] {
            roster.observe(&[NET], None, ip, &bytes, now);
        }
        roster.observe(&[NET], Some(&[5; 32]), PEER, &bytes, now);
        for n in 0..=43 {
            roster.observe(&[NET], None, PEER, &bytes[..n], now);
        }
        for name in [
            "",
            "Too\nmany",
            "\u{202e}PC",
            " ",
            &"a".repeat(MAX_NAME + 1),
        ] {
            roster.observe(
                &[NET],
                None,
                PEER,
                &beacon(50223, name, &[5; 32], false),
                now,
            );
        }
        roster.observe(&[NET], None, PEER, &beacon(0, "PC", &[1; 32], false), now);
        assert!(roster.devices().is_empty());
        roster.observe(
            &[NET],
            None,
            PEER,
            &[MAGIC.as_slice(), &50100u16.to_be_bytes()].concat(),
            now,
        );
        assert!(roster.devices()[0].device.pin.is_none());
    }

    #[test]
    fn device_selection_never_follows_a_name_route_or_key_change() {
        let mut roster = Roster::default();
        let now = Instant::now();
        let other = Ipv4Addr::new(192, 168, 1, 4);
        let bytes = beacon(50000, "Office", &[1; 32], false);
        for ip in [PEER, PEER, other] {
            roster.observe(&[NET], None, ip, &bytes, now);
        }
        assert_eq!(roster.devices().len(), 1);
        let selected = roster.devices()[0].device.clone();
        assert_eq!(selected.addr, SocketAddrV4::new(PEER, 50000));
        assert!(roster.available(&selected, now));
        roster.observe(
            &[NET],
            None,
            other,
            &beacon(50002, "Office", &[2; 32], false),
            now,
        );
        assert_eq!(roster.devices().len(), 2);
        roster.observe(
            &[NET],
            None,
            PEER,
            &beacon(50000, "Office", &[1; 32], true),
            now,
        );
        assert!(!roster.available(&selected, now));
        roster.observe(
            &[NET],
            None,
            PEER,
            &beacon(50000, "Office", &[3; 32], false),
            now,
        );
        assert!(!roster.available(&selected, now));
        assert_eq!(roster.devices().len(), 2);
        assert!(!roster.available(&roster.devices()[0].device, now + EXPIRY));
        roster.expire(now + EXPIRY);
        assert!(roster.devices().is_empty());
    }
}
