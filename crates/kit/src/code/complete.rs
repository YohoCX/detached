//! Words to insert at the caret: provider bridge and floating menu for `Code`.

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::base::input::{
    CompletionProvider, EditorState, Enter, Escape, InputOverlayKind, MoveDown, MoveUp, Rope,
    RopeExt, ShowCompletions,
};
use gpui_kit::base::{
    Align, Button as Base, POPUP_PRIORITY, Placement, Positioner, TestSupportExt,
};
use gpui_kit::{
    Action, AnyElement, App, AvailableSpace, Bounds, Context, Entity, InteractiveElement,
    IntoElement, KeyBinding, ParentElement, Pixels, Point, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, WeakEntity, Window, actions, canvas,
    div, point, prelude::FluentBuilder, px, size,
};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionResponse, CompletionTextEdit, TextEdit,
};

use crate::basis::{panel, scroll, small, tiny};
use crate::theme::{theme, within};
use crate::tokens::{self, HAIR, MENU, height, radius, space, width};

const MAX_ROWS: usize = 8;
pub(super) const CONTEXT: &str = "CodeWords";

actions!(code_words, [AcceptWord]);

/// One word to insert at the caret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Word {
    pub label: SharedString,
    pub insert: SharedString,
    pub about: Option<SharedString>,
}

pub type Words = Rc<dyn Fn(String, u32, u32, &mut Window, &mut App) -> Task<Vec<Word>>>;

pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(
            "ctrl-space",
            ShowCompletions,
            Some("Input && mode == editor"),
        ),
        KeyBinding::new(
            "tab",
            AcceptWord,
            Some("CodeWords > (Input && mode == editor)"),
        ),
    ]);
}

struct Provider(Words);

impl CompletionProvider for Provider {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _: CompletionContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<gpui_kit::Result<CompletionResponse>> {
        let offset = offset.min(text.len());
        let row = text.offset_to_point(offset).row;
        let line_start = text.line_start_offset(row);
        let before = text.slice(line_start..offset).to_string();
        let line = (row + 1) as u32;
        let column = before.chars().count() as u32;
        let rope = text.clone();
        let words = (self.0)(text.to_string(), line, column, window, cx);
        cx.spawn(async move |_| {
            let words = words.await;
            let end = rope.offset_to_position(offset);
            let items = words
                .into_iter()
                .map(|word| item_of(&rope, line_start, &before, end, word))
                .collect();
            Ok(CompletionResponse::Array(items))
        })
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        is_trigger(new_text)
    }
}

fn is_trigger(new_text: &str) -> bool {
    if new_text.is_empty() || new_text.contains(['\n', '\r']) {
        return false;
    }
    new_text
        .chars()
        .last()
        .is_some_and(|ch| ch.is_alphanumeric() || matches!(ch, '{' | '$' | '_' | '-' | '@'))
}

/// Byte offset in `before` where the longest case-insensitive prefix of `label` starts.
pub(super) fn replace_start(before: &str, label: &str) -> usize {
    let label = label.to_lowercase();
    let max = label.chars().count();
    let from = before
        .char_indices()
        .rev()
        .take(max)
        .last()
        .map_or(before.len(), |(at, _)| at);
    for (at, _) in before[from..].char_indices() {
        let start = from + at;
        if label.starts_with(&before[start..].to_lowercase()) {
            return start;
        }
    }
    before.len()
}

fn item_of(
    rope: &Rope,
    line_start: usize,
    before: &str,
    end: lsp_types::Position,
    word: Word,
) -> CompletionItem {
    let start = line_start + replace_start(before, &word.label);
    let range = lsp_types::Range {
        start: rope.offset_to_position(start),
        end,
    };
    CompletionItem {
        label: word.label.to_string(),
        detail: word.about.map(|about| about.to_string()),
        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
            range,
            new_text: word.insert.to_string(),
        })),
        ..CompletionItem::default()
    }
}

