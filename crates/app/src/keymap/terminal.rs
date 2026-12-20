//! Terminal key routing policy: which chords pass to the app vs. stay in the shell.

use detached_core::settings::TerminalKeys;
use gpui_kit::{App, Keystroke, Modifiers};

use super::{Bound, Chord, Keys, MAC, matches_keys};

/// How a focused terminal handles a keystroke.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TerminalKey {
    Shell,
    Pass,
    Dispatch(&'static str),
}

fn is_function_key(key: &str) -> bool {
    key.strip_prefix('f')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (1..=24).contains(&n))
}

pub(super) fn is_navigation_only(c: &Chord) -> bool {
    match c {
        Chord::DoubleShift => false,
        Chord::Keys(k) => !k.ctrl && !k.meta && !k.alt && !is_function_key(&k.key),
        Chord::Sequence(keys) => keys.first().is_none_or(|k| !k.ctrl && !k.meta),
    }
}

fn is_leader_keys(k: &Keys, mac: bool) -> bool {
    let primary = if mac {
        k.meta && !k.ctrl
    } else {
        k.ctrl && !k.meta
    };
    primary && k.shift && !k.alt && k.key == "space"
}

fn is_leader_stroke(k: &Keystroke, mac: bool) -> bool {
    let m = &k.modifiers;
    let primary = if mac {
        m.platform && !m.control
    } else {
        m.control && !m.platform
    };
    primary && m.shift && !m.alt && k.key == "space"
}

fn default_passes_terminal(
    ctrl: bool,
    alt: bool,
    shift: bool,
    meta: bool,
    key: &str,
    mac: bool,
) -> bool {
    if mac {
        (meta && !(!ctrl && !alt && !shift && matches!(key, "c" | "v")))
            || (ctrl && !meta && !alt && key == "tab")
            || (alt && !meta && !ctrl && key == "tab")
    } else {
        (ctrl && shift && !alt && !meta && !matches!(key, "c" | "v" | "u"))
            || (ctrl && !alt && !meta && key.len() == 1 && key.as_bytes()[0].is_ascii_digit())
            || (ctrl
                && !alt
                && !meta
                && matches!(key, "tab" | "pageup" | "pagedown" | "," | "=" | "+" | "-"))
    }
}

pub(super) fn action_allowed_in_terminal(id: &str, default_pass: bool, cfg: &TerminalKeys) -> bool {
    if cfg.shell.iter().any(|s| s == id) {
        return false;
    }
    if cfg.app.iter().any(|s| s == id) {
        return true;
    }
    if cfg.shell.iter().any(|s| s == "*") {
        return false;
    }
    default_pass
}

pub(super) fn shifted_for_terminal(
    id: &str,
    k: &Keys,
    visible: &[(&'static str, Chord)],
    terminal: &TerminalKeys,
    mac: bool,
) -> Option<Keys> {
    if mac
        || id.starts_with("terminal.")
        || !k.ctrl
        || k.shift
        || k.alt
        || k.meta
        || k.key.len() != 1
        || !k.key.as_bytes()[0].is_ascii_alphabetic()
        || matches!(k.key.as_str(), "c" | "v" | "u")
    {
        return None;
    }
    if !action_allowed_in_terminal(id, true, terminal) {
        return None;
    }
    let mut shifted = k.clone();
    shifted.shift = true;
    let taken = visible
        .iter()
        .any(|(_, c)| matches!(c, Chord::Keys(other) if other == &shifted));
    (!taken).then_some(shifted)
}

fn reaches_terminal_with(
    id: &str,
    visible: &[(&'static str, Chord)],
    terminal: &TerminalKeys,
    mac: bool,
) -> bool {
    visible
        .iter()
        .filter(|(i, _)| *i == id)
        .any(|(_, c)| match c {
            Chord::DoubleShift => action_allowed_in_terminal(id, true, terminal),
            Chord::Keys(k) => {
                let direct = id.starts_with("terminal.")
                    || default_passes_terminal(k.ctrl, k.alt, k.shift, k.meta, &k.key, mac);
                action_allowed_in_terminal(id, direct, terminal)
                    || shifted_for_terminal(id, k, visible, terminal, mac).is_some()
            }
            Chord::Sequence(seq) => seq.first().is_some_and(|first| {
                !is_leader_keys(first, mac)
                    && !is_navigation_only(c)
                    && action_allowed_in_terminal(
                        id,
                        default_passes_terminal(
                            first.ctrl,
                            first.alt,
                            first.shift,
                            first.meta,
                            &first.key,
                            mac,
                        ),
                        terminal,
                    )
            }),
        })
}

pub(super) fn reaches_terminal(id: &str, bound: &Bound, mac: bool) -> bool {
    reaches_terminal_with(id, &bound.visible, &bound.config.terminal, mac)
}

pub(super) fn toggle_terminal_keys(id: &str, bound: &Bound, mac: bool) -> TerminalKeys {
    let mut next = bound.config.terminal.clone();
    if reaches_terminal(id, bound, mac) {
        next.app.retain(|s| s != id);
        if reaches_terminal_with(id, &bound.visible, &next, mac) {
            next.shell.push(id.into());
        }
    } else {
        next.shell.retain(|s| s != id);
    }
    next
}

pub(super) fn terminal_key_for(k: &Keystroke, bound: &Bound, mac: bool) -> TerminalKey {
    if is_leader_stroke(k, mac) {
        return TerminalKey::Pass;
    }
    if k.key == "shift" && k.modifiers == Modifiers::none() {
        let pass = bound.visible.iter().any(|(id, c)| {
            *c == Chord::DoubleShift && action_allowed_in_terminal(id, true, &bound.config.terminal)
        });
        return if pass {
            TerminalKey::Pass
        } else {
            TerminalKey::Shell
        };
    }
    let m = &k.modifiers;
    let direct_pass = default_passes_terminal(m.control, m.alt, m.shift, m.platform, &k.key, mac);
    if let Some(id) = bound.terminal_action(k) {
        let pass = id.starts_with("terminal.") || direct_pass;
        return if action_allowed_in_terminal(id, pass, &bound.config.terminal) {
            TerminalKey::Pass
        } else {
            TerminalKey::Shell
        };
    }
    let mut seq_match = false;
    for (id, c) in &bound.visible {
        if let Chord::Sequence(seq) = c
            && !is_navigation_only(c)
            && seq.first().is_some_and(|first| matches_keys(first, k))
        {
            seq_match = true;
            if action_allowed_in_terminal(id, direct_pass, &bound.config.terminal) {
                return TerminalKey::Pass;
            }
        }
    }
    if seq_match {
        return TerminalKey::Shell;
    }
    if !mac
        && m.control
        && m.shift
        && !m.alt
        && !m.platform
        && k.key.len() == 1
        && k.key.as_bytes()[0].is_ascii_alphabetic()
        && !matches!(k.key.as_str(), "c" | "v" | "u")
    {
        let unshifted = Keystroke {
            modifiers: Modifiers { shift: false, ..*m },
            ..k.clone()
        };
        if let Some(id) = bound.visible_action(&unshifted)
            && !id.starts_with("terminal.")
        {
            return if action_allowed_in_terminal(id, true, &bound.config.terminal) {
                TerminalKey::Dispatch(id)
            } else {
                TerminalKey::Shell
            };
        }
    }
    TerminalKey::Shell
}

pub(crate) fn terminal_key(k: &Keystroke, cx: &App) -> TerminalKey {
    let Some(bound) = cx.try_global::<Bound>() else {
        return TerminalKey::Shell;
    };
    terminal_key_for(k, bound, MAC)
}
