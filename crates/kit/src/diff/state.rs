// Moved from gpui-component 0.9.0, `diff/state.rs` (Apache-2.0, see `LICENSE-gpui-component.txt`).
//! What a diff shows, where it is scrolled and which lines are selected.

use std::{cell::RefCell, ops::Range, rc::Rc, sync::Arc};

use gpui_kit::{
    App, AppContext, Context, EventEmitter, FocusHandle, Focusable, ListAlignment, ListOffset,
    ListState, Pixels, ScrollHandle, SharedString, Subscription, Task, TextRun, Window, WindowId,
    base::{TextSelection, TextSelectionEvent, TextSelectionHandle},
    font, px,
};

use super::{
    File, Line, Mode, Side,
    marks::Marks,
    rows::{Row, places, rows},
    selection::{Runs, follow, selected_bytes},
};
use crate::highlight::Language;
use crate::tokens::{height, text};

type Look = (SharedString, Pixels, Pixels);

/// Keep one for as long as the diff is on screen.
pub struct State {
    pub(super) file: File,
    pub(super) mode: Mode,
    pub(super) rows: Rc<Vec<Row>>,
    /// None until they are ready, when the lines get their colors.
    pub(super) marks: Option<Arc<Marks>>,
    pub(super) list: ListState,
    /// How far a unified diff is scrolled along its lines.
    pub(super) along: ScrollHandle,
    pub(super) text: TextSelectionHandle,
    pub(super) runs: Rc<RefCell<Runs>>,
    /// The width of the longest line drawn or expected.
    pub(super) widest: Pixels,
    places: [Vec<usize>; 2],
    focus: FocusHandle,
    /// Where a selection of lines began and where it is now.
    lines: Option<(Line, Line)>,
    is_dragging: bool,
    /// The font and the sizes the rows were measured with.
    look: Option<Look>,
    /// The width of the list when its rows last got their expected height.
    expected_at: Option<Pixels>,
    notes: Vec<Line>,
    window: Option<WindowId>,
    _marking: Task<()>,
    _selection: Subscription,
}

/// The number of a line was pressed, and only that line is selected.
pub struct Pressed(pub Line);

impl EventEmitter<Pressed> for State {}

impl Focusable for State {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl State {
    pub fn new(mode: Mode, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let text = TextSelectionHandle::new("", cx);
        let runs = Rc::default();
        follow(&text, &runs, &focus, cx);
        let state = cx.weak_entity();
        let selection = text.subscribe(
            move |event, cx| {
                let selects_text = matches!(event, TextSelectionEvent::SelectionChanged(Some(_)));
                let cleared = matches!(event, TextSelectionEvent::Cleared);
                let _ = state.update(cx, |state, cx| {
                    if (selects_text || cleared) && !state.text.has_local_selection(cx) {
                        state.lines = None;
                    }
                    cx.notify();
                });
            },
            cx,
        );
        Self {
            file: File::unchanged("", Language::plain()),
            mode,
            rows: Rc::default(),
            marks: None,
            list: ListState::new(0, ListAlignment::Top, px(0.)),
            along: ScrollHandle::new(),
            text,
            runs,
            widest: px(0.),
            places: Default::default(),
            focus,
            lines: None,
            is_dragging: false,
            look: None,
            expected_at: None,
            notes: Vec::new(),
            window: None,
            _marking: Task::ready(()),
            _selection: selection,
        }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// `Side::Old` when the diff has no new-side lines, otherwise `Side::New`.
    pub fn default_side(&self) -> Side {
        match self.file.side(Side::New).lines.is_empty() {
            true => Side::Old,
            false => Side::New,
        }
    }

    /// Whether `line` appears on its side of the diff.
    pub fn has_line(&self, line: Line) -> bool {
        self.file
            .side(line.side)
            .lines
            .binary_search_by_key(&line.number, |l| l.number)
            .is_ok()
    }

    /// Shows another file from its top. Its colors come a little later.
    pub fn set_file(&mut self, file: File, cx: &mut Context<Self>) {
        self.clear_selection(cx);
        self.file = file.clone();
        self.look = None;
        self.marks = None;
        let marks = cx.background_spawn(async move { Marks::of(&file) });
        self._marking = cx.spawn(async move |state, cx| {
            let marks = marks.await;
            let _ = state.update(cx, |state, cx| {
                state.marks = Some(Arc::new(marks));
                cx.notify();
            });
        });
        self.set_rows(cx);
    }

    /// Keeps the line at the top where it is.
    pub fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.mode == mode {
            return;
        }
        let top = self.top();
        self.clear_selection(cx);
        self.mode = mode;
        self.set_rows(cx);
        if let Some(line) = top {
            self.scroll_to(line, cx);
        }
    }

