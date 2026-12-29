mod allowlist;

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use detached_server::{
    ADMISSION_DOMAIN, ADMISSION_PATH, ALLOWLIST_DOMAIN, ALLOWLIST_PATH, AllowlistRequest,
    ENROLL_DOMAIN, ENROLL_PATH, IDENTITY_PATH, Identity, Signed, enrollment_code,
};
use futures_util::StreamExt;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Body, Bytes, Incoming};
use hyper::header::{CACHE_CONTROL, CONNECTION, CONTENT_TYPE, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::{Service, service_fn};
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use iroh_relay::http::{RELAY_PROBE_RELATIVE_PATH, RELAY_RELATIVE_PATH};
use iroh_relay::server::http_server::{BytesBody, RelayServiceWithNotify};
use iroh_relay::server::streams::MaybeTlsStream;
use iroh_relay::server::{Handlers, Metrics, QuicConfig, RelayService, Server, ServerConfig};
use iroh_relay::{
    KeyCache,
    defaults::{DEFAULT_KEY_CACHE_CAPACITY, DEFAULT_RELAY_QUIC_PORT},
};
use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::Notify;
use tokio::time::{Instant, interval, timeout};
use tokio_rustls_acme::{AcmeConfig, caches::DirCache};

use allowlist::{Allowlist, now, private_dir};

const HANDSHAKE: Duration = Duration::from_secs(15);
#[cfg(target_os = "linux")]
const EAFNOSUPPORT: i32 = 97;
#[cfg(not(target_os = "linux"))]
const EAFNOSUPPORT: i32 = 47;

const USAGE: &str = "Usage: detached-server --domain <DOMAIN> [--state-directory <PATH>]";

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Option<(String, PathBuf)>> {
    let mut domain = None;
    let mut state_directory = PathBuf::from("/var/lib/detached-server");
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        if let Some(value) = arg.strip_prefix("--domain=") {
            domain = Some(value.into());
        } else if let Some(value) = arg.strip_prefix("--state-directory=") {
            state_directory = PathBuf::from(value);
        } else {
            match arg.as_str() {
                "-h" | "--help" => {
                    println!("{USAGE}");
                    return Ok(None);
                }
                "-V" | "--version" => {
                    println!("detached-server {}", env!("CARGO_PKG_VERSION"));
                    return Ok(None);
                }
                "--domain" => domain = Some(iter.next().context("Missing value for --domain")?),
                "--state-directory" => {
                    state_directory =
                        PathBuf::from(iter.next().context("Missing value for --state-directory")?);
                }
                _ => anyhow::bail!("Unknown argument: {arg}\n{USAGE}"),
            }
        }
    }
    let Some(domain) = domain else {
        anyhow::bail!("Missing --domain\n{USAGE}");
    };
    Ok(Some((domain.to_ascii_lowercase(), state_directory)))
}

#[tokio::main]
async fn main() -> Result<()> {
    let Some((domain, state_directory)) = parse_args(std::env::args().skip(1))? else {
        return Ok(());
    };
    let domain = domain.as_str();
    ensure!(
        domain.contains('.')
            && rustls::pki_types::DnsName::try_from(domain).is_ok()
            && domain.parse::<IpAddr>().is_err(),
        "Expected a DNS domain"
    );

    let (listener, bind_ip) = listen_on(443).context("Bind TCP 443")?;
    let (allowlist, code) = Allowlist::open(&state_directory)?;
    let app = Arc::new(Relay::new(allowlist));
    println!("Relay: https://{domain}");
    println!("Fingerprint: {}", app.identity.fingerprint.join(" · "));
    if let Some(code) = code {
        println!("Enrollment code: {}", enrollment_code(domain, &code));
    }

    let cache = state_directory.join("acme");
    private_dir(&cache)?;
    let mut acme = AcmeConfig::new_with_crypto_provider(
        [domain],
        Arc::new(rustls::crypto::ring::default_provider()),
    )
    .directory_lets_encrypt(true)
    .cache(DirCache::new(cache))
    .state();
    let acceptor = acme.acceptor();
    let tls = Arc::new(
        rustls::ServerConfig::builder_with_provider(acme.crypto_provider())
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_cert_resolver(acme.resolver()),
    );
    // QUIC address discovery tells clients their public UDP mapping for port prediction.
    let discovery = spawn_discovery(bind_ip, DEFAULT_RELAY_QUIC_PORT, &tls)
        .await
        .context(format!("Bind UDP {DEFAULT_RELAY_QUIC_PORT}"))?;
    let mut reap = interval(Duration::from_millis(100));
    let mut terminate = signal(SignalKind::terminate())?;
    let interrupt = tokio::signal::ctrl_c();
    tokio::pin!(interrupt);
    loop {
        tokio::select! {
            connection = listener.accept() => {
                let (stream, peer) = match connection {
                    Ok(pair) => pair,
                    Err(error) => {
                        eprintln!("Accept connection: {error}");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    }
                };
                let (app, acceptor, tls) = (app.clone(), acceptor.clone(), tls.clone());
                tokio::spawn(timeout(HANDSHAKE, async move {
                    if let Ok(Some(handshake)) = acceptor.accept(stream).await
                        && let Ok(tls) = handshake.into_stream(tls).await
                    {
                        app.serve(MaybeTlsStream::Tls(tls), peer.ip()).await;
                    }
                }));
            }
            event = acme.next() => match event {
                Some(Ok(_)) => {}
                Some(Err(error)) => eprintln!("Certificate renewal: {error:?}"),
                None => anyhow::bail!("Certificate service stopped"),
            },
            _ = reap.tick() => app.disconnect_revoked(),
            _ = terminate.recv() => break,
            result = &mut interrupt => {
                result?;
                break;
            }
        }
    }
    app.relay.shutdown().await;
    discovery.shutdown().await?;
    Ok(())
}

