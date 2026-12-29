//! One file between two sides, in a tab, in Quick look or in a merge request, with its keys.

use std::rc::Rc;

use detached_core::git::patch::FilePatch;
use detached_core::types::{Content, FileDiff};
use gpui_kit::base::{ElementExt, TestSupportExt};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, EntityId, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder,
};
use kernel::calls::Scope;
use kernel::ui_state;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, small};
use kit::controls::{dot, icon_button, segmented, tip};
use kit::diff::{Line, Pressed, State, diff};
use kit::patterns::empty;
use kit::tokens::{space, width};

use super::api::{Annotation, DiffDoc, DiffOptions, OnAdd, OnClose, Side};
use super::code::Code;
use super::goto::{Goto, GotoLine};
use super::lines::{other_line, starts};
use super::patch::{Landed, Patch, Shown};
use super::pictures::Pictures;
use super::{head, viewer};
use crate::actions::{self, Registration};
use crate::keymap;

/// Two columns, and the same where there is little room for them.
const SPLIT: &str = "viewer.sideBySide";
const SPLIT_NARROW: &str = "viewer.sideBySideNarrow";

pub struct DiffView {
    doc: DiffDoc,
    scope: Scope,
    patch: Entity<Patch>,
    /// Which column mode the place asks for; None follows the choice in the head.
    split: Option<bool>,
    narrow: bool,
    in_tab: bool,
    annotations: Vec<Annotation>,
    on_add: Option<OnAdd>,
    on_close: Option<OnClose>,
    commentable: Option<Rc<dyn Fn(Line) -> bool>>,
    /// The text with its conflict markers, in an editor made once the window is known.
    code: Option<Entity<Code>>,
    pictures: Option<Pictures>,
    /// Whether the editor still has to take the conflict that landed.
    conflict: bool,
    goto: Option<(Entity<GotoLine>, Subscription)>,
    /// The line F7 steps from when none is selected.
    at: Option<Line>,
    /// The next text that lands puts the cursor on its first change.
    reveal: bool,
    /// The dock viewer that requested keyboard focus when this diff is ready.
    pub(super) focus_viewer: Option<(EntityId, crate::window::Since)>,
    hovered: Option<Line>,
    /// Made on the first render, since `on_add` needs the window.
    _numbers: Option<Subscription>,
    _actions: Vec<Registration>,
    _patch: [Subscription; 2],
}

impl DiffView {
    pub fn new(doc: DiffDoc, options: DiffOptions, cx: &mut Context<Self>) -> Self {
        Self::in_scope(Workspace::get(cx).scope().clone(), doc, options, cx)
    }

    pub(crate) fn in_scope(
        scope: Scope,
        doc: DiffDoc,
        options: DiffOptions,
        cx: &mut Context<Self>,
    ) -> Self {
        let patch = cx.new(|cx| Patch::new(scope.clone(), cx));
        let this = cx.weak_entity();
        let step = move |forward| {
            let this = this.clone();
            move |_: &mut Window, cx: &mut App| {
                this.update(cx, |v, cx| v.step(forward, cx)).ok();
            }
        };
        let this = cx.weak_entity();
        let goto = move |window: &mut Window, cx: &mut App| {
            this.update(cx, |v, cx| v.open_goto(window, cx)).ok();
        };
        let step_ok = cx.weak_entity();
        let can_step = move |cx: &App| step_ok.upgrade().is_some_and(|v| v.read(cx).can_step(cx));
        let goto_ok = cx.weak_entity();
        let can_goto = move |cx: &App| goto_ok.upgrade().is_some_and(|v| v.read(cx).can_goto(cx));
        let actions = vec![
            actions::register_when(cx, "diff.next", can_step.clone(), step(true)),
            actions::register_when(cx, "diff.prev", can_step, step(false)),
            actions::register_when(cx, "editor.gotoLine", can_goto, goto),
        ];
        let mut view = DiffView {
            _patch: [
                cx.observe(&patch, |_, _, cx| cx.notify()),
                cx.subscribe(&patch, |this, _, _: &Landed, cx| this.landed(cx)),
            ],
            doc: doc.clone(),
            scope,
            patch,
            split: options.side_by_side,
            narrow: false,
            in_tab: options.in_tab,
            annotations: options.annotations,
            on_add: options.on_add,
            on_close: options.on_close,
            commentable: options.commentable,
            code: None,
            pictures: None,
            conflict: false,
            goto: None,
            at: None,
            reveal: true,
            focus_viewer: None,
            hovered: None,
            _numbers: None,
            _actions: actions,
        };
        view.show(doc, cx);
        view
    }

    pub fn raise(&self, cx: &App) {
        actions::raise(&self._actions, cx);
    }

