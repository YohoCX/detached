//! Default chords, leader sequences, `keymap.json` overrides, Double Shift and navigation labels.
//! Off macOS, Cmd is Ctrl. Chords are bound in the shell's context, so a kit text field or editor
//! that binds the same chord keeps it while focused.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use detached_core::settings::{Keymap, TerminalKeys};
use detached_core::state::AppState;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, FocusHandle, Global, InteractiveElement,
    IntoElement, KeyBinding, KeyBindingContextPredicate, Keystroke, Modifiers, ParentElement,
    Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window,
    div, prelude::FluentBuilder, px,
};

use crate::actions::{self, Run};
use kernel::blocking;
use ui::key_hints::HintClick;
use ui::page::{button, card, item, layout, path};
use ui::{self, radius, space, text, theme, theme::mono};

const MAC: bool = cfg!(target_os = "macos");

/// The shell's key context; it holds focus whenever nothing inside it does.
pub const CONTEXT: &str = "Detached";
pub const REVIEW: &str = "Review";
pub const DIFF: &str = "Diff";
pub const JIRA_BOARD: &str = "JiraBoard";
const NAVIGATION: &str = "Detached && !Input && !Terminal";

pub(crate) fn navigating(window: &Window) -> bool {
    let stack = window.context_stack();
    stack.iter().any(|c| c.contains(CONTEXT))
        && !stack
            .iter()
            .any(|c| c.contains("Input") || c.contains("Terminal"))
        && !window.has_active_prompt()
}

pub(crate) fn in_terminal(window: &Window, cx: &App) -> bool {
    crate::terminal::is_focused(window, cx)
}

/// Around the viewer's read-only editor, where the app's chords beat the editor's own.
pub const VIEWER: &str = "Viewer";

/// Default chords in the order bindings are tried.
pub const DEFAULTS: &[(&str, &str)] = &[
    ("search.everywhere", "Double Shift"),
    ("file.goto", "Cmd+P"),
    ("find.inFiles", "Cmd+Shift+F"),
    ("action.find", "Cmd+Shift+P"),
    ("file.recent", "Cmd+E"),
    ("editor.gotoLine", "Cmd+L"),
    ("file.save", "Cmd+S"),
    ("file.reveal", "Cmd+Shift+R"),
    ("nav.back", "Cmd+["),
    ("nav.forward", "Cmd+]"),
    ("panel.project", "Cmd+1"),
    ("mission.new", "Cmd+N"),
    ("agent.chat", "Cmd+Shift+N"),
    ("vcs.popup", "Cmd+Shift+G"),
    ("vcs.checkout", "Cmd+B"),
    ("diff.show", "Cmd+D"),
    ("diff.next", "F7"),
    ("diff.next", "N"),
    ("diff.prev", "Shift+F7"),
    ("diff.prev", "P"),
    ("app.settings", "Cmd+,"),
    ("panel.log", "Cmd+9"),
    ("panel.terminal", "Cmd+T"),
    ("panel.terminalLocal", "Cmd+Shift+T"),
    ("tabs.next", "Cmd+Shift+]"),
    ("tabs.prev", "Cmd+Shift+["),
    ("panel.sessions", "Cmd+2"),
    ("panel.changes", "Cmd+3"),
    ("room.preview", "Cmd+4"),
    ("room.council", "Cmd+5"),
    ("room.processes", "Cmd+6"),
    ("chat.workers", "Cmd+7"),
    ("panel.events", "Cmd+8"),
    ("panel.rightRail", "Cmd+Alt+B"),
    ("text.increase", "Cmd+="),
    ("text.increase", "Cmd+Shift+="),
    ("text.increase", "Cmd++"),
    ("text.decrease", "Cmd+-"),
    ("text.reset", "Cmd+0"),
    ("session.chatOnly", "Cmd+Shift+M"),
    ("session.switch", "Cmd+K"),
    ("waiting.show", "Cmd+J"),
    ("session.prev", "Alt+Up"),
    ("session.next", "Alt+Down"),
    ("pane.splitRight", "Cmd+\\"),
    ("pane.splitDown", "Cmd+Shift+\\"),
    ("pane.next", "Alt+Tab"),
    ("pane.prev", "Alt+Shift+Tab"),
    ("pane.maximize", "Cmd+Shift+Enter"),
    ("pane.close", "Cmd+Shift+W"),
    ("tab.close", "Cmd+W"),
    ("tabs.switcher", "Ctrl+Tab"),
    ("tabs.switcherBack", "Ctrl+Shift+Tab"),
    ("pane.focusLeft", "Cmd+Alt+Left"),
    ("pane.resizeLeft", "Ctrl+Cmd+Left"),
    ("tab.moveLeft", "Cmd+Alt+Shift+Left"),
    ("pane.focusRight", "Cmd+Alt+Right"),
    ("pane.resizeRight", "Ctrl+Cmd+Right"),
    ("tab.moveRight", "Cmd+Alt+Shift+Right"),
    ("pane.focusUp", "Cmd+Alt+Up"),
    ("pane.resizeUp", "Ctrl+Cmd+Up"),
    ("tab.moveUp", "Cmd+Alt+Shift+Up"),
    ("pane.focusDown", "Cmd+Alt+Down"),
    ("pane.resizeDown", "Ctrl+Cmd+Down"),
    ("tab.moveDown", "Cmd+Alt+Shift+Down"),
    ("review.merge", "A"),
    ("review.confirm", "Enter"),
    ("review.next", "J"),
    ("review.prev", "K"),
    ("review.rework", "C"),
    ("review.skip", "S"),
    ("workspace.switch", "Cmd+O"),
    ("hints.open", "F"),
    ("keymap.sheet", "Cmd+/"),
    ("keymap.sheet", "?"),
    ("chat.stop", "Cmd+."),
    ("room.ci", "Cmd+I"),
    ("jira.board.up", "Up"),
    ("jira.board.down", "Down"),
    ("jira.board.left", "Left"),
    ("jira.board.right", "Right"),
    ("jira.board.open", "Enter"),
    ("jira.board.moveLeft", "Shift+Left"),
    ("jira.board.moveRight", "Shift+Right"),
];

const LEADER: &str = "Cmd+Shift+Space";
const LEADER_DEFAULTS: &[(&str, &str)] = &[
    ("panel.overview", "O"),
    ("panel.review", "R"),
    ("session.switch", "S"),
    ("panel.terminal", "T"),
    ("hints.open", "F"),
    ("workspace.switch", "H"),
    ("waiting.show", "J"),
    ("agent.chat", "N"),
    ("panel.changes", "C"),
    ("room.preview", "V"),
    ("room.ci", "I"),
    ("room.processes", "X"),
    ("chat.workers", "W"),
    ("panel.events", "E"),
    ("vcs.checkout", "B"),
    ("pane.splitRight", "Right"),
    ("pane.splitDown", "Down"),
    ("panel.mergeRequests", "M"),
    ("panel.pipelines", "G"),
    ("panel.council", "U"),
    ("panel.docs", "D"),
    ("session.archive", "A"),
    ("ports.open", "P"),
    ("action.find", "Space"),
    ("pane.maximize", "Z"),
    ("keymap.sheet", "?"),
    ("room.council", "K"),
    ("panel.jira", "L"),
    ("panel.usage", "Q"),
];

/// Hidden aliases kept for one release; not shown in the palette, tooltips or KEYMAP rows.
fn hidden_defaults(mac: bool) -> Vec<(&'static str, Chord)> {
    let mut raw = vec![
        ("action.find", "Cmd+Shift+A"),
        ("file.goto", "Cmd+Shift+O"),
        ("workspace.switch", "Cmd+Shift+H"),
        ("action.find", "Cmd+Shift+Space Cmd+Shift+Space"),
    ];
    if !mac {
        raw.push(("session.switch", "Ctrl+Shift+K"));
    }
    raw.into_iter()
        .filter_map(|(id, s)| Some((id, parse(s, mac)?)))
        .collect()
}

/// Chords kept free for actions that do not exist yet.
pub const RESERVED: &[(&str, &str)] = &[("vcs.rollback", "Cmd+Alt+Z")];

pub fn defaults(mac: bool) -> impl Iterator<Item = (&'static str, &'static str)> {
    DEFAULTS
        .iter()
        .filter_map(move |&(id, s)| {
            if mac {
                return Some((id, s));
            }
            match id {
                "nav.back" => Some((id, "Alt+Left")),
                "nav.forward" => Some((id, "Alt+Right")),
                "tabs.prev" => Some((id, "Ctrl+PgUp")),
                "tabs.next" => Some((id, "Ctrl+PgDn")),
                "tab.moveLeft" => Some((id, "Ctrl+Shift+PgUp")),
                "tab.moveRight" => Some((id, "Ctrl+Shift+PgDn")),
                "tab.moveUp" | "tab.moveDown" | "pane.splitRight" | "pane.splitDown" => None,
                "pane.focusLeft" => Some((id, "Ctrl+Shift+Left")),
                "pane.focusRight" => Some((id, "Ctrl+Shift+Right")),
                "pane.focusUp" => Some((id, "Ctrl+Shift+Up")),
                "pane.focusDown" => Some((id, "Ctrl+Shift+Down")),
                "pane.resizeLeft" => Some((id, "Alt+Shift+Left")),
                "pane.resizeRight" => Some((id, "Alt+Shift+Right")),
                "pane.resizeUp" => Some((id, "Alt+Shift+Up")),
                "pane.resizeDown" => Some((id, "Alt+Shift+Down")),
                "pane.next" => Some((id, "F6")),
                "pane.prev" => Some((id, "Shift+F6")),
                _ => Some((id, s)),
            }
        })
        .chain((!mac).then_some(("app.quit", "Ctrl+Q")))
}

