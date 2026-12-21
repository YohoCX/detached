use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::future::Future;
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
use tokio::time::{Instant, timeout, timeout_at};
use tokio_util::sync::CancellationToken;

mod saved;
mod stun;
pub use saved::SavedMapping;
use saved::{REFRESH_AFTER, extract_saved, unix_now};
pub(super) use stun::Stun;

const PORTS: u16 = 96;
const FRESH_PORTS: u16 = 64;
const SPAN: u16 = 4096;
pub(super) const STUN_WAIT: Duration = Duration::from_millis(1500);
const PUNCH_WINDOW: Duration = Duration::from_secs(5);
const ROUND: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_secs(60);
// iroh adds a new window's candidates before it drops the old ones.
pub(super) const MAX_CANDIDATES: u8 = 2 * PORTS as u8 + 32;

// Alternates windows above and below the base: a late check's mapping is older than the base.
fn sweep(port: u16) -> impl Iterator<Item = RangeInclusive<u16>> {
    let (low, high) = (port.saturating_sub(SPAN).max(1), port.saturating_add(SPAN));
    let start = port.saturating_sub(32).max(1);
    let mut up = (start..=high)
        .step_by(usize::from(PORTS))
        .map(move |first| first..=first.saturating_add(PORTS - 1).min(high));
    let mut down = (low..start)
        .rev()
        .step_by(usize::from(PORTS))
        .map(move |last| last.saturating_sub(PORTS - 1).max(low)..=last);
    let mut flip = false;
    std::iter::from_fn(move || {
        flip = !flip;
        if flip {
            up.next().or_else(|| down.next())
        } else {
            down.next().or_else(|| up.next())
        }
    })
}

// The first packet to the host can create the mapping, so the sample goes out before it.
pub(super) async fn sampled<T>(
    sample: Option<impl Future<Output = Option<SocketAddrV4>>>,
    dial: impl Future<Output = T>,
) -> (Sample, T) {
    let sample = match sample {
        Some(sample) => timeout(STUN_WAIT, sample)
            .await
            .ok()
            .flatten()
            .map_or(Sample::NoAnswer, Sample::Before),
        None => Sample::Skipped,
    };
    (sample, dial.await)
}

fn direct(path: &Path<'_>) -> bool {
    path.is_selected() && path.is_ip()
}

pub(super) struct InitialWindow {
    pub(super) ip: Ipv4Addr,
    pub(super) ports: RangeInclusive<u16>,
    pub(super) remembered: Option<Mapping>,
}

pub(super) fn initial_windows(
    known: Option<Mapping>,
    sample: Sample,
) -> impl Iterator<Item = InitialWindow> {
    let first = match known {
        Some(Mapping::Observed { addr, .. }) => {
            let port = addr.port();
            Some(InitialWindow {
                ip: *addr.ip(),
                ports: port.saturating_sub(4).max(1)..=port.saturating_add(16),
                remembered: known,
            })
        }
        Some(Mapping::Sampled(addr)) => {
            Sample::Before(addr)
                .window()
                .map(|(ip, ports)| InitialWindow {
                    ip,
                    ports,
                    remembered: known,
                })
        }
        None => None,
    };
    let fresh = match (known, sample) {
        (Some(Mapping::Sampled(known)), Sample::Before(fresh)) if known == fresh => None,
        _ => sample.window().map(|(ip, ports)| InitialWindow {
            ip,
            ports,
            remembered: None,
        }),
    };
    first.into_iter().chain(fresh)
}

#[derive(Default)]
pub(super) struct Prediction {
    pub(super) stun: Stun,
    lease: AsyncMutex<()>,
    active: Mutex<Arc<BTreeSet<SocketAddr>>>,
    pub(super) remembered: watch::Sender<BTreeMap<EndpointId, Mapping>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mapping {
    Observed { addr: SocketAddrV4, saved_at: u64 },
    Sampled(SocketAddrV4),
}

impl Mapping {
    fn is_expired(self, now: u64) -> bool {
        self.saved().is_some_and(|saved| saved.is_expired(now))
    }

