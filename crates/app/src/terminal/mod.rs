//! Shells in live session tabs.

mod a11y;
pub(crate) mod api;
mod beside;
mod caret;
mod cells;
mod console;
mod find;
mod font;
mod ghostty;
mod ime;
mod input;
mod keys;
mod links;
mod menu;
mod place;
mod resize;
mod session;
mod shapes;
mod shared;
mod shell;
mod view;

pub use api::*;
pub(crate) use beside::{Said, beside, beside_for_agent};
pub(crate) use console::{Closed, Console, console};
pub(crate) use place::{checkouts, common_folder, folder_of};
pub(crate) use shared::catch_up;

use std::path::PathBuf;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, Entity, FocusHandle, Global, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window,
    div,
};

use crate::actions::{self, Registration};
use crate::dock::{
    self, DocKind, DocTab, add_terminal_in, enter_session, has_terminals, hide_terminal,
    show_terminal,
};
use crate::remote;
use kernel::calls::{HostedPty, Machine, Scope, ScopeId};
use kernel::doc::Doc;
use kernel::pty::{Ptys, Work};
use kernel::workspace::Workspace;
use kit::basis::{row, tiny};
use kit::controls::{Button, button, dot};
use kit::patterns::empty;
use kit::tokens::{space, width};
use kit::{Tone, colors};

struct Global_(Entity<Terminals>);

impl Global for Global_ {}

pub(super) fn folder_title(cwd: &str, cx: &App) -> String {
    match Workspace::get(cx).name_of(cwd) {
        "" => "Terminal".into(),
        name => name.into(),
    }
}

fn toggle_default(window: &mut Window, cx: &mut App) {
    if crate::pages::is_open(crate::pages::MISSION, window, cx) && dock::terminal_open(cx) {
        hide_terminal(window, cx);
        return;
    }
    if has_terminals(cx) {
        enter_session(window, cx);
        dock::area(window, cx);
        show_terminal(window, cx);
        return;
    }
    if Workspace::get(cx).scope().id().is_local() {
        dock::terminal_below_in(folder_of(&checkouts(cx)), window, cx);
    } else {
        open_new(window, cx);
    }
}

fn document_id(session: &Entity<Session>, cx: &App) -> u64 {
    session
        .read(cx)
        .durable_doc
        .unwrap_or_else(|| session.entity_id().as_u64())
}

fn tab_doc(session: &Entity<Session>, cwd: String, cx: &App) -> Doc {
    let shell = (session.read(cx).host_target()).map(|(_, pty)| pty.clone());
    Doc::terminal(document_id(session, cx), cwd).hosted_by(shell)
}

fn show_tab(session: &Entity<Session>, cwd: String, window: &mut Window, cx: &mut App) {
    dock::open_doc(tab_doc(session, cwd, cx), true, window, cx);
}

fn add_tab(
    scope: &ScopeId,
    mission: &str,
    session: &Entity<Session>,
    cwd: String,
    cx: &mut App,
) -> bool {
    add_terminal_in(scope, mission, tab_doc(session, cwd, cx), cx)
}

fn docked_session(id: u64, cx: &App) -> Option<&Entity<Session>> {
    (id != 0).then_some(())?;
    cx.try_global::<Global_>()?
        .0
        .read(cx)
        .docked
        .iter()
        .find(|s| document_id(s, cx) == id || s.entity_id().as_u64() == id)
}

fn docked_doc<'a>(doc: &Doc, cx: &'a App) -> Option<&'a Entity<Session>> {
    docked_doc_in(doc, None, cx)
}

fn docked_doc_in<'a>(
    doc: &Doc,
    scope: Option<&ScopeId>,
    cx: &'a App,
) -> Option<&'a Entity<Session>> {
    let Doc::Terminal { id, .. } = doc else {
        return None;
    };
    if let Some(s) = docked_session(*id, cx) {
        return Some(s);
    }
    let shell = shared::shell_of(doc)?;
    let w = Workspace::get(cx);
    let target = if shell.is_local() {
        scope
            .filter(|s| s.is_local())
            .unwrap_or_else(|| w.local_id())
    } else {
        scope.unwrap_or_else(|| w.scope().id())
    };
    cx.try_global::<Global_>()?
        .0
        .read(cx)
        .docked
        .iter()
        .find(|s| {
            let s = s.read(cx);
            !s.ended
                && s.host_target()
                    .is_some_and(|(sc, pty)| sc.id() == target && pty.same(&shell))
        })
}

type Palette = std::sync::Arc<std::sync::Mutex<ghostty::Colors>>;

fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn register_emulator(cx: &mut App) -> Palette {
    let colors = std::sync::Arc::new(std::sync::Mutex::new(ghostty::Colors::get(cx)));
    if let Some(ptys) = cx.try_global::<Ptys>().cloned() {
        let active = colors.clone();
        ptys.set_snapshot_version(ghostty::snapshot_version());
        ptys.set_shell_scripts(shell::SCRIPTS);
        ptys.set_emulator(move |input| ghostty::host_emulator(input, active.clone()));
    }
    colors
}

#[cfg(unix)]
fn broadcast_palette(colors: ghostty::Colors, cx: &App) {
    if let Some(ptys) = cx.try_global::<Ptys>().cloned()
        && ptys.broker_available()
        && let Ok(palette) = serde_json::to_vec(&colors)
    {
        kernel::blocking::run(cx, move || ptys.update_broker_palette(palette)).detach();
    }
}

pub fn register(cx: &mut App) -> Vec<Registration> {
    let colors = register_emulator(cx);
    #[cfg(unix)]
    broadcast_palette(*lock(&colors), cx);
    cx.observe_global::<kit::Theme>(move |cx| {
        let theme = ghostty::Colors::get(cx);
        *lock(&colors) = theme;
        #[cfg(unix)]
        broadcast_palette(theme, cx);
    })
    .detach();
    dock::register_doc(cx, "terminal", TerminalDocs);
    dock::register_opener(cx, "terminal", |w, cx| open_current(None, w, cx));
    dock::register_terminal_below(
        cx,
        dock::TerminalBelow {
            shell_folder: |cwd, cx| match Workspace::get(cx).scope().id().is_local() {
                true => local_shell_folder(cwd, false, cx),
                false => cwd,
            },
            open_below,
            catch_up: shared::catch_up,
        },
    );
    let mut regs = vec![
        actions::register(cx, "panel.terminal", toggle_default),
        actions::register(cx, "panel.terminalLocal", open_local),
    ];
    regs.extend(input::register_actions(cx));
    regs
}

fn live_shell(doc: &Doc, cx: &App) -> Option<HostedPty> {
    let here = &Workspace::get(cx).local_id().workspace;
    shared::shell_of(doc).filter(|s| !s.is_local() || Ptys::get(cx).keeps(here, s.id))
}

/// A shell in a tab of its own.
struct TerminalDocs;

impl TerminalDocs {
    fn running_work(
        &self,
        doc: &Doc,
        view: Option<&AnyView>,
        fresh: bool,
        cx: &App,
    ) -> Option<String> {
        let mounted = view
            .and_then(|v| v.clone().downcast::<Session>().ok())
            .or_else(|| docked_doc(doc, cx).cloned());
        let work = match mounted {
            Some(s) if fresh => s.read(cx).work_now(),
            Some(s) => s.read(cx).work(),
            // Not drawn since the app began.
            None => told(doc, fresh, cx)?,
        };
        let title = self.title(doc, view, cx);
        match work {
            Work::Idle => None,
            Work::Front(_) => Some(format!("A foreground command is running in {title}.")),
            Work::Behind(job) => Some(format!("{job} runs in the background of {title}.")),
        }
    }
}

impl DocKind for TerminalDocs {
    fn keeps(&self, doc: &Doc, cx: &App) -> bool {
        Workspace::get(cx).scope().id().is_local()
            || docked_doc(doc, cx).is_some()
            || live_shell(doc, cx).is_some()
    }

    fn view(&self, doc: &mut Doc, _: bool, _: &mut Window, cx: &mut App) -> AnyView {
        let existing = docked_doc(doc, cx).cloned();
        let lives = live_shell(doc, cx);
        let Doc::Terminal { id, cwd, .. } = doc else {
            unreachable!()
        };
        let w = Workspace::get(cx);
        let (scope, here) = (
            w.scope().clone(),
            Scope::local(w.local_id().workspace.clone()),
        );
        let local = scope.id().is_local();
        let cwd = PathBuf::from(&*cwd);
        let session = if let Some(s) = existing {
            Some(s)
        } else if let Some(shell) = lives {
            let scope = if shell.is_local() { here } else { scope };
            let session = Session::attach_hosted(cwd, scope, shell, cx).ok();
            if let Some(session) = &session {
                Terminals::global(cx).update(cx, |t, cx| t.track(session, cx));
            }
            session
        } else if local {
            Terminals::global(cx).update(cx, |t, cx| t.open_docked(cwd, cx))
        } else {
            None
        };
        match session {
            Some(s) => {
                *id = document_id(&s, cx);
                s.into()
            }
            None => cx.new(|_| UnavailableTerminal { local }).into(),
        }
    }

