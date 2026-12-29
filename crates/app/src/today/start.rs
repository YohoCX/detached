//! The field for new work: what to do, in which repositories, on which machine, by which model.

use std::collections::HashMap;
use std::rc::Rc;

use detached_core::adapters::{PROVIDERS, Provider};
use detached_core::backend::random;
use detached_core::chat_settings::Preset;
use detached_core::limits::Snapshot;
use detached_core::tracker::{Issue, SearchPage, TrackerInfo};
use detached_core::types::RepoInfo;
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext, Context, Entity, IntoElement, ParentElement,
    Render, SharedString, Styled, Subscription, WeakEntity, Window, div, prelude::*,
};
use kernel::agents::{Agents, Edit};
use kernel::calls::{ScopeId, Start};
use kernel::own::{Own, owned, set_own, take_own};
use kernel::remote::LinkState;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::ui_state;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, row};
use kit::controls::{AreaState, FieldEvent, button, fill, item, menu, menu_button};
use kit::patterns::{Pick, composer, said};
use kit::tokens::space;
use serde::{Deserialize, Serialize};

use super::branch::Plan;
use super::first;
use crate::chat;
use crate::pages::{self, Work};
use crate::util::{folder_name, repo_folders};
use crate::who::{Chosen, OnPick, Picked, Who};
use crate::window::elsewhere;
use crate::{jira, remote, repos, settings, util};

const ASK: &str = "What should we work on?";
const NO_AGENT: &str = "No agent here yet";
const NONE: &str = "Add a repository to start working";
/// Repositories that stand beside the field; the rest is behind a menu.
const NEAR: usize = 5;

pub(super) struct Field {
    me: WeakEntity<Self>,
    pub(super) text: Entity<AreaState>,
    pub(super) scope: ScopeId,
    pub(super) picked: Vec<String>,
    pub(super) plan: Plan,
    /// Who does it, when that is not the usual one.
    chosen: Option<Chosen>,
    agents: Entity<Agents>,
    quota: Interest<Snapshot>,
    /// The agents of this machine were asked for.
    looked: bool,
    pub(super) window: AnyWindowHandle,
    /// Start was pressed before all it needs was read.
    asked: bool,
    starting: bool,
    trackers: Interest<Vec<TrackerInfo>>,
    issues: Option<Interest<SearchPage>>,
    seen: bool,
    _watch: [Subscription; 6],
}

/// Start was pressed before the window's workspace was read.
struct Asked;

/// What is picked for the words that are not sent yet.
#[derive(Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Picks {
    repos: Vec<String>,
    agent: Option<String>,
    model: Option<String>,
    effort: Option<String>,
}

/// `text` under what is written already.
fn under(was: &str, text: &str) -> String {
    let all = format!("{}\n\n{}", was.trim_end(), text.trim_start());
    all.trim_start().to_owned()
}

pub(super) fn key(name: &str, scope: &ScopeId) -> String {
    scope.ui_key(&format!("today.{name}"), &[])
}

/// The repositories a mission can take, the last used first.
pub(super) fn takes(scope: &ScopeId, cx: &App) -> Vec<RepoInfo> {
    let recent: Vec<String> = ui_state::get(&key("repos", scope), cx).unwrap_or_default();
    let all = Workspace::get(cx).repos_in(scope).iter();
    let mut all: Vec<_> = all
        .filter(|r| r.worktree_of.is_none() && !r.read_only)
        .cloned()
        .collect();
    all.sort_by_key(|r| {
        recent
            .iter()
            .position(|p| *p == r.path)
            .unwrap_or(recent.len())
    });
    all
}

