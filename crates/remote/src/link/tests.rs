use std::net::{Ipv4Addr, Ipv6Addr, TcpListener};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use detached_server::{
    ADMISSION_DOMAIN, ADMISSION_PATH, ALLOWLIST_DOMAIN, ALLOWLIST_PATH, AllowlistRequest,
    ENROLL_DOMAIN, ENROLL_PATH, Enroll, GRANT_DOMAIN, Grant, IDENTITY_PATH, INVITE_SECONDS,
    Identity, Signed, enrollment_code,
};
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Response, StatusCode};
use hyper_util::rt::TokioIo;
use iroh::test_utils::run_relay_server_with;
use iroh_relay::server::testing::self_signed_tls_certs_and_config;
use iroh_relay::tls::CaTlsConfig;
use tokio_rustls::TlsAcceptor;

use super::*;
use crate::{OwnedRelay, Roster};

mod nat;

const WAIT: Duration = Duration::from_secs(30);

fn own(url: RelayUrl) -> OwnedRelay {
    OwnedRelay {
        url,
        id: SecretKey::generate().public(),
    }
}

fn relays(owned: Vec<OwnedRelay>) -> Relays {
    Relays {
        public: false,
        owned,
    }
}

fn builder() -> Builder {
    Endpoint::builder(presets::Minimal)
        .clear_ip_transports()
        .ca_tls_config(CaTlsConfig::insecure_skip_verify())
}

async fn bind(builder: Builder, relays: Relays) -> (Link, queue::Receiver<Incoming>) {
    Link::start(builder, SecretKey::generate(), relays, 1024)
        .await
        .unwrap()
}

async fn loopback(builder: Builder, relays: Relays) -> (Link, queue::Receiver<Incoming>) {
    bind(builder.bind_addr((Ipv4Addr::LOCALHOST, 0)).unwrap(), relays).await
}

async fn exchange(client: &Link, addr: EndpointAddr, incoming: &mut queue::Receiver<Incoming>) {
    let mut pipe = client.open(addr).await.unwrap();
    let frame = vec![0, 0, 0, 3, 1, 2, 3];
    pipe.tx.send(frame.clone()).await.unwrap();
    let Incoming::Pipe {
        peer,
        pipe: mut call,
    } = timeout(WAIT, incoming.recv()).await.unwrap().unwrap()
    else {
        panic!("Expected Pipe incoming");
    };
    assert_eq!(peer, client.id());
    assert_eq!(
        timeout(WAIT, call.rx.next()).await.unwrap(),
        Some(frame.clone())
    );
    call.tx.send(frame.clone()).await.unwrap();
    drop(call);
    assert_eq!(timeout(WAIT, pipe.rx.next()).await.unwrap(), Some(frame));
    assert!(timeout(WAIT, pipe.rx.next()).await.unwrap().is_none());
}

async fn connection(client: &Link, id: EndpointId) -> Connection {
    let peer = client.0.peers.lock().unwrap()[&id].clone();
    peer.lock().await.as_ref().unwrap().connection.clone()
}

