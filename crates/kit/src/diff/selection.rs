// Moved from gpui-component 0.9.0, `diff/selection.rs` (Apache-2.0, see `LICENSE-gpui-component.txt`).
//! Selecting text with the pointer, through gpui-base's selection of a whole window. A place in the
//! text is a side and a byte of its source, so a selection outlives the rows it was made on.

use std::{
    cell::{Cell, RefCell},
    ops::Range,
    rc::Rc,
};

use gpui_kit::{
    AnyElement, App, Bounds, Context, Element, ElementId, FocusHandle, GlobalElementId,
    HighlightStyle, Hitbox, HitboxBehavior, Hsla, InspectorElementId, IntoElement, LayoutId,
    ListState, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ScrollHandle, StyledText, TextLayout, Window,
    base::{
        ScrollbarHandle, TextSelectionContentKey, TextSelectionHandle, TextSelectionRegistration,
        TextSelectionRun,
    },
    px,
};

use super::{File, Side, State, file::SourceLine};
use crate::highlight::{Styles, flatten};

const NEW_SIDE: u64 = 1 << 63;

fn key(side: Side, byte: usize) -> u64 {
    match side {
        Side::Old => byte as u64,
        Side::New => byte as u64 | NEW_SIDE,
    }
}

fn place(key: u64) -> (Side, usize) {
    let side = if key & NEW_SIDE == 0 {
        Side::Old
    } else {
        Side::New
    };
    (side, (key & !NEW_SIDE) as usize)
}

/// The text of one line where it was drawn.
struct Run {
    file: File,
    side: Side,
    ix: usize,
    layout: TextLayout,
    bounds: Bounds<Pixels>,
}

impl Run {
    fn line(&self) -> &SourceLine {
        self.file.line(self.side, self.ix)
    }

    fn key(&self, shown: usize) -> u64 {
        let line = self.line();
        let at = match line.drawn().1 {
            Some(cut) if shown > cut => line.shown.len(),
            _ => shown,
        };
        key(self.side, line.bytes.start + line.byte(at))
    }

    fn index(&self, point: Point<Pixels>) -> usize {
        self.layout
            .index_for_position(point)
            .unwrap_or_else(|ix| ix)
    }
}

/// What the last frame drew.
#[derive(Default)]
pub(super) struct Runs {
    bounds: Bounds<Pixels>,
    scroll: Point<Pixels>,
    clicks: Cell<Option<Clicks>>,
    runs: Vec<Run>,
}

/// A press that selects a word or a line, of which gpui-base asks for both ends in turn.
#[derive(Clone, Copy)]
struct Clicks {
    count: usize,
    at: Point<Pixels>,
    has_start: bool,
}

impl Runs {
    pub fn width(&self) -> Pixels {
        let widths = self.runs.iter().map(|run| run.bounds.size.width);
        widths.fold(px(0.), Pixels::max)
    }

    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.runs.len()
    }

    fn key_at(&self, point: Point<Pixels>, side: Option<Side>) -> Option<u64> {
        let Some(clicks) = self.clicks.get() else {
            let point = point + self.bounds.origin + self.scroll;
            let run = self.nearest(point, side)?;
            return Some(run.key(run.index(point)));
        };
        let run = self.nearest(clicks.at, None)?;
        let line = run.line();
        let range = match clicks.count {
            2 => word(line.drawn().0, run.index(clicks.at))?,
            _ => 0..line.shown.len(),
        };
        let next = Clicks {
            has_start: true,
            ..clicks
        };
        self.clicks.set((!clicks.has_start).then_some(next));
        Some(run.key(if clicks.has_start {
            range.end
        } else {
            range.start
        }))
    }

    /// The run of the line at `point`, or the closest one, of `side` or of the side it is on.
    fn nearest(&self, point: Point<Pixels>, side: Option<Side>) -> Option<&Run> {
        let away = |run: &&Run| {
            let Bounds { origin, size } = run.bounds;
            let past = |at: Pixels, start: Pixels, long: Pixels| {
                f32::from((start - at).max(at - start - long).max(px(0.)))
            };
            let x = past(point.x, origin.x, size.width);
            // A line's bottom is the next one's top, which belongs to the next one.
            let is_out = point.y < origin.y || point.y >= origin.y + size.height;
            (is_out, past(point.y, origin.y, size.height), x)
        };
        let closest = |a: &&Run, b: &&Run| {
            let ((a_out, a_y, a_x), (b_out, b_y, b_x)) = (away(a), away(b));
            let order = a_out.cmp(&b_out).then(a_y.total_cmp(&b_y));
            order.then(a_x.total_cmp(&b_x))
        };
        let side = side.or_else(|| self.runs.iter().min_by(closest).map(|run| run.side))?;
        let runs = self.runs.iter().filter(|run| run.side == side);
        runs.min_by(closest)
    }
}

