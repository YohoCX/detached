use std::path::PathBuf;

use detached_core::error::Error;
use detached_core::plugins::{Plugin, Row, State, Tab};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement,
    ParentElement, PromptLevel, Role, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder,
};
use kernel::blocking;
use kernel::calls::{HostedPty, Machine, Scope, ScopeId, WriteOutcome};
use kernel::doc::Doc;
use kernel::plugins::TabRef;
use kernel::resource::Interest;
use kernel::workspace::Workspace;

use crate::actions::{self, Registration};
use crate::dock::DocKind;
use crate::terminal;
use ui::key_hints::HintClick;
use ui::{self, page, space, theme};

pub(super) struct Docs;

impl DocKind for Docs {
    fn view(&self, doc: &mut Doc, readonly: bool, window: &mut Window, cx: &mut App) -> AnyView {
        let Doc::Plugin {
            workspace,
            plugin,
            tab,
            cwd,
        } = doc.clone()
        else {
            unreachable!();
        };
        let w = Workspace::get(cx);
        let id = ScopeId {
            machine: w.scope().id().machine.clone(),
            workspace,
        };
        let scope = if id.is_local() {
            Scope::local(id.workspace.clone())
        } else {
            w.scope_in(&id).unwrap_or_else(|| w.scope()).clone()
        };
        if tab == super::LOG_GLOBAL || tab == super::LOG_WORKSPACE {
            let plugin_scope = if tab == super::LOG_GLOBAL {
                detached_core::plugins::Scope::Global
            } else {
                detached_core::plugins::Scope::Workspace(id.workspace)
            };
            return super::log_tab::view(scope, plugin_scope, plugin, cx);
        }
        let readonly = readonly || !scope.id().is_local() && scope.id().workspace != id.workspace;
        cx.new(|cx| {
            let list = Interest::shared_view(kernel::plugins::list(cx, scope.clone()), cx);
            let sub = cx.observe_in(list.resource(), window, |v: &mut View, _, window, cx| {
                v.sync(window, cx);
            });
            let repo_scope = if cwd.is_empty() {
                ui::RepoScope::Follow
            } else {
                ui::RepoScope::Pinned(cwd.clone())
            };
            let mut view = View {
                doc: doc.clone(),
                scope,
                plugin,
                tab,
                cwd,
                repo_scope,
                readonly,
                list,
                current: None,
                rows: None,
                selected: None,
                terminal: None,
                hosted: None,
                launch: 0,
                error: None,
                busy: false,
                actions: vec![],
                _sub: sub,
            };
            view.sync(window, cx);
            view
        })
        .into()
    }

    fn id(&self, doc: &Doc) -> SharedString {
        let Doc::Plugin {
            plugin, tab, cwd, ..
        } = doc
        else {
            unreachable!()
        };
        if cwd.is_empty() {
            format!("doc.plugin.{plugin}.{tab}").into()
        } else {
            format!("doc.plugin.{plugin}.{tab}.{cwd}").into()
        }
    }

    fn title(&self, doc: &Doc, view: Option<&AnyView>, cx: &App) -> SharedString {
        let Doc::Plugin {
            plugin, tab, cwd, ..
        } = doc
        else {
            unreachable!()
        };
        if tab == super::LOG_GLOBAL || tab == super::LOG_WORKSPACE {
            return view
                .and_then(|v| v.clone().downcast::<super::log_tab::LogView>().ok())
                .map_or_else(|| format!("{plugin} · Logs"), |v| v.read(cx).title(cx))
                .into();
        }
        let view = view.and_then(|v| v.clone().downcast::<View>().ok());
        let name = view
            .as_ref()
            .and_then(|v| v.read(cx).current.as_ref())
            .map_or(tab.as_str(), |(_, t)| t.title.as_str());
        let cwd = view
            .as_ref()
            .map(|v| v.read(cx).cwd.as_str())
            .unwrap_or(cwd.as_str());
        let w = Workspace::get(cx);
        if w.session_repos().len() >= 2 && !cwd.is_empty() {
            format!("{name} · {}", w.name_of(cwd)).into()
        } else {
            name.to_owned().into()
        }
    }

    fn repo(&self, view: &AnyView, cx: &App) -> Option<String> {
        let cwd = view.clone().downcast::<View>().ok()?.read(cx).cwd.clone();
        (!cwd.is_empty()).then_some(cwd)
    }

