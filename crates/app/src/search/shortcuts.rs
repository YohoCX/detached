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
    let return_focus = window.focused(cx).map(|f| f.downgrade());
    let available: Vec<_> = actions::all_in(Some(window), cx)
        .into_iter()
        .filter(|(a, _)| a.id != SHEET)
        .collect();
    let keys = level("Keyboard shortcuts", "Find an action or its keys", {
        move |typed, cx| lines(typed.trim(), terminal, &available, cx)
    });
    let close = move |w: &mut Window, cx: &mut App| {
        window::sink(w, cx);
        if let Some(focus) = return_focus.as_ref().and_then(|f| f.upgrade()) {
            w.focus(&focus, cx);
        }
    };
    let chooser = cx.new(|cx| Chooser::new(SHEET, keys, "", close, window, cx));
    window::float(SHEET, chooser, window, cx);
}

fn lines(
    typed: &str,
    terminal: bool,
    available: &[(actions::Action, Option<&'static str>)],
    cx: &App,
) -> Vec<Line> {
    let all: Vec<_> = available
        .iter()
        .map(|&(action, off)| {
            let keys = keymap::chords(action.id, terminal, cx).join("  ");
            (action, off.is_none(), keys)
        })
        .filter(|(.., keys)| !keys.is_empty())
        .collect();
    let bare = |keys: &str| keys.to_lowercase().replace([' ', '+'], "");
    let mut lines = Vec::new();
    for name in GROUPS {
        let own: Vec<_> = (all.iter())
            .filter(|(a, ..)| action_group(a) == name)
            .collect();
        let mut found = fuzzy::filter(&own, typed, |(a, ..)| a.title);
        let named: Vec<_> = found.iter().map(|hit| hit.item.0.id).collect();
        let keyed = (own.iter())
            .filter(|(a, _, keys)| !named.contains(&a.id) && bare(keys).contains(&bare(typed)));
        found.extend(keyed.map(|item| fuzzy::Hit {
            item,
            indices: vec![],
        }));
        if !found.is_empty() {
            lines.push(group(name));
        }
        lines.extend(found.into_iter().map(|hit| {
            let (action, can, keys) = hit.item;
            let id = action.id;
            line(action.title)
                .icon(action_icon(action))
                .typed(hit.indices)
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
