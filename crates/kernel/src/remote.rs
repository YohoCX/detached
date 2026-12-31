pub mod devices;

mod client;
mod host;
mod projection;
mod story;
#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::pin;
use std::rc::Rc;
use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::logger;
use futures::channel::oneshot;
use futures::future::{Either, LocalBoxFuture, Shared, select};
use futures::{FutureExt, StreamExt, pin_mut};
use gpui::{App, AsyncApp, Global, Task};
use serde::{Deserialize, Serialize};

use crate::calls::{Pipe, Request, closed, decode};

use devices::Access;

pub use client::Remote;
use host::disconnect;
pub use host::{TcpAdmission, admit_tcp, wait_for_settings};
pub(crate) use host::{feeds_older, host_connection, subscribe, subscribed};
pub(crate) use projection::{Listing, Statuses, changes};

const DIAL: Duration = Duration::from_secs(5);
pub const SILENCE: Duration = Duration::from_secs(12);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    pub protocol: u32,
    pub build: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plugin_files: bool,
    /// Rises when the link learns something an older side would misread.
    #[serde(default)]
    pub level: u32,
}

impl Version {
    pub fn current() -> Self {
        Self {
            protocol: 18,
            build: env!("CARGO_PKG_VERSION").into(),
            plugin_files: true,
            level: 5,
        }
    }

    pub(crate) fn reads_base64(&self) -> bool {
        self.level >= 5
    }

    /// Builds that speak the same protocol link; the build is only shown.
    pub fn compatible(&self) -> bool {
        self.protocol == Self::current().protocol
    }

