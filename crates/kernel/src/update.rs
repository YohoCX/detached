//! Local release checks, downloads and relaunch, plus host service updates in Activity.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::logger;
use detached_core::state::Cancel;
use detached_core::update::{self, Install, Progress, Release};
use gpui::{App, AppContext, Context, Entity, Global, Task};
use serde::{Deserialize, Serialize};
use tempfile::TempPath;

use crate::activity::Activity;
use crate::blocking;
use crate::calls::ScopeId;
use crate::clock;

/// How long an accepted restart may take before another is let through.
const RESTART_WAIT: Duration = Duration::from_secs(30);

/// Where releases come from and where a package downloads to.
#[derive(Clone)]
pub struct Feed {
    pub base: String,
    pub key: String,
    /// The running version.
    pub version: String,
    pub dir: PathBuf,
}

impl Feed {
    pub fn new(dir: PathBuf) -> Feed {
        Feed {
            base: update::LATEST.into(),
            key: update::PUBLIC_KEY.into(),
            version: env!("CARGO_PKG_VERSION").into(),
            dir,
        }
    }

    fn check(&self, deb: bool) -> Result<Option<Release>> {
        let check = if deb {
            update::check_deb
        } else {
            update::check
        };
        check(&self.base, &self.version, &self.key)
    }
}

fn yes() -> bool {
    true
}

