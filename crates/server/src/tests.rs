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
fn cli_args() {
    let parse = |items: &[&str]| parse_args(items.iter().map(|s| (*s).to_string()));
    assert!(parse(&["--version"]).unwrap().is_none());
    assert!(parse(&["-V"]).unwrap().is_none());
    assert!(parse(&["--help"]).unwrap().is_none());
    assert!(parse(&["-h"]).unwrap().is_none());
    assert_eq!(
        parse(&["--domain", "relay.test"]).unwrap(),
        Some((
            String::from("relay.test"),
            PathBuf::from("/var/lib/detached-server")
        ))
    );
    assert_eq!(
        parse(&["--domain=relay.test", "--state-directory=/tmp/r"]).unwrap(),
        Some((String::from("relay.test"), PathBuf::from("/tmp/r")))
    );
    assert_eq!(
        parse(&["--domain", "relay.test", "--state-directory", "/tmp/r"]).unwrap(),
        Some((String::from("relay.test"), PathBuf::from("/tmp/r")))
    );
    assert!(parse(&[]).is_err());
    assert!(parse(&["--domain"]).is_err());
    assert!(parse(&["--domain", "a", "--state-directory"]).is_err());
    assert!(parse(&["--unknown"]).is_err());
}

#[test]
fn enrollment_code_hex() {
    let code: [u8; 32] = std::array::from_fn(|i| (i as u8).wrapping_mul(17));
    let encoded = enrollment_code("relay.test", &code);
    assert_eq!(parse_enrollment_code(&encoded), Some(("relay.test", code)));
    let (prefix, hex) = encoded.rsplit_once(':').unwrap();
    assert_eq!(
        parse_enrollment_code(&format!("{prefix}:{}", hex.to_uppercase())),
        Some(("relay.test", code))
    );
    assert_eq!(parse_enrollment_code(&encoded[..encoded.len() - 1]), None);
    assert_eq!(parse_enrollment_code(&format!("{encoded}00")), None);
    assert_eq!(
        parse_enrollment_code(&format!("dtch-srv-1:relay.test:{}", "z".repeat(64))),
        None
    );
    assert_eq!(
        parse_enrollment_code(&format!("dtch-srv-1::{}", "00".repeat(32))),
        None
    );
}

#[tokio::test]
async fn ipv6_absence_falls_back_to_ipv4_for_both_listeners() {
    let af_err = || std::io::Error::from_raw_os_error(EAFNOSUPPORT);
    let (listener, ip) = listen_with(0, |_| Err(af_err())).unwrap();
    assert_eq!(ip, IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    assert!(listener.local_addr().unwrap().is_ipv4());

    let busy = || std::io::Error::from(std::io::ErrorKind::AddrInUse);
    let err = listen_with(0, |_| Err(busy())).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AddrInUse);

    let af = anyhow::Error::from(af_err()).context("udp");
    assert!(af.chain().any(is_no_ipv6_cause));
    let other = anyhow::Error::from(busy()).context("udp");
    assert!(!other.chain().any(is_no_ipv6_cause));

    let (_, tls) = self_signed_tls_certs_and_config();
    let server = spawn_discovery(ip, 0, &tls).await.unwrap();
    server.shutdown().await.unwrap();
}

#[tokio::test]
async fn unauthenticated_admissions_do_not_exhaust_global_quota_and_ipv6_buckets_by_64() {
    let dir = tempfile::tempdir().unwrap();
    let (allowlist, code) = Allowlist::open(&dir.path().join("relay")).unwrap();
    let app = Arc::new(Relay::new(allowlist));
    let relay = app.identity.relay;
    let host = SecretKey::generate();
    let guest = SecretKey::generate();
    let stranger = SecretKey::generate();
    let post = |body: Bytes, peer: IpAddr| {
        let req = Request::builder()
            .method(Method::POST)
            .uri(ADMISSION_PATH)
            .body(Full::new(body))
            .unwrap();
        let app = app.clone();
        async move { app.handle(req, peer).await.status() }
    };
    let enroll = Enroll::new(&code.unwrap(), relay, host.public());
    let signed_enroll = Signed::sign(&host, relay, ENROLL_DOMAIN, enroll).unwrap();
    app.control(ENROLL_PATH, signed_enroll).unwrap();
    let sync = AllowlistRequest::Sync(Snapshot {
        revision: 1,
        enabled: true,
        devices: Default::default(),
    });
    let signed_sync = Signed::sign(&host, relay, ALLOWLIST_DOMAIN, sync).unwrap();
    app.control(ALLOWLIST_PATH, signed_sync).unwrap();

    let make_grant = |signer: &SecretKey, nonce| {
        let grant = Grant {
            nonce: [nonce; 32],
            revision: 1,
            expires_at: now() + INVITE_SECONDS,
        };
        Signed::sign(signer, relay, GRANT_DOMAIN, grant).unwrap()
    };
    let encode = |signer: &SecretKey, grant: &Signed| -> Bytes {
        let signed = Signed::sign(signer, relay, ADMISSION_DOMAIN, grant).unwrap();
        serde_json::to_vec(&signed).unwrap().into()
    };

    let forged = encode(&stranger, &make_grant(&stranger, 1));
    for net in 0u8..20 {
        let ip = IpAddr::V4(Ipv4Addr::new(198, 51, 100, net));
        assert_eq!(
            post(Bytes::from_static(b"{"), ip).await,
            StatusCode::BAD_REQUEST
        );
        for _ in 1..16 {
            assert_eq!(post(forged.clone(), ip).await, StatusCode::FORBIDDEN);
        }
        assert_eq!(
            post(forged.clone(), ip).await,
            StatusCode::TOO_MANY_REQUESTS
        );
    }
    let mapped = IpAddr::V6(Ipv4Addr::new(198, 51, 100, 0).to_ipv6_mapped());
    assert_eq!(
        post(forged.clone(), mapped).await,
        StatusCode::TOO_MANY_REQUESTS
    );

    for host_id in 1u16..=16 {
        let ip = IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 1, 2, 0, 0, 0, host_id));
        assert_eq!(post(forged.clone(), ip).await, StatusCode::FORBIDDEN);
    }
    let same_64 = IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 1, 2, 9, 9, 9, 9));
    let other_64 = IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 1, 3, 0, 0, 0, 1));
    assert_eq!(
        post(forged.clone(), same_64).await,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(post(forged, other_64).await, StatusCode::FORBIDDEN);

    let grant = make_grant(&host, 7);
    let valid = encode(&guest, &grant);
    let fresh = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 1));
    assert_eq!(post(valid, fresh).await, StatusCode::NO_CONTENT);

    let replay = encode(&stranger, &grant);
    for n in 1u16..256 {
        let third = 114 + (n / 16) as u8;
        let ip = IpAddr::V4(Ipv4Addr::new(203, 0, third, (n % 16) as u8));
        assert_eq!(post(replay.clone(), ip).await, StatusCode::CONFLICT);
    }
    let next = IpAddr::V4(Ipv4Addr::new(203, 0, 130, 1));
    assert_eq!(post(replay, next).await, StatusCode::TOO_MANY_REQUESTS);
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

#[test]
fn enrollment_code_and_parse_args_lowercase_domain() {
    let code = [7; 32];
    let encoded = enrollment_code("Relay.Example.TEST", &code);
    assert_eq!(
        parse_enrollment_code(&encoded),
        Some(("relay.example.test", code))
    );
    let (domain, _) = parse_args(["--domain".into(), "Relay.Example.TEST".into()])
        .unwrap()
        .unwrap();
    assert_eq!(domain, "relay.example.test");
}
