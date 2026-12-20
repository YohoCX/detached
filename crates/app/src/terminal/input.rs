//! Terminal keystroke routing, IME composition guards, terminal actions and OSC 52 replies.

use gpui_kit::{App, Context, Entity, EntityInputHandler, KeyUpEvent, Window};

use crate::actions::{self, Group, Registration};
use crate::keymap;

use super::{Global_, Session, ghostty, keys, view};

fn find_session(cx: &App, pred: impl Fn(&Session) -> bool) -> Option<Entity<Session>> {
    let t = cx.try_global::<Global_>()?.0.read(cx);
    t.docked
        .iter()
        .cloned()
        .chain(t.plugins.iter().filter_map(gpui_kit::WeakEntity::upgrade))
        .find(|s| pred(s.read(cx)))
}

pub(super) fn focused_session(window: &Window, cx: &App) -> Option<Entity<Session>> {
    find_session(cx, |s| s.focus.is_focused(window))
}

fn active_session(window: &Window, cx: &App) -> Option<Entity<Session>> {
    find_session(cx, |s| s.focus.contains_focused(window, cx))
}

fn on_focused(
    run: impl Fn(&mut Session, &mut Context<Session>) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
    move |window, cx| {
        if let Some(session) = focused_session(window, cx) {
            session.update(cx, &run);
        }
    }
}

fn on_active(
    run: impl Fn(&mut Session, &mut Window, &mut Context<Session>) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
    move |window, cx| {
        if let Some(session) = active_session(window, cx) {
            session.update(cx, |s, cx| run(s, window, cx));
        }
    }
}

pub(super) fn register_actions(cx: &mut App) -> Vec<Registration> {
    let available = |window: Option<&Window>, cx: &App| {
        window.is_some_and(|window| focused_session(window, cx).is_some())
    };
    let active_available = |window: Option<&Window>, cx: &App| {
        window.is_some_and(|window| active_session(window, cx).is_some())
    };
    vec![
        actions::register_with_context(
            cx,
            "terminal.selectAll",
            "Select All in Terminal",
            Group::View,
            available,
            on_focused(|s, cx| {
                s.select_all(cx);
            }),
        ),
        actions::register_with_context(
            cx,
            "terminal.fontIncrease",
            "Increase Terminal Font Size",
            Group::View,
            available,
            on_focused(|s, cx| s.change_font(1, cx)),
        ),
        actions::register_with_context(
            cx,
            "terminal.fontDecrease",
            "Decrease Terminal Font Size",
            Group::View,
            available,
            on_focused(|s, cx| s.change_font(-1, cx)),
        ),
        actions::register_with_context(
            cx,
            "terminal.fontReset",
            "Reset Terminal Font Size",
            Group::View,
            available,
            on_focused(Session::reset_font),
        ),
        actions::register_with_context(
            cx,
            "terminal.find",
            "Find in Terminal",
            Group::Search,
            active_available,
            on_active(Session::open_find),
        ),
        actions::register_with_context(
            cx,
            "terminal.findNext",
            "Find Next in Terminal",
            Group::Search,
            active_available,
            on_active(|s, _, cx| s.find_next(cx)),
        ),
        actions::register_with_context(
            cx,
            "terminal.findPrev",
            "Find Previous in Terminal",
            Group::Search,
            active_available,
            on_active(|s, _, cx| s.find_prev(cx)),
        ),
    ]
}

