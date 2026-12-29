use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use futures::channel::mpsc;
use futures::{SinkExt, StreamExt};
use iroh::address_lookup::{AddressLookupBuilder, DnsAddressLookup, PkarrPublisher, PkarrResolver};
use iroh::endpoint::{
    Builder, Connection, PortmapperConfig, QuicTransportConfig, RecvStream, SendStream, presets,
};
use iroh::unstable_net_report::{NetReport, Probe};
use iroh::{
    Endpoint, EndpointAddr, EndpointId, NetReportConfig, RelayMap, RelayMode, RelayUrl, SecretKey,
    TransportAddr, Watcher,
};
use serde::{Deserialize, Serialize};
use tokio::runtime::Runtime;
use tokio::sync::{Mutex as AsyncMutex, mpsc as queue, oneshot, watch};
use tokio::task::JoinSet;
use tokio::time::{Instant, timeout, timeout_at};
use tokio_util::sync::CancellationToken;
use tokio_util::task::AbortOnDropHandle;

use crate::forward::{self, TCP_ALPN, TcpRequest};
use crate::relay::{RelaySync, Relays, Sync, sync};

mod prediction;
pub use prediction::SavedMapping;
use prediction::{MAX_CANDIDATES, Observation, Prediction, STUN_WAIT, Sample};

const ALPN: &[u8] = b"detached/1";
pub(crate) const DIAL: Duration = Duration::from_secs(4);
const CHECK: Duration = Duration::from_secs(20);
const BUFFER: usize = 4;

pub struct BytePipe {
    pub tx: mpsc::Sender<Vec<u8>>,
    pub rx: mpsc::Receiver<Vec<u8>>,
}

