//! Default chords, leader sequences, `keymap.json` overrides, Double Shift and navigation labels.
//! Off macOS, Cmd is Ctrl. Chords are bound in the shell's context, so a kit text field or editor
//! that binds the same chord keeps it while focused.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use detached_core::state::AppState;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, FocusHandle, Global, InteractiveElement,
    IntoElement, KeyBinding, KeyBindingContextPredicate, Keystroke, Modifiers, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window, div,
    prelude::FluentBuilder, px,
};

use crate::actions::{self, Run};
use crate::ui::page::{button, card, item, layout, path};
use crate::ui::{self, space, text, theme, theme::mono};
use kernel::blocking;

const MAC: bool = cfg!(target_os = "macos");

/// The shell's key context; it holds focus whenever nothing inside it does.
pub const CONTEXT: &str = "Detached";
pub const REVIEW: &str = "Review";
const NAVIGATION: &str = "Detached && !Input && !Terminal";

pub(crate) fn navigating(window: &Window) -> bool {
    let stack = window.context_stack();
    stack.iter().any(|c| c.contains(CONTEXT))
        && !stack
            .iter()
            .any(|c| c.contains("Input") || c.contains("Terminal"))
        && !window.has_active_prompt()
}

/// Around the viewer's read-only editor, where the app's chords beat the editor's own.
pub const VIEWER: &str = "Viewer";

/// Default chords in the order bindings are tried.
pub const DEFAULTS: &[(&str, &str)] = &[
    ("search.everywhere", "Double Shift"),
    ("file.goto", "Cmd+Shift+O"),
    ("find.inFiles", "Cmd+Shift+F"),
    ("action.find", "Cmd+Shift+A"),
    ("file.recent", "Cmd+E"),
    ("editor.gotoLine", "Cmd+L"),
    ("file.save", "Cmd+S"),
    ("nav.back", "Cmd+["),
    ("nav.forward", "Cmd+]"),
    ("panel.project", "Cmd+1"),
    ("mission.new", "Cmd+N"),
    ("vcs.popup", "Ctrl+V"),
    ("diff.show", "Cmd+D"),
    ("diff.next", "F7"),
    ("diff.prev", "Shift+F7"),
    ("app.settings", "Cmd+,"),
    ("panel.log", "Cmd+9"),
    ("panel.terminal", "Cmd+T"),
    ("panel.terminalLocal", "Cmd+Shift+T"),
    ("tabs.next", "Cmd+Shift+]"),
    ("tabs.prev", "Cmd+Shift+["),
    ("panel.sessions", "Cmd+2"),
    ("panel.changes", "Cmd+3"),
    ("panel.rightRail", "Cmd+Alt+B"),
    ("text.increase", "Cmd+="),
    ("text.increase", "Cmd+Shift+="),
    ("text.increase", "Cmd++"),
    ("text.decrease", "Cmd+-"),
    ("text.reset", "Cmd+0"),
    ("session.chatOnly", "Cmd+Shift+M"),
    ("session.switch", "Cmd+K"),
    ("waiting.show", "Cmd+J"),
    ("session.next", "Cmd+Alt+]"),
    ("session.prev", "Cmd+Alt+["),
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
    ("workspace.switch", "Cmd+Shift+H"),
    ("remote.connect", "Cmd+Shift+C"),
    ("hints.open", "F"),
    ("chat.stop", "Cmd+."),
];

const LEADER: &str = "Cmd+Shift+Space";
const LEADER_DEFAULTS: &[(&str, &str)] = &[
    ("panel.overview", "O"),
    ("panel.review", "R"),
    ("session.switch", "S"),
    ("panel.terminal", "T"),
    ("hints.open", "F"),
];

/// Chords kept free for actions that do not exist yet.
pub const RESERVED: &[(&str, &str)] = &[("vcs.rollback", "Cmd+Alt+Z")];

