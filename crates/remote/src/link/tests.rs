use std::net::{Ipv4Addr, TcpListener};
use std::sync::atomic::{AtomicBool, Ordering};

use detached_server::{
    ADMISSION_DOMAIN, ADMISSION_PATH, ALLOWLIST_DOMAIN, ALLOWLIST_PATH, AllowlistRequest,
    ENROLL_DOMAIN, ENROLL_PATH, Enroll, GRANT_DOMAIN, Grant, IDENTITY_PATH, Identity, Signed,
    enrollment_code,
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

const WAIT: Duration = Duration::from_secs(20);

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
    let mut call = timeout(WAIT, incoming.recv()).await.unwrap().unwrap();
    assert_eq!(call.peer, client.id());
    assert_eq!(
        timeout(WAIT, call.pipe.rx.next()).await.unwrap(),
        Some(frame.clone())
    );
    call.pipe.tx.send(frame.clone()).await.unwrap();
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
    let mut request = timeout(WAIT, incoming.recv()).await.unwrap().unwrap();
    assert!(
        timeout(WAIT, request.pipe.rx.next())
            .await
            .unwrap()
            .is_none()
    );
    host.close().await;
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
    let mut call = timeout(WAIT, incoming.recv()).await.unwrap().unwrap();
    assert_eq!(call.peer, client.id());
    assert_eq!(
        timeout(WAIT, call.pipe.rx.next()).await.unwrap(),
        Some(frame.clone())
    );
    call.pipe.tx.send(frame.clone()).await.unwrap();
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
    assert_eq!(
        timeout(WAIT, call.pipe.rx.next()).await.unwrap(),
        Some(frame)
    );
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

struct Control {
    relay: EndpointId,
    host: EndpointId,
    guest: EndpointId,
    code: [u8; 32],
    lost: AtomicBool,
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
            }
            ALLOWLIST_PATH => {
                let update = signed
                    .verify::<AllowlistRequest>(self.relay, ALLOWLIST_DOMAIN)
                    .unwrap();
                assert_eq!(update.endpoint, self.host);
                let AllowlistRequest::Sync(roster) = update.body else {
                    panic!("Expected a roster snapshot");
                };
                self.observe.send(roster).unwrap();
                if !self.lost.swap(true, Ordering::Relaxed) {
                    return Err(std::io::Error::other("lost roster acknowledgement"));
                }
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
