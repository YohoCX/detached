//! Terminal find bar and counter over screen and scrollback (counter model from shellio, MIT;
//! see `LICENSE-shellio.txt`).

use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{Escape, InputEvent, InputState};
use gpui_kit::{
    AnyElement, AppContext, Context, Entity, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, StatefulInteractiveElement, Styled, Subscription, Window, div,
};

use super::ghostty::SearchStatus;
use super::session::Session;
use ui::key_hints::HintClick;
use ui::theme::mono;
use ui::{self, Icon, radius, space, text, theme};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SearchCount {
    #[default]
    Empty,
    NoMatches,
    Found(usize),
    Selected {
        selected: usize,
        total: usize,
    },
}

impl SearchCount {
    pub(super) fn from_status(query: &str, status: SearchStatus) -> Self {
        if query.is_empty() {
            return Self::Empty;
        }
        match (status.total, status.selected) {
            (0, _) => Self::NoMatches,
            (total, None) => Self::Found(total),
            (total, Some(selected)) => Self::Selected { selected, total },
        }
    }

    pub(super) fn text(self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::NoMatches => "No matches".to_owned(),
            Self::Found(total) => format!("{total} found"),
            Self::Selected { selected, total } => format!("{} of {total}", selected + 1),
        }
    }
}

pub(super) struct FindBar {
    input: Entity<InputState>,
    query: String,
    count: SearchCount,
    _sub: Subscription,
}

impl Session {
    pub(super) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(find) = &self.find {
            let input = find.input.clone();
            input.update(cx, |i, cx| {
                i.focus(window, cx);
                i.select_all(window, cx);
            });
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in terminal"));
        input.update(cx, |i, cx| i.focus(window, cx));
        let sub = cx.subscribe(
            &input,
            |this: &mut Self, input, e: &InputEvent, cx| match e {
                InputEvent::Change => {
                    let query = input.read(cx).value().to_string();
                    this.update_find_query(query, cx);
                }
                InputEvent::PressEnter { shift, .. } => {
                    if *shift {
                        this.find_prev(cx);
                    } else {
                        this.find_next(cx);
                    }
                }
                _ => {}
            },
        );
        self.find = Some(FindBar {
            input,
            query: String::new(),
            count: SearchCount::Empty,
            _sub: sub,
        });
        cx.notify();
    }

    fn update_find_query(&mut self, query: String, cx: &mut Context<Self>) {
        let status = super::lock(&self.term).search_set(&query);
        if let Some(find) = &mut self.find {
            find.count = SearchCount::from_status(&query, status);
            find.query = query;
        }
        cx.notify();
    }

    pub(super) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.take().is_none() {
            return;
        }
        super::lock(&self.term).search_clear();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn find_next(&mut self, cx: &mut Context<Self>) {
        self.step_find(true, cx);
    }

    pub(super) fn find_prev(&mut self, cx: &mut Context<Self>) {
        self.step_find(false, cx);
    }

    fn step_find(&mut self, next: bool, cx: &mut Context<Self>) {
        let Some(query) = self.find.as_ref().map(|f| f.query.clone()) else {
            return;
        };
        if query.is_empty() {
            return;
        }
        let status = {
            let mut term = super::lock(&self.term);
            if next {
                term.search_next()
            } else {
                term.search_prev()
            }
        };
        if let Some(find) = &mut self.find {
            find.count = SearchCount::from_status(&query, status);
        }
        cx.notify();
    }

    pub(super) fn sync_find_count(&mut self, status: SearchStatus) {
        if let Some(find) = &mut self.find {
            find.count = SearchCount::from_status(&find.query, status);
        }
    }

