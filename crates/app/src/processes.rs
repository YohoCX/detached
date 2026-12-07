//! The Processes app: the current repo's defined processes, started, stopped and restarted by hand,
//! the selected one's log and what agents may do with it, and a form that defines one. A shell is
//! not a process: agents never read or type into one.

use std::collections::{HashMap, HashSet};

use detached_core::error::Error;
use detached_core::host::Op;
use detached_core::processes::{Agents, Definition, Entry};
use detached_core::secrets::{self, Profiles};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::IndexPath;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::select::SelectState;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, Entity, EntityId, FontWeight, Global,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};
use kernel::activity::Activity;
use kernel::calls::{Scope, ScopeId};
use kernel::proc::{self as procs, Edit, Proc, State};
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::workspace::Workspace;

use crate::actions::{self, Group, Registration};
use crate::dock::{self, AppSpec, DocKind};
use crate::ui::key_hints::HintClick;
use crate::ui::page::{Opt, Pick, button, labeled, muted, primary, row, select};
use crate::ui::{self, Edge, space, text, theme};
use kernel::doc::Doc;

/// The lines of the log drawn.
const SHOWN: usize = 500;

pub fn register(cx: &mut App) -> Vec<Registration> {
    dock::register_app(
        cx,
        AppSpec {
            name: "processes",
            id: "bottom.Processes",
            title: "Processes",
            action: Some("panel.processes"),
            view: |w, cx| cx.new(|cx| Processes::new(w, None, cx)).into(),
            shown: None,
        },
    );
    dock::register_doc(cx, "process", ProcessDoc);
    vec![actions::register(
        cx,
        "panel.processes",
        "Processes",
        Group::View,
        |w, cx| {
            if let Some(repo) = dock::bound_repo(cx) {
                dock::open_doc(Doc::Process { repo }, true, w, cx);
            }
        },
    )]
}

struct ProcessDoc;

#[derive(Default)]
struct RevealRun(Option<(ScopeId, String, String)>);

impl Global for RevealRun {}

pub(crate) fn show_run(repo: String, name: String, w: &mut Window, cx: &mut App) {
    let scope = Workspace::get(cx).scope().id().clone();
    cx.default_global::<RevealRun>().0 = Some((scope, repo.clone(), name));
    dock::open_doc(Doc::Process { repo }, true, w, cx);
}

pub(crate) fn embedded(repo: Option<String>, w: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Processes::new(w, repo, cx)).into()
}

