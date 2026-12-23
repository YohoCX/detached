//! What stands over every tab: the number, the title, the state and the branches.

use detached_core::types::{MergeRequest, MrState};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, Context, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use ui::key_hints::HintClick;
use ui::{self, Icon, radius, text, theme};

use super::super::mr::{bare_title, is_gitlab};
use super::super::{color, glyph, labeled, labelled, mr_council, name, now};
use super::{MrPage, TABS, Tab};
use crate::util::{ago, when};

impl MrPage {
    pub(super) fn header(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let scope = self.scope.clone();
        let chip_id = SharedString::from(format!("mr.page.jira.{}.{}", self.repo, self.number));
        let jira_chip = self
            .mr
            .clone()
            .and_then(|m| {
                self.jira
                    .key_for(&scope, [m.source_branch.as_str(), m.title.as_str()], cx)
            })
            .map(|(key, chip)| crate::jira::issue_chip(chip_id, &key, &chip, scope, window, cx));
        let t = theme(cx);
        let m = self.mr.as_ref();
        let sign = if m.is_some_and(is_gitlab) { '!' } else { '#' };
        let page = cx.weak_entity();
        let pick = move |tab, window: &mut Window, cx: &mut App| {
            page.update(cx, |p, cx| p.set_tab(tab, window, cx)).ok();
        };
        let left = div()
            .flex()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .gap(ui::space::MD)
            .child(
                labeled("mr.number", format!("{sign}{}", self.number))
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .when_some(m, |d, m| {
                let (title, tip) = (bare_title(m).to_string(), m.title.clone());
                let (state, shown, ink) = match m.state {
                    MrState::Open => ("open", "Open", t.success),
                    MrState::Merged => ("merged", "Merged", t.accent),
                    MrState::Closed => ("closed", "Closed", t.muted),
                };
                d.child(
                    labeled("mr.title", title)
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .tooltip(ui::tooltip::for_text(tip)),
                )
                .when(m.draft, |d| {
                    d.child(pill("mr.draft_pill", "Draft", "Draft", t.muted, t.line))
                })
                .child(pill("mr.state", state, shown, ink, ink.opacity(0.5)))
                .children(jira_chip)
                .when_some(m.pipeline.clone(), |d, s| {
                    let page = cx.weak_entity();
                    d.child(
                        ui::pressable("mr.pipeline")
                            .test_support()
                            .aria_label(format!("Pipeline {}", name(&s)))
                            .gap(ui::space::XS)
                            .h(theme::scale(px(24.)))
                            .px(ui::space::SM)
                            .rounded(radius::ICON_BUTTON)
                            .text_size(text::small())
                            .hover(|d| d.bg(t.hover))
                            .tooltip(ui::tooltip::for_text("Pipelines"))
                            .on_hint_click(move |_, window, cx| {
                                page.update(cx, |p, cx| p.set_tab(Tab::Pipelines, window, cx))
                                    .ok();
                            })
                            .child(div().text_color(color(&s, cx)).child(glyph(&s)))
                            .child(name(&s)),
                    )
                })
            });
        let top = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(ui::space::MD)
            .min_w_0()
            .text_size(text::title())
            .child(left)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .flex_none()
                    .items_center()
                    .gap(ui::space::MD)
                    .child(ui::segmented("mr.tabs", &TABS, self.tab, pick, cx))
                    .children(mr_council::button(self, cx))
                    .child(
                        ui::icon_button("mr.refresh", Icon::Refresh, cx)
                            .test_support()
                            .tooltip(ui::tooltip::for_text("Refresh"))
                            .on_hint_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    ),
            );
        ui::band(div(), cx)
            .id("mr.header")
            .test_support()
            .flex()
            .flex_col()
            .flex_none()
            .justify_center()
            .gap(ui::space::XXS)
            .min_h(theme::forge::bar())
            .pl(ui::space::XL)
            .pr(ui::space::MD)
            .py(ui::space::SM)
            .min_w_0()
            .whitespace_nowrap()
            .child(top)
            .child(match m {
                Some(m) => self.meta(m, cx).into_any_element(),
                None => div().h(theme::forge::meta_row()).into_any_element(),
            })
    }

    fn meta(&self, m: &MergeRequest, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let source = match m.source_project.path.as_str() {
            p if p == m.target_project.path => m.source_branch.clone(),
            "" => format!("a deleted fork:{}", m.source_branch),
            p => format!("{p}:{}", m.source_branch),
        };
        let updated = (m.updated > 0).then(|| {
            (
                ago(m.updated, now()),
                format!("Updated {}", when(m.updated)),
            )
        });
        let said = match &updated {
            Some((u, _)) => format!("{} · {source} → {} · {u}", m.author, m.target_branch),
            None => format!("{} · {source} → {}", m.author, m.target_branch),
        };
        let branch = |id: &'static str, b: String| {
            let tip = b.clone();
            div()
                .id(id)
                .min_w_0()
                .truncate()
                .px(ui::space::SM)
                .rounded(radius::KBD)
                .bg(t.selected_inactive)
                .font_family(theme::mono(cx))
                .tooltip(ui::tooltip::for_text(tip))
                .child(b)
        };
        let author = m.author.clone();
        let author_tip = author.clone();
        let url = m.web_url.clone();
        labelled("mr.meta", said)
            .flex()
            .items_center()
            .gap(ui::space::SM)
            .h(theme::forge::meta_row())
            .min_w_0()
            .overflow_hidden()
            .text_size(text::small())
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .items_center()
                    .gap(ui::space::XS)
                    .child(
                        div()
                            .id("mr.author")
                            .min_w_0()
                            .max_w(theme::forge::author_max())
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .tooltip(ui::tooltip::for_text(author_tip))
                            .child(author),
                    )
                    .child(div().flex_none().text_color(t.muted).child("·"))
                    .child(branch("mr.source", source))
                    .child(div().flex_none().text_color(t.muted).child("→"))
                    .child(branch("mr.target", m.target_branch.clone()))
                    .when_some(updated, |d, (updated, updated_tip)| {
                        d.child(div().flex_none().text_color(t.muted).child("·"))
                            .child(
                                div()
                                    .id("mr.updated")
                                    .flex_none()
                                    .text_color(t.muted)
                                    .tooltip(ui::tooltip::for_text(updated_tip))
                                    .child(updated),
                            )
                    }),
            )
            .child(
                ui::titled(
                    ui::icon_button(
                        "mr.open",
                        Icon::External.size(theme::control::SMALL_ICON),
                        cx,
                    ),
                    "Open in browser",
                )
                .h(theme::forge::meta_row())
                .min_w(theme::forge::meta_row())
                .test_support()
                .on_hint_click(move |_, _, cx| crate::util::open_link(&url, cx)),
            )
    }
}

/// The Draft and state pills, labelled `label`.
/// A state in `color`, outlined in `edge`.
fn pill(
    id: &'static str,
    label: &'static str,
    shown: &'static str,
    color: Hsla,
    edge: Hsla,
) -> impl IntoElement {
    labelled(id, label)
        .flex_none()
        .px(ui::space::MD)
        .border_1()
        .border_color(edge)
        .rounded(radius::PILL)
        .text_size(text::label())
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color)
        .child(shown)
}
