//! Installed agents: which work here, their version and login, and in each row's details the
//! program it runs.

use std::time::Duration;

use detached_core::adapters::{self, Config, LoginStatus, PROVIDERS};
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, Focusable, IntoElement, ParentElement, Render,
    SharedString, Styled, Task, Window, prelude::FluentBuilder,
};
use kernel::agents::{Agents, Edit, Hindrance, Row, State};
use kernel::calls::Scope;
use kernel::chat::Chats;
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column};
use kit::controls::{
    Button, FieldEvent, FieldState, button, field, icon_button, segmented, toggle,
};
use kit::fmt::{count, human_bytes};
use kit::patterns::{Setting, said, setting, settings, settings_page};
use kit::tokens::space;

use super::on_host;
use crate::terminal::{self, Closed, Console, console};
use crate::util::{notice_failure, shown_path};

/// How often a login on the page is checked for having worked.
const LOGIN_EVERY: Duration = Duration::from_secs(4);

pub fn page(window: &mut Window, cx: &mut App) -> AnyView {
    agent_page(Workspace::get(cx).scope().clone(), None, false, window, cx)
}

/// Marks a cached Agents page to scan again the next time it renders.
pub(super) fn reset_scan(view: &AnyView, cx: &mut App) {
    if let Ok(page) = view.clone().downcast::<Page>() {
        page.update(cx, |p, _| p.loaded = false);
    }
}

/// Resets scan state and stops any open or pending login/install console when Settings closes.
pub(super) fn leave(view: &AnyView, cx: &mut App) {
    if let Ok(page) = view.clone().downcast::<Page>() {
        page.update(cx, |p, cx| {
            p.loaded = false;
            p.stop(cx);
            cx.notify();
        });
    }
}

/// The agents of the machine of `scope`, with the details of `open` in sight or its login begun.
pub(super) fn agent_page(
    scope: Scope,
    open: Option<&'static str>,
    log_in: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    let agents = Agents::in_scope(cx, scope.id());
    let config = config(&scope, cx);
    cx.new(|cx| {
        let paths = std::array::from_fn(|n| {
            let p = PROVIDERS[n];
            let saved = config.cli.get(p.id).cloned().unwrap_or_default();
            let path = cx.new(|cx| {
                FieldState::new(window, cx)
                    .placeholder(format!("Path to {}, empty to find it", p.cli))
                    .default_value(saved)
            });
            cx.subscribe_in(&path, window, move |page: &mut Page, _, e, window, cx| {
                if matches!(e, FieldEvent::PressEnter { .. } | FieldEvent::Blur) {
                    page.set_path(n, cx);
                    page.fill_paths(window, cx);
                }
            })
            .detach();
            path
        });
        let filled = paths
            .each_ref()
            .map(|path| path.read(cx).value().to_string());
        cx.observe(&agents, Page::follow).detach();
        cx.observe_global::<Chats>(|_, cx| cx.notify()).detach();
        if let Some(settings) = Settings::entity_in(cx, scope.id()) {
            cx.observe_in(&settings, window, |page: &mut Page, _, window, cx| {
                page.fill_paths(window, cx);
                cx.notify();
            })
            .detach();
        }
        let login = (agents.read(cx).rows.iter())
            .find(|r| log_in && Some(r.provider.id) == open)
            .and_then(|r| {
                let cli = r.cli.as_ref().filter(|c| !c.unreadable_shim)?;
                Some(adapters::login(r.provider, &cli.path))
            });
        let mut page = Page {
            agents,
            scope,
            open: open.filter(|_| !log_in),
            paths,
            filled,
            at_work: None,
            run: 0,
            loaded: false,
        };
        if let (Some(agent), Some(line)) = (open, login) {
            page.run(agent, false, &line, window, cx);
        }
        page
    })
    .into()
}

fn config(scope: &Scope, cx: &App) -> Config {
    Settings::in_scope(cx, scope.id())
        .and_then(|settings| settings.block(adapters::BLOCK))
        .unwrap_or_default()
}

/// The terminal of a login or an install on the page.
struct AtWork {
    agent: &'static str,
    installs: bool,
    console: Entity<Console>,
    _checks: Task<()>,
}

struct Page {
    scope: Scope,
    agents: Entity<Agents>,
    open: Option<&'static str>,
    paths: [Entity<FieldState>; PROVIDERS.len()],
    /// The saved path each of `paths` was filled with.
    filled: [String; PROVIDERS.len()],
    at_work: Option<AtWork>,
    run: u64,
    loaded: bool,
}

fn at(id: &str, what: &str) -> SharedString {
    format!("agents.{id}.{what}").into()
}

