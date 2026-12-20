use detached_core::tracker::{Issue, Person, Transition};
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::{
    AnyElement, App, Context, ElementId, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};
use ui::key_hints::HintClick;
use ui::{self, DrawnMenu, Icon, radius, space, text, theme, theme::mono};

use super::super::{
    apply_transition, ask_agent_for_issue, create_branch_for_issue, new_session_for_issue,
    open_in_browser, start_mission_for_issue, status_bg, status_color, transition_target,
};
use super::JiraView;
use crate::util::{ago, now};

fn detail_meta(issue: &Issue, cx: &App) -> AnyElement {
    let t = theme(cx);
    let mut meta = vec![format!("Project: {}", issue.project)];
    if !issue.issue_type.is_empty() {
        meta.push(format!("Type: {}", issue.issue_type));
    }
    if let Some(p) = &issue.priority {
        meta.push(format!("Priority: {p}"));
    }
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(space::SM)
        .text_size(text::small())
        .text_color(t.muted)
        .children(meta.into_iter().enumerate().map(|(i, part)| {
            div()
                .flex()
                .items_center()
                .gap(space::SM)
                .when(i > 0, |d| d.child("·"))
                .child(part)
        }))
        .into_any_element()
}

fn detail_actions(issue: &Issue, cx: &App) -> AnyElement {
    let t = theme(cx);
    let action_h = theme::segment::height();
    let secondary = |id: &'static str, label: &'static str, title: &'static str| {
        ui::titled(ui::button(id, label, cx), title)
            .test_support()
            .h(action_h)
            .px(space::MD)
            .bg(t.card)
    };
    let (i_chat, i_branch, i_session, i_mission) =
        (issue.clone(), issue.clone(), issue.clone(), issue.clone());
    div()
        .id("jira.detail.actions")
        .test_support()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(space::SM)
        .child(
            ui::primary_button("jira.askAgent", "Ask agent", cx)
                .test_support()
                .role(Role::Button)
                .aria_label("Ask agent")
                .h(action_h)
                .px(space::LG)
                .on_hint_click(move |_, w, cx| {
                    ask_agent_for_issue(i_chat.clone(), w, cx);
                }),
        )
        .child(
            secondary("jira.createBranch", "Branch", "Create branch").on_hint_click(
                move |_, w, cx| {
                    create_branch_for_issue(i_branch.clone(), w, cx);
                },
            ),
        )
        .child(
            secondary("jira.newSession", "Session", "New session").on_hint_click(
                move |_, w, cx| {
                    new_session_for_issue(i_session.clone(), w, cx);
                },
            ),
        )
        .child(
            secondary("jira.startMission", "Mission", "Start mission").on_hint_click(
                move |_, w, cx| {
                    start_mission_for_issue(i_mission.clone(), w, cx);
                },
            ),
        )
        .into_any_element()
}