    pub(super) fn render_find_bar(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let find = self.find.as_ref()?;
        let t = theme(cx);
        let count_text = find.count.text();
        let count_color = if find.count == SearchCount::NoMatches {
            t.error
        } else {
            t.muted
        };
        let next = ui::titled_action(
            ui::icon_button("terminal.find.next", Icon::Up, cx),
            "Next match",
            "terminal.findNext",
        )
        .test_support()
        .on_hint_click(cx.listener(|s, _, _, cx| s.find_next(cx)));
        let prev = ui::titled_action(
            ui::icon_button("terminal.find.prev", Icon::Next, cx),
            "Previous match",
            "terminal.findPrev",
        )
        .test_support()
        .on_hint_click(cx.listener(|s, _, _, cx| s.find_prev(cx)));
        let close = ui::titled(
            ui::icon_button("terminal.find.close", Icon::Close, cx),
            "Close find",
        )
        .test_support()
        .on_hint_click(cx.listener(|s, _, window, cx| s.close_find(window, cx)));

        Some(
            div()
                .id("terminal.find")
                .test_support()
                .occlude()
                // Overlay so opening Find never resizes the PTY or triggers a ConPTY redraw.
                .absolute()
                .top(space::XS)
                .right_0()
                .w(ui::theme::terminal::find_width())
                .max_w_full()
                .flex()
                .min_w_0()
                .items_center()
                .gap(space::SM)
                .px(space::SM)
                .py(space::XS)
                .rounded(radius::ITEM)
                .bg(t.card)
                .border_1()
                .border_color(t.line)
                .overflow_hidden()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_mouse_move(|_, _, cx| cx.stop_propagation())
                .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_up(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .on_action(cx.listener(|s, _: &Escape, window, cx| {
                    s.close_find(window, cx);
                    cx.stop_propagation();
                }))
                .on_key_down(cx.listener(|s, e: &KeyDownEvent, window, cx| {
                    if e.keystroke.key == "escape" {
                        s.close_find(window, cx);
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                }))
                .child(
                    div().flex_1().min_w_0().child(
                        ui::input(&find.input, cx)
                            .id("terminal.find.input")
                            .aria_label("Find in terminal"),
                    ),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(space::XS)
                        .child(
                            div()
                                .id("terminal.find.count")
                                .test_support()
                                .aria_label(count_text.clone())
                                .min_w(ui::theme::scale(space::MD * 11.))
                                .text_right()
                                .font_family(mono(cx))
                                .text_size(text::small())
                                .text_color(count_color)
                                .whitespace_nowrap()
                                .child(count_text),
                        )
                        .child(next)
                        .child(prev)
                        .child(close),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::ghostty::Term;
    use crate::terminal::session::Grid;

    #[test]
    fn counter_formats_empty_no_matches_found_and_selected() {
        let status = |total, selected| SearchStatus { total, selected };
        assert_eq!(SearchCount::from_status("", status(3, Some(0))).text(), "");
        assert_eq!(
            SearchCount::from_status("abc", status(0, None)).text(),
            "No matches"
        );
        assert_eq!(
            SearchCount::from_status("abc", status(17, None)).text(),
            "17 found"
        );
        assert_eq!(
            SearchCount::from_status("abc", status(17, Some(2))).text(),
            "3 of 17"
        );
    }

    #[test]
    fn search_scans_screen_and_scrollback_and_steps_between_matches() {
        let mut term = Term::new(None, None).unwrap();
        term.resize(Grid { cols: 40, rows: 5 }, 8, 16);
        term.advance(b"needle-top\r\n");
        for i in 1..=450 {
            term.advance(format!("filler-{i:03}\r\n").as_bytes());
        }
        term.advance(b"needle-bottom");

        let found = term.search_set("NEEDLE");
        assert_eq!(
            found,
            SearchStatus {
                total: 2,
                selected: None
            }
        );

        let first = term.search_next();
        assert_eq!(
            first,
            SearchStatus {
                total: 2,
                selected: Some(0)
            }
        );
        let vp_first = term.viewport_matches();
        assert!(vp_first.iter().any(|m| m.selected));

        let second = term.search_next();
        assert_eq!(
            second,
            SearchStatus {
                total: 2,
                selected: Some(1)
            }
        );
        let mut visible = String::new();
        term.screen(|c| visible.push_str(c.text));
        assert!(
            visible.contains("needle-top"),
            "stepping to older match must scroll viewport into scrollback"
        );
        let vp_second = term.viewport_matches();
        assert!(vp_second.iter().any(|m| m.selected));

        let back = term.search_prev();
        assert_eq!(
            back,
            SearchStatus {
                total: 2,
                selected: Some(0)
            }
        );
        let vp_back = term.viewport_matches();
        assert!(vp_back.iter().any(|m| m.selected));

        term.search_clear();
        assert!(term.viewport_matches().is_empty());
    }
}