    /// Replaces the views under lines without reading the diff again.
    pub fn set_annotations(&mut self, annotations: Vec<Annotation>, cx: &mut Context<Self>) {
        self.annotations = annotations;
        cx.notify();
    }

    /// Shows `doc` with the cursor on its first change.
    pub(crate) fn show(&mut self, doc: DiffDoc, cx: &mut Context<Self>) {
        self.reveal = true;
        if doc != self.doc {
            self.focus_viewer = None;
            (self.hovered, self.at) = (None, None);
            self.doc = doc.clone();
        }
        let fresh = self.patch.read(cx).doc.as_ref() != Some(&doc);
        self.patch
            .update(cx, |patch, cx| patch.show(Some(doc), None, cx));
        if !fresh && self.patch.read(cx).of.is_some() {
            self.reveal = false;
            self.start(cx);
        }
    }

    fn landed(&mut self, cx: &mut Context<Self>) {
        self.conflict = self.conflicted(cx).is_some();
        let of = self.patch.read(cx).of.clone();
        self.pictures = of.and_then(|patch| Pictures::of(&self.scope, &self.doc, &patch, cx));
        if !self.is_diff(cx) {
            if !self.conflict {
                self.goto = None;
            }
            return cx.notify();
        }
        let first = std::mem::take(&mut self.reveal);
        match first || self.at.is_none() {
            true => self.start(cx),
            false => cx.notify(),
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if let Some(line) = self.patch.read(cx).first_change() {
            self.move_to(line, cx);
        }
    }

    fn is_diff(&self, cx: &App) -> bool {
        matches!(self.patch.read(cx).shown, Shown::Diff)
    }

    fn can_step(&self, cx: &App) -> bool {
        self.is_diff(cx) && !self.patch.read(cx).changes.is_empty()
    }

    fn can_goto(&self, cx: &App) -> bool {
        self.is_diff(cx) || self.conflicted(cx).is_some()
    }

    /// The working text with its conflict markers.
    fn conflicted<'a>(&self, cx: &'a App) -> Option<(&'a String, bool)> {
        match self.patch.read(cx).of.as_ref()? {
            FilePatch::Sides(FileDiff {
                right: Content::Conflicted { text, deleted },
                ..
            }) => Some((text, *deleted)),
            _ => None,
        }
    }

    /// The selected line, else the present change's.
    fn cursor(&self, cx: &App) -> Option<Line> {
        let selected = self.lines(cx).read(cx).selected_lines();
        selected.map(|(from, _)| from).or(self.at)
    }