impl JiraView {
    fn detail_header(
        &self,
        issue: &Issue,
        transitions: &[Transition],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let ink = status_color(issue.status_category, cx);
        let bg = status_bg(issue.status_category, cx);
        let transition_menu = (!transitions.is_empty()).then(|| {
            let mut menu = DrawnMenu::default();
            for tr in transitions {
                let sc = self.scope.clone();
                let src = self.source.clone();
                let k = issue.key.clone();
                let to = transition_target(src.as_ref(), tr);
                let tname = tr.name.clone();
                menu = menu.item(tr.name.clone(), move |_, cx| {
                    apply_transition(
                        sc.clone(),
                        src.clone(),
                        k.clone(),
                        to.clone(),
                        tname.clone(),
                        cx,
                    );
                });
            }
            let trigger = ui::quiet_button("jira.transition", "Transition ▾", cx)
                .test_support()
                .aria_label("Transition issue");
            menu.button("jira.transition.menu", trigger, window, cx)
        });
        let url = issue.web_url.clone();
        div()
            .flex()
            .items_center()
            .gap(space::SM)
            .min_w_0()
            .child(
                div()
                    .id("jira.detail.key")
                    .test_support()
                    .aria_label(issue.key.clone())
                    .flex_none()
                    .font_family(mono(cx))
                    .text_size(text::small())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.accent)
                    .child(issue.key.clone()),
            )
            .child(
                div()
                    .id("jira.detail.status")
                    .test_support()
                    .aria_label(issue.status.clone())
                    .min_w_0()
                    .truncate()
                    .px(space::SM)
                    .py(space::XXS)
                    .rounded(radius::BADGE)
                    .bg(bg)
                    .text_size(text::label())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ink)
                    .child(issue.status.clone()),
            )
            .children(transition_menu)
            .when(!url.is_empty(), |d| {
                d.child(
                    ui::titled(
                        ui::icon_button(
                            "jira.openBrowser",
                            Icon::External.size(theme::control::SMALL_ICON),
                            cx,
                        ),
                        "Open in browser",
                    )
                    .ml_auto()
                    .test_support()
                    .on_hint_click(move |_, _, cx| open_in_browser(url.clone(), cx)),
                )
            })
            .into_any_element()
    }

    fn detail_people(&self, issue: &Issue, cx: &App) -> AnyElement {
        let t = theme(cx);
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
                    div()
                        .text_color(t.muted)
                        .child("Unassigned")
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .flex_wrap()
                        .items_center()
                        .gap(space::SM)
                        .children(people.into_iter().enumerate().map(|(u_ix, person)| {
                            let avatar_id = ElementId::from(SharedString::from(format!(
                                "jira.detail.avatar.{row_ix}.{u_ix}"
                            )));
                            div()
                                .flex()
                                .items_center()
                                .gap(space::XS)
                                .min_w_0()
                                .child(
                                    self.render_avatar(
                                        avatar_id,
                                        &person.name,
                                        person.avatar_url.as_deref(),
                                        cx,
                                    )
                                    .test_support(),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(t.fg)
                                        .child(person.name),
                                )
                        }))
                        .into_any_element()
                };
                div()
                    .id(("jira.detail.person", row_ix))
                    .test_support()
                    .aria_label(aria)
                    .flex()
                    .items_center()
                    .gap(space::MD)
                    .min_w_0()
                    .text_size(text::small())
                    .child(
                        div()
                            .flex_none()
                            .w(theme::jira::person_label())
                            .truncate()
                            .text_color(t.muted)
                            .child(role),
                    )
                    .child(value)
                    .into_any_element()
            });
        ui::card(div(), cx)
            .id("jira.detail.people")
            .test_support()
            .flex()
            .flex_col()
            .gap(space::SM)
            .p(space::MD)
            .children(people_els)
            .into_any_element()
    }

    fn detail_comments(&self, issue: &Issue, cx: &App) -> Option<AnyElement> {
        let t = theme(cx);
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
        Some(
            div()
                .id("jira.detail.comments")
                .test_support()
                .flex()
                .flex_col()
                .gap(space::MD)
                .pt(space::MD)
                .border_t_1()
                .border_color(t.line)
                .child(
                    div()
                        .text_size(text::heading())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.fg)
                        .child(format!("Comments ({})", comment_views.len())),
                )
                .children(comment_views.into_iter().map(|(avatar, author, when, md)| {
                    div()
                        .flex()
                        .flex_col()
                        .gap(space::XS)
                        .p(space::MD)
                        .rounded(radius::ITEM)
                        .bg(t.card)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(space::SM)
                                .text_size(text::small())
                                .child(avatar)
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.fg)
                                        .child(author),
                                )
                                .when_some(when, |d, when| {
                                    d.child(
                                        div()
                                            .text_color(t.muted)
                                            .child(when.clone().test_text(when)),
                                    )
                                }),
                        )
                        .child(md)
                }))
                .into_any_element(),
        )
    }

    pub(in super::super) fn render_detail(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let Some(((_, _, key), detail_res)) = &self.detail else {
            return div()
                .id("jira.detail.empty")
                .test_support()
                .p(space::XL)
                .text_color(t.muted)
                .child("Select an issue to view details.")
                .into_any_element();
        };
        let key = key.clone();
        let (value, error, loading) = {
            let r = detail_res.read(cx);
            (r.value.clone(), r.error.clone(), r.loading())
        };
        if value.is_none() && loading {
            return div()
                .id("jira.detail.loading")
                .test_support()
                .p(space::XL)
                .text_color(t.muted)
                .child(format!("Loading {key}…"))
                .into_any_element();
        }
        if let Some(err) = error
            && value.is_none()
        {
            return div()
                .id("jira.detail.error")
                .test_support()
                .p(space::XL)
                .text_color(t.error)
                .child(err)
                .into_any_element();
        }
        let Some(detail) = value else {
            return div().into_any_element();
        };
        let issue = detail.issue;
        self.sync_markdown(&issue, cx);
        self.sync_avatars(&issue, cx);

        let header = self.detail_header(&issue, &detail.transitions, window, cx);
        let people = self.detail_people(&issue, cx);
        let desc_md = self.description_md.as_ref().map(|(_, md)| md.clone());
        let comments = self.detail_comments(&issue, cx);

        div()
            .id("jira.detail")
            .test_support()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .p(space::XL)
            .gap(space::LG)
            .child(header)
            .child(
                div()
                    .id("jira.detail.summary")
                    .test_support()
                    .aria_label(issue.summary.clone())
                    .text_size(text::page())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.fg)
                    .child(issue.summary.clone()),
            )
            .child(detail_meta(&issue, cx))
            .child(detail_actions(&issue, cx))
            .child(people)
            .when_some(desc_md, |d, md| {
                d.child(
                    div()
                        .id("jira.detail.description")
                        .test_support()
                        .pt(space::MD)
                        .border_t_1()
                        .border_color(t.line)
                        .child(md),
                )
            })
            .children(comments)
            .into_any_element()
    }
}