fn no_ipv6(error: &std::io::Error) -> bool {
    error.raw_os_error() == Some(EAFNOSUPPORT)
}

fn is_no_ipv6_cause(cause: &(dyn std::error::Error + 'static)) -> bool {
    cause.downcast_ref::<std::io::Error>().is_some_and(no_ipv6)
}

fn bind_tcp(port: u16, v6: bool) -> std::io::Result<TcpListener> {
    let (domain, ip) = match v6 {
        true => (Domain::IPV6, IpAddr::V6(Ipv6Addr::UNSPECIFIED)),
        false => (Domain::IPV4, IpAddr::V4(Ipv4Addr::UNSPECIFIED)),
    };
    let addr = SocketAddr::new(ip, port);
    let socket = Socket::new(domain, Type::STREAM, Some(Protocol::TCP))?;
    if v6 {
        socket.set_only_v6(false)?;
    }
    socket.set_reuse_address(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&addr.into())?;
    socket.listen(1024)?;
    TcpListener::from_std(socket.into())
}

fn listen_on(port: u16) -> std::io::Result<(TcpListener, IpAddr)> {
    listen_with(port, |port| bind_tcp(port, true))
}

fn listen_with(
    port: u16,
    try_v6: impl FnOnce(u16) -> std::io::Result<TcpListener>,
) -> std::io::Result<(TcpListener, IpAddr)> {
    match try_v6(port) {
        Ok(listener) => Ok((listener, IpAddr::V6(Ipv6Addr::UNSPECIFIED))),
        Err(error) if no_ipv6(&error) => {
            Ok((bind_tcp(port, false)?, IpAddr::V4(Ipv4Addr::UNSPECIFIED)))
        }
        Err(error) => Err(error),
    }
}

async fn spawn_discovery(ip: IpAddr, port: u16, tls: &rustls::ServerConfig) -> Result<Server> {
    let quic_config = |addr: IpAddr| {
        let mut quic = QuicConfig::new(SocketAddr::new(addr, port));
        quic.server_config = Some(tls.clone());
        let mut config = ServerConfig::default();
        config.quic = Some(quic);
        config
    };
    match Server::spawn(quic_config(ip)).await {
        Ok(server) => Ok(server),
        Err(error) => {
            let error = anyhow::Error::from(error);
            if ip.is_ipv6() && error.chain().any(is_no_ipv6_cause) {
                Server::spawn(quic_config(IpAddr::V4(Ipv4Addr::UNSPECIFIED)))
                    .await
                    .map_err(anyhow::Error::from)
            } else {
                Err(error)
            }
        }
    }
}

struct Relay {
    allowlist: Arc<Allowlist>,
    identity: Identity,
    relay: RelayService,
    admissions: Mutex<Rate>,
}

impl Relay {
    fn new(allowlist: Allowlist) -> Self {
        let identity = Identity::new(allowlist.relay);
        let allowlist = Arc::new(allowlist);
        let relay = RelayService::new(
            Handlers::default(),
            Default::default(),
            None,
            KeyCache::new(DEFAULT_KEY_CACHE_CAPACITY),
            allowlist.clone(),
            Arc::new(Metrics::default()),
        );
        Self {
            allowlist,
            identity,
            relay,
            admissions: Mutex::new(Rate {
                start: Instant::now(),
                total: 0,
                per_ip: HashMap::new(),
            }),
        }
    }

    async fn serve(self: Arc<Self>, tls: MaybeTlsStream, peer: IpAddr) {
        let relay = RelayServiceWithNotify::with_timeout(
            self.relay.clone(),
            Arc::new(Notify::new()),
            HANDSHAKE,
        );
        let service = service_fn(move |request: Request<Incoming>| {
            let (app, relay) = (self.clone(), relay.clone());
            async move {
                if request.uri().path().strip_prefix('/') == Some(RELAY_RELATIVE_PATH) {
                    let response = relay
                        .call(request)
                        .await
                        .unwrap_or_else(|_| empty(StatusCode::INTERNAL_SERVER_ERROR));
                    return Ok::<_, Infallible>(response);
                }
                Ok(app.handle(request, peer).await)
            }
        });
        let _ = http1::Builder::new()
            .serve_connection(TokioIo::new(tls), service)
            .with_upgrades()
            .await;
    }

    async fn handle<B>(self: Arc<Self>, request: Request<B>, peer: IpAddr) -> Response<BytesBody>
    where
        B: Body + Send + 'static,
        B::Data: Send,
        B::Error: Into<Box<dyn std::error::Error + Send + Sync>> + Send,
    {
        let path = request.uri().path();
        if request.method() == Method::GET {
            return match path.strip_prefix('/') {
                Some(RELAY_PROBE_RELATIVE_PATH | "healthz") => empty(StatusCode::OK),
                _ if path == IDENTITY_PATH => json(&self.identity),
                _ => empty(StatusCode::NOT_FOUND),
            };
        }
        if request.method() != Method::POST {
            return empty(StatusCode::NOT_FOUND);
        }
        let path = match path {
            ENROLL_PATH => ENROLL_PATH,
            ALLOWLIST_PATH => ALLOWLIST_PATH,
            ADMISSION_PATH => ADMISSION_PATH,
            _ => return empty(StatusCode::NOT_FOUND),
        };
        if path == ADMISSION_PATH && !self.admissions.lock().unwrap().accept_peer(peer) {
            return empty(StatusCode::TOO_MANY_REQUESTS);
        }
        let limit = if path == ALLOWLIST_PATH {
            256 * 1024
        } else {
            4096
        };
        let request = match Limited::new(request.into_body(), limit).collect().await {
            Ok(body) => body.to_bytes(),
            Err(_) => return empty(StatusCode::BAD_REQUEST),
        };
        let Ok(signed) = serde_json::from_slice(&request) else {
            return empty(StatusCode::BAD_REQUEST);
        };
        tokio::task::spawn_blocking(move || match self.control(path, signed) {
            Ok(response) => response,
            Err(status) => empty(status),
        })
        .await
        .unwrap_or_else(|_| empty(StatusCode::INTERNAL_SERVER_ERROR))
    }

    fn control(
        &self,
        path: &str,
        signed: Signed,
    ) -> std::result::Result<Response<BytesBody>, StatusCode> {
        let relay = self.identity.relay;
        match path {
            ENROLL_PATH => self.allowlist.enroll(
                signed
                    .verify(relay, ENROLL_DOMAIN)
                    .ok_or(StatusCode::FORBIDDEN)?,
            )?,
            ALLOWLIST_PATH => {
                let message = signed
                    .verify(relay, ALLOWLIST_DOMAIN)
                    .ok_or(StatusCode::FORBIDDEN)?;
                let status = matches!(message.body, AllowlistRequest::Status);
                let result = self.allowlist.update(message, now());
                self.disconnect_revoked();
                let snapshot = result?;
                if status {
                    return Ok(json(&snapshot));
                }
            }
            ADMISSION_PATH => {
                let message = signed
                    .verify::<Signed>(relay, ADMISSION_DOMAIN)
                    .ok_or(StatusCode::FORBIDDEN)?;
                let ts = now();
                let grant = self.allowlist.verify_grant(&message.body, ts)?;
                if !self.admissions.lock().unwrap().accept_total() {
                    return Err(StatusCode::TOO_MANY_REQUESTS);
                }
                self.allowlist.reserve_grant(message.endpoint, grant, ts)?;
            }
            _ => return Err(StatusCode::NOT_FOUND),
        }
        Ok(empty(StatusCode::NO_CONTENT))
    }

    fn disconnect_revoked(&self) {
        self.allowlist
            .disconnect_revoked(self.relay.clients(), now());
    }
}

fn rate_key(peer: IpAddr) -> IpAddr {
    match peer {
        IpAddr::V4(ip) => IpAddr::V4(ip),
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => {
                let [a, b, c, d, ..] = ip.segments();
                IpAddr::V6(Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0))
            }
        },
    }
}

