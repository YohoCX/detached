//! The field for new work: what to do, in which repositories, on which machine, by which model.

use std::collections::HashMap;

use detached_core::adapters::Provider;
use detached_core::backend::Model;
use detached_core::chat_settings::Preset;
use detached_core::sessions::Beginning;
use detached_core::tracker::{Issue, SearchPage, TrackerInfo};
use detached_core::types::RepoInfo;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString,
    Styled, Subscription, WeakEntity, Window, div, prelude::*,
};
use kernel::agents::{Agents, Edit};
use kernel::calls::{ScopeId, Start};
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::ui_state;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, row};
use kit::controls::{AreaState, FieldEvent, Menu, button, item, menu, menu_button};
use kit::patterns::{agent, composer, said};
use kit::tokens::space;

use super::first;
use crate::pages::{self, NewWork, Work};
use crate::util::{folder_name, repo_folders};
use crate::{chat, jira, remote, repos, settings, waiting};

const ASK: &str = "What should we work on?";
const NO_AGENT: &str = "No agent here yet";
const NONE: &str = "Add a repository to start working";
/// Repositories that stand beside the field; the rest is behind a menu.
const NEAR: usize = 5;

pub(super) struct Field {
    me: WeakEntity<Self>,
    text: Entity<AreaState>,
    scope: ScopeId,
    picked: Vec<String>,
    branch: Option<String>,
    /// The agent and its model, when they are not the usual ones.
    model: Option<(&'static str, String)>,
    agents: Entity<Agents>,
    /// The agents of this machine were asked for.
    looked: bool,
    /// Start was pressed before they were known.
    asked: bool,
    starting: bool,
    issues: Issues,
    _watch: [Subscription; 6],
}

#[derive(Default)]
struct Issues {
    sources: Option<Interest<Vec<TrackerInfo>>>,
    found: Option<Interest<SearchPage>>,
}

fn key(name: &str, scope: &ScopeId) -> String {
    scope.ui_key(&format!("today.{name}"), &[])
}

/// The repositories a mission can take, the last used first.
fn takes(scope: &ScopeId, cx: &App) -> Vec<RepoInfo> {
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
        let draft: String = ui_state::get(&key("draft", &scope), cx).unwrap_or_default();
        let text = cx.new(|cx| {
            let mut text = AreaState::new(window, cx)
                .auto_grow(2, 10)
                .submit_on_enter(true);
            text.set_value(draft, window, cx);
            text
        });
        let agents = Agents::in_scope(cx, &scope);
        let watch = [
            cx.observe_in(&agents, window, |this, _, window, cx| {
                if this.asked && this.here(cx).is_some() {
                    this.asked = false;
                    this.start(window, cx);
                }
                cx.notify();
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                // One may have been installed in a terminal meanwhile.
                if window.is_window_active() && this.bare(cx) {
                    this.look(cx);
                }
            }),
            cx.observe(&Workspace::global(cx), |this: &mut Self, _, cx| {
                this.follow(cx)
            }),
            cx.observe(&Settings::global(cx), |this, _, cx| {
                this.load_issues(cx);
                cx.notify();
            }),
            cx.observe_global_in::<NewWork>(window, |this, window, cx| this.take(window, cx)),
            cx.subscribe_in(&text, window, |this, text, event, window, cx| match event {
                FieldEvent::Change => {
                    let draft = text.read(cx).value();
                    ui_state::set(&key("draft", &this.scope), draft.as_ref(), cx);
                    cx.notify();
                }
                FieldEvent::PressEnter { shift: false, .. } => this.start(window, cx),
                _ => {}
            }),
        ];
        let mut field = Self {
            me: cx.weak_entity(),
            text,
            scope,
            picked: vec![],
            branch: None,
            model: None,
            agents,
            looked: false,
            asked: false,
            starting: false,
            issues: Issues::default(),
            _watch: watch,
        };
        field.follow(cx);
        field.load_issues(cx);
        field.take(window, cx);
        field
    }

    pub(super) fn focus(&self, window: &mut Window, cx: &mut App) {
        self.text.update(cx, |text, cx| text.focus(window, cx));
    }