impl Field {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let scope = Workspace::get(cx).scope().id().clone();
        let mut draft: String = ui_state::get(&key("draft", &scope), cx).unwrap_or_default();
        // What was typed before the workspace was read.
        let early = ScopeId {
            workspace: String::new(),
            ..scope.clone()
        };
        let mut asked = owned::<Asked>(cx).is_some();
        if scope != early {
            asked = take_own::<Asked>(cx).is_some() && draft.is_empty();
            if let Some(words) = ui_state::get::<String>(&key("draft", &early), cx) {
                draft = under(&draft, &words);
                ui_state::set(&key("draft", &scope), &draft, cx);
                ui_state::remove(&key("draft", &early), cx);
            }
        }
        if draft.is_empty() {
            ui_state::remove(&key("picks", &scope), cx);
        }
        let picks: Picks = ui_state::get(&key("picks", &scope), cx).unwrap_or_default();
        let agent = picks.agent.as_deref();
        let agent = PROVIDERS.into_iter().find(|p| Some(p.id) == agent);
        let text = cx.new(|cx| {
            let mut text = AreaState::new(window, cx)
                .auto_grow(2, 10)
                .submit_on_enter(true);
            fill(&mut text, draft, window, cx);
            text
        });
        let agents = Agents::in_scope(cx, &scope);
        let watch = [
            cx.observe_in(&agents, window, |this, _, window, cx| {
                this.go_on(window, cx)
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                // One may have been installed in a terminal meanwhile.
                if this.seen && window.is_window_active() && this.bare(cx) {
                    this.look(cx);
                }
            }),
            cx.observe_in(&Workspace::global(cx), window, |this, _, window, cx| {
                this.follow(cx);
                this.go_on(window, cx);
            }),
            cx.observe_in(&Settings::global(cx), window, |this, _, window, cx| {
                this.go_on(window, cx);
            }),
            cx.observe_global_in::<Own<Work>>(window, |this, window, cx| this.take(window, cx)),
            cx.subscribe_in(&text, window, |this, text, event, window, cx| match event {
                FieldEvent::Change => {
                    let text = text.read(cx).value().to_string();
                    this.keep(text, cx);
                }
                FieldEvent::PressEnter { shift: false, .. } => this.start(window, cx),
                _ => {}
            }),
        ];
        let here = Workspace::get(cx).scope().clone();
        let quota = kernel::session::limits::get(cx, here.clone());
        let trackers = kernel::jira::sources(cx, here);
        let plan = Plan::saved(&scope, cx);
        let mut field = Self {
            me: cx.weak_entity(),
            text,
            scope,
            picked: picks.repos,
            plan,
            chosen: agent.map(|provider| Chosen {
                provider,
                model: picks.model,
                effort: picks.effort,
            }),
            agents,
            quota: Interest::shared_view(quota, cx),
            looked: false,
            window: window.window_handle(),
            asked,
            starting: false,
            trackers: Interest::observe_view(trackers, false, Self::find_issues, cx),
            issues: None,
            seen: true,
            _watch: watch,
        };
        field.follow(cx);
        field.find_issues(cx);
        field.take(window, cx);
        field.go_on(window, cx);
        field
    }

    fn keep(&self, text: String, cx: &mut App) {
        if text.trim().is_empty() {
            // The same words typed anew are new work.
            ui_state::remove(&key("sent", &self.scope), cx);
        }
        match text.is_empty() {
            true => ui_state::remove(&key("draft", &self.scope), cx),
            false => ui_state::set(&key("draft", &self.scope), text, cx),
        }
    }

    fn put(&self, text: String, window: &mut Window, cx: &mut App) {
        self.keep(text.clone(), cx);
        self.text
            .update(cx, |field, cx| fill(field, text, window, cx));
    }

    fn keep_picks(&self, cx: &mut App) {
        let agent = self.chosen.clone();
        let picks = Picks {
            repos: self.picked.clone(),
            agent: agent.as_ref().map(|a| a.provider.id.into()),
            model: agent.as_ref().and_then(|a| a.model.clone()),
            effort: agent.and_then(|a| a.effort),
        };
        ui_state::set(&key("picks", &self.scope), picks, cx);
    }

    /// Takes the words along to where one goes, unless another window shows that.
    fn leave(&self, to: &ScopeId, cx: &mut App) {
        let text = self.text.read(cx).value();
        if text.trim().is_empty() || *to == self.scope || elsewhere(to, cx).is_some() {
            return;
        }
        let there = key("draft", to);
        let was: String = ui_state::get(&there, cx).unwrap_or_default();
        ui_state::set(&there, under(&was, &text), cx);
        ui_state::remove(&key("draft", &self.scope), cx);
    }

    pub(super) fn focus(&self, window: &mut Window, cx: &mut App) {
        self.text.update(cx, |text, cx| text.focus(window, cx));
    }

    /// Drops picks that are gone; the only repository is picked by itself.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let takes = takes(&self.scope, cx);
        if Workspace::get(cx).loaded_in(&self.scope) {
            self.picked.retain(|p| takes.iter().any(|r| r.path == *p));
        }
        if let [only] = &takes[..] {
            self.picked = vec![only.path.clone()];
        }
        if !self.looked && Workspace::get(cx).scope().is_connected() {
            self.looked = true;
            if self.here(cx).is_none_or(|here| here.is_empty()) {
                self.look(cx);
            }
        }
        self.replan(cx);
    }

    /// Asks the machine which agents it has.
    fn look(&self, cx: &mut Context<Self>) {
        let found = Workspace::get(cx).scope().edit_agents(cx, Edit::Scan);
        kernel::spawn_entity(cx, async move |this, cx| {
            if let Err(e) = found.await {
                _ = this.update(cx, |this, cx| {
                    this.let_go(cx);
                    kernel::activity::say(e.to_string(), true, cx);
                });
            }
        })
        .detach();
    }

    /// The agents installed on the machine; none until it has said.
    fn here(&self, cx: &App) -> Option<Vec<&'static Provider>> {
        let agents = self.agents.read(cx);
        let config = kernel::chat::provider_config_in(&self.scope, cx);
        let rows = agents.rows.iter().filter(|r| r.cli.is_some());
        let shown = rows.map(|r| r.provider).filter(|p| config.shows(p));
        agents.loaded().then(|| shown.collect())
    }

    /// No agent can work here.
    fn bare(&self, cx: &App) -> bool {
        self.here(cx).is_some_and(|here| here.is_empty())
    }

    /// Takes the work another place opened the page for.
    fn take(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Work {
            text,
            repos,
            branch,
        }) = pages::take_work(cx)
        else {
            return;
        };
        if !text.is_empty() {
            let text = under(&self.text.read(cx).value(), &text);
            self.put(text, window, cx);
        }
        if !repos.is_empty() {
            self.picked = repos;
            self.keep_picks(cx);
        }
        if branch.is_some() {
            self.name_branch(branch, cx);
        }
        self.follow(cx);
        self.focus(window, cx);
    }

    pub(super) fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        if self.seen == seen {
            return;
        }
        self.seen = seen;
        self.quota.hold(seen, cx);
        self.trackers.hold(seen, cx);
        if let Some(issues) = &mut self.issues {
            issues.hold(seen, cx);
        }
        if seen {
            self.find_issues(cx);
        }
    }

    fn find_issues(&mut self, cx: &mut Context<Self>) {
        if !self.seen {
            return;
        }
        let all = self.trackers.read(cx).value.as_ref();
        let first = all.and_then(|all| Some(all.first()?.source.clone()));
        let found = first.map(|source| {
            let scope = Workspace::get(cx).scope().clone();
            let query = source.default_query().to_owned();
            kernel::jira::search(cx, scope, Some(source), query, None)
        });
        let cur = self.issues.as_ref().map(|i| i.resource().entity_id());
        if cur != found.as_ref().map(Entity::entity_id) {
            self.issues = found.map(|f| Interest::shared_view(f, cx));
        }
    }

    fn toggle(&mut self, repo: &str, cx: &mut Context<Self>) {
        match self.picked.iter().position(|p| p == repo) {
            Some(at) => _ = self.picked.remove(at),
            None => self.picked.push(repo.to_owned()),
        }
        self.keep_picks(cx);
        self.replan(cx);
    }

    /// The agent, the model and the effort it would start with.
    fn who(&self, cx: &App) -> Option<Chosen> {
        let here = self.here(cx);
        let is_here = |p: &Provider| here.as_ref().is_none_or(|h| h.iter().any(|x| x.id == p.id));
        if let Some(chosen) = self.chosen.as_ref().filter(|c| is_here(c.provider)) {
            return Some(chosen.clone());
        }
        let provider = kernel::chat::default_provider_in(&self.scope, cx)
            .filter(|p| is_here(p))
            .or_else(|| here.as_ref()?.first().copied())?;
        Some(Chosen::usual(provider, None, &self.preset(cx)))
    }

    fn preset(&self, cx: &App) -> Preset {
        Settings::in_scope(cx, &self.scope)
            .map(Preset::read)
            .unwrap_or_default()
    }

    /// All a start needs to know was read.
    fn ready(&self, cx: &App) -> bool {
        let here = Settings::ready(cx) && Workspace::get(cx).loaded() && self.here(cx).is_some();
        here && self.planned(cx)
    }

    pub(super) fn go_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.asked && self.ready(cx) {
            self.asked = false;
            self.start(window, cx);
        } else if self.asked && self.is_away(cx) {
            self.let_go(cx);
            self.says_away(cx);
        }
        cx.notify();
    }

    /// Its machine was there and is not now.
    fn is_away(&self, cx: &App) -> bool {
        let hosts = remote::hosts(cx);
        let host = hosts.iter().find(|h| h.scope.machine == self.scope.machine);
        host.is_some_and(|h| !matches!(h.state, LinkState::Online | LinkState::Connecting))
    }

    fn says_away(&self, cx: &mut App) {
        let name = remote::machine_name(&self.scope.machine, cx);
        kernel::activity::say(format!("{name} is not connected"), true, cx);
    }

    /// Gives back words that wait for the machine.
    fn let_go(&mut self, cx: &mut Context<Self>) {
        self.asked = false;
        take_own::<Asked>(cx);
        cx.notify();
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.text.read(cx).value().trim().to_owned();
        if text.is_empty() || self.starting || self.asked {
            return;
        }
        if !self.ready(cx) {
            if self.is_away(cx) {
                return self.says_away(cx);
            }
            if self.here(cx).is_none() && Workspace::get(cx).scope().is_connected() {
                self.look(cx);
            }
            self.asked = true;
            if self.scope.workspace.is_empty() {
                set_own(Asked, cx);
            }
            return cx.notify();
        }
        if takes(&self.scope, cx).is_empty()
            || self.wrong(cx).is_some()
            || self.scope.is_local() && !kernel::chat::can_start(cx)
        {
            return;
        }
        let Some(who) = self.who(cx) else {
            return;
        };
        let mut recent: Vec<_> = takes(&self.scope, cx).into_iter().map(|r| r.path).collect();
        recent.sort_by_key(|p| !self.picked.contains(p));
        ui_state::set(&key("repos", &self.scope), recent, cx);
        let mut start = Start {
            begin: self.beginning(text.clone(), cx),
            provider: who.provider.id.into(),
            model: who.model,
            effort: who.effort,
            prompt: text.clone().into(),
            receipt: None,
        };
        // The same work again may have begun already, though its answer was lost.
        let sent = key("sent", &self.scope);
        let last: Option<Start> = ui_state::get(&sent, cx);
        start.receipt = last.as_ref().and_then(|last| last.receipt.clone());
        if last.as_ref() != Some(&start) {
            start.receipt = Some(random());
            ui_state::set(&sent, &start, cx);
        }
        self.starting = true;
        cx.notify();
        let [draft, picks, branch] = ["draft", "picks", "branch"].map(|k| key(k, &self.scope));
        let own = ui_state::value(&branch, cx).cloned();
        let named = self.plan.own.clone();
        let scope = Workspace::get(cx).scope().clone();
        let begun = chat::begin(scope, start, cx);
        let words = text.clone();
        let (this, handle) = (cx.weak_entity(), window.window_handle());
        kernel::spawn(cx, async move |cx| {
            let begun = begun.await;
            // The page and its window may be gone by now.
            cx.update(|cx| {
                if begun {
                    ui_state::remove(&sent, cx);
                }
                if begun && ui_state::get(&draft, cx).is_some_and(|d: String| d.trim() == text) {
                    ui_state::remove(&draft, cx);
                    ui_state::remove(&picks, cx);
                }
                if begun && ui_state::value(&branch, cx) == own.as_ref() {
                    ui_state::remove(&branch, cx);
                }
            });
            let done = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                this.starting = false;
                // What came meanwhile, a branch or an issue under the words, is of the next one.
                if begun && this.plan.own == named {
                    this.forget_branch(cx);
                }
                let now = this.text.read(cx).value().trim().to_owned();
                if let Some(rest) = now.strip_prefix(&words).filter(|_| begun) {
                    if rest.is_empty() {
                        this.picked.clear();
                        this.follow(cx);
                    }
                    this.put(rest.trim().to_owned(), window, cx);
                }
                cx.notify();
            };
            _ = handle.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| done(this, window, cx))
            });
        })
        .detach();
    }

    fn repo_buttons(&self, takes: &[RepoInfo], cx: &Context<Self>) -> Vec<AnyElement> {
        let folders = repo_folders(takes);
        let mut name_counts: HashMap<&str, usize> = HashMap::new();
        for r in takes {
            *name_counts.entry(r.name.as_str()).or_default() += 1;
        }
        let chip_id = |prefix: &str, r: &RepoInfo, folder: Option<&str>| -> SharedString {
            if name_counts.get(r.name.as_str()).copied().unwrap_or(0) > 1 {
                let short = folder_name(&r.path);
                let place = folder.unwrap_or_default();
                SharedString::from(format!("{prefix}.{place}/{short}"))
            } else {
                SharedString::from(format!("{prefix}.{}", r.name))
            }
        };
        let near = |(i, r): &(usize, &RepoInfo)| *i < NEAR || self.picked.contains(&r.path);
        let (near, rest): (Vec<_>, Vec<_>) = takes.iter().enumerate().partition(near);
        let mut buttons: Vec<_> = near
            .into_iter()
            .map(|(_, r)| {
                let path = r.path.clone();
                let short = folder_name(&r.path).to_owned();
                let folder = folders.get(&r.path).cloned();
                let id = chip_id("today.repo", r, folder.as_deref());
                let picked = self.picked.contains(&path);
                button(id, short)
                    .icon(if picked { Icon::Check } else { Icon::Repo })
                    .toggles(picked)
                    .when_some(folder, |b, f| b.aside(f))
                    .tip(r.path.clone())
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(&path, cx)))
                    .into_any_element()
            })
            .collect();
        if !rest.is_empty() {
            let rest: Vec<_> = rest
                .into_iter()
                .map(|(_, r)| {
                    let folder = folders.get(&r.path).cloned();
                    let id = chip_id("today.more", r, folder.as_deref());
                    (id, folder_name(&r.path).to_owned(), folder, r.path.clone())
                })
                .collect();
            let this = self.me.clone();
            let more = button("today.repos.more", "…")
                .quiet()
                .tip("More repositories");
            buttons.push(
                menu_button(more, move |_| {
                    rest.iter().fold(menu(), |menu, (id, short, folder, path)| {
                        let (this, path) = (this.clone(), path.clone());
                        let entry = item(id.clone(), short.clone()).on_click(move |_, cx| {
                            this.update(cx, |this, cx| this.toggle(&path, cx)).ok();
                        });
                        let entry = match folder {
                            Some(f) => entry.place(f.clone()),
                            None => entry,
                        };
                        menu.item(entry)
                    })
                })
                .into_any_element(),
            );
        }
        buttons
    }

    fn machine_button(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        if remote::hosts(cx).is_empty() {
            return None;
        }
        let here = remote::machine_name(&self.scope.machine, cx).to_owned();
        let at = self.scope.machine.clone();
        let this = self.me.clone();
        let face = button("today.machine", here).quiet().icon(Icon::Machine);
        Some(menu_button(face, move |cx| {
            let field = this.clone();
            let local = item("today.machine.local", util::LOCAL_NAME)
                .checked(at == kernel::calls::Machine::Local)
                .on_click(move |_, cx| {
                    let to = Workspace::home(cx);
                    _ = field.update(cx, |field, cx| field.leave(&to, cx));
                    remote::switch_to_local(cx);
                });
            let hosts = remote::hosts(cx).into_iter();
            hosts.fold(menu().item(local), |menu, host| {
                let id = SharedString::from(format!("today.machine.{}", host.id));
                let to = host.remote.clone();
                let field = this.clone();
                let item = item(id, host.name.clone()).checked(at == host.scope.machine);
                menu.item(item.on_click(move |_, cx| {
                    let scope = to.read(cx).scope().id().clone();
                    _ = field.update(cx, |field, cx| field.leave(&scope, cx));
                    remote::switch_to_host(to.clone(), cx);
                }))
            })
        }))
    }

    fn issue_button(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let trackers = self.trackers.read(cx);
        match &trackers.value {
            Some(all) if !all.is_empty() => {}
            None if trackers.loading() && kernel::jira::has_sources(cx, &self.scope) => {}
            _ => return None,
        }
        let found = self.issues.as_ref().map(|f| f.read(cx));
        let busy = found.is_none_or(|f| f.value.is_none() && f.loading());
        let issues: Vec<Issue> = found
            .and_then(|f| f.value.as_ref())
            .map_or_else(Vec::new, |page| page.issues.clone());
        let this = self.me.clone();
        let face = button("today.issue", "From an issue").quiet().busy(busy);
        Some(menu_button(face, move |_| {
            let mut out = menu();
            for issue in &issues {
                let id = SharedString::from(format!("today.issue.{}", issue.key));
                let (this, issue) = (this.clone(), issue.clone());
                let words = format!("{} {}", issue.key, issue.summary);
                out = out.item(item(id, words).on_click(move |window, cx| {
                    pages::new_work(jira::new_work(&issue), window, cx);
                    this.update(cx, |_, cx| cx.notify()).ok();
                }));
            }
            let out = if issues.is_empty() { out } else { out.line() };
            out.item(
                item("today.issue.all", "All issues").on_click(|window, cx| {
                    pages::open(pages::ISSUES, window, cx);
                }),
            )
        }))
    }

    /// The chat's own choice of who answers, for what is not started yet.
    fn agent_buttons(&self, cx: &App) -> Vec<Pick> {
        let Some(chosen) = self.who(cx) else {
            return vec![];
        };
        let limits = self.quota.read(cx).value.as_ref();
        let limits = limits.map_or_else(Vec::new, |all| all.current(chosen.provider.id).to_vec());
        let me = self.me.clone();
        let on_pick: OnPick = Rc::new(move |picked, window, cx| {
            me.update(cx, |this, cx| this.pick(picked, window, cx)).ok();
        });
        let who = Who::listed(
            "today",
            &self.scope,
            chosen,
            &self.preset(cx),
            limits,
            on_pick,
        );
        let mut buttons = vec![who.model_button(cx)];
        buttons.extend(who.effort_button());
        buttons
    }

    fn pick(&mut self, picked: Picked, window: &mut Window, cx: &mut Context<Self>) {
        self.chosen = match picked {
            Picked::Agent(provider) => Some(Chosen::usual(provider, None, &self.preset(cx))),
            Picked::Model(model) => {
                let preset = self.preset(cx);
                (self.who(cx)).map(|who| Chosen::usual(who.provider, Some(model), &preset))
            }
            Picked::Effort(effort) => self.who(cx).map(|who| Chosen {
                effort: Some(effort),
                ..who
            }),
        };
        self.keep_picks(cx);
        self.focus(window, cx);
        cx.notify();
    }

    /// What to do where no agent can work.
    fn agent_help(&self, cx: &App) -> AnyElement {
        let (words, acts) = first::turned_off(self.agents.read(cx), &self.scope, cx)
            .unwrap_or_else(|| {
                let set_up = button("today.setUpAgent", "Set up an agent")
                    .on_click(|_, _, cx| settings::open(cx, "agents"));
                (NO_AGENT.into(), vec![set_up])
            });
        row()
            .gap(space::SM)
            .child(said("today.noAgent", words, Tone::Dim))
            .children(acts)
            .into_any_element()
    }
}