#[derive(Clone, Debug, PartialEq)]
pub enum Chord {
    DoubleShift,
    Keys(Keys),
    Sequence(Vec<Keys>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Keys {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Cmd on macOS, the Windows or Super key elsewhere.
    pub meta: bool,
    /// GPUI's key name: `o`, `[`, `f7`, `escape`.
    pub key: String,
    /// As written, a single character upper-cased.
    pub label: String,
}

impl Keys {
    /// GPUI's keystroke syntax, e.g. `ctrl-shift-o`.
    pub fn keystroke(&self) -> String {
        let mods = [
            (self.ctrl, "ctrl-"),
            (self.alt, "alt-"),
            (self.shift, "shift-"),
            (self.meta, "cmd-"),
        ];
        let mut s: String = mods.iter().filter(|m| m.0).map(|m| m.1).collect();
        s.push_str(&self.key);
        s
    }
}

fn key_name(k: &str) -> Option<String> {
    let k = k.to_lowercase();
    let single =
        k.len() == 1 && (k.as_bytes()[0].is_ascii_alphanumeric() || "[],./;'-=+`\\?".contains(&k));
    let named =
        "enter escape tab space backspace delete up down left right home end pageup pagedown";
    let f = (1..=24).any(|n| k == format!("f{n}"));
    match k.as_str() {
        "esc" => Some("escape".into()),
        "pgup" => Some("pageup".into()),
        "pgdn" => Some("pagedown".into()),
        _ if single || f || named.split(' ').any(|n| n == k) => Some(k),
        _ => None,
    }
}

/// A chord, a space-separated sequence, or "Double Shift"; None when invalid or empty.
pub fn parse(s: &str, mac: bool) -> Option<Chord> {
    let s = s.trim();
    if let [d, sh] = s.split_whitespace().collect::<Vec<_>>()[..]
        && d.eq_ignore_ascii_case("double")
        && sh.eq_ignore_ascii_case("shift")
    {
        return Some(Chord::DoubleShift);
    }
    let s = s.split('+').map(str::trim).collect::<Vec<_>>().join("+");
    let mut strokes = s.split_whitespace().map(|s| parse_keys(s, mac));
    let first = strokes.next()??;
    let Some(second) = strokes.next() else {
        return Some(Chord::Keys(first));
    };
    let mut keys = vec![first, second?];
    keys.extend(strokes.collect::<Option<Vec<_>>>()?);
    Some(Chord::Sequence(keys))
}

fn parse_keys(s: &str, mac: bool) -> Option<Keys> {
    let (mods, label) = if s == "+" {
        (None, "+")
    } else if let Some(mods) = s.strip_suffix("++") {
        (Some(mods), "+")
    } else {
        s.rsplit_once('+')
            .map_or((None, s), |(mods, key)| (Some(mods), key))
    };
    let mut k = Keys {
        key: key_name(label)?,
        label: if label.chars().count() == 1 {
            label.to_uppercase()
        } else {
            label.into()
        },
        ..Keys::default()
    };
    for p in mods.into_iter().flat_map(|mods| mods.split('+')) {
        let m = match p.to_lowercase().as_str() {
            "cmd" | "command" if mac => &mut k.meta,
            "cmd" | "command" | "ctrl" | "control" => &mut k.ctrl,
            "meta" | "super" => &mut k.meta,
            "alt" | "opt" | "option" => &mut k.alt,
            "shift" => &mut k.shift,
            _ => return None,
        };
        *m = true;
    }
    Some(k)
}

/// macOS symbols in the order ⌃⌥⇧⌘; elsewhere `Ctrl+Alt+Shift+Super+Key`.
pub fn format(c: &Chord, mac: bool) -> String {
    match c {
        Chord::DoubleShift => (if mac { "⇧⇧" } else { "Shift Shift" }).into(),
        Chord::Keys(k) => format_key(k, mac),
        Chord::Sequence(keys) => keys
            .iter()
            .map(|k| format_key(k, mac))
            .collect::<Vec<_>>()
            .join(" "),
    }
}

fn format_key(k: &Keys, mac: bool) -> String {
    let names = if mac {
        ["⌃", "⌥", "⇧", "⌘"]
    } else {
        ["Ctrl", "Alt", "Shift", "Super"]
    };
    let on = [k.ctrl, k.alt, k.shift, k.meta];
    let mut parts: Vec<&str> = names
        .iter()
        .zip(on)
        .filter(|(_, on)| *on)
        .map(|(n, _)| *n)
        .collect();
    parts.push(&k.label);
    parts.join(if mac { "" } else { "+" })
}

fn format_recorded(k: &Keys, mac: bool) -> String {
    let names = ["Ctrl", "Alt", "Shift", if mac { "Cmd" } else { "Super" }];
    let mut parts: Vec<&str> = names
        .into_iter()
        .zip([k.ctrl, k.alt, k.shift, k.meta])
        .filter_map(|(n, on)| on.then_some(n))
        .collect();
    parts.push(&k.label);
    parts.join("+")
}

/// Defaults with overrides applied, in default order, then overrides of other actions; an override
/// that does not parse, an empty one included, unbinds its action. Unknown ids are dropped.
pub fn bindings(overrides: &BTreeMap<String, String>, mac: bool) -> Vec<(&'static str, Chord)> {
    let mut out: Vec<(&'static str, Option<Chord>)> =
        defaults(mac).map(|(id, s)| (id, parse(s, mac))).collect();
    for (id, s) in overrides {
        let Some(id) = actions::find(id)
            .map(|a| a.id)
            .or_else(|| actions::plugin_id(id))
        else {
            continue;
        };
        let at = out.iter().position(|(i, _)| *i == id).unwrap_or(out.len());
        out.retain(|(i, _)| *i != id);
        out.insert(at, (id, parse(s, mac)));
    }
    out.into_iter()
        .chain(
            LEADER_DEFAULTS
                .iter()
                .filter(|(id, _)| !overrides.contains_key(*id))
                .map(|&(id, key)| (id, parse(&format!("{LEADER} {key}"), mac))),
        )
        .filter_map(|(id, c)| Some((id, c?)))
        .collect()
}

const DOUBLE: Duration = Duration::from_millis(300);

/// Two lone Shift taps within 300 ms; any other key or a mouse press between them resets it. GPUI
/// reports a lone modifier as a keystroke of its own on release, even after a Shift-click.
#[derive(Default)]
pub struct DoubleShift {
    last: Option<Instant>,
}

impl DoubleShift {
    pub fn key(&mut self, k: &Keystroke, now: Instant) -> bool {
        let lone = k.key == "shift" && k.modifiers == Modifiers::none();
        let fired = lone
            && self
                .last
                .is_some_and(|t| now.saturating_duration_since(t) <= DOUBLE);
        self.last = (lone && !fired).then_some(now);
        fired
    }

    pub fn reset(cx: &mut App) {
        cx.default_global::<DoubleShift>().last = None;
    }
}

impl Global for DoubleShift {}

struct Bound {
    visible: Vec<(&'static str, Chord)>,
    hidden: Vec<(&'static str, Chord)>,
    config: Keymap,
}

impl Global for Bound {}

fn matches_keys(c: &Keys, k: &Keystroke) -> bool {
    let m = &k.modifiers;
    (c.ctrl, c.alt, c.shift, c.meta) == (m.control, m.alt, m.shift, m.platform) && c.key == k.key
}

impl Bound {
    fn key_in(list: &[(&'static str, Chord)], k: &Keystroke) -> Option<&'static str> {
        list.iter().find_map(|(id, c)| {
            let Chord::Keys(c) = c else { return None };
            matches_keys(c, k).then_some(*id)
        })
    }

    fn visible_action(&self, k: &Keystroke) -> Option<&'static str> {
        Self::key_in(&self.visible, k)
    }

    fn hidden_action(&self, k: &Keystroke) -> Option<&'static str> {
        Self::key_in(&self.hidden, k)
    }
}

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

fn is_navigation_only(c: &Chord) -> bool {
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

fn action_allowed_in_terminal(id: &str, default_pass: bool, cfg: &TerminalKeys) -> bool {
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

fn shifted_for_terminal(
    id: &str,
    k: &Keys,
    visible: &[(&'static str, Chord)],
    terminal: &TerminalKeys,
    mac: bool,
) -> Option<Keys> {
    if mac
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
                let direct = default_passes_terminal(k.ctrl, k.alt, k.shift, k.meta, &k.key, mac);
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

fn reaches_terminal(id: &str, bound: &Bound, mac: bool) -> bool {
    reaches_terminal_with(id, &bound.visible, &bound.config.terminal, mac)
}

fn toggle_terminal_keys(id: &str, bound: &Bound, mac: bool) -> TerminalKeys {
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

fn terminal_key_for(k: &Keystroke, bound: &Bound, mac: bool) -> TerminalKey {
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
    if let Some(id) = bound.visible_action(k) {
        return if action_allowed_in_terminal(id, direct_pass, &bound.config.terminal) {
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
        if let Some(id) = bound.visible_action(&unshifted) {
            return if action_allowed_in_terminal(id, true, &bound.config.terminal) {
                TerminalKey::Dispatch(id)
            } else {
                TerminalKey::Shell
            };
        }
    }
    if let Some(id) = bound.hidden_action(k)
        && action_allowed_in_terminal(id, direct_pass, &bound.config.terminal)
    {
        return TerminalKey::Pass;
    }
    TerminalKey::Shell
}

pub(crate) fn terminal_key(k: &Keystroke, cx: &App) -> TerminalKey {
    let Some(bound) = cx.try_global::<Bound>() else {
        return TerminalKey::Shell;
    };
    terminal_key_for(k, bound, MAC)
}

/// The action bound to `k`, if any.
pub fn action_of(k: &Keystroke, cx: &App) -> Option<&'static str> {
    let bound = cx.try_global::<Bound>()?;
    bound.visible_action(k).or_else(|| bound.hidden_action(k))
}

/// A tooltip: the title, and the action's chord when it has one.
pub fn tip(title: &str, id: &str, cx: &App) -> String {
    format!("{title}  {}", chord_for(id, cx))
        .trim_end()
        .to_string()
}

pub fn tip_in(title: &str, id: &str, window: &Window, cx: &App) -> String {
    format!("{title}  {}", chord_for_in(id, window, cx))
        .trim_end()
        .to_string()
}

fn format_for(id: &str, bound: &Bound, terminal: bool, mac: bool) -> String {
    let Some((_, c)) = bound.visible.iter().find(|(i, _)| *i == id) else {
        return String::new();
    };
    if terminal
        && let Chord::Keys(k) = c
        && let Some(shifted) =
            shifted_for_terminal(id, k, &bound.visible, &bound.config.terminal, mac)
    {
        return format_key(&shifted, mac);
    }
    format(c, mac)
}

/// The chord shown next to an action's name; empty when unbound.
pub fn chord_for(id: &str, cx: &App) -> String {
    chord_for_context(id, false, cx)
}

pub fn chord_for_in(id: &str, window: &Window, cx: &App) -> String {
    chord_for_context(id, in_terminal(window, cx), cx)
}

pub fn chord_for_context(id: &str, terminal: bool, cx: &App) -> String {
    cx.try_global::<Bound>()
        .map_or_else(String::new, |b| format_for(id, b, terminal, MAC))
}

/// The action's first single-stroke chord in GPUI keystroke syntax, e.g. `cmd-8` or `ctrl-8`.
pub fn keystroke_for(id: &str, cx: &App) -> Option<String> {
    let bound = cx.try_global::<Bound>()?;
    bound.visible.iter().find_map(|(i, c)| {
        let Chord::Keys(k) = c else { return None };
        (*i == id).then(|| k.keystroke())
    })
}

pub(crate) fn continuations(
    window: &Window,
    cx: &App,
) -> Vec<(&'static str, String, &'static str)> {
    let Some(prefix) = window.pending_input_keystrokes() else {
        return Vec::new();
    };
    let os = cx.platform_info().os;
    let available = actions::all(cx);
    let hidden: Vec<Vec<String>> = cx
        .try_global::<Bound>()
        .map(|b| b.hidden.iter().map(|(_, c)| strokes(c)).collect())
        .unwrap_or_default();
    let mut rows = Vec::new();
    for binding in window.possible_bindings_for_input(prefix) {
        let Some(run) = binding.action().as_any().downcast_ref::<Run>() else {
            continue;
        };
        let seq: Vec<String> = binding
            .keystrokes()
            .iter()
            .map(|k| {
                let m = k.modifiers();
                let mut s = String::new();
                if m.control {
                    s.push_str("ctrl-");
                }
                if m.alt {
                    s.push_str("alt-");
                }
                if m.shift {
                    s.push_str("shift-");
                }
                if m.platform {
                    s.push_str("cmd-");
                }
                s.push_str(k.key());
                s
            })
            .collect();
        if hidden.contains(&seq) {
            continue;
        }
        let Some((action, _)) = available.iter().find(|(a, on)| a.id == run.0 && *on) else {
            continue;
        };
        let keys = binding.keystrokes()[prefix.len()..]
            .iter()
            .map(|k| k.display(os).to_string())
            .collect::<Vec<_>>()
            .join(" ");
        if !rows
            .iter()
            .any(|(id, key, _)| *id == action.id || *key == keys)
        {
            rows.push((action.id, keys, action.title));
        }
    }
    rows
}

pub struct Tips;

impl ui::KeyTips for Tips {
    fn chord_for(&self, id: &str, cx: &App) -> String {
        chord_for(id, cx)
    }

    fn keystroke_for(&self, id: &str, cx: &App) -> Option<String> {
        keystroke_for(id, cx)
    }

    fn chord_for_in(&self, id: &str, window: &Window, cx: &App) -> String {
        chord_for_in(id, window, cx)
    }
}

pub fn register(cx: &mut App) -> Vec<actions::Registration> {
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "leader",
            since: "0.9.0",
            welcome: true,
            order: 80,
            title: "Leader key",
            steps: vec![crate::tour::Step {
                target: "rail.overview",
                title: "The leader key",
                body: "Press the leader anywhere—including text fields and terminals—then a single key to jump to any screen.",
                chord: Some(crate::tour::Chord::Keys(LEADER)),
                prepare: Some(crate::tour::prepare_overview),
            }],
        },
    );
    vec![actions::register(
        cx,
        "keymap.sheet",
        "Keyboard Shortcuts",
        actions::Group::View,
        open_sheet,
    )]
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    Pickers,
    Screens,
    Panes,
    Actions,
    Review,
}

impl Family {
    const ALL: [Self; 5] = [
        Self::Pickers,
        Self::Screens,
        Self::Panes,
        Self::Actions,
        Self::Review,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::Pickers => "Pickers",
            Self::Screens => "Screens",
            Self::Panes => "Panes & Tabs",
            Self::Actions => "Actions",
            Self::Review => "Review",
        }
    }

    fn of(id: &str) -> Self {
        match id {
            "search.everywhere" | "file.goto" | "find.inFiles" | "action.find" | "file.recent"
            | "session.switch" | "workspace.switch" | "tabs.switcher" | "tabs.switcherBack"
            | "vcs.checkout" | "vcs.popup" | "waiting.show" | "editor.gotoLine" | "hints.open"
            | "keymap.sheet" | "peek.toggle" => Self::Pickers,
            "session.archive" | "session.chatOnly" => Self::Screens,
            _ if id.starts_with("review.") => Self::Review,
            _ if id.starts_with("pane.")
                || id.starts_with("tab.")
                || id.starts_with("tabs.")
                || id.starts_with("nav.")
                || matches!(id, "session.prev" | "session.next") =>
            {
                Self::Panes
            }
            _ if (id.starts_with("panel.")
                && !matches!(id, "panel.terminal" | "panel.terminalLocal"))
                || id.starts_with("room.") =>
            {
                Self::Screens
            }
            _ => Self::Actions,
        }
    }
}

fn chords_for_sheet(id: &str, terminal: bool, cx: &App) -> Vec<String> {
    let Some(bound) = cx.try_global::<Bound>() else {
        return vec![];
    };
    bound
        .visible
        .iter()
        .filter(|(i, _)| *i == id)
        .map(|(_, c)| {
            if terminal
                && let Chord::Keys(k) = c
                && let Some(shifted) =
                    shifted_for_terminal(id, k, &bound.visible, &bound.config.terminal, MAC)
            {
                format_key(&shifted, MAC)
            } else {
                format(c, MAC)
            }
        })
        .collect()
}

fn sheet_rows(family: Option<Family>, terminal: bool, cx: &App) -> Vec<ui::Row> {
    let all = actions::all(cx);
    let single = family.map(|f| [f]);
    let families = single.as_ref().map_or(&Family::ALL[..], |s| &s[..]);
    let mut rows = Vec::new();
    for &fam in families {
        for &(action, available) in &all {
            if Family::of(action.id) != fam {
                continue;
            }
            let chords = chords_for_sheet(action.id, terminal, cx);
            let chord_display = (!chords.is_empty()).then(|| chords.join(" · "));
            let raw_search = cx
                .try_global::<Bound>()
                .map(|b| {
                    b.visible
                        .iter()
                        .filter(|(i, _)| *i == action.id)
                        .map(|(_, c)| chord_text(c, MAC))
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_default();
            let mut row = ui::Row::new(action.title)
                .id(action.id)
                .detail(if family.is_none() {
                    fam.title()
                } else {
                    action.id
                })
                .search(format!("{} {} {}", action.id, fam.title(), raw_search));
            if let Some(chord) = chord_display {
                row = row.chord(chord);
            }
            if available && action.id != "keymap.sheet" {
                let id = action.id;
                row = row.open(move |window, cx| {
                    ui::overlay::close(window, cx);
                    actions::dispatch(window, cx, id);
                });
            }
            rows.push(row);
        }
    }
    rows
}

/// Opens or closes the keyboard shortcuts screen.
pub fn open_sheet(window: &mut Window, cx: &mut App) {
    let terminal = in_terminal(window, cx);
    let mut screen = ui::Screen::new("keymap.sheet", "Keyboard Shortcuts")
        .action("keymap.sheet")
        .empty("No matching shortcuts.")
        .open_label("Run")
        .section("All", move |cx| sheet_rows(None, terminal, cx));
    for fam in Family::ALL {
        screen = screen.section(fam.title(), move |cx| sheet_rows(Some(fam), terminal, cx));
    }
    screen = screen
        .detail(move |row, _, cx| {
            let t = theme(cx);
            let id = row.id.clone();
            let fam = Family::of(&id).title();
            let chords = chords_for_sheet(&id, terminal, cx);
            let in_term = cx
                .try_global::<Bound>()
                .is_some_and(|b| reaches_terminal(&id, b, MAC));
            div()
                .flex()
                .flex_col()
                .gap(space::LG)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(space::XS)
                        .child(
                            div()
                                .text_size(text::title())
                                .text_color(t.fg)
                                .child(row.label.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(space::SM)
                                .text_size(text::small())
                                .text_color(t.muted)
                                .child(fam)
                                .child("·")
                                .child(div().font_family(mono(cx)).child(id)),
                        ),
                )
                .child(if chords.is_empty() {
                    div()
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child("No default shortcut. Bind one in Settings → Keymap.")
                } else {
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(space::SM)
                        .children(chords.into_iter().map(|c| ui::kbd(c, cx)))
                })
                .when(in_term, |d| {
                    d.child(
                        div()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child("Reaches the app from a focused terminal."),
                    )
                })
                .into_any_element()
        })
        .primary("Edit in Settings", |window, cx| {
            ui::overlay::close(window, cx);
            crate::settings::open(cx, "keymap");
        });
    ui::screen::toggle(screen, window, cx);
}

/// Reads `keymap.json` on the pool, then binds; menus showing chords are built once it resolves.
pub fn load(core: Arc<AppState>, cx: &mut App) -> Task<()> {
    let keymap = blocking::run(cx, move || core.read_keymap());
    kernel::spawn(cx, async move |cx| {
        let keymap = keymap.await;
        cx.update(|cx| match keymap {
            Ok(keymap) => bind_config(&keymap, cx),
            Err(problem) => {
                kernel::activity::Activity::config_problem(&problem, cx);
                bind_config(&Keymap::default(), cx);
            }
        });
    })
}

/// Replaces Detached's bindings and keeps the kit's and the switcher's.
pub fn bind(overrides: &BTreeMap<String, String>, cx: &mut App) {
    bind_config(
        &Keymap {
            overrides: overrides.clone(),
            ..Keymap::default()
        },
        cx,
    );
}

pub fn bind_config(config: &Keymap, cx: &mut App) {
    ui::set_key_tips(Tips, cx);
    let visible = bindings(&config.overrides, MAC);
    let hidden: Vec<_> = hidden_defaults(MAC)
        .into_iter()
        .filter(|(id, c)| {
            !config.overrides.contains_key(*id) && !visible.iter().any(|(_, v)| conflict(c, v))
        })
        .collect();
    let reloading = cx.try_global::<Bound>().is_some();
    if reloading {
        let other: Vec<_> = cx
            .key_bindings()
            .borrow()
            .bindings()
            .filter(|binding| {
                let action = binding.action().as_any();
                !action.is::<Run>() && !action.is::<actions::JumpRecent>()
            })
            .cloned()
            .collect();
        cx.clear_key_bindings();
        cx.bind_keys(other);
        DoubleShift::reset(cx);
    }
    // Bound after the kit's, so in the viewer they beat its editor's Outdent, Indent and Replace.
    let viewer = format!("{VIEWER} > Input");
    let contexts =
        [CONTEXT, &viewer].map(|c| KeyBindingContextPredicate::parse(c).ok().map(Rc::new));
    let review = [
        KeyBindingContextPredicate::parse("Review && !Input && !Terminal")
            .ok()
            .map(Rc::new),
    ];
    let diff = [
        KeyBindingContextPredicate::parse("Diff && !Input && !Terminal")
            .ok()
            .map(Rc::new),
    ];
    let jira_board =
        [
            KeyBindingContextPredicate::parse("JiraBoard && !Input && !Terminal && !DrawnMenu")
                .ok()
                .map(Rc::new),
        ];
    let navigation = [KeyBindingContextPredicate::parse(NAVIGATION)
        .ok()
        .map(Rc::new)];
    // GPUI tries the latest binding of a chord first: hidden first, then visible in reverse.
    let mut keys = vec![];
    for (id, c) in hidden.iter().rev().chain(visible.iter().rev()) {
        let keystroke = match c {
            Chord::DoubleShift => continue,
            Chord::Keys(k) => k.keystroke(),
            Chord::Sequence(keys) => keys
                .iter()
                .map(Keys::keystroke)
                .collect::<Vec<_>>()
                .join(" "),
        };
        let nav_only = is_navigation_only(c);
        let scopes = if id.starts_with("review.") {
            &review[..]
        } else if id.starts_with("jira.board.") {
            &jira_board[..]
        } else if matches!(*id, "diff.next" | "diff.prev")
            && nav_only
            && !config.overrides.contains_key(*id)
        {
            &diff[..]
        } else if nav_only {
            &navigation[..]
        } else {
            &contexts[..]
        };
        for context in scopes {
            let run = Box::new(Run(id));
            keys.extend(KeyBinding::load(&keystroke, run, context.clone(), false, None, cx).ok());
        }
    }
    let picker_contexts: Vec<_> = ["Palette", "Palette > Input", "Places", "Places > Input"]
        .into_iter()
        .filter_map(|ctx| KeyBindingContextPredicate::parse(ctx).ok().map(Rc::new))
        .collect();
    for i in 0..9 {
        for context in &picker_contexts {
            keys.extend(
                KeyBinding::load(
                    &format!("secondary-{}", i + 1),
                    Box::new(actions::JumpRecent(i)),
                    Some(context.clone()),
                    false,
                    None,
                    cx,
                )
                .ok(),
            );
        }
    }
    if !reloading {
        cx.intercept_keystrokes(|e, w, cx| crate::shell::label_key(&e.keystroke, w, cx))
            .detach();
        cx.observe_keystrokes(move |e, window, cx| {
            let now = cx.background_executor().now();
            if cx.default_global::<DoubleShift>().key(&e.keystroke, now)
                && let Some(id) = cx.try_global::<Bound>().and_then(|b| {
                    let &(id, _) = b.visible.iter().find(|(_, c)| *c == Chord::DoubleShift)?;
                    let ok = !in_terminal(window, cx)
                        || action_allowed_in_terminal(id, true, &b.config.terminal);
                    ok.then_some(id)
                })
            {
                actions::dispatch(window, cx, id);
            }
        })
        .detach();
    }
    cx.bind_keys(keys);
    cx.set_global(Bound {
        visible,
        hidden,
        config: config.clone(),
    });
}

fn strokes(chord: &Chord) -> Vec<String> {
    match chord {
        Chord::Keys(key) => vec![key.keystroke()],
        Chord::Sequence(keys) => keys.iter().map(Keys::keystroke).collect(),
        Chord::DoubleShift => vec!["Double Shift".into()],
    }
}

fn disjoint_scopes(a: &str, b: &str) -> bool {
    let scope = |id: &str| {
        if id.starts_with("review.") {
            "review"
        } else if id.starts_with("jira.board.") {
            "jira.board"
        } else {
            ""
        }
    };
    let (sa, sb) = (scope(a), scope(b));
    !sa.is_empty() && !sb.is_empty() && sa != sb
}

fn conflict(candidate: &Chord, existing: &Chord) -> bool {
    let a = strokes(candidate);
    let b = strokes(existing);
    a.starts_with(&b) || b.starts_with(&a)
}

fn chord_text(c: &Chord, mac: bool) -> String {
    let key = |k: &Keys| {
        let mut parts: Vec<&str> = [
            (k.ctrl, "ctrl"),
            (k.meta, if mac { "cmd" } else { "super" }),
            (k.alt, "alt"),
            (k.shift, "shift"),
        ]
        .into_iter()
        .filter_map(|(on, name)| on.then_some(name))
        .collect();
        parts.push(&k.key);
        parts.join("+")
    };
    match c {
        Chord::DoubleShift => "double shift".into(),
        Chord::Keys(k) => key(k),
        Chord::Sequence(keys) => keys.iter().map(key).collect::<Vec<_>>().join(" "),
    }
}

fn matches_chord(chord: &Chord, query: &str, parsed: Option<&[String]>, mac: bool) -> bool {
    format(chord, mac).to_lowercase().contains(query)
        || chord_text(chord, mac).contains(query)
        || parsed.is_some_and(|q| strokes(chord).windows(q.len()).any(|w| w == q))
}

/// The Keymap page of Settings.
pub fn page(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx: &mut Context<Page>| {
        let query = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Filter by action, id, or shortcut…")
        });
        let _query = cx.subscribe(&query, |page: &mut Page, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                if page.editing.is_some() {
                    page.cancel_edit();
                    page.return_focus = None;
                }
                cx.notify();
            }
        });
        let this = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |e, window, cx| {
            let took = this.update(cx, |page, cx| page.record(&e.keystroke, window, cx));
            if matches!(took, Ok(true)) {
                cx.stop_propagation();
            }
        });
        Page {
            query,
            capture: cx.focus_handle(),
            return_focus: None,
            editing: None,
            recorded: Vec::new(),
            shift: DoubleShift::default(),
            saving: false,
            error: None,
            _keys: keys,
            _query,
        }
    })
    .into()
}

struct Page {
    query: Entity<InputState>,
    capture: FocusHandle,
    return_focus: Option<FocusHandle>,
    editing: Option<&'static str>,
    recorded: Vec<String>,
    shift: DoubleShift,
    saving: bool,
    error: Option<String>,
    _keys: Subscription,
    _query: Subscription,
}

impl Page {
    fn start(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_none() {
            self.return_focus = window.focused(cx);
        }
        self.editing = Some(id);
        self.recorded.clear();
        self.error = None;
        self.shift.last = None;
        DoubleShift::reset(cx);
        self.capture.focus(window, cx);
        cx.notify();
    }

    fn record(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.editing.is_none() || self.saving || !self.capture.is_focused(window) {
            return false;
        }
        if k.key.eq_ignore_ascii_case("escape") && !k.modifiers.modified() {
            self.finish(window, cx);
            return true;
        }
        let now = cx.background_executor().now();
        if self.shift.key(k, now) {
            self.recorded = vec!["Double Shift".into()];
        } else if let Some(key) = key_name(&k.key) {
            let m = k.modifiers;
            let keys = Keys {
                ctrl: m.control,
                alt: m.alt,
                shift: m.shift,
                meta: m.platform,
                label: key.clone(),
                key,
            };
            if self.recorded == ["Double Shift"] {
                self.recorded.clear();
            }
            self.recorded.push(format_recorded(&keys, MAC));
        }
        self.error = None;
        cx.notify();
        true
    }

    fn cancel_edit(&mut self) {
        self.editing = None;
        self.recorded.clear();
        self.error = None;
    }

    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_edit();
        if let Some(focus) = self.return_focus.take() {
            focus.focus(window, cx);
        }
        cx.notify();
    }

    fn write_override(
        &mut self,
        id: &'static str,
        current: Keymap,
        chord: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let core = kernel::core(cx).clone();
        let saved = blocking::run(cx, move || {
            core.write_keymap_override(&current, id, chord.as_deref())
        });
        self.saving = true;
        self.error = None;
        cx.notify();
        let window = window.window_handle();
        kernel::spawn_entity(cx, async move |this, cx| {
            let result = saved.await;
            cx.update(|cx| {
                if let Ok(keymap) = &result {
                    bind_config(keymap, cx);
                }
                let _ = cx.update_window(window, |_, window, cx| {
                    let _ = this.update(cx, |page, cx| {
                        page.saving = false;
                        match result {
                            Ok(_) if page.editing == Some(id) => page.finish(window, cx),
                            Ok(_) => page.error = None,
                            Err(error) => page.error = Some(error.to_string()),
                        }
                        cx.notify();
                    });
                });
            });
        })
        .detach();
    }

    fn toggle_terminal(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let Some(bound) = cx.try_global::<Bound>() else {
            return;
        };
        let current = bound.config.clone();
        let next = toggle_terminal_keys(id, bound, MAC);
        let core = kernel::core(cx).clone();
        let saved = blocking::run(cx, move || core.write_keymap_terminal(&current, next));
        self.saving = true;
        self.error = None;
        cx.notify();
        let window = window.window_handle();
        kernel::spawn_entity(cx, async move |this, cx| {
            let result = saved.await;
            cx.update(|cx| {
                if let Ok(keymap) = &result {
                    bind_config(keymap, cx);
                }
                let _ = cx.update_window(window, |_, _, cx| {
                    let _ = this.update(cx, |page, cx| {
                        page.saving = false;
                        page.error = result.err().map(|e| e.to_string());
                        cx.notify();
                    });
                });
            });
        })
        .detach();
    }

    fn save(&mut self, unbind: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.editing.filter(|_| !self.saving) else {
            return;
        };
        let current = cx
            .try_global::<Bound>()
            .map_or_else(Keymap::default, |b| b.config.clone());
        let chord = if unbind {
            String::new()
        } else {
            self.recorded.join(" ")
        };
        if !unbind {
            let Some(candidate) = parse(&chord, MAC) else {
                return;
            };
            if MAC
                && ["Cmd+Q", "Cmd+H", "Alt+Cmd+H", "Cmd+M"]
                    .iter()
                    .filter_map(|s| parse(s, MAC))
                    .any(|other| conflict(&candidate, &other))
            {
                self.error = Some("This shortcut is reserved by the macOS menu.".into());
                cx.notify();
                return;
            }
            if let Some((other, other_chord)) =
                bindings(&current.overrides, MAC)
                    .into_iter()
                    .find(|(other, keys)| {
                        *other != id && !disjoint_scopes(id, other) && conflict(&candidate, keys)
                    })
            {
                let title = actions::find(other).map_or(other, |a| a.title);
                self.error = Some(format!(
                    "Conflicts with {title} ({})",
                    format(&other_chord, MAC)
                ));
                cx.notify();
                return;
            }
        }
        self.write_override(id, current, Some(chord), window, cx);
    }

    fn reset(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        if self.editing.is_some() {
            self.cancel_edit();
            self.return_focus = None;
        }
        let current = cx
            .try_global::<Bound>()
            .map_or_else(Keymap::default, |b| b.config.clone());
        if !current.overrides.contains_key(id) {
            return;
        }
        let active = bindings(&current.overrides, MAC);
        let restored = bindings(&BTreeMap::new(), MAC);
        if let Some((other, other_chord)) = restored
            .iter()
            .filter(|(action, _)| *action == id)
            .find_map(|(_, candidate)| {
                active.iter().find(|(other, keys)| {
                    *other != id && !disjoint_scopes(id, other) && conflict(candidate, keys)
                })
            })
        {
            let title = actions::find(other).map_or(*other, |a| a.title);
            self.error = Some(format!(
                "Conflicts with {title} ({})",
                format(other_chord, MAC)
            ));
            cx.notify();
            return;
        }
        self.write_override(id, current, None, window, cx);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        if self.editing.is_some() {
            self.cancel_edit();
            self.return_focus = None;
        }
        let core = kernel::core(cx).clone();
        let loaded = blocking::run(cx, move || core.read_keymap());
        self.saving = true;
        cx.notify();
        kernel::spawn_entity(cx, async move |this, cx| {
            let result = loaded.await;
            if let Ok(keymap) = &result {
                cx.update(|cx| bind_config(keymap, cx));
            }
            this.update(cx, |page, cx| {
                page.saving = false;
                page.error = result.err().map(|e| e.error);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use actions::Group::*;
        let t = theme(cx);
        let file = kernel::core(cx).config_dir.join("keymap.json");
        let custom = item(
            "Custom chords",
            Some("Record a chord or sequence, or reload changes from the file.".into()),
            cx,
        )
        .id("settings.keymapNote")
        .test_support()
        .child(path("settings.keymapFile", file.display().to_string(), cx))
        .child(button(
            "keymap.reload",
            "Reload",
            !self.saving,
            cx,
            |page, _, cx| page.reload(cx),
        ));
        let query = self.query.read(cx).value().trim().to_lowercase();
        let parsed_query = (!query.is_empty())
            .then(|| parse(&query, MAC).map(|c| strokes(&c)))
            .flatten();
        let config = cx.try_global::<Bound>().map(|b| b.config.clone());
        let all = actions::all(cx);
        let groups: Vec<_> = [Search, Navigate, Vcs, Diff, View, Plugins]
            .into_iter()
            .filter_map(|g| {
                let rows: Vec<_> = all
                    .iter()
                    .map(|(a, _)| a)
                    .filter(|a| a.group == g)
                    .filter_map(|a| {
                        let chord = chord_for(a.id, cx);
                        let (matches_shortcut, in_terminal) = cx
                            .try_global::<Bound>()
                            .map(|b| {
                                let hit =
                                    b.visible.iter().filter(|(i, _)| *i == a.id).any(|(_, c)| {
                                        matches_chord(c, &query, parsed_query.as_deref(), MAC)
                                    });
                                (hit, reaches_terminal(a.id, b, MAC))
                            })
                            .unwrap_or_default();
                        if !query.is_empty()
                            && !a.title.to_lowercase().contains(&query)
                            && !a.id.to_lowercase().contains(&query)
                            && !matches_shortcut
                        {
                            return None;
                        }
                        let id = a.id;
                        let editing = self.editing == Some(id);
                        let overridden = config
                            .as_ref()
                            .is_some_and(|c| c.overrides.contains_key(id));
                        let forced_shell = config
                            .as_ref()
                            .is_some_and(|c| c.terminal.shell.iter().any(|s| s == id));
                        let badge = (in_terminal || forced_shell).then(|| {
                            let (label, tip) = if in_terminal {
                                (
                                    "terminal",
                                    "Reaches the app from a terminal. Click to send to the shell.",
                                )
                            } else {
                                (
                                    "shell",
                                    "Sent to the shell from a terminal. Click to restore default.",
                                )
                            };
                            let pill =
                                ui::pressable(SharedString::from(format!("keymap.terminal.{id}")))
                                    .role(Role::Button)
                                    .tab_index(0)
                                    .aria_label(label)
                                    .px(space::SM)
                                    .h(ui::theme::scale(px(18.)))
                                    .rounded(radius::PILL)
                                    .bg(t.hover)
                                    .text_size(text::label())
                                    .text_color(t.muted)
                                    .hover(|s| s.text_color(t.fg))
                                    .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                                    .on_hint_click(cx.listener(move |page, _, window, cx| {
                                        page.toggle_terminal(id, window, cx);
                                    }))
                                    .child(label);
                            ui::disabled(pill, self.saving).test_support()
                        });
                        let head = item(div().min_w_0().truncate().child(a.title), None, cx)
                            .min_h(ui::theme::scale(px(34.)))
                            .py(space::XS)
                            .child(
                                div()
                                    .min_w_0()
                                    .max_w(ui::theme::keymap::id_max())
                                    .truncate()
                                    .text_color(t.muted)
                                    .font_family(mono(cx))
                                    .text_size(text::small())
                                    .child(id),
                            )
                            .children(badge)
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .justify_end()
                                    .min_w(ui::theme::scale(px(90.)))
                                    .when(!chord.is_empty(), |d| {
                                        d.child(ui::kbd(chord.clone(), cx))
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_end()
                                    .gap(space::XS)
                                    .w(ui::theme::scale(px(132.)))
                                    .when(!editing && overridden, |d| {
                                        d.child(button(
                                            SharedString::from(format!("keymap.reset.{id}")),
                                            "Reset",
                                            !self.saving,
                                            cx,
                                            move |page, window, cx| page.reset(id, window, cx),
                                        ))
                                    })
                                    .when(!editing, |d| {
                                        d.child(button(
                                            SharedString::from(format!("keymap.record.{id}")),
                                            "Record",
                                            !self.saving,
                                            cx,
                                            move |page, window, cx| page.start(id, window, cx),
                                        ))
                                    }),
                            );
                        Some(
                            div()
                                .id(SharedString::from(format!("keymap.{id}")))
                                .test_support()
                                .aria_label(a.title)
                                .aria_description(SharedString::from(chord))
                                .flex()
                                .flex_col()
                                .child(head)
                                .when(editing, |row| {
                                    row.child(
                                        div()
                                            .flex()
                                            .min_w_0()
                                            .items_center()
                                            .gap(space::SM)
                                            .px(space::LG)
                                            .pb(space::SM)
                                            .child(
                                                div()
                                                    .id("keymap.capture")
                                                    .test_support()
                                                    .track_focus(&self.capture)
                                                    .aria_label("Record shortcut")
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(text::small())
                                                    .text_color(t.muted)
                                                    .child(if self.recorded.is_empty() {
                                                        "Press a shortcut".into()
                                                    } else {
                                                        self.recorded.join(" ")
                                                    }),
                                            )
                                            .child(button(
                                                "keymap.save",
                                                "Save",
                                                !self.recorded.is_empty() && !self.saving,
                                                cx,
                                                |page, window, cx| page.save(false, window, cx),
                                            ))
                                            .child(button(
                                                "keymap.unbind",
                                                "Unbind",
                                                !self.saving,
                                                cx,
                                                |page, window, cx| page.save(true, window, cx),
                                            ))
                                            .child(button(
                                                "keymap.cancel",
                                                "Cancel",
                                                !self.saving,
                                                cx,
                                                |page, window, cx| page.finish(window, cx),
                                            )),
                                    )
                                    .when_some(
                                        self.error.as_ref(),
                                        |row, error| {
                                            row.child(
                                                div()
                                                    .id("keymap.error")
                                                    .test_support()
                                                    .aria_label(error.clone())
                                                    .px(space::LG)
                                                    .pb(space::SM)
                                                    .text_size(text::small())
                                                    .text_color(t.error)
                                                    .child(error.clone()),
                                            )
                                        },
                                    )
                                }),
                        )
                    })
                    .collect();
                if rows.is_empty() {
                    return None;
                }
                let title = match g {
                    Vcs => "Version control".to_string(),
                    g => format!("{g:?}"),
                };
                Some(card(Some(&title), None, rows, cx))
            })
            .collect();
        let search = ui::input(&self.query, cx)
            .id("keymap.search")
            .aria_label("Filter shortcuts");
        let empty = (groups.is_empty() && !query.is_empty()).then(|| {
            card(
                None,
                None,
                [item("No shortcuts match.", None, cx)
                    .id("keymap.empty")
                    .test_support()
                    .aria_label("No shortcuts match.")],
                cx,
            )
        });
        layout(
            "settings.keymap",
            "Keymap",
            "Shortcuts by action.",
            None,
            cx,
        )
        .child(card(None, None, [custom], cx))
        .child(search)
        .when_some(
            self.error.as_ref().filter(|_| self.editing.is_none()),
            |page, error| {
                page.child(
                    div()
                        .id("keymap.error")
                        .test_support()
                        .aria_label(error.clone())
                        .text_color(t.error)
                        .child(error.clone()),
                )
            },
        )
        .children(empty)
        .children(groups)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui_kit::component::input::{Editor, EditorState};
    use gpui_kit::{
        AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement,
        KeybindingKeystroke, OperatingSystem, ParentElement, Render, TestAppContext,
        VisualTestContext, Window, div, prelude::FluentBuilder,
    };

    use super::*;

    fn keys(s: &str) -> Keys {
        match parse(s, true) {
            Some(Chord::Keys(k)) => k,
            c => panic!("{s}: {c:?}"),
        }
    }

    #[test]
    fn parses_modifiers_and_keys() {
        let o = Keys {
            meta: true,
            shift: true,
            key: "o".into(),
            label: "O".into(),
            ..Keys::default()
        };
        assert_eq!(parse("Cmd+Shift+O", true), Some(Chord::Keys(o)));
        assert_eq!(keys("Ctrl+V").keystroke(), "ctrl-v");
        assert_eq!(keys("F7").keystroke(), "f7");
        assert_eq!(keys("Shift+F7").keystroke(), "shift-f7");
        assert_eq!(keys("Cmd+[").keystroke(), "cmd-[");
        assert_eq!(keys("Cmd+]").keystroke(), "cmd-]");
        assert_eq!(keys("cmd+alt+z").keystroke(), "alt-cmd-z");
        assert_eq!(keys("Cmd+1").keystroke(), "cmd-1");
        assert_eq!(keys("Cmd++").keystroke(), "cmd-+");
        assert_eq!(keys("Cmd+Esc").keystroke(), "cmd-escape");
        assert_eq!(parse("Double Shift", true), Some(Chord::DoubleShift));
        assert_eq!(parse(" double  SHIFT ", true), Some(Chord::DoubleShift));
    }

    #[test]
    fn rejects_invalid_chords() {
        for s in [
            "",
            "Cmd+",
            "Hyper+X",
            "Cmd+Shift",
            "F25",
            "Cmd+Foo",
            "Cmd+é",
        ] {
            assert_eq!(parse(s, true), None, "{s}");
        }
    }

    #[test]
    fn formats_with_macos_symbols() {
        let f = |s| format(&parse(s, true).unwrap(), true);
        assert_eq!(f("Cmd+Shift+O"), "⇧⌘O");
        assert_eq!(f("Ctrl+V"), "⌃V");
        assert_eq!(f("Cmd+["), "⌘[");
        assert_eq!(f("Double Shift"), "⇧⇧");
    }

    #[test]
    fn reads_cmd_as_ctrl_on_windows_and_linux() {
        let c = parse("Cmd+Shift+O", false).unwrap();
        let Chord::Keys(k) = &c else { panic!() };
        assert!(k.ctrl && !k.meta && k.shift);
        assert_eq!(format(&c, false), "Ctrl+Shift+O");
        assert_eq!(
            format(&parse("Meta+Alt+[", false).unwrap(), false),
            "Alt+Super+["
        );
        assert_eq!(
            format(&parse("Super+Alt+[", false).unwrap(), false),
            "Alt+Super+["
        );
        assert_eq!(format(&Chord::DoubleShift, false), "Shift Shift");
    }

    /// GPUI matches the typed key, which on a non-Latin layout is its Latin equivalent.
    fn matches(chord: &str, key: &str, key_char: Option<&str>, m: Modifiers) -> bool {
        let target =
            Keystroke::parse_with_os(&keys(chord).keystroke(), OperatingSystem::Mac).unwrap();
        let typed = Keystroke {
            modifiers: m,
            key: key.into(),
            key_char: key_char.map(Into::into),
        };
        typed.should_match(&KeybindingKeystroke::from_keystroke(target))
    }

    fn cmd() -> Modifiers {
        Modifiers::command()
    }

    #[test]
    fn matches_other_layouts_by_their_latin_key() {
        assert!(matches("Cmd+[", "[", None, cmd()));
        assert!(matches("Cmd+[", "[", Some("х"), cmd()));
        assert!(matches(
            "Cmd+Shift+O",
            "o",
            Some("Щ"),
            Modifiers {
                shift: true,
                ..cmd()
            }
        ));
        assert!(!matches("Cmd+E", "r", None, cmd()));
    }

    #[test]
    fn requires_exact_modifiers() {
        let shift = Modifiers::shift();
        assert!(matches("F7", "f7", None, Modifiers::none()));
        assert!(!matches("F7", "f7", None, shift));
        assert!(matches("Shift+F7", "f7", None, shift));
        assert!(!matches("Cmd+Shift+O", "o", None, cmd()));
        assert!(!matches("Ctrl+V", "v", None, cmd()));
    }

    #[test]
    fn binds_every_default_to_an_action_and_keeps_reserved_chords_free() {
        for mac in [true, false] {
            let b = bindings(&BTreeMap::new(), mac);
            for (id, _) in defaults(mac) {
                assert!(actions::find(id).is_some(), "{id}");
                assert!(b.iter().any(|(i, _)| *i == id), "{id}");
            }
            for (id, s) in RESERVED {
                assert!(actions::find(id).is_none(), "{id}");
                assert!(defaults(mac).all(|(_, d)| d != *s), "{s}");
            }
            assert!(
                b.iter().all(|(i, _)| *i != "remote.connect"),
                "remote.connect must be unbound"
            );
        }
        let first = |id: &str, mac: bool| {
            bindings(&BTreeMap::new(), mac)
                .into_iter()
                .find(|(i, _)| *i == id)
                .map(|(_, c)| format(&c, mac))
        };
        assert_eq!(first("vcs.popup", true).as_deref(), Some("⇧⌘G"));
        assert_eq!(first("vcs.popup", false).as_deref(), Some("Ctrl+Shift+G"));
        assert_eq!(first("nav.back", false).as_deref(), Some("Alt+Left"));
        assert_eq!(
            first("pane.focusLeft", false).as_deref(),
            Some("Ctrl+Shift+Left")
        );
        assert_eq!(first("pane.next", false).as_deref(), Some("F6"));
        assert_eq!(first("app.quit", false).as_deref(), Some("Ctrl+Q"));
        assert_eq!(first("app.quit", true), None);
        assert_eq!(first("tabs.prev", false).as_deref(), Some("Ctrl+PgUp"));
        assert_eq!(
            first("tab.moveLeft", false).as_deref(),
            Some("Ctrl+Shift+PgUp")
        );
        assert_eq!(first("tab.moveUp", false), None);
        assert_eq!(
            first("pane.splitRight", false).as_deref(),
            Some("Ctrl+Shift+Space Right")
        );
    }

    #[test]
    fn conflicts_include_normalized_chords_and_prefixes() {
        let parsed = |s| parse(s, false).unwrap();
        assert!(conflict(&parsed("Cmd+G"), &parsed("Ctrl+G")));
        assert!(conflict(&parsed("Ctrl+G"), &parsed("Ctrl+G R")));
        assert!(conflict(&parsed("Ctrl+G R"), &parsed("Ctrl+G")));
        assert!(!conflict(&parsed("Ctrl+G R"), &parsed("Ctrl+G O")));
        assert!(!conflict(&parsed("Double Shift"), &parsed("Shift+F7")));
    }

    #[test]
    fn keymap_md_lists_every_action_with_its_default_chord() {
        let md = include_str!("../../../docs/KEYMAP.md");
        let mac_defaults: Vec<_> = defaults(true).collect();
        let linux_defaults: Vec<_> = defaults(false).collect();
        for a in actions::ACTIONS {
            let id = format!("`{}`", a.id);
            let row = md
                .lines()
                .find(|l| l.split('|').nth(1).is_some_and(|ids| ids.contains(&id)));
            let row = row.unwrap_or_else(|| panic!("{} is not in docs/KEYMAP.md", a.id));
            let keys = row.split('|').nth(3).unwrap().trim();
            let mac_chords: Vec<_> = mac_defaults
                .iter()
                .filter(|(i, _)| *i == a.id)
                .map(|(_, c)| *c)
                .collect();
            let linux_chords: Vec<_> = linux_defaults
                .iter()
                .filter(|(i, _)| *i == a.id)
                .map(|(_, c)| *c)
                .collect();
            let leader = LEADER_DEFAULTS.iter().find(|(i, _)| *i == a.id);
            if mac_chords.is_empty() && linux_chords.is_empty() && leader.is_none() {
                assert!(matches!(keys, "" | "—"), "{}: {keys}", a.id);
            }
            for chord in &mac_chords {
                assert!(keys.contains(chord), "{}: missing macOS {chord}", a.id);
            }
            for chord in &linux_chords {
                if !mac_chords.contains(chord) {
                    assert!(keys.contains(chord), "{}: missing Linux {chord}", a.id);
                }
            }
            if !mac_chords.is_empty() && linux_chords.is_empty() {
                assert!(
                    keys.contains("unbound on Linux"),
                    "{}: missing Linux unbound note",
                    a.id
                );
            }
            if let Some((_, key)) = leader {
                assert!(
                    keys.contains(&format!("{LEADER} {key}")),
                    "{}: {keys}",
                    a.id
                );
            }
        }
        let doc_ids = md
            .lines()
            .filter_map(|l| l.split('|').nth(1).filter(|_| l.starts_with("| `")))
            .flat_map(|ids| ids.split('`').skip(1).step_by(2));
        for id in doc_ids {
            assert!(
                actions::find(id).is_some(),
                "docs/KEYMAP.md lists unknown {id}"
            );
        }
    }

    #[test]
    fn applies_overrides_and_an_empty_or_invalid_one_unbinds() {
        let o: BTreeMap<String, String> = [
            ("file.goto", "Cmd+Shift+Y"),
            ("nav.back", ""),
            ("diff.next", "nonsense"),
            ("vcs.fetch", "Cmd+Alt+T"),
            ("no.such", "Cmd+J"),
        ]
        .map(|(a, b)| (a.into(), b.into()))
        .into();
        let b = bindings(&o, true);
        let get = |id| b.iter().find(|(i, _)| *i == id).map(|(_, c)| c.clone());
        assert_eq!(get("file.goto"), parse("Cmd+Shift+Y", true));
        assert_eq!(get("nav.back"), None);
        assert_eq!(get("diff.next"), None);
        assert_eq!(get("nav.forward"), parse("Cmd+]", true));
        assert_eq!(get("vcs.fetch"), parse("Cmd+Alt+T", true));
        assert_eq!(b.iter().filter(|(id, _)| *id == "vcs.fetch").count(), 1);
        assert_eq!(get("hints.open"), parse("F", true));
        assert!(b.iter().all(|(i, _)| actions::find(i).is_some()));
    }

    #[test]
    fn a_sequence_override_replaces_direct_and_leader_chords() {
        let overrides = [
            ("session.switch".into(), " Ctrl + G   S  K ".into()),
            ("hints.open".into(), String::new()),
        ]
        .into();
        let bound = bindings(&overrides, false);
        let switch: Vec<_> = bound
            .iter()
            .filter(|(id, _)| *id == "session.switch")
            .map(|(_, chord)| format(chord, false))
            .collect();
        assert_eq!(switch, ["Ctrl+G S K"]);
        assert!(bound.iter().all(|(id, _)| *id != "hints.open"));
        assert!(parse("Ctrl+G Bogus K", true).is_none());
    }

    #[test]
    fn zoom_chords_are_unique_and_an_override_replaces_every_alias() {
        for mac in [true, false] {
            let bound = bindings(&BTreeMap::new(), mac);
            for (id, chord) in bound.iter().filter(|(id, _)| id.starts_with("text.")) {
                assert_eq!(bound.iter().filter(|(_, c)| c == chord).count(), 1, "{id}");
            }
            let overrides = [("text.increase".into(), "Cmd+Alt+=".into())].into();
            let increase: Vec<_> = bindings(&overrides, mac)
                .into_iter()
                .filter_map(|(id, chord)| (id == "text.increase").then_some(chord))
                .collect();
            assert_eq!(increase, [parse("Cmd+Alt+=", mac).unwrap()]);
        }
    }

    fn bound_for(config: Keymap, mac: bool) -> Bound {
        let visible = bindings(&config.overrides, mac);
        let hidden = hidden_defaults(mac)
            .into_iter()
            .filter(|(id, c)| {
                !config.overrides.contains_key(*id) && !visible.iter().any(|(_, v)| conflict(c, v))
            })
            .collect();
        Bound {
            visible,
            hidden,
            config,
        }
    }

    #[test]
    fn terminal_rules_and_shift_display_match_platform_policy() {
        let stroke = |s: &'static str| Keystroke::parse(s).unwrap();

        let mac = bound_for(Keymap::default(), true);
        assert_eq!(
            terminal_key_for(&stroke("cmd-k"), &mac, true),
            TerminalKey::Pass
        );
        assert_eq!(
            terminal_key_for(&stroke("cmd-w"), &mac, true),
            TerminalKey::Pass
        );
        assert_eq!(
            terminal_key_for(&stroke("alt-tab"), &mac, true),
            TerminalKey::Pass
        );
        assert_eq!(
            terminal_key_for(&stroke("alt-shift-tab"), &mac, true),
            TerminalKey::Pass
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-tab"), &mac, true),
            TerminalKey::Pass
        );
        assert_eq!(
            terminal_key_for(&stroke("cmd-shift-space"), &mac, true),
            TerminalKey::Pass
        );
        assert_eq!(
            terminal_key_for(&stroke("cmd-shift-a"), &mac, true),
            TerminalKey::Pass
        );
        assert_eq!(
            terminal_key_for(&stroke("cmd-c"), &mac, true),
            TerminalKey::Shell
        );
        assert_eq!(
            terminal_key_for(&stroke("cmd-v"), &mac, true),
            TerminalKey::Shell
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-w"), &mac, true),
            TerminalKey::Shell
        );
        assert_eq!(
            terminal_key_for(&stroke("escape"), &mac, true),
            TerminalKey::Shell
        );
        assert_eq!(format_for("session.switch", &mac, true, true), "⌘K");
        assert!(reaches_terminal("pane.next", &mac, true));

        let linux = bound_for(Keymap::default(), false);
        assert_eq!(
            terminal_key_for(&stroke("ctrl-shift-k"), &linux, false),
            TerminalKey::Dispatch("session.switch")
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-shift-o"), &linux, false),
            TerminalKey::Dispatch("workspace.switch")
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-shift-b"), &linux, false),
            TerminalKey::Dispatch("vcs.checkout")
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-shift-w"), &linux, false),
            TerminalKey::Pass
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-shift-p"), &linux, false),
            TerminalKey::Pass
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-shift-a"), &linux, false),
            TerminalKey::Pass
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-1"), &linux, false),
            TerminalKey::Pass
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-tab"), &linux, false),
            TerminalKey::Pass
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-pageup"), &linux, false),
            TerminalKey::Pass
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-shift-pagedown"), &linux, false),
            TerminalKey::Pass
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-,"), &linux, false),
            TerminalKey::Pass
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-="), &linux, false),
            TerminalKey::Pass
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl--"), &linux, false),
            TerminalKey::Pass
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-0"), &linux, false),
            TerminalKey::Pass
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-shift-space"), &linux, false),
            TerminalKey::Pass
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-w"), &linux, false),
            TerminalKey::Shell
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-b"), &linux, false),
            TerminalKey::Shell
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-k"), &linux, false),
            TerminalKey::Shell
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-shift-c"), &linux, false),
            TerminalKey::Shell
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-shift-v"), &linux, false),
            TerminalKey::Shell
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-shift-u"), &linux, false),
            TerminalKey::Shell
        );
        assert_eq!(
            terminal_key_for(&stroke("f6"), &linux, false),
            TerminalKey::Shell
        );
        assert_eq!(format_for("session.switch", &linux, false, false), "Ctrl+K");
        assert_eq!(
            format_for("session.switch", &linux, true, false),
            "Ctrl+Shift+K"
        );
        assert_eq!(
            format_for("workspace.switch", &linux, true, false),
            "Ctrl+Shift+O"
        );
        assert_eq!(format_for("tab.close", &linux, true, false), "Ctrl+W");
        assert!(reaches_terminal("session.switch", &linux, false));
        assert!(!reaches_terminal("tab.close", &linux, false));

        let star = bound_for(
            Keymap {
                terminal: TerminalKeys {
                    shell: vec!["*".into()],
                    app: vec!["tab.close".into()],
                },
                ..Keymap::default()
            },
            false,
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-1"), &star, false),
            TerminalKey::Shell
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-shift-k"), &star, false),
            TerminalKey::Shell
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-w"), &star, false),
            TerminalKey::Pass
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-shift-space"), &star, false),
            TerminalKey::Pass
        );
        assert_eq!(terminal_key_for(&shift(), &mac, true), TerminalKey::Pass);
        assert_eq!(terminal_key_for(&shift(), &linux, false), TerminalKey::Pass);
        assert_eq!(terminal_key_for(&shift(), &star, false), TerminalKey::Shell);

        let seq_pass = bound_for(
            Keymap {
                overrides: [("panel.review".into(), "Ctrl+Shift+Y R".into())].into(),
                ..Keymap::default()
            },
            false,
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-shift-y"), &seq_pass, false),
            TerminalKey::Pass
        );
        assert!(reaches_terminal("panel.review", &seq_pass, false));

        let seq_plain = bound_for(
            Keymap {
                overrides: [("panel.review".into(), "Ctrl+G R".into())].into(),
                ..Keymap::default()
            },
            false,
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-g"), &seq_plain, false),
            TerminalKey::Shell
        );
        assert!(!reaches_terminal("panel.review", &seq_plain, false));

        let seq_app = bound_for(
            Keymap {
                overrides: [("panel.review".into(), "Ctrl+G R".into())].into(),
                terminal: TerminalKeys {
                    app: vec!["panel.review".into()],
                    ..TerminalKeys::default()
                },
            },
            false,
        );
        assert_eq!(
            terminal_key_for(&stroke("ctrl-g"), &seq_app, false),
            TerminalKey::Pass
        );
        assert!(reaches_terminal("panel.review", &seq_app, false));

        // Recording formats Cmd on macOS and Super on Linux.
        let rec = Keys {
            shift: true,
            meta: true,
            key: "y".into(),
            label: "y".into(),
            ..Keys::default()
        };
        assert_eq!(format_recorded(&rec, true), "Shift+Cmd+y");
        assert_eq!(format_recorded(&rec, false), "Shift+Super+y");

        // Toggling a default-passing action that is also listed in `app` moves it to `shell`.
        let redundant_app = bound_for(
            Keymap {
                terminal: TerminalKeys {
                    app: vec!["panel.project".into()],
                    ..TerminalKeys::default()
                },
                ..Keymap::default()
            },
            false,
        );
        let toggled = toggle_terminal_keys("panel.project", &redundant_app, false);
        assert!(toggled.app.is_empty());
        assert_eq!(toggled.shell, ["panel.project"]);

        // Toggling a non-default `app` action removes it without adding it to `shell`.
        let non_default_app = bound_for(
            Keymap {
                terminal: TerminalKeys {
                    app: vec!["tab.close".into()],
                    ..TerminalKeys::default()
                },
                ..Keymap::default()
            },
            false,
        );
        let toggled = toggle_terminal_keys("tab.close", &non_default_app, false);
        assert!(toggled.app.is_empty());
        assert!(toggled.shell.is_empty());
    }

    fn shift() -> Keystroke {
        Keystroke {
            key: "shift".into(),
            ..Keystroke::default()
        }
    }

    fn at(ms: u64, t: Instant) -> Instant {
        t + Duration::from_millis(ms)
    }

    #[test]
    fn double_shift_fires_on_two_lone_shifts_within_300_ms() {
        let (mut d, t) = (DoubleShift::default(), Instant::now());
        assert!(!d.key(&shift(), at(1000, t)));
        assert!(d.key(&shift(), at(1250, t)));
    }

    #[test]
    fn double_shift_does_not_fire_when_too_slow() {
        let (mut d, t) = (DoubleShift::default(), Instant::now());
        d.key(&shift(), at(1000, t));
        assert!(!d.key(&shift(), at(1301, t)));
        assert!(d.key(&shift(), at(1500, t)));
    }

    #[test]
    fn double_shift_is_interrupted_by_another_key_or_a_modifier_chord() {
        let (mut d, t) = (DoubleShift::default(), Instant::now());
        d.key(&shift(), at(1000, t));
        let a = Keystroke::parse("shift-a").unwrap();
        d.key(&a, at(1050, t));
        assert!(!d.key(&shift(), at(1100, t)));
        let chord = Keystroke {
            modifiers: Modifiers::command(),
            ..shift()
        };
        assert!(!d.key(&chord, at(1150, t)));
        assert!(!d.key(&shift(), at(1200, t)));
    }

    /// A held Shift is reported once, on release, so auto-repeat never reaches it.
    #[test]
    fn double_shift_needs_a_fresh_pair_after_firing() {
        let (mut d, t) = (DoubleShift::default(), Instant::now());
        d.key(&shift(), at(1000, t));
        assert!(d.key(&shift(), at(1150, t)));
        assert!(!d.key(&shift(), at(1200, t)));
        assert!(d.key(&shift(), at(1250, t)));
    }

    /// Every handler records its id, as the components that own them would run.
    fn record(
        cx: &mut App,
        ids: &[&'static str],
    ) -> (Rc<RefCell<Vec<&'static str>>>, Vec<actions::Registration>) {
        let ran = Rc::new(RefCell::new(vec![]));
        let regs = ids
            .iter()
            .map(|&id| {
                let ran = ran.clone();
                let push = move |_: &mut _, _: &mut _| ran.borrow_mut().push(id);
                actions::register(cx, id, "Title", actions::Group::View, push)
            })
            .collect();
        (ran, regs)
    }

    const CMD: &str = if MAC { "cmd" } else { "ctrl" };

    /// The shell's key context, focused, around the kit's editor, in the viewer's when `viewer`.
    struct Root {
        focus: FocusHandle,
        editor: Entity<EditorState>,
        viewer: bool,
    }

    impl Render for Root {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let editor = div()
                .when(self.viewer, |d| d.key_context(VIEWER))
                .child(Editor::new(&self.editor));
            div()
                .key_context(CONTEXT)
                .track_focus(&self.focus)
                .child(editor)
        }
    }

    fn root<'a>(
        cx: &'a mut TestAppContext,
        overrides: &BTreeMap<String, String>,
    ) -> (Entity<Root>, &'a mut VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            actions::init(cx);
            bind(overrides, cx);
        });
        let (base, cx) = cx.add_window_view(|window, cx| {
            let root = cx.new(|cx| {
                let focus = cx.focus_handle();
                window.focus(&focus, cx);
                let editor = cx.new(|cx| EditorState::new(window, cx));
                Root {
                    focus,
                    editor,
                    viewer: false,
                }
            });
            gpui_kit::base::Root::new(root, window, cx)
        });
        let root = cx.update(|_, cx| base.read(cx).view().clone().downcast().unwrap());
        (root, cx)
    }

    #[gpui_kit::test]
    fn dispatches_chords_and_double_shift(cx: &mut TestAppContext) {
        let (_root, cx) = root(cx, &BTreeMap::new());
        let ids = ["diff.prev", "editor.gotoLine", "search.everywhere"];
        let (ran, _regs) = cx.update(|_, cx| record(cx, &ids));
        cx.simulate_keystrokes(&format!("shift-f7 {CMD}-l x"));
        for _ in 0..2 {
            cx.simulate_modifiers_change(Modifiers::shift());
            cx.simulate_modifiers_change(Modifiers::none());
        }
        cx.run_until_parked();
        assert_eq!(*ran.borrow(), ids);
        cx.update(|_, cx| {
            assert_eq!(
                chord_for("diff.prev", cx),
                format(&parse("Shift+F7", MAC).unwrap(), MAC)
            )
        });
    }

    #[gpui_kit::test]
    fn uses_overrides(cx: &mut TestAppContext) {
        let o = [
            ("file.goto".to_string(), "Cmd+Shift+Y".to_string()),
            ("nav.back".into(), "Cmd+Nope".into()),
        ];
        let (_root, cx) = root(cx, &o.into());
        let (ran, _regs) = cx.update(|_, cx| record(cx, &["file.goto", "nav.back"]));
        let back = if MAC { "cmd-[" } else { "alt-left" };
        cx.simulate_keystrokes(&format!("{CMD}-p {CMD}-shift-o {CMD}-shift-y {back}"));
        cx.run_until_parked();
        assert_eq!(*ran.borrow(), ["file.goto"]);
        cx.update(|_, cx| assert_eq!(chord_for("nav.back", cx), ""));
    }

    #[gpui_kit::test]
    fn bare_override_is_navigation_only_and_leader_works_in_editor(cx: &mut TestAppContext) {
        let o = [("file.goto".to_string(), "K".to_string())];
        let (root, cx) = root(cx, &o.into());
        let (ran, _regs) = cx.update(|_, cx| record(cx, &["file.goto", "panel.overview"]));
        cx.simulate_keystrokes("k");
        cx.run_until_parked();
        assert_eq!(*ran.borrow(), ["file.goto"]);

        cx.update(|window, cx| {
            let editor = root.read(cx).editor.clone();
            editor.update(cx, |e, cx| e.focus(window, cx));
        });
        cx.run_until_parked();
        cx.simulate_keystrokes(&format!("k {CMD}-shift-space o"));
        cx.run_until_parked();
        assert_eq!(*ran.borrow(), ["file.goto", "panel.overview"]);
    }

    #[gpui_kit::test]
    fn hidden_alias_opens_find_action_without_showing_in_chord_for(cx: &mut TestAppContext) {
        let (_root, cx) = root(cx, &BTreeMap::new());
        let (ran, _regs) = cx.update(|_, cx| record(cx, &["action.find"]));
        cx.simulate_keystrokes(&format!("{CMD}-shift-a {CMD}-shift-p"));
        cx.run_until_parked();
        assert_eq!(*ran.borrow(), ["action.find", "action.find"]);
        cx.update(|_, cx| {
            assert_eq!(
                chord_for("action.find", cx),
                if MAC { "⇧⌘P" } else { "Ctrl+Shift+P" }
            );
        });
    }

    #[gpui_kit::test]
    fn the_focused_editor_keeps_its_own_chords_and_the_others_reach_the_app(
        cx: &mut TestAppContext,
    ) {
        let o = [("nav.back".to_string(), "Cmd+[".to_string())];
        let (root, cx) = root(cx, &o.into());
        let (ran, _regs) = cx.update(|_, cx| record(cx, &["nav.back", "editor.gotoLine"]));
        cx.simulate_keystrokes(&format!("{CMD}-["));
        cx.run_until_parked();
        assert_eq!(
            *ran.borrow(),
            ["nav.back"],
            "outside the editor the chord is the app's"
        );

        let editor = cx.update(|window, cx| {
            let editor = root.read(cx).editor.clone();
            editor.update(cx, |e, cx| {
                e.set_value("    a", window, cx);
                e.focus(window, cx);
            });
            editor
        });
        cx.run_until_parked();
        cx.simulate_keystrokes(&format!("{CMD}-[ {CMD}-l"));
        cx.run_until_parked();
        assert_eq!(*ran.borrow(), ["nav.back", "editor.gotoLine"]);
        cx.update(|_, cx| assert_eq!(editor.read(cx).value(), "  a", "the editor outdented"));
    }

    #[gpui_kit::test]
    fn inside_the_viewer_the_apps_chords_beat_the_editors(cx: &mut TestAppContext) {
        let o = [("nav.back".to_string(), "Cmd+[".to_string())];
        let (root, cx) = root(cx, &o.into());
        let (ran, _regs) = cx.update(|_, cx| record(cx, &["nav.back", "find.inFiles"]));
        let editor = cx.update(|window, cx| {
            root.update(cx, |r, cx| {
                r.viewer = true;
                cx.notify();
            });
            let editor = root.read(cx).editor.clone();
            editor.update(cx, |e, cx| {
                e.set_value("    a", window, cx);
                e.focus(window, cx);
            });
            editor
        });
        cx.run_until_parked();
        cx.simulate_keystrokes(&format!("{CMD}-[ {CMD}-shift-f"));
        cx.run_until_parked();
        assert_eq!(*ran.borrow(), ["nav.back", "find.inFiles"]);
        cx.update(|_, cx| assert_eq!(editor.read(cx).value(), "    a"));
    }

    #[test]
    fn matches_chord_handles_mac_names_leaders_and_aliases() {
        let check = |bound: &[(&str, Chord)], id: &str, q: &str, mac: bool| {
            let parsed = parse(q, mac).map(|c| strokes(&c));
            bound
                .iter()
                .filter(|(i, _)| *i == id)
                .any(|(_, c)| matches_chord(c, q, parsed.as_deref(), mac))
        };
        let mac = bindings(&BTreeMap::new(), true);
        assert!(check(&mac, "session.switch", "cmd+k", true));
        assert!(check(&mac, "session.switch", "⌘k", true));
        assert!(check(&mac, "session.switch", "cmd+shift+space s", true));
        assert!(check(&mac, "file.goto", "cmd+p", true));
        assert!(check(&mac, "vcs.popup", "cmd+shift+g", true));
        assert!(check(&mac, "pane.next", "opt+tab", true));
        assert!(check(&mac, "search.everywhere", "double shift", true));
        assert!(check(&mac, "text.increase", "cmd++", true));
        assert!(!check(&mac, "file.goto", "cmd+k", true));

        let linux = bindings(&BTreeMap::new(), false);
        assert!(check(&linux, "session.switch", "ctrl+k", false));
        assert!(check(&linux, "session.switch", "ctrl+shift+space s", false));
        assert!(check(&linux, "vcs.popup", "ctrl+shift+g", false));
        assert!(check(&linux, "pane.next", "f6", false));
        assert!(check(&linux, "search.everywhere", "double shift", false));
    }
}