    /// Drops picks that are gone; the only repository is picked by itself.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let takes = takes(&self.scope, cx);
        self.picked.retain(|p| takes.iter().any(|r| r.path == *p));
        if let [only] = &takes[..] {
            self.picked = vec![only.path.clone()];
        }
        if !self.looked && Workspace::get(cx).scope().is_connected() {
            self.looked = true;
            if self.here(cx).is_none_or(|here| here.is_empty()) {
                self.look(cx);
            }
        }
        cx.notify();
    }

    /// Asks the machine which agents it has.
    fn look(&self, cx: &mut Context<Self>) {
        let found = Workspace::get(cx).scope().edit_agents(cx, Edit::Scan);
        kernel::spawn_entity(cx, async move |this, cx| {
            if let Err(e) = found.await {
                _ = this.update(cx, |this, cx| {
                    this.asked = false;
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
            self.text
                .update(cx, |field, cx| field.set_value(text, window, cx));
        }
        if !repos.is_empty() {
            self.picked = repos;
        }
        if branch.is_some() {
            self.branch = branch;
        }
        self.follow(cx);
        self.focus(window, cx);
    }

    fn load_issues(&mut self, cx: &mut Context<Self>) {
        if !kernel::jira::has_sources(cx, &self.scope) {
            self.issues = Issues::default();
            return;
        }
        if self.issues.sources.is_none() {
            let scope = Workspace::get(cx).scope().clone();
            let sources = kernel::jira::sources(cx, scope);
            let sources =
                Interest::observe_view(sources, false, |this, cx| this.find_issues(cx), cx);
            self.issues.sources = Some(sources);
            self.find_issues(cx);
        }
    }

    fn find_issues(&mut self, cx: &mut Context<Self>) {
        let sources = self.issues.sources.as_ref();
        let first = sources
            .and_then(|s| s.read(cx).value.as_ref())
            .and_then(|s| s.first())
            .map(|s| s.source.clone());
        self.issues.found = first.map(|source| {
            let scope = Workspace::get(cx).scope().clone();
            let query = source.default_query().to_owned();
            let found = kernel::jira::search(cx, scope, Some(source), query, None);
            Interest::shared_view(found, cx)
        });
    }

    fn toggle(&mut self, repo: &str, cx: &mut Context<Self>) {
        match self.picked.iter().position(|p| p == repo) {
            Some(at) => _ = self.picked.remove(at),
            None => self.picked.push(repo.to_owned()),
        }
        cx.notify();
    }

    /// The agent and the model it would start with.
    fn agent(&self, cx: &App) -> Option<(&'static str, Option<String>, String)> {
        let settings = Settings::in_scope(cx, &self.scope)?;
        let preset = Preset::read(settings);
        let here = self.here(cx);
        let is_here = |id: &str| here.as_ref().is_none_or(|h| h.iter().any(|p| p.id == id));
        let usual = kernel::chat::default_provider_in(&self.scope, cx)
            .filter(|p| is_here(p.id))
            .or_else(|| here.as_ref()?.first().copied())?;
        let (provider, model) = match &self.model {
            Some((provider, model)) if is_here(provider) => (*provider, Some(model.clone())),
            _ => (
                usual.id,
                preset.providers.get(usual.id).and_then(|c| c.model.clone()),
            ),
        };
        let label = chat::model_name(model.as_deref(), preset.models(provider));
        Some((provider, model, label))
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.text.read(cx).value().trim().to_owned();
        if text.is_empty()
            || self.starting
            || self.asked
            || takes(&self.scope, cx).is_empty()
            || !kernel::chat::can_start(cx)
        {
            return;
        }
        let Some((provider, model, _)) = self.agent(cx) else {
            return;
        };
        if self.here(cx).is_none() {
            self.asked = true;
            return cx.notify();
        }
        let mut recent: Vec<_> = takes(&self.scope, cx).into_iter().map(|r| r.path).collect();
        recent.sort_by_key(|p| !self.picked.contains(p));
        ui_state::set(&key("repos", &self.scope), recent, cx);
        let start = Start {
            begin: Beginning {
                repos: self.picked.clone(),
                branch: self.branch.clone(),
                name: text.clone(),
            },
            provider: provider.into(),
            model,
            effort: None,
            prompt: text.clone().into(),
        };
        self.starting = true;
        cx.notify();
        let draft = key("draft", &self.scope);
        let scope = Workspace::get(cx).scope().clone();
        let begun = chat::begin(scope, start, cx);
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let begun = begun.await;
            // The page may be closed by now.
            cx.update(|_, cx| {
                if begun && ui_state::get(&draft, cx).is_some_and(|d: String| d.trim() == text) {
                    ui_state::remove(&draft, cx);
                }
            })
            .ok();
            this.update_in(cx, |this, window, cx| {
                this.starting = false;
                if begun {
                    this.branch = None;
                    this.picked.clear();
                    this.text
                        .update(cx, |text, cx| text.set_value("", window, cx));
                    this.follow(cx);
                }
                cx.notify();
            })
            .ok();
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
        let here = waiting::machine_label(&self.scope.machine, cx);
        let at = self.scope.machine.clone();
        let face = button("today.machine", here).quiet().icon(Icon::Machine);
        Some(menu_button(face, move |cx| {
            let local = item("today.machine.local", waiting::LOCAL_FILTER)
                .checked(at == kernel::calls::Machine::Local)
                .on_click(|_, cx| remote::switch_to_local(cx));
            let hosts = remote::hosts(cx).into_iter();
            hosts.fold(menu().item(local), |menu, host| {
                let id = SharedString::from(format!("today.machine.{}", host.id));
                let to = host.remote.clone();
                menu.item(
                    item(id, host.name.clone())
                        .checked(at == host.scope.machine)
                        .on_click(move |_, cx| remote::switch_to_host(to.clone(), cx)),
                )
            })
        }))
    }

    fn issue_button(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        self.issues.sources.as_ref()?;
        let found = self.issues.found.as_ref().map(|f| f.read(cx));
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

    fn agent_button(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let (provider, _, label) = self.agent(cx)?;
        let me = self.me.clone();
        let tip = kernel::chat::provider(provider).name;
        Some(agent("today.agent", label, "").tip(tip).menu(move |cx| {
            let field = me.upgrade();
            field.map_or_else(Menu::default, |field| field.read(cx).models(cx))
        }))
    }

    fn models(&self, cx: &App) -> Menu {
        let (Some((provider, model, _)), Some(settings)) =
            (self.agent(cx), Settings::in_scope(cx, &self.scope))
        else {
            return Menu::default();
        };
        let preset = Preset::read(settings);
        let mut items = menu();
        let here = self.here(cx);
        for p in here.unwrap_or_else(|| kernel::chat::providers(cx)) {
            let models = preset.models(p.id);
            items = items.group(p.name);
            let usual = Model::find(models, "default").is_none();
            let choices = usual
                .then(|| ("default".to_owned(), chat::model_name(None, models)))
                .into_iter()
                .chain(models.iter().map(|m| (m.value.clone(), m.label.clone())));
            for (value, label) in choices {
                let id = SharedString::from(format!("today.model.{}.{value}", p.id));
                let on = p.id == provider && value == model.as_deref().unwrap_or("default");
                let me = self.me.clone();
                items = items.item(item(id, label).checked(on).on_click(move |window, cx| {
                    me.update(cx, |this, cx| {
                        this.model = Some((p.id, value.clone()));
                        this.focus(window, cx);
                        cx.notify();
                    })
                    .ok();
                }));
            }
        }
        items
    }
}

impl Render for Field {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let takes = takes(&self.scope, cx);
        let none = takes.is_empty() && Workspace::get(cx).loaded();
        let starting = self.starting || self.asked;
        let off = takes.is_empty() || starting;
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
        let branch = self.branch.clone().map(|branch| {
            button("today.branch", branch)
                .quiet()
                .icon(Icon::Branch)
                .tip("Start with a branch of its own instead")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.branch = None;
                    cx.notify();
                }))
        });
        let place = place
            .children(branch)
            .children(self.machine_button(cx))
            .child(div().flex_1())
            .children(self.issue_button(cx));
        let who = match bare {
            true => row()
                .gap(space::SM)
                .child(said("today.noAgent", NO_AGENT, Tone::Dim))
                .child(
                    button("today.setUpAgent", "Set up an agent")
                        .on_click(|_, _, cx| settings::open(cx, "agents")),
                )
                .into_any_element(),
            false => div().children(self.agent_button(cx)).into_any_element(),
        };
        let this = self.me.clone();
        composer("today.field", &self.text, |_| {
            gpui_kit::Empty.into_any_element()
        })
        .buttons("today.start", "today.stop")
        .says(if starting { "Starting" } else { "Start" })
        .disabled(off || bare)
        .when(bare, |c| c.tip("It starts once an agent is set up"))
        .over(place)
        .trail(who)
        .on_sent(move |_, window, cx| {
            this.update(cx, |this, cx| this.start(window, cx)).ok();
        })
    }
}