pub enum Incoming {
    Pipe { peer: EndpointId, pipe: BytePipe },
    Tcp(TcpRequest),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Path {
    pub route: TransportAddr,
    pub latency: Duration,
    pub kind: PathKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathKind {
    Relayed,
    Direct,
    Predicted,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkReport {
    pub udp_v4: bool,
    pub udp_v6: bool,
    pub mapping_varies_v4: Option<bool>,
    pub mapping_varies_v6: Option<bool>,
    pub preferred_relay: Option<String>,
    pub relay_latencies: BTreeMap<String, Option<u32>>,
}

struct Reactor(Option<Runtime>);

impl Drop for Reactor {
    fn drop(&mut self) {
        if let Some(runtime) = self.0.take() {
            runtime.shutdown_background();
        }
    }
}

struct Outbound {
    connection: Connection,
    observation: watch::Sender<Observation>,
    prediction: CancellationToken,
}

impl Drop for Outbound {
    fn drop(&mut self) {
        self.prediction.cancel();
    }
}

type Peer = Arc<AsyncMutex<Option<Outbound>>>;
pub(crate) type TcpPeer = Arc<AsyncMutex<Option<Connection>>>;

struct Inner {
    endpoint: Endpoint,
    peers: Mutex<HashMap<EndpointId, Peer>>,
    tcp_peers: Mutex<HashMap<EndpointId, TcpPeer>>,
    prediction: Arc<Prediction>,
    relays: RelayMap,
    configuring: AsyncMutex<()>,
    max_frame: usize,
    header_timeout: Duration,
    roster: watch::Sender<Option<Sync>>,
    relay_sync: watch::Receiver<BTreeMap<RelayUrl, RelaySync>>,
    synced: watch::Sender<BTreeMap<EndpointId, u64>>,
    http: reqwest::Client,
    reactor: Reactor,
}

#[derive(Clone)]
pub struct Link(Arc<Inner>);

fn preferred_builders(port: Option<u16>) -> Vec<Builder> {
    let mut builders = Vec::new();
    if let Some(port) = port.filter(|&p| p != 0)
        && let Ok(v4) = Endpoint::builder(presets::Minimal)
            .clear_ip_transports()
            .bind_addr((Ipv4Addr::UNSPECIFIED, port))
    {
        if let Ok(dual) = Endpoint::builder(presets::Minimal)
            .clear_ip_transports()
            .bind_addr((Ipv4Addr::UNSPECIFIED, port))
            .and_then(|b| b.bind_addr((Ipv6Addr::UNSPECIFIED, port)))
        {
            builders.push(dual);
        }
        builders.push(v4);
    }
    builders.push(Endpoint::builder(presets::Minimal));
    builders
}

impl Link {
    pub async fn bind(
        key: SecretKey,
        relays: Relays,
        max_frame: usize,
    ) -> Result<(Self, queue::Receiver<Incoming>)> {
        Self::bind_port(key, relays, max_frame, None).await
    }

    pub async fn bind_port(
        key: SecretKey,
        relays: Relays,
        max_frame: usize,
        port: Option<u16>,
    ) -> Result<(Self, queue::Receiver<Incoming>)> {
        let alpns = vec![ALPN.to_vec(), TCP_ALPN.to_vec()];
        let builders = preferred_builders(port);
        Self::start_from(builders, key, relays, max_frame, alpns, DIAL).await
    }

    #[cfg(test)]
    async fn start(
        builder: Builder,
        key: SecretKey,
        relays: Relays,
        max_frame: usize,
    ) -> Result<(Self, queue::Receiver<Incoming>)> {
        Self::start_with(
            builder,
            key,
            relays,
            max_frame,
            vec![ALPN.to_vec(), TCP_ALPN.to_vec()],
            DIAL,
        )
        .await
    }

    #[cfg(test)]
    async fn start_with(
        builder: Builder,
        key: SecretKey,
        relays: Relays,
        max_frame: usize,
        alpns: Vec<Vec<u8>>,
        header_timeout: Duration,
    ) -> Result<(Self, queue::Receiver<Incoming>)> {
        let builders = vec![builder];
        Self::start_from(builders, key, relays, max_frame, alpns, header_timeout).await
    }

    async fn start_from(
        builders: Vec<Builder>,
        key: SecretKey,
        relays: Relays,
        max_frame: usize,
        alpns: Vec<Vec<u8>>,
        header_timeout: Duration,
    ) -> Result<(Self, queue::Receiver<Incoming>)> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("detached-link")
            .enable_all()
            .build()?;
        let reactor = Reactor(Some(runtime));
        let relays_map = relays.map()?;
        let endpoint = AbortOnDropHandle::new(reactor.0.as_ref().unwrap().spawn({
            let relays_map = relays_map.clone();
            async move {
                let mut last = None;
                for builder in builders {
                    let mut net_report = NetReportConfig::default();
                    net_report.captive_portal_check = false;
                    let builder = builder
                        .secret_key(key.clone())
                        .alpns(alpns.clone())
                        .transport_config(
                            QuicTransportConfig::builder()
                                .max_idle_timeout(Some(Duration::from_secs(10).try_into()?))
                                .keep_alive_interval(Duration::from_secs(3))
                                .max_remote_nat_traversal_addresses(MAX_CANDIDATES)
                                .max_concurrent_bidi_streams(512u32.into())
                                .build(),
                        )
                        .net_report_config(net_report)
                        .relay_mode(RelayMode::Custom(relays_map.clone()));
                    match builder.bind().await {
                        Ok(endpoint) => return Ok(endpoint),
                        Err(err) => last = Some(err),
                    }
                }
                match last {
                    Some(err) => Err(err.into()),
                    None => anyhow::bail!("No endpoint builder configured"),
                }
            }
        }))
        .await??;
        let (roster, updates) = watch::channel(None);
        let (relay_status, relay_sync) = watch::channel(BTreeMap::new());
        let (synced, _) = watch::channel(BTreeMap::new());
        let http = crate::relay::http(endpoint.tls_config().clone())?;
        let (push, incoming) = queue::channel(16);
        let link = Self(Arc::new(Inner {
            endpoint,
            peers: Mutex::default(),
            tcp_peers: Mutex::default(),
            prediction: Arc::default(),
            relays: relays_map,
            configuring: AsyncMutex::new(()),
            max_frame,
            header_timeout,
            roster,
            relay_sync,
            synced,
            http,
            reactor,
        }));
        let link_task = link.clone();
        let endpoint = link.0.endpoint.clone();
        let http = link.0.http.clone();
        let synced = link.0.synced.clone();
        link.spawn(async move {
            link_task.lookup(relays.public)?;
            Ok(())
        })
        .await?;
        link.runtime()
            .spawn(accept(endpoint.clone(), push, max_frame, header_timeout));
        link.runtime()
            .spawn(sync(endpoint, http, updates, relay_status, synced));
        if link.stun() {
            link.runtime().spawn(link.0.prediction.stun.clone().warm());
        }
        Ok((link, incoming))
    }

    pub fn id(&self) -> EndpointId {
        self.0.endpoint.id()
    }

    pub fn bound_port(&self) -> Option<u16> {
        let sockets = self.0.endpoint.bound_sockets();
        sockets
            .iter()
            .find(|addr| addr.is_ipv4())
            .or_else(|| sockets.first())
            .map(SocketAddr::port)
    }

    pub fn seed_nat_mappings(&self, saved: BTreeMap<EndpointId, SavedMapping>) {
        self.0.prediction.seed(saved);
    }

    pub fn saved_nat_mappings(&self) -> BTreeMap<EndpointId, SavedMapping> {
        self.0.prediction.saved_mappings()
    }

    pub fn watch_nat_mappings(
        &self,
    ) -> impl futures::Stream<Item = BTreeMap<EndpointId, SavedMapping>> + Send + 'static {
        self.0.prediction.watch_saved()
    }

    pub fn addr(&self) -> EndpointAddr {
        let mut addr = self.0.prediction.addr(&self.0.endpoint);
        addr.addrs.retain(|addr| match addr {
            TransportAddr::Relay(url) => self.0.relays.contains(url),
            _ => true,
        });
        addr
    }

    pub async fn set_relays(&self, relays: Relays) -> Result<()> {
        let next = relays.map()?;
        let link = self.clone();
        self.spawn(async move {
            let _changing = link.0.configuring.lock().await;
            let endpoint = &link.0.endpoint;
            if !relays.public {
                link.lookup(false)?;
            }
            for config in next.relays::<Vec<_>>() {
                if !link.0.relays.contains(&config.url) {
                    endpoint.insert_relay(config.url.clone(), config).await;
                }
            }
            for old in link.0.relays.urls::<Vec<_>>() {
                if !next.contains(&old) {
                    endpoint.remove_relay(&old).await;
                }
            }
            if relays.public {
                link.lookup(true)?;
            }
            Ok(())
        })
        .await
    }

    fn lookup(&self, public: bool) -> Result<()> {
        let endpoint = &self.0.endpoint;
        let lookup = endpoint.address_lookup()?;
        if !public {
            lookup.clear();
        } else if lookup.is_empty() {
            lookup.add(PkarrPublisher::n0_dns().into_address_lookup(endpoint)?);
            lookup.add(PkarrResolver::n0_dns().into_address_lookup(endpoint)?);
            lookup.add(DnsAddressLookup::n0_dns().into_address_lookup(endpoint)?);
        }
        Ok(())
    }

    pub fn relay_latencies(&self) -> BTreeMap<RelayUrl, Option<Duration>> {
        relay_latencies(&self.0.relays, self.0.endpoint.net_report().get().as_ref())
    }

    pub fn relay_sync(&self) -> BTreeMap<RelayUrl, RelaySync> {
        self.0.relay_sync.borrow().clone()
    }

    pub fn watch_relay_sync(&self) -> watch::Receiver<BTreeMap<RelayUrl, RelaySync>> {
        self.0.relay_sync.clone()
    }

    pub fn relay_errors(&self) -> BTreeMap<String, String> {
        self.0
            .relay_sync
            .borrow()
            .iter()
            .filter_map(|(url, sync)| Some((url.to_string(), sync.error()?)))
            .collect()
    }

    pub fn network_report(&self) -> NetworkReport {
        network_report(&self.0.relays, self.0.endpoint.net_report().get().as_ref())
    }

    pub async fn check_network(&self, relays: Relays) -> Result<NetworkReport> {
        let map = relays.map()?;
        let live = self.0.endpoint.clone();
        self.spawn(async move {
            ensure!(
                !map.is_empty(),
                "No relays configured for network measurements"
            );
            let deadline = Instant::now() + Duration::from_secs(5);
            let probe = timeout_at(deadline, async {
                live.network_change().await;
                let mut config = NetReportConfig::default();
                config.captive_portal_check = false;
                // Iroh only publishes live reports when their values change.
                Endpoint::builder(presets::Minimal)
                    .relay_mode(RelayMode::Custom(map.clone()))
                    .portmapper_config(PortmapperConfig::Disabled)
                    .net_report_config(config)
                    .bind()
                    .await
            })
            .await
            .context("Network measurement timed out")??;
            let report = timeout_at(deadline, probe.net_report().initialized()).await;
            probe.close().await;
            let report = report.context("Network measurement timed out")?;
            Ok(network_report(&map, Some(&report)))
        })
        .await
    }

    /// Returns within `CHECK` with what was tried; prediction goes on after that.
    pub async fn try_direct(&self, id: EndpointId) -> Result<String> {
        let link = self.clone();
        self.spawn(async move {
            let peer = link.0.peers.lock().unwrap().get(&id).cloned();
            let peer = peer.context("No live connection to the host")?;
            let (connection, observation, stop, done) = {
                let mut peer = peer.lock().await;
                let outbound = peer.as_mut().context("No live connection to the host")?;
                ensure!(
                    outbound.connection.close_reason().is_none(),
                    "Host disconnected"
                );
                if !outbound
                    .connection
                    .paths()
                    .iter()
                    .any(|path| path.is_selected() && path.is_relay())
                {
                    return Ok("Direct path in use".into());
                }
                outbound.prediction.cancel();
                outbound.prediction = CancellationToken::new();
                let (checked, done) = oneshot::channel();
                let sample = if link.stun() {
                    Sample::NoAnswer
                } else {
                    Sample::Skipped
                };
                link.predict(outbound, sample, Some(checked));
                (
                    outbound.connection.clone(),
                    outbound.observation.clone(),
                    outbound.prediction.clone(),
                    done,
                )
            };
            _ = timeout(CHECK, done).await;
            ensure!(connection.close_reason().is_none(), "Host disconnected");
            ensure!(!stop.is_cancelled(), "Direct path check was restarted");
            let direct = connection
                .paths()
                .iter()
                .any(|path| path.is_selected() && path.is_ip());
            let outcome = if direct {
                "direct path in use"
            } else {
                "no direct path"
            };
            Ok(format!("{} · {outcome}", observation.borrow().tried))
        })
        .await
    }

    pub fn path(&self, peer: EndpointId) -> Option<Path> {
        let peer = self.0.peers.lock().unwrap().get(&peer)?.clone();
        let connection = peer.try_lock().ok()?;
        let outbound = connection.as_ref()?;
        if outbound.connection.close_reason().is_some() {
            return None;
        }
        let paths = outbound.connection.paths();
        let selected = paths.iter().find(|path| path.is_selected())?;
        let kind = if selected.is_relay() {
            PathKind::Relayed
        } else if outbound.observation.borrow().is_predicted(selected.id()) {
            PathKind::Predicted
        } else {
            PathKind::Direct
        };
        Some(Path {
            route: selected.remote_addr().clone(),
            latency: selected.rtt(),
            kind,
        })
    }

    pub async fn open(&self, addr: impl Into<EndpointAddr>) -> Result<BytePipe> {
        let addr = addr.into();
        let link = self.clone();
        self.spawn(async move {
            timeout(DIAL + STUN_WAIT, async {
                let peer = link
                    .0
                    .peers
                    .lock()
                    .unwrap()
                    .entry(addr.id)
                    .or_default()
                    .clone();
                let mut conn = peer.lock().await;
                if let Some(outbound) = conn.as_ref()
                    && outbound.connection.close_reason().is_none()
                    && let Ok((send, recv)) = outbound.connection.open_bi().await
                {
                    return Ok(bridge(send, recv, link.0.max_frame));
                }
                *conn = None;
                let host = addr.id;
                let stun = link.stun()
                    && (!link.0.relays.is_empty() || addr.relay_urls().next().is_some());
                let prediction = &link.0.prediction;
                let (sample, connection) = prediction::sampled(
                    stun.then(|| prediction.stun.mapping()),
                    link.0.endpoint.connect(addr, ALPN),
                )
                .await;
                if let Sample::Before(fresh) = sample {
                    prediction.sampled(host, fresh);
                }
                let connection = connection?;
                tell(&connection, "to");
                let prediction = link.0.prediction.clone();
                let observation = watch::Sender::new(Observation::default());
                let (conn_task, observed) = (connection.clone(), observation.clone());
                tokio::spawn(async move {
                    _ = prediction.observe(&conn_task, &observed).await;
                });
                let outbound = Outbound {
                    connection,
                    observation,
                    prediction: CancellationToken::new(),
                };
                link.predict(&outbound, sample, None);
                let (send, recv) = outbound.connection.open_bi().await?;
                *conn = Some(outbound);
                Ok(bridge(send, recv, link.0.max_frame))
            })
            .await?
        })
        .await
    }

    fn stun(&self) -> bool {
        self.0
            .endpoint
            .bound_sockets()
            .iter()
            .any(|addr| addr.is_ipv4() && !addr.ip().is_loopback())
    }

    fn predict(&self, outbound: &Outbound, sample: Sample, checked: Option<oneshot::Sender<()>>) {
        let endpoint = self.0.endpoint.clone();
        let prediction = self.0.prediction.clone();
        let connection = outbound.connection.clone();
        let observation = outbound.observation.clone();
        let stop = outbound.prediction.clone();
        tokio::spawn(async move {
            prediction
                .run(&endpoint, &connection, &observation, sample, stop, checked)
                .await;
        });
    }

    pub async fn close(&self) {
        let endpoint = self.0.endpoint.clone();
        let _ = self
            .spawn(async move {
                endpoint.close().await;
                Ok(())
            })
            .await;
    }

    pub(crate) fn watch_roster(&self, next: Sync, force: bool) {
        self.0.roster.send_if_modified(|current| {
            if let Some(prev) = current
                && prev.roster.revision > next.roster.revision
            {
                return false;
            }
            if !force && current.as_ref() == Some(&next) {
                return false;
            }
            *current = Some(next);
            true
        });
    }

    pub(crate) fn synced_revisions(&self) -> &watch::Sender<BTreeMap<EndpointId, u64>> {
        &self.0.synced
    }

    pub(crate) fn key(&self) -> &SecretKey {
        self.0.endpoint.secret_key()
    }

    pub(crate) fn http(&self) -> &reqwest::Client {
        &self.0.http
    }

    pub(crate) fn endpoint(&self) -> &Endpoint {
        &self.0.endpoint
    }

    pub(crate) fn tcp_peer(&self, id: EndpointId) -> TcpPeer {
        self.0
            .tcp_peers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(id)
            .or_default()
            .clone()
    }

    pub(crate) fn header_timeout(&self) -> Duration {
        self.0.header_timeout
    }

    pub(crate) fn dial_timeout(&self) -> Duration {
        DIAL + STUN_WAIT
    }

    fn runtime(&self) -> &Runtime {
        self.0.reactor.0.as_ref().unwrap()
    }

    pub(crate) async fn spawn<T: Send + 'static>(
        &self,
        future: impl Future<Output = Result<T>> + Send + 'static,
    ) -> Result<T> {
        AbortOnDropHandle::new(self.runtime().spawn(future)).await?
    }
}