async fn selected(
    client: &Link,
    id: EndpointId,
    route: impl Fn(&TransportAddr) -> bool,
) -> TransportAddr {
    timeout(WAIT, async {
        let conn = connection(client, id).await;
        let mut paths = conn.paths_stream();
        while let Some(paths) = paths.next().await {
            if let Some(path) = paths
                .iter()
                .find(|path| path.is_selected() && route(path.remote_addr()))
            {
                return path.remote_addr().clone();
            }
        }
        panic!("Connection closed before selecting the expected path");
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn direct_only_uses_the_invitation_address_and_checks_the_frame_limit() {
    let (host, mut incoming) = loopback(builder(), relays(vec![])).await;
    let (client, _) = loopback(builder(), relays(vec![])).await;
    let addr = EndpointAddr::new(host.id()).with_ip_addr(host.0.endpoint.bound_sockets()[0]);
    exchange(&client, addr.clone(), &mut incoming).await;
    assert!(
        selected(&client, host.id(), TransportAddr::is_ip)
            .await
            .is_ip()
    );
    assert_eq!(client.path(host.id()).unwrap().kind, PathKind::Direct);
    assert!(client.relay_latencies().is_empty());

    let mut bad = client.open(addr).await.unwrap();
    bad.tx.send(1025_u32.to_be_bytes().to_vec()).await.unwrap();
    let Incoming::Pipe {
        pipe: mut request, ..
    } = timeout(WAIT, incoming.recv()).await.unwrap().unwrap()
    else {
        panic!("Expected Pipe incoming");
    };
    assert!(timeout(WAIT, request.rx.next()).await.unwrap().is_none());
    host.close().await;
}

#[tokio::test]
async fn a_host_that_takes_no_more_calls_lets_its_lines_go() {
    let (host, mut incoming) = loopback(builder(), relays(vec![])).await;
    let (client, _) = loopback(builder(), relays(vec![])).await;
    let addr = EndpointAddr::new(host.id()).with_ip_addr(host.0.endpoint.bound_sockets()[0]);
    exchange(&client, addr, &mut incoming).await;
    let line = connection(&client, host.id()).await;
    drop(incoming);
    timeout(WAIT, line.closed()).await.unwrap();
}

#[tokio::test]
async fn relay_only_skips_a_dead_relay_and_rejoins_after_a_change() {
    let (_, first, first_server) = run_relay_server_with(false).await.unwrap();
    let (_, second, _second_server) = run_relay_server_with(false).await.unwrap();
    let dead = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let dead_url = format!("https://{}", dead.local_addr().unwrap())
        .parse()
        .unwrap();
    let initial = relays(vec![own(dead_url), own(first.clone())]);
    let (host, mut incoming) = bind(builder(), initial.clone()).await;
    let (client, _) = bind(builder(), initial).await;
    timeout(WAIT, host.0.endpoint.online()).await.unwrap();
    exchange(&client, host.addr(), &mut incoming).await;
    let route = TransportAddr::Relay(first.clone());
    assert_eq!(
        selected(&client, host.id(), |addr| addr == &route).await,
        route
    );
    assert!(host.relay_latencies()[&first].is_some());

    let next = relays(vec![own(second.clone())]);
    host.set_relays(next.clone()).await.unwrap();
    client.set_relays(next).await.unwrap();
    let watch = host.0.endpoint.home_relay_status();
    timeout(WAIT, async {
        let mut states = watch.stream();
        while let Some(states) = states.next().await {
            if states
                .iter()
                .any(|status| status.url() == &second && status.is_connected())
            {
                return;
            }
        }
        panic!("Host relay watch closed");
    })
    .await
    .unwrap();
    first_server.shutdown().await.unwrap();
    let conn = connection(&client, host.id()).await;
    conn.close(0u32.into(), b"reconnect");
    exchange(&client, host.addr(), &mut incoming).await;
    let path = client.path(host.id()).unwrap();
    assert_eq!(path.route, TransportAddr::Relay(second));
    assert_eq!(path.kind, PathKind::Relayed);
    assert!(!path.latency.is_zero());
}

#[tokio::test]
async fn a_relay_bootstrap_upgrades_the_live_connection_to_direct_udp() {
    let (_, url, _relay) = run_relay_server_with(false).await.unwrap();
    let relays = relays(vec![own(url.clone())]);
    let (host, mut incoming) = loopback(builder(), relays.clone()).await;
    let (client, _) = loopback(builder(), relays).await;
    timeout(WAIT, host.0.endpoint.online()).await.unwrap();

    let addr = EndpointAddr::new(host.id()).with_relay_url(url);
    let mut pipe = client.open(addr).await.unwrap();
    let frame = vec![0, 0, 0, 1, 7];
    pipe.tx.send(frame.clone()).await.unwrap();
    let Incoming::Pipe {
        peer,
        pipe: mut call,
    } = timeout(WAIT, incoming.recv()).await.unwrap().unwrap()
    else {
        panic!("Expected Pipe incoming");
    };
    assert_eq!(peer, client.id());
    assert_eq!(
        timeout(WAIT, call.rx.next()).await.unwrap(),
        Some(frame.clone())
    );
    call.tx.send(frame.clone()).await.unwrap();
    assert_eq!(
        timeout(WAIT, pipe.rx.next()).await.unwrap(),
        Some(frame.clone())
    );
    assert!(
        selected(&client, host.id(), TransportAddr::is_ip)
            .await
            .is_ip()
    );
    pipe.tx.send(frame.clone()).await.unwrap();
    assert_eq!(timeout(WAIT, call.rx.next()).await.unwrap(), Some(frame));
}

#[tokio::test]
async fn own_relay_enrollment_admission_and_roster_sync_recover_a_lost_reply() {
    let (certs, tls) = self_signed_tls_certs_and_config();
    let builder = || builder().ca_tls_config(CaTlsConfig::custom_roots(certs.clone()));
    let (host, _) = loopback(builder(), relays(vec![])).await;
    let (guest, _) = loopback(builder(), relays(vec![])).await;
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let relay = own(format!("https://{}", listener.local_addr().unwrap())
        .parse()
        .unwrap());
    let (observe, mut observed) = queue::unbounded_channel();
    let control = Arc::new(Control {
        relay: relay.id,
        host: host.id(),
        guest: guest.id(),
        code: [17; 32],
        lost: AtomicBool::new(false),
        synced: AtomicU64::new(0),
        gate: Mutex::new(None),
        observe,
    });
    let enroll_code = enrollment_code("127.0.0.1", &control.code);
    let _fixture = AbortOnDropHandle::new(tokio::spawn(serve_control(listener, tls, control)));

    let identity = host.relay_identity(relay.url.clone()).await.unwrap();
    assert_eq!(identity.fingerprint, Identity::new(relay.id).fingerprint);
    host.enroll(relay.clone(), &enroll_code).await.unwrap();
    let mut roster = Roster {
        revision: 1,
        enabled: true,
        devices: Default::default(),
    };
    host.sync_roster(vec![relay.clone()], roster.clone());
    for _ in 0..2 {
        let received = timeout(WAIT, observed.recv()).await.unwrap().unwrap();
        assert!(received == roster);
    }
    let expires = std::time::SystemTime::now() + Duration::from_secs(60);
    let grant = host.grant(&relay, roster.revision, expires).unwrap();
    guest.admit(relay.clone(), host.id(), grant).await.unwrap();

    roster.revision += 1;
    roster.devices.insert(guest.id());
    host.sync_roster(vec![relay.clone()], roster.clone());
    assert!(timeout(WAIT, observed.recv()).await.unwrap().unwrap() == roster);
    roster.revision += 1;
    roster.enabled = false;
    roster.devices.clear();
    host.sync_roster(vec![relay], roster.clone());
    assert!(timeout(WAIT, observed.recv()).await.unwrap().unwrap() == roster);
}

#[tokio::test]
async fn own_relay_records_403_and_409_and_clears_once_accepted() {
    use std::sync::atomic::AtomicU16;

    let (certs, tls) = self_signed_tls_certs_and_config();
    let builder = || builder().ca_tls_config(CaTlsConfig::custom_roots(certs.clone()));
    let (host, _) = loopback(builder(), relays(vec![])).await;
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let relay = own(format!("https://{}", listener.local_addr().unwrap())
        .parse()
        .unwrap());
    let code = Arc::new(AtomicU16::new(StatusCode::FORBIDDEN.as_u16()));
    let status = code.clone();
    let _fixture = AbortOnDropHandle::new(tokio::spawn(async move {
        let acceptor = TlsAcceptor::from(Arc::new(tls));
        let mut clients = JoinSet::new();
        loop {
            tokio::select! {
                _ = clients.join_next(), if !clients.is_empty() => {}
                accepted = listener.accept() => {
                    let (tcp, _) = accepted.unwrap();
                    let (acceptor, status) = (acceptor.clone(), status.clone());
                    clients.spawn(async move {
                        let stream = acceptor.accept(tcp).await.unwrap();
                        let service = service_fn(
                            move |request: hyper::Request<hyper::body::Incoming>| {
                                let status = status.clone();
                                async move {
                                    let _ = request.into_body().collect().await;
                                    let raw = status.load(Ordering::SeqCst);
                                    let code = StatusCode::from_u16(raw).unwrap();
                                    let reply = Response::builder()
                                        .status(code)
                                        .body(Full::new(Bytes::new()))
                                        .unwrap();
                                    Ok::<_, std::io::Error>(reply)
                                }
                            },
                        );
                        let _ = http1::Builder::new()
                            .serve_connection(TokioIo::new(stream), service)
                            .await;
                    });
                }
            }
        }
    }));

    let mut watch = host.watch_relay_sync();
    let mut roster = Roster {
        revision: 1,
        enabled: true,
        devices: Default::default(),
    };
    host.sync_roster(vec![relay.clone()], roster.clone());
    timeout(
        WAIT,
        watch.wait_for(|m| m.get(&relay.url) == Some(&RelaySync::UnknownHost)),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        host.relay_errors()
            .get(relay.url.as_str())
            .map(String::as_str),
        Some("It does not know this computer any more, add it again")
    );

    code.store(StatusCode::CONFLICT.as_u16(), Ordering::SeqCst);
    roster.revision += 1;
    host.sync_roster(vec![relay.clone()], roster.clone());
    timeout(
        WAIT,
        watch.wait_for(|m| m.get(&relay.url) == Some(&RelaySync::Conflict)),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(host.relay_errors().contains_key(relay.url.as_str()));

    code.store(StatusCode::NO_CONTENT.as_u16(), Ordering::SeqCst);
    roster.revision += 1;
    host.sync_roster(vec![relay.clone()], roster);
    timeout(
        WAIT,
        watch.wait_for(|m| m.get(&relay.url) == Some(&RelaySync::Ok)),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(host.relay_errors().is_empty());
    host.close().await;
}

#[tokio::test]
async fn own_relay_grant_tolerates_clock_skew_and_sync_now_waits_for_relay() {
    let (certs, tls) = self_signed_tls_certs_and_config();
    let builder = || builder().ca_tls_config(CaTlsConfig::custom_roots(certs.clone()));
    let (host, _) = loopback(builder(), relays(vec![])).await;
    let (guest, _) = loopback(builder(), relays(vec![])).await;
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let relay = own(format!("https://{}", listener.local_addr().unwrap())
        .parse()
        .unwrap());
    let (observe, mut observed) = queue::unbounded_channel();
    let (release, wait_gate) = oneshot::channel();
    let control = Arc::new(Control {
        relay: relay.id,
        host: host.id(),
        guest: guest.id(),
        code: [0; 32],
        lost: AtomicBool::new(true),
        synced: AtomicU64::new(0),
        gate: Mutex::new(Some(wait_gate)),
        observe,
    });
    let _fixture = AbortOnDropHandle::new(tokio::spawn(serve_control(listener, tls, control)));

    let now = std::time::SystemTime::now();
    let too_far = now + Duration::from_secs(INVITE_SECONDS + 65);
    assert!(host.grant(&relay, 1, too_far).is_err());
    let skewed = now + Duration::from_secs(INVITE_SECONDS + 30);
    let grant = host.grant(&relay, 1, skewed).unwrap();
    let verified = grant.verify::<Grant>(relay.id, GRANT_DOMAIN).unwrap();
    let unix_now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    assert!(verified.body.expires_at <= unix_now + INVITE_SECONDS);

    let roster = Roster {
        revision: 1,
        enabled: true,
        devices: Default::default(),
    };
    let mut synced = tokio::spawn({
        let (host, relay, roster) = (host.clone(), relay.clone(), roster.clone());
        async move { host.sync_roster_now(vec![relay], roster).await }
    });
    assert!(timeout(WAIT, observed.recv()).await.unwrap().unwrap() == roster);
    let early = host.grant(&relay, 1, skewed).unwrap();
    // before revision 1 is confirmed, a grant at revision 1 hits 409 conflict
    assert!(guest.admit(relay.clone(), host.id(), early).await.is_err());
    assert!(!synced.is_finished());

    let _ = release.send(());
    timeout(WAIT, &mut synced).await.unwrap().unwrap().unwrap();
    guest.admit(relay.clone(), host.id(), grant).await.unwrap();
    // already confirmed at revision 1, so no second request is sent
    host.sync_roster_now(vec![relay], roster).await.unwrap();
    assert!(observed.try_recv().is_err());

    host.close().await;
    guest.close().await;
}

struct Control {
    relay: EndpointId,
    host: EndpointId,
    guest: EndpointId,
    code: [u8; 32],
    lost: AtomicBool,
    synced: AtomicU64,
    gate: Mutex<Option<oneshot::Receiver<()>>>,
    observe: queue::UnboundedSender<Roster>,
}

impl Control {
    async fn serve(
        &self,
        request: hyper::Request<hyper::body::Incoming>,
    ) -> std::io::Result<Response<Full<Bytes>>> {
        let (parts, body) = request.into_parts();
        let path = parts.uri.path();
        if path == IDENTITY_PATH {
            let body = serde_json::to_vec(&Identity::new(self.relay)).unwrap();
            return Ok(Response::new(Full::new(Bytes::from(body))));
        }
        let bytes = body.collect().await.unwrap().to_bytes();
        let signed: Signed = serde_json::from_slice(&bytes).unwrap();
        match path {
            ENROLL_PATH => {
                let enroll = signed.verify::<Enroll>(self.relay, ENROLL_DOMAIN).unwrap();
                assert_eq!(enroll.endpoint, self.host);
                assert_eq!(
                    enroll.body.proof,
                    Enroll::new(&self.code, self.relay, self.host).proof
                );
            }
            ADMISSION_PATH => {
                let admission = signed
                    .verify::<Signed>(self.relay, ADMISSION_DOMAIN)
                    .unwrap();
                assert_eq!(admission.endpoint, self.guest);
                let grant = admission
                    .body
                    .verify::<Grant>(self.relay, GRANT_DOMAIN)
                    .unwrap();
                assert_eq!(grant.endpoint, self.host);
                assert_eq!(grant.body.revision, 1);
                if grant.body.revision > self.synced.load(Ordering::Relaxed) {
                    return Ok(Response::builder()
                        .status(StatusCode::CONFLICT)
                        .body(Full::default())
                        .unwrap());
                }
            }
            ALLOWLIST_PATH => {
                let update = signed
                    .verify::<AllowlistRequest>(self.relay, ALLOWLIST_DOMAIN)
                    .unwrap();
                assert_eq!(update.endpoint, self.host);
                let AllowlistRequest::Sync(roster) = update.body else {
                    panic!("Expected a roster snapshot");
                };
                let rev = roster.revision;
                self.observe.send(roster).unwrap();
                let gate = self.gate.lock().unwrap().take();
                if let Some(gate) = gate {
                    let _ = gate.await;
                }
                if !self.lost.swap(true, Ordering::Relaxed) {
                    return Err(std::io::Error::other("lost roster acknowledgement"));
                }
                self.synced.fetch_max(rev, Ordering::Relaxed);
            }
            _ => panic!("Unexpected route"),
        }
        Ok(Response::builder()
            .status(StatusCode::NO_CONTENT)
            .body(Full::default())
            .unwrap())
    }
}

async fn serve_control(
    listener: tokio::net::TcpListener,
    tls: rustls::ServerConfig,
    control: Arc<Control>,
) {
    let acceptor = TlsAcceptor::from(Arc::new(tls));
    let mut clients = JoinSet::new();
    loop {
        tokio::select! {
            _ = clients.join_next(), if !clients.is_empty() => {}
            accepted = listener.accept() => {
                let (tcp, _) = accepted.unwrap();
                let (acceptor, control) = (acceptor.clone(), control.clone());
                clients.spawn(async move {
                    let stream = acceptor.accept(tcp).await.unwrap();
                    let service = service_fn(move |request| {
                        let control = control.clone();
                        async move { control.serve(request).await }
                    });
                    let _ = http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
        }
    }
}

fn loopback_addr(link: &Link) -> EndpointAddr {
    EndpointAddr::new(link.id()).with_ip_addr(link.0.endpoint.bound_sockets()[0])
}

async fn loopback_with(
    alpns: Vec<Vec<u8>>,
    header_timeout: Duration,
) -> (Link, queue::Receiver<Incoming>) {
    Link::start_with(
        builder().bind_addr((Ipv4Addr::LOCALHOST, 0)).unwrap(),
        SecretKey::generate(),
        relays(vec![]),
        1024,
        alpns,
        header_timeout,
    )
    .await
    .unwrap()
}

async fn start_echo_server() -> (u16, AbortOnDropHandle<()>) {
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let task = AbortOnDropHandle::new(tokio::spawn(async move {
        let mut clients = JoinSet::new();
        loop {
            tokio::select! {
                _ = clients.join_next(), if !clients.is_empty() => {}
                accepted = listener.accept() => {
                    let Ok((mut tcp, _)) = accepted else { break };
                    clients.spawn(async move {
                        use tokio::io::{AsyncReadExt, AsyncWriteExt};
                        let mut buf = [0u8; 1024];
                        while let Ok(n) = tcp.read(&mut buf).await {
                            if n == 0 || tcp.write_all(&buf[..n]).await.is_err() {
                                break;
                            }
                        }
                    });
                }
            }
        }
    }));
    (port, task)
}

#[tokio::test]
async fn tcp_forward_echo_round_trip_fallback_and_active_count() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    let (echo_port, _echo) = start_echo_server().await;
    let taken = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let taken_port = taken.local_addr().unwrap().port();

    let (host, mut incoming) = loopback(builder(), relays(vec![])).await;
    let (client, _) = loopback(builder(), relays(vec![])).await;
    let addr = loopback_addr(&host);
    let _accept = AbortOnDropHandle::new(tokio::spawn(async move {
        let mut handles = Vec::new();
        while let Some(item) = incoming.recv().await {
            if let Incoming::Tcp(req) = item {
                handles.push(req.accept());
            }
        }
    }));

    let mut forward = client
        .forward(Arc::new(Mutex::new(addr)), echo_port, taken_port)
        .await
        .unwrap();
    assert_ne!(forward.local, taken_port);
    assert_ne!(forward.local, 0);
    assert_eq!(*forward.active.borrow(), 0);

    let mut first = TcpStream::connect((Ipv4Addr::LOCALHOST, forward.local))
        .await
        .unwrap();
    first.write_all(b"hello tunnel").await.unwrap();
    let mut buf = [0u8; 12];
    timeout(WAIT, first.read_exact(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&buf, b"hello tunnel");
    timeout(WAIT, forward.active.wait_for(|&n| n == 1))
        .await
        .unwrap()
        .unwrap();

    let mut second = TcpStream::connect((Ipv4Addr::LOCALHOST, forward.local))
        .await
        .unwrap();
    second.write_all(b"second").await.unwrap();
    let mut buf2 = [0u8; 6];
    timeout(WAIT, second.read_exact(&mut buf2))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&buf2, b"second");
    timeout(WAIT, forward.active.wait_for(|&n| n == 2))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(client.0.tcp_peers.lock().unwrap().len(), 1);

    drop(first);
    drop(second);
    timeout(WAIT, forward.active.wait_for(|&n| n == 0))
        .await
        .unwrap()
        .unwrap();
    host.close().await;
}

#[tokio::test]
async fn tcp_forward_falls_back_when_ipv6_loopback_port_is_in_use() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    let Some(taken) = (0..16).find_map(|_| {
        let v6 = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).ok()?;
        let port = v6.local_addr().ok()?.port();
        // ipv4 must be free on that port so only ::1 collides
        drop(TcpListener::bind((Ipv4Addr::LOCALHOST, port)).ok()?);
        Some(v6)
    }) else {
        return;
    };
    let taken_port = taken.local_addr().unwrap().port();
    let (echo_port, _echo) = start_echo_server().await;
    let (host, mut incoming) = loopback(builder(), relays(vec![])).await;
    let (client, _) = loopback(builder(), relays(vec![])).await;
    let addr = loopback_addr(&host);
    let _accept = AbortOnDropHandle::new(tokio::spawn(async move {
        let mut handles = Vec::new();
        while let Some(item) = incoming.recv().await {
            if let Incoming::Tcp(req) = item {
                handles.push(req.accept());
            }
        }
    }));

    let forward = client
        .forward(Arc::new(Mutex::new(addr)), echo_port, taken_port)
        .await
        .unwrap();
    assert_ne!(forward.local, taken_port);
    assert_ne!(forward.local, 0);

    for ip in [
        std::net::IpAddr::V4(Ipv4Addr::LOCALHOST),
        std::net::IpAddr::V6(Ipv6Addr::LOCALHOST),
    ] {
        let mut tcp = TcpStream::connect((ip, forward.local)).await.unwrap();
        tcp.write_all(b"hello").await.unwrap();
        let mut buf = [0u8; 5];
        timeout(WAIT, tcp.read_exact(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&buf, b"hello");
    }
    drop(taken);
    host.close().await;
}

#[tokio::test]
async fn tcp_forward_preserves_half_close() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener as AsyncTcpListener, TcpStream};

    let listener = AsyncTcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let server_port = listener.local_addr().unwrap().port();
    let _server = AbortOnDropHandle::new(tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.unwrap();
        let mut received = Vec::new();
        tcp.read_to_end(&mut received).await.unwrap();
        tcp.write_all(b"reply:").await.unwrap();
        tcp.write_all(&received).await.unwrap();
        tcp.shutdown().await.unwrap();
    }));

    let (host, mut incoming) = loopback(builder(), relays(vec![])).await;
    let (client, _) = loopback(builder(), relays(vec![])).await;
    let addr = loopback_addr(&host);
    let _accept = AbortOnDropHandle::new(tokio::spawn(async move {
        let Some(Incoming::Tcp(req)) = incoming.recv().await else {
            panic!("Expected Incoming::Tcp");
        };
        let handle = req.accept();
        _ = handle.await;
    }));

    let forward = client
        .forward(Arc::new(Mutex::new(addr)), server_port, 0)
        .await
        .unwrap();
    let mut tcp = TcpStream::connect((Ipv4Addr::LOCALHOST, forward.local))
        .await
        .unwrap();
    tcp.write_all(b"half-close-payload").await.unwrap();
    tcp.shutdown().await.unwrap();
    let mut reply = Vec::new();
    timeout(WAIT, tcp.read_to_end(&mut reply))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reply, b"reply:half-close-payload");
    host.close().await;
}

#[tokio::test]
async fn tcp_forward_closed_port_returns_status_1_with_reason() {
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpStream;

    let probe = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let closed_port = probe.local_addr().unwrap().port();
    drop(probe);

    let (host, mut incoming) = loopback(builder(), relays(vec![])).await;
    let (client, _) = loopback(builder(), relays(vec![])).await;
    let addr = loopback_addr(&host);
    let _accept = AbortOnDropHandle::new(tokio::spawn(async move {
        let mut handles = Vec::new();
        while let Some(Incoming::Tcp(req)) = incoming.recv().await {
            handles.push(req.accept());
        }
    }));

    let err = client
        .open_tcp(addr.clone(), closed_port)
        .await
        .expect_err("closed port should fail");
    assert!(
        err.to_string().to_ascii_lowercase().contains("refused"),
        "unexpected closed-port error: {err}"
    );

    let mut forward = client
        .forward(Arc::new(Mutex::new(addr)), closed_port, 0)
        .await
        .unwrap();
    let mut tcp = TcpStream::connect((Ipv4Addr::LOCALHOST, forward.local))
        .await
        .unwrap();
    let mut buf = [0u8; 8];
    let n = timeout(WAIT, tcp.read(&mut buf)).await.unwrap().unwrap();
    assert_eq!(n, 0);
    let last = timeout(WAIT, forward.last_error.wait_for(|e| e.is_some()))
        .await
        .unwrap()
        .unwrap()
        .clone()
        .unwrap();
    assert!(
        last.to_ascii_lowercase().contains("refused"),
        "unexpected forward error: {last}"
    );

    // The program has started: the next connection clears the error.
    let _started = TcpListener::bind((Ipv4Addr::LOCALHOST, closed_port)).unwrap();
    let _tcp = TcpStream::connect((Ipv4Addr::LOCALHOST, forward.local))
        .await
        .unwrap();
    timeout(WAIT, forward.last_error.wait_for(|e| e.is_none()))
        .await
        .unwrap()
        .unwrap();
    host.close().await;
}

#[tokio::test]
async fn tcp_forward_refused_admission_returns_reason() {
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpStream;

    let (host, mut incoming) = loopback(builder(), relays(vec![])).await;
    let (client, _) = loopback(builder(), relays(vec![])).await;
    let addr = loopback_addr(&host);
    let _accept = AbortOnDropHandle::new(tokio::spawn(async move {
        while let Some(Incoming::Tcp(req)) = incoming.recv().await {
            req.refuse("This device was revoked");
        }
    }));

    let err = client
        .open_tcp(addr.clone(), 8080)
        .await
        .expect_err("refused admission should fail");
    assert_eq!(err.to_string(), "This device was revoked");

    let mut forward = client
        .forward(Arc::new(Mutex::new(addr)), 8080, 0)
        .await
        .unwrap();
    let mut tcp = TcpStream::connect((Ipv4Addr::LOCALHOST, forward.local))
        .await
        .unwrap();
    let mut buf = [0u8; 8];
    assert_eq!(timeout(WAIT, tcp.read(&mut buf)).await.unwrap().unwrap(), 0);
    timeout(
        WAIT,
        forward
            .last_error
            .wait_for(|e| e.as_deref() == Some("This device was revoked")),
    )
    .await
    .unwrap()
    .unwrap();
    host.close().await;
}

#[tokio::test]
async fn tcp_slow_and_oversized_headers_are_dropped() {
    let short = Duration::from_millis(120);
    let (host, mut incoming) = loopback_with(vec![ALPN.to_vec(), TCP_ALPN.to_vec()], short).await;
    let (client, _) = loopback_with(vec![ALPN.to_vec(), TCP_ALPN.to_vec()], short).await;
    let host_addr = loopback_addr(&host);

    // Slow client port header (1 byte then stall): host times out and drops without emitting Tcp.
    let client_ep = client.0.endpoint.clone();
    timeout(
        WAIT,
        client.spawn(async move {
            let conn = client_ep.connect(host_addr, TCP_ALPN).await?;
            let (mut send, mut recv) = conn.open_bi().await?;
            send.write_all(&[0x1F]).await?;
            let mut buf = [0u8; 1];
            let res = recv.read(&mut buf).await;
            assert!(res.is_err() || res.unwrap().is_none());
            drop(send);
            Ok(())
        }),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(incoming.try_recv().is_err());
    host.close().await;

    // Raw host that sends an oversized status reason length, then a stalled status header.
    let raw_host = builder()
        .bind_addr((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .alpns(vec![TCP_ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let raw_addr = EndpointAddr::new(raw_host.id()).with_ip_addr(raw_host.bound_sockets()[0]);
    let _serve_bad = AbortOnDropHandle::new(tokio::spawn({
        let raw_host = raw_host.clone();
        async move {
            let conn = raw_host.accept().await.unwrap().await.unwrap();
            let (mut send1, mut recv1) = conn.accept_bi().await.unwrap();
            let mut port = [0u8; 2];
            recv1.read_exact(&mut port).await.unwrap();
            send1.write_all(&[1, 0xFF, 0xFF]).await.unwrap();
            let _ = send1.finish();

            let (mut send2, mut recv2) = conn.accept_bi().await.unwrap();
            recv2.read_exact(&mut port).await.unwrap();
            send2.write_all(&[1, 0, 10]).await.unwrap();
            std::future::pending::<()>().await;
        }
    }));

    let oversized = client
        .open_tcp(raw_addr.clone(), 8080)
        .await
        .expect_err("oversized reason header should fail");
    assert!(
        oversized.to_string().contains("too large"),
        "unexpected error: {oversized}"
    );

    let timed_out = client
        .open_tcp(raw_addr, 8080)
        .await
        .expect_err("slow status header should time out");
    assert!(
        timed_out.to_string().contains("timed out"),
        "unexpected error: {timed_out}"
    );
    raw_host.close().await;
}

#[tokio::test]
async fn dropping_admission_handle_cuts_live_tunnel() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    let (echo_port, _echo) = start_echo_server().await;
    let (host, mut incoming) = loopback(builder(), relays(vec![])).await;
    let (client, _) = loopback(builder(), relays(vec![])).await;
    let addr = loopback_addr(&host);

    let mut forward = client
        .forward(Arc::new(Mutex::new(addr)), echo_port, 0)
        .await
        .unwrap();
    let mut tcp = TcpStream::connect((Ipv4Addr::LOCALHOST, forward.local))
        .await
        .unwrap();
    let Incoming::Tcp(req) = timeout(WAIT, incoming.recv()).await.unwrap().unwrap() else {
        panic!("Expected Incoming::Tcp");
    };
    assert_eq!(req.peer(), client.id());
    assert_eq!(req.port(), echo_port);
    let handle = req.accept();

    tcp.write_all(b"alive").await.unwrap();
    let mut buf = [0u8; 5];
    timeout(WAIT, tcp.read_exact(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&buf, b"alive");

    drop(handle);
    let mut after = [0u8; 8];
    let closed = timeout(WAIT, tcp.read(&mut after)).await.unwrap();
    assert!(matches!(closed, Ok(0) | Err(_)));
    timeout(WAIT, forward.active.wait_for(|&n| n == 0))
        .await
        .unwrap()
        .unwrap();
    host.close().await;
}

#[tokio::test]
async fn missing_alpn_gives_clear_error() {
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpStream;

    let (old_host, _incoming) = loopback_with(vec![ALPN.to_vec()], DIAL).await;
    let (client, _) = loopback(builder(), relays(vec![])).await;
    let addr = loopback_addr(&old_host);

    let err = client
        .open_tcp(addr.clone(), 8080)
        .await
        .expect_err("missing ALPN should fail");
    assert_eq!(err.to_string(), "host build has no port forwarding");

    let mut forward = client
        .forward(Arc::new(Mutex::new(addr)), 8080, 0)
        .await
        .unwrap();
    let mut tcp = TcpStream::connect((Ipv4Addr::LOCALHOST, forward.local))
        .await
        .unwrap();
    let mut buf = [0u8; 8];
    assert_eq!(timeout(WAIT, tcp.read(&mut buf)).await.unwrap().unwrap(), 0);
    timeout(
        WAIT,
        forward
            .last_error
            .wait_for(|e| e.as_deref() == Some("host build has no port forwarding")),
    )
    .await
    .unwrap()
    .unwrap();
    old_host.close().await;
}

#[tokio::test]
async fn open_redials_once_when_cached_connection_fails_open_bi() {
    let raw_host = builder()
        .bind_addr((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .alpns(vec![ALPN.to_vec()])
        .transport_config(
            QuicTransportConfig::builder()
                .max_concurrent_bidi_streams(1u32.into())
                .build(),
        )
        .bind()
        .await
        .unwrap();
    let raw_addr = EndpointAddr::new(raw_host.id()).with_ip_addr(raw_host.bound_sockets()[0]);
    let (client, _) = loopback(builder(), relays(vec![])).await;

    let (ready_tx, ready_rx) = oneshot::channel();
    let (close_tx, close_rx) = oneshot::channel();
    let server = AbortOnDropHandle::new(tokio::spawn({
        let raw_host = raw_host.clone();
        async move {
            let conn1 = raw_host.accept().await.unwrap().await.unwrap();
            let (_send1, mut recv1) = conn1.accept_bi().await.unwrap();
            let mut first = [0u8; 7];
            recv1.read_exact(&mut first).await.unwrap();
            _ = ready_tx.send(());
            _ = close_rx.await;
            conn1.close(0u32.into(), b"stale");

            let conn2 = raw_host.accept().await.unwrap().await.unwrap();
            let (mut send2, mut recv2) = conn2.accept_bi().await.unwrap();
            let mut frame = [0u8; 7];
            recv2.read_exact(&mut frame).await.unwrap();
            send2.write_all(&frame).await.unwrap();
            _ = send2.finish();
            _ = conn2.closed().await;
        }
    }));

    let mut pipe1 = client.open(raw_addr.clone()).await.unwrap();
    let frame = vec![0, 0, 0, 3, 1, 2, 3];
    pipe1.tx.send(frame.clone()).await.unwrap();
    timeout(WAIT, ready_rx).await.unwrap().unwrap();
    let first_id = connection(&client, raw_host.id()).await.stable_id();

    // `conn1` allows only one bidirectional stream, so the second `open` parks in `open_bi`.
    let peer = client.0.peers.lock().unwrap()[&raw_host.id()].clone();
    let redial = tokio::spawn({
        let client = client.clone();
        let addr = raw_addr.clone();
        async move { client.open(addr).await }
    });
    timeout(WAIT, async {
        while peer.try_lock().is_ok() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(!redial.is_finished());

    _ = close_tx.send(());
    let mut pipe2 = timeout(WAIT, redial).await.unwrap().unwrap().unwrap();
    pipe2.tx.send(frame.clone()).await.unwrap();
    assert_eq!(timeout(WAIT, pipe2.rx.next()).await.unwrap(), Some(frame));
    assert_ne!(
        connection(&client, raw_host.id()).await.stable_id(),
        first_id
    );
    drop((pipe1, pipe2, server));
    raw_host.close().await;
}

#[tokio::test]
async fn bridge_times_out_stalled_write_after_peer_closes_send_side() {
    let host = builder()
        .bind_addr((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let client = builder()
        .bind_addr((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .bind()
        .await
        .unwrap();
    let addr = EndpointAddr::new(host.id()).with_ip_addr(host.bound_sockets()[0]);

    let server = tokio::spawn({
        let host = host.clone();
        async move {
            let conn = host.accept().await.unwrap().await.unwrap();
            let (mut send, mut recv) = conn.accept_bi().await.unwrap();
            let mut buf = [0u8; 7];
            recv.read_exact(&mut buf).await.unwrap();
            send.finish().unwrap();
            let mut tail = [0u8; 1];
            let res = recv.read(&mut tail).await;
            (conn, res)
        }
    });

    let conn = client.connect(addr, ALPN).await.unwrap();
    let (send, recv) = conn.open_bi().await.unwrap();
    let mut pipe = bridge_with(send, recv, 1024, Duration::from_millis(100));
    pipe.tx.send(vec![0, 0, 0, 3, 1, 2, 3]).await.unwrap();

    assert_eq!(timeout(WAIT, pipe.rx.next()).await.unwrap(), None);
    let (_h_conn, read_after_drain) = timeout(Duration::from_secs(2), server)
        .await
        .unwrap()
        .unwrap();
    assert!(!matches!(read_after_drain, Ok(Some(_))));
    assert!(pipe.tx.send(vec![0, 0, 0, 1, 9]).await.is_err());

    conn.close(0u32.into(), b"done");
    client.close().await;
    host.close().await;
}

#[tokio::test]
async fn tcp_forward_close_releases_the_local_port_before_returning() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    let (echo_port, _echo) = start_echo_server().await;
    let (host, mut incoming) = loopback(builder(), relays(vec![])).await;
    let (client, _) = loopback(builder(), relays(vec![])).await;
    let addr = loopback_addr(&host);
    let _accept = AbortOnDropHandle::new(tokio::spawn(async move {
        let mut handles = Vec::new();
        while let Some(item) = incoming.recv().await {
            if let Incoming::Tcp(req) = item {
                handles.push(req.accept());
            }
        }
    }));

    let mut forward = client
        .forward(Arc::new(Mutex::new(addr.clone())), echo_port, 0)
        .await
        .unwrap();
    let port = forward.local;

    for i in 0..20 {
        let live = if i % 2 == 0 {
            let mut tcp = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
                .await
                .unwrap();
            tcp.write_all(b"ping").await.unwrap();
            let mut buf = [0u8; 4];
            timeout(WAIT, tcp.read_exact(&mut buf))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(&buf, b"ping");
            Some(tcp)
        } else {
            None
        };
        forward.close().await;
        let probe = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .expect("local port still bound after Forward::close()");
        drop(probe);
        drop(live);
        forward = client
            .forward(Arc::new(Mutex::new(addr.clone())), echo_port, port)
            .await
            .unwrap();
        assert_eq!(forward.local, port);
    }

    let mut tcp = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
        .await
        .unwrap();
    tcp.write_all(b"done").await.unwrap();
    let mut buf = [0u8; 4];
    timeout(WAIT, tcp.read_exact(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&buf, b"done");
    forward.close().await;
    host.close().await;
}
