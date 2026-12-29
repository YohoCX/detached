//! Finding and replacing in an editor.

use std::{ops::Range, rc::Rc};

use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, Entity, Hsla, IntoElement, ParentElement, Styled,
    Subscription, Task, Window,
    base::input::{
        EditorState, RangeDecoration, RangeDecorationCollection, RangeDecorationStyle, Rope,
        RopeExt,
    },
    canvas, div,
};
use regex::{NoExpand, Regex};
use ropey::extra::esoterica::ropes_are_instances;

use crate::basis::{Icon, row};
use crate::controls::{FieldEvent, FieldState, button, field, icon_button};
use crate::find::{AROUND, Find, Searched, findable, mark};
use crate::theme::colors;
use crate::tokens::space;

impl Searched for EditorState {
    type Text = Rope;
    type Place = Range<usize>;

    fn searched(&self, _: &App) -> Rope {
        self.text().clone()
    }

    fn is_current(&self, text: &Rope, _: &App) -> bool {
        ropes_are_instances(text, self.text())
    }

    fn places(text: &Rope, words: &Regex) -> Vec<Range<usize>> {
        let text = text.to_string();
        words.find_iter(&text).map(|found| found.range()).collect()
    }

    fn selected_words(&self, _: &App) -> String {
        self.selected_text().to_string()
    }

    fn is_ahead(&self, place: &Range<usize>, _: Option<&Range<usize>>, past: bool) -> bool {
        let here = self.selected_range();
        place.start >= if past { here.end } else { here.start }
    }

    fn go_to(&mut self, place: &Range<usize>, cx: &mut Context<Self>) {
        let text = self.text().clone();
        let row = text.offset_to_point(place.start).row;
        self.unfold_at(text.offset_to_position(place.start), cx);
        let last = text.lines_len().saturating_sub(1);
        for row in [row.saturating_sub(AROUND), (row + AROUND).min(last)] {
            let start = text.line_start_offset(row);
            self.set_selected_range(start..start, cx);
        }
        self.set_selected_range(place.clone(), cx);
    }
}

/// The places drawn in the editor: only those near what is in view, as all could be too many.
struct Marked {
    places: Rc<Vec<Range<usize>>>,
    at: usize,
    color: Hsla,
    bytes: Range<usize>,
}

pub(super) struct Finder {
    state: Entity<EditorState>,
    find: Entity<Find<EditorState>>,
    /// What replaces the words.
    with: Entity<FieldState>,
    replaces: bool,
    marks: RangeDecorationCollection,
    marked: Option<Marked>,
    _replacing: Task<()>,
    _watch: [Subscription; 2],
}

impl Finder {
    /// Opened at once if there are `words`.
    pub fn new(
        state: &Entity<EditorState>,
        words: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let find = cx.new(|cx| {
            let mut find = Find::new(state, window, cx);
            if words.is_some() {
                find.show(words, window, cx);
            }
            find
        });
        let with = cx.new(|cx| FieldState::new(window, cx).placeholder("Replace with"));
        let enter = cx.subscribe_in(
            &with,
            window,
            |finder, _, event: &FieldEvent, window, cx| {
                if matches!(event, FieldEvent::PressEnter { .. }) {
                    finder.replace(window, cx);
                }
            },
        );
        let watch = cx.observe(&find, |_, _, cx| cx.notify());
        cx.on_release(|finder, cx| finder.marks.dispose(cx))
            .detach();
        Self {
            state: state.clone(),
            find,
            with,
            replaces: false,
            marks: state.update(cx, |state, cx| {
                // The kit has a bar of its own.
                state.set_searchable(false, cx);
                state.create_range_decorations_collection(Vec::new(), cx)
            }),
            marked: None,
            _replacing: Task::ready(()),
            _watch: [enter, watch],
        }
    }

