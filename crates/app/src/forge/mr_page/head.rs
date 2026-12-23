//! What stands over every tab: the number, the title, the state and the branches.

use detached_core::types::{MergeRequest, MrState, PipelineStatus};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kit::Tone;
use kit::basis::{Icon, column, heading, row, small, tiny};
use kit::controls::{button, dot, icon_button, segmented, tag, tip};
use kit::tokens::{space, width};

use super::super::mr::{bare_title, is_gitlab};
use super::super::{mr_council, name, now};
use super::{MrPage, TABS, Tab};
use crate::util::{ago, when};

/// Fewer letters of width than this have no room for the state beside the title.
const NARROW: usize = 60;

fn tone(status: &PipelineStatus) -> Tone {
    match status {
        PipelineStatus::Success => Tone::Good,
        PipelineStatus::Failed => Tone::Bad,
        PipelineStatus::Running => Tone::Runs,
        PipelineStatus::Pending => Tone::Waits,
        _ => Tone::Dim,
    }
}

impl MrPage {
    pub(super) fn header(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let scope = self.scope.clone();
        let chip_id = SharedString::from(format!("mr.page.jira.{}.{}", self.repo, self.number));
        let issue = self.mr.clone().and_then(|m| {
            let names = [m.source_branch.as_str(), m.title.as_str()];
            self.jira.key_for(&scope, names, cx)
        });
        let issue = issue
            .map(|(key, chip)| crate::jira::issue_chip(chip_id, &key, &chip, scope, window, cx));
        let m = self.mr.as_ref();
        let sign = if m.is_some_and(is_gitlab) { '!' } else { '#' };
        let number = format!("{sign}{}", self.number);
        // A narrow page says how it stands under the title.
        let narrow = self.width < width::letters(NARROW);
        let stands = m.map(|m| {
            let pipeline = m.pipeline.as_ref().map(|s| self.pipeline(s, cx));
            row()
                .flex_none()
                .children(m.draft.then(draft))
                .child(state(&m.state))
                .children(issue)
                .children(pipeline)
        });
        let (beside, under) = match narrow {
            true => (None, stands),
            false => (stands, None),
        };
        let names = row()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .child(
                div()
                    .id("mr.number")
                    .test_support()
                    .aria_label(number.clone())
                    .flex_none()
                    .child(small(number).dim()),
            )
            .children(m.map(title))
            .children(beside);
        let page = cx.weak_entity();
        let at = TABS.iter().position(|(tab, _)| *tab == self.tab);
        let tabs = segmented(
            "mr.tabs",
            "Parts of the merge request",
            TABS.map(|(_, name)| name),
        )
        .picked(at.unwrap_or(0))
        .on_pick(move |n, window, cx| {
            page.update(cx, |p, cx| p.set_tab(TABS[n].0, window, cx))
                .ok();
        });
        column()
            .id("mr.header")
            .test_support()
            .flex_none()
            .min_w_0()
            .gap(space::XS)
            .px(space::SM)
            .pb(space::SM)
            .child(
                row()
                    .min_w_0()
                    .child(names)
                    .children(mr_council::button(self, cx))
                    .children(m.map(|m| {
                        let url = m.web_url.clone();
                        icon_button("mr.open", Icon::External, "Open in browser")
                            .on_click(move |_, _, cx| crate::util::open_link(&url, cx))
                    }))
                    .child(
                        icon_button("mr.refresh", Icon::Refresh, "Refresh")
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    )
                    .children(m.and_then(|m| self.more(m, cx))),
            )
            .children(under)
            .children(m.map(meta))
            .child(row().pt(space::XS).child(tabs))
    }

    fn pipeline(&self, status: &PipelineStatus, cx: &Context<Self>) -> impl IntoElement + use<> {
        row()
            .flex_none()
            .gap_0()
            .child(dot(tone(status), name(status)))
            .child(
                button("mr.pipeline", format!("Pipeline {}", name(status)))
                    .quiet()
                    .tip("Show its pipelines")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.set_tab(Tab::Pipelines, window, cx);
                    })),
            )
    }
}

fn title(m: &MergeRequest) -> impl IntoElement + use<> {
    let title = bare_title(m).to_owned();
    div()
        .id("mr.title")
        .test_support()
        .aria_label(title.clone())
        .min_w_0()
        .tooltip(tip(m.title.clone()))
        .child(heading(title))
}

fn draft() -> impl IntoElement {
    div()
        .id("mr.draft_pill")
        .test_support()
        .aria_label("Draft")
        .flex_none()
        .child(tag("Draft"))
}

fn state(state: &MrState) -> impl IntoElement + use<> {
    let (label, word, tone) = match state {
        MrState::Open => ("open", "Open", Tone::Good),
        MrState::Merged => ("merged", "Merged", Tone::Runs),
        MrState::Closed => ("closed", "Closed", Tone::Dim),
    };
    div()
        .id("mr.state")
        .test_support()
        .aria_label(label)
        .flex_none()
        .child(dot(tone, word).worded())
}

/// Who asks, from which branch into which, and when it last changed.
fn meta(m: &MergeRequest) -> impl IntoElement + use<> {
    let source = match m.source_project.path.as_str() {
        p if p == m.target_project.path => m.source_branch.clone(),
        "" => format!("a deleted fork:{}", m.source_branch),
        p => format!("{p}:{}", m.source_branch),
    };
    let updated = (m.updated > 0).then(|| ago(m.updated, now()));
    let after = updated
        .as_ref()
        .map_or(String::new(), |u| format!(" · {u}"));
    let said = format!("{} · {source} → {}{after}", m.author, m.target_branch);
    let part = |id: &'static str, words: String| {
        div()
            .id(id)
            .min_w_0()
            .max_w(width::letters(40))
            .tooltip(tip(words.clone()))
            .child(tiny(words).dim())
    };
    row()
        .id("mr.meta")
        .test_support()
        .aria_label(said)
        .min_w_0()
        .overflow_hidden()
        .gap(space::XS)
        .child(part("mr.author", m.author.clone()))
        .child(tiny("·").faint())
        .child(part("mr.source", source))
        .child(tiny("→").faint())
        .child(part("mr.target", m.target_branch.clone()))
        .when_some(updated, |d, updated| {
            d.child(tiny("·").faint()).child(
                div()
                    .id("mr.updated")
                    .flex_none()
                    .tooltip(tip(format!("Updated {}", when(m.updated))))
                    .child(tiny(updated).faint()),
            )
        })
}