impl Page {
    fn send(&self, edit: Edit, cx: &mut App) {
        notice_failure(self.scope.edit_agents(cx, edit), cx);
    }

    fn act(
        &self,
        id: SharedString,
        label: impl Into<SharedString>,
        edit: impl Fn() -> Edit + 'static,
        cx: &Context<Self>,
    ) -> Button {
        button(id, label).on_click(cx.listener(move |page, _, _, cx| page.send(edit(), cx)))
    }

    /// Saves the path the person typed; one that was only looked at may be old.
    fn set_path(&self, n: usize, cx: &mut Context<Self>) {
        let path = self.paths[n].read(cx).value().trim().to_owned();
        let id = PROVIDERS[n].id;
        let saved = config(&self.scope, cx).cli.remove(id).unwrap_or_default();
        if path != self.filled[n] && path != saved {
            self.send(Edit::Cli(id.into(), path), cx);
        }
    }

    /// Fills the fields nobody types in with what is saved now.
    fn fill_paths(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut config = config(&self.scope, cx);
        for (n, path) in self.paths.iter().enumerate() {
            let saved = config.cli.remove(PROVIDERS[n].id).unwrap_or_default();
            let field = path.read(cx);
            let (text, used) = (field.value(), path.focus_handle(cx).is_focused(window));
            if text.trim() == saved {
                self.filled[n] = saved;
            } else if text.trim() == self.filled[n] && !used {
                self.filled[n] = saved.clone();
                path.update(cx, |field, cx| field.set_value(saved, window, cx));
            }
        }
    }

    fn stop(&mut self, cx: &mut App) {
        self.run += 1;
        if let Some(work) = self.at_work.take() {
            work.console.update(cx, |c, cx| c.close(cx));
        }
    }

    /// Takes the terminal away once the agent is logged in, or installed.
    fn follow(&mut self, agents: Entity<Agents>, cx: &mut Context<Self>) {
        let done = self.at_work.as_ref().is_some_and(|work| {
            let cli = agents.read(cx).row(work.agent).and_then(|r| r.cli.as_ref());
            cli.is_some_and(|c| match work.installs {
                true => c.version.is_some() && !work.console.read(cx).running(cx),
                false => c.login == LoginStatus::LoggedIn,
            })
        });
        if done {
            self.stop(cx);
        }
        cx.notify();
    }