    pub(super) fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find.update(cx, |find, cx| find.open(window, cx));
    }

    fn replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(place) = self.find.read(cx).present(cx) {
            let with = self.with.read(cx).value();
            self.state.update(cx, |state, cx| {
                state.set_selected_range(place, cx);
                state.replace(with, window, cx);
            });
            self.find.update(cx, |find, cx| find.search(true, cx));
        }
    }

    fn replace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let find = self.find.read(cx);
        let (Some(_), Some(words)) = (find.present(cx), find.pattern(cx)) else {
            return;
        };
        let (text, with) = (self.state.read(cx).searched(cx), self.with.read(cx).value());
        let old = text.clone();
        let new = cx.background_spawn(async move {
            let text = text.to_string();
            words.replace_all(&text, NoExpand(&with)).into_owned()
        });
        self._replacing = cx.spawn_in(window, async move |finder, cx| {
            let new = new.await;
            let _ = finder.update_in(cx, |finder, window, cx| {
                finder.state.update(cx, |state, cx| {
                    if state.is_current(&old, cx) {
                        let scroll = state.scroll_offset();
                        state.replace_all(new, window, cx);
                        state.set_scroll_offset(scroll, cx);
                    }
                });
            });
        });
    }

    /// Draws the marks for what is in view now, if the last ones do not do.
    fn mark(&mut self, cx: &mut Context<Self>) {
        let color = colors(cx).wait;
        let Some((places, at)) = self.find.read(cx).found() else {
            if self.marked.take().is_some() {
                self.marks.clear(cx);
            }
            return;
        };
        let state = self.state.read(cx);
        let Some(rows) = state.visible_row_range() else {
            return;
        };
        let text = state.text();
        let last = text.lines_len().saturating_sub(1);
        let bytes = |from: usize, to: usize| {
            text.line_start_offset(from)..text.line_end_offset(to.min(last))
        };
        let seen = bytes(rows.start, rows.end);
        if let Some(marked) = &self.marked
            && Rc::ptr_eq(&marked.places, places)
            && (marked.at, marked.color) == (at, color)
            && marked.bytes.start <= seen.start
            && marked.bytes.end >= seen.end
        {
            return;
        }
        let bytes = bytes(rows.start.saturating_sub(rows.len()), rows.end + rows.len());
        let first = places.partition_point(|place| place.end <= bytes.start);
        let near = places[first..].iter().enumerate();
        let marks = near
            .take_while(|(_, place)| place.start < bytes.end)
            .map(|(ix, place)| {
                RangeDecoration::new(place.clone())
                    .with_style(RangeDecorationStyle::Fill)
                    .with_color(mark(color, first + ix == at))
            });
        let marks = marks.collect();
        self.marked = Some(Marked {
            places: places.clone(),
            at,
            color,
            bytes,
        });
        self.marks.set(marks, cx);
    }
}

/// `text` of the editor with what finds words in it, and replaces them if it is `editable`.
pub(super) fn found_in(
    finder: &Entity<Finder>,
    text: impl IntoElement,
    editable: bool,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let state = finder.read(cx);
    let (find, replaces) = (state.find.clone(), state.replaces);
    let toggle = editable.then(|| {
        let (icon, name) = match replaces {
            true => (Icon::Down, "Hide replacing"),
            false => (Icon::Chevron, "Show replacing"),
        };
        icon_button("find.replaces", icon, name)
            .on_click(window.listener_for(finder, |finder, _, _, cx| {
                finder.replaces = !finder.replaces;
                cx.notify();
            }))
            .into_any_element()
    });
    let under = (editable && replaces).then(|| replacing(finder, window, cx));
    let marks = finder.clone();
    let mark = canvas(
        |_, _, _| {},
        // Only now is it known what is in view, and a notify while the window draws is lost.
        move |_, (), _, cx| cx.defer(move |cx| marks.update(cx, |finder, cx| finder.mark(cx))),
    );
    findable(&find, text, toggle, under, window, cx).child(mark.absolute().size_0())
}

fn replacing(finder: &Entity<Finder>, window: &Window, cx: &App) -> AnyElement {
    let state = finder.read(cx);
    let none = state.find.read(cx).present(cx).is_none();
    let one = button("find.replace", "Replace")
        .quiet()
        .disabled(none)
        .on_click(window.listener_for(finder, |finder, _, window, cx| finder.replace(window, cx)));
    let all = button("find.all", "Replace all")
        .quiet()
        .disabled(none)
        .on_click(window.listener_for(finder, |finder, _, window, cx| {
            finder.replace_all(window, cx)
        }));
    let with = field("find.with", &state.with, "Replace with")
        .bare()
        .lead(Icon::Edit);
    row()
        .gap(space::XS)
        .child(div().flex_1().min_w_0().px(space::SM).child(with))
        .children([one, all])
        .into_any_element()
}
