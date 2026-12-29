//! Issue list rows, pagination, status tones and shared issue context menu.

use detached_core::tracker::{Issue, SearchPage, StatusCategory};
use gpui_kit::{
    AnyElement, App, Context, ElementId, Entity, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use kernel::resource::Known;
use kit::basis::{Icon, code, column, divider, row, scroll, tiny};
use kit::controls::{Menu, button, icon_button, item, menu, tag, tip};
use kit::patterns::{ListRow, empty, list_row};
use kit::tokens::{height, space};
use kit::{Tone, colors};

use super::{JiraView, stale_error, tagged};
use crate::jira::board::initials;
use crate::jira::{
    ask_agent_for_issue, copy_issue_key, create_branch_for_issue, open_in_browser,
    start_mission_for_issue, with_full_issue,
};

pub(in super::super) fn status_tone(cat: StatusCategory) -> Tone {
    match cat {
        StatusCategory::Done => Tone::Good,
        StatusCategory::InProgress => Tone::Runs,
        StatusCategory::Todo | StatusCategory::Unknown => Tone::Dim,
    }
}

pub(in super::super) fn issue_menu(
    issue: &Issue,
    col_targets: &[(usize, String)],
    view: Option<Entity<JiraView>>,
) -> Menu {
    let mut idx = 0usize;
    let mut next_id = || {
        let id = ("menu.item", idx);
        idx += 1;
        id
    };
    let (i_mission, i_chat, i_branch) = (issue.clone(), issue.clone(), issue.clone());
    let (start_view, chat_view) = (view.clone(), view.clone());
    let (url, key) = (issue.web_url.clone(), issue.key.clone());
    let mut m = menu()
        .item(
            item(next_id(), "Start a mission")
                .icon(Icon::Conductor)
                .on_click(move |w, cx| match &start_view {
                    Some(v) => {
                        let (scope, source) = {
                            let j = v.read(cx);
                            (j.scope.clone(), j.source.clone())
                        };
                        with_full_issue(
                            scope,
                            source,
                            i_mission.clone(),
                            w,
                            cx,
                            start_mission_for_issue,
                        );
                    }
                    None => start_mission_for_issue(i_mission.clone(), w, cx),
                }),
        )
        .item(item(next_id(), "Ask agent").icon(Icon::Chat).on_click(
            move |w, cx| match &chat_view {
                Some(v) => {
                    let (scope, source) = {
                        let j = v.read(cx);
                        (j.scope.clone(), j.source.clone())
                    };
                    with_full_issue(scope, source, i_chat.clone(), w, cx, ask_agent_for_issue);
                }
                None => ask_agent_for_issue(i_chat.clone(), w, cx),
            },
        ))
        .item(
            item(next_id(), "Create branch")
                .icon(Icon::Branch)
                .on_click(move |w, cx| create_branch_for_issue(i_branch.clone(), w, cx)),
        )
        .line();
    if !url.is_empty() {
        m = m.item(
            item(next_id(), "Open in browser")
                .icon(Icon::External)
                .on_click(move |_, cx| open_in_browser(url.clone(), cx)),
        );
    }
    m = m.item(
        item(next_id(), "Copy key")
            .icon(Icon::Copy)
            .on_click(move |_, cx| copy_issue_key(key.clone(), cx)),
    );
    if let Some(view) = view
        && !col_targets.is_empty()
    {
        m = m.line();
        for (target_ix, name) in col_targets {
            let view = view.clone();
            let key = issue.key.clone();
            let target_ix = *target_ix;
            m = m.item(
                item(next_id(), format!("Move to › {name}")).on_click(move |w, cx| {
                    view.update(cx, |this, cx| {
                        this.move_card_to_column(&key, target_ix, w, cx);
                    });
                }),
            );
        }
    }
    m
}

fn issue_tip(issue: &Issue) -> String {
    let mut parts = Vec::new();
    if !issue.issue_type.is_empty() {
        parts.push(issue.issue_type.clone());
    }
    if let Some(p) = &issue.priority {
        parts.push(p.clone());
    }
    if let Some(a) = &issue.assignee {
        parts.push(a.clone());
    }
    if parts.is_empty() {
        format!("{} · {}", issue.key, issue.summary)
    } else {
        format!("{} · {} — {}", issue.key, issue.summary, parts.join(" · "))
    }
}

pub(in super::super) fn assignee_initials(id: ElementId, name: &str, cx: &App) -> AnyElement {
    let label = name.to_owned();
    div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(height::words())
        .rounded_full()
        .bg(colors(cx).at)
        .tooltip(tip(label))
        .child(tiny(initials(name)).dim())
        .into_any_element()
}

impl JiraView {
    fn issue_row(
        &self,
        i: usize,
        issue: &Issue,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> ListRow {
        let key = issue.key.clone();
        let status = tag(issue.status.clone()).tone(status_tone(issue.status_category));
        let assignee = issue
            .assignee
            .as_deref()
            .map(|name| assignee_initials(("jira.row.assignee", i).into(), name, cx));
        let trailing = row()
            .flex_none()
            .gap(space::SM)
            .child(status)
            .children(assignee);
        let (issue_mission, issue_for_menu) = (issue.clone(), issue.clone());
        list_row(("jira.row", i), issue.summary.clone())
            .leading(code(issue.key.clone()).dim())
            .trailing(trailing)
            .tip(issue_tip(issue))
            .picked(selected)
            .action(
                icon_button(("jira.row.mission", i), Icon::Conductor, "Start a mission").on_click(
                    move |_, w, cx| {
                        start_mission_for_issue(issue_mission.clone(), w, cx);
                    },
                ),
            )
            .menu(move |_| issue_menu(&issue_for_menu, &[], None))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_picked(key.clone(), window, cx);
            }))
    }

    fn render_pager(&self, page: &SearchPage, cx: &mut Context<Self>) -> Option<AnyElement> {
        let page_len = page.issues.len() as u32;
        let next_cursor = page.next_cursor.clone();
        let has_prev = !self.page_history.is_empty();
        let has_next = !page.issues.is_empty() && next_cursor.is_some();
        if !has_prev && !has_next {
            return None;
        }
        let showing = match (page.issues.is_empty(), page.total) {
            (true, Some(total)) => format!("0 of {total}"),
            (true, None) => "0".into(),
            (false, Some(total)) => format!(
                "{}–{} of {total}",
                self.page_offset + 1,
                self.page_offset as usize + page.issues.len(),
            ),
            (false, None) => format!(
                "{}–{}",
                self.page_offset + 1,
                self.page_offset as usize + page.issues.len(),
            ),
        };
        Some(
            column()
                .flex_none()
                .w_full()
                .gap_0()
                .child(divider(cx))
                .child(
                    tagged("jira.pager")
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_between()
                        .gap(space::SM)
                        .px(space::MD)
                        .py(space::SM)
                        .child(tiny(showing).dim())
                        .child(
                            row()
                                .flex_none()
                                .gap(space::XS)
                                .when(has_prev, |r| {
                                    r.child(button("jira.prevPage", "Prev").quiet().on_click(
                                        cx.listener(|this, _, _, cx| {
                                            if let Some((offset, cur)) = this.page_history.pop() {
                                                this.page_offset = offset;
                                                this.cursor = cur;
                                            }
                                            (this.selected_key, this.detail, this.detail_wait) =
                                                (None, None, None);
                                            this.watch_search(cx);
                                            cx.notify();
                                        }),
                                    ))
                                })
                                .when(has_next, |r| {
                                    r.child(button("jira.nextPage", "Next").quiet().on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.page_history
                                                .push((this.page_offset, this.cursor.clone()));
                                            this.page_offset += page_len.max(1);
                                            this.cursor = next_cursor.clone();
                                            (this.selected_key, this.detail, this.detail_wait) =
                                                (None, None, None);
                                            this.watch_search(cx);
                                            cx.notify();
                                        }),
                                    ))
                                }),
                        ),
                )
                .into_any_element(),
        )
    }

    pub(super) fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some((search, _)) = &self.search else {
            return div().flex_1().into_any_element();
        };
        let state = match search.read(cx).known() {
            Known::Reading => Ok(None),
            Known::Failed(err) => Err(err.to_owned()),
            Known::Is(page, why) => Ok(Some((page.clone(), why.map(str::to_owned)))),
        };
        let (page, stale) = match state {
            Ok(None) => {
                return empty("Loading issues…")
                    .id("jira.loading")
                    .into_any_element();
            }
            Err(err) => {
                let retry = button("jira.retry", "Try again")
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
                return empty(err).id("jira.error").button(retry).into_any_element();
            }
            Ok(Some(pair)) => pair,
        };
        let pager = self.render_pager(&page, cx);
        let selected = self.selected_key.as_deref();
        let count = page.issues.len();
        // Each row lies in the scroll itself, for the marked one to be brought into sight.
        let mut rows = page.issues.iter().enumerate().map(|(i, issue)| {
            let row = self.issue_row(i, issue, selected == Some(issue.key.as_str()), cx);
            div()
                .px(space::SM)
                .pt(if i == 0 { space::SM } else { space::XS })
                .when(i + 1 == count, |d| d.pb(space::SM))
                .child(row)
        });
        let body = match rows.next() {
            Some(first) => scroll("jira.list", first)
                .track(&self.list_scroll)
                .children(rows)
                .into_any_element(),
            None => div()
                .flex_1()
                .w_full()
                .min_h_0()
                .child(empty("No issues found").id("jira.none"))
                .into_any_element(),
        };
        column()
            .flex_1()
            .w_full()
            .min_h_0()
            .gap_0()
            .children(stale.map(|e| stale_error("jira.list.stale", e)))
            .child(body)
            .children(pager)
            .into_any_element()
    }
}
