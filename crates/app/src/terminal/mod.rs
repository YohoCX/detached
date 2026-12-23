//! Shells in live session tabs.

mod a11y;
pub(crate) mod api;
mod beside;
mod caret;
mod console;
mod find;
mod font;
mod ghostty;
mod ime;
mod input;
mod keys;
mod links;
mod resize;
mod session;
mod shell;
mod view;

pub use api::*;
pub(crate) use beside::{Said, beside, beside_for_agent};
pub(crate) use console::{Closed, Console, console};

use std::path::PathBuf;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, Entity, FocusHandle, Global, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window,
    div, prelude::FluentBuilder,
};

use crate::actions::{self, Group, Registration};
use crate::dock::{self, DocKind};
use kernel::calls::{HostedPty, Machine};
use kernel::doc::Doc;
use kernel::pty::Ptys;
use kernel::workspace::Workspace;
use ui::{self, radius, space, text, theme};

struct Global_(Entity<Terminals>);

impl Global for Global_ {}

fn open_default(window: &mut Window, cx: &mut App) {
    let local = Workspace::get(cx).scope().id().is_local();
    if !local && let Some(cwd) = api::focused_cwd(Some(Workspace::get(cx).scope().id()), window, cx)
    {
        return open_current(Some(cwd), window, cx);
    }
    if dock::repo_ambiguous(cx) {
        crate::search::choose_checkout(
            "Choose checkout for terminal",
            |repo, w, cx| {
                if Workspace::get(cx).scope().id().is_local() {
                    dock::terminal_below_in(Some(repo), w, cx);
                } else {
                    open_tab(repo, w, cx);
                }
            },
            window,
            cx,
        );
    } else if local {
        dock::terminal_below(window, cx);
    } else {
        open_current(None, window, cx);
    }
}

fn document_id(session: &Entity<Session>, cx: &App) -> u64 {
    session
        .read(cx)
        .durable_doc
        .unwrap_or_else(|| session.entity_id().as_u64())
}

fn show_tab(session: &Entity<Session>, cwd: String, window: &mut Window, cx: &mut App) {
    dock::open_doc(
        Doc::terminal(document_id(session, cx), cwd),
        true,
        window,
        cx,
    );
}