/// The word around `at`, as gpui-base picks it in other texts.
pub(super) fn word(text: &str, at: usize) -> Option<Range<usize>> {
    let at = text.floor_char_boundary(at);
    let kind = |c: char| match c {
        '_' | '0'..='9' | 'a'..='z' | 'A'..='Z' => 1,
        '\u{c0}'..='\u{24f}' | '\u{300}'..='\u{36f}' | '\u{400}'..='\u{4ff}' => 1,
        '\u{1e00}'..='\u{1eff}' => 1,
        '\n' | '\r' => 0,
        c if c.is_whitespace() => 2,
        _ => 0,
    };
    let here = text[at..].chars().next()?;
    let joins = |c: &char| kind(here) != 0 && kind(*c) == kind(here);
    let before = text[..at].chars().rev().take_while(joins);
    let start = at - before.map(char::len_utf8).sum::<usize>();
    let after = at + here.len_utf8();
    let rest = text[after..].chars().take_while(joins);
    Some(start..after + rest.map(char::len_utf8).sum::<usize>())
}

/// Ties a state's selection to what it drew.
pub(super) fn follow(
    text: &TextSelectionHandle,
    runs: &Rc<RefCell<Runs>>,
    focus: &FocusHandle,
    cx: &mut Context<State>,
) {
    let (state, handle, runs) = (cx.weak_entity(), text.clone(), runs.clone());
    text.resolve_content_key_with(
        move |point, cx| {
            let entity = Some(handle.entity_id());
            let selection = handle.snapshot(cx);
            let selection = selection.filter(|s| s.anchor().entity_id() == entity);
            let anchor = selection.and_then(|s| s.anchor().content_key());
            let side = anchor.map(|key| place(key.value()).0);
            let key = runs.borrow().key_at(point, side);
            key.map(TextSelectionContentKey::new).or_else(|| {
                let selection = selection.filter(|s| s.cursor().entity_id() == entity);
                selection.and_then(|s| s.cursor().content_key())
            })
        },
        cx,
    );
    text.copy_with(
        move |cx| {
            let state = state.upgrade();
            state.map_or_else(String::new, |state| state.read(cx).selected_text(cx))
        },
        cx,
    );
    let focus = focus.clone();
    text.focus_with(move |window, cx| window.focus(&focus, cx), cx);
}

/// The selected text as bytes of a side's source.
pub(super) fn selected_bytes(text: &TextSelectionHandle, cx: &App) -> Option<(Side, Range<usize>)> {
    let selection = text.snapshot(cx)?;
    let entity = Some(text.entity_id());
    if selection.anchor().entity_id() != entity || selection.cursor().entity_id() != entity {
        return None;
    }
    let (side, from) = place(selection.anchor().content_key()?.value());
    let (other, to) = place(selection.cursor().content_key()?.value());
    (side == other && from != to).then_some((side, from.min(to)..from.max(to)))
}

/// The text of a line, which can be selected.
pub(super) struct LineText {
    pub file: File,
    pub side: Side,
    pub ix: usize,
    pub styles: Styles,
    pub selected: Hsla,
    pub text: TextSelectionHandle,
    pub runs: Rc<RefCell<Runs>>,
}