    fn category(&self, _: &Doc) -> &'static str {
        "code"
    }

    fn activated(&self, view: &AnyView, window: &mut Window, cx: &mut App) {
        if let Ok(v) = view.clone().downcast::<View>() {
            actions::raise(&v.read(cx).actions, cx);
        }
        if let Some(focus) = self.input_focus(view, cx) {
            window.focus(&focus, cx);
        }
    }

    fn input_focus(&self, view: &AnyView, cx: &App) -> Option<FocusHandle> {
        let v = view.clone().downcast::<View>().ok()?;
        Some(v.read(cx).terminal.as_ref()?.read(cx).focus.clone())
    }

    fn removed(&self, view: &AnyView, window: &mut Window, cx: &mut App) {
        if let Ok(view) = view.clone().downcast::<View>() {
            window.defer(cx, move |_, cx| {
                view.update(cx, |v, cx| {
                    v.readonly = true;
                    v.stop_tui(cx);
                    v.actions.clear();
                    v.rows = None;
                });
            });
        } else if let Ok(view) = view.clone().downcast::<super::log_tab::LogView>() {
            window.defer(cx, move |_, cx| {
                view.update(cx, |v, _| v.detach());
            });
        }
    }
}

struct View {
    doc: Doc,
    scope: Scope,
    plugin: String,
    tab: String,
    cwd: String,
    repo_scope: ui::RepoScope,
    readonly: bool,
    list: Interest<Vec<Plugin>>,
    current: Option<(Plugin, Tab)>,
    rows: Option<Interest<Vec<Row>>>,
    selected: Option<Row>,
    terminal: Option<Entity<terminal::Session>>,
    hosted: Option<HostedPty>,
    launch: u64,
    error: Option<String>,
    busy: bool,
    actions: Vec<Registration>,
    _sub: Subscription,
}

pub(super) fn open_tuis(plugin: &Plugin, machine: &Machine, cx: &App) -> Vec<String> {
    let workspace = Workspace::get(cx);
    let mut titles: Vec<_> = crate::dock::open_views(cx)
        .into_iter()
        .filter_map(|(session, view)| {
            let view = view.downcast::<View>().ok()?;
            let view = view.read(cx);
            let (current, tab) = view.current.as_ref()?;
            if &view.scope.id().machine != machine
                || current.dir != plugin.dir
                || current.scope != plugin.scope
                || view.terminal.is_none()
            {
                return None;
            }
            let session = match session.as_deref() {
                None | Some(detached_core::sessions::MAIN) => "Main checkouts",
                Some(id) => workspace
                    .sessions_in(view.scope.id())
                    .iter()
                    .find(|session| session.id == id)
                    .map_or(id, |session| session.name.as_str()),
            };
            Some(format!("{} · session {session} · {}", tab.title, view.cwd))
        })
        .collect();
    titles.sort();
    titles.dedup();
    titles
}

