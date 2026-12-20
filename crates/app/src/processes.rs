//! The Processes app: the current repo's defined processes, started, stopped and restarted by hand,
//! the selected one's log and what agents may do with it, and a form that defines one. A shell is
//! not a process: agents never read or type into one.

use std::ops::Range;

use detached_core::error::Error;
use detached_core::host::Op;
use detached_core::processes::{Agents, Definition, Entry, gate, scripts::Candidate};
use detached_core::secrets::{self, Profiles};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::IndexPath;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::select::SelectState;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, Entity, EntityId, FontWeight, Global,
    InteractiveElement, IntoElement, ListHorizontalSizingBehavior, ParentElement, PromptLevel,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription,
    UniformListScrollHandle, Window, div, prelude::FluentBuilder, px, uniform_list,
};
use kernel::activity::Activity;
use kernel::calls::{Scope, ScopeId};
use kernel::proc::{self as procs, Edit, Proc, State};
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::workspace::Workspace;

use crate::actions::{self, Group, Registration};
use crate::dock::{self, AppSpec, DocKind};
use kernel::doc::Doc;
use ui::key_hints::HintClick;
use ui::page::{Opt, Pick, button, labeled, muted, primary, row, select};
use ui::{self, Edge, space, text, theme};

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
            repo: Some(|v, cx| {
                v.clone()
                    .downcast::<Processes>()
                    .ok()?
                    .read(cx)
                    .repo
                    .clone()
            }),
        },
    );
    dock::register_doc(cx, "process", ProcessDoc);
    vec![actions::register(
        cx,
        "panel.processes",
        "Processes",
        Group::View,
        |w, cx| {
            dock::with_active_repo(
                "Choose checkout for processes",
                |repo, w, cx| dock::open_doc(Doc::Process { repo }, true, w, cx),
                w,
                cx,
            );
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

impl DocKind for ProcessDoc {
    fn category(&self, _: &Doc) -> &'static str {
        "code"
    }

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
    kernel::spawn(cx, async move |cx| {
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
    _input_changes: Vec<Subscription>,
    command: Entity<InputState>,
    folder: Entity<InputState>,
    ready: Entity<InputState>,
    /// "" is no profile.
    profile: Pick,
}

struct Processes {
    fixed: Option<String>,
    repo_scope: ui::RepoScope,
    scope: Scope,
    repo: Option<String>,
    defs: Option<Interest<Vec<Entry>>>,
    scripts: Option<Interest<Vec<Candidate>>>,
    preview: Option<Candidate>,
    env_overrides: Option<Interest<[Profiles; 2]>>,
    selected: Option<String>,
    log: Option<(String, Interest<Vec<String>>)>,
    log_scroll: UniformListScrollHandle,
    log_target: Option<(ScopeId, String, String)>,
    form: Option<Form>,
    error: Option<String>,
    busy: bool,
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
            repo_scope: ui::RepoScope::Follow,
            scope: Workspace::get(cx).scope().clone(),
            repo: None,
            defs: None,
            scripts: None,
            preview: None,
            env_overrides: None,
            selected: None,
            log: None,
            log_scroll: UniformListScrollHandle::new(),
            log_target: None,
            form: None,
            error: None,
            busy: false,
            job: 0,
            watched_log: None,
            _workspace: Workspace::observe(cx, |this: &mut Self, cx| this.follow(cx)),
            _settings: cx.observe(&Settings::global(cx), |_, _, cx| cx.notify()),
            _runs: procs::observe_runs(cx),
        };
        this.follow(cx);
        this
    }

    fn set_repo_scope(&mut self, scope: ui::RepoScope, cx: &mut Context<Self>) {
        if self.fixed.is_none() && self.repo_scope != scope {
            self.repo_scope = scope;
            self.follow(cx);
        }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let workspace = Workspace::get(cx);
        let scope = if self.fixed.is_some() {
            workspace.scope_in(self.scope.id()).unwrap_or(&self.scope)
        } else {
            workspace.scope()
        };
        let switched = self.scope.id() != scope.id();
        if switched && self.fixed.is_none() {
            self.repo_scope = ui::RepoScope::Follow;
        }
        let repo = self
            .fixed
            .clone()
            .or_else(|| self.repo_scope.resolve(workspace).map(String::from));
        self.scope = scope.clone();
        if self.repo != repo || switched {
            self.defs = repo
                .as_ref()
                .map(|r| Interest::view(procs::definitions_in(cx, self.scope.clone(), r), cx));
            self.env_overrides = repo.as_ref().map(|r| {
                Interest::shared_view(kernel::secrets::overrides_in(cx, self.scope.clone(), r), cx)
            });
            (self.repo, self.selected, self.form, self.error) = (repo, None, None, None);
            (self.scripts, self.preview) = (None, None);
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
        let deleting = match &edit {
            Edit::Delete(name) => Some(name.clone()),
            _ => None,
        };
        let task = self.scope.edit_process(cx, repo.clone(), edit);
        self.job += 1;
        let job = self.job;
        self.busy = true;
        self.error = None;
        let form = self.form.as_mut().map(|f| {
            f.conflict = None;
            f.name.entity_id()
        });
        kernel::spawn_entity(cx, async move |this, cx| {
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
                    Err(Error::ProcessExists(name)) if same_form && this.form.is_some() => {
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
        self.preview = None;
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
        let name = field(&d.name, "Example: web", cx);
        let command = field(&d.command, "Example: npm run dev", cx);
        let folder = field(&d.folder, "Repository root", cx);
        let ready = field(
            d.ready.as_deref().unwrap_or_default(),
            "Example: Local:.*http",
            cx,
        );
        let conflict = cx.subscribe(&name, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                if let Some(f) = &mut this.form {
                    f.conflict = None;
                }
                cx.notify();
            }
        });
        let command_changes = cx.subscribe(&command, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        self.form = Some(Form {
            editing: def,
            name,
            conflict: None,
            _input_changes: vec![conflict, command_changes],
            command,
            folder,
            ready,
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
                this.preview = None;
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
            .named("Process list divider")
            .border_r_1()
            .border_color(theme(cx).line)
            .child(list)
    }

    fn confirm_delete(&self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repo) = self.repo.clone() else {
            return;
        };
        let scope = self.scope.id().clone();
        let running =
            procs::get_in(cx, &scope, &repo, &name).is_some_and(|proc| proc.read(cx).running());
        let action = if running { "Stop and delete" } else { "Delete" };
        let label = format!("{action} {name}");
        let repository = format!("Repository: {repo}");
        let prompt = window.prompt(
            PromptLevel::Warning,
            &format!("{label}?"),
            Some(&repository),
            &[action, "Cancel"],
            cx,
        );
        let this = cx.weak_entity();
        crate::spawn_window(window, cx, async move |cx| {
            if matches!(prompt.await, Ok(0)) {
                let _ = cx.update(|_, cx| {
                    let _ = this.update(cx, |this, cx| {
                        if this.scope.id() == &scope && this.repo.as_ref() == Some(&repo) {
                            this.edit_process(Edit::Delete(name), true, cx);
                        }
                    });
                });
            }
        })
        .detach();
    }

    fn process_log(&self, run: Option<&Proc>, window: &Window, cx: &Context<Self>) -> AnyElement {
        let remote = self.log.as_ref().map(|(_, log)| log.read(cx));
        let line_count = if self.scope.id().is_local() {
            run.map_or(0, |p| p.log.len())
        } else {
            remote
                .and_then(|log| log.value.as_ref())
                .map_or(0, Vec::len)
        };
        let shown_count = line_count.min(SHOWN);
        let start = line_count - shown_count;
        let a11y = window.is_a11y_active() || cx.is_test();
        let (widest, a11y_label) = if shown_count == 0 {
            (0, None)
        } else if self.scope.id().is_local() {
            run.map_or((0, None), |p| log_meta(p.log.iter().skip(start), a11y))
        } else {
            remote
                .and_then(|log| log.value.as_ref())
                .map_or((0, None), |lines| log_meta(lines[start..].iter(), a11y))
        };
        let loading = !self.scope.id().is_local() && remote.is_none_or(|r| r.loading());
        let failure = remote.and_then(|r| r.error.as_ref());
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(space::SM)
            .when_some(failure, |d, failure| {
                d.child(
                    row()
                        .flex_wrap()
                        .child(labeled(
                            "processes.log.error",
                            format!("Could not read the host log: {failure}"),
                        ))
                        .child(button(
                            "processes.log.retry",
                            "Retry",
                            !loading,
                            cx,
                            |this, _, cx| {
                                if let Some((_, log)) = &this.log {
                                    log.refresh(cx);
                                }
                            },
                        )),
                )
            })
            .when(loading, |d| d.child(muted("Loading process log…", cx)))
            .when(line_count == 0 && !loading && failure.is_none(), |d| {
                d.child(muted("No process output yet.", cx))
            })
            .when(line_count > SHOWN, |d| {
                d.child(muted(
                    format!(
                        "Last {SHOWN} lines · {} earlier lines are available",
                        line_count - SHOWN,
                    ),
                    cx,
                ))
                .child(button(
                    "processes.log.older",
                    "Copy available log",
                    true,
                    cx,
                    |this, _, cx| {
                        let lines = if this.scope.id().is_local() {
                            this.repo
                                .as_ref()
                                .zip(this.selected.as_ref())
                                .and_then(|(repo, name)| {
                                    procs::get_in(cx, this.scope.id(), repo, name)
                                })
                                .map(|run| run.read(cx).log.iter().cloned().collect::<Vec<_>>())
                        } else {
                            this.log
                                .as_ref()
                                .and_then(|(_, r)| r.read(cx).value.clone())
                        };
                        if let Some(lines) = lines {
                            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                                lines.join("\n"),
                            ));
                        }
                    },
                ))
            })
            .when(shown_count > 0, |d| {
                d.child(self.log_view(shown_count, widest, a11y_label, cx))
            })
            .into_any_element()
    }

    fn log_view(
        &self,
        count: usize,
        widest: usize,
        a11y_label: Option<SharedString>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let row = cx.processor(|this, range: Range<usize>, _, cx| {
            let local_log = this
                .scope
                .id()
                .is_local()
                .then(|| {
                    this.repo
                        .as_ref()
                        .zip(this.selected.as_ref())
                        .and_then(|(repo, name)| procs::get_in(cx, this.scope.id(), repo, name))
                })
                .flatten()
                .map(|p| p.read(cx));
            let remote_log = (!this.scope.id().is_local())
                .then(|| {
                    this.log
                        .as_ref()
                        .and_then(|(_, r)| r.read(cx).value.as_ref())
                })
                .flatten();
            range
                .map(|ix| {
                    let line = if let Some(p) = local_log {
                        let start = p.log.len().saturating_sub(SHOWN);
                        p.log.get(start + ix).cloned().unwrap_or_default()
                    } else if let Some(lines) = remote_log {
                        let start = lines.len().saturating_sub(SHOWN);
                        lines.get(start + ix).cloned().unwrap_or_default()
                    } else {
                        String::new()
                    };
                    div()
                        .id(("processes.log.line", ix))
                        .test_support()
                        .h(theme::rail::meta_row())
                        .whitespace_nowrap()
                        .child(line)
                })
                .collect::<Vec<_>>()
        });
        let lines = uniform_list("processes.log.lines", count, row)
            .track_scroll(&self.log_scroll)
            .with_width_from_item(Some(widest))
            .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
            .size_full()
            .font_family(theme::mono(cx))
            .text_size(text::small())
            .line_height(theme::rail::meta_row());
        div()
            .id("processes.log")
            .test_support()
            .when_some(a11y_label, |d, label| d.aria_label(label))
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .p(space::SM)
            .rounded(ui::radius::ITEM)
            .bg(theme(cx).code)
            .child(lines)
    }

    fn detail(&self, e: &Row, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let repo = self.repo.clone().unwrap_or_default();
        let run = procs::get_in(cx, self.scope.id(), &repo, &e.name).map(|p| p.read(cx));
        let running = run.is_some_and(Proc::running);
        let def = match &e.def {
            Ok(def) => def.clone(),
            Err(why) => {
                let name = e.name.clone();
                let said = if e.name == gate::NAME {
                    format!("Gate unavailable. {why}")
                } else {
                    format!("{}: {why} Accept or fix it on the Sharing page.", e.name)
                };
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
                            .child(button(
                                "processes.sharing",
                                "Open Sharing",
                                self.scope.id() == Workspace::get(cx).scope().id(),
                                cx,
                                move |_, _, cx| {
                                    crate::settings::open_repo(cx, "sharing", repo.clone());
                                },
                            )),
                    )
                    .child(self.process_log(run, window, cx))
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
        let delete_label = if running {
            "Stop & delete…"
        } else {
            "Delete…"
        };
        let delete_tip = if running {
            format!("Stop and delete {name}…")
        } else {
            format!("Delete {name}…")
        };
        let delete_button =
            ui::titled(ui::button("processes.delete", delete_label, cx), delete_tip)
                .when(self.busy, |b| b.opacity(0.5))
                .when(!self.busy, |b| {
                    b.tab_index(0)
                        .on_hint_click(cx.listener(move |this, _, window, cx| {
                            this.confirm_delete(delete.clone(), window, cx);
                        }))
                });
        let edit = def.clone();
        let buttons = row()
            .flex_wrap()
            .child(if running {
                button("processes.stop", "Stop", !self.busy, cx, opn(Op::Stop))
            } else {
                button("processes.start", "Start", !self.busy, cx, opn(Op::Start))
            })
            .child(button(
                "processes.restart",
                "Restart",
                running && !self.busy,
                cx,
                opn(Op::Restart),
            ))
            .child(button(
                "processes.edit",
                "Edit",
                true,
                cx,
                move |this, w, cx| this.edit(Some(edit.clone()), w, cx),
            ))
            .child(ui::disabled(delete_button, self.busy).test_support());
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
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .id("processes.detail.name")
                            .min_w_0()
                            .max_w(theme::processes::name_max())
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .tooltip({
                                let tip = e.name.clone();
                                move |w, cx| Tooltip::new(tip.clone()).build(w, cx)
                            })
                            .test_support()
                            .aria_label(e.name.clone())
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
                    .child(
                        div()
                            .id("processes.state")
                            .min_w_0()
                            .max_w(theme::processes::name_max())
                            .truncate()
                            .tooltip({
                                let tip = said.clone();
                                move |w, cx| Tooltip::new(tip.clone()).build(w, cx)
                            })
                            .test_support()
                            .aria_label(said.clone())
                            .child(said),
                    ),
            )
            .child(buttons)
            .child(agents)
            .when(e.name == gate::NAME && level != Agents::Start, |d| {
                d.child(muted(
                    "Gate is unavailable to agents. It needs Start access to check.",
                    cx,
                ))
            })
            .child(
                labeled("processes.warning", warning(e, &self.profiles(cx)))
                    .text_size(text::small())
                    .text_color(if level == Agents::Start {
                        theme(cx).warning
                    } else {
                        theme(cx).muted
                    }),
            )
            .child(self.process_log(run, window, cx))
            .into_any_element()
    }

    fn check_setup(&self, empty: bool, repo: &str, cx: &mut Context<Self>) -> AnyElement {
        let body = div()
            .flex()
            .flex_col()
            .gap(space::SM)
            .p(space::MD)
            .when(empty, |d| {
                d.child(labeled("processes.empty", "No processes defined."))
            })
            .child(labeled(
                "processes.check.missing",
                "Gate unavailable. Define a process named check.",
            ))
            .child(muted(repo.to_owned(), cx));
        let wrap = |body: gpui_kit::Div, footer: Option<AnyElement>, cx: &App| {
            div()
                .id("processes.check.setup")
                .test_support()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .child(ui::pinned(body, footer, cx))
                .into_any_element()
        };
        if let Some(candidate) = &self.preview {
            let cwd = std::path::Path::new(repo).join(&candidate.folder);
            let candidate = candidate.clone();
            let body = body
                .child(
                    labeled("processes.check.command", candidate.command.clone())
                        .font_family(theme::mono(cx)),
                )
                .child(labeled(
                    "processes.check.folder",
                    format!("Working directory · {}", cwd.display()),
                ))
                .child(labeled(
                    "processes.check.script",
                    format!("Package script · {}", candidate.script),
                ))
                .child(muted(
                    "Saving grants agents Start access to this command on a trusted checkout.",
                    cx,
                ));
            let footer = row()
                .flex_wrap()
                .justify_end()
                .px(space::MD)
                .py(space::SM)
                .child(button(
                    "processes.check.save",
                    "Define check",
                    !self.busy,
                    cx,
                    move |this, _, cx| {
                        this.selected = Some(gate::NAME.into());
                        this.edit_process(Edit::CreateCheck(candidate.clone()), true, cx);
                    },
                ))
                .child(button(
                    "processes.check.cancel",
                    "Cancel",
                    !self.busy,
                    cx,
                    |this, _, cx| {
                        this.preview = None;
                        this.error = None;
                        cx.notify();
                    },
                ))
                .into_any_element();
            return wrap(body, Some(footer), cx);
        }
        let scripts = self.scripts.as_ref().map(|s| s.read(cx));
        if let Some(why) = scripts.and_then(|s| s.error.as_ref()) {
            return wrap(
                body.child(muted(format!("Could not read package scripts: {why}"), cx)),
                None,
                cx,
            );
        }
        let Some(scripts) = scripts.and_then(|s| s.value.as_ref()) else {
            return wrap(body.child(muted("Reading package scripts…", cx)), None, cx);
        };
        if scripts.is_empty() {
            return wrap(
                body.child(muted(
                    "No check command to suggest from package.json. Use New to enter a command.",
                    cx,
                )),
                None,
                cx,
            );
        }
        let body = body.children(scripts.iter().enumerate().map(|(i, candidate)| {
            let folder = if candidate.folder.is_empty() {
                "."
            } else {
                &candidate.folder
            };
            let label = format!("{} · {folder}", candidate.command);
            let tip = label.clone();
            let candidate = candidate.clone();
            row()
                .min_w_0()
                .child(
                    div()
                        .id(("processes.check.candidate", i))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(theme::mono(cx))
                        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                        .test_support()
                        .aria_label(label.clone())
                        .child(label),
                )
                .child(button(
                    ("processes.check.preview", i),
                    "Preview",
                    !self.busy,
                    cx,
                    move |this, _, cx| {
                        this.preview = Some(candidate.clone());
                        cx.notify();
                    },
                ))
        }));
        wrap(body, None, cx)
    }

    fn editor(&self, f: &Form, cx: &mut Context<Self>) -> AnyElement {
        let field = |state: &Entity<InputState>, id: &'static str, label: &'static str| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(space::XS)
                .child(muted(label, cx))
                .child(ui::input(state, cx).id(id))
        };
        let valid = !f.command.read(cx).value().trim().is_empty()
            && (f.editing.is_some() || !f.name.read(cx).value().trim().is_empty());
        let name = match &f.editing {
            Some(d) => div().child(labeled("processes.editing", d.name.clone())),
            None => field(&f.name, "processes.name", "Name"),
        };
        let body = div()
            .flex()
            .flex_col()
            .p(space::MD)
            .gap(space::MD)
            .child(
                row()
                    .child(name)
                    .child(field(&f.command, "processes.command", "Command")),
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
                    .child(field(&f.folder, "processes.folder", "Folder"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(space::XS)
                            .w(px(180.))
                            .child(muted("Environment profile", cx))
                            .child(select(&f.profile, "processes.profile", cx)),
                    ),
            )
            .child(field(&f.ready, "processes.ready", "Readiness pattern"))
            .child(muted(
                "Optional regular expression. The process is ready when an output line matches it.",
                cx,
            ));
        let footer = row()
            .flex_wrap()
            .justify_end()
            .px(space::MD)
            .py(space::SM)
            .child(primary(
                "processes.save",
                "Save",
                valid && !self.busy,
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
            ))
            .into_any_element();
        div()
            .id("processes.form")
            .test_support()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(ui::pinned(body, footer, cx))
            .into_any_element()
    }
}

/// A definition, or a run whose definition no longer loads.
struct Row {
    name: String,
    def: std::result::Result<Definition, String>,
}

/// The widest visible line index and, when a11y asks for it, the joined log text.
fn log_meta<'a>(
    lines: impl Iterator<Item = &'a String>,
    a11y: bool,
) -> (usize, Option<SharedString>) {
    let mut widest = (0usize, 0usize);
    let mut joined = a11y.then(String::new);
    for (i, line) in lines.enumerate() {
        if line.len() > widest.1 {
            widest = (i, line.len());
        }
        if let Some(buf) = &mut joined {
            if i > 0 {
                buf.push('\n');
            }
            buf.push_str(line);
        }
    }
    (widest.0, joined.map(SharedString::from))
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
        "Start access lets agents run code as you: `{}` runs repo files an agent can edit, \
            outside its sandbox, {with}. Each start by an agent shows in its chat and in Events.",
        def.command
    )
}

impl Render for Processes {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entries = self.entries(cx);
        let watched = self
            .scope
            .id()
            .is_local()
            .then(|| self.repo.as_deref().zip(self.selected.as_deref()))
            .flatten()
            .and_then(|(repo, name)| procs::get_in(cx, self.scope.id(), repo, name));
        match watched {
            Some(p) if self.watched_log.as_ref().map(|(id, _)| *id) != Some(p.entity_id()) => {
                self.watched_log = Some((p.entity_id(), cx.observe(&p, |_, _, cx| cx.notify())));
            }
            None => self.watched_log = None,
            _ => {}
        }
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
        let defs = self.defs.as_ref().map(|d| d.read(cx));
        let load_error = defs.and_then(|r| r.error.clone());
        let loaded = defs.and_then(|r| r.value.as_ref());
        let missing = load_error.is_none()
            && loaded.is_some_and(|defs| !defs.iter().any(|e| e.name == gate::NAME));
        let loading = loaded.is_none() && load_error.is_none();
        let shown = self
            .selected
            .as_ref()
            .and_then(|s| entries.iter().find(|e| &e.name == s));
        if !missing {
            (self.scripts, self.preview) = (None, None);
        } else if self.scripts.is_none()
            && self.form.is_none()
            && shown.is_none()
            && let Some(repo) = &self.repo
        {
            let scripts = procs::check_scripts(cx, self.scope.clone(), repo);
            self.scripts = Some(Interest::shared_view(scripts, cx));
        }
        let log_target = self
            .repo
            .clone()
            .zip(self.selected.clone())
            .map(|(repo, name)| (self.scope.id().clone(), repo, name));
        if log_target != self.log_target {
            self.log_target = log_target;
            self.log_scroll = UniformListScrollHandle::new();
        }
        let detail = match (&self.form, shown) {
            (Some(f), _) => Some(self.editor(f, cx)),
            (None, Some(e)) => Some(self.detail(e, window, cx)),
            (None, None) if missing => self
                .repo
                .as_ref()
                .map(|repo| self.check_setup(entries.is_empty(), repo, cx)),
            (None, None) if self.repo.is_none() || loading => {
                let note = if self.repo.is_none() {
                    "Select a repository"
                } else {
                    "Loading processes…"
                };
                Some(div().p(space::MD).child(muted(note, cx)).into_any_element())
            }
            (None, None) => None,
        };
        let picker = self
            .fixed
            .is_none()
            .then(|| {
                let entity = cx.entity();
                ui::repo_picker(
                    "processes.repo",
                    &self.repo_scope,
                    false,
                    move |next, _, cx| {
                        entity.update(cx, |this, cx| this.set_repo_scope(next, cx));
                    },
                    window,
                    cx,
                )
            })
            .flatten();
        let bar = div()
            .id("processes.bar")
            .test_support()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::SM)
            .px(space::MD)
            .py(space::XS)
            .border_b_1()
            .border_color(theme(cx).line)
            .overflow_hidden()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Processes"),
            )
            .children(picker)
            .when(missing && shown.is_some() && self.form.is_none(), |b| {
                b.child(button(
                    "processes.check.show",
                    "Set up gate",
                    true,
                    cx,
                    |this, _, cx| {
                        this.selected = None;
                        cx.notify();
                    },
                ))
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
            .when_some(self.error.clone(), |d, e| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .min_w_0()
                        .px(space::MD)
                        .py(space::XS)
                        .border_b_1()
                        .border_color(theme(cx).line)
                        .child(
                            labeled("processes.error", e)
                                .flex_1()
                                .min_w_0()
                                .text_size(text::small())
                                .text_color(theme(cx).error),
                        ),
                )
            })
            .when_some(load_error, |d, why| {
                let msg = format!("Could not load processes: {why}");
                let tip = msg.clone();
                d.child(
                    row()
                        .min_w_0()
                        .px(space::MD)
                        .py(space::XS)
                        .child(
                            div()
                                .id("processes.load.error")
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(theme(cx).error)
                                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                                .test_support()
                                .aria_label(msg.clone())
                                .child(msg),
                        )
                        .child(button(
                            "processes.retry",
                            "Retry",
                            true,
                            cx,
                            |this, _, cx| {
                                if let Some(defs) = &this.defs {
                                    defs.refresh(cx);
                                }
                            },
                        )),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .when(!entries.is_empty(), |d| d.child(self.list(&entries, cx)))
                    .children(detail),
            )
    }
}
