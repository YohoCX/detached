use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::ops::RangeInclusive;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use futures::StreamExt;
use futures::future::join_all;
use iroh::endpoint::{Connection, Path, PathId, RecvStream};
use iroh::unstable_net_report::NetReport;
use iroh::{Endpoint, EndpointAddr, EndpointId, TransportAddr, Watcher};
use tokio::sync::{Mutex as AsyncMutex, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, timeout, timeout_at};
use tokio_util::sync::CancellationToken;

mod stun;
pub(super) use stun::fresh_mapping;

const PORTS: u16 = 96;
const FRESH_PORTS: u16 = 64;
const PUNCH_WINDOW: Duration = Duration::from_secs(5);
const ROUND: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_secs(60);
// iroh adds a new window's candidates before it drops the old ones.
pub(super) const MAX_CANDIDATES: u8 = 2 * PORTS as u8 + 32;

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
    pub(super) remembered: watch::Sender<BTreeMap<EndpointId, Mapping>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mapping {
    Observed(SocketAddrV4),
    Sampled(SocketAddrV4),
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

    pub(super) async fn observe(
        &self,
        conn: &Connection,
        observation: &watch::Sender<Observation>,
    ) -> Result<()> {
        // The host opens this stream after it sees an IP path.
        let stream = conn.accept_uni().await?;
        let (result, ()) = tokio::join!(
            read_observations(stream, observation),
            self.remember(conn, observation),
        );
        result
    }

    async fn remember(&self, conn: &Connection, observation: &watch::Sender<Observation>) {
        let mut paths = conn.paths_stream();
        let mut reports = observation.subscribe();
        let host = conn.remote_id();
        loop {
            tokio::select! {
                update = paths.next() => if update.is_none() { return },
                _ = reports.changed() => {}
            }
            let current = conn.paths();
            if let Some(path) = current.iter().find(|path| path.is_selected())
                && matches!(path.remote_addr(), TransportAddr::Ip(SocketAddr::V4(_)))
                && let Some(&addr) = reports.borrow_and_update().paths.get(&path.id())
            {
                self.remembered.send_if_modified(|known| {
                    known.insert(host, Mapping::Observed(addr)) != Some(Mapping::Observed(addr))
                });
            }
        }
    }

    // A failed or relayed-only dial pins a mapping just above the host's first sample.
    pub(super) fn sampled(&self, host: EndpointId, fresh: SocketAddrV4) {
        self.remembered.send_if_modified(|known| {
            !known.contains_key(&host) && known.insert(host, Mapping::Sampled(fresh)).is_none()
        });
    }

    fn initial_windows(
        &self,
        host: EndpointId,
        fresh: Option<SocketAddrV4>,
    ) -> impl Iterator<Item = (Ipv4Addr, RangeInclusive<u16>)> {
        let above = |addr: SocketAddrV4| {
            let port = addr.port();
            Some((
                *addr.ip(),
                port.checked_add(1)?..=port.saturating_add(FRESH_PORTS),
            ))
        };
        let known = self.remembered.borrow().get(&host).copied();
        let first = match known {
            Some(Mapping::Observed(addr)) => {
                let port = addr.port();
                Some((
                    *addr.ip(),
                    port.saturating_sub(4).max(1)..=port.saturating_add(16),
                ))
            }
            Some(Mapping::Sampled(addr)) => above(addr),
            None => None,
        };
        let fresh = fresh.filter(|fresh| known != Some(Mapping::Sampled(*fresh)));
        first.into_iter().chain(fresh.and_then(above))
    }

    pub(super) async fn run(
        &self,
        endpoint: &Endpoint,
        conn: &Connection,
        observation: &watch::Sender<Observation>,
        sample: Option<JoinHandle<Option<SocketAddrV4>>>,
        stop: CancellationToken,
        mut checked: Option<oneshot::Sender<()>>,
    ) {
        let mut paths = conn.paths_stream();
        if checked.is_none()
            && stop
                .run_until_cancelled(paths.wait_any(|path| path.is_selected() && path.is_relay()))
                .await
                .flatten()
                .is_none()
        {
            return;
        }
        let punch_deadline = Instant::now() + PUNCH_WINDOW;
        let retry = checked.is_none() && sample.is_some();
        let initial = async {
            let mut fresh = match sample {
                Some(sample) => sample.await.ok().flatten(),
                None => None,
            };
            if fresh.is_none() && retry {
                fresh = fresh_mapping().await;
            }
            fresh
        };
        let fresh = tokio::select! {
            _ = stop.cancelled() => return,
            _ = paths.wait_any(direct) => return,
            fresh = initial => fresh,
        };
        let mut windows = self.initial_windows(conn.remote_id(), fresh).peekable();
        if checked.is_none() && windows.peek().is_none() {
            tokio::select! {
                _ = stop.cancelled() => return,
                result = timeout_at(punch_deadline, paths.wait_any(direct)) => if result.is_ok() { return },
            }
        }
        for (ip, ports) in windows {
            if self
                .probe(endpoint, conn, observation, ip, ports, &stop)
                .await
            {
                return;
            }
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
                        .probe(endpoint, conn, observation, *base.ip(), window, &stop)
                        .await
                    {
                        return;
                    }
                    if mapping(reports.get()) != Some(base) {
                        continue 'sweep;
                    }
                }
            }
            if let Some(done) = checked.take() {
                _ = done.send(());
            }
            tokio::select! {
                _ = stop.cancelled() => return,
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
        stop: &CancellationToken,
    ) -> bool {
        let mut paths = conn.paths_stream();
        let _lease = tokio::select! {
            _ = stop.cancelled() => return true,
            _ = paths.wait_any(direct) => return true,
            lease = self.lease.lock() => lease,
        };
        if stop.is_cancelled()
            || conn.close_reason().is_some()
            || conn.paths().iter().any(|path| direct(&path))
        {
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
        let finished = tokio::select! {
            _ = stop.cancelled() => true,
            result = timeout(ROUND, paths.wait_any(direct)) => result.is_ok(),
        };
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
    paths: BTreeMap<PathId, SocketAddrV4>,
}

impl Observation {
    pub(super) fn is_predicted(&self, id: PathId) -> bool {
        self.paths
            .get(&id)
            .is_some_and(|addr| self.candidates.contains(&SocketAddr::V4(*addr)))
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

async fn read_observations(
    mut stream: RecvStream,
    observation: &watch::Sender<Observation>,
) -> Result<()> {
    let mut bytes = [0; 10];
    while stream.read_exact(&mut bytes).await.is_ok() {
        let id = PathId::from(u32::from_be_bytes(bytes[..4].try_into()?));
        let ip = Ipv4Addr::new(bytes[4], bytes[5], bytes[6], bytes[7]);
        let port = u16::from_be_bytes([bytes[8], bytes[9]]);
        observation.send_modify(|state| {
            state.paths.insert(id, SocketAddrV4::new(ip, port));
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
    fn reconnect_tries_the_hosts_remembered_mapping_before_fresh_stun() {
        let prediction = Prediction::default();
        let host = iroh::SecretKey::generate().public();
        let other = iroh::SecretKey::generate().public();
        let remembered = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 1), 20_000);
        let fresh = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 2), 60_000);
        prediction.sampled(host, fresh);
        prediction.sampled(host, remembered);
        assert!(
            prediction
                .initial_windows(host, Some(fresh))
                .eq([(*fresh.ip(), 60_001..=60_064)])
        );
        let next = SocketAddrV4::new(*fresh.ip(), 60_500);
        assert!(prediction.initial_windows(host, Some(next)).eq([
            (*fresh.ip(), 60_001..=60_064),
            (*fresh.ip(), 60_501..=60_564),
        ]));
        prediction
            .remembered
            .send_modify(|known| _ = known.insert(host, Mapping::Observed(remembered)));

        assert!(prediction.initial_windows(host, Some(fresh)).eq([
            (*remembered.ip(), 19_996..=20_016),
            (*fresh.ip(), 60_001..=60_064),
        ]));
        assert!(
            prediction
                .initial_windows(other, Some(fresh))
                .eq([(*fresh.ip(), 60_001..=60_064)])
        );
        assert!(prediction.initial_windows(other, None).next().is_none());
        assert!(
            prediction
                .initial_windows(host, None)
                .eq([(*remembered.ip(), 19_996..=20_016)])
        );
    }

    #[test]
    fn prediction_windows_are_contiguous_bounded_and_do_not_wrap() {
        let prediction = Prediction::default();
        let host = iroh::SecretKey::generate().public();
        let mut mapping = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 1), u16::MAX - 2);
        assert_eq!(
            prediction.initial_windows(host, Some(mapping)).next(),
            Some((*mapping.ip(), u16::MAX - 1..=u16::MAX))
        );
        mapping.set_port(u16::MAX);
        assert!(
            prediction
                .initial_windows(host, Some(mapping))
                .next()
                .is_none()
        );
        let observe = |mapping| {
            prediction
                .remembered
                .send_modify(|known| _ = known.insert(host, Mapping::Observed(mapping)))
        };
        observe(mapping);
        assert_eq!(
            prediction.initial_windows(host, None).next(),
            Some((*mapping.ip(), u16::MAX - 4..=u16::MAX))
        );
        mapping.set_port(2);
        observe(mapping);
        assert_eq!(
            prediction.initial_windows(host, None).next(),
            Some((*mapping.ip(), 1..=18))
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
