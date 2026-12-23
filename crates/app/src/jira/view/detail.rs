use detached_core::tracker::{Issue, Person, Transition};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, ElementId, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kit::basis::{Icon, code, column, divider, heading, raised, row, scroll, small, tiny};
use kit::colors;
use kit::controls::{button, icon_button, item, menu, menu_button, tag};
use kit::patterns::empty;
use kit::tokens::{radius, space, width};

use super::super::{
    apply_transition, ask_agent_for_issue, create_branch_for_issue, open_in_browser,
    start_mission_for_issue, transition_target,
};
use super::{JiraView, status_tone};
use crate::util::{ago, now};

fn detail_meta(issue: &Issue) -> AnyElement {
    let mut meta = vec![format!("Project: {}", issue.project)];
    if !issue.issue_type.is_empty() {
        meta.push(format!("Type: {}", issue.issue_type));
    }
    if let Some(p) = &issue.priority {
        meta.push(format!("Priority: {p}"));
    }
    tiny(meta.join(" · ")).dim().wraps().into_any_element()
}

fn detail_actions(issue: &Issue) -> AnyElement {
    let (i_chat, i_branch, i_mission) = (issue.clone(), issue.clone(), issue.clone());
    row()
        .id("jira.detail.actions")
        .test_support()
        .flex_wrap()
        .gap(space::SM)
        .child(
            button("jira.startMission", "Start a mission")
                .main()
                .on_click(move |_, w, cx| start_mission_for_issue(i_mission.clone(), w, cx)),
        )
        .child(
            button("jira.askAgent", "Ask agent")
                .on_click(move |_, w, cx| ask_agent_for_issue(i_chat.clone(), w, cx)),
        )
        .child(
            button("jira.createBranch", "Branch")
                .tip("Create branch")
                .on_click(move |_, w, cx| create_branch_for_issue(i_branch.clone(), w, cx)),
        )
        .into_any_element()
}

impl JiraView {
    fn detail_header(&self, issue: &Issue, transitions: &[Transition]) -> AnyElement {
        let transition_menu = (!transitions.is_empty()).then(|| {
            let scope = self.scope.clone();
            let source = self.source.clone();
            let key = issue.key.clone();
            let list = transitions.to_vec();
            let trigger = button("jira.transition", "Transition")
                .quiet()
                .opens()
                .tip("Transition issue");
            menu_button(trigger, move |_| {
                list.iter().enumerate().fold(menu(), |m, (i, tr)| {
                    let (sc, src, k) = (scope.clone(), source.clone(), key.clone());
                    let (to, tname) = (transition_target(src.as_ref(), tr), tr.name.clone());
                    m.item(
                        item(("menu.item", i), tr.name.clone()).on_click(move |_, cx| {
                            apply_transition(
                                sc.clone(),
                                src.clone(),
                                k.clone(),
                                to.clone(),
                                tname.clone(),
                                cx,
                            );
                        }),
                    )
                })
            })
        });
        let url = issue.web_url.clone();
        row()
            .w_full()
            .gap(space::SM)
            .child(
                div()
                    .id("jira.detail.key")
                    .test_support()
                    .aria_label(issue.key.clone())
                    .flex_none()
                    .child(code(issue.key.clone()).dim()),
            )
            .child(
                div()
                    .id("jira.detail.status")
                    .test_support()
                    .aria_label(issue.status.clone())
                    .flex_none()
                    .child(tag(issue.status.clone()).tone(status_tone(issue.status_category))),
            )
            .children(transition_menu)
            .when(!url.is_empty(), |d| {
                d.child(
                    div().ml_auto().flex_none().child(
                        icon_button("jira.openBrowser", Icon::External, "Open in browser")
                            .on_click(move |_, _, cx| open_in_browser(url.clone(), cx)),
                    ),
                )
            })
            .into_any_element()
    }

