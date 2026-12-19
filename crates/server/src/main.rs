mod allowlist;

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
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
use hyper::body::{Bytes, Incoming};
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

const USAGE: &str = "Run an owner-operated iroh relay

Usage: detached-server --domain <DOMAIN> [--state-directory <PATH>]

Options:
  --domain <DOMAIN>
  --state-directory <PATH>  [default: /var/lib/detached-server]
  -h, --help
  -V, --version";

#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
struct Args {
    domain: String,
    state_directory: PathBuf,
}

#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
enum Cli {
    Run(Args),
    Help,
    Version,
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Cli> {
    let mut domain = None;
    let mut state_directory = PathBuf::from("/var/lib/detached-server");
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Cli::Help),
            "-V" | "--version" => return Ok(Cli::Version),
            "--domain" => {
                domain = Some(iter.next().context("Missing value for --domain")?);
            }
            "--state-directory" => {
                state_directory =
                    PathBuf::from(iter.next().context("Missing value for --state-directory")?);
            }
            _ => {
                if let Some(value) = arg.strip_prefix("--domain=") {
                    domain = Some(value.into());
                } else if let Some(value) = arg.strip_prefix("--state-directory=") {
                    state_directory = PathBuf::from(value);
                } else {
                    anyhow::bail!("Unknown argument: {arg}");
                }
            }
        }
    }
    let domain = domain.context("Missing required --domain <DOMAIN>")?;
    Ok(Cli::Run(Args {
        domain,
        state_directory,
    }))
}

