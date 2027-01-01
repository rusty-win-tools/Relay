use super::{BLOCK, Offer, exchange};
use anyhow::{Context, Result, ensure};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Method, Request, Response, body::Bytes, body::Incoming, header, server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use qrcode::{Color, QrCode};
use rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer, version::TLS13};
use rusty_relay_engine::{
    batch, lan,
    transfer::{Link, Receipt, Stage},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    convert::Infallible,
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinSet,
    time::timeout,
};
use tokio_rustls::TlsAcceptor;

#[cfg(test)]
mod tests;

const REQUEST: Duration = Duration::from_secs(20);
const INVITATION: Duration = Duration::from_secs(300);
type Reply = Response<Full<Bytes>>;

fn reply(status: u16, mime: &'static str, data: impl Into<Bytes>) -> Reply {
    Response::builder().status(status)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "no-store, no-transform")
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "same-origin")
        .header("Cross-Origin-Resource-Policy", "same-origin")
        .header("Content-Security-Policy", "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'")
        .body(Full::new(data.into())).expect("static headers")
}

fn empty(status: u16) -> Reply {
    reply(status, "text/plain", Bytes::new())
}

async fn route(gate: &Gate, peer: SocketAddr, request: Request<Incoming>) -> Result<Reply, u16> {
    let (parts, body) = request.into_parts();
    let headers = &parts.headers;
    let get = |name: header::HeaderName| {
        let mut values = headers.get_all(name).iter();
        let first = values.next()?.to_str().ok()?;
        values.next().is_none().then_some(first)
    };
    if get(header::HOST) != Some(&gate.authority)
        || parts.uri.authority().is_some()
        || parts.uri.query().is_some()
        || headers.contains_key(header::TRANSFER_ENCODING)
        || headers.contains_key(header::CONTENT_ENCODING)
    {
        return Err(400);
    }
    let path = parts.uri.path();
    let len = get(header::CONTENT_LENGTH)
        .unwrap_or("0")
        .parse::<usize>()
        .map_err(|_| 400u16)?;
    if parts.method == Method::GET && len == 0 {
        return match path {
            "/" => Ok(reply(
                200,
                "text/html; charset=utf-8",
                include_str!("share.html"),
            )),
            "/share.css" => Ok(reply(
                200,
                "text/css; charset=utf-8",
                include_str!("share.css"),
            )),
            "/share.js" => Ok(reply(
                200,
                "text/javascript; charset=utf-8",
                include_str!("share.js"),
            )),
            _ => Err(404),
        };
    }
    if parts.method != Method::POST
        || get(header::ORIGIN).and_then(|v| v.strip_prefix("https://")) != Some(&gate.authority)
    {
        return Err(403);
    }
    let join = path == "/join";
    let required = if join {
        &gate.invitation
    } else {
        &gate.session
    };
    if get(header::AUTHORIZATION) != Some(required.as_str()) {
        return Err(403);
    }
    let max = match path {
        "/offer" => batch::MAX_MANIFEST,
        p if p.starts_with("/write/") => BLOCK,
        _ => 0,
    };
    if len > max || path.len() > 64 {
        return Err(413);
    }
    let data = Limited::new(body, len)
        .collect()
        .await
        .map_err(|_| 400u16)?
        .to_bytes();
    if data.len() != len {
        return Err(400);
    }
    if join && gate.claimed.swap(true, Ordering::AcqRel) {
        return Err(410);
    }
    let (response, wait) = oneshot::channel();
    let call = Call {
        path: path.to_owned(),
        body: data,
        peer,
        response,
        digest: get(header::HeaderName::from_static("x-relay-sha256")).map(str::to_owned),
    };
    gate.tx.try_send(call).map_err(|_| 409u16)?;
    wait.await.map_err(|_| 409)
}

pub(super) fn secret() -> Result<String> {
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes).context("Could not generate a private invitation.")?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

pub struct Host {
    listener: TcpListener,
    network: Option<lan::Network>,
    acceptor: TlsAcceptor,
    invitation: String,
}

struct Gate {
    authority: String,
    invitation: String,
    claimed: AtomicBool,
    session: String,
    tx: mpsc::Sender<Call>,
}

pub(super) struct Call {
    pub peer: SocketAddr,
    pub path: String,
    pub body: Bytes,
    pub digest: Option<String>,
    response: oneshot::Sender<Reply>,
}

impl Call {
    pub fn reply(self, status: u16, value: Value) -> Result<()> {
        self.send(reply(status, "application/json", value.to_string()))
    }

    pub fn block(self, data: Vec<u8>) -> Result<()> {
        let digest = format!("{:x}", Sha256::digest(&data));
        let mut response = reply(200, "application/octet-stream", data);
        response
            .headers_mut()
            .insert("x-relay-sha256", digest.parse()?);
        self.send(response)
    }