fn relay_latencies(
    map: &RelayMap,
    report: Option<&NetReport>,
) -> BTreeMap<RelayUrl, Option<Duration>> {
    let mut latencies: BTreeMap<_, _> = map
        .urls::<Vec<_>>()
        .into_iter()
        .map(|url| (url, None))
        .collect();
    if let Some(report) = report {
        for (probe, url, latency) in report.relay_latency.iter() {
            if probe == Probe::Https
                && let Some(value) = latencies.get_mut(url)
            {
                *value = Some(latency);
            }
        }
    }
    latencies
}

fn network_report(map: &RelayMap, report: Option<&NetReport>) -> NetworkReport {
    let mut network = NetworkReport {
        relay_latencies: relay_latencies(map, report)
            .into_iter()
            .map(|(url, dur)| {
                (
                    url.to_string(),
                    dur.map(|d| u32::try_from(d.as_millis()).unwrap_or(u32::MAX)),
                )
            })
            .collect(),
        ..NetworkReport::default()
    };
    if let Some(report) = report {
        network.udp_v4 = report.udp_v4;
        network.udp_v6 = report.udp_v6;
        network.mapping_varies_v4 = report.mapping_varies_by_dest_ipv4;
        network.mapping_varies_v6 = report.mapping_varies_by_dest_ipv6;
        network.preferred_relay = report.preferred_relay.as_ref().map(ToString::to_string);
    }
    network
}

