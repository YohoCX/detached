//! The Processes app: the current repo's defined processes, started, stopped and restarted by hand,
//! the selected one's log and what agents may do with it, and a form that defines one. A shell is
//! not a process: agents never read or type into one.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use detached_core::error::Error;
use detached_core::host::Op;
use detached_core::processes::{Definition, Entry, Unusable, gate, scripts::Candidate};
use detached_core::secrets::{self, Profiles};
use gpui_kit::base::{ObservedElement, TestSupportExt};
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, ClickEvent, Context, Div, ElementId, EntityId,
    FocusHandle, Focusable, InteractiveElement, IntoElement, ParentElement, Render, Role,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Subscription,
    UniformListScrollHandle, Window, div, prelude::FluentBuilder,
};
use kernel::calls::{Scope, ScopeId};
use kernel::doc::Doc;
use kernel::ports::{self as kports, Owner as PortOwner, Port};
use kernel::proc::{self as procs, Edit};
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, list_keys, on_escape, row, scroll, small, title};
use kit::controls::{Button, button};
use kit::patterns::{banner, empty};
use kit::tokens::{height, space, width};

use crate::actions::{self, Registration};
use crate::dock::{self, DocKind};
use crate::pages;
use crate::panel::{self, Shelf, ToolSpec};
use crate::window::confirm;

mod api;
mod form;
mod log;
mod rows;

pub(crate) use api::*;

fn processes_repo(v: &AnyView, cx: &App) -> Option<String> {
    let view = v.clone().downcast::<Processes>().ok()?;
    view.read(cx).repo.clone()
}

pub fn register(cx: &mut App) -> Vec<Registration> {
    let processes = ToolSpec {
        name: "processes",
        id: "bottom.Processes",
        title: "Processes",
        icon: Icon::Terminal,
        shelf: Shelf::Add(50),
        action: Some("room.processes"),
        badge: None,
        view: |w, cx| cx.new(|cx| Processes::new(w, None, cx)).into(),
        keys: None,
        repo: Some(processes_repo),
    };
    panel::register_tool(cx, processes);
    pages::picks_repo(cx, pages::PROCESSES, processes_repo);
    pages::focuses(cx, pages::PROCESSES, pages::focus_for::<Processes>);
    let tab = crate::repos::RepoTab {
        name: "processes",
        title: "Processes",
        order: 50,
        view: |repo, w, cx| {
            let repo = Some(repo.to_owned());
            cx.new(|cx| Processes::new(w, repo, cx)).into()
        },
    };
    crate::repos::register_tab(cx, tab);
    dock::register_doc(cx, "process", ProcessDoc);
    crate::seen::on::<Processes>(Processes::set_seen, cx);
    vec![actions::register(cx, "room.processes", |w, cx| {
        pages::over(pages::Page::new(pages::PROCESSES), w, cx)
    })]
}

struct ProcessDoc;

impl DocKind for ProcessDoc {
    fn view(&self, doc: &mut Doc, _: bool, w: &mut Window, cx: &mut App) -> AnyView {
        let repo = doc.repo().map(String::from);
        cx.new(|cx| Processes::new(w, repo, cx)).into()
    }

    fn id(&self, doc: &Doc) -> SharedString {
        match doc.repo() {
            Some(repo) => format!("doc.process.{repo}").into(),
            None => "doc.process".into(),
        }
    }

    fn set_visible(&self, view: &AnyView, visible: bool, cx: &mut App) {
        crate::seen::tell(view, visible, cx);
    }

    fn title(&self, doc: &Doc, _: Option<&AnyView>, cx: &App) -> SharedString {
        format!(
            "Processes · {}",
            Workspace::get(cx).name_of(doc.repo().unwrap_or_default())
        )
        .into()
    }

    fn running(&self, doc: &Doc, view: Option<&AnyView>, cx: &App) -> Option<String> {
        let view = view.and_then(|v| v.clone().downcast::<Processes>().ok());
        let scope = view
            .as_ref()
            .map_or(Workspace::get(cx).scope(), |v| &v.read(cx).scope);
        let names = running(scope.id(), doc.repo()?, cx);
        (!names.is_empty()).then(|| format!("Running: {}", names.join(", ")))
    }