    fn send(self, mut response: Reply) -> Result<()> {
        if matches!(self.path.as_str(), "/ack" | "/cancel") {
            response.headers_mut().insert(
                header::CONNECTION,
                header::HeaderValue::from_static("close"),
            );
        }
        ensure!(
            self.response.send(response).is_ok(),
            "Browser disconnected."
        );
        Ok(())
    }
}

impl Host {
    pub fn open(ip: Ipv4Addr) -> Result<(Self, Value)> {
        #[cfg(test)]
        ensure!(ip == Ipv4Addr::LOCALHOST, "Tests only run on loopback.");
        let network = lan::networks()?.into_iter().find(|n| n.ip == ip);
        ensure!(
            network.is_some() || ip == Ipv4Addr::LOCALHOST,
            "Select a connected private IPv4 adapter."
        );
        let listener = TcpListener::bind((ip, 0))?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let cert = rcgen::generate_simple_self_signed(vec![ip.to_string()])?;
        let fingerprint = format!("{:X}", Sha256::digest(cert.cert.der()));
        let key = PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der());
        let config = ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_protocol_versions(&[&TLS13])?
        .with_no_client_auth()
        .with_single_cert(vec![cert.cert.der().clone()], key.into())?;
        let invitation = secret()?;
        let url = format!("https://{address}/#{invitation}");
        let qr = QrCode::new(url.as_bytes())
            .map_err(|_| anyhow::anyhow!("Could not encode the invitation."))?;
        let modules: String = qr
            .to_colors()
            .iter()
            .map(|c| if *c == Color::Dark { '1' } else { '0' })
            .collect();
        let card = json!({"url":url,"fingerprint":fingerprint,"size":qr.width(),"modules":modules});
        Ok((
            Self {
                listener,
                network,
                acceptor: TlsAcceptor::from(Arc::new(config)),
                invitation,
            },
            card,
        ))
    }

    pub fn run(self, link: &Link<'_>, offer: Offer) -> Result<Receipt> {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(self.serve(link, offer))
    }

    async fn serve(self, link: &Link<'_>, offer: Offer) -> Result<Receipt> {
        let endpoint = self.listener.local_addr()?;
        let listener = tokio::net::TcpListener::from_std(self.listener)?;
        let (tx, rx) = mpsc::channel(2);
        let session = secret()?;
        let gate = Arc::new(Gate {
            authority: endpoint.to_string(),
            invitation: format!("Bearer {}", self.invitation),
            claimed: AtomicBool::new(false),
            session: format!("Bearer {session}"),
            tx,
        });
        let expires = Instant::now() + INVITATION;
        (link.update)(Stage::Listening {
            endpoint,
            code: String::new(),
            nearby: false,
            expires,
        });
        let mut work = std::pin::pin!(exchange(link, offer, rx, session, expires));
        let mut sockets = JoinSet::new();
        let (stop, _) = watch::channel(());
        let mut verify = tokio::time::interval(Duration::from_secs(5));
        let result = loop {
            tokio::select! {
                result = &mut work => break result,
                _ = verify.tick(), if self.network.is_some() => {
                    if let Some(network) = self.network {
                        ensure!(lan::networks()?.contains(&network), "Network changed. Start a fresh invitation.");
                    }
                },
                _ = sockets.join_next(), if !sockets.is_empty() => {},
                connection = listener.accept() => {
                    let (stream, peer) = connection?;
                    let IpAddr::V4(ip) = peer.ip() else { continue };
                    if sockets.len() >= 8 || !self.network.map_or(ip.is_loopback(), |n| n.contains(ip)) {
                        continue;
                    }
                    let _ = stream.set_nodelay(true);
                    let acceptor = self.acceptor.clone();
                    let access = gate.clone();
                    let mut shutdown = stop.subscribe();
                    sockets.spawn(async move {
                        let Ok(Ok(tls)) = timeout(REQUEST, acceptor.accept(stream)).await else { return };
                        let handler = service_fn(move |request| {
                            let access = access.clone();
                            async move {
                                let response = timeout(REQUEST, route(&access, peer, request)).await
                                    .unwrap_or(Err(408)).unwrap_or_else(empty);
                                Ok::<_, Infallible>(response)
                            }
                        });
                        let mut http = std::pin::pin!(http1::Builder::new().timer(TokioTimer::new())
                            .header_read_timeout(REQUEST).max_headers(48).max_buf_size(32 * 1024)
                            .serve_connection(TokioIo::new(tls), handler));
                        tokio::select! {
                            biased;
                            _ = &mut http => (),
                            _ = shutdown.changed() => {
                                http.as_mut().graceful_shutdown();
                                let _ = http.await;
                            }
                        }
                    });
                }
            }
        };
        let _ = stop.send(());
        // Keep the Windows listening socket alive through the last TLS write.
        let _ = timeout(Duration::from_secs(1), async {
            while sockets.join_next().await.is_some() {}
        })
        .await;
        drop(listener);
        result
    }
}
