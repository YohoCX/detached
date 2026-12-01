use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::ops::RangeInclusive;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use futures::StreamExt;
use futures::future::join_all;
use iroh::endpoint::{Connection, Path, PathId};
use iroh::unstable_net_report::NetReport;
use iroh::{Endpoint, EndpointAddr, TransportAddr, Watcher};
use tokio::sync::{Mutex as AsyncMutex, watch};
use tokio::time::timeout;

mod stun;
pub(super) use stun::fresh_mapping;

const PORTS: u16 = 128;
const FRESH_PORTS: u16 = 64;
const PUNCH_WINDOW: Duration = Duration::from_secs(5);
const ROUND: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_secs(60);
pub(super) const MAX_CANDIDATES: u8 = PORTS as u8 + 32;

fn fresh_ports(port: u16) -> impl Iterator<Item = u16> {
    (port..port.saturating_add(FRESH_PORTS)).map(|port| port + 1)
}

fn sweep(port: u16) -> impl Iterator<Item = RangeInclusive<u16>> {
    let end = port.saturating_add(4096);
    (port.saturating_sub(32).max(1)..=end)
        .step_by(usize::from(PORTS))
        .map(move |start| start..=start.saturating_add(PORTS - 1).min(end))
}

fn direct(path: &Path<'_>) -> bool {
    path.is_selected() && path.is_ip()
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
        fresh: Option<SocketAddrV4>,
    ) {
        let mut paths = conn.paths_stream();
        if paths
            .wait_any(|path| path.is_selected() && path.is_relay())
            .await
            .is_none()
        {
            return;
        }
        if let Some(mapping) = fresh {
            if self
                .probe(
                    endpoint,
                    conn,
                    observation,
                    *mapping.ip(),
                    fresh_ports(mapping.port()),
                )
                .await
            {
                return;
            }
        } else if timeout(PUNCH_WINDOW, paths.wait_any(direct)).await.is_ok() {
            return;
        }

        let mut reports = endpoint.net_report();
        let mapping = |report: Option<NetReport>| {
            report
                .filter(|report| report.mapping_varies_by_dest_ipv4 != Some(false))
                .and_then(|report| report.global_v4)
        };
        'sweep: loop {
            if let Some(base) = mapping(reports.get()) {
                for window in sweep(base.port()) {
                    if self
                        .probe(endpoint, conn, observation, *base.ip(), window)
                        .await
                    {
                        return;
                    }
                    if mapping(reports.get()).is_none_or(|next| next.ip() != base.ip()) {
                        continue 'sweep;
                    }
                }
            }
            tokio::select! {
                _ = paths.wait_any(direct) => return,
                update = timeout(RETRY, reports.updated()) => {
                    if update.is_ok_and(|report| report.is_err()) {
                        return;
                    }
                }
            }
        }
    }

    async fn probe(
        &self,
        endpoint: &Endpoint,
        conn: &Connection,
        observation: &watch::Sender<Observation>,
        ip: Ipv4Addr,
        ports: impl Iterator<Item = u16>,
    ) -> bool {
        let mut paths = conn.paths_stream();
        let _lease = tokio::select! {
            _ = paths.wait_any(direct) => return true,
            lease = self.lease.lock() => lease,
        };
        if conn.close_reason().is_some() || conn.paths().iter().any(|path| direct(&path)) {
            return true;
        }
        let addr = endpoint.addr();
        let candidates: Arc<BTreeSet<_>> = Arc::new(
            ports
                .map(|port| SocketAddr::V4(SocketAddrV4::new(ip, port)))
                .filter(|guess| !addr.ip_addrs().any(|addr| addr == guess))
                .collect(),
        );
        if candidates.is_empty() {
            return false;
        }
        *self.active.lock().unwrap() = candidates.clone();
        observation.send_modify(|state| state.candidates.extend(candidates.iter().copied()));
        join_all(
            candidates
                .iter()
                .map(|addr| endpoint.add_external_addr(*addr)),
        )
        .await;
        let finished = timeout(ROUND, paths.wait_any(direct)).await.is_ok();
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
        finished
    }
}

#[derive(Default)]
pub(super) struct Observation {
    candidates: BTreeSet<SocketAddr>,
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
    fn prediction_windows_are_contiguous_bounded_and_do_not_wrap() {
        assert!(fresh_ports(60000).eq(60001..=60064));
        assert_eq!(
            fresh_ports(u16::MAX - 2).collect::<Vec<_>>(),
            [u16::MAX - 1, u16::MAX]
        );
        let windows: Vec<_> = sweep(60000).collect();
        assert!(
            windows
                .iter()
                .all(|window| window.len() <= usize::from(PORTS))
        );
        assert_eq!(
            windows.into_iter().flatten().collect::<Vec<_>>(),
            (59968..=64096).collect::<Vec<_>>()
        );
        assert_eq!(sweep(8).next().unwrap().start(), &1);
        assert_eq!(sweep(65000).last().unwrap().end(), &u16::MAX);
    }
}
