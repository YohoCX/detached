//! The rows of the log.

use std::ops::Range;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    ClickEvent, Context, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use ui::key_hints::HintClick;
use ui::{self, radius, space, text, theme};

use super::Log;
use crate::history::graph::{self, LANE, ROW};
use crate::history::{Chip, Pick, chip};
use crate::util::{ago, now, when};

impl Log {
    pub(super) fn rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<impl IntoElement + use<>> {
        let t = theme(cx);
        let focused = self.focus.is_focused(window);
        let width = px(self.lanes.min(24) as f32 * LANE);
        let graph = self.graph;
        let author = self.width - if graph { width } else { px(0.) } > px(520.);
        let now = now();
        let scope = self.scope.clone();
        self.jira.sync(&scope, cx);
        let jira_hits: Vec<_> = self.rows[range.clone()]
            .iter()
            .map(|r| r.subject.clone())
            .collect::<Vec<_>>()
            .into_iter()
            .map(|subject| self.jira.key_for(&scope, [subject.as_str()], cx))
            .collect();
        let pill = |id: SharedString, label: SharedString, tip: SharedString, color: Hsla| {
            div()
                .id(id)
                .test_support()
                .aria_label(tip.clone())
                .min_w_0()
                .max_w(px(120.))
                .px(space::SM)
                .rounded(radius::KBD)
                .border_1()
                .border_color(color.opacity(0.35))
                .bg(color.opacity(0.15))
                .text_color(color)
                .text_size(text::label())
                .font_weight(FontWeight::SEMIBOLD)
                .line_height(theme::scale(px(16.)))
                .truncate()
                .tooltip(ui::tooltip::for_text(tip))
                .child(label)
        };
        let start = range.start;
        self.rows[range]
            .iter()
            .zip(start..)
            .zip(jira_hits)
            .map(|((r, i), jira_hit)| {
                let jira_chip = jira_hit.map(|(key, chip)| {
                    crate::jira::issue_chip(("log.jira", i), &key, &chip, scope.clone(), window, cx)
                });
                let chips = r.refs.iter().take(2).enumerate().map(|(j, full)| {
                    let (kind, label) = chip(full);
                    let color = match kind {
                        Chip::Head => t.accent,
                        Chip::Branch => t.success,
                        Chip::Tag => t.warning,
                    };
                    let id = format!("chip.{j}").into();
                    pill(id, label.to_string().into(), full.clone().into(), color)
                });
                let more = (r.refs.len() > 2).then(|| {
                    let (n, rest) = (r.refs.len() - 2, r.refs[2..].join("\n"));
                    pill(
                        "chip.more".into(),
                        format!("+{n}").into(),
                        rest.into(),
                        t.muted,
                    )
                    .flex_none()
                });
                let at = when(r.time);
                let on = self.sel.contains(&r.sha);
                // A click can land before the next paint, after a reload moved the rows.
                let sha = r.sha.clone();
                ui::list_row(("log.row", i), on, focused, cx)
                    .test_support()
                    .role(Role::ListBoxOption)
                    .aria_label(r.subject.clone())
                    .aria_selected(on)
                    .w_full()
                    .h(theme::scale(px(ROW)))
                    .gap(space::MD)
                    .pl(space::XS)
                    .pr(space::MD)
                    .whitespace_nowrap()
                    .when(graph, |row| {
                        row.child(
                            div()
                                .id("graph")
                                .test_support()
                                .flex_none()
                                .w(width)
                                .h_full()
                                .overflow_hidden()
                                .child(graph::paint(r)),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(space::XS)
                            .overflow_hidden()
                            .when(!r.refs.is_empty(), |d| {
                                d.child(
                                    div()
                                        .id("chips")
                                        .test_support()
                                        .flex()
                                        .min_w_0()
                                        // The chips give way to the subject three times as fast.
                                        .map(|mut d| {
                                            d.style().flex_shrink = Some(3.);
                                            d
                                        })
                                        .gap(space::XS)
                                        .overflow_hidden()
                                        .children(chips)
                                        .children(more),
                                )
                            })
                            .children(jira_chip)
                            .child(
                                div()
                                    .id("subject")
                                    .test_support()
                                    .min_w_0()
                                    .truncate()
                                    .child(r.subject.clone()),
                            ),
                    )
                    .when(author, |row| {
                        row.child(
                            div()
                                .id("author")
                                .test_support()
                                .flex_none()
                                .w(px(110.))
                                .truncate()
                                .text_color(t.muted)
                                .child(r.author.clone()),
                        )
                    })
                    .child(
                        div()
                            .id("date")
                            .test_support()
                            .aria_label(at.clone())
                            .flex_none()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .tooltip(ui::tooltip::for_text(at))
                            .child(ago(r.time, now)),
                    )
                    .on_hint_click(cx.listener({
                        let sha = sha.clone();
                        move |this, e: &ClickEvent, window, cx| {
                            this.focus.focus(window, cx);
                            let m = e.modifiers();
                            let how = match (m.shift, m.secondary(cx)) {
                                (true, _) => Pick::Range,
                                (_, true) => Pick::Toggle,
                                _ => Pick::One,
                            };
                            if let Some(i) = this.index(&sha) {
                                this.choose(i, how, false, cx);
                            }
                        }
                    }))
                    .on_aux_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                        if e.is_secondary() {
                            this.menu(&sha, e.position(), window, cx)
                        }
                    }))
            })
            .collect()
    }
}