async fn accept(
    endpoint: Endpoint,
    incoming: queue::Sender<Incoming>,
    max_frame: usize,
    header_timeout: Duration,
) {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            _ = incoming.closed() => break,
            _ = connections.join_next(), if !connections.is_empty() => {}
            connecting = endpoint.accept() => {
                let Some(connecting) = connecting else { break };
                let incoming = incoming.clone();
                connections.spawn(async move {
                    let Ok(Ok(connection)) = timeout(DIAL, connecting).await else { return };
                    match connection.alpn() {
                        ALPN => {
                            let peer = connection.remote_id();
                            tell(&connection, "from");
                            let _report = AbortOnDropHandle::new(tokio::spawn({
                                let connection = connection.clone();
                                async move { prediction::report(&connection).await }
                            }));
                            while let Ok((send, recv)) = connection.accept_bi().await {
                                let pipe = bridge(send, recv, max_frame);
                                if incoming.send(Incoming::Pipe { peer, pipe }).await.is_err() {
                                    break;
                                }
                            }
                        }
                        TCP_ALPN => forward::accept_tcp(connection, incoming, header_timeout).await,
                        _ => {}
                    }
                });
            }
        }
    }
}

/// Says in the log that the line is there, and why it ended.
fn tell(connection: &Connection, way: &'static str) {
    let peer = connection.remote_id().fmt_short();
    log::info!("Line {way} {peer} is open");
    // A clone would keep the line open.
    let closed = connection.weak_handle().closed();
    tokio::spawn(async move {
        if let Some(closed) = closed.await {
            log::info!("Line {way} {peer} ended: {}", closed.reason);
        }
    });
}