/// Every keystroke into a focused terminal goes to its shell before the app's bindings see it.
pub(super) fn intercept(cx: &mut App) {
    let mac = cfg!(target_os = "macos");
    cx.intercept_keystrokes(move |e, window, cx| {
        if !e.context_stack.iter().any(|c| c.contains(view::CONTEXT)) {
            return;
        }
        if window.pending_input_keystrokes().is_some() {
            return;
        }
        let Some(session) = focused_session(window, cx) else {
            return;
        };
        let k = &e.keystroke;
        // While IME composes, Esc cancels preedit without leaking and app chords stay swallowed.
        if session.read(cx).ime.is_composing() {
            if k.key == "escape" {
                keymap::DoubleShift::reset(cx);
                cx.stop_propagation();
                session.update(cx, |s, cx| {
                    EntityInputHandler::unmark_text(s, window, cx);
                });
            } else if k.modifiers.platform
                || (!mac
                    && k.modifiers.control
                    && (keymap::action_of(k, cx).is_some()
                        || keymap::terminal_key(k, cx) != keymap::TerminalKey::Shell))
            {
                keymap::DoubleShift::reset(cx);
                cx.stop_propagation();
            }
            return;
        }
        match keymap::terminal_key(k, cx) {
            keymap::TerminalKey::Pass => {
                let _ = handle_font_action(keymap::action_of(k, cx), &session, cx);
                return;
            }
            keymap::TerminalKey::Dispatch(id) => {
                if handle_font_action(Some(id), &session, cx) {
                    return;
                }
                keymap::DoubleShift::reset(cx);
                cx.stop_propagation();
                let window = window.window_handle();
                cx.defer(move |cx| {
                    window
                        .update(cx, |_, window, cx| actions::dispatch(window, cx, id))
                        .ok();
                });
                return;
            }
            keymap::TerminalKey::Shell => {}
        }
        let m = &k.modifiers;
        let clip = if mac {
            m.platform && !m.control && !m.alt && !m.shift
        } else {
            m.control && m.shift && !m.alt && !m.platform
        };
        // Cmd chords the app does not bind belong to the system: Cmd+Q, Cmd+H.
        if mac
            && m.platform
            && keymap::action_of(k, cx).is_none()
            && !(clip && matches!(k.key.as_str(), "a" | "c" | "v"))
        {
            return;
        }
        keymap::DoubleShift::reset(cx);
        cx.stop_propagation();
        session.update(cx, |s, cx| match k.key.as_str() {
            "a" if clip => {
                s.select_all(cx);
            }
            "c" if clip => {
                s.copy(cx);
            }
            "v" if clip => s.paste(cx),
            _ => {
                if let Some(bytes) = keys::bytes(k, s.mode()) {
                    s.input(bytes, cx);
                }
            }
        });
    })
    .detach();
}

fn handle_font_action(id: Option<&str>, session: &Entity<Session>, cx: &mut App) -> bool {
    let Some(id) = id else {
        return false;
    };
    match id {
        "text.increase" => {
            keymap::DoubleShift::reset(cx);
            cx.stop_propagation();
            session.update(cx, |s, cx| s.change_font(1, cx));
            true
        }
        "text.decrease" => {
            keymap::DoubleShift::reset(cx);
            cx.stop_propagation();
            session.update(cx, |s, cx| s.change_font(-1, cx));
            true
        }
        "text.reset" => {
            keymap::DoubleShift::reset(cx);
            cx.stop_propagation();
            session.update(cx, Session::reset_font);
            true
        }
        _ => false,
    }
}

impl Session {
    pub fn select_all(&mut self, cx: &mut Context<Self>) -> bool {
        if super::lock(&self.term).select_all() {
            self.a11y.selection_changed();
            cx.notify();
            true
        } else {
            false
        }
    }

    pub(super) fn reply_clipboard(&mut self, cx: &mut Context<Self>) {
        if self.viewing_host() || self.host_status().is_some() {
            return;
        }
        // Any program could read the clipboard this way, so reads get an empty reply.
        let bytes = ghostty::osc52_reply(None);
        if let Some(input) = &self.input {
            let _ = input.reply(bytes);
        } else {
            self.write(bytes, cx);
        }
    }

    pub(super) fn key_up(&mut self, e: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.ime.is_composing() {
            return;
        }
        if let Some(bytes) = keys::release_bytes(&e.keystroke, self.mode()) {
            self.write(bytes, cx);
        }
    }
}