    fn lines<'a>(&self, cx: &'a App) -> &'a Entity<State> {
        &self.patch.read(cx).state
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        if !self.is_diff(cx) {
            return;
        }
        if let Some(line) = self.patch.read(cx).change_from(self.cursor(cx), forward) {
            self.move_to(line, cx);
        }
    }

    fn move_to(&mut self, line: Line, cx: &mut Context<Self>) {
        self.at = Some(line);
        self.patch.update(cx, |patch, cx| {
            patch
                .state
                .update(cx, |state, cx| state.clear_selection(cx));
            patch.scroll_to(line, cx);
        });
        cx.notify();
    }

    fn can_add(&self, line: Line) -> bool {
        self.commentable.as_ref().is_none_or(|can| can(line))
    }

    fn hover(&mut self, line: Option<Line>, cx: &mut Context<Self>) {
        let line = line.filter(|line| self.can_add(*line));
        if self.hovered != line {
            self.hovered = line;
            cx.notify();
        }
    }

    /// A press on a line's number adds there, as the "+" does.
    fn number_pressed(
        &mut self,
        _: &Entity<State>,
        Pressed(line): &Pressed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(on_add) = self.on_add.clone().filter(|_| self.can_add(*line)) {
            let other = other_line(&self.patch.read(cx).changes, *line);
            let line = *line;
            // The draft is put into this diff, which is still held here.
            window.defer(cx, move |window, cx| on_add(line, other, window, cx));
        }
    }

    /// "2 of 5" where the cursor is on a change, else how many there are.
    fn count(&self, cx: &App) -> String {
        let patch = self.patch.read(cx);
        if patch.of.is_none() {
            return "Loading…".into();
        }
        let all = starts(&patch.changes);
        let on = self.at.and_then(|at| all.iter().position(|l| *l == at));
        match (all.len(), on) {
            (0, _) => "No lines changed".into(),
            (n, Some(ix)) => format!("{} of {n}", ix + 1),
            (n, None) => kit::fmt::count(n, "change", "changes"),
        }
    }

    fn head(&self, cx: &mut Context<Self>) -> impl ParentElement + IntoElement + use<> {
        let doc = &self.doc;
        let (workspace, scope) = (Workspace::get(cx), self.scope.id());
        let place = (!viewer::is_single_repo(scope, &doc.repo, cx))
            // One outside the scope's list has its whole path for a name.
            .then(|| crate::util::base_name(workspace.name_of_in(scope, &doc.repo)).to_owned());
        let renamed = doc.orig_path.as_ref().filter(|was| **was != doc.path);
        let from = renamed.map_or(String::new(), |was| format!("From {was} · "));
        let (left, right) = (side_name(&doc.left), side_name(&doc.right));
        let sides = SharedString::from(format!("{from}{left} ↔ {right}"));
        let sides = div()
            .id("diff.pill")
            .test_support()
            .aria_label(sides.clone())
            .min_w_0()
            .max_w(width::letters(30))
            .tooltip(tip(sides.clone()))
            .child(small(sides).faint());
        let head = head::head(&doc.path, place.as_deref(), false, !self.in_tab).child(sides);
        let close = self.on_close.clone().map(|close| {
            icon_button("diff.close", Icon::Close, "Close the file")
                .on_click(move |_, window, cx| close(window, cx))
        });
        let patch = self.patch.read(cx);
        if matches!(patch.shown, Shown::Words(_)) {
            return head.child(div().flex_1()).children(close);
        }
        let steps = !patch.changes.is_empty();
        let columns = self.split.is_none() && !patch.whole;
        let count = self.count(cx);
        let step = |id: &'static str, icon, name: &'static str, forward| {
            icon_button(id, icon, name)
                .grey((!steps).then_some("There are no changes"))
                .on_click(cx.listener(move |this, _, _, cx| this.step(forward, cx)))
        };
        let this = cx.weak_entity();
        let (split, key) = (self.is_split(cx), self.split_key());
        let mode = columns.then(|| {
            segmented("diff.mode", "Columns", ["Split", "Unified"])
                .picked(usize::from(!split))
                .on_pick(move |n, _, cx| {
                    ui_state::set(key, n == 0, cx);
                    this.update(cx, |_, cx| cx.notify()).ok();
                })
        });
        head.child(
            div()
                .id("diff.count")
                .test_support()
                .aria_label(count.clone())
                .flex_none()
                .min_w(width::letters(9))
                .flex()
                .justify_end()
                .child(small(count).faint()),
        )
        .child(step("diff.prev", Icon::Up, "Previous change", false))
        .child(step("diff.next", Icon::Next, "Next change", true))
        .children(mode)
        .children(close)
    }

    fn is_split(&self, cx: &App) -> bool {
        self.split
            .unwrap_or_else(|| ui_state::get(self.split_key(), cx).unwrap_or(!self.narrow))
    }

    fn split_key(&self) -> &'static str {
        if self.narrow { SPLIT_NARROW } else { SPLIT }
    }

    fn open_goto(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_diff(cx) && self.conflicted(cx).is_none() {
            return;
        }
        let goto = cx.new(|cx| GotoLine::new(window, cx));
        let events = cx.subscribe_in(&goto, window, |this: &mut Self, _, e, window, cx| {
            this.goto = None;
            let code = this.code.clone().filter(|_| this.conflicted(cx).is_some());
            match (*e, code) {
                (Goto::To(line, col), Some(code)) => {
                    code.update(cx, |c, cx| c.reveal(line, col, true, window, cx));
                }
                (Goto::To(line, _), None) => {
                    let (target, found) = {
                        let state = this.lines(cx).read(cx);
                        let target = Line::new(state.default_side(), line as usize);
                        (target, state.has_line(target))
                    };
                    if found {
                        this.move_to(target, cx);
                    } else {
                        kernel::activity::say(
                            format!("Line {line} is not in this diff"),
                            false,
                            cx,
                        );
                    }
                    this.focus_body(window, cx);
                }
                (Goto::Back, _) => this.focus_body(window, cx),
                (Goto::Closed, _) => {}
            }
            cx.notify();
        });
        self.goto = Some((goto, events));
        cx.notify();
    }

    pub(crate) fn focus_body(&self, window: &mut Window, cx: &mut App) {
        match self.code.as_ref().filter(|_| self.conflicted(cx).is_some()) {
            Some(code) => code.update(cx, |c, cx| c.focus(window, cx)),
            None => window.focus(&self.lines(cx).focus_handle(cx), cx),
        }
    }

    fn body(&self, cx: &Context<Self>) -> AnyElement {
        if let Some(code) = self.code.as_ref().filter(|_| self.conflicted(cx).is_some()) {
            return code.clone().into_any_element();
        }
        match &self.patch.read(cx).shown {
            Shown::Reading => div()
                .id("diff.loading")
                .test_support()
                .child(empty("Reading the file…"))
                .into_any_element(),
            Shown::Words(_) if self.pictures.is_some() => {
                let pictures = self.pictures.as_ref().map(|p| p.draw(&self.scope, cx));
                div().size_full().children(pictures).into_any_element()
            }
            Shown::Words(words) => div()
                .id("diff.placeholder")
                .test_support()
                .aria_label(words.clone())
                .size_full()
                .child(empty(words.clone()))
                .into_any_element(),
            Shown::Diff => self.drawn(cx).into_any_element(),
        }
    }

    fn drawn(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let patch = self.patch.read(cx);
        let mut view = diff(self.doc.path.clone(), &patch.state);
        for Annotation { line, view: note } in &self.annotations {
            let note = note.clone();
            view = view.note(*line, move |_, _| note.clone());
        }
        let (at, hovered) = (self.at, self.hovered);
        let (on_add, changes) = (self.on_add.clone(), patch.changes.clone());
        let adds = on_add.is_some();
        let this = cx.weak_entity();
        view.marker(move |line, _, _| {
            let add = on_add.clone().filter(|_| hovered == Some(line));
            if let Some(add) = add {
                let other = other_line(&changes, line);
                let button = icon_button("diff.add", Icon::Plus, "Comment on this line")
                    .on_click(move |_, window, cx| add(line, other, window, cx));
                return Some(button.into_any_element());
            }
            let mark = div()
                .id("diff.current")
                .test_support()
                .child(dot(Tone::Ink, "Here"));
            (at == Some(line)).then(|| mark.into_any_element())
        })
        .when(adds, |view| {
            view.on_hover(move |line, _, cx| {
                this.update(cx, |this, cx| this.hover(line, cx)).ok();
            })
        })
    }

    /// What needs the window: the editor of a conflict, presses on numbers and the keyboard.
    fn prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.conflict)
            && let Some(text) = self.conflicted(cx).map(|(text, _)| text.clone())
        {
            let code = self
                .code
                .get_or_insert_with(|| cx.new(|cx| Code::new(window, cx)))
                .clone();
            let keep = !std::mem::take(&mut self.reveal);
            code.update(cx, |c, cx| {
                c.set(&self.doc.path, Some(&text), keep, window, cx);
            });
        }
        if self._numbers.is_none() {
            let state = self.lines(cx).clone();
            self._numbers = Some(cx.subscribe_in(&state, window, Self::number_pressed));
        }
        let ready = self.patch.read(cx).of.is_some();
        if (ready && (self.is_diff(cx) || self.conflicted(cx).is_some()))
            && let Some((viewer, since)) = self.focus_viewer.take()
            && since.quiet(window, cx)
            && crate::dock::can_focus_doc_view(viewer, window, cx)
        {
            self.focus_body(window, cx);
        }
        let split = self.is_split(cx);
        self.patch.update(cx, |patch, cx| patch.split(split, cx));
    }
}