#[tokio::main]
async fn main() -> Result<()> {
    let Args {
        domain,
        state_directory,
    } = match parse_args(std::env::args().skip(1))? {
        Cli::Run(args) => args,
        Cli::Help => {
            println!("{USAGE}");
            return Ok(());
        }
        Cli::Version => {
            println!("detached-server {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
    };
    let domain = domain.as_str();
    ensure!(
        domain.contains('.')
            && rustls::pki_types::DnsName::try_from(domain).is_ok()
            && domain.parse::<IpAddr>().is_err(),
        "Expected a DNS domain"
    );

    let listener = listen().context("Bind TCP 443")?;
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
    let mut quic = QuicConfig::new((Ipv6Addr::UNSPECIFIED, DEFAULT_RELAY_QUIC_PORT));
    quic.server_config = Some((*tls).clone());
    let mut config = ServerConfig::default();
    config.quic = Some(quic);
    let discovery = Server::spawn(config)
        .await
        .context(format!("Bind UDP {DEFAULT_RELAY_QUIC_PORT}"))?;
    let mut reap = interval(Duration::from_millis(100));
    let mut terminate = signal(SignalKind::terminate())?;
    let interrupt = tokio::signal::ctrl_c();
    tokio::pin!(interrupt);
    loop {
        tokio::select! {
            connection = listener.accept() => {
                let (stream, peer) = connection?;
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

fn listen() -> std::io::Result<TcpListener> {
    let socket = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP))?;
    socket.set_only_v6(false)?;
    socket.set_reuse_address(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&SocketAddr::from((Ipv6Addr::UNSPECIFIED, 443)).into())?;
    socket.listen(1024)?;
    TcpListener::from_std(socket.into())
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

    async fn handle(
        self: Arc<Self>,
        request: Request<Incoming>,
        peer: IpAddr,
    ) -> Response<BytesBody> {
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
        if path == ADMISSION_PATH && !self.admissions.lock().unwrap().accept(peer) {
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
            ADMISSION_PATH => self.allowlist.reserve(
                signed
                    .verify(relay, ADMISSION_DOMAIN)
                    .ok_or(StatusCode::FORBIDDEN)?,
                now(),
            )?,
            _ => return Err(StatusCode::NOT_FOUND),
        }
        Ok(empty(StatusCode::NO_CONTENT))
    }

    fn disconnect_revoked(&self) {
        self.allowlist
            .disconnect_revoked(self.relay.clients(), now());
    }
}

struct Rate {
    start: Instant,
    total: usize,
    per_ip: HashMap<IpAddr, usize>,
}

impl Rate {
    fn accept(&mut self, peer: IpAddr) -> bool {
        if self.start.elapsed() >= Duration::from_secs(60) {
            self.start = Instant::now();
            self.total = 0;
            self.per_ip.clear();
        }
        if self.total >= 256 {
            return false;
        }
        let peer = match peer {
            IpAddr::V6(ip) => ip.to_ipv4_mapped().map_or(peer, IpAddr::V4),
            _ => peer,
        };
        let count = self.per_ip.entry(peer).or_default();
        if *count >= 16 {
            return false;
        }
        *count += 1;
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
mod tests {
    use detached_server::{
        Enroll, GRANT_DOMAIN, Grant, INVITE_SECONDS, SecretKey, Snapshot, parse_enrollment_code,
    };
    use futures_util::SinkExt;
    use iroh_base::RelayUrl;
    use iroh_dns::dns::DnsResolver;
    use iroh_relay::client::{Client, ClientBuilder};
    use iroh_relay::protos::relay::{ClientToRelayMsg, RelayToClientMsg};
    use iroh_relay::server::testing::self_signed_tls_certs_and_config;
    use tokio_rustls::TlsAcceptor;

    use super::*;

    #[tokio::test]
    async fn https_enrollment_and_admission_keep_the_relay_closed_and_revoke_a_live_socket() {
        let dir = tempfile::tempdir().unwrap();
        let (allowlist, code) = Allowlist::open(&dir.path().join("relay")).unwrap();
        let app = Arc::new(Relay::new(allowlist));
        let relay_id = app.identity.relay;
        let (certs, tls) = self_signed_tls_certs_and_config();
        let acceptor = TlsAcceptor::from(Arc::new(tls));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("https://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let mut reap = interval(Duration::from_millis(100));
            loop {
                tokio::select! {
                    connection = listener.accept() => {
                        let (stream, peer) = connection.unwrap();
                        let (app, acceptor) = (app.clone(), acceptor.clone());
                        tokio::spawn(async move {
                            let stream = acceptor.accept(stream).await.unwrap();
                            app.serve(MaybeTlsStream::Tls(stream), peer.ip()).await;
                        });
                    }
                    _ = reap.tick() => app.disconnect_revoked(),
                }
            }
        });

        let mut roots = rustls::RootCertStore::empty();
        roots.add(certs[0].clone()).unwrap();
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
        let http = reqwest::Client::builder()
            .tls_backend_preconfigured(tls.clone())
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let post = |path: &str, signed: &Signed| http.post(format!("{url}{path}")).json(signed);
        let connect = |key: &SecretKey| {
            let builder = ClientBuilder::new(
                url.parse::<RelayUrl>().unwrap(),
                key.clone(),
                DnsResolver::new(),
            )
            .tls_client_config(tls.clone());
            async move {
                timeout(Duration::from_secs(5), builder.connect())
                    .await
                    .unwrap()
            }
        };

        let identity: Identity = http
            .get(format!("{url}{IDENTITY_PATH}"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(identity.relay, relay_id);
        assert_eq!(identity.fingerprint, Identity::new(relay_id).fingerprint);

        let host = SecretKey::generate();
        let guest = SecretKey::generate();
        let stranger = SecretKey::generate();
        assert!(connect(&host).await.is_err());
        let enroll = |host: &SecretKey, code, proof_for| {
            Signed::sign(
                host,
                relay_id,
                ENROLL_DOMAIN,
                Enroll::new(&code, relay_id, proof_for),
            )
            .unwrap()
        };
        let code = code.unwrap();
        let encoded = enrollment_code("relay.example.test", &code);
        assert_eq!(
            parse_enrollment_code(&encoded),
            Some(("relay.example.test", code))
        );
        let wrong = enroll(&stranger, code, host.public());
        assert_eq!(
            status(post(ENROLL_PATH, &wrong)).await,
            StatusCode::FORBIDDEN
        );
        let enrollment = enroll(&host, code, host.public());
        for _ in 0..2 {
            assert_eq!(
                status(post(ENROLL_PATH, &enrollment)).await,
                StatusCode::NO_CONTENT
            );
        }
        let other = enroll(&stranger, code, stranger.public());
        assert_eq!(
            status(post(ENROLL_PATH, &other)).await,
            StatusCode::CONFLICT
        );
        assert!(connect(&host).await.is_err());

        let snapshot = |revision, devices: &[detached_server::EndpointId]| {
            AllowlistRequest::Sync(Snapshot {
                revision,
                enabled: true,
                devices: devices.iter().copied().collect(),
            })
        };
        let update = |key: &SecretKey, body| {
            post(
                ALLOWLIST_PATH,
                &Signed::sign(key, relay_id, ALLOWLIST_DOMAIN, body).unwrap(),
            )
        };
        assert_eq!(
            status(update(&stranger, snapshot(1, &[stranger.public()]))).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            status(update(&host, snapshot(1, &[]))).await,
            StatusCode::NO_CONTENT
        );
        let mut host_connection = connect(&host).await.unwrap();
        assert!(connect(&guest).await.is_err());

        let grant = Signed::sign(
            &host,
            relay_id,
            GRANT_DOMAIN,
            Grant {
                nonce: [42; 32],
                revision: 1,
                expires_at: now() + INVITE_SECONDS,
            },
        )
        .unwrap();
        let reserve = |key: &SecretKey| {
            post(
                ADMISSION_PATH,
                &Signed::sign(key, relay_id, ADMISSION_DOMAIN, &grant).unwrap(),
            )
        };
        for _ in 0..2 {
            assert_eq!(status(reserve(&guest)).await, StatusCode::NO_CONTENT);
        }
        assert_eq!(status(reserve(&stranger)).await, StatusCode::CONFLICT);
        assert!(connect(&stranger).await.is_err());
        let mut guest_connection = connect(&guest).await.unwrap();
        ping(&mut guest_connection).await;
        assert!(connect(&guest).await.is_err());
        assert_eq!(status(reserve(&guest)).await, StatusCode::CONFLICT);

        let roster: Snapshot = update(&host, AllowlistRequest::Status)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(roster.devices.is_empty());
        assert_eq!(
            status(update(&host, snapshot(2, &[guest.public()]))).await,
            StatusCode::NO_CONTENT
        );
        ping(&mut guest_connection).await;
        assert_eq!(
            status(update(&host, snapshot(3, &[]))).await,
            StatusCode::NO_CONTENT
        );
        timeout(Duration::from_secs(5), async {
            while guest_connection
                .next()
                .await
                .is_some_and(|message| message.is_ok())
            {}
        })
        .await
        .unwrap();
        assert!(connect(&guest).await.is_err());
        ping(&mut host_connection).await;

        for _ in 0..12 {
            assert_eq!(status(reserve(&guest)).await, StatusCode::CONFLICT);
        }
        assert_eq!(status(reserve(&guest)).await, StatusCode::TOO_MANY_REQUESTS);
        server.abort();
    }

    #[test]
    fn cli_args_parse_flags_defaults_and_reject_unknown_or_missing() {
        let parse = |items: &[&str]| parse_args(items.iter().map(|s| (*s).to_string()));
        assert_eq!(parse(&["--version"]).unwrap(), Cli::Version);
        assert_eq!(parse(&["-V"]).unwrap(), Cli::Version);
        assert_eq!(parse(&["--help"]).unwrap(), Cli::Help);
        assert_eq!(parse(&["-h"]).unwrap(), Cli::Help);
        assert_eq!(
            parse(&["--domain", "relay.example.test"]).unwrap(),
            Cli::Run(Args {
                domain: "relay.example.test".into(),
                state_directory: PathBuf::from("/var/lib/detached-server"),
            })
        );
        assert_eq!(
            parse(&[
                "--domain=relay.example.test",
                "--state-directory=/tmp/relay"
            ])
            .unwrap(),
            Cli::Run(Args {
                domain: "relay.example.test".into(),
                state_directory: PathBuf::from("/tmp/relay"),
            })
        );
        assert_eq!(
            parse(&[
                "--domain",
                "relay.example.test",
                "--state-directory",
                "/tmp/r"
            ])
            .unwrap(),
            Cli::Run(Args {
                domain: "relay.example.test".into(),
                state_directory: PathBuf::from("/tmp/r"),
            })
        );
        assert!(parse(&[]).is_err());
        assert!(parse(&["--domain"]).is_err());
        assert!(parse(&["--domain", "relay.example.test", "--state-directory"]).is_err());
        assert!(parse(&["--unknown"]).is_err());
    }

    #[test]
    fn enrollment_code_round_trips_and_rejects_bad_hex() {
        let code: [u8; 32] = std::array::from_fn(|i| (i as u8).wrapping_mul(17));
        let encoded = enrollment_code("relay.example.test", &code);
        assert_eq!(
            parse_enrollment_code(&encoded),
            Some(("relay.example.test", code))
        );
        let upper = encoded
            .rsplit_once(':')
            .map(|(prefix, hex)| format!("{prefix}:{}", hex.to_uppercase()))
            .unwrap();
        assert_eq!(
            parse_enrollment_code(&upper),
            Some(("relay.example.test", code))
        );
        assert_eq!(parse_enrollment_code(&encoded[..encoded.len() - 1]), None);
        assert_eq!(parse_enrollment_code(&format!("{encoded}00")), None);
        assert_eq!(
            parse_enrollment_code(&format!("dtch-srv-1:relay.example.test:{}", "z".repeat(64))),
            None
        );
        assert_eq!(
            parse_enrollment_code(&format!("dtch-srv-1::{}", "00".repeat(32))),
            None
        );
    }

    async fn status(request: reqwest::RequestBuilder) -> StatusCode {
        request.send().await.unwrap().status()
    }

    async fn ping(client: &mut Client) {
        let nonce = [8; 8];
        timeout(Duration::from_secs(5), async {
            client.send(ClientToRelayMsg::Ping(nonce)).await.unwrap();
            while let Some(message) = client.next().await {
                if matches!(message.unwrap(), RelayToClientMsg::Pong(bytes) if bytes == nonce) {
                    return;
                }
            }
            panic!("Relay closed before replying");
        })
        .await
        .unwrap();
    }
}
