//! Chord model, parsing, formatting, override resolution and conflict matching.

use std::collections::BTreeMap;

use super::{LEADER, Platform, defaults_for, leader_defaults};
use crate::actions;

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

pub(super) fn key_name(k: &str) -> Option<String> {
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
    parts.push(match k.key.as_str() {
        "up" if mac => "↑",
        "down" if mac => "↓",
        "left" if mac => "←",
        "right" if mac => "→",
        _ => &k.label,
    });
    parts.join(if mac { "" } else { "+" })
}

pub(super) fn format_recorded(k: &Keys, mac: bool) -> String {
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
pub fn bindings_for(
    overrides: &BTreeMap<String, String>,
    platform: Platform,
) -> Vec<(&'static str, Chord)> {
    let mac = platform.is_mac();
    let mut out: Vec<(&'static str, Option<Chord>)> = defaults_for(platform)
        .map(|(id, s)| (id, parse(s, mac)))
        .collect();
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
            leader_defaults()
                .filter(|(id, _)| !overrides.contains_key(*id))
                .map(|(id, key)| (id, parse(&format!("{LEADER} {key}"), mac))),
        )
        .filter_map(|(id, c)| Some((id, c?)))
        .collect()
}

pub(super) fn strokes(chord: &Chord) -> Vec<String> {
    match chord {
        Chord::Keys(key) => vec![key.keystroke()],
        Chord::Sequence(keys) => keys.iter().map(Keys::keystroke).collect(),
        Chord::DoubleShift => vec!["shift".into(); 2],
    }
}

pub(super) fn disjoint_scopes(a: &str, b: &str) -> bool {
    if a.starts_with("terminal.") != b.starts_with("terminal.") {
        return true;
    }
    let scope = |id: &str| {
        if id.starts_with("jira.board.") {
            "jira.board"
        } else {
            ""
        }
    };
    let (sa, sb) = (scope(a), scope(b));
    !sa.is_empty() && !sb.is_empty() && sa != sb
}

pub(super) fn conflict(candidate: &Chord, existing: &Chord) -> bool {
    let a = strokes(candidate);
    let b = strokes(existing);
    a.starts_with(&b) || b.starts_with(&a)
}

pub(super) fn chord_text(c: &Chord, mac: bool) -> String {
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

pub(super) fn matches_chord(
    chord: &Chord,
    query: &str,
    parsed: Option<&[String]>,
    mac: bool,
) -> bool {
    let bare = |s: &str| s.to_lowercase().replace([' ', '+'], "");
    let words = bare(query);
    let named = [format(chord, mac), chord_text(chord, mac)];
    !words.is_empty() && named.iter().any(|name| bare(name).contains(&words))
        || parsed.is_some_and(|q| strokes(chord).windows(q.len()).any(|w| w == q))
}
