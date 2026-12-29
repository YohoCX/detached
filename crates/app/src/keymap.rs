//! Default chords, leader sequences, `keymap.json` overrides, Double Shift and navigation labels.
//! Off macOS, Cmd is Ctrl. Chords are bound in the shell's context, so a kit text field or editor
//! that binds the same chord keeps it while focused.

mod chord;
mod page;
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
    App, Global, KeyBinding, KeyBindingContextPredicate, Keystroke, Modifiers, Subscription, Task,
    Window,
};

use crate::actions::{self, Run};
use kernel::blocking;
use kit::controls::{Item, item};
use kit::frame::KeyGroup;
use terminal::{action_allowed_in_terminal, is_navigation_only, shifted_for_terminal};

pub use chord::{Chord, Keys, bindings_for, format, parse};
pub use page::page;
pub(crate) use terminal::{TerminalKey, terminal_key};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Mac,
    Linux,
    Windows,
}

impl Platform {
    pub const CURRENT: Self = if cfg!(target_os = "macos") {
        Self::Mac
    } else if cfg!(target_os = "windows") {
        Self::Windows
    } else {
        Self::Linux
    };

    pub const fn is_mac(self) -> bool {
        matches!(self, Self::Mac)
    }
}

const MAC: bool = Platform::CURRENT.is_mac();

/// The shell's key context; it holds focus whenever nothing inside it does.
pub const CONTEXT: &str = "Detached";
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
/// The viewer while a plugin has marks in its file.
pub const MARKED: &str = "Viewer Marks";

/// Default chords in the order bindings are tried.
pub const DEFAULTS: &[(&str, &str)] = &[
    ("search.everywhere", "Double Shift"),
    ("file.goto", "Cmd+P"),
    ("find.inFiles", "Cmd+Shift+F"),
    ("action.find", "Cmd+Shift+P"),
    ("file.recent", "Cmd+E"),
    ("editor.gotoLine", "Cmd+L"),
    ("file.edit", "Cmd+Shift+E"),
    ("file.save", "Cmd+S"),
    ("file.run", "Cmd+Enter"),
    ("file.reveal", "Cmd+Shift+R"),
    ("nav.back", "Cmd+["),
    ("nav.forward", "Cmd+]"),
    ("panel.project", "Cmd+1"),
    ("mission.new", "Cmd+N"),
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
    ("room.processes", "Cmd+6"),
    ("chat.workers", "Cmd+5"),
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
    ("pane.splitDown", "Cmd+\\"),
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
    ("pane.focusDown", "Cmd+Alt+Down"),
    ("pane.resizeDown", "Ctrl+Cmd+Down"),
    ("workspace.switch", "Cmd+O"),
    ("window.new", "Cmd+Shift+N"),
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
    ("terminal.find", "Cmd+F"),
    ("terminal.findNext", "Cmd+G"),
    ("terminal.findPrev", "Cmd+Shift+G"),
    ("find.here", "Cmd+F"),
];

const LEADER: &str = "Cmd+Shift+Space";
/// The leader's keys by the column that lists them.
const LEADER_GROUPS: &[(&str, &[(&str, &str)])] = &[
    (
        "Go to",
        &[
            ("waiting.show", "O"),
            ("session.switch", "S"),
            ("workspace.switch", "H"),
            ("panel.repositories", "R"),
            ("panel.machines", "Y"),
            ("session.archive", "A"),
            ("action.find", "Space"),
        ],
    ),
    (
        "Mission",
        &[
            ("mission.new", "N"),
            ("panel.changes", "C"),
            ("room.ci", "I"),
            ("chat.workers", "K"),
            ("room.processes", "X"),
            ("vcs.checkout", "B"),
            ("ports.open", "P"),
            ("pane.splitDown", "Down"),
            ("pane.maximize", "Z"),
        ],
    ),
    (
        "Tools",
        &[
            ("panel.terminal", "T"),
            ("panel.mergeRequests", "M"),
            ("panel.pipelines", "G"),
            ("panel.jira", "L"),
            ("panel.docs", "D"),
            ("panel.usage", "Q"),
        ],
    ),
    (
        "Window",
        &[
            ("window.new", "W"),
            ("hints.open", "F"),
            ("keymap.sheet", "?"),
        ],
    ),
];

fn leader_defaults() -> impl Iterator<Item = (&'static str, &'static str)> {
    LEADER_GROUPS.iter().flat_map(|(_, keys)| *keys).copied()
}

fn has_ctrl_alt(chord: Chord) -> bool {
    match chord {
        Chord::Keys(k) => k.ctrl && k.alt,
        Chord::Sequence(keys) => keys.iter().any(|k| k.ctrl && k.alt),
        Chord::DoubleShift => false,
    }
}