/// Ctrl+V pastes off macOS, so the VCS popup is Alt+` there.
pub fn defaults(mac: bool) -> impl Iterator<Item = (&'static str, &'static str)> {
    DEFAULTS.iter().map(move |&(id, s)| match id {
        "vcs.popup" if !mac => (id, "Alt+`"),
        "session.switch" if !mac => (id, "Ctrl+Shift+K"),
        "pane.splitRight" if !mac => (id, "Alt+Shift+="),
        "pane.splitDown" if !mac => (id, "Alt+Shift+-"),
        "pane.next" if !mac => (id, "Ctrl+Alt+Tab"),
        "pane.prev" if !mac => (id, "Ctrl+Alt+Shift+Tab"),
        "pane.focusLeft" if !mac => (id, "Alt+Left"),
        "pane.resizeLeft" if !mac => (id, "Alt+Shift+Left"),
        "tab.moveLeft" if !mac => (id, "Ctrl+Alt+Shift+Left"),
        "pane.focusRight" if !mac => (id, "Alt+Right"),
        "pane.resizeRight" if !mac => (id, "Alt+Shift+Right"),
        "tab.moveRight" if !mac => (id, "Ctrl+Alt+Shift+Right"),
        "pane.focusUp" if !mac => (id, "Alt+Up"),
        "pane.resizeUp" if !mac => (id, "Alt+Shift+Up"),
        "tab.moveUp" if !mac => (id, "Ctrl+Alt+Shift+Up"),
        "pane.focusDown" if !mac => (id, "Alt+Down"),
        "pane.resizeDown" if !mac => (id, "Alt+Shift+Down"),
        "tab.moveDown" if !mac => (id, "Ctrl+Alt+Shift+Down"),
        _ => (id, s),
    })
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
        k.len() == 1 && (k.as_bytes()[0].is_ascii_alphanumeric() || "[],./;'-=+`\\".contains(&k));
    let named =
        "enter escape tab space backspace delete up down left right home end pageup pagedown";
    let f = (1..=24).any(|n| k == format!("f{n}"));
    match k.as_str() {
        "esc" => Some("escape".into()),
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
            "meta" => &mut k.meta,
            "alt" | "opt" | "option" => &mut k.alt,
            "shift" => &mut k.shift,
            _ => return None,
        };
        *m = true;
    }
    Some(k)
}

/// macOS symbols in the order ⌃⌥⇧⌘; elsewhere `Ctrl+Alt+Shift+Meta+Key`.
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
        ["Ctrl", "Alt", "Shift", "Meta"]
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