impl DocKind for ProcessDoc {
    fn category(&self, _: &Doc) -> &'static str {
        "code"
    }

    fn view(&self, doc: &mut Doc, _: bool, w: &mut Window, cx: &mut App) -> AnyView {
        let repo = doc.repo().map(String::from);
        cx.new(|cx| Processes::new(w, repo, cx)).into()
    }

    fn id(&self, _: &Doc) -> SharedString {
        "doc.process".into()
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

    fn activated(&self, view: &AnyView, _: &mut Window, cx: &mut App) {
        if let Ok(view) = view.clone().downcast::<Processes>()
            && let Some((scope, repo, name)) =
                cx.try_global::<RevealRun>().and_then(|r| r.0.clone())
            && view.read(cx).scope.id() == &scope
            && view.read(cx).fixed.as_ref() == Some(&repo)
        {
            cx.default_global::<RevealRun>().0 = None;
            view.update(cx, |v, cx| {
                (v.selected, v.form) = (Some(name), None);
                cx.notify();
            });
        }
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

pub(crate) fn control(scope: &Scope, repo: String, name: String, op: Op, cx: &App) {
    let done = scope.edit_process(cx, repo, Edit::Control { name, op });
    cx.spawn(async move |cx| {
        if let Err(error) = done.await {
            cx.update(|cx| {
                Activity::global(cx).update(cx, |a, cx| a.say(error.to_string(), true, cx));
            });
        }
    })
    .detach();
}

struct Form {
    /// The definition it changes; None defines a new one.
    editing: Option<Definition>,
    name: Entity<InputState>,
    conflict: Option<String>,
    _name_changes: Subscription,
    command: Entity<InputState>,
    folder: Entity<InputState>,
    ready: Entity<InputState>,
    /// "" is no profile.
    profile: Pick,
}

struct Processes {
    fixed: Option<String>,
    scope: Scope,
    repo: Option<String>,
    defs: Option<Interest<Vec<Entry>>>,
    env_overrides: Option<Interest<[Profiles; 2]>>,
    selected: Option<String>,
    log: Option<(String, Interest<Vec<String>>)>,
    form: Option<Form>,
    error: Option<String>,
    busy: bool,
    job: u64,
    runs: HashMap<EntityId, Subscription>,
    _workspace: Subscription,
    _settings: Subscription,
    _runs: Subscription,
}

impl Processes {
    fn new(_: &mut Window, fixed: Option<String>, cx: &mut Context<Self>) -> Self {
        let mut this = Processes {
            fixed,
            scope: Workspace::get(cx).scope().clone(),
            repo: None,
            defs: None,
            env_overrides: None,
            selected: None,
            log: None,
            form: None,
            error: None,
            busy: false,
            job: 0,
            runs: HashMap::new(),
            _workspace: Workspace::observe(cx, |this: &mut Self, cx| this.follow(cx)),
            _settings: cx.observe(&Settings::global(cx), |_, _, cx| cx.notify()),
            _runs: procs::observe_runs(cx),
        };
        this.follow(cx);
        this
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let workspace = Workspace::get(cx);
        let scope = if self.fixed.is_some() {
            workspace.scope_in(self.scope.id()).unwrap_or(&self.scope)
        } else {
            workspace.scope()
        };
        let repo = self
            .fixed
            .clone()
            .or_else(|| workspace.current().map(String::from));
        let switched = self.scope.id() != scope.id();
        self.scope = scope.clone();
        if self.repo != repo || switched {
            self.defs = repo
                .as_ref()
                .map(|r| Interest::view(procs::definitions_in(cx, self.scope.clone(), r), cx));
            self.env_overrides = repo.as_ref().map(|r| {
                Interest::shared_view(kernel::secrets::overrides_in(cx, self.scope.clone(), r), cx)
            });
            (self.repo, self.selected, self.form, self.error) = (repo, None, None, None);
            self.log = None;
            self.busy = false;
            self.job += 1;
        }
        cx.notify();
    }

    /// The definitions, then each run whose definition is gone, which keeps its Stop.
    fn entries(&self, cx: &App) -> Vec<Row> {
        let defs = self.defs.as_ref().and_then(|d| d.read(cx).value.as_ref());
        let defs = defs.into_iter().flatten().map(|e: &Entry| Row {
            name: e.name.clone(),
            def: e.def.clone(),
        });
        let mut rows: Vec<Row> = defs.collect();
        let repo = self.repo.as_deref().unwrap_or_default();
        for p in procs::runs_in(cx, self.scope.id(), repo) {
            let p = p.read(cx);
            if p.running() && !rows.iter().any(|r| r.name == p.name) {
                let def = Err("Its definition is gone.".to_string());
                rows.push(Row {
                    name: p.name.clone(),
                    def,
                });
            }
        }
        rows
    }

    fn edit_process(&mut self, edit: Edit, refresh: bool, cx: &mut Context<Self>) {
        let Some(repo) = self.repo.clone() else {
            return;
        };
        if self.busy {
            return;
        }
        let select = match &edit {
            Edit::Create { name, .. } => Some(name.clone()),
            _ => None,
        };
        let task = self.scope.edit_process(cx, repo, edit);
        self.job += 1;
        let job = self.job;
        self.busy = true;
        self.error = None;
        let form = self.form.as_mut().map(|f| {
            f.conflict = None;
            f.name.entity_id()
        });
        cx.spawn(async move |this, cx| {
            let done = task.await;
            this.update(cx, |this, cx| {
                if this.job != job {
                    if let Err(error) = done {
                        Activity::global(cx).update(cx, |a, cx| a.say(error.to_string(), true, cx));
                    }
                    return;
                }
                this.busy = false;
                let same_form = this.form.as_ref().map(|f| f.name.entity_id()) == form;
                match done {
                    Ok(()) if same_form => {
                        if let Some(name) = select {
                            this.selected = Some(name);
                        }
                        this.form = None;
                    }
                    Ok(()) => {}
                    Err(Error::ProcessExists(name)) => {
                        if same_form
                            && let Some(f) = &mut this.form
                            && f.name.read(cx).value().trim() == name
                        {
                            f.conflict = Some(name);
                        }
                    }
                    Err(e) => this.error = Some(e.to_string()),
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

    fn save(&mut self, def: Definition, cx: &mut Context<Self>) {
        let name = def.name.clone();
        self.edit_process(Edit::Save { name, def }, true, cx);
    }

    fn profiles(&self, cx: &App) -> Profiles {
        let mut profiles: Profiles = Settings::in_scope(cx, self.scope.id())
            .and_then(|s| s.block(secrets::BLOCK))
            .unwrap_or_default();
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

    fn edit(&mut self, def: Option<Definition>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(d) = &def {
            self.selected = Some(d.name.clone());
        }
        let d = def.clone().unwrap_or_default();
        let mut field = |value: &str, hint: &'static str, cx: &mut Context<Self>| {
            let value = value.to_string();
            cx.new(|cx| (InputState::new(window, cx).placeholder(hint)).default_value(value))
        };
        let mut opts = vec![Opt(String::new(), "No env profile".into())];
        let mut profiles = self.profiles(cx);
        let current = d.profile.clone().unwrap_or_default();
        if !current.is_empty() {
            profiles.entry(current.clone()).or_default();
        }
        opts.extend(profiles.into_keys().map(|p| Opt(p.clone(), p.into())));
        let ix = opts.iter().position(|o| o.0 == current).map(IndexPath::new);
        let name = field(&d.name, "Name", cx);
        let name_changes = cx.subscribe(&name, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(f) = &mut this.form
                && f.conflict.take().is_some()
            {
                cx.notify();
            }
        });
        self.form = Some(Form {
            editing: def,
            name,
            conflict: None,
            _name_changes: name_changes,
            command: field(&d.command, "Command, such as npm run dev", cx),
            folder: field(&d.folder, "Folder in the repo, empty for its root", cx),
            ready: field(
                d.ready.as_deref().unwrap_or_default(),
                "Ready when a line matches, such as Local:.*http",
                cx,
            ),
            profile: cx.new(|cx| SelectState::new(opts, ix, window, cx)),
        });
        self.error = None;
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(f) = &self.form else { return };
        let text = |i: &Entity<InputState>| i.read(cx).value().trim().to_string();
        let some = |s: String| Some(s).filter(|s| !s.is_empty());
        let old = f.editing.as_ref();
        let def = Definition {
            name: old.map_or_else(|| text(&f.name), |d| d.name.clone()),
            command: text(&f.command),
            folder: text(&f.folder),
            profile: f.profile.read(cx).selected_value().cloned().and_then(some),
            ready: some(text(&f.ready)),
            agents: old.map_or(Agents::Off, |d| d.agents),
        };
        if old.is_some() {
            self.save(def, cx);
        } else {
            let name = def.name.clone();
            self.edit_process(Edit::Create { name, def }, true, cx);
        }
    }

    fn list(&self, entries: &[Row], cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let rows = entries.iter().map(|e| {
            let run = self
                .repo
                .as_ref()
                .and_then(|r| procs::get_in(cx, self.scope.id(), r, &e.name));
            let (color, said) = match (&e.def, &run) {
                (Err(why), _) => (theme(cx).warning, why.clone()),
                (Ok(_), Some(p)) => summary(p.read(cx), cx),
                (Ok(_), None) => (theme(cx).muted, "Stopped".into()),
            };
            let on = self.selected.as_ref() == Some(&e.name);
            let name = e.name.clone();
            ui::row(
                SharedString::from(format!("processes.row.{}", e.name)),
                on,
                cx,
            )
            .test_support()
            .aria_label(SharedString::from(format!("{} · {said}", e.name)))
            .h(theme::scale(px(26.)))
            .child(ui::dot(color))
            .child(div().flex_1().min_w_0().truncate().child(e.name.clone()))
            .child(
                div()
                    .flex_none()
                    .max_w(px(110.))
                    .truncate()
                    .text_size(text::small())
                    .text_color(theme(cx).muted)
                    .child(said),
            )
            .on_hint_click(cx.listener(move |this, _, _, cx| {
                (this.selected, this.form) = (Some(name.clone()), None);
                cx.notify();
            }))
        });
        let list = div()
            .id("processes.list")
            .size_full()
            .flex()
            .flex_col()
            .p(space::XS)
            .overflow_y_scroll()
            .children(rows);
        ui::pane("processes.list", Edge::Right, 240., 160., 400.)
            .border_r_1()
            .border_color(theme(cx).line)
            .child(list)
    }

    fn detail(&self, e: &Row, cx: &mut Context<Self>) -> AnyElement {
        let repo = self.repo.clone().unwrap_or_default();
        let run = procs::get_in(cx, self.scope.id(), &repo, &e.name).map(|p| p.read(cx));
        let running = run.is_some_and(Proc::running);
        let lines = if self.scope.id().is_local() {
            run.map_or(vec![], |p| shown(p.log.iter()))
        } else {
            self.log
                .as_ref()
                .and_then(|(_, log)| log.read(cx).value.as_ref())
                .map_or(vec![], |lines| shown(lines.iter()))
        };
        let def = match &e.def {
            Ok(def) => def.clone(),
            Err(why) => {
                let name = e.name.clone();
                let said = format!("{}: {why} Accept or fix it on the Sharing page.", e.name);
                return div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .p(space::MD)
                    .gap(space::SM)
                    .child(labeled("processes.untrusted", said))
                    .child(
                        row()
                            .when(running, |r| {
                                r.child(button("processes.stop", "Stop", !self.busy, cx, {
                                    move |this, _, cx| {
                                        this.edit_process(
                                            Edit::Control {
                                                name: name.clone(),
                                                op: Op::Stop,
                                            },
                                            false,
                                            cx,
                                        );
                                    }
                                }))
                            })
                            .child(button("processes.sharing", "Open Sharing", true, cx, {
                                |_, _, cx| crate::settings::open(cx, "sharing")
                            })),
                    )
                    .child(log(lines, cx))
                    .into_any_element();
            }
        };
        let said = run.map_or("Stopped".into(), |p| summary(p, cx).1);
        let name = def.name.clone();
        let opn = |op: Op| {
            let name = name.clone();
            move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                this.edit_process(
                    Edit::Control {
                        name: name.clone(),
                        op,
                    },
                    false,
                    cx,
                )
            }
        };
        let delete = name.clone();
        let edit = def.clone();
        let buttons = row()
            .when(!running, |r| {
                r.child(button(
                    "processes.start",
                    "Start",
                    !self.busy,
                    cx,
                    opn(Op::Start),
                ))
            })
            .when(running, |r| {
                r.child(button(
                    "processes.stop",
                    "Stop",
                    !self.busy,
                    cx,
                    opn(Op::Stop),
                ))
                .child(button(
                    "processes.restart",
                    "Restart",
                    !self.busy,
                    cx,
                    opn(Op::Restart),
                ))
            })
            .child(button(
                "processes.edit",
                "Edit",
                true,
                cx,
                move |this, w, cx| this.edit(Some(edit.clone()), w, cx),
            ))
            .child(button(
                "processes.delete",
                "Delete",
                !self.busy,
                cx,
                move |this, _, cx| this.edit_process(Edit::Delete(delete.clone()), true, cx),
            ));
        let (level, command) = (def.agents, def.command.clone());
        let this = cx.weak_entity();
        let agents = ui::segmented(
            "processes.agents",
            &[
                (Agents::Off, "Agents: off"),
                (Agents::Read, "Read its log"),
                (Agents::Start, "Start, stop and restart"),
            ],
            level,
            move |agents, _, cx| {
                let def = Definition {
                    agents,
                    ..def.clone()
                };
                this.update(cx, |this, cx| this.save(def, cx)).ok();
            },
            cx,
        );
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .p(space::MD)
            .gap(space::SM)
            .child(
                row()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(e.name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(theme::mono(cx))
                            .text_size(text::small())
                            .text_color(theme(cx).muted)
                            .child(command),
                    )
                    .child(labeled("processes.state", said)),
            )
            .child(buttons)
            .child(agents)
            .when(level == Agents::Start, |d| {
                d.child(
                    labeled("processes.warning", warning(e, &self.profiles(cx)))
                        .text_size(text::small())
                        .text_color(theme(cx).warning),
                )
            })
            .child(log(lines, cx))
            .into_any_element()
    }

    fn editor(&self, f: &Form, cx: &mut Context<Self>) -> AnyElement {
        let field = |state: &Entity<InputState>, id: &'static str| {
            div().flex_1().min_w_0().child(ui::input(state, cx).id(id))
        };
        let name = match &f.editing {
            Some(d) => div().child(labeled("processes.editing", d.name.clone())),
            None => div()
                .w(px(160.))
                .child(ui::input(&f.name, cx).id("processes.name")),
        };
        div()
            .id("processes.form")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .p(space::MD)
            .overflow_y_scroll()
            .child(
                row()
                    .child(name)
                    .child(field(&f.command, "processes.command")),
            )
            .when_some(f.conflict.as_ref(), |d, name| {
                let existing = self.defs.as_ref().and_then(|defs| {
                    let defs = defs.read(cx);
                    if defs.loading() || defs.error.is_some() {
                        return None;
                    }
                    let entry = defs.value.as_ref()?.iter().find(|e| &e.name == name)?;
                    entry.def.as_ref().ok().cloned()
                });
                let message =
                    format!("A process named \"{name}\" already exists. Choose another name.");
                let notice = labeled("processes.name-conflict", message)
                    .text_size(text::small())
                    .text_color(theme(cx).warning);
                d.child(
                    row()
                        .flex_wrap()
                        .child(notice)
                        .when_some(existing, |r, def| {
                            r.child(button(
                                "processes.edit-existing",
                                "Edit existing",
                                !self.busy,
                                cx,
                                move |this, w, cx| this.edit(Some(def.clone()), w, cx),
                            ))
                        }),
                )
            })
            .child(
                row()
                    .child(field(&f.folder, "processes.folder"))
                    .child(field(&f.ready, "processes.ready"))
                    .child(
                        div()
                            .w(px(180.))
                            .child(select(&f.profile, "processes.profile", cx)),
                    ),
            )
            .child(
                row()
                    .child(primary(
                        "processes.save",
                        "Save",
                        !self.busy,
                        cx,
                        |this, _, cx| this.submit(cx),
                    ))
                    .child(button(
                        "processes.cancel",
                        "Cancel",
                        true,
                        cx,
                        |this, _, cx| {
                            (this.form, this.error) = (None, None);
                            cx.notify();
                        },
                    )),
            )
            .into_any_element()
    }
}

/// A definition, or a run whose definition no longer loads.
struct Row {
    name: String,
    def: std::result::Result<Definition, String>,
}

/// The end of a run's log that is drawn.
fn shown<'a>(lines: impl ExactSizeIterator<Item = &'a String>) -> Vec<String> {
    let skip = lines.len().saturating_sub(SHOWN);
    lines.skip(skip).cloned().collect()
}

fn log(lines: Vec<String>, cx: &App) -> impl IntoElement {
    div()
        .id("processes.log")
        .test_support()
        .aria_label(SharedString::from(lines.join("\n")))
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .p(space::SM)
        .rounded(ui::radius::ITEM)
        .bg(theme(cx).code)
        .font_family(theme::mono(cx))
        .text_size(text::small())
        .children(lines.into_iter().map(|l| div().child(l)))
}

/// A run's color and state in words.
fn summary(p: &Proc, cx: &App) -> (gpui_kit::Hsla, String) {
    let t = theme(cx);
    match &p.state {
        State::Stopped => (t.muted, "Stopped".into()),
        State::Starting => (t.warning, "Starting".into()),
        State::Running if p.ready => (t.success, "Running · ready".into()),
        State::Running => (t.warning, "Running".into()),
        State::Exited(Some(0)) => (t.muted, "Exited with 0".into()),
        State::Exited(Some(c)) => (t.error, format!("Exited with {c}")),
        State::Exited(None) => (t.muted, "Stopped by a signal".into()),
        State::Failed(e) => (t.error, format!("Failed: {e}")),
    }
}

/// What letting agents start a process means.
fn warning(e: &Row, profiles: &Profiles) -> String {
    let Ok(def) = &e.def else {
        return String::new();
    };
    let with = match &def.profile {
        Some(p) => format!(
            "with the env profile {p}: {}",
            profiles
                .get(p)
                .map_or("no variables".into(), |v| v.join(", "))
        ),
        None => "with no env profile".into(),
    };
    format!(
        "This lets agents run code as you: `{}` runs repo files an agent can edit, outside its \
            sandbox, {with}. Each start by an agent shows in its chat and in Events.",
        def.command
    )
}

impl Render for Processes {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entries = self.entries(cx);
        let mut seen = HashSet::new();
        if let Some(repo) = &self.repo {
            for e in &entries {
                if let Some(p) = procs::get_in(cx, self.scope.id(), repo, &e.name) {
                    seen.insert(p.entity_id());
                    (self.runs.entry(p.entity_id()))
                        .or_insert_with(|| cx.observe(&p, |_, _, cx| cx.notify()));
                }
            }
        }
        self.runs.retain(|id, _| seen.contains(id));
        let log = self
            .repo
            .as_ref()
            .zip(self.selected.as_ref())
            .filter(|(_, name)| {
                !self.scope.id().is_local() && entries.iter().any(|e| &e.name == *name)
            });
        match log {
            Some((repo, name)) if self.log.as_ref().is_none_or(|(old, _)| old != name) => {
                let log = procs::log_in(cx, self.scope.clone(), repo, name);
                self.log = Some((name.clone(), Interest::shared_view(log, cx)));
            }
            None => self.log = None,
            _ => {}
        }
        let loading = self.defs.as_ref().map(|d| d.read(cx));
        let note = match (&self.repo, loading) {
            (None, _) => Some("Select a repository".to_string()),
            _ if self.form.is_some() => None,
            (_, Some(r)) if r.value.is_none() => {
                Some(r.error.clone().unwrap_or("Loading processes…".into()))
            }
            _ if entries.is_empty() => Some("No processes yet: New defines one.".into()),
            _ => None,
        };
        let shown = self
            .selected
            .as_ref()
            .and_then(|s| entries.iter().find(|e| &e.name == s));
        let detail = match (&self.form, shown) {
            (Some(f), _) => Some(self.editor(f, cx)),
            (None, Some(e)) => Some(self.detail(e, cx)),
            (None, None) => None,
        };
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::SM)
            .px(space::MD)
            .py(space::XS)
            .border_b_1()
            .border_color(theme(cx).line)
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Processes"),
            )
            .when_some(self.error.clone(), |b, e| {
                b.child(
                    labeled("processes.error", e)
                        .text_size(text::small())
                        .text_color(theme(cx).error),
                )
            })
            .when(self.repo.is_some(), |b| {
                b.child(button("processes.new", "New", true, cx, |this, w, cx| {
                    this.edit(None, w, cx)
                }))
            });
        div()
            .id("processes")
            .test_support()
            .flex()
            .flex_col()
            .size_full()
            .child(bar)
            .child(match note {
                Some(n) => div().p(space::MD).child(muted(n, cx)).into_any_element(),
                None => div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.list(&entries, cx))
                    .children(detail)
                    .into_any_element(),
            })
    }
}