pub fn defaults_for(platform: Platform) -> impl Iterator<Item = (&'static str, &'static str)> {
    DEFAULTS
        .iter()
        .filter_map(move |&(id, s)| match platform {
            Platform::Mac => Some((id, s)),
            Platform::Linux | Platform::Windows => {
                let mapped = match id {
                    "nav.back" => Some("Alt+Left"),
                    "nav.forward" => Some("Alt+Right"),
                    "tabs.prev" => Some("Ctrl+PgUp"),
                    "tabs.next" => Some("Ctrl+PgDn"),
                    "tab.moveLeft" => Some("Ctrl+Shift+PgUp"),
                    "tab.moveRight" => Some("Ctrl+Shift+PgDn"),
                    "pane.splitDown" => None,
                    "pane.focusLeft" => Some("Ctrl+Shift+Left"),
                    "pane.focusRight" => Some("Ctrl+Shift+Right"),
                    "pane.focusUp" => Some("Ctrl+Shift+Up"),
                    "pane.focusDown" => Some("Ctrl+Shift+Down"),
                    "pane.resizeLeft" => Some("Alt+Shift+Left"),
                    "pane.resizeRight" => Some("Alt+Shift+Right"),
                    "pane.resizeUp" => Some("Alt+Shift+Up"),
                    "pane.resizeDown" => Some("Alt+Shift+Down"),
                    "pane.next" => Some("F6"),
                    "pane.prev" => Some("Shift+F6"),
                    _ => Some(s),
                }?;
                if platform == Platform::Windows && parse(mapped, false).is_some_and(has_ctrl_alt) {
                    return None;
                }
                Some((id, mapped))
            }
        })
        .chain((platform != Platform::Mac).then_some(("app.quit", "Ctrl+Q")))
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
    config: Keymap,
}

impl Global for Bound {}

fn matches_keys(c: &Keys, k: &Keystroke) -> bool {
    let m = &k.modifiers;
    (c.ctrl, c.alt, c.shift, c.meta) == (m.control, m.alt, m.shift, m.platform) && c.key == k.key
}

impl Bound {
    fn visible_action(&self, k: &Keystroke) -> Option<&'static str> {
        self.visible.iter().find_map(|(id, c)| {
            let Chord::Keys(c) = c else { return None };
            matches_keys(c, k).then_some(*id)
        })
    }

    fn terminal_action(&self, k: &Keystroke) -> Option<&'static str> {
        self.visible
            .iter()
            .filter(|(id, _)| id.starts_with("terminal."))
            .find_map(|(id, c)| {
                let Chord::Keys(c) = c else { return None };
                matches_keys(c, k).then_some(*id)
            })
            .or_else(|| self.visible_action(k))
    }
}

/// The action bound to `k`, if any.
pub fn action_of(k: &Keystroke, cx: &App) -> Option<&'static str> {
    cx.try_global::<Bound>()?.visible_action(k)
}

/// A tooltip: the title, and the action's chord when it has one.
pub fn tip(title: &str, id: &str, cx: &App) -> String {
    format!("{title}  {}", chord_for(id, cx))
        .trim_end()
        .to_string()
}

fn format_for(id: &str, bound: &Bound, terminal: bool, mac: bool) -> String {
    effective_chords(id, bound, terminal, mac)
        .next()
        .map_or_else(String::new, |c| format(&c, mac))
}

/// The chord shown next to an action's name; empty when unbound.
pub fn chord_for(id: &str, cx: &App) -> String {
    chord_for_context(id, false, cx)
}

/// The same for the kit's `keys`: in GPUI's syntax, a space between keys pressed in turn.
pub fn keys_for(id: &str, cx: &App) -> String {
    let bound = cx.try_global::<Bound>();
    let own = bound.and_then(|b| b.visible.iter().find(|(i, _)| *i == id));
    own.map_or_else(String::new, |(_, chord)| chord::strokes(chord).join(" "))
}

/// An item of a menu that runs the action, with its keys.
pub(crate) fn act_item(id: &'static str, name: &'static str, cx: &App) -> Item {
    item(id, name)
        .keys(keys_for(id, cx))
        .on_click(move |window, cx| actions::dispatch(window, cx, id))
}

pub fn chord_for_context(id: &str, terminal: bool, cx: &App) -> String {
    cx.try_global::<Bound>()
        .map_or_else(String::new, |b| format_for(id, b, terminal, MAC))
}

