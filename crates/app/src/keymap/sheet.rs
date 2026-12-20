//! Keyboard Shortcuts sheet overlay.

use gpui_kit::{App, IntoElement, ParentElement, Styled, Window, div, prelude::FluentBuilder};

use super::chord::{chord_text, format_key};
use super::terminal::{reaches_terminal, shifted_for_terminal};
use super::{Bound, Chord, MAC, format, in_terminal};
use crate::actions;
use ui::{self, space, text, theme, theme::mono};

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
