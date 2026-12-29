//! Environments: the variable names of each, and a form that sets their values. Values go
//! to the env store and never come back to the page.

use detached_core::plugins::host::SecretHost;
use detached_core::secrets::{self, Level, Place, Profiles};
use detached_core::settings::repo_defaults::ExceptionEdit;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, ElementId, Entity, IntoElement, ParentElement,
    Render, SharedString, Styled, Subscription, Task, Window, div, prelude::FluentBuilder,
};
use kernel::calls::{Scope as Route, ScopeId, SettingsEdit};
use kernel::secrets::EnvEdit;
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{column, row, small};
use kit::controls::{Button, FieldState, button, field, segmented, toggle};
use kit::patterns::{Empty, Setting, banner, empty, said, setting, settings, settings_page};
use kit::tokens::{space, width};

use crate::window::confirm;

pub fn page(_: &mut Window, cx: &mut App) -> AnyView {
    page_in(Level::Everywhere, None, String::new(), None, cx)
}

pub(super) fn workspace_default_page(route: Route, cx: &mut App) -> AnyView {
    page_in(Level::Workspace, None, "ws.".into(), Some(route), cx)
}

pub(super) fn repo_exception_page(
    route: Route,
    repo: String,
    index: usize,
    cx: &mut App,
) -> AnyView {
    let prefix = format!("ex.{index}.");
    page_in(Level::Repository, Some(repo), prefix, Some(route), cx)
}

/// The environments `edit` deletes with their values, those that `repo` alone has.
fn cleared(route: &Route, repo: &str, edit: &ExceptionEdit, cx: &App) -> Option<String> {
    use ExceptionEdit::{EnvironmentsDefault, EnvironmentsOff, ResetAll};
    let settings = Settings::in_scope(cx, route.id())?;
    let own = Place::Repository(route.id().workspace.clone(), repo.into()).names(settings);
    let clears = matches!(edit, EnvironmentsOff | EnvironmentsDefault | ResetAll);
    (clears && !own.is_empty()).then(|| own.into_keys().collect::<Vec<_>>().join(", "))
}

/// `button` makes the `edit` of `repo`, and `with` goes with it; it asks first when values are deleted.
pub(super) fn asks_first(
    button: Button,
    (route, repo): (Route, String),
    edit: ExceptionEdit,
    with: impl Fn(&mut App) + Clone + 'static,
) -> Button {
    let (to, of, does) = (route.clone(), repo.clone(), edit.clone());
    let act = move |_: &mut Window, cx: &mut App| {
        let edit = SettingsEdit::RepoException {
            workspace: to.id().workspace.clone(),
            repo: of.clone(),
            edit: does.clone(),
        };
        crate::util::notice_failure(to.edit_settings(cx, edit), cx);
        with(cx);
    };
    button.on_click(move |_, window, cx| {
        let Some(names) = cleared(&route, &repo, &edit, cx) else {
            return act(window, cx);
        };
        let says = format!("The values of {names} are deleted for good.");
        let go = ("Remove its environments", act.clone());
        let name = Workspace::get(cx).name_of_in(route.id(), &repo);
        let title = format!("Remove the environments of {name}?");
        confirm("env.clear", title, says, go).show(window, cx);
    })
}

/// A page of one `level` where `fixed` says of what.
fn page_in(
    level: Level,
    repo: Option<String>,
    prefix: String,
    fixed: Option<Route>,
    cx: &mut App,
) -> AnyView {
    cx.new(|cx| {
        let route = (fixed.clone()).unwrap_or_else(|| Workspace::get(cx).scope().clone());
        let _workspace = match fixed.is_some() {
            true => Workspace::observe(cx, |this: &mut Page, cx| this.follow(cx)),
            false => super::observe_repo(cx, |this: &mut Page, cx| this.follow(cx)),
        };
        let mut page = Page {
            fixed: fixed.is_some(),
            prefix,
            observed: None,
            target: (route.id().clone(), repo),
            route,
            pending: None,
            level,
            form: None,
            hosts: vec![],
            _hosts: None,
            busy: false,
            error: None,
            seen: true,
            _workspace,
            _settings: cx.observe(&Settings::global(cx), |this: &mut Page, _, cx| {
                if this.seen {
                    this.load_hosts(cx);
                    cx.notify();
                }
            }),
        };
        page.follow(cx);
        if page._hosts.is_none() {
            page.load_hosts(cx);
        }
        page
    })
    .into()
}