    pub(super) fn saved(self) -> Option<SavedMapping> {
        match self {
            Self::Observed { addr, saved_at } => Some(SavedMapping { addr, saved_at }),
            Self::Sampled(_) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Sample {
    #[default]
    Skipped,
    NoAnswer,
    Before(SocketAddrV4),
    After(SocketAddrV4),
}

impl Sample {
    fn window(self) -> Option<(Ipv4Addr, RangeInclusive<u16>)> {
        match self {
            Self::Before(addr) => Some((
                *addr.ip(),
                addr.port().checked_add(1)?..=addr.port().saturating_add(FRESH_PORTS),
            )),
            Self::After(addr) => Some((
                *addr.ip(),
                addr.port().saturating_sub(FRESH_PORTS).max(1)..=addr.port().checked_sub(1)?,
            )),
            _ => None,
        }
        .filter(|(_, ports)| !ports.is_empty())
    }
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

    pub(super) fn seed(&self, saved: BTreeMap<EndpointId, SavedMapping>) {
        self.seed_at(saved, unix_now());
    }

    pub(super) fn seed_at(&self, saved: BTreeMap<EndpointId, SavedMapping>, now: u64) {
        self.remembered.send_if_modified(|known| {
            let mut changed = false;
            for (host, mapping) in saved {
                if mapping.is_expired(now) || known.contains_key(&host) {
                    continue;
                }
                known.insert(
                    host,
                    Mapping::Observed {
                        addr: mapping.addr,
                        saved_at: mapping.saved_at,
                    },
                );
                changed = true;
            }
            changed
        });
    }

    pub(super) fn saved_mappings(&self) -> BTreeMap<EndpointId, SavedMapping> {
        self.saved_mappings_at(unix_now())
    }

    pub(super) fn saved_mappings_at(&self, now: u64) -> BTreeMap<EndpointId, SavedMapping> {
        extract_saved(&self.remembered.borrow(), now)
    }

    pub(super) fn watch_saved(
        &self,
    ) -> impl futures::Stream<Item = BTreeMap<EndpointId, SavedMapping>> + Send + 'static {
        let rx = self.remembered.subscribe();
        let last = extract_saved(&rx.borrow(), unix_now());
        futures::stream::unfold((rx, last), |(mut rx, mut last)| async move {
            loop {
                rx.changed().await.ok()?;
                let next = extract_saved(&rx.borrow_and_update(), unix_now());
                if next != last {
                    last = next.clone();
                    return Some((next, (rx, last)));
                }
            }
        })
    }

    pub(super) fn record_observed(&self, host: EndpointId, addr: SocketAddrV4, now: u64) {
        self.remembered.send_if_modified(|known| {
            if let Some(Mapping::Observed {
                addr: prev,
                saved_at,
            }) = known.get(&host).copied()
                && prev == addr
                && now.saturating_sub(saved_at) < REFRESH_AFTER.as_secs()
            {
                return false;
            }
            known.insert(
                host,
                Mapping::Observed {
                    addr,
                    saved_at: now,
                },
            );
            true
        });
    }

    pub(super) fn lookup_remembered(&self, host: EndpointId, now: u64) -> Option<Mapping> {
        let current = self.remembered.borrow().get(&host).copied()?;
        if current.is_expired(now) {
            self.remembered.send_if_modified(|known| {
                if known.get(&host).is_some_and(|m| m.is_expired(now)) {
                    known.remove(&host);
                    true
                } else {
                    false
                }
            });
            return None;
        }
        Some(current)
    }

    pub(super) fn expire_failed(&self, host: EndpointId, failed: Mapping) {
        self.remembered.send_if_modified(|known| {
            if known.get(&host) == Some(&failed) {
                known.remove(&host);
                true
            } else {
                false
            }
        });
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
                self.record_observed(host, addr, unix_now());
            }
        }
    }

    // A failed or relayed-only dial pins a mapping just above the host's first sample.
    pub(super) fn sampled(&self, host: EndpointId, fresh: SocketAddrV4) {
        self.sampled_at(host, fresh, unix_now());
    }

    pub(super) fn sampled_at(&self, host: EndpointId, fresh: SocketAddrV4, now: u64) {
        self.remembered.send_if_modified(|known| {
            if known.get(&host).is_some_and(|m| !m.is_expired(now)) {
                return false;
            }
            known.insert(host, Mapping::Sampled(fresh));
            true
        });
    }