impl View {
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        let list = self.list.read(cx);
        let all = list.value.as_deref().unwrap_or_default();
        let active = all
            .iter()
            .find(|p| !p.shadowed && p.manifest.id == self.plugin);
        if let Some(p) = active
            && p.state == State::Consent
            && self.terminal.is_some()
            && self
                .current
                .as_ref()
                .is_some_and(|(old, _)| old.scope == p.scope)
        {
            return;
        }
        let active = active.and_then(|p| {
            p.require_on().ok()?;
            let t = p.manifest.tabs.iter().find(|t| t.id == self.tab)?;
            Some((p.clone(), t.clone()))
        });
        if let (Some((p, _)), Some((old, _))) = (&active, &self.current)
            && p.hash == old.hash
            && p.scope == old.scope
        {
            return;
        }
        self.rows = None;
        self.stop_tui(cx);
        self.selected = None;
        self.actions.clear();
        self.current = active;
        self.error = None;
        let Some((p, tab)) = &self.current else {
            cx.notify();
            return;
        };
        if tab.tui.is_some() {
            self.start_tui(window, cx);
        } else {
            let rows = kernel::plugins::rows(cx, self.scope.clone(), self.target(p));
            self.rows = Some(Interest::view(rows, cx));
            self.actions = tab
                .actions
                .iter()
                .map(|action| {
                    let this = cx.weak_entity();
                    let id = action.id.clone();
                    actions::register_plugin(
                        cx,
                        &format!("plugin.{}.{}.{}", p.manifest.id, tab.id, id),
                        &action.title,
                        move |window, cx| {
                            let _ = this.update(cx, |v, cx| {
                                if v.shown(cx) {
                                    v.act(&id, window, cx);
                                } else {
                                    super::say("Open the plugin tab first".into(), false, cx);
                                }
                            });
                        },
                    )
                })
                .collect();
        }
        cx.notify();
    }

    fn switch_cwd(&mut self, cwd: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.cwd == cwd || self.readonly {
            return;
        }
        self.cwd = cwd.clone();
        self.repo_scope = ui::RepoScope::Pinned(cwd);
        self.selected = None;
        self.error = None;
        if let Some((p, tab)) = self.current.clone() {
            if tab.tui.is_some() {
                self.stop_tui(cx);
                self.start_tui(window, cx);
            } else {
                let rows = kernel::plugins::rows(cx, self.scope.clone(), self.target(&p));
                self.rows = Some(Interest::view(rows, cx));
            }
        }
        cx.notify();
    }

    fn target(&self, plugin: &Plugin) -> TabRef {
        TabRef {
            install: plugin.into(),
            tab: self.tab.clone(),
            cwd: self.cwd.clone(),
        }
    }

    fn shown(&self, cx: &App) -> bool {
        let workspace = Workspace::get(cx);
        workspace.scope().id() == self.scope.id() && workspace.shown() == Some(&self.doc)
    }

    fn stop_tui(&mut self, cx: &App) {
        self.launch += 1;
        self.terminal = None;
        if let Some(pty) = self.hosted.take() {
            self.scope.close_pty(cx, &pty).detach();
        }
    }

    fn attach(
        &mut self,
        session: Entity<terminal::Session>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.shown(cx) {
            window.focus(&session.read(cx).focus.clone(), cx);
        }
        self.terminal = Some(session);
        cx.notify();
    }

    fn launch_failed(&mut self, error: Error, cx: &mut Context<Self>) {
        self.error = Some(error.to_string());
        self.list.refresh(cx);
        cx.notify();
    }

    fn start_tui(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((plugin, _)) = &self.current else {
            return;
        };
        let tab = self.target(plugin);
        let launch = self.launch;
        let scope = self.scope.clone();
        if scope.id().is_local() {
            let core = kernel::core(cx).clone();
            let ptys = kernel::pty::Ptys::get(cx);
            let workspace = scope.id().workspace.clone();
            let task = blocking::run(cx, move || {
                tab.with_tui(&core, &workspace, |spec| {
                    terminal::start_plugin(ptys, workspace.clone(), spec).map_err(Error::from)
                })
            });
            cx.spawn_in(window, async move |view, cx| {
                let result = task.await;
                let _ = view.update_in(cx, |v, window, cx| {
                    if v.launch != launch {
                        return;
                    }
                    match result {
                        Ok(started) => {
                            let session = terminal::plugin(started, cx);
                            v.attach(session, window, cx);
                        }
                        Err(error) => v.launch_failed(error, cx),
                    }
                });
            })
            .detach();
            return;
        }
        let task = scope.open_plugin_tui(cx, tab);
        cx.spawn_in(window, async move |view, cx| {
            let result = match task.await {
                WriteOutcome::Confirmed(pty) => Ok(pty),
                WriteOutcome::Refused(error) => Err(error),
                WriteOutcome::Unknown => Err(Error::Other(
                    "The host did not confirm whether the TUI opened".into(),
                )),
            };
            let pty = result.as_ref().ok().cloned();
            let attached = view.update_in(cx, |v, window, cx| {
                if v.launch != launch {
                    return false;
                }
                let result = result.and_then(|pty| {
                    let session = terminal::hosted_plugin(
                        PathBuf::from(&v.cwd),
                        scope.clone(),
                        pty.clone(),
                        cx,
                    )?;
                    v.hosted = Some(pty);
                    Ok(session)
                });
                match result {
                    Ok(session) => {
                        v.attach(session, window, cx);
                        true
                    }
                    Err(error) => {
                        v.launch_failed(error, cx);
                        false
                    }
                }
            });
            if !matches!(attached, Ok(true))
                && let Some(pty) = pty
            {
                let done = cx.update(|_, cx| scope.close_pty(cx, &pty));
                if let Ok(done) = done {
                    done.await;
                }
            }
        })
        .detach();
    }

    fn selected(&self, cx: &App) -> Option<&Row> {
        let row = self.selected.as_ref()?;
        let rows = self.rows.as_ref()?.read(cx);
        (rows.error.is_none() && !rows.loading() && rows.value.as_ref()?.contains(row))
            .then_some(row)
    }

    fn act(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((p, tab)) = &self.current else {
            return;
        };
        let Some(action) = tab.actions.iter().find(|a| a.id == id) else {
            return;
        };
        if self.busy {
            return;
        }
        let row = self.selected(cx).cloned();
        if action.needs_row() && row.is_none() {
            super::say("Select a row first".into(), false, cx);
            return;
        }
        let target = row
            .as_ref()
            .filter(|_| action.needs_row())
            .map(|row| row_label(row, &tab.columns));
        let tab = self.target(p);
        let id = id.to_owned();
        let scope = self.scope.clone();
        let prep = scope.preview_plugin_action(cx, tab.clone(), id.clone(), row.clone());
        self.busy = true;
        cx.spawn_in(window, async move |view, cx| {
            let result = async {
                let preview = prep.await?;
                if let Some(message) = &preview.confirmation {
                    let detail = target.as_ref().map_or_else(
                        || format!("{message}\n\n{:?} {:?}", preview.program, preview.args),
                        |target| {
                            format!(
                                "{message}\n\nSelected row: {target}\n\n{:?} {:?}",
                                preview.program, preview.args
                            )
                        },
                    );
                    let prompt = view
                        .update_in(cx, |_, window, cx| {
                            window.prompt(
                                PromptLevel::Warning,
                                &preview.title,
                                Some(&detail),
                                &[&preview.title, "Cancel"],
                                cx,
                            )
                        })
                        .map_err(|_| Error::Cancelled)?;
                    if !matches!(prompt.await, Ok(0)) {
                        return Ok(());
                    }
                }
                let task = view
                    .update(cx, |v, cx| {
                        if v.readonly {
                            return Err(Error::Cancelled);
                        }
                        Ok(scope.run_plugin_action(cx, tab, id, row, preview))
                    })
                    .map_err(|_| Error::Cancelled)??;
                task.await
            }
            .await;
            let _ = view.update(cx, |v, cx| {
                v.busy = false;
                if let Some(rows) = &v.rows {
                    rows.refresh(cx);
                }
                v.list.refresh(cx);
                if let Err(e) = result {
                    super::say(e.to_string(), true, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl gpui_kit::Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let picker = (!self.readonly)
            .then(|| {
                let entity = cx.entity();
                ui::repo_picker(
                    "plugin.repo",
                    &self.repo_scope,
                    false,
                    move |next, window, cx| {
                        if let ui::RepoScope::Pinned(cwd) = next {
                            entity.update(cx, |v, cx| v.switch_cwd(cwd, window, cx));
                        }
                    },
                    window,
                    cx,
                )
            })
            .flatten();
        if let Some(terminal) = &self.terminal {
            let Some(picker) = picker else {
                return div().size_full().child(terminal.clone());
            };
            return div()
                .size_full()
                .flex()
                .flex_col()
                .child(ui::band(
                    div()
                        .flex()
                        .items_center()
                        .px(space::MD)
                        .py(space::XS)
                        .child(picker),
                    cx,
                ))
                .child(div().flex_1().min_h_0().child(terminal.clone()));
        }
        let content = div()
            .size_full()
            .flex()
            .flex_col()
            .gap(space::SM)
            .p(space::MD);
        if self.readonly {
            return content.child("Plugin commands are unavailable in archived tabs.");
        }
        let list = self.list.read(cx);
        let Some((_, tab)) = &self.current else {
            let message = list
                .error
                .clone()
                .or_else(|| {
                    list.value
                        .as_ref()?
                        .iter()
                        .find(|p| !p.shadowed && p.manifest.id == self.plugin)
                        .and_then(|p| p.require_on().err())
                        .map(|e| e.to_string())
                })
                .unwrap_or_else(|| {
                    if list.loading() {
                        "Loading plugin…".into()
                    } else {
                        "Plugin tab is unavailable".into()
                    }
                });
            return content.child(message).child(page::button(
                "plugin.manage",
                "Manage plugins",
                true,
                cx,
                |_, _, cx| crate::settings::open(cx, "plugins"),
            ));
        };
        let Some(rows) = &self.rows else {
            return content
                .children(picker.map(|p| div().flex().items_center().child(p)))
                .child(self.error.clone().unwrap_or_else(|| "Starting…".into()));
        };
        let rows = rows.read(cx);
        let mut toolbar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space::SM)
            .children(picker)
            .child(page::button(
                "plugin.refresh",
                "Refresh",
                !self.busy,
                cx,
                |v, _, cx| {
                    if let Some(rows) = &v.rows {
                        rows.refresh(cx);
                    }
                    v.list.refresh(cx);
                },
            ));
        for action in &tab.actions {
            let id = action.id.clone();
            let enabled = !self.busy && (!action.needs_row() || self.selected(cx).is_some());
            let button = ui::button(
                SharedString::from(format!("plugin.action.{id}")),
                action.title.clone(),
                cx,
            )
            .role(Role::Button)
            .aria_label(action.title.clone())
            .when(!enabled, |b| b.opacity(0.5))
            .when(enabled, |b| {
                b.tab_index(0)
                    .on_hint_click(cx.listener(move |v, _, w, cx| v.act(&id, w, cx)))
            });
            toolbar = toolbar.child(ui::disabled(button, !enabled).test_support());
        }
        let selected_label = self.selected(cx).map(|row| row_label(row, &tab.columns));
        let copy_enabled = selected_label.is_some();
        let copy_tip = selected_label.as_ref().map_or_else(
            || "Select a row to copy".into(),
            |copy| format!("Copy selected row: {copy}"),
        );
        let copy_button = ui::titled(
            ui::quiet_button("plugin.row.copy", "Copy selected row", cx),
            copy_tip,
        )
        .when(!copy_enabled, |b| b.opacity(0.5))
        .when_some(selected_label, |b, copy| {
            b.tab_index(0).on_hint_click(move |_, _, cx| {
                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(copy.clone()));
            })
        });
        toolbar = toolbar.child(ui::disabled(copy_button, !copy_enabled).test_support());
        let content = content.child(toolbar);
        if let Some(e) = &rows.error {
            return content.child(e.clone());
        }
        let Some(rows) = &rows.value else {
            return content.child("Loading rows…");
        };
        let columns = &tab.columns;
        let cell = |text: String| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(text.replace(['\r', '\n'], " "))
        };
        let heading = div()
            .flex()
            .gap(space::MD)
            .px(space::SM)
            .children(columns.iter().map(|(_, title)| cell(title.clone())));
        let color = theme(cx).selected;
        let hover = theme(cx).hover;
        content.child(heading).child(
            div()
                .id("plugin.rows")
                .test_support()
                .role(Role::List)
                .aria_label("Plugin rows")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .children(rows.iter().enumerate().map(|(i, row)| {
                    let value = row.clone();
                    let label = row_label(row, columns);
                    let selected = self.selected.as_ref() == Some(row);
                    let tip = label.clone();
                    ui::pressable(SharedString::from(format!("plugin.row.{i}")))
                        .test_support()
                        .role(Role::ListItem)
                        .aria_label(label)
                        .aria_selected(selected)
                        .tab_index(0)
                        .tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(tip.clone())
                                .build(window, cx)
                        })
                        .w_full()
                        .gap(space::MD)
                        .p(space::SM)
                        .when(selected, |d| d.bg(color))
                        .focus_visible(|d| d.bg(hover))
                        .hover(|d| d.bg(hover))
                        .on_hint_click(cx.listener(move |v, _, _, cx| {
                            v.selected = Some(value.clone());
                            cx.notify();
                        }))
                        .children(
                            columns.iter().map(|(key, _)| {
                                cell(row.get(key).map(cell_text).unwrap_or_default())
                            }),
                        )
                }))
                .when(rows.is_empty(), |d| d.child("No rows")),
        )
    }
}

fn row_label(row: &Row, columns: &[(String, String)]) -> String {
    let primary = if columns.iter().any(|(key, _)| key == "id") {
        None
    } else {
        row.get("id")
            .map(|value| format!("ID {}", cell_text(value)))
    };
    primary
        .into_iter()
        .chain(columns.iter().filter_map(|(key, heading)| {
            row.get(key)
                .map(|value| format!("{heading} {}", cell_text(value)))
        }))
        .collect::<Vec<_>>()
        .join(" · ")
}

fn cell_text(value: &serde_json::Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}