    fn closing(&self, doc: &Doc, id: &ScopeId, _: &str, cx: &mut App) {
        if let Some(repo) = doc.repo()
            && let Some(scope) = Workspace::get(cx).scope_in(id).cloned()
        {
            for name in running(id, repo, cx) {
                control(&scope, repo.into(), name, Op::Stop, cx);
            }
        }
    }
}

fn running(scope: &ScopeId, repo: &str, cx: &App) -> Vec<String> {
    procs::runs_in(cx, scope, repo)
        .filter_map(|p| {
            let p = p.read(cx);
            p.running().then(|| p.name.clone())
        })
        .collect()
}

fn tracked(id: impl Into<ElementId>) -> ObservedElement<Stateful<Div>> {
    div().id(id).test_support()
}

fn middle(inner: impl IntoElement) -> Div {
    let slot = column().w_full().max_w(width::page()).gap_0().child(inner);
    row()
        .w_full()
        .justify_center()
        .px(space::XL)
        .gap_0()
        .child(slot)
}

/// A definition, or a run whose definition no longer loads.
struct Row {
    name: String,
    def: std::result::Result<Definition, Unusable>,
}

type Place = (ScopeId, Option<String>);

struct Processes {
    fixed: Option<String>,
    repo_scope: crate::repos::RepoScope,
    scope: Scope,
    repo: Option<String>,
    defs: Option<Interest<Vec<Entry>>>,
    scripts: Option<Interest<Vec<Candidate>>>,
    preview: Option<Candidate>,
    env_overrides: Option<Interest<[Profiles; 2]>>,
    ports: Option<Interest<Vec<Port>>>,
    seen: bool,
    focus: FocusHandle,
    at: Option<String>,
    selected: Option<String>,
    log: Option<(String, Interest<Vec<String>>)>,
    log_scroll: UniformListScrollHandle,
    log_target: Option<(ScopeId, String, String)>,
    form: Option<form::Form>,
    /// Whether the form was there when the page was last drawn.
    had_form: bool,
    /// A form closed with Escape, for the next opening.
    draft: Option<form::Form>,
    /// The form and the draft of each place one left; in memory only, a command can hold a token.
    left: HashMap<Place, [Option<form::Form>; 2]>,
    error: Option<String>,
    /// The names whose change is on its way.
    busy: HashSet<String>,
    job: u64,
    watched_log: Option<(EntityId, Subscription)>,
    _workspace: Subscription,
    _settings: Subscription,
    _runs: Subscription,
}

impl Processes {
    fn new(_: &mut Window, fixed: Option<String>, cx: &mut Context<Self>) -> Self {
        let mut this = Processes {
            fixed,
            repo_scope: crate::repos::RepoScope::Follow,
            scope: Workspace::get(cx).scope().clone(),
            repo: None,
            defs: None,
            scripts: None,
            preview: None,
            env_overrides: None,
            ports: None,
            seen: true,
            focus: cx.focus_handle().tab_stop(true),
            at: None,
            selected: None,
            log: None,
            log_scroll: UniformListScrollHandle::new(),
            log_target: None,
            form: None,
            had_form: false,
            draft: None,
            left: HashMap::new(),
            error: None,
            busy: HashSet::new(),
            job: 0,
            watched_log: None,
            _workspace: Workspace::observe(cx, |this: &mut Self, cx| this.follow(cx)),
            _settings: Settings::observe_shown(cx, |_, cx| cx.notify()),
            _runs: procs::observe_runs(cx),
        };
        this.follow(cx);
        this
    }

    fn set_repo_scope(&mut self, scope: crate::repos::RepoScope, cx: &mut Context<Self>) {
        if self.fixed.is_none() && self.repo_scope != scope {
            self.repo_scope = scope;
            self.follow(cx);
        }
    }

    fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        if self.seen == seen {
            return;
        }
        self.seen = seen;
        if seen {
            self.follow(cx);
        }
        if let Some(defs) = &mut self.defs {
            defs.hold(seen, cx);
        }
        if let Some(env) = &mut self.env_overrides {
            env.hold(seen, cx);
        }
        if let Some(scripts) = &mut self.scripts {
            scripts.hold(seen, cx);
        }
        self.sync_ports(cx);
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        if !self.seen {
            return;
        }
        let workspace = Workspace::get(cx);
        let scope = if self.fixed.is_some() {
            workspace.scope_in(self.scope.id()).unwrap_or(&self.scope)
        } else {
            workspace.scope()
        };
        let switched = self.scope.id() != scope.id();
        if switched && self.fixed.is_none() {
            self.repo_scope = crate::repos::RepoScope::Follow;
        }
        let repo = self
            .fixed
            .clone()
            .or_else(|| self.repo_scope.resolve(workspace).map(String::from));
        let was = (self.scope.id().clone(), self.repo.clone());
        self.scope = scope.clone();
        if self.repo != repo || switched {
            self.left.insert(was, [self.form.take(), self.draft.take()]);
            let now = (self.scope.id().clone(), repo.clone());
            [self.form, self.draft] = self.left.remove(&now).unwrap_or_default();
            self.defs = repo
                .as_ref()
                .map(|r| Interest::view(procs::definitions_in(cx, self.scope.clone(), r), cx));
            self.env_overrides = repo.as_ref().map(|r| {
                Interest::shared_view(kernel::secrets::overrides_in(cx, self.scope.clone(), r), cx)
            });
            (self.repo, self.selected, self.error) = (repo, None, None);
            (self.scripts, self.preview, self.ports) = (None, None, None);
            self.log = None;
            self.busy.clear();
            self.job += 1;
        }
        cx.notify();
    }

    fn sync_ports(&mut self, cx: &mut Context<Self>) {
        let any_running = self.repo.as_deref().is_some_and(|repo| {
            procs::runs_in(cx, self.scope.id(), repo).any(|p| p.read(cx).running())
        });
        if self.seen && any_running {
            if let Some(ports) = &mut self.ports {
                ports.hold(true, cx);
            } else {
                let res = kports::listening(cx, self.scope.clone());
                self.ports = Some(Interest::view(res, cx));
            }
        } else if !any_running {
            self.ports = None;
        } else if let Some(ports) = &mut self.ports {
            ports.hold(false, cx);
        }
    }

    fn port_for(&self, repo: &str, name: &str, cx: &App) -> Option<u16> {
        let list = self.ports.as_ref()?.loaded(cx)?.value.as_ref()?;
        list.iter().find_map(|p| match &p.owner {
            PortOwner::Process {
                repo: r, name: n, ..
            } if r == repo && n == name => Some(p.port),
            _ => None,
        })
    }

    /// The definitions, then each run whose definition is gone, which keeps its Stop.
    fn entries(&self, cx: &App) -> Vec<Row> {
        let defs = self.defs.as_ref().and_then(|d| d.read(cx).value.as_ref());
        let mut rows: Vec<Row> = defs
            .into_iter()
            .flatten()
            .map(|e: &Entry| Row {
                name: e.name.clone(),
                def: e.def.clone(),
            })
            .collect();
        let repo = self.repo.as_deref().unwrap_or_default();
        for p in procs::runs_in(cx, self.scope.id(), repo) {
            let p = p.read(cx);
            if p.running() && !rows.iter().any(|r| r.name == p.name) {
                rows.push(Row {
                    name: p.name.clone(),
                    def: Err(Unusable::Broken("Its definition is gone.".into())),
                });
            }
        }
        rows
    }

    fn control_op(&mut self, name: String, op: Op, cx: &mut Context<Self>) {
        self.edit_process(Edit::Control { name, op }, false, cx);
    }

    fn edit_process(&mut self, edit: Edit, refresh: bool, cx: &mut Context<Self>) {
        let Some(repo) = self.repo.clone() else {
            return;
        };
        let name = match &edit {
            Edit::Create { name, .. } | Edit::Save { name, .. } | Edit::Control { name, .. } => {
                name
            }
            Edit::Delete(name) => name,
            Edit::CreateCheck(_) => gate::NAME,
        };
        let name = name.to_owned();
        if !self.busy.insert(name.clone()) {
            return;
        }
        let is_form = matches!(edit, Edit::Create { .. } | Edit::Save { .. });
        let select = match &edit {
            Edit::Create { name, .. } => Some(name.clone()),
            _ => None,
        };
        let deleting = match &edit {
            Edit::Delete(name) => Some(name.clone()),
            _ => None,
        };
        let task = self.scope.edit_process(cx, repo.clone(), edit);
        let job = self.job;
        self.error = None;
        let sent = self.form.as_mut().filter(|_| is_form).map(|f| {
            (f.conflict, f.saving) = (None, true);
            (f.name.entity_id(), f.definition(cx))
        });
        kernel::spawn_entity(cx, async move |this, cx| {
            let done = task.await;
            this.update(cx, |this, cx| {
                let is_own = |f: &form::Form| {
                    (sent.as_ref()).is_some_and(|(id, _)| f.name.entity_id() == *id)
                };
                if this.job != job {
                    match done {
                        Ok(()) => {
                            let left = this.left.values_mut().map(|[form, _]| form);
                            for form in left.chain([&mut this.form]) {
                                form.take_if(|f| is_own(f));
                            }
                            cx.notify();
                        }
                        Err(error) => kernel::activity::say(error.to_string(), true, cx),
                    }
                    return;
                }
                this.busy.remove(&name);
                let forms = [&mut this.form, &mut this.draft].into_iter().flatten();
                for f in forms.filter(|f| is_own(f)) {
                    f.saving = false;
                }
                match done {
                    Ok(()) => {
                        if let Some((_, sent)) = &sent {
                            // What was written in it since it was sent stays, to be saved next.
                            for at in [&mut this.form, &mut this.draft] {
                                if let Some(f) = at.as_mut().filter(|f| is_own(f)) {
                                    match f.definition(cx) == *sent {
                                        true => *at = None,
                                        false => f.editing = Some(sent.clone()),
                                    }
                                }
                            }
                            if this.form.is_none() && select.is_some() {
                                this.selected = select;
                            }
                        }
                    }
                    Err(Error::ProcessExists(name)) if this.form.as_ref().is_some_and(is_own) => {
                        if let Some(f) = &mut this.form
                            && f.name.read(cx).value().trim() == name
                        {
                            f.conflict = Some(name);
                        }
                    }
                    Err(e) => {
                        let message = if let Some(name) = &deleting {
                            let state = if this.scope.id().is_local() {
                                if procs::get_in(cx, this.scope.id(), &repo, name)
                                    .is_some_and(|proc| proc.read(cx).running())
                                {
                                    "Process is still running."
                                } else {
                                    "Process is stopped."
                                }
                            } else {
                                "Check the process state on the host."
                            };
                            format!("{name}: {state} Definition removal was not confirmed. {e}")
                        } else {
                            e.to_string()
                        };
                        this.error = Some(message);
                        if this.preview.take().is_some()
                            && let Some(scripts) = &this.scripts
                        {
                            scripts.refresh(cx);
                        }
                    }
                }
                if refresh && let Some(d) = &this.defs {
                    d.refresh(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn save(&mut self, def: Definition, was: Definition, cx: &mut Context<Self>) {
        let (name, was) = (def.name.clone(), Some(was));
        self.edit_process(Edit::Save { name, def, was }, true, cx);
    }

    fn profiles(&self, cx: &App) -> Profiles {
        let settings = Settings::in_scope(cx, self.scope.id());
        let of = settings
            .zip(self.repo.as_deref())
            .map(|(s, repo)| secrets::environments(s, &self.scope.id().workspace, Some(repo)));
        let named = of.into_iter().flatten();
        let mut profiles: Profiles = named
            .map(|(profile, vars)| (profile, vars.into_keys().collect()))
            .collect();
        let layers = self
            .env_overrides
            .as_ref()
            .and_then(|r| r.read(cx).value.as_ref());
        for (profile, added) in layers.into_iter().flatten().flatten() {
            let names = profiles.entry(profile.clone()).or_default();
            names.extend(added.iter().cloned());
            names.sort_unstable();
            names.dedup();
        }
        profiles
    }

    fn confirm_delete(&self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repo) = self.repo.clone() else {
            return;
        };
        let scope = self.scope.id().clone();
        let running =
            procs::get_in(cx, &scope, &repo, &name).is_some_and(|proc| proc.read(cx).running());
        let of = Workspace::get(cx).name_of_in(&scope, &repo).to_owned();
        let (action, says) = match running {
            true => (
                "Stop and delete",
                format!("It is running. It stops and leaves the processes of {of}."),
            ),
            false => ("Delete", format!("It leaves the processes of {of}.")),
        };
        let title = format!("Delete {name}?");
        let this = cx.weak_entity();
        let go = move |_: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| {
                if this.scope.id() == &scope && this.repo.as_ref() == Some(&repo) {
                    this.edit_process(Edit::Delete(name.clone()), true, cx);
                }
            })
            .ok();
        };
        confirm("processes.confirm", title, says, (action, go)).show(window, cx);
    }

    /// The page's name, or how many processes there are on a tab that has the name already.
    fn header(&self, count: usize, no_check: bool, cx: &mut Context<Self>) -> Div {
        let listed = self.form.is_none() && count > 0;
        if self.fixed.is_some() && self.form.is_none() && count == 0 {
            return div().flex_none().h(space::LG);
        }
        let name = match (&self.form, &self.fixed) {
            (Some(form), _) => form.title().into_any_element(),
            (None, None) => title("Processes").into_any_element(),
            (None, Some(_)) => small(kit::fmt::count(count, "process", "processes"))
                .dim()
                .into_any_element(),
        };
        let right = row()
            .flex_none()
            .gap(space::XS)
            .children(self.repo_picker(cx).filter(|_| self.form.is_none()))
            .when(listed && no_check, |d| {
                d.child(
                    button("processes.check.show", "Set up a check")
                        .quiet()
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.selected = None;
                            cx.notify();
                        })),
                )
            })
            .when(listed, |d| d.child(self.new_button(false, cx)));
        let bar = tracked("processes.bar")
            .flex()
            .flex_none()
            .items_center()
            .w_full()
            .h(height::control())
            .gap(space::SM)
            .overflow_hidden()
            .child(div().flex_1().min_w_0().child(name))
            .child(right);
        let top = match self.fixed {
            Some(_) => space::MD,
            None => space::XL,
        };
        middle(bar).flex_none().pt(top).pb(space::LG)
    }

    fn new_button(&self, first: bool, cx: &mut Context<Self>) -> Button {
        let new = button("processes.new", "New process")
            .on_click(cx.listener(|this, _: &ClickEvent, w, cx| this.edit(None, w, cx)));
        if first { new.main() } else { new }
    }

    /// What a process is, and the button that adds the first.
    fn none_yet(&self, cx: &mut Context<Self>) -> AnyElement {
        let what =
            "A process is a command this repository runs, such as a dev server or a watcher.";
        empty(what)
            .id("processes.empty")
            .button(self.new_button(true, cx))
            .into_any_element()
    }

    fn content(
        &self,
        entries: &[Row],
        has_load_error: bool,
        ringed: Option<&str>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<AnyElement>) {
        if let Some(f) = &self.form {
            return self.editor(f, cx);
        }
        let loaded = self.defs.as_ref().and_then(|d| d.read(cx).value.as_ref());
        let missing = !has_load_error
            && loaded.is_some_and(|defs| !defs.iter().any(|e| e.name == gate::NAME));
        let loading = loaded.is_none() && !has_load_error;
        let has_selected = self
            .selected
            .as_ref()
            .is_some_and(|s| entries.iter().any(|e| &e.name == s));
        if self.repo.is_none() {
            let add = button("processes.add-repository", "Add a repository")
                .on_click(|_, w, cx| crate::repos::open_add(w, cx));
            let none = empty("No repository here yet").button(add);
            return (none.into_any_element(), None);
        }
        if loading {
            return (empty("Loading processes…").into_any_element(), None);
        }
        if entries.is_empty() && has_load_error {
            return (div().into_any_element(), None);
        }
        let list = match entries.is_empty() {
            true => self.none_yet(cx),
            false => self.list_section(entries, ringed, window, cx),
        };
        if missing
            && !has_selected
            && let Some(repo) = &self.repo
        {
            let (setup, footer) = self.check_setup(repo, cx);
            let combined = column()
                .w_full()
                .gap(space::LG)
                .child(list)
                .child(setup)
                .into_any_element();
            return (combined, footer);
        }
        (list, None)
    }
    fn keyed<E: InteractiveElement>(
        &self,
        root: E,
        names: Rc<Vec<String>>,
        at: usize,
        cx: &mut Context<Self>,
    ) -> E {
        if self.form.is_some() {
            return root;
        }
        let count = names.len();
        let go_names = names.clone();
        let go = cx.processor(move |this, to: usize, window, cx| {
            if let Some(name) = go_names.get(to) {
                this.at = Some(name.clone());
                window.focus(&this.focus, cx);
                cx.notify();
            }
        });
        let run = cx.processor(move |this, to: usize, _, cx| {
            if let Some(name) = names.get(to) {
                let open = this.selected.as_ref() == Some(name);
                this.at = Some(name.clone());
                this.selected = (!open).then(|| name.clone());
                (this.form, this.preview) = (None, None);
                cx.notify();
            }
        });
        list_keys(at, count, &self.focus, go).on_run(run).on(root)
    }
}