struct Rate {
    start: Instant,
    total: usize,
    per_ip: HashMap<IpAddr, usize>,
}

impl Rate {
    fn reset(&mut self) {
        if self.start.elapsed() >= Duration::from_secs(60) {
            self.start = Instant::now();
            self.total = 0;
            self.per_ip.clear();
        }
    }

    fn accept_peer(&mut self, peer: IpAddr) -> bool {
        self.reset();
        let count = self.per_ip.entry(rate_key(peer)).or_default();
        if *count >= 16 {
            return false;
        }
        *count += 1;
        true
    }

    fn accept_total(&mut self) -> bool {
        self.reset();
        if self.total >= 256 {
            return false;
        }
        self.total += 1;
        true
    }
}

fn json(value: &impl serde::Serialize) -> Response<BytesBody> {
    match serde_json::to_vec(value) {
        Ok(body) => {
            let mut response = response(StatusCode::OK, body.into());
            response
                .headers_mut()
                .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            response
        }
        Err(_) => empty(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

fn empty(status: StatusCode) -> Response<BytesBody> {
    response(status, Bytes::new())
}

fn response(status: StatusCode, body: Bytes) -> Response<BytesBody> {
    let mut response = Response::new(Box::new(Full::new(body)) as BytesBody);
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
        .headers_mut()
        .insert(CONNECTION, HeaderValue::from_static("close"));
    response
}

#[cfg(test)]
mod tests;