impl Render for Field {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let takes = takes(&self.scope, cx);
        let none = takes.is_empty() && Workspace::get(cx).loaded();
        let starting = self.starting || self.asked;
        let off = none || starting;
        let bare = self.bare(cx);
        self.text.update(cx, |text, cx| {
            let words = if none { NONE } else { ASK };
            if text.presentation().placeholder().as_ref() != words {
                text.set_placeholder(words, window, cx);
            }
            if text.is_editable() == off {
                text.set_disabled(off, cx);
            }
        });
        // Out to the field's own edges, past the room the composer leaves over it.
        let place = row().gap(space::XS).flex_wrap().mx(-space::SM);
        let place = match none {
            true => place.child(
                button("today.addRepo", "Add a repository")
                    .main()
                    .icon(Icon::Plus)
                    .on_click(|_, window, cx| {
                        first::come_back(pages::TODAY, window, cx);
                        repos::open_add(window, cx);
                    }),
            ),
            false => place.children(self.repo_buttons(&takes, cx)),
        };
        let wrong = self
            .wrong(cx)
            .map(|(why, trust)| (why.to_owned(), trust.map(str::to_owned)));
        let place = place
            .when(!none, |d| d.child(self.branch_line(starting, cx)))
            .children(self.machine_button(cx))
            .child(div().flex_1())
            .children(self.issue_button(cx));
        let notice = wrong.as_ref().map(|(why, trust)| {
            let trust = trust.clone().map(|repo| {
                button("today.trust", "Trust…")
                    .disabled(starting)
                    .on_click(move |_, window, cx| settings::show_sharing(&repo, window, cx))
            });
            row()
                .gap(space::SM)
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(said("today.wrong", why.clone(), Tone::Bad)),
                )
                .children(trust)
        });
        let unused = (!none && wrong.is_none() && self.branch_unused()).then(|| {
            said(
                "today.branch.unused",
                "The branch is used when a repository is picked",
                Tone::Dim,
            )
        });
        let place = column()
            .gap(space::XS)
            .child(place)
            .children(notice)
            .children(unused);
        let why = match bare {
            true => Some("It starts once an agent is set up".into()),
            false => wrong.map(|(why, _)| why),
        };
        let who = match bare {
            true => self.agent_help(cx),
            false => row()
                .gap_0()
                .children(self.agent_buttons(cx))
                .into_any_element(),
        };
        let this = self.me.clone();
        composer("today.field", &self.text, |_| {
            gpui_kit::Empty.into_any_element()
        })
        .buttons("today.start", "today.stop")
        .says(if starting { "Starting" } else { "Start" })
        // A press on Starting gives the words back while they wait for the machine.
        .disabled(none || self.starting || why.is_some())
        .when_some(why, |c, why| c.tip(why))
        .over(place)
        .trail(who)
        .on_sent(move |_, window, cx| {
            _ = this.update(cx, |this, cx| match this.asked {
                true => this.let_go(cx),
                false => this.start(window, cx),
            });
        })
    }
}
