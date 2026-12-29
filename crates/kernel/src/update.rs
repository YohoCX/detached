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

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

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

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HostStatus {
    pub version: String,
    pub offer: std::result::Result<Option<String>, String>,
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
    let feed = update.host.as_ref().map(|_| update.feed.clone());
    let deb = update.install == Some(Install::Deb);
    move || {
        let feed = feed.ok_or_else(offline_service)?;
        let offer = if deb {
            feed.check(true)
                .map(|release| release.map(|r| r.version.to_string()))
                .map_err(|e| e.to_string())
        } else {
            Ok(None)
        };
        Ok(HostStatus {
            version: feed.version,
            offer,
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
    pub feed: Feed,
    pub state: State,
    /// The newest release a check found; a failed check keeps it.
    pub release: Option<Release>,
    cancel: Option<Cancel>,
    package: Option<TempPath>,
    host: Option<Arc<dyn HostInstaller>>,
    host_busy: bool,
}

struct GlobalUpdate(Entity<Update>);

impl Global for GlobalUpdate {}

pub(crate) fn init(cx: &mut App) {
    let feed = Feed::new(crate::core(cx).data_dir.join("updates"));
    let update = cx.new(|_| Update {
        install: Install::current(),
        feed,
        state: State::Idle,
        release: None,
        cancel: None,
        package: None,
        host: None,
        host_busy: false,
    });
    cx.set_global(GlobalUpdate(update));
}

/// Checks now and then daily, an offer or not.
pub fn start(cx: &mut App) {
    let update = Update::global(cx);
    crate::spawn(cx, async move |cx| {
        loop {
            update.update(cx, |u, cx| u.check(cx));
            cx.background_executor().timer(DAY).await;
        }
    })
    .detach();
}

impl Update {
    pub fn global(cx: &App) -> Entity<Update> {
        cx.global::<GlobalUpdate>().0.clone()
    }

    /// Whether a check may start: not while one runs, nor from downloading to the restart.
    pub fn can_check(&self) -> bool {
        let idle = matches!(
            self.state,
            State::Idle | State::UpToDate | State::Offered | State::Failed(_)
        );
        self.install.is_some() && idle
    }

    pub fn check(&mut self, cx: &mut Context<Self>) {
        if !self.can_check() {
            return;
        }
        self.state = State::Checking;
        cx.notify();
        let feed = self.feed.clone();
        let deb = self.install == Some(Install::Deb);
        let found = blocking::run(cx, move || feed.check(deb));
        crate::spawn_entity(cx, async move |this, cx| {
            let found = found.await;
            this.update(cx, |u, cx| {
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
        })
        .detach();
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
                // A queued restart keeps the service busy until it exits.
                if result.is_err() {
                    this.update(cx, |update, cx| {
                        update.host_busy = false;
                        cx.notify();
                    })
                    .ok();
                }
                result
            },
        )
    }

    /// Downloads and verifies the offered release; a system package never downloads.
    pub fn download(&mut self, cx: &mut Context<Self>) {
        let offered = matches!(self.state, State::Offered | State::Failed(_));
        let Some(release) = self.release.clone().filter(|_| offered) else {
            return;
        };
        if self.install.as_ref().is_none_or(Install::packaged) {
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
        if self.state != State::Ready {
            return Task::ready(false);
        }
        let (Some(install), Some(package)) = (self.install.clone(), self.package.take()) else {
            return Task::ready(false);
        };
        logger::info("update", "It is being installed");
        self.state = State::Installing;
        cx.notify();
        let applied = blocking::run(cx, move || install.apply(&package));
        crate::spawn_entity_or(
            cx,
            || false,
            async move |this, cx| match applied.await {
                Ok(()) => true,
                Err(e) => {
                    this.update(cx, |u, cx| {
                        u.state = failed("The installation", &e);
                        cx.notify();
                    })
                    .ok();
                    false
                }
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::{Mutex, mpsc};

    use detached_core::update::testutil::{Server, keys};
    use gpui::TestAppContext;
    use tempfile::TempDir;

    use super::*;
    use crate::calls::WriteOutcome;
    use crate::remote::{LinkState, Remote};
    use crate::wait_until;
    use crate::workspace::Workspace;

    #[derive(Clone, Default)]
    struct FakeInstaller {
        events: Arc<Mutex<Vec<String>>>,
        fail: Arc<std::sync::atomic::AtomicBool>,
        hold: Arc<Mutex<Option<mpsc::Receiver<()>>>>,
    }

    impl HostInstaller for FakeInstaller {
        fn install(&self, version: &str, cancel: &Cancel) -> Result<()> {
            self.events
                .lock()
                .unwrap()
                .push(format!("install {version}"));
            if let Some(hold) = self.hold.lock().unwrap().take() {
                hold.recv().unwrap();
            }
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            if self.fail.load(Ordering::Relaxed) {
                return Err(Error::Other("fake dpkg failure".into()));
            }
            Ok(())
        }

        fn restart(&self) -> Result<()> {
            self.events.lock().unwrap().push("restart".into());
            Ok(())
        }
    }

    #[gpui::test]
    fn remote_updates_check_versions_and_restart_only_after_install(cx: &mut TestAppContext) {
        let mut host = cx.new_app();
        let (key, sign) = keys();
        let server = Server::start(&sign, "9.9.9", b"deb", &sign(b"deb"));
        let _host_dirs = boot(&mut host, &server, &key, Install::Deb);
        let _client_dir = crate::boot(cx);
        let fake = FakeInstaller::default();
        host.update(|cx| serve_host(fake.clone(), cx));
        let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
        let remote =
            host.read(|host| cx.update(|cx| Remote::loopback("home".into(), workspace, host, cx)));
        wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
        let scope = cx.read(|cx| remote.read(cx).scope().clone());
        let foreground = cx.foreground_executor().clone();
        let checked = cx.read(|cx| scope.check_host_update(cx));
        let (target, status) = foreground.block_test(checked).unwrap();
        assert_eq!(status.version, "0.3.0");
        assert_eq!(status.offer.unwrap().as_deref(), Some("9.9.9"));
        let install = |cx: &mut TestAppContext, version: &str| {
            cx.update(|cx| {
                target.confirm(
                    cx,
                    HostAction::Install {
                        version: version.into(),
                    },
                )
            })
        };
        assert!(matches!(
            foreground.block_test(install(cx, "0.3.0")),
            WriteOutcome::Refused(_)
        ));
        assert!(fake.events.lock().unwrap().is_empty());
        server.offer(&sign, "10.0.0", b"deb", &sign(b"deb"));
        assert!(matches!(
            foreground.block_test(install(cx, "9.9.9")),
            WriteOutcome::Refused(_)
        ));
        assert!(fake.events.lock().unwrap().is_empty());

        let (release, held) = mpsc::channel();
        *fake.hold.lock().unwrap() = Some(held);
        let pending = install(cx, "10.0.0");
        wait_until(cx, |cx| {
            fake.events.lock().unwrap().len() == 1
                && Activity::global(cx)
                    .read(cx)
                    .host_ops(scope.id())
                    .is_some_and(|(_, ops)| ops.len() == 1)
        });
        for _ in 0..5 {
            cx.executor().advance_clock(Duration::from_secs(3));
            cx.run_until_parked();
        }
        assert_eq!(
            cx.read(|cx| remote.read(cx).state().clone()),
            LinkState::Online
        );
        assert!(!pending.is_ready());
        let (boot, op) = cx.read(|cx| {
            let activity = Activity::global(cx);
            let (boot, ops) = activity.read(cx).host_ops(scope.id()).unwrap();
            (boot.to_string(), ops[0].id)
        });
        let cancel = cx.read(|cx| scope.cancel_host_op(cx, &boot, op));
        assert!(matches!(
            foreground.block_test(cancel),
            WriteOutcome::Confirmed(())
        ));
        release.send(()).unwrap();
        assert!(matches!(
            foreground.block_test(pending),
            WriteOutcome::Refused(Error::Cancelled)
        ));
        assert_eq!(*fake.events.lock().unwrap(), ["install 10.0.0"]);

        fake.fail.store(true, Ordering::Relaxed);
        assert!(matches!(
            foreground.block_test(install(cx, "10.0.0")),
            WriteOutcome::Refused(error) if error.to_string() == "fake dpkg failure"
        ));
        assert_eq!(*fake.events.lock().unwrap(), ["install 10.0.0"; 2]);

        fake.fail.store(false, Ordering::Relaxed);
        assert!(matches!(
            foreground.block_test(install(cx, "10.0.0")),
            WriteOutcome::Confirmed(())
        ));
        assert_eq!(
            *fake.events.lock().unwrap(),
            [
                "install 10.0.0",
                "install 10.0.0",
                "install 10.0.0",
                "restart"
            ]
        );
        assert!(!cx.read(serving_host));
        let repeat = cx.update(|cx| target.confirm(cx, HostAction::Restart));
        assert!(matches!(
            foreground.block_test(repeat),
            WriteOutcome::Refused(_)
        ));
    }

    /// The kernel with an update feed on `server`, as an install of `install` at version 0.3.0;
    /// the second dir is where packages download.
    fn boot(cx: &mut TestAppContext, server: &Server, key: &str, install: Install) -> [TempDir; 2] {
        let dir = crate::boot(cx);
        let packages = tempfile::tempdir().unwrap();
        let feed = Feed {
            base: server.base.clone(),
            key: key.into(),
            version: "0.3.0".into(),
            dir: packages.path().into(),
        };
        update(cx, |u, _| (u.install, u.feed) = (Some(install), feed));
        [dir, packages]
    }

    fn update<R>(
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut Update, &mut Context<Update>) -> R,
    ) -> R {
        cx.update(|cx| Update::global(cx).update(cx, f))
    }

    fn state(cx: &TestAppContext) -> State {
        cx.read(|cx| Update::global(cx).read(cx).state.clone())
    }

    fn wait_for(cx: &mut TestAppContext, done: impl Fn(&State) -> bool) {
        wait_until(cx, |cx| done(&Update::global(cx).read(cx).state));
    }

    fn version(cx: &TestAppContext) -> Option<String> {
        cx.read(|cx| {
            let r = Update::global(cx).read(cx).release.clone();
            r.map(|r| r.version.to_string())
        })
    }

    fn files(dir: &TempDir) -> usize {
        fs::read_dir(dir.path()).unwrap().count()
    }

    #[gpui::test]
    fn a_cancel_mid_download_offers_again_leaves_no_file_and_a_new_download_starts(
        cx: &mut TestAppContext,
    ) {
        let (key, sign) = keys();
        let package = vec![7; 256 << 10];
        let server = Server::start(&sign, "9.9.9", &package, &sign(&package));
        let [_dir, packages] = boot(cx, &server, &key, Install::Windows);
        update(cx, |u, cx| u.check(cx));
        wait_for(cx, |s| *s == State::Offered);
        let release = server.hold();
        update(cx, |u, cx| u.download(cx));
        let half = package.len() as u64 / 2;
        wait_for(
            cx,
            |s| matches!(s, State::Downloading { received, .. } if *received == half),
        );
        assert_eq!(state(cx).percent(), Some(50));
        update(cx, |u, cx| {
            u.cancel();
            u.download(cx);
        });
        assert!(
            matches!(state(cx), State::Downloading { .. }),
            "nothing new until it ends"
        );
        drop(release);
        wait_for(cx, |s| *s == State::Offered);
        assert_eq!(files(&packages), 0);
        update(cx, |u, cx| u.download(cx));
        wait_for(cx, |s| *s == State::Ready);
        assert_eq!(files(&packages), 1);
    }

    #[gpui::test]
    fn a_click_while_a_download_runs_starts_nothing(cx: &mut TestAppContext) {
        let (key, sign) = keys();
        let package = vec![7; 256 << 10];
        let server = Server::start(&sign, "9.9.9", &package, &sign(&package));
        let [_dir, packages] = boot(cx, &server, &key, Install::Windows);
        update(cx, |u, cx| u.check(cx));
        wait_for(cx, |s| *s == State::Offered);
        let release = server.hold();
        update(cx, |u, cx| u.download(cx));
        wait_for(
            cx,
            |s| matches!(s, State::Downloading { received, .. } if *received > 0),
        );
        update(cx, |u, cx| {
            u.download(cx);
            u.check(cx);
        });
        assert!(matches!(state(cx), State::Downloading { .. }));
        drop(release);
        wait_for(cx, |s| *s == State::Ready);
        assert_eq!(files(&packages), 1);
    }

    #[gpui::test]
    fn a_bad_signature_fails_with_its_text_and_no_file(cx: &mut TestAppContext) {
        let (key, sign) = keys();
        let server = Server::start(&sign, "9.9.9", b"tampered", &sign(b"signed"));
        let [_dir, packages] = boot(cx, &server, &key, Install::Windows);
        update(cx, |u, cx| u.check(cx));
        wait_for(cx, |s| *s == State::Offered);
        update(cx, |u, cx| u.download(cx));
        wait_for(cx, |s| matches!(s, State::Failed(_)));
        let State::Failed(text) = state(cx) else {
            unreachable!()
        };
        assert!(text.starts_with("signature: "), "{text}");
        assert_eq!(files(&packages), 0);
        assert_eq!(version(cx).as_deref(), Some("9.9.9"), "still offered");
    }

    #[gpui::test]
    fn checks_go_on_daily_after_an_offer_and_find_a_newer_release(cx: &mut TestAppContext) {
        let (key, sign) = keys();
        let server = Server::start(&sign, "9.9.9", b"p", &sign(b"p"));
        let _dirs = boot(cx, &server, &key, Install::Windows);
        cx.update(start);
        wait_for(cx, |s| *s == State::Offered);
        assert_eq!(version(cx).as_deref(), Some("9.9.9"));
        server.offer(&sign, "10.0.0", b"p", &sign(b"p"));
        cx.executor().advance_clock(DAY);
        wait_until(cx, |cx| {
            let r = Update::global(cx).read(cx).release.clone();
            r.is_some_and(|r| r.version.major == 10)
        });
        assert_eq!(state(cx), State::Offered);
    }

    #[gpui::test]
    fn a_check_reports_up_to_date_and_an_error(cx: &mut TestAppContext) {
        let (key, sign) = keys();
        let server = Server::start(&sign, "0.3.0", b"", "");
        let _dirs = boot(cx, &server, &key, Install::Windows);
        update(cx, |u, cx| u.check(cx));
        assert_eq!(state(cx), State::Checking);
        wait_for(cx, |s| *s == State::UpToDate);
        update(cx, |u, cx| u.check(cx));
        wait_for(cx, |s| *s == State::UpToDate);
        server.offer(keys().1, "9.9.9", b"", "");
        update(cx, |u, cx| u.check(cx));
        wait_for(
            cx,
            |s| matches!(s, State::Failed(t) if t.starts_with("signature: ")),
        );
        assert_eq!(version(cx), None);
    }

    #[gpui::test]
    fn a_deb_never_downloads(cx: &mut TestAppContext) {
        let (key, sign) = keys();
        let server = Server::start(&sign, "9.9.9", b"p", &sign(b"p"));
        let [_dir, packages] = boot(cx, &server, &key, Install::Deb);
        for install in [Install::Deb, Install::Rpm] {
            update(cx, |u, cx| {
                u.install = Some(install);
                u.state = State::Idle;
                u.release = None;
                u.check(cx);
            });
            wait_for(cx, |s| *s == State::Offered);
            update(cx, |u, cx| u.download(cx));
            cx.run_until_parked();
            assert_eq!(state(cx), State::Offered);
            assert_eq!(files(&packages), 0);
        }
    }

    #[gpui::test]
    fn an_rpm_host_offers_no_deb_update_and_refuses_install(cx: &mut TestAppContext) {
        let mut host = cx.new_app();
        let (key, sign) = keys();
        let server = Server::start(&sign, "9.9.9", b"deb", &sign(b"deb"));
        let _host_dirs = boot(&mut host, &server, &key, Install::Rpm);
        let _client_dir = crate::boot(cx);
        let fake = FakeInstaller::default();
        host.update(|cx| serve_host(fake.clone(), cx));
        let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
        let remote =
            host.read(|host| cx.update(|cx| Remote::loopback("home".into(), workspace, host, cx)));
        wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
        let scope = cx.read(|cx| remote.read(cx).scope().clone());
        let foreground = cx.foreground_executor().clone();
        let checked = cx.read(|cx| scope.check_host_update(cx));
        let (target, status) = foreground.block_test(checked).unwrap();
        assert_eq!(status.version, "0.3.0");
        assert_eq!(status.offer, Ok(None));
        let action = HostAction::Install {
            version: "9.9.9".into(),
        };
        let install = cx.update(|cx| target.confirm(cx, action));
        let out = foreground.block_test(install);
        assert!(matches!(out, WriteOutcome::Refused(_)));
        assert!(fake.events.lock().unwrap().is_empty());
    }

    #[gpui::test]
    fn a_build_that_is_not_an_install_never_checks(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        update(cx, |u, cx| {
            assert_eq!(u.install, None);
            u.check(cx);
        });
        assert_eq!(state(cx), State::Idle);
    }

    #[gpui::test]
    fn two_instances_keep_their_downloaded_packages_apart(cx: &mut TestAppContext) {
        let (key, sign) = keys();
        let package = b"the new app";
        let server = Server::start(&sign, "9.9.9", package, &sign(package));
        let mut other = cx.new_app();
        let _dir = crate::boot(cx);
        let mut second = detached_core::git::testutil::Sandbox::new();
        second.state.cache_dir = cx.read(|cx| crate::core(cx).cache_dir.clone());
        let _other = second.dir;
        other.update(|cx| crate::init(Arc::new(second.state), cx));
        wait_until(&mut other, |cx| {
            crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
        });
        for app in [&mut *cx, &mut other] {
            update(app, |u, _| {
                u.install = Some(Install::Windows);
                (u.feed.base, u.feed.key) = (server.base.clone(), key.clone());
                u.feed.version = "0.3.0".into();
            });
            update(app, |u, cx| u.check(cx));
            wait_for(app, |s| *s == State::Offered);
            update(app, |u, cx| u.download(cx));
            wait_for(app, |s| *s == State::Ready);
        }
        for app in [&*cx, &other] {
            let (dir, path) = app.read(|cx| {
                let u = Update::global(cx).read(cx);
                let path = u.package.as_ref().expect("ready package").to_path_buf();
                (crate::core(cx).data_dir.join("updates"), path)
            });
            assert_eq!(fs::read(&path).unwrap(), package);
            assert_eq!(path.parent(), Some(dir.as_path()));
        }
    }
}
