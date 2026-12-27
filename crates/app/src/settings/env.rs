//! Environments: the variable names of each, and a form that sets their values. Values go
//! to the env store and never come back to the page.

use detached_core::secrets::{self, Profiles, Scope};
use detached_core::settings::repo_defaults::{self, ExceptionEdit};
use gpui_kit::{
    AnyView, App, AppContext, Context, ElementId, Entity, IntoElement, ParentElement, Render,
    SharedString, Styled, Subscription, Window, div, prelude::FluentBuilder,
};
use kernel::calls::{Scope as Route, ScopeId, SettingsEdit};
use kernel::resource::Interest;
use kernel::secrets::EnvEdit;
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{column, row, small};
use kit::controls::{Button, FieldState, button, field, segmented};
use kit::patterns::{Empty, Setting, banner, empty, said, setting, settings, settings_page};
use kit::tokens::{space, width};

use crate::window::confirm;

#[derive(Clone, PartialEq, Eq)]
enum Mode {
    Global,
    WorkspaceDefault,
    RepoException(String),
}

pub fn page(_: &mut Window, cx: &mut App) -> AnyView {
    page_in(Mode::Global, String::new(), None, cx)
}

pub(super) fn workspace_default_page(route: Route, cx: &mut App) -> AnyView {
    page_in(Mode::WorkspaceDefault, "ws.".into(), Some(route), cx)
}

pub(super) fn repo_exception_page(
    route: Route,
    repo: String,
    index: usize,
    cx: &mut App,
) -> AnyView {
    page_in(
        Mode::RepoException(repo),
        format!("ex.{index}."),
        Some(route),
        cx,
    )
}