pub(super) struct WordsState {
    editor: WeakEntity<EditorState>,
    open: bool,
    revision: u64,
    items: Vec<CompletionItem>,
    offset: usize,
    trigger_start: Option<usize>,
    selected: usize,
    scroll: ScrollHandle,
    pointer: Option<Point<Pixels>>,
    ask: Option<Words>,
    demo: bool,
    demo_shown: bool,
    _watch: Subscription,
}

impl WordsState {
    pub(super) fn new(editor: &Entity<EditorState>, cx: &mut Context<Self>) -> Self {
        let watch = cx.observe(editor, |this, editor, cx| {
            if this.sync_menu(&editor, cx) {
                cx.notify();
            }
        });
        Self {
            editor: editor.downgrade(),
            open: false,
            revision: 0,
            items: Vec::new(),
            offset: 0,
            trigger_start: None,
            selected: 0,
            scroll: ScrollHandle::new(),
            pointer: None,
            ask: None,
            demo: false,
            demo_shown: false,
            _watch: watch,
        }
    }

    pub(super) fn sync(
        &mut self,
        editor: &Entity<EditorState>,
        editable: bool,
        ask: Option<Words>,
        demo: Option<Vec<Word>>,
        cx: &mut Context<Self>,
    ) {
        if !editor.read(cx).has_overlay_action_handler() {
            let words = cx.weak_entity();
            editor.update(cx, |state, _| {
                state.set_overlay_action_handler(move |kind, action, window, cx| {
                    if kind != InputOverlayKind::Completion {
                        return false;
                    }
                    words
                        .update(cx, |words, cx| words.handle_action(action, window, cx))
                        .unwrap_or(false)
                });
            });
        }
        match ask.filter(|_| editable) {
            Some(ask) => {
                if self.ask.as_ref().is_none_or(|old| !Rc::ptr_eq(old, &ask)) {
                    self.ask = Some(ask.clone());
                    editor.update(cx, |state, _| {
                        state.lsp_mut().completion_provider = Some(Rc::new(Provider(ask)));
                    });
                }
            }
            None => {
                if self.ask.take().is_some() {
                    editor.update(cx, |state, cx| {
                        state.lsp_mut().completion_provider = None;
                        state.dismiss_completion_overlay(cx);
                    });
                }
            }
        }
        if let Some(demo) = demo {
            self.demo = true;
            if !self.demo_shown {
                self.demo_shown = true;
                editor.update(cx, |state, cx| {
                    let offset = state.cursor().min(state.text().len());
                    let rope = state.text().clone();
                    let row = rope.offset_to_point(offset).row;
                    let line_start = rope.line_start_offset(row);
                    let before = rope.slice(line_start..offset).to_string();
                    let end = rope.offset_to_position(offset);
                    let items = demo
                        .into_iter()
                        .map(|word| item_of(&rope, line_start, &before, end, word))
                        .collect();
                    state.present_completion_items(offset, "", items, cx);
                });
            }
        }
        self.sync_menu(editor, cx);
    }

    fn sync_menu(&mut self, editor: &Entity<EditorState>, cx: &App) -> bool {
        let editor = editor.read(cx);
        let menu = editor.completion_menu_state();
        if self.open == menu.open && self.revision == menu.revision() {
            return false;
        }
        self.open = menu.open;
        self.revision = menu.revision();
        self.items = if menu.open {
            menu.items.clone()
        } else {
            Vec::new()
        };
        self.offset = editor.cursor();
        self.trigger_start = menu.trigger_start_offset;
        self.selected = 0;
        self.scroll.scroll_to_item(0);
        true
    }

    fn handle_action(
        &mut self,
        action: Box<dyn Action>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.open {
            return false;
        }
        if Enter::is_primary(&*action) {
            self.accept_deferred(self.selected, window, cx)
        } else if action.partial_eq(&Escape) {
            self.open = false;
            self.items.clear();
            cx.notify();
            true
        } else if action.partial_eq(&MoveUp) {
            self.step(true, cx)
        } else if action.partial_eq(&MoveDown) {
            self.step(false, cx)
        } else {
            false
        }
    }