    fn id(&self, doc: &Doc) -> SharedString {
        let Doc::Terminal { id, .. } = doc else {
            unreachable!()
        };
        format!("doc.terminal.{id}").into()
    }

    fn same(&self, a: &Doc, b: &Doc) -> bool {
        matches!(
            (a, b),
            (Doc::Terminal { id: a, .. }, Doc::Terminal { id: b, .. }) if *a != 0 && a == b
        ) || (shared::shell_of(a).zip(shared::shell_of(b))).is_some_and(|(a, b)| a.same(&b))
    }

    fn title(&self, doc: &Doc, view: Option<&AnyView>, cx: &App) -> SharedString {
        if let Doc::Terminal {
            title: Some(custom),
            ..
        } = doc
            && !custom.is_empty()
        {
            return custom.clone().into();
        }
        if let Some(s) = view.and_then(|v| v.clone().downcast::<Session>().ok()) {
            return s.read(cx).tab_title(cx).into();
        }
        if let Doc::Terminal { cwd, .. } = doc {
            if let Some(s) = docked_doc(doc, cx) {
                return s.read(cx).tab_title(cx).into();
            }
            if let Some(Work::Front(Some(name))) = told(doc, false, cx) {
                return name.into();
            }
            return folder_title(cwd, cx).into();
        }
        "Terminal".into()
    }

    fn tip(&self, doc: &Doc, cx: &App) -> Option<SharedString> {
        let Doc::Terminal { cwd, .. } = doc else {
            return None;
        };
        let session = docked_doc(doc, cx).map(|s| s.read(cx));
        let path = session
            .as_ref()
            .map(|s| s.cwd.display().to_string())
            .filter(|p| !p.is_empty())
            .or_else(|| (!cwd.is_empty()).then(|| cwd.clone()));
        let memory = session.as_ref().and_then(|s| s.memory);
        let memory = memory.map(|mb| kit::fmt::human_bytes(mb << 20));
        match (path, memory) {
            (Some(path), Some(memory)) => Some(format!("{path} · {memory}").into()),
            (Some(path), None) => Some(path.into()),
            (None, Some(memory)) => Some(format!("Terminal · {memory}").into()),
            (None, None) => None,
        }
    }

    fn badge(&self, doc: &Doc, cx: &App) -> Option<AnyElement> {
        let session = docked_doc(doc, cx)?.read(cx);
        let mission_machine = &Workspace::get(cx).scope().id().machine;
        let term_machine = session
            .host_target()
            .map(|(scope, _)| &scope.id().machine)
            .unwrap_or(&Machine::Local);
        if term_machine == mission_machine {
            return None;
        }
        let name = remote::machine_name(term_machine, cx);
        let host = (session.host_target()).and_then(|(scope, _)| remote::host_for(scope.id(), cx));
        let signal = host.map(|host| {
            let slow = host.path.as_ref().and_then(|path| path.latency_ms);
            let tone = match session.host_status() {
                Some(_) => Tone::Faint,
                None if slow.is_some_and(|ms| ms > 250) => Tone::Waits,
                None => host.tone(),
            };
            dot(tone, host.link_line())
        });
        Some(
            row()
                .id("terminal.scope")
                .test_support()
                .aria_label(name.to_owned())
                .flex_none()
                .gap(space::XS)
                .rounded_full()
                .bg(colors(cx).at)
                .px(space::SM)
                .children(signal)
                .child(div().max_w(width::tag()).child(tiny(name.to_owned()).dim()))
                .into_any_element(),
        )
    }

    fn set_visible(&self, view: &AnyView, visible: bool, cx: &mut App) {
        if let Ok(s) = view.clone().downcast::<Session>() {
            s.update(cx, |s, cx| s.set_visible(visible, cx));
        }
    }

    fn activated(&self, view: &AnyView, window: &mut Window, cx: &mut App) {
        if let Some(focus) = self.input_focus(view, cx) {
            window.focus(&focus, cx);
        }
    }

    fn input_focus(&self, view: &AnyView, cx: &App) -> Option<FocusHandle> {
        let session = view.clone().downcast::<Session>().ok()?;
        Some(session.read(cx).focus.clone())
    }

    fn running(&self, doc: &Doc, view: Option<&AnyView>, cx: &App) -> Option<String> {
        self.running_work(doc, view, false, cx)
    }

    fn running_now(&self, doc: &Doc, view: Option<&AnyView>, cx: &App) -> Option<String> {
        self.running_work(doc, view, true, cx)
    }

