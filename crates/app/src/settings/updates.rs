//! Updates: the running version and what the updater does, git, the command line, first start, the tour.

use std::collections::HashSet;

use detached_core::api;
use detached_core::types::EnvInfo;
use detached_core::update::{self as core_update, Install, RELEASES};
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, IntoElement, ParentElement, Render, Subscription,
    WeakEntity, Window, prelude::FluentBuilder,
};
use kernel::activity::Activity;
use kernel::blocking;
use kernel::calls::Machine;
use kernel::chat::Chats;
use kernel::council::live;
use kernel::inbox::Messages;
use kernel::proc;
use kernel::pty::Shells;
use kernel::remote::devices::Access;
use kernel::remote::{LinkState, Remote};
use kernel::update::{self, State, Update};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::controls::{Button, button};
use kit::patterns::{Setting, banner, setting, settings, settings_page};

use super::cli::{Cli, cli};
use crate::dock::{self, running};
use crate::window::confirm;
use crate::{actions, pages, util};

pub(super) fn page(_: &mut Window, cx: &mut App) -> AnyView {
    let core = kernel::core(cx).clone();
    let git = blocking::run(cx, move || api::env_info(&core));
    let scope = Workspace::get(cx).scope().clone();
    let (here, host) = (scope.id().is_local(), scope.remote_info(cx));
    cx.new(|cx| {
        kernel::spawn_entity(cx, async move |this: WeakEntity<Updates>, cx| {
            let log = host.await.ok().and_then(|host| host.log);
            this.update(cx, |this, cx| {
                this.log_file = log.map(|log| (log, here));
                cx.notify();
            })
            .ok();
        })
        .detach();
        kernel::spawn_entity(cx, async move |this: WeakEntity<Updates>, cx| {
            let git = git.await;
            this.update(cx, |this, cx| {
                this.git = Some(git);
                cx.notify();
            })
            .ok();
        })
        .detach();
        Updates {
            asking: false,
            cli: cli(cx),
            git: None,
            log: None,
            log_file: None,
            _watch: vec![
                cx.observe(&Update::global(cx), |_, _, cx| cx.notify()),
                cx.observe_global::<Chats>(|_, cx| cx.notify()),
                proc::observe_runs(cx),
                cx.observe(&Activity::global(cx), |_, _, cx| cx.notify()),
                live::observe_runs(cx),
                cx.observe_global::<Shells>(|_, cx| cx.notify()),
                cx.observe(&Messages::global(cx), |_, _, cx| cx.notify()),
            ],
        }
    })
    .into()
}

/// Installs the update that is ready, asking first when that ends work or may cut off paired machines.
pub(crate) fn restart_asking(w: &mut Window, cx: &mut App) {
    let Some(says) = restart_warning(cx) else {
        return restart(w, cx);
    };
    let go = ("Restart anyway", restart);
    confirm("update.live", "Restart Detached?", says, go).show(w, cx);
}

fn next_version(cx: &App) -> Option<String> {
    let u = Update::global(cx).read(cx);
    let packaged = u.install.as_ref().is_some_and(Install::packaged);
    u.installed
        .as_deref()
        .filter(|_| packaged)
        .map(str::to_owned)
        .or_else(|| u.release.as_ref().map(|r| r.version.to_string()))
}

fn older_machines(next: Option<&str>, cx: &App) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut names = Vec::new();
    for remote in Remote::all(cx) {
        let r = remote.read(cx);
        let scope = r.scope();
        let Machine::Host(id) = &scope.id().machine else {
            continue;
        };
        let skip = match r.state() {
            LinkState::Refused(Access::Revoked | Access::Gone) => true,
            LinkState::Incompatible { client, host } if host.protocol > client.protocol => true,
            LinkState::Online => next
                .zip(scope.host_build())
                .is_some_and(|(next, host)| !core_update::is_newer(next, &host)),
            _ => false,
        };
        if skip || !seen.insert(id.clone()) {
            continue;
        }
        let name = scope.called();
        names.push(if name.is_empty() { id.clone() } else { name });
    }
    names.sort();
    names
}

fn restart_warning(cx: &App) -> Option<String> {
    let live = running(cx);
    let hosts = older_machines(next_version(cx).as_deref(), cx);
    if live.is_empty() && hosts.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    if !live.is_empty() {
        parts.push(format!("Restarting ends {}.", live.join(", ")));
    }
    if !hosts.is_empty() {
        let who = hosts.join(", ");
        let pron = if hosts.len() == 1 { "it" } else { "they" };
        parts.push(format!(
            "Update {who} first, or {pron} may not reconnect if the protocol changes."
        ));
    }
    Some(parts.join(" "))
}

fn restart(w: &mut Window, cx: &mut App) {
    dock::confirm_restart(
        |_, cx| Update::global(cx).update(cx, Update::apply_ready),
        w,
        cx,
    );
}