struct Bound(Vec<(&'static str, Chord)>, BTreeMap<String, String>);

impl Global for Bound {}

/// The action bound to `k`, if any.
pub fn action_of(k: &Keystroke, cx: &App) -> Option<&'static str> {
    let bound = cx.try_global::<Bound>()?;
    bound.0.iter().find_map(|(id, c)| {
        let Chord::Keys(c) = c else { return None };
        let m = &k.modifiers;
        let same = (c.ctrl, c.alt, c.shift, c.meta) == (m.control, m.alt, m.shift, m.platform);
        (same && c.key == k.key).then_some(*id)
    })
}

/// A tooltip: the title, and the action's chord when it has one.
pub fn tip(title: &str, id: &str, cx: &App) -> String {
    format!("{title}  {}", chord_for(id, cx))
        .trim_end()
        .to_string()
}

/// The chord shown next to an action's name; empty when unbound.
pub fn chord_for(id: &str, cx: &App) -> String {
    let bound = cx
        .try_global::<Bound>()
        .and_then(|b| b.0.iter().find(|(i, _)| *i == id));
    bound.map_or(String::new(), |(_, c)| format(c, MAC))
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
    let mut rows = Vec::new();
    for binding in window.possible_bindings_for_input(prefix) {
        let Some(run) = binding.action().as_any().downcast_ref::<Run>() else {
            continue;
        };
        let Some((action, _)) = available.iter().find(|(a, on)| a.id == run.0 && *on) else {
            continue;
        };
        let keys = binding.keystrokes()[prefix.len()..]
            .iter()
            .map(|k| k.display(os).to_string())
            .collect::<Vec<_>>()
            .join(" ");
        if !rows.iter().any(|(_, key, _)| *key == keys) {
            rows.push((action.id, keys, action.title));
        }
    }
    rows
}

pub(crate) fn label(index: usize) -> Option<String> {
    let letter = |i| char::from(b'a' + i as u8);
    (index < 26 * 26).then(|| format!("{}{}", letter(index % 26), letter(index / 26)))
}

/// Reads `keymap.json` on the pool, then binds; menus showing chords are built once it resolves.
pub fn load(core: Arc<AppState>, cx: &mut App) -> Task<()> {
    let overrides = blocking::run(cx, move || core.read_keymap());
    cx.spawn(async move |cx| {
        let overrides = overrides.await;
        cx.update(|cx| match overrides {
            Ok(overrides) => bind(&overrides, cx),
            Err(problem) => {
                kernel::activity::Activity::config_problem(&problem, cx);
                bind(&BTreeMap::new(), cx);
            }
        });
    })
}

/// Replaces Detached's bindings and keeps the kit's and the switcher's.
pub fn bind(overrides: &BTreeMap<String, String>, cx: &mut App) {
    let bound = bindings(overrides, MAC);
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
    let navigation = [KeyBindingContextPredicate::parse(NAVIGATION)
        .ok()
        .map(Rc::new)];
    // GPUI tries the latest binding of a chord first; the first one listed has to win.
    let mut keys = vec![];
    for (id, c) in bound.iter().rev() {
        let keystroke = match c {
            Chord::DoubleShift => continue,
            Chord::Keys(k) => k.keystroke(),
            Chord::Sequence(keys) => keys
                .iter()
                .map(Keys::keystroke)
                .collect::<Vec<_>>()
                .join(" "),
        };
        let navigation_only = matches!(c, Chord::Sequence(_)) || *id == "hints.open";
        let scopes = if id.starts_with("review.") {
            &review[..]
        } else if navigation_only {
            &navigation[..]
        } else {
            &contexts[..]
        };
        for context in scopes {
            let run = Box::new(Run(id));
            keys.extend(KeyBinding::load(&keystroke, run, context.clone(), false, None, cx).ok());
        }
    }
    let switcher = KeyBindingContextPredicate::parse(SWITCHER)
        .ok()
        .map(Rc::new);
    for i in 0..6 {
        keys.extend(
            KeyBinding::load(
                &format!("secondary-{}", i + 1),
                Box::new(actions::JumpRecent(i)),
                switcher.clone(),
                false,
                None,
                cx,
            )
            .ok(),
        );
    }
    if !reloading {
        cx.intercept_keystrokes(|e, w, cx| crate::shell::label_key(&e.keystroke, w, cx))
            .detach();
        cx.observe_keystrokes(move |e, window, cx| {
            let now = cx.background_executor().now();
            if cx.default_global::<DoubleShift>().key(&e.keystroke, now)
                && let Some(&(id, _)) = cx
                    .try_global::<Bound>()
                    .and_then(|b| b.0.iter().find(|(_, c)| *c == Chord::DoubleShift))
            {
                actions::dispatch(window, cx, id);
            }
        })
        .detach();
    }
    cx.bind_keys(keys);
    cx.set_global(Bound(bound, overrides.clone()));
}

pub(crate) const SWITCHER: &str = "SessionSwitcher";

fn strokes(chord: &Chord) -> Vec<String> {
    match chord {
        Chord::Keys(key) => vec![key.keystroke()],
        Chord::Sequence(keys) => keys.iter().map(Keys::keystroke).collect(),
        Chord::DoubleShift => vec!["Double Shift".into()],
    }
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
            (k.meta, if mac { "cmd" } else { "meta" }),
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
            self.recorded.push(format_key(&keys, false));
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
        current: BTreeMap<String, String>,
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
        cx.spawn(async move |this, cx| {
            let result = saved.await;
            cx.update(|cx| {
                if let Ok(overrides) = &result {
                    bind(overrides, cx);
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

    fn save(&mut self, unbind: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.editing.filter(|_| !self.saving) else {
            return;
        };
        let current = cx
            .try_global::<Bound>()
            .map_or_else(BTreeMap::new, |b| b.1.clone());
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
            if let Some((other, other_chord)) = bindings(&current, MAC)
                .into_iter()
                .find(|(other, keys)| *other != id && conflict(&candidate, keys))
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
            .map_or_else(BTreeMap::new, |b| b.1.clone());
        if !current.contains_key(id) {
            return;
        }
        let active = bindings(&current, MAC);
        let restored = bindings(&BTreeMap::new(), MAC);
        if let Some((other, other_chord)) = restored
            .iter()
            .filter(|(action, _)| *action == id)
            .find_map(|(_, candidate)| {
                active
                    .iter()
                    .find(|(other, keys)| *other != id && conflict(candidate, keys))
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
        cx.spawn(async move |this, cx| {
            let result = loaded.await;
            if let Ok(overrides) = &result {
                cx.update(|cx| bind(overrides, cx));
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
        let overrides = cx.try_global::<Bound>().map(|b| b.1.clone());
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
                        let matches_shortcut = cx.try_global::<Bound>().is_some_and(|b| {
                            b.0.iter().filter(|(i, _)| *i == a.id).any(|(_, c)| {
                                matches_chord(c, &query, parsed_query.as_deref(), MAC)
                            })
                        });
                        if !query.is_empty()
                            && !a.title.to_lowercase().contains(&query)
                            && !a.id.to_lowercase().contains(&query)
                            && !matches_shortcut
                        {
                            return None;
                        }
                        let id = a.id;
                        let editing = self.editing == Some(id);
                        let overridden = overrides.as_ref().is_some_and(|o| o.contains_key(id));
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
            "Alt+Meta+["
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
        }
        let popup = |mac| {
            bindings(&BTreeMap::new(), mac)
                .into_iter()
                .find(|(i, _)| *i == "vcs.popup")
        };
        assert_eq!(format(&popup(true).unwrap().1, true), "⌃V");
        assert_eq!(format(&popup(false).unwrap().1, false), "Alt+`");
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
        for a in actions::ACTIONS {
            let id = format!("`{}`", a.id);
            let row = md
                .lines()
                .find(|l| l.split('|').nth(1).is_some_and(|ids| ids.contains(&id)));
            let row = row.unwrap_or_else(|| panic!("{} is not in docs/KEYMAP.md", a.id));
            let keys = row.split('|').nth(3).unwrap().trim();
            let mut direct = DEFAULTS.iter().filter(|(id, _)| *id == a.id).peekable();
            if direct.peek().is_none() && LEADER_DEFAULTS.iter().all(|(id, _)| *id != a.id) {
                assert!(matches!(keys, "" | "—"), "{}: {keys}", a.id);
            }
            for (_, chord) in direct {
                assert!(keys.contains(chord), "{}: {chord}", a.id);
            }
            if let Some((_, key)) = LEADER_DEFAULTS.iter().find(|(id, _)| *id == a.id) {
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
            ("file.goto", "Cmd+P"),
            ("nav.back", ""),
            ("diff.next", "nonsense"),
            ("vcs.fetch", "Cmd+Alt+T"),
            ("no.such", "Cmd+J"),
        ]
        .map(|(a, b)| (a.into(), b.into()))
        .into();
        let b = bindings(&o, true);
        let get = |id| b.iter().find(|(i, _)| *i == id).map(|(_, c)| c.clone());
        assert_eq!(get("file.goto"), parse("Cmd+P", true));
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

    #[test]
    fn labels_are_unique_pairs() {
        let labels: std::collections::HashSet<_> = (0..).map_while(label).collect();
        assert_eq!(labels.len(), 26 * 26);
        assert!(labels.contains("aa") && labels.contains("zz"));
        assert!(labels.iter().all(|s| s.len() == 2));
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
            ("file.goto".to_string(), "Cmd+P".to_string()),
            ("nav.back".into(), "Cmd+Nope".into()),
        ];
        let (_root, cx) = root(cx, &o.into());
        let (ran, _regs) = cx.update(|_, cx| record(cx, &["file.goto", "nav.back"]));
        cx.simulate_keystrokes(&format!("{CMD}-shift-o {CMD}-p {CMD}-["));
        cx.run_until_parked();
        assert_eq!(*ran.borrow(), ["file.goto"]);
        cx.update(|_, cx| assert_eq!(chord_for("nav.back", cx), ""));
    }

    #[gpui_kit::test]
    fn the_focused_editor_keeps_its_own_chords_and_the_others_reach_the_app(
        cx: &mut TestAppContext,
    ) {
        let (root, cx) = root(cx, &BTreeMap::new());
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
        let (root, cx) = root(cx, &BTreeMap::new());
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
        assert!(check(&mac, "file.goto", "cmd+shift+o", true));
        assert!(check(&mac, "file.goto", "shift+cmd+o", true));
        assert!(check(&mac, "vcs.popup", "ctrl+v", true));
        assert!(check(&mac, "pane.next", "opt+tab", true));
        assert!(check(&mac, "search.everywhere", "double shift", true));
        assert!(check(&mac, "text.increase", "cmd++", true));
        assert!(!check(&mac, "file.goto", "cmd+k", true));

        let linux = bindings(&BTreeMap::new(), false);
        assert!(check(&linux, "session.switch", "ctrl+shift+k", false));
        assert!(check(&linux, "session.switch", "ctrl+shift+space s", false));
        assert!(check(&linux, "vcs.popup", "alt+`", false));
        assert!(check(&linux, "search.everywhere", "double shift", false));
    }
}