    fn run(
        &mut self,
        agent: &'static str,
        installs: bool,
        line: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.scope.is_connected() {
            return kernel::activity::say("The machine is not connected", true, cx);
        }
        self.stop(cx);
        let run = self.run;
        let window = window.window_handle();
        let opened = match self.scope.id().is_local() {
            true => Task::ready(terminal::beside(line, cx).map_err(Into::into)),
            false => terminal::beside_for_agent(self.scope.clone(), agent.into(), installs, cx),
        };
        kernel::spawn_entity(cx, async move |this, cx| {
            let opened = opened.await;
            cx.update(|cx| match opened {
                Ok(session) => {
                    let kept = cx.update_window(window, |_, window, cx| {
                        this.update(cx, |page, cx| {
                            if page.run != run || !super::shows_page(cx.entity_id(), window, cx) {
                                return false;
                            }
                            page.show(agent, installs, session.clone(), window, cx);
                            true
                        })
                    });
                    if !matches!(kept, Ok(Ok(true))) {
                        session.update(cx, |s, cx| s.close(cx));
                    }
                }
                Err(e) => {
                    if this.upgrade().is_some_and(|p| p.read(cx).run == run) {
                        kernel::activity::say(e.to_string(), true, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn show(
        &mut self,
        agent: &'static str,
        installs: bool,
        session: Entity<terminal::Session>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        session.read(cx).focus.clone().focus(window, cx);
        let console = console(session, cx);
        cx.subscribe(&console, |page, _, _: &Closed, cx| {
            page.stop(cx);
            page.send(Edit::Scan, cx);
            cx.notify();
        })
        .detach();
        let checks = kernel::spawn_entity(cx, async move |this, cx| {
            loop {
                cx.background_executor().timer(LOGIN_EVERY).await;
                if this
                    .update(cx, |page, cx| page.send(Edit::Scan, cx))
                    .is_err()
                {
                    return;
                }
            }
        });
        self.at_work = Some(AtWork {
            agent,
            installs,
            console,
            _checks: checks,
        });
        cx.notify();
    }
}

/// What the row says of an agent that is on.
fn state(r: &Row, a: &Agents, config: &Config) -> (String, Tone) {
    let p = r.provider;
    let version = r.cli.as_ref().and_then(|c| c.version.as_ref());
    match a.hindrance(p, config) {
        Some(Hindrance::Downloading { received, total }) => {
            let part = p.adapter().unwrap_or_default();
            let done = match total {
                Some(t) if t > 0 => format!("{}%", received * 100 / t),
                _ => human_bytes(received),
            };
            (format!("Downloading {part}: {done}"), Tone::Dim)
        }
        Some(Hindrance::Verifying) => {
            let part = p.adapter().unwrap_or_default();
            (format!("Verifying {part}…"), Tone::Dim)
        }
        Some(Hindrance::Checking) => ("Looking for it…".into(), Tone::Dim),
        Some(Hindrance::NoAdapter(part)) => match version {
            Some(v) => (format!("{v} · needs {part}"), Tone::Waits),
            None => (format!("Needs {part}"), Tone::Waits),
        },
        Some(Hindrance::LoggedOut) => match version {
            Some(v) => (format!("{v} · Not logged in"), Tone::Waits),
            None => ("Not logged in".into(), Tone::Waits),
        },
        Some(h) => (h.why(p), Tone::Waits),
        None => {
            let v = version.map_or_else(String::new, ToString::to_string);
            match r.cli.as_ref().map(|c| c.login) {
                Some(LoginStatus::LoggedIn) => (format!("{v} · Logged in"), Tone::Dim),
                _ => (v, Tone::Dim),
            }
        }
    }
}

impl Page {
    fn buttons(&self, r: &Row, a: &Agents, config: &Config, cx: &Context<Self>) -> Vec<Button> {
        let (p, id) = (r.provider, r.provider.id);
        if let Some(op) = r.install_op {
            let cancel = move || Edit::Cancel {
                provider: id.into(),
                op,
            };
            return vec![self.act(at(id, "cancel"), "Cancel", cancel, cx)];
        }
        let mut buttons = vec![];
        let old = kernel::chat::outdated(&self.scope.id().machine, p, cx).len();
        if old > 0 {
            let restart = move || Edit::Restart(id.into());
            let tip = count(old, "mission moves", "missions move") + " to the new version";
            buttons.push(
                self.act(at(id, "restart"), "Restart all", restart, cx)
                    .tip(tip),
            );
        }
        let missing = r.cli.is_none() && a.loaded() && !config.cli.contains_key(id);
        let offer = (a.offer(id)).filter(|e| r.installed.current.as_ref() != Some(&e.version));
        let fits = config.adapter(p).is_some() && !missing && !r.busy();
        if let Some(offer) = offer.filter(|_| fits) {
            let version = offer.version.clone();
            let label = match r.installed.current {
                Some(_) => "Update",
                None => "Install",
            };
            let install = move || Edit::Install(id.into(), version.clone());
            let name = format!("{} {}", p.adapter().unwrap_or_default(), offer.version);
            buttons.push(self.act(at(id, "install"), label, install, cx).tip(name));
        }
        if self.at_work.as_ref().is_some_and(|w| w.agent == id) {
            return buttons;
        }
        let local = self.scope.id().is_local();
        let line = match &r.cli {
            Some(cli) if cli.login == LoginStatus::LoggedIn || cli.unreadable_shim => None,
            Some(cli) => {
                let cmd = local.then(|| adapters::login(p, &cli.path));
                Some(("login", "Log in", cmd))
            }
            None => missing.then(|| {
                let cmd = local.then(|| adapters::installer(p).to_owned());
                ("installer", "Install", cmd)
            }),
        };
        buttons.extend(line.map(|(what, label, line)| {
            let other = self.at_work.as_ref().map(|w| {
                let name = PROVIDERS
                    .iter()
                    .find(|p| p.id == w.agent)
                    .map_or(w.agent, |p| p.name);
                match w.installs {
                    true => format!("Finish installing {name} first"),
                    false => format!("Finish the login of {name} first"),
                }
            });
            let tip = other.unwrap_or_else(|| match &line {
                Some(line) => format!("Runs {line}"),
                None => format!("Runs on {}", self.scope.called()),
            });
            let line = line.unwrap_or_default();
            let run = button(at(id, what), label)
                .disabled(self.at_work.is_some())
                .tip(tip);
            run.on_click(cx.listener(move |page, _, window, cx| {
                page.run(id, what == "installer", &line, window, cx);
            }))
        }));
        buttons
    }

    /// The program an agent runs, and the part between it and Detached.
    fn details(
        &self,
        n: usize,
        r: &Row,
        a: &Agents,
        config: &Config,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let (p, id) = (r.provider, r.provider.id);
        let own = config.cli.get(id);
        let about = match &r.cli {
            Some(_) if own.is_some() => "Your own path".into(),
            Some(cli) if cli.unreadable_shim => format!(
                "Found at {}; enter the program path",
                shown_path(&cli.path.display().to_string(), self.scope.id().is_local())
            ),
            Some(cli) => format!(
                "Found at {}",
                shown_path(&cli.path.display().to_string(), self.scope.id().is_local())
            ),
            None if !a.loaded() => "Looking for it…".into(),
            None => match own {
                Some(path) => format!("Nothing at {path}"),
                None => format!("{} is not on the path", p.cli),
            },
        };
        let program = setting(at(id, "program"), "Program")
            .says(at(id, "found"), about)
            .control(self.act(at(id, "rescan"), "Check again", || Edit::Scan, cx))
            .under(field(at(id, "path"), &self.paths[n], "Path to the program"));
        let through = p.alt_adapter().map(|alt| {
            let choice = segmented(at(id, "backend"), "Runs through", ["Directly", alt])
                .picked(usize::from(config.uses_alt_adapter(p)))
                .on_pick(cx.processor(move |page, n: usize, _, cx| {
                    page.send(Edit::AltAdapter(id.into(), n == 1), cx);
                }));
            setting(at(id, "through"), "Runs through").control(choice)
        });
        let part = config.adapter(p).map(|name| {
            let version = match &r.installed.current {
                Some(v) => format!("Version {v}"),
                None => "Not installed".into(),
            };
            let part = setting(at(id, "part"), name).says(at(id, "adapter"), version);
            let previous = r.installed.previous.as_ref().filter(|_| !r.busy());
            part.when_some(previous, |part, v| {
                let back = move || Edit::Rollback(id.into());
                part.control(self.act(at(id, "rollback"), format!("Back to {v}"), back, cx))
            })
        });
        column()
            .pl(space::LG)
            .child(program)
            .children(through)
            .children(part)
    }

    fn agent(
        &self,
        (n, r): (usize, &Row),
        a: &Agents,
        config: &Config,
        cx: &Context<Self>,
    ) -> Setting {
        let (p, id) = (r.provider, r.provider.id);
        let on = config.shows(p);
        let (mut line, tone) = match on {
            true => state(r, a, config),
            false if r.cli.is_some() => ("Installed, turned off".into(), Tone::Dim),
            false => ("Off".into(), Tone::Dim),
        };
        if on {
            let waiting = kernel::chat::renewing(&self.scope.id().machine, p, cx);
            if waiting > 0 {
                let note = count(
                    waiting,
                    "mission restarts after its turn",
                    "missions restart after their turn",
                );
                line = match line.is_empty() {
                    true => note,
                    false => format!("{line} · {note}"),
                };
            }
        }
        let switch = toggle(at(id, "enabled"), format!("Use {}", p.name))
            .on(on)
            .on_change(cx.processor(move |page, on: bool, _, cx| {
                page.send(Edit::Enabled(id.into(), on), cx);
            }));
        let open = self.open == Some(id);
        let more = icon_button(
            at(id, "more"),
            if open { Icon::Down } else { Icon::Chevron },
            "Details",
        )
        .on_click(cx.listener(move |page, _, _, cx| {
            page.open = (!open).then_some(id);
            cx.notify();
        }));
        let mut agent = setting(at(id, "row"), p.name)
            .says(at(id, "state"), line)
            .tone(tone);
        if on {
            agent = (self.buttons(r, a, config, cx).into_iter()).fold(agent, Setting::control);
            agent = agent.control(more);
        }
        let failed = match &r.state {
            State::Failed(e) if on => Some(e.clone()),
            _ => None,
        };
        let console = self.at_work.as_ref().filter(|w| w.agent == id);
        agent
            .control(switch)
            .when_some(failed, |agent, e| {
                agent.under(said(at(id, "failed"), e, Tone::Bad))
            })
            .when_some(console, |agent, w| agent.under(w.console.clone()))
            .when(on && open, |agent| {
                agent.under(self.details(n, r, a, config, cx))
            })
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Here, not when Settings opens: finding a program runs it.
        if !self.loaded && self.scope.is_connected() {
            self.loaded = true;
            self.send(Edit::Scan, cx);
        }
        let a = self.agents.read(cx);
        let config = config(&self.scope, cx);
        let check = self
            .act(
                "agents.check".into(),
                "Check for updates",
                || Edit::Check,
                cx,
            )
            .busy(a.checking);
        let host = on_host("settings.agents.host", self.scope.id(), cx);
        let rows: Vec<_> = (a.rows.iter().enumerate())
            .map(|r| self.agent(r, a, &config, cx))
            .collect();
        let fault = a.error.clone();
        settings_page("settings.agents", "Installed agents", [check])
            .children(host)
            .children(fault.map(|e| said("agents.error", e, Tone::Bad)))
            .child(settings().children(rows))
    }
}
