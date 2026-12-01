use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use futures::StreamExt;
use futures::future::join_all;
use iroh::endpoint::{Connection, PathId};
use iroh::{Endpoint, EndpointAddr, TransportAddr, Watcher};
use tokio::sync::{Mutex as AsyncMutex, watch};
use tokio::time::timeout;

const PORTS: u16 = 128;
const PUNCH_WINDOW: Duration = Duration::from_secs(5);
pub(super) const MAX_CANDIDATES: u8 = PORTS as u8 + 32;

fn guesses(mapping: SocketAddrV4) -> impl Iterator<Item = SocketAddr> {
    let end = mapping.port().saturating_add(PORTS);
    (mapping.port()..end).map(move |port| SocketAddrV4::new(*mapping.ip(), port + 1).into())
}

#[derive(Default)]
pub(super) struct Prediction {
    lease: AsyncMutex<()>,
    active: Mutex<Arc<BTreeSet<SocketAddr>>>,
}

impl Prediction {
    pub(super) fn addr(&self, endpoint: &Endpoint) -> EndpointAddr {
        let active = self.active.lock().unwrap();
        let mut addr = endpoint.addr();
        addr.addrs.retain(|addr| match addr {
            TransportAddr::Ip(addr) => !active.contains(addr),
            _ => true,
        });
        addr
    }

    pub(super) async fn run(
        &self,
        endpoint: &Endpoint,
        conn: &Connection,
        observation: &watch::Sender<Observation>,
    ) {
        let mut paths = conn.paths_stream();
        if paths
            .wait_any(|path| path.is_selected() && path.is_relay())
            .await
            .is_none()
        {
            return;
        }
        if timeout(
            PUNCH_WINDOW,
            paths.wait_any(|path| path.is_selected() && path.is_ip()),
        )
        .await
        .is_ok()
        {
            return;
        }
        let mut reports = endpoint.net_report().stream();
        tokio::select! {
            _ = paths.wait_any(|path| path.is_selected() && path.is_ip()) => return,
            () = async {
                while let Some(report) = reports.next().await {
                    if report.is_some_and(|report| {
                        report.mapping_varies_by_dest_ipv4 != Some(false) && report.global_v4.is_some()
                    }) {
                        break;
                    }
                }
            } => {}
        }
        let _lease = self.lease.lock().await;
        if conn.close_reason().is_some()
            || conn
                .paths()
                .iter()
                .any(|path| path.is_selected() && path.is_ip())
        {
            return;
        }
        let Some(report) = endpoint.net_report().get() else {
            return;
        };
        let Some(mapping) = report.global_v4 else {
            return;
        };
        if report.mapping_varies_by_dest_ipv4 == Some(false) {
            return;
        }
        let addr = endpoint.addr();
        let candidates: Arc<BTreeSet<_>> = Arc::new(
            guesses(mapping)
                .filter(|guess| !addr.ip_addrs().any(|addr| addr == guess))
                .collect(),
        );
        if candidates.is_empty() {
            return;
        }
        *self.active.lock().unwrap() = candidates.clone();
        observation.send_modify(|state| state.candidates = candidates.clone());
        join_all(
            candidates
                .iter()
                .map(|addr| endpoint.add_external_addr(*addr)),
        )
        .await;
        _ = timeout(
            PUNCH_WINDOW,
            paths.wait_any(|path| path.is_selected() && path.is_ip()),
        )
        .await;
        let mut addresses = endpoint.watch_addr().stream();
        join_all(
            candidates
                .iter()
                .map(|addr| endpoint.remove_external_addr(addr)),
        )
        .await;
        _ = timeout(PUNCH_WINDOW, async {
            while let Some(address) = addresses.next().await {
                if address.ip_addrs().all(|addr| !candidates.contains(addr)) {
                    break;
                }
            }
        })
        .await;
        *self.active.lock().unwrap() = Arc::default();
    }
}

#[derive(Default)]
pub(super) struct Observation {
    candidates: Arc<BTreeSet<SocketAddr>>,
    paths: BTreeMap<PathId, SocketAddr>,
}

impl Observation {
    pub(super) fn is_predicted(&self, id: PathId) -> bool {
        self.paths
            .get(&id)
            .is_some_and(|addr| self.candidates.contains(addr))
    }
}

pub(super) async fn report(conn: &Connection) -> Result<()> {
    let mut paths = conn.paths_stream();
    let mut sent = BTreeMap::new();
    let mut stream = None;
    while let Some(paths) = paths.next().await {
        sent.retain(|id, _| paths.get(*id).is_some());
        for path in paths.iter() {
            let TransportAddr::Ip(SocketAddr::V4(addr)) = path.remote_addr() else {
                continue;
            };
            if sent.insert(path.id(), *addr) == Some(*addr) {
                continue;
            }
            let mut bytes = [0; 10];
            // PathId exposes its numeric value through Display.
            bytes[..4].copy_from_slice(&path.id().to_string().parse::<u32>()?.to_be_bytes());
            bytes[4..8].copy_from_slice(&addr.ip().octets());
            bytes[8..].copy_from_slice(&addr.port().to_be_bytes());
            if stream.is_none() {
                stream = Some(conn.open_uni().await?);
            }
            stream.as_mut().unwrap().write_all(&bytes).await?;
        }
    }
    Ok(())
}

pub(super) async fn observe(
    conn: &Connection,
    observation: &watch::Sender<Observation>,
) -> Result<()> {
    let mut stream = conn.accept_uni().await?;
    let mut bytes = [0; 10];
    while stream.read_exact(&mut bytes).await.is_ok() {
        let id = PathId::from(u32::from_be_bytes(bytes[..4].try_into()?));
        let ip = Ipv4Addr::new(bytes[4], bytes[5], bytes[6], bytes[7]);
        let port = u16::from_be_bytes([bytes[8], bytes[9]]);
        observation.send_modify(|state| {
            state.paths.insert(id, SocketAddrV4::new(ip, port).into());
            if state.paths.len() > 16 {
                state.paths.pop_first();
            }
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn predictions_are_ascending_bounded_and_do_not_wrap() {
        let mapping = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 60000);
        let ports: Vec<_> = guesses(mapping).map(|addr| addr.port()).collect();
        assert_eq!(ports, (60001..=60128).collect::<Vec<_>>());
        let mapping = SocketAddrV4::new(*mapping.ip(), u16::MAX - 2);
        assert_eq!(
            guesses(mapping).map(|addr| addr.port()).collect::<Vec<_>>(),
            [u16::MAX - 1, u16::MAX],
        );
    }
}