    fn set_rows(&mut self, cx: &mut Context<Self>) {
        self.rows = Rc::new(rows(&self.file, self.mode));
        self.places = places(&self.file, &self.rows);
        self.list.reset(self.rows.len());
        self.along.set_offset(Default::default());
        self.expect_height();
        cx.notify();
    }

    /// Puts a line at the top, or the next one the patch has.
    pub fn scroll_to(&mut self, line: Line, cx: &mut Context<Self>) {
        if let Some(ix) = self.file.index(line) {
            self.list.scroll_to(ListOffset {
                item_ix: self.places[line.side as usize][ix],
                offset_in_item: px(0.),
            });
            cx.notify();
        }
    }

    /// The first and the last of the selected lines, from the top.
    pub fn selected_lines(&self) -> Option<(Line, Line)> {
        let (from, to) = self.lines?;
        Some(match self.row(from) <= self.row(to) {
            true => (from, to),
            false => (to, from),
        })
    }

    pub fn clear_selection(&mut self, cx: &mut Context<Self>) {
        let entity = Some(self.text.entity_id());
        let selection = self.text.snapshot(cx);
        if let Some(window) = self.window
            && selection.is_some_and(|selection| selection.anchor().entity_id() == entity)
        {
            TextSelection::clear_for_window(window, cx);
        }
        self.text.set_local_selection(false, cx);
        self.lines = None;
        self.is_dragging = false;
        cx.notify();
    }

    /// The selected lines or the selected text, as it is in the file.
    pub fn selected_text(&self, cx: &App) -> String {
        let Some((side, rows)) = self.selected_rows() else {
            let selected = selected_bytes(&self.text, cx);
            let text = selected.and_then(|(side, bytes)| self.file.side(side).source.get(bytes));
            return text.unwrap_or_default().to_owned();
        };
        let mut text = String::new();
        for (side, ix) in self.rows[rows].iter().filter_map(|row| self.on(row, side)) {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            let line = self.file.line(side, ix);
            text += &self.file.side(side).source[line.bytes.start..line.end];
        }
        text
    }

    /// The line of a row that a selection on `side` takes: in one column whichever is there.
    fn on(&self, row: &Row, side: Side) -> Option<(Side, usize)> {
        let Row::Code(pair, _) = row else { return None };
        let line = |side| pair.on(side).map(|ix| (side, ix));
        match self.mode {
            Mode::Split => line(side),
            Mode::Unified => line(side).or(line(side.other())),
        }
    }

    pub(super) fn selected_rows(&self) -> Option<(Side, Range<usize>)> {
        let (from, to) = self.selected_lines()?;
        Some((from.side, self.row(from)..self.row(to) + 1))
    }

    fn row(&self, line: Line) -> usize {
        let ix = self.file.index(line);
        ix.map_or(0, |ix| self.places[line.side as usize][ix])
    }

    /// The first line at `row` or under it.
    /// The line at the top.
    pub fn top(&self) -> Option<Line> {
        self.line_from(self.list.logical_scroll_top().item_ix)
    }

    fn line_from(&self, row: usize) -> Option<Line> {
        let mut rows = self.rows.get(row..)?.iter();
        rows.find_map(|row| self.on(row, Side::New).or(self.on(row, Side::Old)))
            .map(|(side, ix)| self.file.at(side, ix))
    }

    /// Selects from `line`, or up to it from where the last selection began.
    pub(super) fn start_lines(
        &mut self,
        line: Line,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let from = self.lines.map(|(from, _)| from);
        let from = from.filter(|from| extend && self.reaches(*from, line));
        self.select_lines(from.unwrap_or(line), line, window, cx);
        self.is_dragging = true;
        if from.is_none() {
            cx.emit(Pressed(line));
        }
    }

