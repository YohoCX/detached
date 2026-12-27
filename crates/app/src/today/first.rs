//! First start: what Detached needs to work, on one page. Updates opens it again.

use detached_core::adapters::{self, Config, LoginStatus, Provider};
use gpui_kit::{
    App, AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled,
    Subscription, Task, Window, div,
};
use kernel::agents::{Agents, Edit};
use kernel::calls::ScopeId;
use kernel::own::{owned, set_own, take_own};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, row};
use kit::controls::{Button, button};
use kit::fmt::count;
use kit::patterns::{Setting, page, said, setting, settings};
use kit::tokens::ICON;

use crate::pages::{self, Page, PageSpec, Place};
use crate::{remote, repos, settings, tour};

pub(super) fn register(cx: &mut App) {
    pages::register(
        cx,
        PageSpec {
            id: pages::FIRST.into(),
            title: "First start".into(),
            icon: Icon::Home,
            place: Place::Hidden,
            badge: None,
            view: |_: &Page, _, cx| cx.new(First::new).into(),
            whole: false,
            floats: false,
        },
    );
}

/// Shows it to one who has nothing here yet, and the tour to others.
pub fn welcome(cx: &mut App) {
    let bare = tour::completed(cx).is_empty() && !ready(cx);
    match crate::window::main_window(cx).filter(|_| bare) {
        Some(window) => {
            _ = window.update(cx, |_, window, cx| pages::open(pages::FIRST, window, cx));
        }
        None => tour::auto_start(cx),
    }
}

/// Waits for the first repository. Not the page's own: with it comes a workspace, and pages are
/// built anew.
struct Adding(#[expect(dead_code)] Subscription);

/// Shows `page` again once there is a repository.
pub(super) fn come_back(page: &'static str, window: &mut Window, cx: &mut App) {
    if !Workspace::get(cx).repos().is_empty() {
        return;
    }
    let seen = window.observe(&Workspace::global(cx), cx, move |ws, window, cx| {
        if owned::<Adding>(cx).is_some() && !ws.read(cx).view(cx).repos().is_empty() {
            take_own::<Adding>(cx);
            pages::open(page, window, cx);
        }
    });
    set_own(Adding(seen), cx);
}

fn repositories(cx: &App) -> usize {
    // The folders stand in for the repositories until those are read.
    let folders = Settings::get(cx).workspaces.iter().map(|w| w.folders.len());
    match Workspace::get(cx).repos().len() {
        0 => folders.sum(),
        n => n,
    }
}

fn ready(cx: &App) -> bool {
    repositories(cx) > 0 || !remote::hosts(cx).is_empty()
}

/// The agents installed on the machine of `scope` that are off, in words, and what turns each on.
pub(super) fn turned_off(
    agents: &Agents,
    scope: &ScopeId,
    cx: &App,
) -> Option<(String, Vec<Button>)> {
    let off = agents.off(&kernel::chat::provider_config_in(scope, cx));
    let names: Vec<_> = off.iter().map(|p| p.short_name).collect();
    let words = match names.as_slice() {
        [] => return None,
        [one] => format!("{one} is installed, turned off"),
        [most @ .., last] => {
            format!("{} and {last} are installed, turned off", most.join(", "))
        }
    };
    let turn_on = |agent: &'static Provider| {
        let scope = scope.clone();
        button(
            SharedString::from(format!("today.turnOn.{}", agent.id)),
            format!("Turn on {}", agent.short_name),
        )
        .on_click(move |_, _, cx| settings::turn_on(&scope, agent, cx))
    };
    Some((words, off.into_iter().map(turn_on).collect()))
}

const ADVISED: &str = "Advised: without one Detached is a git client";

struct First {
    agents: Entity<Agents>,
    accounts: usize,
    _load: Task<()>,
    _subs: [Subscription; 4],
}

impl First {
    fn new(cx: &mut Context<Self>) -> Self {
        let ws = Workspace::get(cx);
        let scope = ws.local_id().clone();
        if let Some(scope) = ws.scope_in(&scope) {
            crate::util::notice_failure(scope.edit_agents(cx, Edit::Scan), cx);
        }
        let agents = Agents::in_scope(cx, &scope);
        let hosts = remote::Hosts::global(cx);
        let subs = [
            cx.observe(&agents, |_, _, cx| cx.notify()),
            cx.observe(&hosts, |_, _, cx| cx.notify()),
            cx.observe(&Settings::global(cx), |this, _, cx| this.load(cx)),
            cx.observe(&Workspace::global(cx), |_, _, cx| cx.notify()),
        ];
        let mut first = Self {
            agents,
            accounts: 0,
            _load: Task::ready(()),
            _subs: subs,
        };
        first.load(cx);
        first
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let ws = Workspace::get(cx);
        let Some(scope) = ws.scope_in(ws.local_id()) else {
            return;
        };
        let read = scope.read_settings(cx, None);
        self._load = kernel::spawn_entity(cx, async move |this, cx| {
            if let Ok(data) = read.await {
                _ = this.update(cx, |this, cx| {
                    this.accounts = settings::accounts_in(&data);
                    cx.notify();
                });
            }
        });
        cx.notify();
    }