    fn detail_people(&self, issue: &Issue, cx: &App) -> AnyElement {
        let mut people_rows: Vec<(String, Vec<Person>)> = Vec::new();
        if let Some(name) = &issue.reporter {
            people_rows.push((
                "Reporter".into(),
                vec![Person {
                    name: name.clone(),
                    avatar_url: issue.reporter_avatar_url.clone(),
                }],
            ));
        }
        people_rows.push((
            "Assignee".into(),
            issue
                .assignee
                .as_ref()
                .map(|name| {
                    vec![Person {
                        name: name.clone(),
                        avatar_url: issue.assignee_avatar_url.clone(),
                    }]
                })
                .unwrap_or_default(),
        ));
        for field in &issue.user_fields {
            if !field.users.is_empty() {
                people_rows.push((field.name.clone(), field.users.clone()));
            }
        }
        let people_els = people_rows
            .into_iter()
            .enumerate()
            .map(|(row_ix, (role, people))| {
                let aria = if people.is_empty() {
                    format!("{role}: Unassigned")
                } else {
                    let names: Vec<&str> = people.iter().map(|p| p.name.as_str()).collect();
                    format!("{role}: {}", names.join(", "))
                };
                let value: AnyElement = if people.is_empty() {
                    small("Unassigned").dim().into_any_element()
                } else {
                    row()
                        .flex_1()
                        .flex_wrap()
                        .gap(space::SM)
                        .children(people.into_iter().enumerate().map(|(u_ix, person)| {
                            let avatar_id = ElementId::from(SharedString::from(format!(
                                "jira.detail.avatar.{row_ix}.{u_ix}"
                            )));
                            row()
                                .gap(space::XS)
                                .child(
                                    self.render_avatar(
                                        avatar_id,
                                        &person.name,
                                        person.avatar_url.as_deref(),
                                        cx,
                                    )
                                    .test_support(),
                                )
                                .child(small(person.name))
                        }))
                        .into_any_element()
                };
                row()
                    .id(("jira.detail.person", row_ix))
                    .test_support()
                    .aria_label(aria)
                    .gap(space::MD)
                    .child(
                        div()
                            .flex_none()
                            .w(width::letters(12))
                            .child(small(role).dim()),
                    )
                    .child(value)
            });
        raised(cx)
            .id("jira.detail.people")
            .test_support()
            .gap(space::SM)
            .children(people_els)
            .into_any_element()
    }

    fn detail_comments(&self, issue: &Issue, cx: &App) -> Option<AnyElement> {
        let now = now();
        let comment_views: Vec<_> = issue
            .comments
            .iter()
            .zip(self.comment_mds.iter())
            .enumerate()
            .map(|(i, (c, (_, md)))| {
                let avatar = self
                    .render_avatar(
                        ElementId::from(SharedString::from(format!("jira.comment.avatar.{i}"))),
                        &c.author,
                        c.author_avatar_url.as_deref(),
                        cx,
                    )
                    .test_support();
                let when = (c.created > 0).then(|| ago(c.created, now));
                (avatar, c.author.clone(), when, md.clone())
            })
            .collect();
        if comment_views.is_empty() {
            return None;
        }
        let bg = colors(cx).card;
        Some(
            column()
                .id("jira.detail.comments")
                .test_support()
                .gap(space::MD)
                .child(divider(cx))
                .child(heading(format!("Comments ({})", comment_views.len())))
                .children(comment_views.into_iter().map(|(avatar, author, when, md)| {
                    column()
                        .gap(space::XS)
                        .p(space::MD)
                        .rounded(radius::CARD)
                        .bg(bg)
                        .child(
                            row()
                                .gap(space::SM)
                                .child(avatar)
                                .child(small(author).strong())
                                .when_some(when, |d, when| d.child(tiny(when).dim())),
                        )
                        .child(md)
                }))
                .into_any_element(),
        )
    }

    pub(in super::super) fn render_detail(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(((_, _, key), detail_res)) = &self.detail else {
            return empty("Pick an issue to read it")
                .id("jira.detail.empty")
                .into_any_element();
        };
        let key = key.clone();
        let (value, error, loading) = {
            let r = detail_res.read(cx);
            (r.value.clone(), r.error.clone(), r.loading())
        };
        if value.is_none() && loading {
            let text = format!("Loading {key}…");
            return empty(text).id("jira.detail.loading").into_any_element();
        }
        if let Some(err) = error
            && value.is_none()
        {
            let retry = button("jira.detail.retry", "Try again")
                .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
            return empty(err)
                .id("jira.detail.error")
                .button(retry)
                .into_any_element();
        }
        let Some(detail) = value else {
            return div().flex_1().into_any_element();
        };
        let issue = detail.issue;
        self.sync_markdown(&issue, cx);
        self.sync_avatars(&issue, cx);

        let header = self.detail_header(&issue, &detail.transitions);
        let people = self.detail_people(&issue, cx);
        let desc_md = self.description_md.as_ref().map(|(_, md)| md.clone());
        let comments = self.detail_comments(&issue, cx);

        scroll(
            "jira.detail",
            column()
                .w_full()
                .p(space::XL)
                .gap(space::LG)
                .child(header)
                .child(
                    div()
                        .id("jira.detail.summary")
                        .test_support()
                        .aria_label(issue.summary.clone())
                        .child(heading(issue.summary.clone()).wraps()),
                )
                .child(detail_meta(&issue))
                .child(detail_actions(&issue))
                .child(people)
                .when_some(desc_md, |d, md| {
                    d.child(
                        column()
                            .id("jira.detail.description")
                            .test_support()
                            .gap(space::MD)
                            .child(divider(cx))
                            .child(md),
                    )
                })
                .children(comments),
        )
        .into_any_element()
    }
}