    pub(super) fn drag_lines(&mut self, line: Line, cx: &mut Context<Self>) {
        if let Some((from, to)) = self.lines
            && self.is_dragging
            && to != line
            && self.reaches(from, line)
        {
            self.lines = Some((from, line));
            cx.notify();
        }
    }

    pub(super) fn end_lines(&mut self) {
        self.is_dragging = false;
    }

    fn reaches(&self, from: Line, to: Line) -> bool {
        from.side == to.side || self.mode == Mode::Unified
    }

    fn select_lines(&mut self, from: Line, to: Line, window: &mut Window, cx: &mut Context<Self>) {
        TextSelection::clear(window, cx);
        window.focus(&self.focus, cx);
        self.lines = Some((from, to));
        self.text.set_local_selection(true, cx);
        cx.notify();
    }

    /// The side the keyboard selects on.
    fn side(&self, cx: &App) -> Side {
        let lines = self.lines.map(|(_, to)| to.side);
        let side = lines.or_else(|| selected_bytes(&self.text, cx).map(|(side, _)| side));
        side.unwrap_or_else(|| self.default_side())
    }

    /// Moves the end of the selection to the next line up or down.
    pub(super) fn extend_lines(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.side(cx);
        let rows = match (self.lines, down) {
            (Some((_, to)), true) => self.row(to) + 1..self.rows.len(),
            (Some((_, to)), false) => 0..self.row(to),
            (None, _) => self.list.logical_scroll_top().item_ix..self.rows.len(),
        };
        let mut rows = rows.filter_map(|ix| Some((ix, self.on(&self.rows[ix], side)?)));
        let next = match self.lines.is_some() && !down {
            true => rows.next_back(),
            false => rows.next(),
        };
        if let Some((row, (side, ix))) = next {
            let to = self.file.at(side, ix);
            let from = self.lines.map_or(to, |(from, _)| from);
            self.select_lines(from, to, window, cx);
            self.list.scroll_to_reveal_item(row);
        }
    }

    pub(super) fn select_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.side(cx);
        let mut lines = self.rows.iter().filter_map(|row| self.on(row, side));
        if let Some(first) = lines.next() {
            let last = lines.next_back().unwrap_or(first);
            let [first, last] = [first, last].map(|(side, ix)| self.file.at(side, ix));
            self.select_lines(first, last, window, cx);
        }
    }

    /// Before the rows are drawn: measures again what the frame's look changed.
    pub(super) fn prepare(&mut self, font: SharedString, notes: Vec<Line>, window: &mut Window) {
        self.window = Some(window.window_handle().window_id());
        let look = (font, text::code(), height::line());
        if self.look.as_ref() != Some(&look) {
            self.list.remeasure();
            self.expect_height();
            self.widest = widest(&self.file, &look, window);
            self.look = Some(look);
        }
        if self.notes != notes {
            for line in self.notes.iter().chain(&notes) {
                let row = self.row(*line);
                self.list
                    .remeasure_items(row..(row + 1).min(self.rows.len()));
            }
            self.notes = notes;
        }
    }

    /// After the rows are drawn. A list of a new width forgets the height we expect of its rows, and
    /// without it the file is only as long as what was drawn.
    pub(super) fn settle(&mut self, cx: &mut Context<Self>) {
        let width = self.list.viewport_bounds().size.width;
        let drawn = match self.mode {
            Mode::Split => px(0.),
            Mode::Unified => self.runs.borrow().width(),
        };
        if self.expected_at != Some(width) || drawn > self.widest {
            self.expected_at = Some(width);
            self.widest = self.widest.max(drawn);
            self.expect_height();
            cx.notify();
        }
    }

    pub(super) fn page(&self) -> Pixels {
        self.list.viewport_bounds().size.height * 0.9
    }

    pub(super) fn scroll_along(&self, by: Pixels) {
        let mut offset = self.along.offset();
        offset.x += by;
        self.along.set_offset(offset);
    }

    fn expect_height(&self) {
        let _ = self.list.clone().with_uniform_item_height(height::line());
    }
}

fn widest(file: &File, (family, size, _): &Look, window: &Window) -> Pixels {
    let run = TextRun {
        len: file.0.widest.len(),
        font: font(family.clone()),
        color: Default::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let text = file.0.widest.clone();
    let shaped = window.text_system().shape_line(text, *size, &[run], None);
    shaped.width
}