    fn close_blocked(&self, doc: &Doc, scope: &ScopeId, cx: &App) -> Option<String> {
        shared::cant_close(doc, scope, cx)
    }

    fn closing_unseen(&self, doc: &Doc, scope: &ScopeId, cx: &mut App) {
        if let Some(session) = docked_doc_in(doc, Some(scope), cx).cloned() {
            cx.defer(move |cx| {
                session.update(cx, |s, cx| s.close(cx));
                Terminals::global(cx).update(cx, |t, cx| t.forget(&session, cx));
            });
            return;
        }
        let w = Workspace::get(cx);
        if let Some(shell) = shared::shell_of(doc)
            && let Some(scope) = match shell.is_local() {
                true if scope.is_local() => Some(Scope::local(scope.workspace.clone())),
                true => {
                    // Shells saved by an older version with an empty workspace stay closable.
                    let ws = match Ptys::get(cx).tab_context(shell.id.as_u64()) {
                        Some((ws, _)) if ws.is_empty() => ws,
                        _ => w.local_id().workspace.clone(),
                    };
                    Some(Scope::local(ws))
                }
                false => w.scope_in(scope).cloned(),
            }
        {
            shared::end(&scope, shell, cx).detach();
        }
    }

    fn renamed(&self, tab: &Entity<DocTab>, was: Option<String>, cx: &mut App) {
        let (doc, tab_scope) = {
            let t = tab.read(cx);
            (t.doc.clone(), t.scope())
        };
        let Doc::Terminal { title, .. } = &doc else {
            return;
        };
        let target = docked_doc_in(&doc, Some(&tab_scope), cx)
            .and_then(|s| {
                let (scope, shell) = s.read(cx).host_target()?;
                Some((Some(scope.clone()), shell.clone()))
            })
            .or_else(|| {
                let shell = shared::shell_of(&doc)?;
                let scope = if shell.is_local() {
                    let ws = if tab_scope.is_local() {
                        tab_scope.workspace.clone()
                    } else {
                        match Ptys::get(cx).tab_context(shell.id.as_u64()) {
                            Some((ws, _)) if !ws.is_empty() => ws,
                            _ => Workspace::get(cx).local_id().workspace.clone(),
                        }
                    };
                    Some(Scope::local(ws))
                } else {
                    Workspace::get(cx)
                        .scope_in(&tab_scope)
                        .cloned()
                        .or_else(|| {
                            kernel::remote::Remote::get(&tab_scope, cx)
                                .map(|r| r.read(cx).scope().clone())
                        })
                };
                Some((scope, shell))
            });
        let Some((scope, shell)) = target else {
            return;
        };
        shared::rename(scope, shell, tab.downgrade(), title.clone(), was, cx);
    }

    /// Closing the tab ends its shell, once the dock is done removing it.
    fn removed(&self, view: &AnyView, window: &mut Window, cx: &mut App) {
        if let Ok(s) = view.clone().downcast::<Session>() {
            window.defer(cx, move |window, cx| {
                s.update(cx, |s, cx| s.close(cx));
                Terminals::global(cx).update(cx, |t, cx| t.close(&s, window, cx))
            });
        }
    }
}

/// What runs in the shell of a tab, as its machine last told; `fresh` asks this machine anew.
fn told(doc: &Doc, fresh: bool, cx: &App) -> Option<Work> {
    let shell = shared::shell_of(doc)?;
    let w = Workspace::get(cx);
    if !shell.is_local() {
        return kernel::pty::told(w.scope().id(), &shell, cx);
    }
    if fresh && let Some(here) = Ptys::get(cx).processes(shell.id) {
        return Some(Work::of(&here));
    }
    kernel::pty::told(w.local_id(), &shell, cx)
}

struct UnavailableTerminal {
    local: bool,
}

impl Render for UnavailableTerminal {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        empty(match self.local {
            true => "The shell of this tab could not start.",
            false => ENDED,
        })
        .button(new_terminal())
    }
}

const ENDED: &str = "The shell of this tab has ended.";

fn new_terminal() -> Button {
    button("terminal.unavailable.new", "New terminal")
        .on_click(|_, window, cx| open_new(window, cx))
}

