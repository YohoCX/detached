//! Plugin marks in the gutter, plugin syntax colors, and line problems for `Code`.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::base::TestSupportExt;
use gpui_kit::base::input::{
    self, EditorState, FoldRange, HighlightStyleResolver, InputHighlighter,
    InputHighlighterFactory, Rope, RopeExt, TextDecoration, TextDecorationCollection,
};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, EntityId, Global, HighlightStyle,
    InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, UnderlineStyle, Window, div,
};

use crate::basis::Icon;
use crate::controls::{icon_button, tip};
use crate::highlight::{self, Styles};
use crate::theme::{Tone, colors};
use crate::tokens::{self, HAIR, height, space};

const LANG_A: &str = "__plugin_a";
const LANG_B: &str = "__plugin_b";

/// What a plugin says about a text. Lines count from 1.
#[derive(Debug, Default)]
pub struct Notes {
    pub marks: Vec<Mark>,
    /// In the order of their lines and starts.
    pub colors: Vec<ColorSpan>,
    pub problems: Vec<ProblemNote>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub line: u32,
    pub title: SharedString,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorSpan {
    pub line: u32,
    /// Character offsets within the line.
    pub start: usize,
    pub end: usize,
    /// Token name resolved by `highlight::Colors` (`"keyword"`, `"string"`, etc.).
    pub token: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProblemNote {
    pub line: u32,
    /// The characters of the line it is about, or the whole line.
    pub chars: Option<Range<usize>>,
    pub error: bool,
    pub message: SharedString,
}

impl ProblemNote {
    /// The bytes of `line` to underline.
    fn place(&self, line: &str) -> Range<usize> {
        let at = |n| line.char_indices().nth(n).map_or(line.len(), |(at, _)| at);
        let words = self.chars.as_ref().map(|c| at(c.start)..at(c.end));
        words.filter(|words| !words.is_empty()).unwrap_or_else(|| {
            let start = line.len() - line.trim_start().len();
            start..start + line.trim().len()
        })
    }
}

pub(super) type RunHandler = Rc<dyn Fn(u32, &mut Window, &mut App)>;

/// By editor: it keeps the first list of colors it is given, wherever it is drawn later.
#[derive(Default)]
struct Layers(HashMap<EntityId, Entity<PluginLayer>>);

impl Global for Layers {}

pub(super) struct PluginLayer {
    spans: Rc<RefCell<Spans>>,
    notes: Option<Rc<Notes>>,
    problem_marks: TextDecorationCollection,
    saved_lang: Option<SharedString>,
    flip: bool,
}

impl PluginLayer {
    pub fn of(state: &Entity<EditorState>, cx: &mut App) -> Entity<Self> {
        let id = state.entity_id();
        if let Some(layer) = cx.default_global::<Layers>().0.get(&id) {
            return layer.clone();
        }
        let layer = cx.new(|cx| Self::new(state, cx));
        cx.global_mut::<Layers>().0.insert(id, layer.clone());
        cx.observe_release(state, move |_, cx| {
            cx.global_mut::<Layers>().0.remove(&id);
        })
        .detach();
        layer
    }

    fn new(state: &Entity<EditorState>, cx: &mut Context<Self>) -> Self {
        let spans = Rc::<RefCell<Spans>>::default();
        let factory = factory_with(Rc::clone(&spans));
        let problem_marks = state.update(cx, |state, cx| {
            state.ensure_highlighter_factory(factory);
            state.create_decorations_collection(Vec::new(), cx)
        });
        Self {
            spans,
            notes: None,
            problem_marks,
            saved_lang: None,
            flip: false,
        }
    }

    pub fn sync(
        &mut self,
        state: &Entity<EditorState>,
        notes: Option<&Rc<Notes>>,
        cx: &mut Context<Self>,
    ) {
        let same = match (&self.notes, notes) {
            (None, None) => return,
            (Some(old), Some(new)) => Rc::ptr_eq(old, new),
            _ => false,
        };
        let colors = notes.map_or(&[][..], |notes| &notes.colors);
        let language = state.read(cx).language_name();
        // A file read anew gets its own language back.
        let lost = !colors.is_empty() && !is_plugin_lang(&language);
        if !same || lost {
            self.color(state, colors, language, cx);
        }
        if !same {
            let problems = notes.map_or(&[][..], |notes| &notes.problems);
            self.mark_problems(state, problems, cx);
            self.notes = notes.cloned();
        }
    }

    fn color(
        &mut self,
        state: &Entity<EditorState>,
        colors: &[ColorSpan],
        language: SharedString,
        cx: &mut Context<Self>,
    ) {
        let is_ours = is_plugin_lang(&language);
        if colors.is_empty() {
            *self.spans.borrow_mut() = Spans::default();
            if let Some(own) = self.saved_lang.take().filter(|_| is_ours) {
                state.update(cx, |e, cx| e.set_highlighter(own, cx));
            }
            return;
        }
        *self.spans.borrow_mut() = Spans::of(&state.read(cx).text().to_string(), colors);
        if !is_ours {
            self.saved_lang = Some(language);
        }
        self.flip = !self.flip;
        let tag = if self.flip { LANG_A } else { LANG_B };
        state.update(cx, |e, cx| e.set_highlighter(tag, cx));
    }

    fn mark_problems(
        &mut self,
        state: &Entity<EditorState>,
        problems: &[ProblemNote],
        cx: &mut Context<Self>,
    ) {
        let c = colors(cx);
        let text = state.read(cx).text().clone();
        let total = text.lines_len();
        let marks = problems.iter().filter_map(|p| {
            let row = (p.line as usize)
                .checked_sub(1)
                .filter(|row| *row < total)?;
            let start = text.line_start_offset(row);
            let line = text.slice(start..text.line_end_offset(row)).to_string();
            let words = p.place(&line);
            let underline = UnderlineStyle {
                color: Some(if p.error { c.bad } else { c.wait }),
                thickness: HAIR,
                wavy: false,
            };
            let style = HighlightStyle {
                underline: Some(underline),
                ..Default::default()
            };
            Some(TextDecoration::new(
                start + words.start..start + words.end,
                style,
            ))
        });
        self.problem_marks.set(marks.collect::<Vec<_>>(), cx);
    }
}

/// Colored ranges of bytes in the order of their starts; they may overlap.
#[derive(Default)]
struct Spans {
    all: Vec<(Range<usize>, &'static str)>,
    longest: usize,
}

impl Spans {
    fn of(text: &str, colors: &[ColorSpan]) -> Self {
        let mut colors = colors.iter().peekable();
        let mut all = Vec::with_capacity(colors.len());
        let mut start = 0;
        for (line, number) in text.split('\n').zip(1..) {
            let mut chars = Vec::new();
            while let Some(color) = colors.next_if(|color| color.line <= number) {
                if chars.is_empty() {
                    chars.extend(line.trim_end_matches('\r').char_indices().map(|(at, _)| at));
                    chars.push(line.trim_end_matches('\r').len());
                }
                let last = chars.len() - 1;
                let bytes = chars[color.start.min(last)]..chars[color.end.min(last)];
                if color.line == number && !bytes.is_empty() {
                    all.push((start + bytes.start..start + bytes.end, color.token));
                }
            }
            start += line.len() + 1;
        }
        Self::sorted(all)
    }

    fn sorted(mut all: Vec<(Range<usize>, &'static str)>) -> Self {
        all.sort_by_key(|(range, _)| range.start);
        let longest = all.iter().map(|(range, _)| range.len()).max();
        Self {
            all,
            longest: longest.unwrap_or(0),
        }
    }

    /// Moves along with the text until the plugin has read it again.
    fn edit(&mut self, edit: &input::InputEdit) {
        let (from, old, new) = (edit.start_byte, edit.old_end_byte, edit.new_end_byte);
        let mut all = std::mem::take(&mut self.all);
        all.retain_mut(|(range, _)| {
            range.start = match range.start {
                at if at >= old => at - old + new,
                at if at < from => at,
                _ => new,
            };
            range.end = match range.end {
                at if at <= from => at,
                at if at >= old => at - old + new,
                _ => from,
            };
            range.start < range.end
        });
        *self = Self::sorted(all);
    }

    fn within(&self, range: &Range<usize>) -> impl Iterator<Item = &(Range<usize>, &'static str)> {
        let first = (self.all).partition_point(|(r, _)| r.start + self.longest <= range.start);
        self.all[first..]
            .iter()
            .take_while(|(r, _)| r.start < range.end)
            .filter(|(r, _)| r.end > range.start)
    }
}

fn is_plugin_lang(tag: &str) -> bool {
    tag == LANG_A || tag == LANG_B
}

fn factory_with(spans: Rc<RefCell<Spans>>) -> InputHighlighterFactory {
    Rc::new(move |tag| {
        if is_plugin_lang(tag) {
            return Some(Box::new(PluginHighlighter {
                tag: tag.to_owned().into(),
                spans: Rc::clone(&spans),
            }));
        }
        highlight::make(tag)
    })
}

#[cfg(test)]
thread_local!(pub(super) static RETURNED: std::cell::Cell<Styles> = std::cell::Cell::default());

struct PluginHighlighter {
    tag: SharedString,
    spans: Rc<RefCell<Spans>>,
}

impl InputHighlighter for PluginHighlighter {
    fn language(&self) -> SharedString {
        self.tag.clone()
    }

    fn update(
        &mut self,
        edit: Option<input::InputEdit>,
        _: &Rope,
        _: bool,
        _: &mut Window,
        _: &mut Context<EditorState>,
    ) {
        if let Some(edit) =
            edit.filter(|edit| edit.old_end_byte.max(edit.new_end_byte) > edit.start_byte)
        {
            self.spans.borrow_mut().edit(&edit);
        }
    }

    fn styles(&self, range: &Range<usize>, colors: &dyn HighlightStyleResolver) -> Styles {
        let spans = self.spans.borrow();
        let styles = spans.within(range).filter_map(|(r, token)| {
            let part = r.start.max(range.start)..r.end.min(range.end);
            Some((part, colors.style(token)?))
        });
        let styles = highlight::flatten(range.clone(), styles.collect());
        #[cfg(test)]
        RETURNED.set(styles.clone());
        styles
    }

    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }

    fn fold_ranges_for_edit(&self, _: Range<usize>, _: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}

/// Narrow gutter strip beside the editor showing run buttons for marks and icons for problems.
pub(super) fn gutter(
    state: &Entity<EditorState>,
    notes: &Notes,
    on_run: Option<&RunHandler>,
    cx: &App,
) -> Option<AnyElement> {
    if notes.marks.is_empty() && notes.problems.is_empty() {
        return None;
    }
    let c = colors(cx);
    let editor = state.read(cx);
    let line_h = editor.line_height().unwrap_or_else(height::line);
    let top = space::SM + editor.scroll_offset().y;
    let visible = editor.visible_row_range().unwrap_or(0..200);
    // Folded and wrapped lines above move a line to another row.
    let place = |line: u32| {
        let row = (line as usize).checked_sub(1)?;
        let row = (visible.contains(&row))
            .then(|| editor.display_map().buffer_line_to_display_row_range(row))??;
        let place = div().absolute().left_0().right_0();
        let place = place.top(top + line_h * row.start as f32).h(line_h);
        Some(place.flex().items_center().justify_center())
    };
    let mut by_line: BTreeMap<u32, (bool, Vec<&str>)> = BTreeMap::new();
    for p in &notes.problems {
        let entry = by_line.entry(p.line).or_default();
        entry.0 |= p.error;
        entry.1.push(p.message.as_ref());
    }
    let marks = notes.marks.iter().filter_map(|m| {
        let (line, run) = (m.line, on_run.cloned());
        let id = SharedString::from(format!("code.mark.{line}"));
        let mut button = icon_button(id, Icon::Play, m.title.clone()).on_click(move |_, w, cx| {
            if let Some(run) = &run {
                run(line, w, cx);
            }
        });
        if let Some((error, msgs)) = by_line.get(&line) {
            let text = format!("{}\n{}", m.title, msgs.join("\n"));
            let tone = if *error { Tone::Bad } else { Tone::Waits };
            button = button.tip(text).tone(tone);
        }
        Some(place(line)?.child(button).into_any_element())
    });
    let problems = by_line.iter().filter_map(|(&line, (error, msgs))| {
        if notes.marks.iter().any(|m| m.line == line) {
            return None;
        }
        let (icon, color) = match *error {
            true => (Icon::Error, c.bad),
            false => (Icon::Warning, c.wait),
        };
        let message: SharedString = msgs.join("\n").into();
        let place = place(line)?
            .id(SharedString::from(format!("code.problem.{line}")))
            .test_support()
            .aria_label(message.clone())
            .tooltip(tip(message))
            .text_color(color)
            .child(icon.size(tokens::ICON_SMALL));
        Some(place.into_any_element())
    });
    let strip = div()
        .id("code.gutter")
        .test_support()
        .relative()
        .flex_none()
        .w(height::control())
        .h_full()
        .overflow_hidden()
        .children(marks)
        .children(problems);
    Some(strip.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color(line: u32, start: usize, end: usize) -> ColorSpan {
        let token = "keyword";
        ColorSpan {
            line,
            start,
            end,
            token,
        }
    }

    fn edit(start_byte: usize, old_end_byte: usize, new_end_byte: usize) -> input::InputEdit {
        let at = input::Point::new(0, 0);
        input::InputEdit {
            start_byte,
            old_end_byte,
            new_end_byte,
            start_position: at,
            old_end_position: at,
            new_end_position: at,
        }
    }

    #[test]
    fn a_problem_is_about_its_characters_or_its_line() {
        let of = |line: &'static str, chars| {
            let note = ProblemNote {
                line: 1,
                chars,
                error: true,
                message: "".into(),
            };
            &line[note.place(line)]
        };
        assert_eq!(of("  é{{host}} x\r", Some(3..11)), "{{host}}");
        assert_eq!(of("  é{{host}} x\r", None), "é{{host}} x");
        assert_eq!(of("  é x", Some(4..99)), "x");
        assert_eq!(of("  é x", Some(50..99)), "é x");
        assert_eq!(of("   ", None), "");
    }

    fn shown<'a>(text: &'a str, spans: &Spans) -> Vec<&'a str> {
        spans.all.iter().map(|(r, _)| &text[r.clone()]).collect()
    }

    #[test]
    fn colors_are_counted_in_characters_and_kept_within_their_line() {
        let text = "GET é😀x\r\n\nend";
        let colors = [
            color(1, 0, 3),
            color(1, 4, 6),
            color(1, 6, 99),
            color(2, 0, 1),
            color(3, 1, 3),
            color(9, 0, 1),
        ];
        let spans = Spans::of(text, &colors);
        assert_eq!(shown(text, &spans), ["GET", "é😀", "x", "nd"]);
        let at = text.find("end").unwrap();
        assert_eq!(spans.within(&(at..at + 3)).count(), 1);
        assert_eq!(spans.within(&(0..text.len())).count(), 4);
    }

    #[test]
    fn colors_move_with_edits() {
        let colors = [color(1, 0, 3), color(1, 4, 7), color(1, 8, 11)];
        let after = |start, old, new, text: &'static str| {
            let mut spans = Spans::of("one two six", &colors);
            spans.edit(&edit(start, old, new));
            shown(text, &spans)
        };
        assert_eq!(after(0, 0, 3, "é one two six"), ["one", "two", "six"]);
        assert_eq!(after(4, 8, 4, "one six"), ["one", "six"]);
        assert_eq!(after(5, 5, 6, "one txwo six"), ["one", "txwo", "six"]);
        assert_eq!(after(1, 6, 3, "oéo six"), ["o", "o", "six"]);
        assert!(after(0, 11, 2, "é").is_empty());
    }
}