fn effective_chords<'a>(
    id: &'a str,
    bound: &'a Bound,
    terminal: bool,
    mac: bool,
) -> impl Iterator<Item = Chord> + 'a {
    bound
        .visible
        .iter()
        .filter(move |(i, _)| *i == id)
        .map(move |(_, chord)| match chord {
            Chord::Keys(k) if terminal => {
                shifted_for_terminal(id, k, &bound.visible, &bound.config.terminal, mac)
                    .map_or_else(|| chord.clone(), Chord::Keys)
            }
            _ => chord.clone(),
        })
}

/// Every chord of the action, as they work in a terminal or outside one.
pub(crate) fn chords(id: &str, terminal: bool, cx: &App) -> Vec<String> {
    let Some(bound) = cx.try_global::<Bound>() else {
        return vec![];
    };
    effective_chords(id, bound, terminal, MAC)
        .map(|c| format(&c, MAC))
        .collect()
}

/// What a shortcut search asks for: words, and the keys they may name.
pub(crate) struct Query {
    words: String,
    strokes: Option<Vec<String>>,
}

impl Query {
    pub(crate) fn new(words: &str) -> Self {
        let words = words.trim().to_lowercase();
        let strokes = parse(&words, MAC).map(|c| chord::strokes(&c));
        Self { words, strokes }
    }

    pub(crate) fn matches_action(&self, id: &str, terminal: bool, cx: &App) -> bool {
        let Some(bound) = cx.try_global::<Bound>() else {
            return false;
        };
        effective_chords(id, bound, terminal, MAC)
            .any(|c| chord::matches_chord(&c, &self.words, self.strokes.as_deref(), MAC))
    }

    pub(super) fn finds(&self, a: &actions::Action, cx: &App) -> bool {
        self.words.is_empty()
            || a.title.to_lowercase().contains(&self.words)
            || a.id.to_lowercase().contains(&self.words)
            || self.matches_action(a.id, false, cx)
    }
}

/// The action's first single-stroke chord in GPUI keystroke syntax, e.g. `cmd-8` or `ctrl-8`.
pub fn keystroke_for(id: &str, cx: &App) -> Option<String> {
    let bound = cx.try_global::<Bound>()?;
    bound.visible.iter().find_map(|(i, c)| {
        let Chord::Keys(k) = c else { return None };
        (*i == id).then(|| k.keystroke())
    })
}

pub(crate) fn continuations(window: &Window, cx: &App) -> Vec<KeyGroup> {
    let Some(prefix) = window.pending_input_keystrokes() else {
        return Vec::new();
    };
    let os = cx.platform_info().os;
    let available = actions::all_in(Some(window), cx);
    let mut rows = Vec::new();
    for binding in window.possible_bindings_for_input(prefix) {
        let Some(run) = binding.action().as_any().downcast_ref::<Run>() else {
            continue;
        };
        let Some((action, _)) = available
            .iter()
            .find(|(a, off)| a.id == run.0 && off.is_none())
        else {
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
    let mut groups: Vec<_> = LEADER_GROUPS
        .iter()
        .map(|(title, ids)| KeyGroup {
            title,
            keys: ids
                .iter()
                .filter_map(|(id, _)| {
                    let at = rows.iter().position(|row| row.0 == *id)?;
                    Some(rows.remove(at))
                })
                .collect(),
        })
        .collect();
    groups.push(KeyGroup {
        title: "Other",
        keys: rows,
    });
    groups.retain(|group| !group.keys.is_empty());
    groups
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

type ContextPredicate = Option<Rc<KeyBindingContextPredicate>>;

fn parse_contexts<const N: usize>(specs: [&str; N]) -> [ContextPredicate; N] {
    specs.map(|c| KeyBindingContextPredicate::parse(c).ok().map(Rc::new))
}

pub fn bind_config(config: &Keymap, cx: &mut App) {
    let visible = bindings_for(&config.overrides, Platform::CURRENT);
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
    let contexts = parse_contexts([CONTEXT, &viewer]);
    let marks = parse_contexts(["Marks", "Marks > Input"]);
    let terminal = parse_contexts(["Terminal", "Terminal > Input"]);
    let diff = parse_contexts(["Diff && !Input && !Terminal"]);
    let jira_board = parse_contexts(["JiraBoard && !Input && !Terminal && !DrawnMenu"]);
    let navigation = parse_contexts([NAVIGATION]);
    // GPUI tries the latest binding of a chord first: bind in reverse order.
    let mut keys = vec![];
    for (id, c) in visible.iter().rev() {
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
        let scopes = if *id == "file.run" {
            &marks[..]
        } else if id.starts_with("terminal.") {
            &terminal[..]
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
        config: config.clone(),
    });
}

/// Calls `f` whenever the active key bindings change.
pub fn observe(cx: &mut App, f: impl Fn(&mut App) + 'static) -> Subscription {
    cx.observe_global::<Bound>(f)
}