struct Updates {
    /// Whether the restart warning banner is shown.
    asking: bool,
    cli: Entity<Cli>,
    git: Option<EnvInfo>,
    log: Option<Entity<super::log::LogSheet>>,
    /// The path of the file, and whether it is on this machine.
    log_file: Option<(String, bool)>,
    _watch: Vec<Subscription>,
}

impl Updates {
    fn open_log(&mut self, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        self.log = Some(super::log::sheet_view(
            move |_, cx| {
                this.update(cx, |u, cx| {
                    u.log = None;
                    cx.notify();
                })
                .ok();
            },
            cx,
        ));
        cx.notify();
    }
    fn version(&self, cx: &Context<Self>) -> Setting {
        let u = Update::global(cx).read(cx);
        let packaged = u.install.as_ref().is_some_and(Install::packaged);
        let manual = !u.can_update_in_place();
        let installed = u.installed.as_deref().filter(|_| packaged);
        let state = &u.state;
        let failed = matches!(state, State::Failed(_));
        let offered = u.release.is_some() && (failed || *state == State::Offered);
        let ready = *state == State::Ready || installed.is_some();
        let act = |id, label, f: fn(&mut Update, &mut Context<Update>)| {
            button(id, label).on_click(move |_, _, cx| Update::global(cx).update(cx, f))
        };
        let ask = |this: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
            match restart_warning(cx) {
                None => restart(w, cx),
                Some(_) => this.asking = true,
            }
            cx.notify();
        };
        let mut acts: Vec<Button> = vec![];
        if offered && !manual {
            acts.push(act("settings.update.download", "Download", Update::download).main());
        }
        if matches!(state, State::Downloading { .. }) {
            acts.push(act("settings.update.cancel", "Cancel", |u, _| u.cancel()));
        }
        if ready {
            acts.push(
                button("settings.update.restart", "Restart now")
                    .main()
                    .disabled(self.asking)
                    .on_click(cx.listener(move |this, _, w, cx| ask(this, w, cx))),
            );
        }
        if (packaged || (manual && u.release.is_some())) && installed.is_none() {
            acts.push(
                button("settings.update.releases", "Open releases page")
                    .on_click(|_, _, cx| crate::util::open_link(&format!("{RELEASES}/latest"), cx)),
            );
        }
        if u.install.is_some() {
            acts.push(
                act("settings.update.check", "Check now", Update::check).disabled(!u.can_check()),
            );
        }
        let newer = u.release.as_ref().map(|r| r.version.to_string());
        let says = match installed {
            Some(v) => format!("Detached {v} is installed. Restart to use it."),
            None => status(
                u.install.as_ref(),
                u.writable,
                state,
                &newer.unwrap_or_default(),
            ),
        };
        let name = format!("Detached {}", u.feed.version);
        let row = setting("settings.update.version", name)
            .says("settings.update.state", says)
            .when(failed && installed.is_none(), |r| r.tone(Tone::Bad));
        acts.into_iter().fold(row, Setting::control)
    }

    fn warning(
        &self,
        text: Option<String>,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let text = text?;
        let answer = |id: &'static str, label: &'static str, go: bool| {
            button(id, label).on_click(cx.listener(move |this, _, w, cx| {
                this.asking = false;
                if go {
                    restart(w, cx);
                }
                cx.notify();
            }))
        };
        Some(
            banner("settings.update.warning", text)
                .tone(Tone::Waits)
                .button(answer("settings.update.keep", "Not now", false).quiet())
                .button(answer("settings.update.anyway", "Restart anyway", true)),
        )
    }
}

/// The git that Detached runs.
fn git(env: Option<&EnvInfo>) -> Setting {
    let Some(env) = env else {
        return setting("settings.git", "Git").says("settings.git.path", "Looking…");
    };
    match env.git_version.strip_prefix("git version ") {
        Some(version) => setting("settings.git", format!("Git {version}"))
            .says("settings.git.path", env.git_path.clone()),
        None => setting("settings.git", "Git")
            .says(
                "settings.git.path",
                format!("Does not run: {}", env.git_path),
            )
            .tone(Tone::Bad),
    }
}

/// The file that the log is written to, on the machine the window looks at.
fn log_file((path, here): (String, bool)) -> Setting {
    let row = setting("settings.log.file", "Log file").says("settings.log.path", path.clone());
    row.when(here, |row| {
        row.control(
            button("settings.log.reveal", util::REVEAL_LABEL)
                .on_click(move |_, _, cx| util::reveal(path.clone().into(), cx)),
        )
    })
}

/// A service is updated where the other machines are.
fn machines() -> Setting {
    setting("settings.update.service", "Detached runs here as a service")
        .about("Its version, update and restart are on Machines")
        .control(
            button("settings.update.machines", "Machines").on_click(|_, window, cx| {
                super::close_in(window, cx);
                pages::open(pages::MACHINES, window, cx);
            }),
        )
}

