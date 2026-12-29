//! The rows of the log.

use gpui_kit::base::{ElementExt, TestSupportExt};
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement, Pixels,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kit::Tone;
use kit::basis::{row, small, tiny};
use kit::controls::{context_menu, menu, tag, tip};
use kit::tokens::{space, width};

use super::Log;
use crate::history::{Chip, Pick, chip, graph, line};
use crate::util::{ago, now, when};

/// The most lanes drawn; the rest are cut.
const LANES: usize = 24;

impl Log {
    pub(super) fn row(
        &mut self,
        ix: usize,
        lit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        // The words of the commit keep most of the row; before the first draw it has no width.
        let most = match self.width {
            Pixels::ZERO => Pixels::MAX,
            width => width / 3.,
        };
        let has_graph = self.graph
            && (self.filters.fields[super::filters::PATH].trim().is_empty()
                || self
                    .rows
                    .iter()
                    .any(|r| !r.top.is_empty() || !r.bottom.is_empty()));
        let graph = has_graph.then(|| graph::width(self.lanes.min(LANES)).min(most));
        let room = self.width - graph.unwrap_or_default();
        let issue = self.issue(ix, window, cx);
        let commit = &self.rows[ix];
        let picked = self.sel.contains(&commit.sha);
        let focused = self.focus.is_focused(window);
        let at = when(commit.time);
        // A click can land before the next paint, after a reload moved the rows.
        let (sha, of_menu) = (commit.sha.clone(), commit.sha.clone());
        let labels = if room > width::letters(60) { 2 } else { 1 };
        let words = row()
            .flex_1()
            .overflow_hidden()
            .children(refs(&commit.refs, labels))
            .children(issue)
            .child(
                div()
                    .id("subject")
                    .test_support()
                    .min_w_0()
                    .child(small(commit.subject.clone())),
            );
        let spot = lit.then(|| self.spot.clone());
        let line = line(("log.row", ix), &commit.subject, picked, focused, cx)
            .when_some(spot, |d, spot| {
                d.on_prepaint(move |bounds, _, _| spot.set(bounds))
            })
            .gap(space::MD)
            .children(graph.map(|wide| {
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
            .children((room > width::letters(65)).then(|| {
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
                    .min_w(width::letters(4))
                    .text_right()
                    .tooltip(tip(at))
                    .child(tiny(ago(commit.time, now())).faint()),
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
            }));
        let this = cx.weak_entity();
        let make = move |cx: &mut App| {
            this.update(cx, |this, cx| this.menu(&of_menu, cx))
                .unwrap_or_else(|_| menu())
        };
        context_menu(("log.menu", ix), line, make)
    }

    fn issue(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let subject = self.rows[ix].subject.as_str();
        let (key, chip) = self.jira.key_for(&self.scope, [subject], cx)?;
        let id = ("log.jira", ix);
        let chip = crate::jira::issue_chip(id, &key, &chip, self.scope.clone(), window, cx);
        Some(chip.into_any_element())
    }
}

/// The branches and tags at a commit: `most` of them, and how many more there are.
fn refs(all: &[String], most: usize) -> Option<impl IntoElement + use<>> {
    let mark = |id: SharedString, full: &str, word: SharedString, tone| {
        div()
            .id(id)
            .test_support()
            .aria_label(full.to_owned())
            .min_w_0()
            .when(full != word.as_ref(), |d| d.tooltip(tip(full.to_owned())))
            .child(tag(word).tone(tone))
    };
    let shown = all.iter().take(most).enumerate().map(|(ix, full)| {
        let (kind, word) = chip(full);
        let tone = match kind {
            Chip::Head => Tone::Ink,
            Chip::Branch => Tone::Dim,
            Chip::Tag => Tone::Faint,
        };
        let id = SharedString::from(format!("chip.{ix}"));
        mark(id, full, word.to_owned().into(), tone)
    });
    let more = (all.len() > most).then(|| {
        let rest = all[most..].join("\n");
        let word = format!("+{}", all.len() - most);
        mark("chip.more".into(), &rest, word.into(), Tone::Faint).flex_none()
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
