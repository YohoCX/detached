use std::future::Future;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

use tokio::net::{UdpSocket, lookup_host};
use tokio::time::timeout;

const COOKIE: [u8; 4] = 0x2112_a442u32.to_be_bytes();
const SERVERS: [&str; 2] = ["stun.cloudflare.com:3478", "stun.l.google.com:19302"];

pub(in crate::link) async fn fresh_mapping() -> Option<SocketAddrV4> {
    sample(
        |server| async move { lookup_host(server).await.ok()?.find(SocketAddr::is_ipv4) },
        binding,
    )
    .await
}

async fn sample<
    R: Future<Output = Option<SocketAddr>>,
    B: Future<Output = Option<SocketAddrV4>>,
>(
    resolve: impl Fn(&'static str) -> R,
    bind: impl Fn(SocketAddr) -> B,
) -> Option<SocketAddrV4> {
    let resolve = |server| timeout(Duration::from_secs(2), resolve(server));
    let (primary, fallback) = tokio::join!(resolve(SERVERS[0]), resolve(SERVERS[1]));
    timeout(Duration::from_millis(1500), async {
        tokio::select! {
            Some(mapping) = async { bind(primary.ok().flatten()?).await } => Some(mapping),
            Some(mapping) = async { bind(fallback.ok().flatten()?).await } => Some(mapping),
            else => None,
        }
    })
    .await
    .ok()
    .flatten()
}

async fn binding(addr: SocketAddr) -> Option<SocketAddrV4> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await.ok()?;
    socket.connect(addr).await.ok()?;
    let mut request = [0; 20];
    request[1] = 1;
    request[4..8].copy_from_slice(&COOKIE);
    getrandom::fill(&mut request[8..]).ok()?;
    socket.send(&request).await.ok()?;
    let mut response = [0; 1024];
    loop {
        let len = socket.recv(&mut response).await.ok()?;
        if let Some(mapping) = mapped(&response[..len], &request) {
            return Some(mapping);
        }
    }
}

fn mapped(response: &[u8], request: &[u8; 20]) -> Option<SocketAddrV4> {
    let [1, 1, len_hi, len_lo, ..] = *response else {
        return None;
    };
    if response.get(4..20)? != &request[4..20] {
        return None;
    }
    let mut attrs = response.get(20..20 + usize::from(u16::from_be_bytes([len_hi, len_lo])))?;
    while let [kind_hi, kind_lo, len_hi, len_lo, ..] = *attrs {
        let len = usize::from(u16::from_be_bytes([len_hi, len_lo]));
        let data = attrs.get(4..4 + len)?;
        attrs = attrs.get(4 + len.next_multiple_of(4)..)?;
        if [kind_hi, kind_lo] == [0, 0x20]
            && let [_, 1, hi, lo, a, b, c, d] = *data
        {
            let port = u16::from_be_bytes([hi ^ COOKIE[0], lo ^ COOKIE[1]]);
            let ip = Ipv4Addr::new(a ^ COOKIE[0], b ^ COOKIE[1], c ^ COOKIE[2], d ^ COOKIE[3]);
            return (port != 0).then(|| SocketAddrV4::new(ip, port));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn slow_stun_resolution_has_a_separate_deadline_from_binding() {
        use std::cell::Cell;
        use std::future::pending;
        use std::task::Poll;

        use futures::poll;
        use tokio::sync::oneshot;
        use tokio::time::advance;

        let (resolved, dns) = oneshot::channel();
        let dns = Cell::new(Some(dns));
        let (replied, response) = oneshot::channel();
        let response = Cell::new(Some(response));
        let started = Cell::new(0);
        let addr: SocketAddrV4 = "192.0.2.1:3478".parse().unwrap();
        let mapping: SocketAddrV4 = "198.51.100.1:41455".parse().unwrap();
        let mut check = std::pin::pin!(sample(
            |server| {
                let (started, dns) = (&started, &dns);
                async move {
                    started.set(started.get() + 1);
                    if server == SERVERS[0] {
                        dns.take().unwrap().await.ok()
                    } else {
                        pending().await
                    }
                }
            },
            |server| {
                assert_eq!(server, SocketAddr::V4(addr));
                let response = response.take().unwrap();
                async move { response.await.ok().flatten() }
            },
        ));
        assert!(poll!(&mut check).is_pending());
        assert_eq!(started.get(), 2);
        advance(Duration::from_millis(1750)).await;
        resolved.send(SocketAddr::V4(addr)).unwrap();
        assert!(poll!(&mut check).is_pending());
        advance(Duration::from_millis(251)).await;
        assert!(poll!(&mut check).is_pending());
        assert!(response.take().is_none());
        advance(Duration::from_millis(1250)).await;
        replied.send(Some(mapping)).unwrap();
        assert_eq!(poll!(&mut check), Poll::Ready(Some(mapping)));
    }

    #[test]
    fn stun_binding_decodes_only_a_matching_complete_ipv4_response() {
        let mut request = [0; 20];
        request[4..8].copy_from_slice(&COOKIE);
        request[8..].fill(42);
        let mut response = request.to_vec();
        response[..4].copy_from_slice(&[1, 1, 0, 20]);
        response.extend([0x80, 0x22, 0, 1, b'x', 0, 0, 0]);
        response.extend([0, 0x20, 0, 8, 0, 1, 0x80, 0xfd, 0x1f, 0x12, 0xa4, 0x43]);
        assert_eq!(
            mapped(&response, &request),
            Some("62.0.0.1:41455".parse().unwrap())
        );
        assert_eq!(mapped(&response[..response.len() - 1], &request), None);
        response[8] ^= 1;
        assert_eq!(mapped(&response, &request), None);
    }
}