    fn step(&mut self, back: bool, cx: &mut Context<Self>) -> bool {
        let len = self.items.len();
        if !self.open || len == 0 {
            return false;
        }
        self.selected = if back {
            (self.selected + len - 1) % len
        } else {
            (self.selected + 1) % len
        };
        // Row 0 sits after the top edge spacer.
        self.scroll.scroll_to_item(self.selected + 1);
        cx.notify();
        true
    }

    fn point(&mut self, at: Point<Pixels>, ix: usize, cx: &mut Context<Self>) {
        if self.pointer.replace(at) != Some(at) && self.selected != ix && ix < self.items.len() {
            self.selected = ix;
            cx.notify();
        }
    }

    fn take_item(
        &mut self,
        ix: usize,
        cx: &mut Context<Self>,
    ) -> Option<(CompletionItem, Range<usize>)> {
        let item = self.items.get(ix).cloned()?;
        let range = self.trigger_start.unwrap_or(self.offset)..self.offset;
        self.open = false;
        self.items.clear();
        cx.notify();
        Some((item, range))
    }

    // EditorState is mutably borrowed during overlay_action_handler, so defer the edit.
    fn accept_deferred(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((item, range)) = self.take_item(ix, cx) else {
            return false;
        };
        let editor = self.editor.clone();
        window.defer(cx, move |window, cx| {
            let _ = editor.update(cx, |editor, cx| {
                editor.insert_completion(&item, range, window, cx);
            });
        });
        true
    }