impl Focusable for Processes {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Processes {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let closed = std::mem::replace(&mut self.had_form, self.form.is_some()) && !self.had_form;
        if closed && self.focus.contains_focused(window, cx) {
            window.focus(&self.focus, cx);
        }
        let entries = self.entries(cx);
        self.sync_log(&entries, cx);
        self.sync_ports(cx);
        let defs = self.defs.as_ref().map(|d| d.read(cx));
        let load_error = defs.and_then(|r| r.error.clone());
        let loaded = defs.and_then(|r| r.value.as_ref());
        let missing = load_error.is_none()
            && loaded.is_some_and(|defs| !defs.iter().any(|e| e.name == gate::NAME));
        let has_selected = self
            .selected
            .as_ref()
            .is_some_and(|s| entries.iter().any(|e| &e.name == s));
        if !missing {
            (self.scripts, self.preview) = (None, None);
        } else if self.scripts.is_none()
            && self.form.is_none()
            && !has_selected
            && let Some(repo) = &self.repo
        {
            let scripts = procs::check_scripts(cx, self.scope.clone(), repo);
            self.scripts = Some(Interest::shared_view(scripts, cx));
        }
        let names: Rc<Vec<String>> = Rc::new(entries.iter().map(|r| r.name.clone()).collect());
        let at = self
            .at
            .as_deref()
            .and_then(|n| names.iter().position(|x| x == n))
            .unwrap_or(0);
        let ringed = (self.focus.is_focused(window) && window.last_input_was_keyboard())
            .then(|| names.get(at).map(String::as_str))
            .flatten();
        let bar = self.header(entries.len(), missing && has_selected, cx);
        let (body, footer) = self.content(&entries, load_error.is_some(), ringed, window, cx);
        let root = on_escape(
            tracked("processes")
                .role(Role::Main)
                .aria_label("Processes")
                .track_focus(&self.focus)
                .flex()
                .flex_col()
                .size_full()
                .min_h_0()
                .gap_0()
                .child(bar)
                .when_some(self.error.clone(), |d, e| {
                    d.child(
                        middle(banner("processes.error", e).tone(Tone::Bad))
                            .flex_none()
                            .pb(space::SM),
                    )
                })
                .when_some(load_error, |d, why| {
                    let msg = format!("Could not load processes: {why}");
                    let retry = button("processes.retry", "Retry").on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            if let Some(defs) = &this.defs {
                                defs.refresh(cx);
                            }
                        },
                    ));
                    d.child(
                        middle(
                            banner("processes.load.error", msg)
                                .tone(Tone::Bad)
                                .button(retry),
                        )
                        .flex_none()
                        .pb(space::SM),
                    )
                })
                .map(|d| {
                    let body = scroll("processes.body", middle(body).pb(space::LG));
                    let Some(foot) = footer else {
                        return d.child(body);
                    };
                    // As tall as the fields, so their buttons stand right under them.
                    d.child(column().flex_initial().min_h_0().gap_0().child(body))
                        .child(middle(foot).flex_none().pb(space::LG))
                }),
            {
                let this = cx.weak_entity();
                move |_, cx| {
                    this.update(cx, |this, cx| {
                        if let Some(form) = this.form.take() {
                            this.draft = Some(form);
                            this.error = None;
                            cx.notify();
                            return true;
                        }
                        if this.preview.take().is_some() {
                            cx.notify();
                            return true;
                        }
                        false
                    })
                    .unwrap_or(false)
                }
            },
        );
        self.keyed(root, names, at, cx)
    }
}