    // `Sample::NoAnswer` takes a late sample once the relay carries the connection.
    pub(super) async fn run(
        &self,
        endpoint: &Endpoint,
        conn: &Connection,
        observation: &watch::Sender<Observation>,
        mut sample: Sample,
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
        let mut reports = endpoint.net_report();
        let mapping = |report: Option<NetReport>| {
            report
                .filter(|report| report.mapping_varies_by_dest_ipv4 != Some(false))
                .and_then(|report| report.global_v4)
        };
        if sample == Sample::NoAnswer {
            sample = tokio::select! {
                _ = stop.cancelled() => return,
                _ = paths.wait_any(direct) => return,
                late = timeout(STUN_WAIT, self.stun.mapping()) => late.ok().flatten().map_or(Sample::NoAnswer, Sample::After),
            };
        }
        let host = conn.remote_id();
        let known = self.lookup_remembered(host, unix_now());
        observation.send_modify(|state| {
            state.tried = Tried {
                stun: sample,
                remembered: known,
                qad: mapping(reports.get()),
                ..Tried::default()
            }
        });
        let mut windows = initial_windows(known, sample).peekable();
        if checked.is_none() && windows.peek().is_none() {
            tokio::select! {
                _ = stop.cancelled() => return,
                result = timeout_at(punch_deadline, paths.wait_any(direct)) => if result.is_ok() { return },
            }
        }
        for window in windows {
            if self
                .probe(endpoint, conn, observation, window.ip, window.ports, &stop)
                .await
            {
                return;
            }
            if let Some(failed) = window.remembered {
                self.expire_failed(host, failed);
            }
        }

        'sweep: loop {
            if let Some(base) = mapping(reports.get()) {
                observation.send_modify(|state| state.tried.qad = Some(base));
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
        let ports = |addr: Option<&SocketAddr>| addr.map_or(0, SocketAddr::port);
        let (first, last) = (ports(candidates.first()), ports(candidates.last()));
        observation.send_modify(|state| {
            state.candidates.extend(candidates.iter().copied());
            let tried = &mut state.tried;
            tried.windows += 1;
            tried.ports = Some(match tried.ports {
                Some((low, high)) => (low.min(first), high.max(last)),
                None => (first, last),
            });
        });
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
            || stop.is_cancelled()
            || conn.close_reason().is_some()
            || conn.paths().iter().any(|path| direct(&path))
    }
}

#[derive(Default)]
pub(super) struct Observation {
    candidates: BTreeSet<SocketAddr>,
    paths: BTreeMap<PathId, SocketAddrV4>,
    pub(super) tried: Tried,
}

#[derive(Default)]
pub(super) struct Tried {
    stun: Sample,
    remembered: Option<Mapping>,
    qad: Option<SocketAddrV4>,
    windows: u32,
    ports: Option<(u16, u16)>,
}

impl fmt::Display for Tried {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.stun {
            Sample::Skipped => write!(f, "STUN skipped")?,
            Sample::NoAnswer => write!(f, "STUN no answer")?,
            Sample::Before(addr) => write!(f, "STUN {addr} before dial")?,
            Sample::After(addr) => write!(f, "STUN {addr} after dial")?,
        }
        match self.remembered {
            Some(Mapping::Observed { addr, .. }) => write!(f, " · remembered {addr} seen")?,
            Some(Mapping::Sampled(addr)) => write!(f, " · remembered {addr} sampled")?,
            None => write!(f, " · nothing remembered")?,
        }
        match self.qad {
            Some(addr) => write!(f, " · QAD {addr}")?,
            None => write!(f, " · no QAD mapping")?,
        }
        match self.ports {
            Some((low, high)) => write!(f, " · {} windows, ports {low}–{high}", self.windows),
            None => write!(f, " · no windows"),
        }
    }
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