fn bridge(send: SendStream, recv: RecvStream, max_frame: usize) -> BytePipe {
    bridge_with(send, recv, max_frame, DIAL)
}

fn bridge_with(
    mut send: SendStream,
    mut recv: RecvStream,
    max_frame: usize,
    drain: Duration,
) -> BytePipe {
    let (tx, mut outgoing) = mpsc::channel::<Vec<u8>>(BUFFER);
    let (incoming, rx) = mpsc::channel(BUFFER);
    tokio::spawn(async move {
        let write = async {
            while let Some(frame) = outgoing.next().await {
                send.write_all(&frame).await?;
            }
            send.finish()?;
            anyhow::Ok(())
        };
        let read = async move {
            let mut incoming = incoming;
            while let Some(frame) = read_frame(&mut recv, max_frame).await? {
                if incoming.send(frame).await.is_err() {
                    break;
                }
            }
            anyhow::Ok(())
        };
        tokio::pin!(read, write);
        tokio::select! {
            result = &mut write => {
                if result.is_ok() {
                    _ = timeout(drain, read).await;
                }
            }
            result = &mut read => {
                if result.is_ok() {
                    _ = timeout(drain, write).await;
                }
            }
        }
    });
    BytePipe { tx, rx }
}

async fn read_frame(recv: &mut RecvStream, max_frame: usize) -> Result<Option<Vec<u8>>> {
    let mut header = [0; 4];
    let Some(count) = recv.read(&mut header).await? else {
        return Ok(None);
    };
    recv.read_exact(&mut header[count..]).await?;
    let len = u32::from_be_bytes(header) as usize;
    ensure!(len <= max_frame, "Remote frame is too large");
    let end = len + header.len();
    let mut frame = header.to_vec();
    while frame.len() < end {
        let chunk = recv
            .read_chunk(end - frame.len())
            .await?
            .context("Incomplete remote frame")?;
        frame.extend_from_slice(&chunk);
    }
    Ok(Some(frame))
}

#[cfg(test)]
mod tests;