/// What the page says the updater is doing with version `v`.
fn status(install: Option<&Install>, writable: bool, state: &State, v: &str) -> String {
    match (install, state) {
        (None, _) => "Updates are off: this build was not installed from a release package.".into(),
        (_, State::Idle) => "Not checked yet".into(),
        (_, State::Checking) => "Checking…".into(),
        (_, State::UpToDate) => "Up to date".into(),
        (Some(i), State::Offered) if i.packaged() => {
            format!("Detached {v} is out. The package manager updates it.")
        }
        (Some(Install::Mac(_)), State::Offered) if !writable => format!(
            "Detached {v} is out, but its folder cannot be written to. Move Detached to Applications, or ask an administrator."
        ),
        (Some(_), State::Offered) if !writable => format!(
            "Detached {v} is out, but its folder cannot be written to. Move it to a writable folder, or ask an administrator."
        ),
        (_, State::Offered) => format!("Detached {v} is available."),
        (_, s @ State::Downloading { received, .. }) => match s.percent() {
            Some(p) => format!("Downloading {v}: {p}%"),
            None => format!("Downloading {v}: {}", kit::fmt::human_bytes(*received)),
        },
        (_, State::Verifying) => format!("Verifying {v}…"),
        (_, State::Ready) => format!("Detached {v} is ready and installs on Restart now."),
        (_, State::Installing) => format!("Installing {v}…"),
        (_, State::Failed(e)) => e.clone(),
    }
}

impl Render for Updates {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let run = |id, label, action| {
            button(id, label).on_click(move |_, window, cx| actions::dispatch(window, cx, action))
        };
        let first = setting("settings.first", "First start")
            .about("Repositories, agents, machines and accounts on one page")
            .control(
                button("settings.first.open", "Open").on_click(|_, window, cx| {
                    super::close_in(window, cx);
                    pages::open(pages::FIRST, window, cx);
                }),
            );
        let tour = setting("settings.tour", "Tour")
            .about("A walk through the app, or what is new in this version")
            .control(run(
                "tour.settings.whatsNew",
                "What is new",
                "tour.whatsNew",
            ))
            .control(run(
                "tour.settings.welcome",
                "Show the tour",
                "tour.welcome",
            ));
        let log = setting("settings.log", "Log")
            .about("Recent errors and warnings of Detached")
            .control(
                button("settings.log.open", "Open the log")
                    .on_click(cx.listener(|this, _, _, cx| this.open_log(cx))),
            );
        let u = Update::global(cx).read(cx);
        let ready = u.state == State::Ready
            || u.installed.is_some() && u.install.as_ref().is_some_and(Install::packaged);
        let warn = if self.asking && ready {
            restart_warning(cx)
        } else {
            None
        };
        if self.asking && warn.is_none() {
            self.asking = false;
        }
        settings_page("settings.updates", "Updates", [])
            .child(match update::serving_host(cx) {
                true => settings().child(machines()),
                false => (settings().child(self.version(cx))).children(self.warning(warn, cx)),
            })
            .child(
                settings()
                    .child(git(self.git.as_ref()))
                    .child(self.cli.clone())
                    .child(first)
                    .child(tour)
                    .child(log)
                    .children(self.log_file.clone().map(log_file)),
            )
            .children(self.log.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_says_what_the_updater_does() {
        let loading = |received, total| State::Downloading { received, total };
        for (state, says) in [
            (State::Idle, "Not checked yet"),
            (State::Checking, "Checking…"),
            (State::UpToDate, "Up to date"),
            (State::Offered, "Detached 9.9.9 is available."),
            (loading(50, Some(200)), "Downloading 9.9.9: 25%"),
            (loading(2_500_000, None), "Downloading 9.9.9: 2.4 MB"),
            (State::Verifying, "Verifying 9.9.9…"),
            (State::Installing, "Installing 9.9.9…"),
            (State::Failed("No space left".into()), "No space left"),
        ] {
            assert_eq!(status(Some(&Install::Windows), true, &state, "9.9.9"), says);
        }
        for install in [Install::Deb, Install::Rpm] {
            assert_eq!(
                status(Some(&install), false, &State::Offered, "9.9.9"),
                "Detached 9.9.9 is out. The package manager updates it."
            );
        }
        assert_eq!(
            status(
                Some(&Install::Mac("/Volumes/Detached/Detached.app".into())),
                false,
                &State::Offered,
                "9.9.9"
            ),
            "Detached 9.9.9 is out, but its folder cannot be written to. Move Detached to Applications, or ask an administrator."
        );
        assert_eq!(
            status(
                Some(&Install::AppImage("/opt/Detached.AppImage".into())),
                false,
                &State::Offered,
                "9.9.9"
            ),
            "Detached 9.9.9 is out, but its folder cannot be written to. Move it to a writable folder, or ask an administrator."
        );
    }
}