    fn addr(port: u16) -> SocketAddrV4 {
        SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 1), port)
    }

    fn windows(known: Option<Mapping>, sample: Sample) -> Vec<(u16, u16)> {
        initial_windows(known, sample)
            .map(|window| (*window.ports.start(), *window.ports.end()))
            .collect()
    }

    #[test]
    fn reconnect_tries_the_hosts_remembered_mapping_before_the_fresh_sample() {
        let prediction = Prediction::default();
        let host = iroh::SecretKey::generate().public();
        prediction.sampled(host, addr(60_000));
        prediction.sampled(host, addr(20_000));
        let known = prediction.remembered.borrow().get(&host).copied();
        assert_eq!(known, Some(Mapping::Sampled(addr(60_000))));
        assert_eq!(
            windows(known, Sample::Before(addr(60_000))),
            [(60_001, 60_064)]
        );
        assert_eq!(
            windows(known, Sample::Before(addr(60_500))),
            [(60_001, 60_064), (60_501, 60_564)]
        );
        assert_eq!(
            windows(known, Sample::After(addr(61_000))),
            [(60_001, 60_064), (60_936, 60_999)]
        );
        let observed = Some(Mapping::Observed {
            addr: addr(20_000),
            saved_at: 1_000,
        });
        assert_eq!(
            windows(observed, Sample::Before(addr(60_000))),
            [(19_996, 20_016), (60_001, 60_064)]
        );
        assert_eq!(windows(observed, Sample::NoAnswer), [(19_996, 20_016)]);
        assert!(windows(None, Sample::Skipped).is_empty());
    }

    #[test]
    fn prediction_windows_are_bounded_and_do_not_wrap() {
        let before = |port| windows(None, Sample::Before(addr(port)));
        let after = |port| windows(None, Sample::After(addr(port)));
        assert_eq!(before(u16::MAX - 2), [(u16::MAX - 1, u16::MAX)]);
        assert!(before(u16::MAX).is_empty());
        assert_eq!(after(30), [(1, 29)]);
        assert!(after(1).is_empty());
        let observed = |port| {
            Some(Mapping::Observed {
                addr: addr(port),
                saved_at: 1_000,
            })
        };
        assert_eq!(
            windows(observed(u16::MAX), Sample::Skipped),
            [(u16::MAX - 4, u16::MAX)]
        );
        assert_eq!(windows(observed(2), Sample::Skipped), [(1, 18)]);
    }

    #[test]
    fn the_sweep_alternates_around_the_base_and_covers_it_once() {
        let windows: Vec<_> = sweep(60_000).collect();
        assert_eq!(
            windows[..3],
            [59_968..=60_063, 59_872..=59_967, 60_064..=60_159]
        );
        assert!(
            windows
                .iter()
                .all(|window| window.len() <= usize::from(PORTS))
        );
        let mut ports: Vec<_> = windows.into_iter().flatten().collect();
        ports.sort();
        assert_eq!(ports, (55_904..=64_096).collect::<Vec<_>>());
        // The two-NAT test's mapping sits at QAD + 400.
        assert_eq!(
            sweep(20_000).position(|window| window.contains(&20_400)),
            Some(8)
        );
        let low: Vec<_> = sweep(8).flatten().collect();
        assert_eq!(low, (1..=4104).collect::<Vec<_>>());
        let high: Vec<_> = sweep(65_000).flatten().collect();
        assert_eq!(high.iter().min(), Some(&60_904));
        assert_eq!(high.iter().max(), Some(&u16::MAX));
        assert_eq!(high.len(), usize::from(u16::MAX - 60_904) + 1);
    }

    #[tokio::test(start_paused = true)]
    async fn the_sample_completes_before_the_dial_or_its_deadline() {
        use std::cell::Cell;
        use std::future::{pending, ready};
        use std::task::Poll;

        use futures::poll;
        use tokio::time::advance;

        let dialed = Cell::new(false);
        let dial = || async { dialed.set(true) };
        let mut slow = std::pin::pin!(sampled(Some(pending()), dial()));
        assert!(poll!(&mut slow).is_pending());
        advance(STUN_WAIT - Duration::from_millis(1)).await;
        assert!(poll!(&mut slow).is_pending());
        assert!(!dialed.get());
        advance(Duration::from_millis(1)).await;
        assert_eq!(
            poll!(&mut slow).map(|(sample, ())| sample),
            Poll::Ready(Sample::NoAnswer)
        );
        assert!(dialed.take());

        let (answer, sample) = tokio::sync::oneshot::channel();
        let mut quick = std::pin::pin!(sampled(Some(async { sample.await.ok() }), dial()));
        assert!(poll!(&mut quick).is_pending());
        assert!(!dialed.get());
        answer.send(addr(41_000)).unwrap();
        assert_eq!(
            poll!(&mut quick).map(|(sample, ())| sample),
            Poll::Ready(Sample::Before(addr(41_000)))
        );
        assert!(dialed.get());
        assert_eq!(
            sampled(None::<std::future::Ready<_>>, ready(())).await.0,
            Sample::Skipped
        );
    }

    #[test]
    fn tried_says_what_the_check_did() {
        let tried = Tried {
            stun: Sample::After(addr(41_000)),
            remembered: Some(Mapping::Sampled(addr(40_000))),
            qad: Some(addr(39_000)),
            windows: 3,
            ports: Some((38_900, 40_064)),
        };
        assert_eq!(
            tried.to_string(),
            "STUN 192.0.2.1:41000 after dial · remembered 192.0.2.1:40000 sampled · \
             QAD 192.0.2.1:39000 · 3 windows, ports 38900–40064"
        );
        assert_eq!(
            Tried::default().to_string(),
            "STUN skipped · nothing remembered · no QAD mapping · no windows"
        );
    }
}