/// The environments `edit` deletes with their values, those that `repo` alone has.
fn cleared(route: &Route, repo: &str, edit: &ExceptionEdit, cx: &App) -> Option<String> {
    use ExceptionEdit::{EnvironmentsDefault, EnvironmentsOff, ResetAll};
    let settings = Settings::in_scope(cx, route.id())?;
    let own = repo_defaults::effective(settings, &route.id().workspace, repo).environments;
    let clears = matches!(edit, EnvironmentsOff | EnvironmentsDefault | ResetAll);
    let names: Vec<_> = own.value.keys().map(String::as_str).collect();
    (clears && own.is_own() && !names.is_empty()).then(|| names.join(", "))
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

fn page_in(mode: Mode, prefix: String, fixed_route: Option<Route>, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let route = fixed_route
            .clone()
            .unwrap_or_else(|| Workspace::get(cx).scope().clone());
        let fixed_repo = match &mode {
            Mode::RepoException(repo) => Some(repo.clone()),
            _ => None,
        };
        let mut page = Page {
            mode,
            prefix,
            observed: None,
            target: (route.id().clone(), fixed_repo),
            route,
            pending: None,
            layers: None,
            scope: None,
            form: None,
            busy: false,
            error: None,
            _workspace: super::observe_repo(cx, |this: &mut Page, cx| this.follow(cx)),
            _settings: cx.observe(&Settings::global(cx), |_, _, cx| cx.notify()),
        };
        page.follow(cx);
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
    checkout: Option<String>,
    scope: Option<Scope>,
}

struct Page {
    mode: Mode,
    prefix: String,
    observed: Option<(ScopeId, Option<String>)>,
    route: Route,
    pending: Option<Destination>,
    target: (ScopeId, Option<String>),
    scope: Option<Scope>,
    layers: Option<Interest<[Profiles; 2]>>,
    form: Option<Form>,
    busy: bool,
    error: Option<String>,
    _workspace: Subscription,
    _settings: Subscription,
}

impl Page {
    fn id(&self, name: &str) -> SharedString {
        super::prefixed(&self.prefix, name)
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        if self.mode != Mode::Global {
            let route = Workspace::get(cx).scope().clone();
            if route.id() != &self.target.0 {
                self.target.0 = route.id().clone();
                self.route = route;
            }
            cx.notify();
            return;
        }
        let route = Workspace::get(cx).scope().clone();
        let checkout = super::target_repo(cx);
        let target = (route.id().clone(), checkout.clone());
        if self.observed.as_ref() != Some(&target) {
            self.observed = Some(target.clone());
            if self.target != target {
                self.navigate(
                    Destination {
                        route,
                        checkout,
                        scope: None,
                    },
                    cx,
                );
            }
        }
        cx.notify();
    }

    fn scope_label(&self) -> &'static str {
        match &self.mode {
            Mode::WorkspaceDefault => "for repositories here",
            Mode::RepoException(_) => "for this repository",
            Mode::Global => match self.scope {
                None => "everywhere",
                Some(Scope::Repository) => "in this repository",
                Some(Scope::Worktree) => "in this checkout",
            },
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
        let target = (to.route.id().clone(), to.checkout);
        if self.target != target {
            self.layers = target.1.as_deref().map(|checkout| {
                Interest::view(
                    kernel::secrets::overrides_in(cx, to.route.clone(), checkout),
                    cx,
                )
            });
        }
        self.target = target;
        self.route = to.route;
        self.scope = to.scope;
        self.form = None;
        self.error = None;
        self.pending = None;
        if let Some(layers) = &self.layers {
            layers.refresh(cx);
        }
    }

    fn profiles(&self, cx: &App) -> Profiles {
        let saved = Settings::in_scope(cx, &self.target.0);
        match &self.mode {
            Mode::WorkspaceDefault => saved
                .map(|s| repo_defaults::defaults_of(s, &self.target.0.workspace).environments)
                .unwrap_or_default(),
            Mode::RepoException(repo) => saved
                .map(|s| {
                    repo_defaults::effective(s, &self.target.0.workspace, repo)
                        .environments
                        .value
                })
                .unwrap_or_default(),
            Mode::Global => match self.scope {
                None => saved
                    .and_then(|s| s.block(secrets::BLOCK))
                    .unwrap_or_default(),
                Some(scope) => self
                    .layers
                    .as_ref()
                    .and_then(|r| r.read(cx).value.as_ref())
                    .map(|layers| layers[usize::from(scope == Scope::Worktree)].clone())
                    .unwrap_or_default(),
            },
        }
    }

    fn switch(&mut self, scope: Option<Scope>, cx: &mut Context<Self>) {
        self.navigate(
            Destination {
                route: self.route.clone(),
                checkout: self.target.1.clone(),
                scope,
            },
            cx,
        );
    }

    fn edit(&mut self, profile: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let names = (profile.as_ref())
            .and_then(|p| self.profiles(cx).remove(p))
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
            .filter(|(n, _)| !n.is_empty())
            .collect();
        let ws = self.target.0.workspace.clone();
        let edit = match &self.mode {
            Mode::WorkspaceDefault => EnvEdit::SaveShared {
                workspace: ws,
                profile,
                vars,
            },
            Mode::RepoException(repo) => EnvEdit::SaveOwn {
                workspace: ws,
                repo: repo.clone(),
                profile,
                vars,
            },
            Mode::Global => match self.scope.zip(self.target.1.clone()) {
                Some((scope, checkout)) => EnvEdit::SaveOverride {
                    checkout,
                    scope,
                    profile,
                    vars,
                },
                None => EnvEdit::SaveProfile { profile, vars },
            },
        };
        self.run(self.route.clone(), edit, cx);
    }

    fn removal(&self, profile: String) -> EnvEdit {
        let ws = self.target.0.workspace.clone();
        match &self.mode {
            Mode::WorkspaceDefault => EnvEdit::SaveShared {
                workspace: ws,
                profile,
                vars: vec![],
            },
            Mode::RepoException(repo) => EnvEdit::SaveOwn {
                workspace: ws,
                repo: repo.clone(),
                profile,
                vars: vec![],
            },
            Mode::Global => match self.scope.zip(self.target.1.clone()) {
                Some((scope, checkout)) => EnvEdit::SaveOverride {
                    checkout,
                    scope,
                    profile,
                    vars: vec![],
                },
                None => EnvEdit::RemoveProfile(profile),
            },
        }
    }

    fn run(&mut self, route: Route, edit: EnvEdit, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let done = route.edit_env(cx, edit);
        let target = self.target.clone();
        let layers = self.layers.as_ref().map(|i| i.resource().clone());
        self.busy = true;
        kernel::spawn_entity(cx, async move |this, cx| {
            let done = done.await;
            if let Some(layers) = layers {
                layers.update(cx, |layers, cx| layers.refresh(cx));
            }
            this.update(cx, |this, cx| {
                this.busy = false;
                if this.target == target {
                    match done {
                        Ok(()) => {
                            (this.form, this.error) = (None, None);
                            if let Some(destination) = this.pending.take() {
                                this.apply_destination(destination, cx);
                            }
                        }
                        Err(e) => this.error = Some(e.to_string()),
                    }
                }
                cx.notify();
            })
            .ok();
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
        let acts = row()
            .w_full()
            .py(space::SM)
            .child(self.button(
                self.id("env.add"),
                "Add a variable",
                |p, w, cx| p.add(w, cx),
                cx,
            ))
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
                    .main(),
            );
        let title = match &f.profile {
            Some(p) => format!("{p}, {}", self.scope_label()),
            None => format!("New environment, {}", self.scope_label()),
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

    /// What stops being so when `name` goes.
    fn effect(&self, name: &str, cx: &App) -> String {
        if self.mode != Mode::Global {
            return format!("Nothing will be named {name} here.");
        }
        let layers = (self.layers.as_ref()).and_then(|l| l.read(cx).value.as_ref());
        let shared = Settings::in_scope(cx, &self.target.0)
            .and_then(|s| s.block::<Profiles>(secrets::BLOCK));
        match self.scope {
            None => "Its variables and values go for good.".into(),
            Some(Scope::Worktree) if layers.is_some_and(|l| l[0].contains_key(name)) => {
                format!("This checkout will use {name} of the repository.")
            }
            Some(_) if shared.is_some_and(|all| all.contains_key(name)) => {
                format!("The shared {name} will be used here.")
            }
            Some(_) => format!("Nothing will be named {name} here."),
        }
    }

    fn profile(&self, name: &str, vars: &[String], cx: &Context<Self>) -> Setting {
        let id = |what| self.id(&format!("env.{what}.{name}"));
        let of = name.to_owned();
        let row = setting(id("profile"), name.to_owned());
        let editing = self.busy || self.form.is_some();
        let edit = of.clone();
        row.says(id("vars"), kit::fmt::named(vars))
            .tip(vars.join("\n"))
            .control(
                self.button(
                    id("edit"),
                    "Edit",
                    move |p, w, cx| p.edit(Some(edit.clone()), w, cx),
                    cx,
                )
                .quiet()
                .grey(editing.then_some("Close the form first")),
            )
            .control(
                self.button(
                    id("remove"),
                    "Remove",
                    move |p, window, cx| {
                        // The page may go to another checkout while the sheet asks.
                        let (this, route) = (cx.weak_entity(), p.route.clone());
                        let edit = p.removal(of.clone());
                        let (title, says) = (format!("Remove {of}?"), p.effect(&of, cx));
                        let go = move |_: &mut Window, cx: &mut App| {
                            _ = this.update(cx, |p, cx| p.run(route.clone(), edit.clone(), cx));
                        };
                        confirm("env.sure", title, says, ("Remove", go)).show(window, cx);
                    },
                    cx,
                )
                .quiet()
                .grey(editing.then_some("Close the form first")),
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
                        .main(),
                ),
        )
    }

    /// The form is still about what was shown before.
    fn behind(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.mode != Mode::Global {
            return None;
        }
        let behind = (self.observed.as_ref()).is_some_and(|now| *now != self.target);
        (behind && self.pending.is_none()).then(|| {
            let follow = |p: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                p.observed = None;
                p.follow(cx);
            };
            banner("env.behind", "This is still about the checkout before").button(self.button(
                "env.follow",
                "Show this one",
                follow,
                cx,
            ))
        })
    }

    fn scopes(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.mode != Mode::Global {
            return None;
        }
        const SCOPES: [Option<Scope>; 3] = [None, Some(Scope::Repository), Some(Scope::Worktree)];
        let path = self.target.1.as_deref()?;
        let about = match self.scope {
            None => "Every repository has them".into(),
            Some(_) => crate::util::shorten_home(path),
        };
        let pick = segmented(
            "env.scope",
            "Applies to",
            ["Everywhere", "This repository", "This checkout"],
        )
        .picked(SCOPES.iter().position(|s| *s == self.scope).unwrap_or(0))
        .disabled(self.busy || self.pending.is_some())
        .on_pick(cx.processor(|p, n: usize, _, cx| p.switch(SCOPES[n], cx)));
        Some(
            setting("env.scope.row", "Applies to")
                .about(about)
                .control(pick),
        )
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let profiles = self.profiles(cx);
        let mut new = (self.form.is_none()).then(|| {
            self.button(
                self.id("env.new"),
                "New",
                |p, w, cx| p.edit(None, w, cx),
                cx,
            )
        });
        let none = (profiles.is_empty() && self.form.is_none()).then(|| {
            let says = "An environment is a set of variables a mission or a terminal gets";
            let none = empty(says).id(self.id("env.none"));
            new.take().into_iter().fold(none, Empty::button)
        });
        let (head, new) = match self.mode {
            Mode::Global => (
                Some(settings_page("settings.env", "Environments", new)),
                None,
            ),
            Mode::WorkspaceDefault | Mode::RepoException(_) => (None, new),
        };
        let off = match &self.mode {
            Mode::RepoException(repo) if self.form.is_none() => {
                let has_default = Settings::in_scope(cx, &self.target.0).is_some_and(|s| {
                    !repo_defaults::defaults_of(s, &self.target.0.workspace)
                        .environments
                        .is_empty()
                });
                let cur_empty = self.profiles(cx).is_empty();
                (has_default && !cur_empty).then(|| {
                    let of = (self.route.clone(), repo.clone());
                    let off = button(self.id("env.off"), "No environments").quiet();
                    let off = off.disabled(self.busy);
                    row().child(asks_first(off, of, ExceptionEdit::EnvironmentsOff, |_| ()))
                })
            }
            _ => None,
        };
        let fault = (self.scope.and(self.layers.as_ref()))
            .and_then(|layers| layers.read(cx).error.clone())
            .map(|e| said(self.id("env.overrides.error"), e, Tone::Bad));
        let editing =
            |name: &str| (self.form.as_ref()).filter(|f| f.profile.as_deref() == Some(name));
        let rows: Vec<_> = (profiles.iter())
            .map(|(name, vars)| match editing(name) {
                Some(form) => self.editor(form, cx).into_any_element(),
                None => self.profile(name, vars, cx).into_any_element(),
            })
            .collect();
        let created = (self.form.as_ref())
            .filter(|f| (f.profile.as_ref()).is_none_or(|p| !profiles.contains_key(p)));
        let error = (self.error.clone().filter(|_| self.form.is_none()))
            .map(|e| said(self.id("env.error"), e, Tone::Bad));
        let list = settings().children(none).children(rows).children(error);
        let note = "Values are kept encrypted, and logs hide those of 4 characters or more";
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
            .children(self.scopes(cx))
            .children(fault)
            .children(actions)
            .children(created.map(|f| self.editor(f, cx)))
            .child(list)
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