struct Form {
    /// The profile it sets; None names a new one.
    profile: Option<String>,
    name: Entity<FieldState>,
    vars: Vec<(Entity<FieldState>, Entity<FieldState>)>,
    original: Vec<String>,
}

struct Destination {
    route: Route,
    repo: Option<String>,
    level: Level,
}

pub(super) struct Page {
    /// It stands among the settings of a workspace or a repository.
    fixed: bool,
    prefix: String,
    observed: Option<(ScopeId, Option<String>)>,
    route: Route,
    pending: Option<Destination>,
    target: (ScopeId, Option<String>),
    level: Level,
    form: Option<Form>,
    hosts: Vec<SecretHost>,
    _hosts: Option<Task<()>>,
    busy: bool,
    error: Option<String>,
    seen: bool,
    _workspace: Subscription,
    _settings: Subscription,
}

impl Page {
    pub(super) fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        if self.seen == seen {
            return;
        }
        self.seen = seen;
        if seen {
            self.load_hosts(cx);
            cx.notify();
        } else {
            self._hosts = None;
        }
    }

    fn id(&self, name: &str) -> SharedString {
        super::prefixed(&self.prefix, name)
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        if self.fixed {
            let route = Workspace::get(cx).scope().clone();
            if route.id() != &self.target.0 {
                self.target.0 = route.id().clone();
                self.route = route;
                self.load_hosts(cx);
            }
            cx.notify();
            return;
        }
        let route = Workspace::get(cx).scope().clone();
        let repo = super::target_repo(cx).map(|repo| super::project_of(repo, cx));
        let target = (route.id().clone(), repo.clone());
        if self.observed.as_ref() != Some(&target) {
            self.observed = Some(target.clone());
            if self.target != target {
                let level = Level::Everywhere;
                self.navigate(Destination { route, repo, level }, cx);
            }
        }
        cx.notify();
    }

    fn load_hosts(&mut self, cx: &mut Context<Self>) {
        if !self.seen {
            return;
        }
        let target = (self.target.clone(), self.level);
        let repo = (self.level == Level::Repository)
            .then(|| self.target.1.clone())
            .flatten();
        let done = self.route.secret_hosts(cx, repo);
        self._hosts = Some(kernel::spawn_entity(cx, async move |this, cx| {
            if let Ok(hosts) = done.await {
                _ = this.update(cx, |this, cx| {
                    if (this.target.clone(), this.level) == target {
                        this.hosts = hosts;
                        cx.notify();
                    }
                });
            }
        }));
    }

    fn place(&self) -> Place {
        let ws = self.target.0.workspace.clone();
        match (self.level, self.target.1.clone()) {
            (Level::Repository, Some(repo)) => Place::Repository(ws, repo),
            (Level::Workspace, _) => Place::Workspace(ws),
            _ => Place::Everywhere,
        }
    }

    fn level_label(&self) -> &'static str {
        match self.level {
            Level::Workspace => "in this workspace",
            Level::Repository => "in this repository",
            _ => "everywhere",
        }
    }

    fn dirty(&self, cx: &App) -> bool {
        self.form.as_ref().is_some_and(|f| {
            !f.name.read(cx).value().trim().is_empty()
                || f.vars
                    .iter()
                    .any(|(_, value)| !value.read(cx).value().is_empty())
                || !f
                    .vars
                    .iter()
                    .map(|(name, _)| name.read(cx).value())
                    .filter(|name| !name.trim().is_empty())
                    .map(|name| name.trim().to_string())
                    .eq(f.original.iter().cloned())
        })
    }

    fn navigate(&mut self, to: Destination, cx: &mut Context<Self>) {
        if self.busy || self.dirty(cx) {
            self.pending = Some(to);
        } else {
            self.apply_destination(to, cx);
        }
        cx.notify();
    }

    fn apply_destination(&mut self, to: Destination, cx: &mut Context<Self>) {
        self.target = (to.route.id().clone(), to.repo);
        (self.route, self.level) = (to.route, to.level);
        (self.form, self.error, self.pending) = (None, None, None);
        self.hosts.clear();
        self.load_hosts(cx);
        cx.notify();
    }

    /// `Ok(None)` while reading, `Err` when unreadable, `Ok(Some)` once read.
    fn loaded(&self, cx: &App) -> Result<Option<Profiles>, String> {
        let entity = Settings::entity_in(cx, &self.target.0);
        let saved = entity
            .as_ref()
            .map(|e| e.read(cx))
            .filter(|s| s.revision().is_some());
        let Some(saved) = saved else {
            return super::away(&self.route).map_or(Ok(None), |why| Err(why.into()));
        };
        if let Some(why) = self.place().unreadable(saved) {
            return Err(why);
        }
        Ok(Some(self.place().names(saved)))
    }

    fn switch(&mut self, level: Level, cx: &mut Context<Self>) {
        let (route, repo) = (self.route.clone(), self.target.1.clone());
        self.navigate(Destination { route, repo, level }, cx);
    }

    fn edit(&mut self, profile: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let names = (profile.as_ref())
            .and_then(|p| self.loaded(cx).ok().flatten()?.remove(p))
            .unwrap_or_default();
        let mut form = Form {
            profile,
            name: cx.new(|cx| FieldState::new(window, cx).placeholder("dev")),
            vars: vec![],
            original: names.clone(),
        };
        for n in names {
            let name = cx.new(|cx| FieldState::new(window, cx).default_value(n));
            let value =
                cx.new(|cx| (FieldState::new(window, cx).masked(true)).placeholder("Unchanged"));
            form.vars.push((name, value));
        }
        self.form = Some(form);
        self.error = None;
        if self.form.as_ref().is_some_and(|f| f.vars.is_empty()) {
            self.add(window, cx);
        }
        cx.notify();
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = cx.new(|cx| FieldState::new(window, cx).placeholder("NAME"));
        let value = cx.new(|cx| {
            FieldState::new(window, cx)
                .masked(true)
                .placeholder("Value")
        });
        if let Some(f) = &mut self.form {
            f.vars.push((name, value));
        }
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(f) = &self.form else { return };
        let text = |i: &Entity<FieldState>| i.read(cx).value().to_string();
        let profile = f
            .profile
            .clone()
            .unwrap_or_else(|| text(&f.name).trim().into());
        let vars: Vec<_> = (f.vars.iter())
            .map(|(n, v)| (text(n).trim().to_string(), text(v)))
            .filter(|(n, v)| !n.is_empty() || !v.is_empty())
            .collect();
        let fault = match vars.iter().any(|(name, _)| name.is_empty()) {
            true => Some("A value has no name"),
            false => (vars.is_empty()).then_some("An environment needs a variable"),
        };
        if fault.is_some() {
            self.error = fault.map(Into::into);
            return cx.notify();
        }
        let was = f.profile.as_ref().map(|_| f.original.clone());
        let edit = EnvEdit::save(self.place(), profile, vars, was);
        self.run(self.route.clone(), edit, cx);
    }

    fn run(&mut self, route: Route, edit: EnvEdit, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let done = route.edit_env(cx, edit);
        let target = self.target.clone();
        self.busy = true;
        kernel::spawn_entity(cx, async move |this, cx| {
            let done = done.await;
            _ = this.update(cx, |this, cx| {
                this.busy = false;
                if this.target == target && done.is_ok() {
                    (this.form, this.error) = (None, None);
                    if let Some(destination) = this.pending.take() {
                        this.apply_destination(destination, cx);
                    } else {
                        this.load_hosts(cx);
                    }
                }
                cx.notify();
            });
            if let Err(e) = done {
                crate::tell(&this, cx, e.to_string(), |this, why, cx| {
                    if this.target != target {
                        return false;
                    }
                    this.error = Some(why.to_owned());
                    cx.notify();
                    crate::window::in_sight(cx.entity_id(), cx)
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn button(
        &self,
        id: impl Into<ElementId>,
        label: &'static str,
        f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> Button {
        button(id, label)
            .disabled(self.busy)
            .on_click(cx.listener(move |page, _, window, cx| f(page, window, cx)))
    }

    /// Takes the form away and goes where a switch waited to go.
    fn leave_form(&mut self, cx: &mut Context<Self>) {
        (self.form, self.error) = (None, None);
        if let Some(to) = self.pending.take() {
            self.apply_destination(to, cx);
        }
        cx.notify();
    }

    fn editor(&self, f: &Form, cx: &Context<Self>) -> impl IntoElement + use<> {
        let name = f.profile.is_none().then(|| {
            let name = field(self.id("env.name"), &f.name, "Name");
            setting(self.id("env.name.row"), "Name")
                .control(div().w(width::letters(40)).child(name))
        });
        let vars = f.vars.iter().enumerate().map(|(i, (name, value))| {
            let id = |what| self.id(&format!("env.var.{i}.{what}"));
            row()
                .w_full()
                .py(space::XS)
                .child(div().w_1_3().child(field(id("name"), name, "Variable")))
                .child(div().flex_1().child(field(id("value"), value, "Value")))
        });
        let away = super::away(&self.route);
        let acts = row()
            .w_full()
            .py(space::SM)
            .child(
                self.button(
                    self.id("env.add"),
                    "Add a variable",
                    |p, w, cx| p.add(w, cx),
                    cx,
                )
                .grey(away),
            )
            .child(div().flex_1())
            .child(
                self.button(
                    self.id("env.cancel"),
                    "Cancel",
                    |p, _, cx| p.leave_form(cx),
                    cx,
                )
                .quiet(),
            )
            .child(
                self.button(self.id("env.save"), "Save", |p, _, cx| p.save(cx), cx)
                    .main()
                    .grey(away),
            );
        let title = match &f.profile {
            Some(p) => format!("{p}, {}", self.level_label()),
            None => format!("New environment, {}", self.level_label()),
        };
        settings()
            .title(title)
            .when(f.profile.is_some(), |s| {
                s.about("An empty value keeps the one it has")
            })
            .children(name)
            .children(vars)
            .children((self.error.clone()).map(|e| said(self.id("env.error"), e, Tone::Bad)))
            .child(acts)
    }

    /// The places whose environments are used here, the nearest last.
    fn places(&self, cx: &App) -> Vec<Place> {
        let (id, repo) = &self.target;
        let repo = repo.as_deref().filter(|_| self.level == Level::Repository);
        let mut places = Settings::in_scope(cx, id)
            .map(|saved| secrets::places(saved, &id.workspace, repo))
            .unwrap_or_default();
        places.retain(|place| place.level() <= self.level);
        places
    }

    /// The farther places that set `name` too, the nearest first, with its variables there.
    fn farther(&self, name: &str, cx: &App) -> Vec<(&'static str, Vec<String>)> {
        let Some(saved) = Settings::in_scope(cx, &self.target.0) else {
            return vec![];
        };
        let farther = self.places(cx).into_iter().rev();
        let farther = farther.filter(|p| p.level() < self.level);
        let named = farther.filter_map(|p| {
            let from = match p.level() {
                Level::Everywhere => "everywhere",
                _ => "the workspace",
            };
            Some((from, p.names(saved).remove(name)?))
        });
        named.collect()
    }

    /// The `vars` set here, then those that come from farther.
    fn says(&self, name: &str, vars: &[String], cx: &App) -> String {
        let (mut says, mut known) = (kit::fmt::named(vars), vars.to_vec());
        for (from, mut more) in self.farther(name, cx) {
            more.retain(|var| !known.contains(var));
            if !more.is_empty() {
                says += &format!("; {} from {from}", kit::fmt::named(&more));
                known.extend(more);
            }
        }
        says
    }

    /// What stops being so when `name` goes.
    fn effect(&self, name: &str, cx: &App) -> String {
        if self.level == Level::Everywhere {
            return "Its variables and values go for good.".into();
        }
        match self.farther(name, cx).first() {
            Some((from, _)) => format!("Its values go for good. {name} of {from} is used then."),
            None => format!("Its values go for good. Nothing will be named {name} here."),
        }
    }

    fn secret_hosts(&self, name: &str, vars: &[String], cx: &Context<Self>) -> Vec<AnyElement> {
        let locked = super::away(&self.route)
            .or_else(|| self.form.is_some().then_some("Close the form first"));
        self.hosts
            .iter()
            .enumerate()
            .filter_map(|(i, host)| {
                let (env, var) = host.split_secret();
                if env != name || !vars.iter().any(|v| v == var) {
                    return None;
                }
                let title = format!("{var} · {}", host.display_origin());
                let about = match self.level {
                    Level::Repository => "Agents may send it here".into(),
                    _ => format!("Agents may send it here in {}", host.repo_name()),
                };
                let remove = host.clone();
                let row = setting(self.id(&format!("env.host.{name}.{i}")), title)
                    .about(about)
                    .control(
                        self.button(
                            self.id(&format!("env.host.remove.{name}.{i}")),
                            "Remove",
                            move |p, _, cx| {
                                p.run(
                                    p.route.clone(),
                                    EnvEdit::RemoveSecretHost(remove.clone()),
                                    cx,
                                );
                            },
                            cx,
                        )
                        .quiet()
                        .grey(locked),
                    );
                Some(row.into_any_element())
            })
            .collect()
    }

    fn profile(&self, name: &str, vars: &[String], cx: &Context<Self>) -> Setting {
        let id = |what| self.id(&format!("env.{what}.{name}"));
        let of = name.to_owned();
        let row = setting(id("profile"), name.to_owned());
        let locked = super::away(&self.route)
            .or_else(|| self.form.is_some().then_some("Close the form first"));
        let edit = of.clone();
        row.says(id("vars"), self.says(name, vars, cx))
            .tip(vars.join("\n"))
            .control(
                self.button(
                    id("edit"),
                    "Edit",
                    move |p, w, cx| p.edit(Some(edit.clone()), w, cx),
                    cx,
                )
                .quiet()
                .grey(locked),
            )
            .control(
                self.button(
                    id("remove"),
                    "Remove",
                    move |p, window, cx| {
                        // The page may go to another repository while the sheet asks.
                        let (this, route) = (cx.weak_entity(), p.route.clone());
                        let edit = EnvEdit::remove(p.place(), of.clone());
                        let (title, says) = (format!("Remove {of}?"), p.effect(&of, cx));
                        let go = move |_: &mut Window, cx: &mut App| {
                            _ = this.update(cx, |p, cx| p.run(route.clone(), edit.clone(), cx));
                        };
                        confirm("env.sure", title, says, ("Remove", go)).show(window, cx);
                    },
                    cx,
                )
                .quiet()
                .grey(locked),
            )
    }

    /// Asks what becomes of the form before another place is shown.
    fn switching(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        self.pending.as_ref()?;
        let name = (self.form.as_ref()).and_then(|f| f.profile.as_deref());
        let text = format!(
            "{} has changes that are not saved",
            name.unwrap_or("The new environment")
        );
        let stay = |p: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
            p.pending = None;
            cx.notify();
        };
        Some(
            banner("env.switching", text)
                .tone(Tone::Waits)
                .button(self.button("env.stay", "Keep editing", stay, cx))
                .button(self.button("env.discard", "Drop them", |p, _, cx| p.leave_form(cx), cx))
                .button(
                    self.button("env.saveBeforeSwitch", "Save", |p, _, cx| p.save(cx), cx)
                        .main()
                        .grey(super::away(&self.route)),
                ),
        )
    }

    /// The form is still about what was shown before.
    fn behind(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.fixed {
            return None;
        }
        let behind = (self.observed.as_ref()).is_some_and(|now| *now != self.target);
        (behind && self.pending.is_none()).then(|| {
            let follow = |p: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                p.observed = None;
                p.follow(cx);
            };
            banner("env.behind", "This is still about the repository before").button(self.button(
                "env.follow",
                "Show this one",
                follow,
                cx,
            ))
        })
    }

    fn levels(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        const LEVELS: [Level; 3] = [Level::Everywhere, Level::Workspace, Level::Repository];
        if self.fixed || self.target.0.workspace.is_empty() {
            return None;
        }
        let (repo, names) = (
            self.target.1.as_deref(),
            ["Everywhere", "This workspace", "This repository"],
        );
        let about = match (self.level, repo) {
            (Level::Workspace, _) => "The repositories of this workspace have them".into(),
            (Level::Repository, Some(repo)) => crate::util::shorten_home(repo),
            _ => "Every repository has them".into(),
        };
        let shown = names.into_iter().take(2 + usize::from(repo.is_some()));
        let pick = segmented("env.scope", "Applies to", shown)
            .picked(LEVELS.iter().position(|l| *l == self.level).unwrap_or(0))
            .disabled(self.busy || self.pending.is_some())
            .on_pick(cx.processor(|p, n: usize, _, cx| p.switch(LEVELS[n], cx)));
        Some(
            setting("env.scope.row", "Applies to")
                .about(about)
                .control(pick),
        )
    }

    fn agents(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let saved = Settings::in_scope(cx, &self.target.0).filter(|_| !self.fixed)?;
        let set = toggle("env.agents", "Agents set environments")
            .on(secrets::open_to_agents(saved))
            .disabled(super::away(&self.route).is_some())
            .on_change(cx.processor(|page, on, _, cx| {
                super::save(&page.route, SettingsEdit::AgentEnvironments(on), cx);
            }));
        Some(
            setting("env.agents.row", "Agents set environments")
                .about("They make them, set values and give them to processes, and never read one")
                .control(set),
        )
    }

    /// Turns off, for this repository, what its workspace shares.
    fn off(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let (id, repo) = (&self.target.0, self.target.1.clone()?);
        let saved = Settings::in_scope(cx, id)?;
        let shares = (secrets::places(saved, &id.workspace, Some(&repo)).iter())
            .any(|p| p.level() == Level::Workspace && !p.names(saved).is_empty());
        (self.fixed && self.form.is_none() && shares).then(|| {
            let off = button(self.id("env.off"), "No environments").quiet();
            let off = off.disabled(self.busy).grey(super::away(&self.route));
            let of = (self.route.clone(), repo);
            row().child(asks_first(off, of, ExceptionEdit::EnvironmentsOff, |_| ()))
        })
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let loaded = self.loaded(cx);
        let ready = matches!(loaded, Ok(Some(_)));
        let away = super::away(&self.route);
        let mut new = (ready && self.form.is_none()).then(|| {
            self.button(
                self.id("env.new"),
                "New",
                |p, w, cx| p.edit(None, w, cx),
                cx,
            )
            .grey(away)
        });
        let (profiles, none) = match loaded {
            Ok(Some(profiles)) => {
                let none = (profiles.is_empty() && self.form.is_none()).then(|| {
                    let says = "An environment is a set of variables a mission or a terminal gets";
                    let none = empty(says).id(self.id("env.none"));
                    new.take().into_iter().fold(none, Empty::button)
                });
                (profiles, none)
            }
            Ok(None) => (
                Profiles::new(),
                (self.form.is_none()).then(|| empty("Reading…").id(self.id("env.reading"))),
            ),
            Err(why) => {
                let none = (self.form.is_none()).then(|| {
                    let mut state = empty(why).id(self.id("env.failed"));
                    if self.route.id().is_local() {
                        let again = button(self.id("env.again"), "Try again")
                            .on_click(|_, _, cx| kernel::settings::reload_from_disk(cx));
                        state = state.button(again);
                    }
                    state
                });
                (Profiles::new(), none)
            }
        };
        let (head, new) = match self.fixed {
            true => (None, new),
            false => (
                Some(settings_page("settings.env", "Environments", new)),
                None,
            ),
        };
        let off = ready.then(|| self.off(cx)).flatten();
        let editing =
            |name: &str| (self.form.as_ref()).filter(|f| f.profile.as_deref() == Some(name));
        let rows: Vec<_> = (profiles.iter())
            .flat_map(|(name, vars)| match editing(name) {
                Some(form) => vec![self.editor(form, cx).into_any_element()],
                None => std::iter::once(self.profile(name, vars, cx).into_any_element())
                    .chain(self.secret_hosts(name, vars, cx))
                    .collect(),
            })
            .collect();
        let created = (self.form.as_ref())
            .filter(|f| (f.profile.as_ref()).is_none_or(|p| !profiles.contains_key(p)));
        let error = (self.error.clone().filter(|_| self.form.is_none()))
            .map(|e| said(self.id("env.error"), e, Tone::Bad));
        let list = settings().children(none).children(rows).children(error);
        let nearest = match self.places(cx).as_slice() {
            [_, Place::Workspace(_), Place::Repository(..)] => {
                "Those of everywhere and the workspace are used too, the nearest wins. "
            }
            [_, _] => "Those of everywhere are used too, the nearest wins. ",
            _ => "",
        };
        let note = format!(
            "{nearest}Values are kept encrypted, and logs hide those of 4 characters or more"
        );
        let actions = (new.is_some() || off.is_some()).then(|| {
            row()
                .justify_end()
                .gap(space::SM)
                .children(off)
                .children(new)
        });
        let body = column()
            .gap(space::MD)
            .children(self.behind(cx))
            .children(self.switching(cx))
            .children(self.levels(cx))
            .children(actions)
            .children(created.map(|f| self.editor(f, cx)))
            .child(list)
            .children(ready.then(|| self.agents(cx)).flatten())
            .child(small(note).faint().wraps());
        match head {
            Some(page) => page
                .children(super::on_host("settings.env.host", &self.target.0, cx))
                .child(body)
                .into_any_element(),
            None => body.into_any_element(),
        }
    }
}