    /// Who is on here, if anyone, and whether one can work.
    fn agents(&self, cx: &App) -> (Option<String>, bool) {
        let agents = self.agents.read(cx);
        let config: Config = Settings::get(cx).block(adapters::BLOCK).unwrap_or_default();
        let here = |in_: bool| -> Vec<&str> {
            let shown = agents.rows.iter().filter(|r| config.shows(r.provider));
            let of = shown.filter(|r| {
                let cli = r.cli.as_ref();
                cli.is_some_and(|c| (c.login != LoginStatus::LoggedOut) == in_)
            });
            of.map(|r| r.provider.name).collect()
        };
        let (ready, out) = (here(true), here(false));
        match (agents.loaded(), ready.is_empty(), out.is_empty()) {
            (false, ..) => (Some("Looking for agents here".into()), true),
            (_, false, _) => (Some(format!("{} can work here", ready.join(", "))), true),
            (_, _, false) => (Some(format!("{} not logged in", out.join(", "))), false),
            _ => (None, false),
        }
    }
}

impl Render for First {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (repositories, machines) = (repositories(cx), remote::hosts(cx));
        let (good, dim) = (Tone::Good.color(cx), Tone::Dim.color(cx));
        let part = |id: &str, name, icon: Icon, done: bool, line: String, acts: Vec<Button>| {
            let (mark, ink) = if done {
                (Icon::Check, good)
            } else {
                (icon, dim)
            };
            let row = setting(format!("first.{id}.row"), name)
                .lead(div().text_color(ink).child(mark.size(ICON)))
                .says(format!("first.{id}.state"), line);
            acts.into_iter().fold(row, Setting::control)
        };
        let own = part(
            "repositories",
            "Repositories",
            Icon::Repo,
            repositories > 0,
            match repositories {
                0 => "A folder on the disk, or an address to clone".into(),
                n => format!("{} here", count(n, "repository", "repositories")),
            },
            vec![
                button("first.repositories", "Add").on_click(|_, window, cx| {
                    come_back(pages::FIRST, window, cx);
                    repos::open_add(window, cx);
                }),
            ],
        );
        let (on, can) = self.agents(cx);
        let local = Workspace::get(cx).local_id();
        let (off, turn_on) = turned_off(self.agents.read(cx), local, cx).unzip();
        let mut line: Vec<_> = on.into_iter().chain(off).collect();
        if line.is_empty() {
            line.push("None here yet".into());
        }
        if !can {
            line.push(ADVISED.into());
        }
        let mut acts = turn_on.unwrap_or_default();
        acts.push(
            button("first.agents", "Set up").on_click(|_, _, cx| settings::open(cx, "agents")),
        );
        let agent = part(
            "agents",
            "An agent",
            Icon::Agent,
            can && self.agents.read(cx).loaded(),
            line.join(". "),
            acts,
        );
        let names: Vec<_> = machines.iter().map(|m| m.name.as_str()).collect();
        let machine = part(
            "machines",
            "Another machine",
            Icon::Machine,
            !names.is_empty(),
            match names.is_empty() {
                true => "Work in the repositories of another computer or a server".into(),
                false => names.join(", "),
            },
            vec![
                button("first.machines", "Connect").on_click(|_, window, cx| {
                    remote::open_connect(window, cx);
                }),
            ],
        );
        let account = part(
            "accounts",
            "Accounts",
            Icon::Key,
            self.accounts > 0,
            match self.accounts {
                0 => "GitHub, GitLab or Jira, for merge requests and issues".into(),
                n => format!("{} here", count(n, "account", "accounts")),
            },
            vec![
                button("first.accounts", "Add").on_click(|_, _, cx| settings::open(cx, "accounts")),
            ],
        );
        let start = button("first.start", "Start")
            .main()
            .grey((!ready(cx)).then_some("Add a repository first"))
            .on_click(|_, window, cx| {
                pages::open(pages::TODAY, window, cx);
                tour::auto_start_in(window, cx);
            });
        let need = (!ready(cx)).then(|| {
            let line = "It starts with one repository, or a machine that has some";
            said("first.need", line, Tone::Dim)
        });
        page(pages::FIRST, "What Detached works with")
            .child(settings().children([own, agent, machine, account]))
            .child(
                row()
                    .child(div().flex_1().min_w_0().children(need))
                    .child(start),
            )
    }
}
