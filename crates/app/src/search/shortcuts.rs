//! Every key by what it does; Enter does it.

use gpui_kit::{App, AppContext, Window};
use kit::basis::Icon;
use kit::fuzzy;
use kit::patterns::{Chooser, Line, group, level, line};

use super::palette::{GROUPS, action_group, action_icon};
use crate::{actions, keymap, settings, window};

const SHEET: &str = "keymap.sheet";

pub(super) fn toggle(window: &mut Window, cx: &mut App) {
    if window::afloat(window, cx) == Some(SHEET) {
        return window::sink(window, cx);
    }
    let terminal = keymap::in_terminal(window, cx);
    let keys = level("Keyboard shortcuts", "Find an action or its keys", {
        move |typed, cx| lines(typed.trim(), terminal, cx)
    });
    let chooser =
        cx.new(|cx| Chooser::new(SHEET, keys, "", |w, cx| window::sink(w, cx), window, cx));
    window::float(SHEET, chooser, window, cx);
}

fn lines(typed: &str, terminal: bool, cx: &App) -> Vec<Line> {
    let all = actions::all(cx).into_iter().filter(|(a, _)| a.id != SHEET);
    let all: Vec<_> = all
        .map(|(action, can)| {
            let keys = keymap::chords(action.id, terminal, cx).join("  ");
            (action, can, format!("{} {keys}", action.title), keys)
        })
        .filter(|(.., keys)| !keys.is_empty())
        .collect();
    let mut lines = Vec::new();
    for name in GROUPS {
        let own: Vec<_> = (all.iter())
            .filter(|(a, ..)| action_group(a) == name)
            .collect();
        let found = fuzzy::filter(&own, typed, |(_, _, words, _)| words);
        if !found.is_empty() {
            lines.push(group(name));
        }
        lines.extend(found.into_iter().map(|hit| {
            let (action, can, _, keys) = hit.item;
            let id = action.id;
            let letters = hit.indices.into_iter();
            line(action.title)
                .icon(action_icon(action))
                .typed(letters.filter(|n| *n < action.title.len()).collect())
                .keys(keys.clone())
                .off((!can).then_some("Not here"))
                .on_pick(move |window, cx| actions::dispatch(window, cx, id))
        }));
    }
    if typed.is_empty() {
        let change = line("Change the keys…").icon(Icon::Gear);
        lines.push(change.on_pick(|_, cx| settings::open(cx, "keymap")));
    }
    lines
}
