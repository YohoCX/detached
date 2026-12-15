use std::net::{SocketAddr, SocketAddrV4};

use iroh::endpoint::BindOpts;
use iroh_relay::{RelayConfig, RelayQuicConfig};
use tokio::net::{TcpListener, TcpStream, UdpSocket};

use super::*;

const HOST: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);
const CLIENT: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 3);

#[tokio::test]
#[cfg_attr(not(target_os = "linux"), ignore = "requires Linux loopback aliases")]
async fn prediction_upgrades_a_live_stream_through_two_nats() {
    let (_, _, relay) = run_relay_server_with(true).await.unwrap();
    let relay_address = relay.https_addr().unwrap();
    let relay_ingress = TcpListener::bind((CLIENT, 0)).await.unwrap();
    let url: RelayUrl = format!("https://{}", relay_ingress.local_addr().unwrap())
        .parse()
        .unwrap();
    let _relay_proxy = AbortOnDropHandle::new(tokio::spawn(async move {
        let mut tasks = JoinSet::new();
        loop {
            tokio::select! {
                _ = tasks.join_next(), if !tasks.is_empty() => {},
                result = relay_ingress.accept() => {
                    let (mut client, _) = result.unwrap();
                    tasks.spawn(async move {
                        let Ok(mut server) = TcpStream::connect(relay_address).await else { return };
                        _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
                    });
                }
            }
        }
    }));

    let host_public = UdpSocket::bind((CLIENT, 0)).await.unwrap();
    let host_public_addr = host_public.local_addr().unwrap();
    let qad_ingress = UdpSocket::bind((CLIENT, 0)).await.unwrap();
    let qad_port = qad_ingress.local_addr().unwrap().port();
    let (qad_mapping, peer_mapping) = loop {
        let qad = UdpSocket::bind((HOST, 0)).await.unwrap();
        let Some(next) = qad.local_addr().unwrap().port().checked_add(400) else {
            continue;
        };
        if let Ok(peer) = UdpSocket::bind((HOST, next)).await {
            break (qad, peer);
        }
    };
    let mapping = qad_mapping.local_addr().unwrap();
    let observed = SocketAddrV4::new(HOST, peer_mapping.local_addr().unwrap().port());
    let routes = relays(vec![own(url.clone())]);
    // Each endpoint can send only to the proxies in its own loopback subnet.
    let local = |ip| {
        builder()
            .bind_addr_with_opts((ip, 0), BindOpts::default().set_prefix_len(32))
            .unwrap()
    };
    let (host, mut incoming) =
        bind(local(HOST).external_addr(host_public_addr), routes.clone()).await;
    let (client, _incoming) = bind(local(CLIENT), routes).await;
    let host_inside = host.0.endpoint.bound_sockets()[0];
    let client_inside = client.0.endpoint.bound_sockets()[0];
    let qad_server = relay.quic_addr().unwrap();
    let _qad = AbortOnDropHandle::new(tokio::spawn(async move {
        let mut outbound = [0; 2048];
        let mut inbound = [0; 2048];
        loop {
            tokio::select! {
                result = qad_ingress.recv_from(&mut outbound) => {
                    let (len, from) = result.unwrap();
                    if from == client_inside {
                        qad_mapping.send_to(&outbound[..len], qad_server).await.unwrap();
                    }
                }
                result = qad_mapping.recv_from(&mut inbound) => {
                    let (len, from) = result.unwrap();
                    if from == qad_server {
                        qad_ingress.send_to(&inbound[..len], client_inside).await.unwrap();
                    }
                }
            }
        }
    }));
    let _peer = AbortOnDropHandle::new(tokio::spawn(filtered_peer(
        host_public,
        peer_mapping,
        host_inside,
        client_inside,
    )));
    client
        .0
        .endpoint
        .insert_relay(
            url.clone(),
            Arc::new(RelayConfig::new(
                url.clone(),
                Some(RelayQuicConfig::new(qad_port)),
            )),
        )
        .await;
    timeout(WAIT, host.0.endpoint.online()).await.unwrap();
    timeout(WAIT, async {
        let mut reports = client.0.endpoint.net_report().stream();
        while let Some(report) = reports.next().await {
            if report
                .and_then(|report| report.global_v4)
                .map(SocketAddr::V4)
                == Some(mapping)
            {
                return;
            }
        }
        panic!("No QAD mapping");
    })
    .await
    .unwrap();

    let mut pipe = client
        .open(EndpointAddr::new(host.id()).with_relay_url(url))
        .await
        .unwrap();
    assert_eq!(client.path(host.id()).unwrap().kind, PathKind::Relayed);
    let frame = vec![0, 0, 0, 1, 7];
    pipe.tx.send(frame.clone()).await.unwrap();
    let Incoming::Pipe { pipe: mut call, .. } =
        timeout(WAIT, incoming.recv()).await.unwrap().unwrap()
    else {
        panic!("Expected Pipe incoming");
    };
    assert_eq!(
        timeout(WAIT, call.rx.next()).await.unwrap(),
        Some(frame.clone())
    );

    assert_eq!(
        selected(&client, host.id(), TransportAddr::is_ip).await,
        TransportAddr::Ip(host_public_addr),
    );
    let conn = connection(&client, host.id()).await;
    let paths = conn.paths();
    let id = paths.iter().find(|path| path.is_selected()).unwrap().id();
    let peer = client.0.peers.lock().unwrap()[&host.id()].clone();
    let mut reports = peer.lock().await.as_ref().unwrap().observation.subscribe();
    _ = timeout(WAIT, reports.wait_for(|state| state.is_predicted(id)))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(client.path(host.id()).unwrap().kind, PathKind::Predicted);
    let mut remembered = client.0.prediction.remembered.subscribe();
    _ = timeout(
        WAIT,
        remembered.wait_for(|known| {
            known.get(&host.id()) == Some(&prediction::Mapping::Observed(observed))
        }),
    )
    .await
    .unwrap()
    .unwrap();
    relay.shutdown().await.unwrap();
    call.tx.send(frame.clone()).await.unwrap();
    assert_eq!(timeout(WAIT, pipe.rx.next()).await.unwrap(), Some(frame));
}

async fn filtered_peer(
    host_public: UdpSocket,
    peer_mapping: UdpSocket,
    host_inside: SocketAddr,
    client_inside: SocketAddr,
) {
    let mut host_allowed = false;
    let mut client_allowed = false;
    let mut outbound = [0; 2048];
    let mut inbound = [0; 2048];
    loop {
        tokio::select! {
            result = host_public.recv_from(&mut outbound) => {
                let (len, from) = result.unwrap();
                if from == client_inside {
                    client_allowed = true;
                    if host_allowed {
                        peer_mapping.send_to(&outbound[..len], host_inside).await.unwrap();
                    }
                }
            }
            result = peer_mapping.recv_from(&mut inbound) => {
                let (len, from) = result.unwrap();
                if from == host_inside {
                    host_allowed = true;
                    if client_allowed {
                        host_public.send_to(&inbound[..len], client_inside).await.unwrap();
                    }
                }
            }
        }
    }
}