fn is_true(v: &bool) -> bool {
    *v
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HostStatus {
    pub version: String,
    pub offer: std::result::Result<Option<String>, String>,
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub service: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum HostAction {
    Install { version: String },
    Restart,
}

pub trait HostInstaller: Send + Sync {
    fn install(&self, version: &str, cancel: &Cancel) -> Result<()>;
    fn restart(&self) -> Result<()>;
}

pub fn serve_host(installer: impl HostInstaller + 'static, cx: &mut App) {
    Update::global(cx).update(cx, |update, cx| {
        update.host = Some(Arc::new(installer));
        cx.notify();
    });
}

pub fn serving_host(cx: &App) -> bool {
    Update::global(cx).read(cx).host.is_some()
}

fn offline_service() -> Error {
    Error::Other("Detached is not running as a host service".into())
}

pub(crate) fn host_status(cx: &App) -> impl FnOnce() -> Result<HostStatus> + Send + use<> {
    let update = Update::global(cx);
    let update = update.read(cx);
    let service = update.host.is_some();
    let feed = update.feed.clone();
    let install = update.install.clone();
    move || {
        if !service {
            return Ok(HostStatus {
                version: feed.version,
                offer: Ok(None),
                service: false,
            });
        }
        let deb = install == Some(Install::Deb);
        let found = match install {
            Some(_) => feed.check(deb).map_err(|e| e.to_string()),
            None => Ok(None),
        };
        let offer = found.and_then(|r| match r.map(|r| r.version.to_string()) {
            Some(v) if !deb => Err(format!("Detached {v} is out. Update it on that machine.")),
            v => Ok(v),
        });
        Ok(HostStatus {
            version: feed.version,
            offer,
            service: true,
        })
    }
}

pub(crate) fn host_action(scope: ScopeId, action: HostAction, cx: &mut App) -> Task<Result<()>> {
    Update::global(cx).update(cx, |update, cx| update.host_action(scope, action, cx))
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Idle,
    Checking,
    UpToDate,
    Offered,
    Downloading {
        received: u64,
        total: Option<u64>,
    },
    Verifying,
    /// Downloaded and verified; installed by `restart`.
    Ready,
    Installing,
    Failed(String),
}

fn failed(what: &str, e: &Error) -> State {
    logger::again("update", format!("{what} failed: {e}"));
    State::Failed(e.to_string())
}

impl State {
    pub fn percent(&self) -> Option<u64> {
        match self {
            State::Downloading {
                received,
                total: Some(t),
            } if *t > 0 => Some((received * 100 / t).min(100)),
            _ => None,
        }
    }
}

pub struct Update {
    /// None when this build is not an install, and updates are off.
    pub install: Option<Install>,
    /// Whether this copy's folder can be written to; updated on each check.
    pub writable: bool,
    pub feed: Feed,
    pub state: State,
    /// The newest release a check found; a failed check keeps it.
    pub release: Option<Release>,
    /// A newer packaged build launched beside this running process.
    pub installed: Option<String>,
    cancel: Option<Cancel>,
    package: Option<TempPath>,
    staged: Option<PathBuf>,
    applied: bool,
    host: Option<Arc<dyn HostInstaller>>,
    host_busy: bool,
}

struct GlobalUpdate(Entity<Update>);

impl Global for GlobalUpdate {}

pub(crate) fn init(cx: &mut App) {
    // Not in the cache, which two Detached with folders of their own may share.
    let data_dir = crate::core(cx).data_dir.clone();
    let dir = data_dir.join("updates");
    let update = cx.new(|_| Update {
        install: Install::current(),
        writable: true,
        feed: Feed::new(dir),
        state: State::Idle,
        release: None,
        installed: None,
        cancel: None,
        package: None,
        staged: None,
        applied: false,
        host: None,
        host_busy: false,
    });
    cx.set_global(GlobalUpdate(update));
    let undone = blocking::run(cx, move || update::take_undone(&data_dir));
    crate::spawn(cx, async move |cx| {
        if undone.await {
            cx.update(|cx| {
                crate::activity::say(
                    "The last update did not finish, so the previous version started instead.",
                    true,
                    cx,
                );
            });
        }
    })
    .detach();
}

/// Checks now and then daily, retrying sooner after a failure; waits by the wall clock.
pub fn start(cx: &mut App) {
    if serving_host(cx) {
        return;
    }
    let update = Update::global(cx);
    clock::daily(cx, move |cx| update.update(cx, Update::check_task));
}

impl Update {
    pub fn global(cx: &App) -> Entity<Update> {
        cx.global::<GlobalUpdate>().0.clone()
    }

    /// Whether this install can download and replace itself in place.
    pub fn can_update_in_place(&self) -> bool {
        self.writable && self.install.as_ref().is_some_and(|i| !i.packaged())
    }

    /// Whether an update package is being unpacked or verified right now.
    pub fn installing(&self) -> bool {
        self.state == State::Installing && !self.applied
    }

    /// Whether a check may start: not while one runs, nor from downloading to the restart.
    pub fn can_check(&self) -> bool {
        let idle = matches!(
            self.state,
            State::Idle | State::UpToDate | State::Offered | State::Failed(_)
        );
        self.host.is_none() && self.install.is_some() && self.installed.is_none() && idle
    }

    /// Notes a newer packaged build started beside this running process.
    pub fn note_installed(&mut self, version: &str, cx: &mut Context<Self>) {
        if !self.install.as_ref().is_some_and(Install::packaged) {
            return;
        }
        let baseline = self.installed.as_deref().unwrap_or(&self.feed.version);
        if !update::is_newer(version, baseline) {
            return;
        }
        logger::info(
            "update",
            format!("{version} is installed; restart to use it"),
        );
        self.installed = Some(version.to_owned());
        cx.notify();
    }

    pub fn check(&mut self, cx: &mut Context<Self>) {
        self.check_task(cx).detach();
    }

    fn check_task(&mut self, cx: &mut Context<Self>) -> Task<bool> {
        if !self.can_check() {
            return Task::ready(true);
        }
        self.state = State::Checking;
        cx.notify();
        let feed = self.feed.clone();
        let install = self.install.clone();
        let found = blocking::run(cx, move || {
            let ok = install.as_ref().is_none_or(Install::writable);
            (feed.check(install == Some(Install::Deb)), ok)
        });
        crate::spawn_entity_or(
            cx,
            || true,
            async move |this, cx| {
                let (found, writable) = found.await;
                let ok = found.is_ok();
                this.update(cx, |u, cx| {
                    u.writable = writable;
                    match found {
                        Ok(Some(r)) => {
                            logger::info("update", format!("{} is offered", r.version));
                            (u.state, u.release) = (State::Offered, Some(r));
                        }
                        Ok(None) => (u.state, u.release) = (State::UpToDate, None),
                        Err(e) => u.state = failed("The check", &e),
                    }
                    cx.notify();
                })
                .ok();
                ok
            },
        )
    }

    fn host_action(
        &mut self,
        scope: ScopeId,
        action: HostAction,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let Some(host) = self.host.clone() else {
            return Task::ready(Err(offline_service()));
        };
        if self.host_busy {
            return Task::ready(Err(Error::Other(
                "A host update or restart is in progress".into(),
            )));
        }
        if matches!(action, HostAction::Install { .. }) && self.install != Some(Install::Deb) {
            return Task::ready(Err(Error::Other(
                "A Detached .deb installation is required for host updates".into(),
            )));
        }
        self.host_busy = true;
        let feed = self.feed.clone();
        let label = match action {
            HostAction::Install { .. } => "Update host",
            HostAction::Restart => "Restart host",
        };
        let done = Activity::global(cx).update(cx, |activity, cx| {
            activity.run_op_in(
                scope,
                "",
                label,
                move |core, id, progress| {
                    let cancel = core.ops.start(id);
                    if cancel.load(Ordering::Relaxed) {
                        return Err(Error::Cancelled);
                    }
                    let failure = if let HostAction::Install { version } = action {
                        progress("Checking the signed release");
                        let release = feed.check(true);
                        if cancel.load(Ordering::Relaxed) {
                            return Err(Error::Cancelled);
                        }
                        if !release?.is_some_and(|r| r.version.to_string() == version) {
                            return Err(Error::Other(
                                "The confirmed release is no longer offered".into(),
                            ));
                        }
                        progress("Installing the signed .deb");
                        host.install(&version, &cancel)?;
                        "The update installed. Host restart failed"
                    } else {
                        "Host restart failed"
                    };
                    progress("Restarting detached.service");
                    host.restart()
                        .map_err(|error| Error::Other(format!("{failure}: {error}")))
                },
                cx,
            )
        });
        crate::spawn_entity_or(
            cx,
            || Err(crate::app_closed()),
            async move |this, cx| {
                let result = done.await;
                let free = |update: &mut Self, cx: &mut Context<Self>| {
                    update.host_busy = false;
                    cx.notify();
                };
                if result.is_err() {
                    _ = this.update(cx, free);
                    return result;
                }
                // The service goes with an accepted restart, unless nothing looks after it.
                _ = this.update(cx, |_, cx| {
                    crate::spawn_entity(cx, async move |this, cx| {
                        cx.background_executor().timer(RESTART_WAIT).await;
                        _ = this.update(cx, free);
                    })
                    .detach();
                });
                result
            },
        )
    }

    /// Downloads and verifies the offered release; what a package manager updates never downloads.
    pub fn download(&mut self, cx: &mut Context<Self>) {
        let offered = matches!(self.state, State::Offered | State::Failed(_));
        let Some(release) = self.release.clone().filter(|_| offered) else {
            return;
        };
        if !self.can_update_in_place() {
            return;
        }
        let cancel = Cancel::default();
        self.cancel = Some(cancel.clone());
        self.state = State::Downloading {
            received: 0,
            total: None,
        };
        cx.notify();
        let (dir, key) = (self.feed.dir.clone(), self.feed.key.clone());
        let weak = cx.weak_entity();
        let done = blocking::stream(
            cx,
            move |send| update::download(&release, &key, &dir, &cancel, send),
            move |batch: Vec<Progress>, cx| {
                let state = match batch.last() {
                    Some(Progress::Received(received, total)) => State::Downloading {
                        received: *received,
                        total: *total,
                    },
                    _ => State::Verifying,
                };
                weak.update(cx, |u, cx| {
                    u.state = state;
                    cx.notify();
                })
                .ok();
            },
        );
        crate::spawn_entity(cx, async move |this, cx| {
            let done = done.await;
            this.update(cx, |u, cx| {
                u.cancel = None;
                u.state = match done {
                    Ok(package) => {
                        logger::info("update", "It is downloaded and verified");
                        u.package = Some(package);
                        State::Ready
                    }
                    Err(Error::Cancelled) => State::Offered,
                    Err(e) => failed("The download", &e),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Stops the download; it is offered again once the download has ended.
    pub fn cancel(&self) {
        if let Some(c) = &self.cancel {
            c.store(true, Ordering::Relaxed);
        }
    }

    /// Installs the ready package; returns whether it succeeded and the app should quit.
    pub fn apply_ready(&mut self, cx: &mut Context<Self>) -> Task<bool> {
        if self.installed.is_some() && self.install.as_ref().is_some_and(Install::packaged) {
            self.applied = true;
            return Task::ready(true);
        }
        if self.state != State::Ready {
            return Task::ready(false);
        }
        let (Some(install), Some(package)) = (self.install.clone(), self.package.take()) else {
            return Task::ready(false);
        };
        logger::info("update", "It is being installed");
        self.state = State::Installing;
        cx.notify();
        let cache_dir = crate::core(cx).cache_dir.clone();
        let applied = blocking::run(cx, move || install.apply(&package, &cache_dir));
        crate::spawn_entity_or(
            cx,
            || false,
            async move |this, cx| match applied.await {
                Ok(staged) => {
                    this.update(cx, |u, _| {
                        u.staged = staged;
                        u.applied = true;
                    })
                    .ok();
                    true
                }
                Err(e) => {
                    this.update(cx, |u, cx| {
                        u.state = failed("The installation", &e);
                        crate::activity::say(format!("Update failed: {e}"), true, cx);
                        cx.notify();
                    })
                    .ok();
                    false
                }
            },
        )
    }

    /// Launches the update `apply_ready` already put in place; a no-op when none was applied.
    pub fn start_again(&mut self, cx: &mut Context<Self>) -> Task<Result<()>> {
        let Some(install) = self.applied.then(|| self.install.clone()).flatten() else {
            return Task::ready(Ok(()));
        };
        self.applied = false;
        let staged = self.staged.take();
        let started = blocking::run(cx, move || install.start_again(staged.as_deref()));
        crate::spawn_entity_or(
            cx,
            || Ok(()),
            async move |this, cx| {
                let result = started.await;
                if let Err(e) = &result {
                    this.update(cx, |u, cx| {
                        u.state = failed("The restart", e);
                        cx.notify();
                    })
                    .ok();
                }
                result
            },
        )
    }
}

#[cfg(test)]
mod tests;