/// None without a reading; a small shell reads as 1 MB.
fn memory_mb(bytes: u64) -> Option<u64> {
    (bytes > 0).then(|| ((bytes + (1 << 19)) >> 20).max(1))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use detached_core::git::testutil::Sandbox;
    use detached_core::proc::pty::CommandBuilder;
    use gpui_kit::TestAppContext;

    use super::*;

    #[test]
    fn hides_no_reading_and_rounds_a_small_one_up() {
        assert_eq!(super::memory_mb(0), None);
        assert_eq!(super::memory_mb(300 << 10), Some(1));
        assert_eq!(super::memory_mb(3 << 20), Some(3));
        assert_eq!(super::memory_mb((3 << 20) + (100 << 10)), Some(3));
    }

    #[gpui_kit::test]
    fn drawing_reads_kept_work_while_closing_asks_the_system_anew(cx: &mut TestAppContext) {
        let Sandbox { dir, state } = Sandbox::new();
        cx.executor().allow_parking();
        cx.update(|cx| {
            cx.set_global(kit::Theme::default());
            kernel::ui_state::init(dir.path(), cx);
            kernel::init(Arc::new(state), cx);
            register_emulator(cx);
        });
        let workspace = cx.read(|cx| Workspace::get(cx).local_id().workspace.clone());
        let cwd = dir.path().to_path_buf();
        let folder = cx.read(|cx| folder_title(&cwd.to_string_lossy(), cx));
        let mut cmd = if cfg!(windows) {
            let mut c = CommandBuilder::new("powershell");
            c.args(["-NoProfile"]);
            c
        } else {
            let mut c = CommandBuilder::new("/bin/sh");
            c.arg("-i");
            c
        };
        cmd.cwd(&cwd);
        let id = cx.read(|cx| {
            let place = kernel::pty::Place::new(workspace.clone(), cwd.clone());
            Ptys::get(cx).open_shell(place, Some(cmd), None).unwrap()
        });
        let scope = Scope::local(workspace.clone());
        let hosted = HostedPty::local(id);
        let session = cx
            .update(|cx| Session::attach_hosted(cwd.clone(), scope, hosted.clone(), cx))
            .unwrap();
        let doc = Doc::terminal(0, cwd.display().to_string()).hosted_by(Some(hosted.clone()));
        let view: AnyView = session.clone().into();
        kernel::wait_until(cx, |cx| {
            let s = session.read(cx);
            let work = kernel::pty::told(Workspace::get(cx).local_id(), &hosted, cx);
            s.host_status().is_none() && !s.viewing_host() && work == Some(Work::Idle)
        });
        loop {
            cx.run_until_parked();
            if cx.read(kernel::blocking::idle) {
                break;
            }
            detached_core::testutil::eventually("blocking pool settles", || {
                cx.read(kernel::blocking::idle)
            });
        }
        let run = if cfg!(windows) {
            "Start-Process -NoNewWindow -FilePath powershell \
             -ArgumentList '-NoProfile','-Command','Start-Sleep 60'\r\n"
        } else {
            "sleep 60\n"
        };
        session.update(cx, |s, cx| assert!(s.write(run.as_bytes().to_vec(), cx)));
        cx.run_until_parked();
        let processes = cx.read(|cx| Ptys::get(cx).processes(id).unwrap());
        detached_core::testutil::eventually("shell has a running child", || {
            processes.busy() && (!cfg!(unix) || processes.in_front().as_deref() == Some("sleep"))
        });

        // Drawing reads only the kept idle state, while closing asks the system anew.
        cx.read(|cx| {
            let s = session.read(cx);
            assert!(!s.running());
            assert_eq!(s.running_command(), None);
            assert_eq!(s.work(), Work::Idle);
            assert_eq!(TerminalDocs.title(&doc, Some(&view), cx), folder.as_str());
            assert_eq!(TerminalDocs.title(&doc, None, cx), folder.as_str());
            assert_eq!(TerminalDocs.running(&doc, Some(&view), cx), None);
            assert_eq!(TerminalDocs.running(&doc, None, cx), None);
            assert!(TerminalDocs.running_now(&doc, Some(&view), cx).is_some());
            assert!(TerminalDocs.running_now(&doc, None, cx).is_some());
        });

        // Once the 2 s look runs, drawing sees the running program too.
        cx.executor().advance_clock(Duration::from_secs(2));
        kernel::wait_until(cx, |cx| session.read(cx).running());
        cx.read(|cx| {
            assert!(TerminalDocs.running(&doc, Some(&view), cx).is_some());
            assert!(TerminalDocs.running(&doc, None, cx).is_some());
            #[cfg(unix)]
            {
                assert_eq!(TerminalDocs.title(&doc, Some(&view), cx), "sleep");
                assert_eq!(TerminalDocs.title(&doc, None, cx), "sleep");
            }
        });

        cx.read(|cx| _ = Ptys::get(cx).close(&workspace, id));
        session.update(cx, |s, cx| s.close(cx));
        cx.update(kernel::end);
    }
}
