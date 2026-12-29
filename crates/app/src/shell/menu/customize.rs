//! The menu while the person arranges it: its rows move and leave, the other pages can come in.

use gpui_kit::{
    App, Axis, FocusHandle, InteractiveElement, IntoElement, KeyBinding, ParentElement,
    SharedString, Styled, Window, div,
};
use kit::Tone;
use kit::basis::{Icon, column, row};
use kit::controls::{button, row_button};
use kit::patterns::movable;
use kit::tokens::space;

use super::order::{self, Shelf};
use super::places::{Entries, Entry};
use crate::settings;
use crate::shell::controls::{set_menu, shell};

const CONTEXT: &str = "CustomizeMenu";

gpui_kit::actions!(customize_menu, [Up, Down, Done]);

/// A page on its way to another place.
#[derive(Clone)]
struct Moved(SharedString);

pub(in crate::shell) fn bind_keys(cx: &mut App) {
    let on = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("alt-up", Up, on),
        KeyBinding::new("alt-down", Down, on),
        KeyBinding::new("escape", Done, on),
    ]);
}

pub(in crate::shell) fn start(window: &mut Window, cx: &mut App) {
    settings::close_in(window, cx);
    set_menu(true, window, cx);
    if let Some(shell) = shell(window, cx) {
        shell.update(cx, |shell, cx| {
            let focus = shell.customizing.get_or_insert_with(|| cx.focus_handle());
            window.focus(focus, cx);
            cx.notify();
        });
    }
}

fn finish(window: &mut Window, cx: &mut App) {
    if let Some(shell) = shell(window, cx) {
        shell.update(cx, |shell, cx| {
            shell.customizing = None;
            window.focus(&shell.focus, cx);
            cx.notify();
        });
    }
}

pub(super) fn draw(entries: Entries, focus: &FocusHandle, cx: &App) -> impl IntoElement + use<> {
    let ids: Vec<_> = entries.shown.iter().map(|e| e.id.clone()).collect();
    let shown = entries.shown.into_iter().enumerate();
    let shown = shown.map(|(at, entry)| {
        let above = at.checked_sub(1).and_then(|at| ids.get(at));
        let near = [above, ids.get(at + 1)].map(Option::<&_>::cloned);
        in_menu(at, entry, near, focus, cx)
    });
    let behind = entries.behind.into_iter().map(|entry| {
        let put = put_button(&entry.id, Shelf::Menu, focus, cx);
        entry.row().tone(Tone::Faint).trailing(put)
    });
    let off = entries.off.into_iter().map(|entry| {
        let put = put_button(&entry.id, Shelf::Menu, focus, cx);
        let row = entry.row().tone(Tone::Faint).aside("Hidden");
        row.trailing(put)
    });
    let done = button("menu.done", "Done").on_click(|_, w, cx| finish(w, cx));
    let reset = button("menu.reset", "Reset").quiet();
    column()
        .gap_0()
        .key_context(CONTEXT)
        .track_focus(focus)
        .on_action(|_: &Done, w, cx| finish(w, cx))
        .on_action(|_: &Up, _, _| {})
        .on_action(|_: &Down, _, _| {})
        .children(entries.home.map(Entry::row))
        .children(shown)
        .children(behind)
        .children(off)
        .child(
            row()
                .pt(space::XS)
                .gap(space::XS)
                .child(done)
                .child(reset.on_click(|_, _, cx| order::reset(cx))),
        )
}

/// The row at `at`, between those of `near`.
fn in_menu(
    at: usize,
    entry: Entry,
    [above, below]: [Option<SharedString>; 2],
    focus: &FocusHandle,
    cx: &App,
) -> impl IntoElement + use<> {
    let (id, title) = (entry.id.clone(), entry.title.clone());
    let step = |to: Option<SharedString>| {
        let id = id.clone();
        move |cx: &mut App| {
            if let Some(to) = &to {
                order::move_to(&id, to, cx);
            }
        }
    };
    let (up, down) = (step(above), step(below));
    let place = SharedString::from(format!("page.place.{id}"));
    // A row takes the keyboard only when it can be pressed.
    let line = entry.row().on_click(|_, _, _| {});
    let line = line.trailing(put_button(&id, Shelf::More, focus, cx));
    let what = (Moved(id.clone()), title);
    let line = movable(
        place,
        Axis::Vertical,
        at,
        what,
        line,
        move |Moved(from), _, cx| {
            order::move_to(from, &id, cx);
        },
    );
    div()
        .on_action(move |_: &Up, _, cx| up(cx))
        .on_action(move |_: &Down, _, cx| down(cx))
        .child(line)
}

/// Puts the page in the menu, or behind More.
fn put_button(
    id: &SharedString,
    shelf: Shelf,
    focus: &FocusHandle,
    cx: &App,
) -> impl IntoElement + use<> {
    let (icon, name) = match shelf {
        Shelf::Menu => (Icon::Plus, "Keep in the menu"),
        Shelf::More | Shelf::Off => (Icon::Close, "Move to More"),
    };
    let (page, focus) = (id.clone(), focus.clone());
    let act = move |window: &mut Window, cx: &mut App| {
        order::put(&page, shelf, cx);
        // The pressed button is gone, and Escape still has to be heard here.
        window.focus(&focus, cx);
    };
    row_button(
        SharedString::from(format!("page.put.{id}")),
        icon,
        name,
        act,
        cx,
    )
}
