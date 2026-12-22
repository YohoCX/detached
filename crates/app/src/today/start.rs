//! The field for new work: what to do, in which repositories, on which machine, by which model.

use detached_core::backend::{Model, model_label, random};
use detached_core::chat_settings::Preset;
use detached_core::sessions::Beginning;
use detached_core::tracker::{Issue, SearchPage, TrackerInfo};
use detached_core::types::RepoInfo;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString,
    Styled, Subscription, WeakEntity, Window, div,
};
use kernel::calls::{ScopeId, Start};
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::ui_state;
use kernel::workspace::Workspace;
use kit::basis::{Icon, row};
use kit::controls::{AreaState, FieldEvent, Menu, button, item, menu, menu_button};
use kit::patterns::{agent, composer};
use kit::tokens::space;

use crate::pages::{self, NewWork, Work};
use crate::{chat, jira, remote, repos, waiting};

const ASK: &str = "What should we work on?";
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
    starting: bool,
    issues: Issues,
    _watch: [Subscription; 4],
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
        let watch = [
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
        cx.notify();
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
        let usual = kernel::chat::default_provider_in(&self.scope, cx)?;
        let (provider, model) = match &self.model {
            Some((provider, model)) => (*provider, Some(model.clone())),
            None => (
                usual.id,
                preset.providers.get(usual.id).and_then(|c| c.model.clone()),
            ),
        };
        let label = match model.as_deref() {
            None | Some("default") => usual_model(kernel::chat::provider(provider).name),
            Some(model) => model_label(model, preset.models(provider)),
        };
        Some((provider, model, label))
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.text.read(cx).value().trim().to_owned();
        if text.is_empty()
            || self.starting
            || takes(&self.scope, cx).is_empty()
            || !kernel::chat::can_start(cx)
        {
            return;
        }
        let Some((provider, model, _)) = self.agent(cx) else {
            return;
        };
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
            receipt: random(),
            prompt: text.into(),
        };
        self.starting = true;
        cx.notify();
        let scope = Workspace::get(cx).scope().clone();
        let begun = chat::begin(scope, start, cx);
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let begun = begun.await;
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
        let near = |(i, r): &(usize, &RepoInfo)| *i < NEAR || self.picked.contains(&r.path);
        let (near, rest): (Vec<_>, Vec<_>) = takes.iter().enumerate().partition(near);
        let mut buttons: Vec<_> = near
            .into_iter()
            .map(|(_, r)| {
                let path = r.path.clone();
                button(
                    SharedString::from(format!("today.repo.{}", r.name)),
                    r.name.clone(),
                )
                .quiet()
                .icon(Icon::Repo)
                .picked(self.picked.contains(&path))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(&path, cx)))
                .into_any_element()
            })
            .collect();
        if !rest.is_empty() {
            let rest: Vec<_> = rest.into_iter().map(|(_, r)| r.clone()).collect();
            let this = self.me.clone();
            let more = button("today.repos.more", "…")
                .quiet()
                .tip("More repositories");
            buttons.push(
                menu_button(more, move |_| {
                    rest.iter().fold(menu(), |menu, r| {
                        let (this, path) = (this.clone(), r.path.clone());
                        let id = SharedString::from(format!("today.more.{}", r.name));
                        menu.item(item(id, r.name.clone()).on_click(move |_, cx| {
                            this.update(cx, |this, cx| this.toggle(&path, cx)).ok();
                        }))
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
        let (_, _, label) = self.agent(cx)?;
        let me = self.me.clone();
        Some(agent("today.agent", label, "").menu(move |cx| {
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
        for p in kernel::chat::providers(cx) {
            let models = preset.models(p.id);
            items = items.group(p.name);
            let usual = Model::find(models, "default").is_none();
            let choices = usual
                .then(|| ("default".to_owned(), usual_model(p.name)))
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

fn usual_model(agent: &str) -> String {
    format!("{agent}'s usual model")
}

impl Render for Field {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let takes = takes(&self.scope, cx);
        let none = takes.is_empty() && Workspace::get(cx).loaded();
        let off = takes.is_empty() || self.starting;
        self.text.update(cx, |text, cx| {
            let words = if none { NONE } else { ASK };
            if text.presentation().placeholder().as_ref() != words {
                text.set_placeholder(words, window, cx);
            }
            if text.is_editable() == off {
                text.set_disabled(off, cx);
            }
        });
        let place = row().gap(space::XS).flex_wrap();
        let place = match none {
            true => place.child(
                button("today.addRepo", "Add a repository")
                    .main()
                    .icon(Icon::Plus)
                    .on_click(|_, window, cx| repos::add_folder(window, cx)),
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
        let this = self.me.clone();
        composer("today.field", &self.text, |_| {
            gpui_kit::Empty.into_any_element()
        })
        .buttons("today.start", "today.stop")
        .says(if self.starting { "Starting" } else { "Start" })
        .disabled(off)
        .over(place)
        .trail(div().children(self.agent_button(cx)))
        .on_sent(move |_, window, cx| {
            this.update(cx, |this, cx| this.start(window, cx)).ok();
        })
    }
}
