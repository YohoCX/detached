//! One issue: its status, people, text and comments.

use detached_core::capped::CapMap;
use detached_core::tracker::{Issue, Person, TrackerSource, Transition};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, Entity, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::calls::{JiraIssueDetail, Scope};
use kernel::jira as kernel_jira;
use kernel::resource::{Interest, Known};
use kit::Tone;
use kit::basis::{Icon, code, column, divider, heading, row, scroll, small, tiny};
use kit::controls::{button, icon_button, menu, tag, tag_menu};
use kit::markdown::{Markdown, Options};
use kit::patterns::{empty, said};
use kit::tokens::{space, width};

use super::super::chip::move_items;
use super::super::{
    ask_agent_for_issue, create_branch_for_issue, open_in_browser, start_mission_for_issue,
};
use super::avatars::{AVATAR_CAP, AvatarKey, AvatarState};
use super::status_tone;
use crate::util::{ago, now};

fn text(body: &str, cx: &mut App) -> Entity<Markdown> {
    let opts = Options {
        breaks: true,
        escape_html: true,
        ..Options::default()
    };
    cx.new(|cx| Markdown::new(body.to_owned(), opts, cx))
}

pub(in super::super) struct IssueView {
    pub(super) scope: Scope,
    pub(super) source: Option<TrackerSource>,
    key: String,
    detail: Interest<JiraIssueDetail>,
    description_md: Option<(String, Entity<Markdown>)>,
    comment_mds: Vec<(String, Entity<Markdown>)>,
    pub(super) avatars: CapMap<AvatarKey, AvatarState, { AVATAR_CAP }>,
    focus: FocusHandle,
}

impl Focusable for IssueView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn detail_meta(issue: &Issue) -> AnyElement {
    let kind = Some(issue.issue_type.clone()).filter(|t| !t.is_empty());
    let words = [Some(issue.project.clone()), kind, issue.priority.clone()];
    let words: Vec<String> = words.into_iter().flatten().collect();
    tiny(words.join(" · ")).dim().wraps().into_any_element()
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

impl IssueView {
    pub(in super::super) fn new(
        scope: Scope,
        source: Option<TrackerSource>,
        key: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let res = kernel_jira::issue(cx, scope.clone(), source.clone(), key.clone());
        Self {
            scope,
            source,
            key,
            detail: Interest::shared_view(res, cx),
            description_md: None,
            comment_mds: Vec::new(),
            avatars: CapMap::default(),
            focus: cx.focus_handle(),
        }
    }

    pub(in super::super) fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        self.detail.hold(seen, cx);
    }

    pub(in super::super) fn shows(
        &self,
        scope: &Scope,
        source: Option<&TrackerSource>,
        key: &str,
    ) -> bool {
        self.scope.id() == scope.id() && self.source.as_ref() == source && self.key == key
    }

    pub(in super::super) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.detail.refresh(cx);
        self.avatars
            .retain(|_, state| !matches!(state, AvatarState::Failed));
    }

    pub(in super::super) fn web_url(&self, cx: &App) -> Option<String> {
        let detail = self.detail.read(cx).value.as_ref()?;
        Some(detail.issue.web_url.clone()).filter(|u| !u.is_empty())
    }

    fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.modifiers.modified() {
            return;
        }
        match e.keystroke.key.as_str() {
            "r" => self.refresh(cx),
            "o" => {
                if let Some(url) = self.web_url(cx) {
                    open_in_browser(url, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn sync_markdown(&mut self, issue: &Issue, cx: &mut Context<Self>) {
        let body = issue.description.as_str();
        if body.trim().is_empty() {
            self.description_md = None;
        } else if self.description_md.as_ref().is_none_or(|(k, _)| k != body) {
            self.description_md = Some((body.to_owned(), text(body, cx)));
        }
        let bodies = || issue.comments.iter().map(|c| &c.body);
        if !self.comment_mds.iter().map(|(k, _)| k).eq(bodies()) {
            self.comment_mds = bodies().map(|b| (b.clone(), text(b, cx))).collect();
        }
    }

    fn detail_header(&self, issue: &Issue, transitions: &[Transition]) -> AnyElement {
        let status = if transitions.is_empty() {
            div()
                .id("jira.detail.status")
                .test_support()
                .aria_label(issue.status.clone())
                .flex_none()
                .child(tag(issue.status.clone()).tone(status_tone(issue.status_category)))
                .into_any_element()
        } else {
            let (scope, source) = (self.scope.clone(), self.source.clone());
            let (key, list) = (issue.key.clone(), transitions.to_vec());
            tag_menu("jira.detail.status", issue.status.clone(), move |_| {
                move_items(menu(), &key, source.as_ref(), &scope, &list)
            })
            .tip("Move the issue")
            .into_any_element()
        };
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
            .child(status)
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
        column()
            .id("jira.detail.people")
            .test_support()
            .gap(space::XS)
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
        Some(
            column()
                .id("jira.detail.comments")
                .test_support()
                .gap(space::LG)
                .child(divider(cx))
                .child(heading(format!("Comments ({})", comment_views.len())))
                .children(comment_views.into_iter().map(|(avatar, author, when, md)| {
                    column()
                        .gap(space::XS)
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

    fn body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let key = &self.key;
        let state = match self.detail.read(cx).known() {
            Known::Reading => Ok(None),
            Known::Failed(err) => Err(err.to_owned()),
            Known::Is(detail, why) => Ok(Some((detail.clone(), why.map(str::to_owned)))),
        };
        let (detail, stale) = match state {
            Ok(None) => {
                let text = format!("Loading {key}…");
                return empty(text).id("jira.detail.loading").into_any_element();
            }
            Err(err) => {
                let retry = button("jira.detail.retry", "Try again")
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
                return empty(err)
                    .id("jira.detail.error")
                    .button(retry)
                    .into_any_element();
            }
            Ok(Some(pair)) => pair,
        };
        self.source = self.source.take().or(detail.source);
        let issue = detail.issue;
        self.sync_markdown(&issue, cx);
        self.sync_avatars(&issue, cx);

        let header = self.detail_header(&issue, &detail.transitions);
        let transitions_error = detail.transitions_error.map(|e| {
            said(
                "jira.detail.transitions_error",
                format!("Transitions could not be read: {e}"),
                Tone::Bad,
            )
        });
        let people = self.detail_people(&issue, cx);
        let desc_md = self.description_md.as_ref().map(|(_, md)| md.clone());
        let comments = self.detail_comments(&issue, cx);

        scroll(
            "jira.detail",
            column()
                .w_full()
                .max_w(width::page())
                .p(space::XL)
                .gap(space::LG)
                .children(stale.map(|e| said("jira.detail.stale", e, Tone::Bad)))
                .child(header)
                .children(transitions_error)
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

impl Render for IssueView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .child(self.body(cx))
    }
}
