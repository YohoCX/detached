//! The rows of the log.

use std::ops::Range;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement, Pixels, Role,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kit::Tone;
use kit::basis::{row, small, target, tiny};
use kit::controls::{tag, tip};
use kit::theme::colors;
use kit::tokens::{height, radius, space, width};

use super::Log;
use crate::history::graph;
use crate::history::{Chip, Pick, chip};
use crate::util::{ago, now, when};

/// The most lanes drawn; the rest are cut.
const LANES: usize = 24;

/// What the rows of one frame share.
struct Shape {
    graph: Option<Pixels>,
    author: bool,
    focused: bool,
    now: i64,
}

impl Log {
    pub(super) fn rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<impl IntoElement + use<>> {
        let graph = self.graph.then(|| graph::width(self.lanes.min(LANES)));
        let shape = Shape {
            graph,
            author: self.width - graph.unwrap_or_default() > width::letters(65),
            focused: self.focus.is_focused(window),
            now: now(),
        };
        let scope = self.scope.clone();
        self.jira.sync(&scope, cx);
        range
            .map(|ix| {
                let subject = self.rows[ix].subject.clone();
                let issue = self.jira.key_for(&scope, [subject.as_str()], cx);
                let issue = issue.map(|(key, chip)| {
                    let id = ("log.jira", ix);
                    crate::jira::issue_chip(id, &key, &chip, scope.clone(), window, cx)
                        .into_any_element()
                });
                self.row(ix, &shape, issue, cx)
            })
            .collect()
    }

    fn row(
        &self,
        ix: usize,
        shape: &Shape,
        issue: Option<AnyElement>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let c = colors(cx);
        let commit = &self.rows[ix];
        let picked = self.sel.contains(&commit.sha);
        let at = when(commit.time);
        // A click can land before the next paint, after a reload moved the rows.
        let (sha, of_menu) = (commit.sha.clone(), commit.sha.clone());
        let words = row()
            .flex_1()
            .overflow_hidden()
            .children(refs(&commit.refs))
            .children(issue)
            .child(
                div()
                    .id("subject")
                    .test_support()
                    .min_w_0()
                    .child(small(commit.subject.clone())),
            );
        row()
            .id(("log.row", ix))
            .test_support()
            .role(Role::ListBoxOption)
            .aria_label(commit.subject.clone())
            .aria_selected(picked)
            .relative()
            .w_full()
            .h(height::row())
            .gap(space::MD)
            .px(space::SM)
            .rounded(radius::ROW)
            .cursor_pointer()
            .when(picked, |d| d.bg(if shape.focused { c.sel } else { c.hov }))
            .when(!picked, |d| d.hover(move |s| s.bg(c.hov)))
            .child(target(None, Some(commit.subject.clone().into())))
            .children(shape.graph.map(|wide| {
                div()
                    .id("graph")
                    .test_support()
                    .flex_none()
                    .w(wide)
                    .h_full()
                    .overflow_hidden()
                    .child(graph::paint(commit))
            }))
            .child(words)
            .children(shape.author.then(|| {
                div()
                    .id("author")
                    .test_support()
                    .flex_none()
                    .w(width::letters(14))
                    .child(small(commit.author.clone()).dim())
            }))
            .child(
                div()
                    .id("date")
                    .test_support()
                    .aria_label(at.clone())
                    .flex_none()
                    .tooltip(tip(at))
                    .child(tiny(ago(commit.time, shape.now)).faint()),
            )
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                this.focus.focus(window, cx);
                let keys = e.modifiers();
                let how = match (keys.shift, keys.secondary(cx)) {
                    (true, _) => Pick::Range,
                    (_, true) => Pick::Toggle,
                    _ => Pick::One,
                };
                if let Some(ix) = this.index(&sha) {
                    this.choose(ix, how, false, cx);
                }
            }))
            .on_aux_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                if e.is_secondary() {
                    this.menu(&of_menu, e.position(), window, cx)
                }
            }))
    }
}

/// The branches and tags at a commit: two of them, and how many more there are.
fn refs(all: &[String]) -> Option<impl IntoElement + use<>> {
    let mark = |id: SharedString, full: &str, word: SharedString, tone| {
        div()
            .id(id)
            .test_support()
            .aria_label(full.to_owned())
            .min_w_0()
            .child(tag(word).tone(tone))
    };
    let shown = all.iter().take(2).enumerate().map(|(ix, full)| {
        let (kind, word) = chip(full);
        let tone = match kind {
            Chip::Head => Tone::Runs,
            Chip::Branch => Tone::Dim,
            Chip::Tag => Tone::Good,
        };
        let id = SharedString::from(format!("chip.{ix}"));
        mark(id, full, word.to_owned().into(), tone)
    });
    let more = (all.len() > 2).then(|| {
        let rest = all[2..].join("\n");
        let word = format!("+{}", all.len() - 2);
        mark("chip.more".into(), &rest, word.into(), Tone::Faint)
            .flex_none()
            .tooltip(tip(rest.clone()))
    });
    let mut place = row()
        .id("chips")
        .test_support()
        .gap(space::XS)
        .overflow_hidden()
        .children(shown)
        .children(more);
    // They give way to the subject three times as fast.
    place.style().flex_shrink = Some(3.);
    (!all.is_empty()).then_some(place)
}
