use crate::lan::{MAGIC, NEARBY};
use anyhow::{Result, ensure};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName},
    version::TLS13,
};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    net::TcpStream,
    sync::Arc,
};
const NAME: &str = "relay.local";
const LABEL: &[u8] = b"EXPORTER-Relay-v1-comparison";
const MAX_CERT: usize = 8192;
pub const RESUME: &[u8] = b"relay-resume-v1";
type Client = StreamOwned<ClientConnection, TcpStream>;
type Server = StreamOwned<ServerConnection, TcpStream>;

pub type Pin = [u8; 32];

#[derive(Clone, Copy)]
pub enum Check<'a> {
    Invitation(&'a str),
    Nearby(&'a Pin),
}

fn format(bytes: &[u8]) -> String {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| format!("{:04X}", u16::from_be_bytes(*b)))
        .collect::<Vec<_>>()
        .join("-")
}
fn fingerprint(der: &[u8]) -> String {
    format(&Sha256::digest(der)[..8])
}
pub fn normalize(code: &str) -> String {
    code.chars()
        .filter(|&c| c != '-' && !c.is_whitespace())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}
pub fn write_frame(stream: &mut impl Write, bytes: &[u8]) -> Result<()> {
    stream.write_all(&u32::try_from(bytes.len())?.to_be_bytes())?;
    stream.write_all(bytes)?;
    stream.flush()?;
    Ok(())
}
pub fn read_frame(stream: &mut impl Read, max: usize) -> Result<Vec<u8>> {
    let mut prefix = [0; 4];
    stream.read_exact(&mut prefix)?;
    let size = u32::from_be_bytes(prefix) as usize;
    ensure!((1..=max).contains(&size), "Unexpected message size.");
    let mut bytes = vec![0; size];
    stream.read_exact(&mut bytes)?;
    Ok(bytes)
}
pub struct Identity {
    config: Arc<ServerConfig>,
    der: CertificateDer<'static>,
    pub code: String,
}
impl Identity {
    pub fn create(resume: bool) -> Result<Self> {
        let cert = rcgen::generate_simple_self_signed(vec![NAME.to_owned()])?;
        let der = cert.cert.der().clone();
        let code = fingerprint(der.as_ref());
        let key = PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der());
        let mut config = ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_protocol_versions(&[&TLS13])?
        .with_no_client_auth()
        .with_single_cert(vec![der.clone()], key.into())?;
        if resume {
            config.alpn_protocols.push(RESUME.to_vec());
        }
        Ok(Self {
            config: Arc::new(config),
            der,
            code,
        })
    }
    pub fn pin(&self) -> Pin {
        Sha256::digest(&self.der).into()
    }
    pub fn accept(&self, mut stream: TcpStream, nearby: bool) -> Result<(Server, String)> {
        let mut hello = [0; 8];
        stream.read_exact(&mut hello)?;
        ensure!(
            &hello == if nearby { NEARBY } else { MAGIC },
            "This is not a compatible Relay sender."
        );
        write_frame(&mut stream, self.der.as_ref())?;
        let mut conn = ServerConnection::new(self.config.clone())?;
        while conn.is_handshaking() {
            conn.complete_io(&mut stream)?;
        }
        let comparison = conn.export_keying_material([0; 4], LABEL, None)?;
        Ok((StreamOwned::new(conn, stream), format(&comparison)))
    }
}
pub fn connect(mut stream: TcpStream, check: Check<'_>, resume: bool) -> Result<(Client, String)> {
    stream.write_all(match check {
        Check::Invitation(_) => MAGIC,
        Check::Nearby(_) => NEARBY,
    })?;
    let der = read_frame(&mut stream, MAX_CERT)?;
    match check {
        Check::Invitation(code) => ensure!(
            normalize(&fingerprint(&der)) == normalize(code),
            "Receiver code mismatch. No file names or contents were sent."
        ),
        Check::Nearby(pin) => ensure!(
            Sha256::digest(&der).as_slice() == pin,
            "The nearby device changed. Select it again. No file names or contents were sent."
        ),
    }
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(der))?;
    let mut config = ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_protocol_versions(&[&TLS13])?
    .with_root_certificates(roots)
    .with_no_client_auth();
    if resume {
        config.alpn_protocols.push(RESUME.to_vec());
    }
    let mut conn = ClientConnection::new(Arc::new(config), ServerName::try_from(NAME)?)?;
    while conn.is_handshaking() {
        conn.complete_io(&mut stream)?;
    }
    let comparison = conn.export_keying_material([0; 4], LABEL, None)?;
    Ok((StreamOwned::new(conn, stream), format(&comparison)))
}
