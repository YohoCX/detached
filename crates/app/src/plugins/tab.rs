use gpui_kit::base::TestSupportExt;
use std::path::Path;

use detached_core::error::{Error, Result};
use detached_core::plugins::{self, Cmd, Plugin, Row, State, Tab};
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement,
    ParentElement, PromptLevel, Role, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, Window, div, prelude::FluentBuilder,
};
use kernel::activity::Activity;
use kernel::blocking;
use kernel::doc::Doc;
use kernel::resource::Interest;
use kernel::workspace::Workspace;

use crate::actions::{self, Registration};
use crate::dock::DocKind;
use crate::terminal;
use crate::ui::{self, page, space, theme};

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
        cx.new(|cx| {
            let list = Interest::shared_view(kernel::plugins::list(cx, Some(&workspace)), cx);
            let sub = cx.observe_in(list.resource(), window, |v: &mut View, _, window, cx| {
                v.sync(window, cx);
            });
            let mut view = View {
                doc: doc.clone(),
                workspace,
                plugin,
                tab,
                cwd,
                readonly,
                list,
                current: None,
                rows: None,
                selected: None,
                terminal: None,
                loading: None,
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
        let Doc::Plugin { plugin, tab, .. } = doc else {
            unreachable!()
        };
        format!("doc.plugin.{plugin}.{tab}").into()
    }

    fn title(&self, doc: &Doc, view: Option<&AnyView>, cx: &App) -> SharedString {
        let Doc::Plugin { tab, .. } = doc else {
            unreachable!()
        };
        view.and_then(|v| v.clone().downcast::<View>().ok())
            .and_then(|v| v.read(cx).current.as_ref())
            .map_or(tab.as_str(), |(_, t)| t.title.as_str())
            .to_owned()
            .into()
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
                view.update(cx, |v, _| {
                    v.readonly = true;
                    v.loading = None;
                    v.terminal = None;
                    v.actions.clear();
                    v.rows = None;
                });
            });
        }
    }
}

struct View {
    doc: Doc,
    workspace: String,
    plugin: String,
    tab: String,
    cwd: String,
    readonly: bool,
    list: Interest<Vec<Plugin>>,
    current: Option<(Plugin, Tab)>,
    rows: Option<Interest<Vec<Row>>>,
    selected: Option<Row>,
    terminal: Option<Entity<terminal::Session>>,
    loading: Option<Task<()>>,
    error: Option<String>,
    busy: bool,
    actions: Vec<Registration>,
    _sub: Subscription,
}