fn docked_session(id: u64, cx: &App) -> Option<&Entity<Session>> {
    cx.try_global::<Global_>()?
        .0
        .read(cx)
        .docked
        .iter()
        .find(|s| document_id(s, cx) == id || s.entity_id().as_u64() == id)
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

fn remote_new_tab_items(menu: ui::DrawnMenu, target: dock::PaneTarget, cx: &App) -> ui::DrawnMenu {
    let Some((name, online)) = api::remote_host(cx) else {
        return menu;
    };
    let has_repos = !Workspace::get(cx).session_repos().is_empty();
    menu.item_if(online, format!("Terminal on {name}"), move |w, cx| {
        if !has_repos {
            target.focus(w, cx);
            open_current(None, w, cx);
        } else {
            target.choose_checkout("Choose checkout for terminal", false, open_tab, w, cx);
        }
    })
    .hint(div().child(crate::keymap::chord_for("panel.terminal", cx)))
    .item("Local terminal", move |w, cx| {
        target.focus(w, cx);
        open_local(w, cx);
    })
    .hint(div().child(crate::keymap::chord_for("panel.terminalLocal", cx)))
    .separator()
}

fn empty_repo_terminal_item(menu: ui::DrawnMenu, _: dock::PaneTarget, cx: &App) -> ui::DrawnMenu {
    if Workspace::get(cx).session_repos().is_empty() && api::remote_host(cx).is_none() {
        menu.item("Terminal", |w, cx| dock::open("terminal", w, cx))
    } else {
        menu
    }
}

fn repo_terminal_item(menu: ui::DrawnMenu, target: dock::PaneTarget, cx: &App) -> ui::DrawnMenu {
    if api::remote_host(cx).is_some() {
        return menu;
    }
    if Workspace::get(cx).session_repos().is_empty() {
        return menu;
    }
    menu.item("Terminal", move |w, cx| {
        target.choose_checkout("Choose checkout for terminal", false, open_tab, w, cx);
    })
}

pub fn register(cx: &mut App) -> Vec<Registration> {
    let colors = register_emulator(cx);
    #[cfg(unix)]
    broadcast_palette(*lock(&colors), cx);
    cx.observe_global::<gpui_kit::component::Theme>(move |cx| {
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
            local_shell_folder: |cwd, cx| local_shell_folder(cwd, false, cx),
            open_local_below,
        },
    );
    dock::register_new_tab(cx, "terminal.remote", 10, remote_new_tab_items);
    dock::register_new_tab(cx, "terminal.empty", 20, empty_repo_terminal_item);
    dock::register_new_tab(cx, "terminal.repo", 40, repo_terminal_item);
    let mut regs = vec![
        actions::register(cx, "panel.terminal", "Terminal", Group::View, open_default),
        actions::register(
            cx,
            "panel.terminalLocal",
            "New Local Terminal",
            Group::View,
            open_local,
        ),
    ];
    regs.extend(input::register_actions(cx));
    regs
}

/// A shell in a tab of its own.
struct TerminalDocs;

impl DocKind for TerminalDocs {
    fn category(&self, _: &Doc) -> &'static str {
        "code"
    }
    fn view(&self, doc: &mut Doc, _: bool, window: &mut Window, cx: &mut App) -> AnyView {
        let Doc::Terminal { id, cwd, .. } = doc else {
            unreachable!()
        };
        let scope = Workspace::get(cx).scope().clone();
        let cwd = PathBuf::from(&*cwd);
        let session = match docked_session(*id, cx) {
            Some(s) => Some(s.clone()),
            None if scope.id().is_local() => {
                let durable = kernel::pty::Id::from_durable_id(*id)
                    .filter(|&id| Ptys::get(cx).can_restore(&scope.id().workspace, id));
                if let Some(id) = durable {
                    let session = Session::attach_hosted(cwd, scope, HostedPty::local(id), cx).ok();
                    if let Some(session) = &session {
                        Terminals::global(cx).update(cx, |t, cx| t.track(session, window, cx));
                    }
                    session
                } else {
                    Terminals::global(cx).update(cx, |t, cx| t.open_docked(cwd, window, cx))
                }
            }
            None => None,
        };
        match session {
            Some(s) => {
                *id = document_id(&s, cx);
                s.into()
            }
            None => cx.new(|_| UnavailableTerminal).into(),
        }
    }

    fn id(&self, doc: &Doc) -> SharedString {
        let Doc::Terminal { id, .. } = doc else {
            unreachable!()
        };
        format!("doc.terminal.{id}").into()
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
        match view.and_then(|v| v.clone().downcast::<Session>().ok()) {
            Some(s) => s.read(cx).title().to_string().into(),
            None => "Terminal".into(),
        }
    }

    fn tip(&self, doc: &Doc, cx: &App) -> Option<SharedString> {
        let Doc::Terminal { id, title, .. } = doc else {
            return None;
        };
        let session = docked_session(*id, cx)?.read(cx);
        let name = title
            .as_deref()
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| session.title());
        session.memory.map(|mb| format!("{name} · {mb} MB").into())
    }

    fn badge(&self, doc: &Doc, cx: &App) -> Option<AnyElement> {
        let Doc::Terminal { id, .. } = doc else {
            return None;
        };
        let session = docked_session(*id, cx)?.read(cx);
        let (name, number, signal) = match session
            .host_target()
            .filter(|(scope, _)| !scope.id().is_local())
        {
            Some((scope, pty)) => {
                let Machine::Host(host) = &scope.id().machine else {
                    return None;
                };
                let name = crate::remote::host_name(host, cx);
                let slow = session.host_status().is_none()
                    && crate::remote::live_path(host, cx)
                        .and_then(|path| path.latency_ms)
                        .is_some_and(|ms| ms > 250);
                let signal = if session.host_status().is_some() {
                    ui::Signal::Neutral
                } else if slow {
                    ui::Signal::Wait
                } else {
                    ui::Signal::Ready
                };
                (
                    name,
                    Some(format!("PTY #{}", pty.id.as_u64())),
                    Some(signal),
                )
            }
            None if cfg!(target_os = "macos") => ("Mac · local", None, None),
            None => ("Local", None, None),
        };
        let label = number
            .as_ref()
            .map_or_else(|| name.to_owned(), |n| format!("{name} · {n}"));
        let t = theme(cx);
        Some(
            div()
                .id("terminal.scope")
                .test_support()
                .aria_label(label)
                .flex()
                .flex_none()
                .items_center()
                .gap(space::XS)
                .rounded(radius::PILL)
                .bg(t.hover)
                .px(space::XS)
                .text_color(t.muted)
                .text_size(text::label())
                .when_some(signal, |d, signal| d.child(ui::signal_dot(signal, cx)))
                .child(
                    div()
                        .min_w_0()
                        .max_w(space::XL * 6.)
                        .truncate()
                        .child(name.to_owned()),
                )
                .children(number)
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

    fn running(&self, _: &Doc, view: Option<&AnyView>, cx: &App) -> Option<String> {
        let s = view?.clone().downcast::<Session>().ok()?;
        let s = s.read(cx);
        s.running()
            .then(|| format!("A foreground command is running in {}.", s.title()))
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

struct UnavailableTerminal;

impl Render for UnavailableTerminal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .p(ui::GAP)
            .text_color(theme(cx).muted)
            .child("Cannot start a shell in this worktree.")
    }
}

/// None without a reading; a small shell reads as 1 MB.
fn memory_mb(bytes: u64) -> Option<u64> {
    (bytes > 0).then(|| ((bytes + (1 << 19)) >> 20).max(1))
}

#[cfg(test)]
mod tests {
    #[test]
    fn hides_no_reading_and_rounds_a_small_one_up() {
        assert_eq!(super::memory_mb(0), None);
        assert_eq!(super::memory_mb(300 << 10), Some(1));
        assert_eq!(super::memory_mb(3 << 20), Some(3));
        assert_eq!(super::memory_mb((3 << 20) + (100 << 10)), Some(3));
    }
}
