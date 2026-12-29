use std::path::PathBuf;
use std::time::Duration;

use detached_core::error::Error;
use detached_core::plugins::{Plugin, Row, State, Tab};
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, FocusHandle, SharedString, Subscription,
    UniformListScrollHandle, Window,
};
use kernel::blocking;
use kernel::calls::{HostedPty, Machine, Scope, ScopeId, WriteOutcome};
use kernel::doc::Doc;
use kernel::plugins::TabRef;
use kernel::resource::{Interest, Resource};
use kernel::workspace::Workspace;
use kit::markdown::Markdown;

use crate::actions::{self, Registration};
use crate::dock::{DocKind, doc_visible, focus_blocked, open_views, set_view_doc};
use crate::terminal;
use crate::util::Chosen;

mod page;
mod rows;
use rows::row_label;

pub(super) struct Docs;

impl DocKind for Docs {
    fn view(&self, doc: &mut Doc, readonly: bool, window: &mut Window, cx: &mut App) -> AnyView {
        let Doc::Plugin {
            workspace,
            plugin,
            tab,
            ..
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
            let mut view = View {
                doc: doc.clone(),
                scope,
                plugin,
                tab,
                readonly,
                visible: false,
                list,
                current: None,
                rows_res: None,
                rows: None,
                selected: None,
                detail_md: None,
                focus: cx.focus_handle().tab_stop(true),
                scroll: UniformListScrollHandle::new(),
                terminal: None,
                terminal_sub: None,
                hosted: None,
                ended: false,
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
        // One that is off keeps the names of its tabs.
        let scope = Workspace::get(cx).scope().id();
        let mut all = kernel::plugins::loaded(cx, scope).into_iter().flatten();
        let of = all.find(|p| !p.shadowed && p.manifest.id == *plugin);
        let named = of.and_then(|p| p.manifest.tabs.iter().find(|t| t.id == *tab));
        let name = named.map_or(tab.as_str(), |t| t.title.as_str());
        let w = Workspace::get(cx);
        if w.session_repos().len() >= 2 && !cwd.is_empty() {
            format!("{name} · {}", w.name_of(cwd)).into()
        } else {
            name.to_owned().into()
        }
    }

    fn replace(
        &self,
        view: &AnyView,
        old: &Doc,
        new: &Doc,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let (
            Doc::Plugin {
                workspace: ow,
                plugin: op,
                tab: ot,
                ..
            },
            Doc::Plugin {
                workspace: nw,
                plugin: np,
                tab: nt,
                ..
            },
        ) = (old, new)
        else {
            return false;
        };
        if (ow, op, ot) != (nw, np, nt) {
            return false;
        }
        let Ok(view) = view.clone().downcast::<View>() else {
            return false;
        };
        view.update(cx, |v, cx| v.switch_doc(new.clone(), window, cx));
        true
    }

    fn repo(&self, view: &AnyView, cx: &App) -> Option<String> {
        let view = view.clone().downcast::<View>().ok()?;
        let cwd = view.read(cx).cwd();
        (!cwd.is_empty()).then(|| cwd.to_owned())
    }

    fn activated(&self, view: &AnyView, window: &mut Window, cx: &mut App) {
        if let Ok(v) = view.clone().downcast::<View>() {
            actions::raise(&v.read(cx).actions, cx);
        }
        if let Some(focus) = self.input_focus(view, cx) {
            window.focus(&focus, cx);
        }
    }

    fn set_visible(&self, view: &AnyView, visible: bool, cx: &mut App) {
        if let Ok(v) = view.clone().downcast::<View>() {
            v.update(cx, |v, cx| v.set_visible(visible, cx));
        } else {
            crate::seen::tell(view, visible, cx);
        }
    }

    fn input_focus(&self, view: &AnyView, cx: &App) -> Option<FocusHandle> {
        let v = view.clone().downcast::<View>().ok()?;
        let v = v.read(cx);
        Some(
            v.terminal
                .as_ref()
                .map_or_else(|| v.focus.clone(), |t| t.read(cx).focus.clone()),
        )
    }

    fn removed(&self, view: &AnyView, window: &mut Window, cx: &mut App) {
        if let Ok(view) = view.clone().downcast::<View>() {
            window.defer(cx, move |_, cx| {
                view.update(cx, |v, cx| {
                    v.readonly = true;
                    v.stop_tui(cx);
                    v.actions.clear();
                    v.rows = None;
                    v.rows_res = None;
                    v.detail_md = None;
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
    readonly: bool,
    visible: bool,
    list: Interest<Vec<Plugin>>,
    current: Option<(Plugin, Tab)>,
    rows_res: Option<Entity<Resource<Vec<Row>>>>,
    rows: Option<Interest<Vec<Row>>>,
    selected: Option<Chosen<Row>>,
    detail_md: Option<(String, Entity<Markdown>)>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    terminal: Option<Entity<terminal::Session>>,
    terminal_sub: Option<Subscription>,
    hosted: Option<HostedPty>,
    ended: bool,
    launch: u64,
    error: Option<String>,
    busy: bool,
    actions: Vec<Registration>,
    _sub: Subscription,
}

pub(super) fn open_tuis(plugin: &Plugin, machine: &Machine, cx: &App) -> Vec<String> {
    let workspace = Workspace::get(cx);
    let mut titles: Vec<_> = open_views(cx)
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
                None | Some(detached_core::sessions::MAIN) => detached_core::sessions::MAIN_NAME,
                Some(id) => workspace
                    .sessions_in(view.scope.id())
                    .iter()
                    .find(|session| session.id == id)
                    .map_or(id, |session| session.name.as_str()),
            };
            Some(format!(
                "{} · session {session} · {}",
                tab.title,
                view.cwd()
            ))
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
        self.rows_res = None;
        self.stop_tui(cx);
        self.selected = None;
        self.detail_md = None;
        self.scroll = UniformListScrollHandle::new();
        self.actions.clear();
        self.current = active;
        self.ended = false;
        self.error = None;
        let Some((p, tab)) = self.current.clone() else {
            cx.notify();
            return;
        };
        if tab.tui.is_some() {
            self.start_tui(window, cx);
        } else {
            const OPEN_FIRST: &str = "Open the plugin tab first";
            self.load_rows(&p, &tab, cx);
            self.actions = tab
                .actions
                .iter()
                .map(|action| {
                    let check = cx.weak_entity();
                    let this = cx.weak_entity();
                    let id = action.id.clone();
                    actions::register_plugin_when(
                        cx,
                        &format!("plugin.{}.{}.{}", p.manifest.id, tab.id, id),
                        &action.title,
                        move |cx| {
                            (!check.upgrade().is_some_and(|v| v.read(cx).shown(cx)))
                                .then_some(OPEN_FIRST)
                        },
                        move |window, cx| {
                            let _ = this.update(cx, |v, cx| {
                                if v.shown(cx) {
                                    v.act(&id, window, cx);
                                }
                            });
                        },
                    )
                })
                .collect();
            if tab.url.is_some() && !tab.actions.iter().any(|a| a.id == "open-in-browser") {
                let check = cx.weak_entity();
                let this = cx.weak_entity();
                self.actions.push(actions::register_plugin_when(
                    cx,
                    &format!("plugin.{}.{}.open-in-browser", p.manifest.id, tab.id),
                    "Open in browser",
                    move |cx| {
                        (!check.upgrade().is_some_and(|v| v.read(cx).shown(cx)))
                            .then_some(OPEN_FIRST)
                    },
                    move |_, cx| {
                        let _ = this.update(cx, |v, cx| {
                            if v.shown(cx) {
                                v.open_selected_url(true, cx);
                            }
                        });
                    },
                ));
            }
        }
        cx.notify();
    }

    fn load_rows(&mut self, plugin: &Plugin, tab: &Tab, cx: &mut Context<Self>) {
        let poll = tab.poll_secs.map(Duration::from_secs);
        let res = kernel::plugins::rows(cx, self.scope.clone(), self.target(plugin), poll);
        self.rows_res = Some(res.clone());
        self.rows = (poll.is_none() || self.visible).then(|| Interest::view(res, cx));
    }

    fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if visible {
            actions::raise(&self.actions, cx);
        }
        if let Some(terminal) = &self.terminal {
            terminal.update(cx, |s, cx| s.set_visible(visible, cx));
        }
        self.sync_visibility(cx);
    }

    fn sync_visibility(&mut self, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        let Some(res) = &self.rows_res else {
            return;
        };
        if !self
            .current
            .as_ref()
            .is_some_and(|(_, t)| t.poll_secs.is_some())
        {
            return;
        }
        if self.visible {
            if self.rows.is_none() {
                self.rows = Some(Interest::shared_view(res.clone(), cx));
                cx.notify();
            }
        } else if self.rows.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn cwd(&self) -> &str {
        match &self.doc {
            Doc::Plugin { cwd, .. } => cwd,
            _ => "",
        }
    }

    fn switch_doc(&mut self, doc: Doc, window: &mut Window, cx: &mut Context<Self>) {
        if self.doc == doc || self.readonly {
            return;
        }
        self.doc = doc;
        self.selected = None;
        self.detail_md = None;
        self.scroll = UniformListScrollHandle::new();
        self.ended = false;
        self.error = None;
        if let Some((p, tab)) = self.current.clone() {
            if tab.tui.is_some() {
                self.restart_tui(window, cx);
            } else {
                self.load_rows(&p, &tab, cx);
            }
        }
        cx.notify();
    }

    fn target(&self, plugin: &Plugin) -> TabRef {
        TabRef {
            install: plugin.into(),
            tab: self.tab.clone(),
            cwd: self.cwd().to_owned(),
        }
    }

    fn shown(&self, cx: &App) -> bool {
        let workspace = Workspace::get(cx);
        crate::shell::active_view(cx) == Some(crate::shell::ShellView::Session)
            && workspace.scope().id() == self.scope.id()
            && doc_visible(&self.doc, cx)
    }

    fn stop_tui(&mut self, cx: &App) {
        self.launch += 1;
        self.terminal = None;
        self.terminal_sub = None;
        if let Some(pty) = self.hosted.take() {
            self.scope.close_pty(cx, &pty).detach();
        }
    }

    fn tui_ended(&mut self, cx: &mut Context<Self>) {
        self.stop_tui(cx);
        self.ended = true;
        cx.notify();
    }

    fn restart_tui(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_tui(cx);
        self.start_tui(window, cx);
        cx.notify();
    }

    fn attach(
        &mut self,
        session: Entity<terminal::Session>,
        since: crate::window::Since,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if session.read(cx).ended() {
            return self.tui_ended(cx);
        }
        session.update(cx, |s, cx| s.set_visible(self.visible, cx));
        if self.shown(cx) && !focus_blocked(cx) && since.quiet(window, cx) {
            window.focus(&session.read(cx).focus.clone(), cx);
        }
        self.terminal_sub = Some(cx.observe(&session, |v, session, cx| {
            if session.read(cx).ended() {
                v.tui_ended(cx);
            }
        }));
        self.terminal = Some(session);
        cx.notify();
    }

    fn launch_failed(&mut self, error: Error, cx: &mut Context<Self>) {
        self.error = Some(error.to_string());
        self.list.refresh(cx);
        cx.notify();
    }

    fn start_tui(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ended = false;
        self.error = None;
        let Some((plugin, _)) = &self.current else {
            return;
        };
        let since = crate::window::Since::now(window, cx);
        let tab = self.target(plugin);
        self.launch += 1;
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
            crate::spawn_entity_in(window, cx, async move |view, cx| {
                let result = task.await;
                let _ = view.update_in(cx, |v, window, cx| {
                    if v.launch != launch {
                        return;
                    }
                    match result {
                        Ok(started) => {
                            let session = terminal::plugin(started, cx);
                            v.attach(session, since, window, cx);
                        }
                        Err(error) => v.launch_failed(error, cx),
                    }
                });
            })
            .detach();
            return;
        }
        let task = scope.open_plugin_tui(cx, tab);
        crate::spawn_entity_in(window, cx, async move |view, cx| {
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
                        PathBuf::from(v.cwd()),
                        scope.clone(),
                        pty.clone(),
                        cx,
                    )?;
                    v.hosted = Some(pty);
                    Ok(session)
                });
                match result {
                    Ok(session) => {
                        v.attach(session, since, window, cx);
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
            kernel::activity::say("Select a row first", false, cx);
            return;
        }
        let target = row
            .as_ref()
            .filter(|_| action.needs_row())
            .map(|row| row_label(row, &tab.columns));
        let title = action.title.clone();
        let since = crate::window::Since::now(window, cx);
        let tab = self.target(p);
        let id = id.to_owned();
        let scope = self.scope.clone();
        let prep = scope.preview_plugin_action(cx, tab.clone(), id.clone(), row.clone());
        self.busy = true;
        crate::spawn_entity_in(window, cx, async move |view, cx| {
            let result = async {
                let preview = prep.await?;
                let agreed = view
                    .update_in(cx, |v, window, cx| {
                        let stay = since.here(window, cx)
                            && v.shown(cx)
                            && !v.readonly
                            && v.cwd() == tab.cwd;
                        stay.then(|| super::agreed(&preview, target, window, cx))
                    })
                    .ok()
                    .flatten();
                let Some(agreed) = agreed else {
                    _ = cx.update(|_, cx| {
                        kernel::activity::say(format!("{title} was not run"), false, cx);
                    });
                    return Err(Error::Cancelled);
                };
                if !agreed.await {
                    return Ok(());
                }
                let task = view
                    .update(cx, |v, cx| {
                        if v.readonly || v.cwd() != tab.cwd {
                            kernel::activity::say(format!("{title} was not run"), false, cx);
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
                if let Some(res) = &v.rows_res {
                    res.update(cx, |r, cx| r.refresh(cx));
                }
                v.list.refresh(cx);
                cx.notify();
            });
            super::told(result, cx);
        })
        .detach();
        cx.notify();
    }
}