impl View {
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        let list = self.list.read(cx);
        let Some(all) = &list.value else { return };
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
        self.loading = None;
        self.selected = None;
        self.actions.clear();
        self.current = active;
        self.error = None;
        let Some((p, tab)) = &self.current else {
            self.terminal = None;
            cx.notify();
            return;
        };
        if tab.tui.is_some() {
            self.terminal = None;
            self.start_tui(window, cx);
        } else {
            self.terminal = None;
            let rows =
                kernel::plugins::rows(cx, &self.workspace, &self.plugin, &self.tab, &self.cwd);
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
                                if Workspace::get(cx).shown() == Some(&v.doc) {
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

    fn start_tui(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((plugin, _)) = &self.current else {
            return;
        };
        let (ws, p, tab, cwd) = (
            self.workspace.clone(),
            plugin.clone(),
            self.tab.clone(),
            self.cwd.clone(),
        );
        let core = kernel::core(cx).clone();
        let ptys = kernel::pty::Ptys::get(cx);
        let task = blocking::run(cx, move || {
            let current = plugins::active(&core, Some(&ws), &p.manifest.id)?;
            same_plugin(&p, &current)?;
            plugins::with_spec(&core, &current, Cmd::Tui(&tab), Path::new(&cwd), |spec| {
                terminal::start_plugin(ptys, ws, spec).map_err(Error::from)
            })
        });
        self.loading = Some(cx.spawn_in(window, async move |view, cx| {
            let result = task.await;
            let _ = view.update_in(cx, |v, window, cx| {
                v.loading = None;
                match result {
                    Ok(started) => {
                        let session = terminal::plugin(started, cx);
                        if Workspace::get(cx).shown() == Some(&v.doc) {
                            let focus = session.read(cx).focus.clone();
                            window.focus(&focus, cx);
                        }
                        v.terminal = Some(session);
                    }
                    Err(e) => {
                        v.error = Some(e.to_string());
                        v.list.refresh(cx);
                    }
                }
                cx.notify();
            });
        }));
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
        let (p, action) = (p.clone(), action.clone());
        let (ws, tab, cwd) = (self.workspace.clone(), self.tab.clone(), self.cwd.clone());
        let core = kernel::core(cx).clone();
        let prep = blocking::run(cx, {
            let (ws, p, tab, cwd, id, row) = (
                ws.clone(),
                p.clone(),
                tab.clone(),
                cwd.clone(),
                id.to_owned(),
                row.clone(),
            );
            move || {
                let current = plugins::active(&core, Some(&ws), &p.manifest.id)?;
                same_plugin(&p, &current)?;
                plugins::spec(
                    &core,
                    &current,
                    Cmd::Action(&tab, &id, row.as_ref()),
                    Path::new(&cwd),
                )
            }
        });
        self.busy = true;
        cx.spawn_in(window, async move |view, cx| {
            let result = async {
                let spec = prep.await?;
                if let Some(message) = action.confirmation(row.as_ref())? {
                    let detail = format!("{message}\n\n{:?} {:?}", spec.program, spec.args);
                    let prompt = view
                        .update_in(cx, |_, window, cx| {
                            window.prompt(
                                PromptLevel::Warning,
                                &action.title,
                                Some(&detail),
                                &[&action.title, "Cancel"],
                                cx,
                            )
                        })
                        .map_err(|_| Error::Cancelled)?;
                    if !matches!(prompt.await, Ok(0)) {
                        return Ok(());
                    }
                }
                let task = view
                    .update(cx, |_, cx| {
                        Activity::global(cx).update(cx, |activity, cx| {
                            activity.run_op(
                                &cwd.clone(),
                                &action.title,
                                move |core, op, _| {
                                    core.op(op, |cancel| {
                                        let current =
                                            plugins::active(core, Some(&ws), &p.manifest.id)?;
                                        same_plugin(&p, &current)?;
                                        plugins::execute(
                                            core,
                                            &current,
                                            Cmd::Action(&tab, &action.id, row.as_ref()),
                                            Path::new(&cwd),
                                            Some(&spec),
                                            cancel,
                                        )?
                                        .success()
                                        .map(drop)
                                    })
                                },
                                cx,
                            )
                        })
                    })
                    .map_err(|_| Error::Cancelled)?;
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

fn same_plugin(shown: &Plugin, current: &Plugin) -> Result<()> {
    if shown.scope != current.scope || shown.hash != current.hash {
        return Err(Error::Other(format!(
            "{} changed. Reopen the command.",
            shown.manifest.name
        )));
    }
    Ok(())
}

impl gpui_kit::Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(terminal) = &self.terminal {
            return div().size_full().child(terminal.clone());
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
            return content.child(self.error.clone().unwrap_or_else(|| "Starting…".into()));
        };
        let rows = rows.read(cx);
        let mut toolbar = div().flex().flex_wrap().gap(space::SM).child(page::button(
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
                b.on_click(cx.listener(move |v, _, w, cx| v.act(&id, w, cx)))
            });
            toolbar = toolbar.child(ui::disabled(button, !enabled).test_support());
        }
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
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .children(rows.iter().enumerate().map(|(i, row)| {
                    let value = row.clone();
                    let label = columns
                        .iter()
                        .filter_map(|(key, _)| row.get(key))
                        .map(cell_text)
                        .collect::<Vec<_>>()
                        .join(" · ");
                    ui::pressable(SharedString::from(format!("plugin.row.{i}")))
                        .test_support()
                        .aria_label(label)
                        .w_full()
                        .gap(space::MD)
                        .p(space::SM)
                        .when(self.selected.as_ref() == Some(row), |d| d.bg(color))
                        .hover(|d| d.bg(hover))
                        .on_click(cx.listener(move |v, _, _, cx| {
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

fn cell_text(value: &serde_json::Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}
