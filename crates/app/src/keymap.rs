//! Default chords, leader sequences, `keymap.json` overrides, Double Shift and navigation labels.
//! Off macOS, Cmd is Ctrl. Chords are bound in the shell's context, so a kit text field or editor
//! that binds the same chord keeps it while focused.

mod chord;
mod page;
mod sheet;
mod terminal;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use detached_core::settings::Keymap;
use detached_core::state::AppState;
use gpui_kit::{
    App, Global, KeyBinding, KeyBindingContextPredicate, Keystroke, Modifiers, Task, Window,
};

use crate::actions::{self, Run};
use chord::{conflict, format_key, strokes};
use kernel::blocking;
use terminal::{action_allowed_in_terminal, is_navigation_only, shifted_for_terminal};

pub use chord::{Chord, Keys, bindings, format, parse};
pub use page::page;
pub use sheet::open_sheet;
pub(crate) use terminal::{TerminalKey, terminal_key};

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