    /// Words for `self` when its protocol does not match `other`.
    pub fn mismatch(&self, other: &Self) -> String {
        format!(
            "This computer has version {}, the other one {}. Update the older one.",
            self.build, other.build
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetEndpoint {
    pub udp_v4: bool,
    pub udp_v6: bool,
    pub mapping_varies_v4: Option<bool>,
    pub mapping_varies_v6: Option<bool>,
    pub preferred_relay: Option<String>,
    pub relay_latencies: BTreeMap<String, Option<u32>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub relay_errors: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostInfo {
    pub endpoint_id: Option<String>,
    pub version: String,
    pub service_active: bool,
    pub network: NetEndpoint,
    /// Where its log file is.
    #[serde(default)]
    pub log: Option<String>,
}

type InfoFn = Rc<dyn Fn(&App) -> HostInfo>;
type CheckFn = Rc<dyn Fn(&App) -> Task<Result<NetEndpoint>>>;
type EnrollFn = Rc<dyn Fn(String, String, String, &mut App) -> Task<Result<()>>>;

struct InfoProvider(InfoFn);
impl Global for InfoProvider {}

struct CheckProvider(CheckFn);
impl Global for CheckProvider {}

struct EnrollProvider(EnrollFn);
impl Global for EnrollProvider {}

pub fn serve_info(provider: impl Fn(&App) -> HostInfo + 'static, cx: &mut App) {
    cx.set_global(InfoProvider(Rc::new(provider)));
}

pub fn serve_network_check(
    provider: impl Fn(&App) -> Task<Result<NetEndpoint>> + 'static,
    cx: &mut App,
) {
    cx.set_global(CheckProvider(Rc::new(provider)));
}

pub(crate) fn check_network(cx: &App) -> Task<Result<NetEndpoint>> {
    match cx.try_global::<CheckProvider>() {
        Some(provider) => (provider.0)(cx),
        None => Task::ready(Err(Error::Other(
            "Network measurement is unavailable on this host".into(),
        ))),
    }
}

pub fn serve_relay_enroll(
    handler: impl Fn(String, String, String, &mut App) -> Task<Result<()>> + 'static,
    cx: &mut App,
) {
    cx.set_global(EnrollProvider(Rc::new(handler)));
}

pub fn host_info(cx: &App) -> HostInfo {
    let log = logger::path(&crate::core(cx).data_dir);
    let info = match cx.try_global::<InfoProvider>() {
        Some(provider) => (provider.0)(cx),
        None => HostInfo {
            version: Version::current().build,
            service_active: crate::update::serving_host(cx),
            ..HostInfo::default()
        },
    };
    HostInfo {
        log: Some(log.display().to_string()),
        ..info
    }
}

pub(crate) fn enroll_relay(
    cx: &mut App,
    url: String,
    id: String,
    code: String,
) -> Task<Result<()>> {
    let Some(handler) = cx.try_global::<EnrollProvider>().map(|p| p.0.clone()) else {
        return Task::ready(Err(Error::Other(
            "Relay enrollment is unavailable on this host".into(),
        )));
    };
    handler(url, id, code, cx)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkState {
    Connecting,
    Online,
    Reconnecting,
    Down,
    Refused(Access),
    Incompatible { client: Version, host: Version },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Ticket {
    pub(crate) boot: String,
    stream: u64,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum Welcome {
    Version(Version),
    Refused { refused: Access },
}

type Lost = Shared<LocalBoxFuture<'static, Option<Access>>>;

#[derive(Clone)]
pub(crate) struct Connection {
    pub(crate) ticket: Ticket,
    pub(crate) lost: Lost,
    /// Of the other side.
    pub(crate) version: Version,
}

impl Connection {
    fn new(ticket: Ticket, version: Version) -> (Self, oneshot::Sender<Access>) {
        let (keep, lost) = oneshot::channel();
        (
            Self {
                ticket,
                lost: lost.map(std::result::Result::ok).boxed_local().shared(),
                version,
            },
            keep,
        )
    }
}

pub(crate) type Gate = Rc<RefCell<Option<(Connection, oneshot::Sender<Access>)>>>;

pub struct Pairing {
    pub knock: devices::Knock,
    pipe: Pipe,
}

impl Pairing {
    /// Waits for the host's yes; `same` is this side's word on whether both read the same words,
    /// which an older host does not ask for.
    pub async fn wait(mut self, same: impl Future<Output = bool>) -> Result<()> {
        if self.knock.host.is_some() {
            let same = pin!(same);
            match select(self.pipe.rx.next(), same).await {
                Either::Left((said, _)) => return resolved(said),
                Either::Right((same, _)) => self.pipe.send(&same).await?,
            }
        }
        resolved(self.pipe.rx.next().await)
    }
}

fn resolved(said: Option<Vec<u8>>) -> Result<()> {
    let said: std::result::Result<(), String> = decode(&said.ok_or_else(closed)?)?;
    said.map_err(Error::Other)
}

pub async fn knock(mut pipe: Pipe, code: String, name: String, cx: &AsyncApp) -> Result<Pairing> {
    within(cx, DIAL, async {
        pipe.send(&Request::Knock {
            version: Version::current(),
            code,
            name,
            both: true,
        })
        .await?;
        let knock = pipe
            .recv::<std::result::Result<devices::Knock, String>>()
            .await?
            .map_err(Error::Other)?;
        Ok(Pairing { knock, pipe })
    })
    .await
}

/// What a device that wants in sends.
pub(crate) struct Asks {
    pub(crate) version: Version,
    pub(crate) code: String,
    pub(crate) name: String,
    pub(crate) both: bool,
}

pub(crate) async fn serve_knock(
    mut pipe: Pipe,
    peer: Option<String>,
    asks: Asks,
    cx: &AsyncApp,
) -> Result<()> {
    let result = match peer {
        Some(endpoint) if asks.version.compatible() => {
            cx.update(|cx| devices::knock(cx, endpoint, asks)).await
        }
        Some(_) => Err(Error::Other(asks.version.mismatch(&Version::current()))),
        None => Err(protocol()),
    };
    let (knock, mut resolution) = match result {
        Ok(pairing) => pairing,
        Err(error) => {
            return within(
                cx,
                DIAL,
                pipe.send(&Err::<devices::Knock, _>(error.to_string())),
            )
            .await;
        }
    };
    let knock_id = knock.id.clone();
    let result = async {
        within(cx, DIAL, pipe.send(&Ok::<_, String>(knock))).await?;
        loop {
            let answer = match select(&mut resolution, pipe.rx.next()).await {
                Either::Left((result, _)) => {
                    return within(cx, DIAL, pipe.send(&result.map_err(|_| closed())?)).await;
                }
                Either::Right((answer, _)) => answer.ok_or_else(closed)?,
            };
            let same = decode(&answer)?;
            devices::answered(&knock_id, same, cx).await?;
        }
    }
    .await;
    if result.is_err() {
        devices::withdraw_knock(&knock_id, cx).await;
    }
    result
}

pub(crate) async fn within<T>(
    cx: &AsyncApp,
    duration: Duration,
    future: impl Future<Output = Result<T>>,
) -> Result<T> {
    let timer = cx.background_executor().timer(duration);
    pin_mut!(future);
    match select(timer, future).await {
        Either::Left(_) => Err(Error::Link("The other machine did not answer in time")),
        Either::Right((result, _)) => result,
    }
}

fn protocol() -> Error {
    Error::Other("invalid host subscription".into())
}