    fn accept_now(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((item, range)) = self.take_item(ix, cx) else {
            return;
        };
        if let Some(editor) = self.editor.upgrade() {
            editor.update(cx, |editor, cx| {
                editor.insert_completion(&item, range, window, cx);
                editor.dismiss_completion_overlay(cx);
            });
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.open && !self.items.is_empty()
    }

    pub(super) fn accept_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            self.accept_now(self.selected, window, cx);
        }
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.open = false;
        self.items.clear();
        cx.notify();
        if let Some(editor) = self.editor.upgrade() {
            editor.update(cx, |editor, cx| editor.dismiss_completion_overlay(cx));
        }
    }

    pub(super) fn draw(
        this: &Entity<Self>,
        editor: &Entity<EditorState>,
        window: &Window,
        cx: &App,
    ) -> Option<AnyElement> {
        let state = this.read(cx);
        if !state.open || state.items.is_empty() {
            return None;
        }
        let c = theme(cx).colors.panel();
        let selected = state.selected.min(state.items.len() - 1);
        let count = state.items.len();
        let is_demo = state.demo;
        let scroll_handle = state.scroll.clone();
        let wide = (window.viewport_size().width - space::SM * 2.).min(width::menu_most());
        let rows_h = height::menu_row() * count.min(MAX_ROWS) as f32 + MENU * 2. + HAIR * 2.;
        let most = (window.viewport_size().height - space::SM * 2.).min(rows_h);
        let rows: Vec<AnyElement> = state
            .items
            .iter()
            .enumerate()
            .map(|(n, item)| {
                let lit = n == selected;
                let label: SharedString = item.label.clone().into();
                let about: Option<SharedString> = item.detail.clone().map(Into::into);
                let click = this.clone();
                let point_at = this.clone();
                let words = div()
                    .flex()
                    .flex_1()
                    .items_baseline()
                    .justify_between()
                    .min_w_0()
                    .overflow_hidden()
                    .gap(space::MD)
                    .child(small(label.clone()))
                    .children(about.clone().map(|about| tiny(about).dim()));
                let line = Base::new(("code.word", n))
                    .role(Role::MenuItem)
                    .accessibility_label(label)
                    .aria_selected(lit)
                    .when_some(about, |b, about| b.aria_description(about))
                    .focusable(false)
                    .relative()
                    .w_full()
                    .justify_start()
                    .h(height::menu_row())
                    .px(space::SM)
                    .gap(space::ROW)
                    .rounded(radius::MENU_ROW)
                    .text_color(c.t1)
                    .cursor_pointer()
                    .when(lit, |b| b.bg(c.sel).aria_active_descendant())
                    .on_mouse_move(move |e, _, cx| {
                        point_at.update(cx, |w, cx| w.point(e.position, n, cx));
                    })
                    .on_click(move |_, window, cx| {
                        click.update(cx, |w, cx| {
                            w.accept_now(n, window, cx);
                        });
                    })
                    .child(words);
                div().px(MENU).child(line).into_any_element()
            })
            .collect();
        let edge = || div().h(MENU);
        let list = scroll("code.words.rows", edge())
            .track(&scroll_handle)
            .children(rows)
            .child(edge());
        let dismiss = this.clone();
        let card = panel(cx)
            .rounded(radius::MENU)
            .id("code.words")
            .when(!is_demo, |d| {
                d.on_mouse_down_out(move |_, _, cx| {
                    dismiss.update(cx, |w, cx| w.dismiss(cx));
                })
            })
            .test_support()
            .role(Role::Menu)
            .font_family(theme(cx).font.clone())
            .text_color(c.t1)
            .max_w(wide)
            .max_h(most)
            .child(list);
        let content = within(c, card).into_any_element();
        let editor = editor.clone();
        let popup = canvas(
            move |bounds, window, cx| {
                let caret = caret_bounds(editor.read(cx), bounds);
                let mut place = Positioner::side(caret)
                    .placement(Placement::Bottom)
                    .align(Align::Start)
                    .offset(space::XS)
                    .margin(space::SM)
                    .occlude()
                    .child(content)
                    .into_any_element();
                let room = AvailableSpace::MaxContent;
                place.layout_as_root(size(room, room), window, cx);
                window.defer_draw(place, window.element_offset(), POPUP_PRIORITY, None);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();
        Some(popup.into_any_element())
    }
}

fn caret_bounds(state: &EditorState, fallback: Bounds<Pixels>) -> Bounds<Pixels> {
    if let Some(now) = state.prepaint_caret_geometry() {
        let (stands, scroll) = (now.cursor_bounds(), now.scroll_offset());
        if stands.size.height > px(0.) {
            // Vertical scroll is not folded into `cursor_bounds().origin.y`.
            return Bounds::new(
                point(stands.origin.x, stands.origin.y + scroll.y),
                stands.size,
            );
        }
    }
    let view = state.input_bounds();
    let view = if view.size.height > px(0.) {
        view
    } else {
        fallback
    };
    let line_h = state.line_height().unwrap_or_else(height::line);
    let pos = state.cursor_position();
    let x = view.origin.x + space::SM;
    let y = view.origin.y + space::SM + line_h * pos.line as f32 + state.scroll_offset().y;
    Bounds::new(point(x, y), size(tokens::CARET, line_h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaced_part_is_longest_case_insensitive_prefix_of_label() {
        fn part<'a>(before: &'a str, label: &str) -> &'a str {
            &before[replace_start(before, label)..]
        }
        assert_eq!(part("Content-Ty", "Content-Type"), "Content-Ty");
        assert_eq!(part("{{ho", "HOST"), "ho");
        assert_eq!(part("po", "POST"), "po");
        assert_eq!(part("", "GET"), "");
        assert_eq!(part("GET {{H", "HOST"), "H");
        assert_eq!(part("GET {{$u", "$uuid"), "$u");
        assert_eq!(part("GET ", "GET"), "");
        assert_eq!(part("GET é", "Élan"), "é");
    }

    #[test]
    fn trigger_accepts_word_and_symbol_chars_only_on_single_line() {
        for ok in ["a", "Z", "é", "5", "{", "$", "_", "-", "@", "ru"] {
            assert!(is_trigger(ok), "{ok:?}");
        }
        for no in ["", " ", "\n", "\r\n", "a\nb", "a\r\nb", ":", ".", "}"] {
            assert!(!is_trigger(no), "{no:?}");
        }
    }
}