impl LineText {
    fn styled(&self, cx: &App) -> StyledText {
        let line = self.file.line(self.side, self.ix);
        let (shown, cut) = line.drawn();
        let mut styles = self.styles.clone();
        if let Some((side, bytes)) = selected_bytes(&self.text, cx)
            && side == self.side
        {
            let start = bytes.start.max(line.bytes.start);
            let end = bytes.end.min(line.bytes.end);
            if start < end {
                let style = HighlightStyle {
                    background_color: Some(self.selected),
                    ..Default::default()
                };
                let range = line.shown(start - line.bytes.start..end - line.bytes.start);
                styles.push((range, style));
            }
        }
        if let Some(cut) = cut {
            let mut tail: Option<HighlightStyle> = None;
            styles.retain_mut(|(run, style)| {
                if run.start >= cut {
                    tail = Some(match tail {
                        Some(was) => was.highlight(*style),
                        None => *style,
                    });
                    return false;
                }
                if run.end > cut {
                    run.end = shown.len();
                }
                true
            });
            if let Some(style) = tail {
                styles.push((cut..shown.len(), style));
            }
        }
        StyledText::new(shown.clone()).with_highlights(flatten(0..shown.len(), styles))
    }
}

impl IntoElement for LineText {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for LineText {
    type RequestLayoutState = StyledText;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, StyledText) {
        let mut text = self.styled(cx);
        let (layout, ()) = text.request_layout(id, inspector, window, cx);
        (layout, text)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        text: &mut StyledText,
        window: &mut Window,
        cx: &mut App,
    ) {
        text.prepaint(id, inspector, bounds, &mut (), window, cx);
        self.runs.borrow_mut().runs.push(Run {
            file: self.file.clone(),
            side: self.side,
            ix: self.ix,
            layout: text.layout().clone(),
            bounds,
        });
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        text: &mut StyledText,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        text.paint(id, inspector, bounds, &mut (), &mut (), window, cx);
    }
}

/// Takes the pointer over the rows for selecting.
pub(super) struct Selectable {
    pub child: AnyElement,
    pub list: ListState,
    pub along: ScrollHandle,
    pub text: TextSelectionHandle,
    pub runs: Rc<RefCell<Runs>>,
}

impl IntoElement for Selectable {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Selectable {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some("text".into())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        self.runs.borrow_mut().runs.clear();
        // Before the child's, so numbers and buttons in the rows lie over it.
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        self.child.prepaint(window, cx);
        let mut scroll = ScrollbarHandle::offset(&self.list);
        scroll.x = self.along.offset().x;
        let texts = {
            let mut runs = self.runs.borrow_mut();
            (runs.bounds, runs.scroll) = (bounds, scroll);
            runs.runs.iter().map(|run| run.bounds).collect()
        };
        let registration = TextSelectionRegistration::new(hitbox.clone(), bounds)
            .with_scroll_offset(scroll)
            .with_text_bounds(texts)
            .with_rendered_element(&self.text, window, cx);
        self.text.register(registration, window, cx);
        hitbox
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        _: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        let runs = self.runs.borrow();
        let runs = runs.runs.iter().map(|run| {
            let text = run.line().drawn().0.clone();
            TextSelectionRun::new(text, run.layout.clone(), run.bounds)
                .with_document_order(run.key(0))
        });
        let runs: Vec<_> = runs.collect();
        self.text.update_runs(&runs, cx);
        self.watch_clicks(window);
        self.child.paint(window, cx);
    }
}

impl Selectable {
    fn watch_clicks(&self, window: &mut Window) {
        let runs = self.runs.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, _, _| {
            if phase.capture() && event.button == MouseButton::Left {
                let clicks = Clicks {
                    count: event.click_count,
                    at: event.position,
                    has_start: false,
                };
                runs.borrow()
                    .clicks
                    .set((clicks.count >= 2).then_some(clicks));
            }
        });
        let runs = self.runs.clone();
        window.on_mouse_event(move |_: &MouseMoveEvent, _, _, _| runs.borrow().clicks.set(None));
        let runs = self.runs.clone();
        window.on_mouse_event(move |_: &MouseUpEvent, _, _, _| runs.borrow().clicks.set(None));
    }
}