impl Render for DiffView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let id = cx.entity_id();
        actions::while_drawn(&self._actions, id, window, cx);
        self.prepare(window, cx);
        let conflicted = self.conflicted(cx).map(|(_, deleted)| deleted);
        let view = cx.entity();
        div()
            .key_context(keymap::DIFF)
            .flex()
            .flex_col()
            .size_full()
            .gap(space::SM)
            .on_prepaint(move |bounds, _, cx| {
                let narrow = bounds.size.width < width::letters(90);
                if view.read(cx).narrow != narrow {
                    let view = view.clone();
                    cx.defer(move |cx| {
                        view.update(cx, |view, cx| {
                            view.narrow = narrow;
                            cx.notify();
                        });
                    });
                }
            })
            .child(self.head(cx))
            .children(conflicted.map(head::conflicts))
            .children(self.patch.read(cx).failed())
            .child(
                div()
                    .id("diff.body")
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(self.body(cx))
                    .children(self.goto.as_ref().map(|(goto, _)| goto.clone())),
            )
    }
}

fn side_name(side: &Side) -> String {
    match side {
        Side::Head => "HEAD".into(),
        Side::Index => "Staged".into(),
        Side::Worktree => "Working tree".into(),
        Side::Rev { rev }
            if rev.len() == 40 && rev.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) =>
        {
            kit::fmt::short_sha(rev, 10).into()
        }
        Side::Rev { rev } => rev.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_sides() {
        let rev = |r: &str| side_name(&Side::Rev { rev: r.into() });
        assert_eq!(side_name(&Side::Head), "HEAD");
        assert_eq!(side_name(&Side::Index), "Staged");
        assert_eq!(side_name(&Side::Worktree), "Working tree");
        assert_eq!(rev(&"ab12".repeat(10)), "ab12ab12ab");
        assert_eq!(rev(&"AB12".repeat(10)), "AB12".repeat(10));
        assert_eq!(rev("main"), "main");
    }
}
