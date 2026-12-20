mod activity;
mod board;
mod changes;
mod chats;
mod checkouts;
mod overlaps;
mod room;
mod screens;
mod status;
mod tasks;

pub(super) use screens::{
    toggle_changes, toggle_ci, toggle_council, toggle_preview, toggle_processes,
};

use std::collections::HashSet;

use detached_core::sessions::{MAIN, MemberState, Overlap, Workset};
use detached_core::types::{FileChange, PipelineStatus, RepoStatus};
use gpui_kit::base::{ElementExt, TestSupportExt};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, Entity, EntityId, FocusHandle, FontWeight,
    Global, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, Role,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window, div,
    prelude::FluentBuilder,
};
use kernel::{
    activity::Activity, doc::Doc, proc as procs, repo::Repo, resource::Interest,
    session::PromptState, waiting::Waiting, workset, workspace::Workspace,
};

use crate::dock::{self, DocKind};
use crate::files::{DiffDoc, Side, show_diff};
use crate::repos::status::CheckoutStatus;
use crate::{actions, chat, search, shell, util};
use ui::key_hints::HintClick;
use ui::menu::ContextMenu;
use ui::theme::{mono, room as room_size, segment};
use ui::{self, Signal, radius, space, text, theme, tree};

use activity::OverviewActivity;

pub(super) struct OverviewDoc;

struct PendingBoardFocus {
    scope: kernel::calls::ScopeId,
    session: String,
    conductor: Option<String>,
}

impl Global for PendingBoardFocus {}

pub(super) fn focus_workers(window: &mut Window, cx: &mut App) {
    let w = Workspace::get(cx);
    let (session, conductor) = match w.shown() {
        Some(Doc::Chat { repo, n }) => chat::find(repo, *n, cx).map_or((None, None), |c| {
            let chat = c.read(cx);
            (
                chat.owner().map(|(_, id)| id.to_owned()),
                board::conductor_for_chat(chat, cx),
            )
        }),
        _ => (None, None),
    };
    open_workers(session, conductor, window, cx);
}

pub(crate) fn open_workers_for_chat(chat: &Entity<chat::Chat>, window: &mut Window, cx: &mut App) {
    let (session, conductor) = {
        let c = chat.read(cx);
        (
            c.owner().map(|(_, id)| id.to_owned()),
            board::conductor_for_chat(c, cx),
        )
    };
    open_workers(session, conductor, window, cx);
}

pub(crate) fn open_workers(
    session: Option<String>,
    conductor: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let w = Workspace::get(cx);
    let target = session.unwrap_or_else(|| w.session_id().to_owned());
    let tab_only = w.sessions().iter().any(|s| s.id == target && s.tab_only());
    if target == MAIN || tab_only {
        kernel::activity::say("Open a session to view the workers board", false, cx);
        return;
    }
    let scope = w.scope().id().clone();
    shell::close_overlay(window, cx);
    cx.set_global(PendingBoardFocus {
        scope,
        session: target.clone(),
        conductor,
    });
    super::open_room(&target, window, cx);
    cx.refresh_windows();
}

pub(crate) fn open_review(session: &str, window: &mut Window, cx: &mut App) {
    super::select(session, window, cx);
    let w = Workspace::get(cx);
    if w.id().is_some() && w.session_id() == session {
        dock::open_doc(Doc::SessionOverview, true, window, cx);
        screens::open_changes(window, cx);
        cx.refresh_windows();
    }
}

impl DocKind for OverviewDoc {
    fn view(&self, _: &mut Doc, _: bool, _: &mut Window, cx: &mut App) -> AnyView {
        cx.new(|cx| Overview {
            focus: cx.focus_handle(),
            toggled: HashSet::new(),
            clean_expanded: false,
            checkout_compact: false,
            named: None,
            _workspace: Workspace::observe(cx, |this: &mut Overview, cx| {
                let ws = Workspace::get(cx);
                if this
                    .named
                    .as_ref()
                    .is_some_and(|n| ws.session_id() != n.session || ws.scope().id() != &n.scope)
                {
                    this.named = None;
                }
                cx.notify();
            }),
            _activity: cx.observe(&Activity::global(cx), |_, _, cx| cx.notify()),
            _waiting: cx.observe(&Waiting::global(cx), |_, _, cx| cx.notify()),
        })
        .into()
    }

    fn activated(&self, view: &AnyView, window: &mut Window, cx: &mut App) {
        let view = view.clone();
        window.defer(cx, move |window, cx| {
            if let Ok(overview) = view.downcast::<Overview>() {
                let focus = overview.read(cx).focus.clone();
                window.focus(&focus, cx);
            }
        });
    }

    fn id(&self, _: &Doc) -> SharedString {
        "doc.session-overview".into()
    }

    fn category(&self, _: &Doc) -> &'static str {
        "code"
    }

    fn title(&self, _: &Doc, _: Option<&AnyView>, cx: &App) -> SharedString {
        if Workspace::get(cx).session_id() == MAIN {
            "Checkouts".into()
        } else {
            "Session room".into()
        }
    }
}

struct Overview {
    focus: FocusHandle,
    clean_expanded: bool,
    checkout_compact: bool,
    toggled: HashSet<String>,
    named: Option<NamedOverview>,
    _workspace: Subscription,
    _activity: Subscription,
    _waiting: Subscription,
}

struct NamedOverview {
    scope: kernel::calls::ScopeId,
    session: String,
    narrow: bool,
    board_narrow: bool,
    details_open: bool,
    rail_done_open: bool,
    board: board::State,
    mission: Interest<workset::MissionView>,
    expanded_turns: HashSet<(EntityId, (usize, usize))>,
    expanded_chats: HashSet<EntityId>,
    prompt: Entity<InputState>,
    quick_prompt: Option<(String, String, Task<()>)>,
    _prompt_sub: Subscription,
    tasks: tasks::TaskList,
    activity: OverviewActivity,
    overlaps: Option<Interest<Vec<Overlap>>>,
    overlaps_open: bool,
    overlap_files: HashSet<(String, String)>,
}

impl NamedOverview {
    fn new(window: &mut Window, cx: &mut Context<Overview>) -> Self {
        let prompt = cx.new(|cx| InputState::new(window, cx).placeholder("Message session chat…"));
        let _prompt_sub = cx.subscribe_in(&prompt, window, |this, _, e: &InputEvent, w, cx| {
            if matches!(e, InputEvent::PressEnter { .. }) {
                this.send_quick_prompt(w, cx);
            }
        });
        let ws = Workspace::get(cx);
        let scope = ws.scope().clone();
        let session = ws.session_id().to_string();
        let mission = Interest::view(workset::mission(cx, scope.clone(), &session), cx);
        Self {
            scope: scope.id().clone(),
            session,
            narrow: false,
            board_narrow: false,
            details_open: false,
            rail_done_open: false,
            board: board::State::default(),
            mission,
            expanded_turns: HashSet::new(),
            expanded_chats: HashSet::new(),
            prompt,
            quick_prompt: None,
            _prompt_sub,
            tasks: tasks::TaskList::new(window, cx),
            activity: OverviewActivity::new(cx),
            overlaps: None,
            overlaps_open: false,
            overlap_files: HashSet::new(),
        }
    }
}

impl Render for Overview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if Workspace::get(cx).session_id() == MAIN {
            let body = self.checkouts(window, cx);
            div()
                .id("session.overview")
                .test_support()
                .size_full()
                .min_w_0()
                .overflow_y_scroll()
                .text_size(text::heading())
                .p(space::LG)
                .child(body)
        } else {
            let body = self.session(window, cx);
            div()
                .id("session.overview")
                .test_support()
                .flex()
                .flex_col()
                .size_full()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .child(body)
        }
    }
}

impl Overview {
    pub(super) fn toggle_turn_files(
        &mut self,
        key: (EntityId, (usize, usize)),
        cx: &mut Context<Self>,
    ) {
        if let Some(named) = self.named.as_mut() {
            if !named.expanded_turns.remove(&key) {
                named.expanded_turns.insert(key);
            }
            cx.notify();
        }
    }

    fn send_quick_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(named) = self.named.as_mut() else {
            return;
        };
        let text = named.prompt.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        if !named.scope.is_local() {
            let w = Workspace::get(cx);
            let scope = w.scope();
            if scope.id() != &named.scope
                || !scope.is_connected()
                || named
                    .quick_prompt
                    .as_ref()
                    .is_some_and(|(_, _, task)| !task.is_ready())
            {
                return;
            }
            let run = chat::session_primary(cx).map(|(_, _, chat)| chat);
            let receipt = named
                .quick_prompt
                .as_ref()
                .filter(|(sent, _, _)| sent == &text)
                .map_or_else(detached_core::backend::random, |(_, id, _)| id.clone());
            let job = chat::send_to_host_session(
                scope.clone(),
                named.session.clone(),
                run,
                receipt.clone(),
                text.clone(),
                cx,
            );
            let sent = text.clone();
            let input = named.prompt.clone();
            let task = cx.spawn_in(window, async move |this, cx| {
                let result = job.await;
                this.update_in(cx, |this, window, cx| {
                    if let Some(named) = this.named.as_mut().filter(|n| n.prompt == input) {
                        match result {
                            Ok((chat, PromptState::Sent)) => {
                                named.quick_prompt = None;
                                if input.read(cx).value().trim() == sent {
                                    input.update(cx, |i, cx| i.set_value("", window, cx));
                                }
                                chat::show_chat(&chat, cx);
                            }
                            Ok((_, PromptState::Unconfirmed)) => {
                                named.quick_prompt = None;
                                let msg = "The host could not confirm prompt delivery";
                                kernel::activity::say(msg, true, cx);
                            }
                            Ok(_) => {
                                named.quick_prompt = None;
                                kernel::activity::say("The host returned the prompt", true, cx);
                            }
                            Err(e) => kernel::activity::say(e.to_string(), true, cx),
                        }
                        cx.notify();
                    }
                })
                .ok();
            });
            named.quick_prompt = Some((text, receipt, task));
            return;
        }
        named
            .prompt
            .update(cx, |input, cx| input.set_value("", window, cx));
        if let Some((.., chat_entity)) = chat::ensure_session_chat(cx) {
            chat_entity.update(cx, |c, cx| c.send(text, cx));
            chat::show_chat(&chat_entity, cx);
        }
    }

    fn session(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.named.is_none() {
            self.named = Some(NamedOverview::new(window, cx));
        }
        let repos = Workspace::get(cx).session_repos().to_vec();
        let has_repos = !repos.is_empty();

        let (scope_id, session_id) = {
            let Some(named) = self.named.as_mut() else {
                return div().into_any_element();
            };
            if has_repos {
                let resource = workset::overlaps(cx, &named.session);
                if named
                    .overlaps
                    .as_ref()
                    .is_none_or(|i| i.resource() != &resource)
                {
                    named.overlaps = Some(Interest::shared_view(resource, cx));
                }
            } else {
                named.overlaps = None;
            }
            (named.scope.clone(), named.session.clone())
        };

        let chats = chat::chats_of(&scope_id, &session_id, cx);
        let pending = cx
            .try_global::<PendingBoardFocus>()
            .is_some_and(|p| p.scope == scope_id && p.session == session_id)
            .then(|| cx.remove_global::<PendingBoardFocus>());
        if let Some(pending) = pending {
            if let Some(named) = self.named.as_mut() {
                named.board.focus_from_action(
                    pending.conductor,
                    &scope_id,
                    &session_id,
                    &chats,
                    cx,
                );
            }
            let focus = self.focus.clone();
            window.defer(cx, move |window, cx| window.focus(&focus, cx));
        }

        let (snap, mut waiting, extra_running) = {
            let Some(named) = self.named.as_mut() else {
                return div().into_any_element();
            };
            let snap = board::Snapshot::build(&scope_id, &session_id, &chats, &named.board, cx);
            named.board.observe(&snap, cx);
            let conductors: HashSet<EntityId> = snap
                .conductors
                .iter()
                .filter_map(|c| c.tab.chat.as_ref().map(|e| e.entity_id()))
                .collect();
            let (waiting, extra_running) = named.activity.rows(&conductors, cx);
            (snap, waiting, extra_running)
        };

        let w = Workspace::get(cx);
        let session_name = w.session_name().to_owned();
        if let Some(set) = w.sessions().iter().find(|s| s.id == w.session_id())
            && let Some(row) = worktree_problems(set, cx)
        {
            waiting.push(row);
        }
        let clean = has_repos
            && repos.iter().all(|r| {
                CheckoutStatus::read(&r.path, cx)
                    .checked()
                    .is_some_and(|s| s.changes.is_empty() && s.in_progress.is_none())
            });
        let conductor_active = snap
            .conductors
            .iter()
            .any(|c| matches!(c.state(cx), chat::State::Working | chat::State::Waiting));
        let start = clean
            && !conductor_active
            && waiting.is_empty()
            && extra_running.is_empty()
            && snap.total_cards == 0;

        let turns = room::session_turns(cx);
        let group = room::session_group(cx);
        let Some(named) = self.named.as_ref() else {
            return div().into_any_element();
        };
        let selected = snap.resolve(&named.board, cx);
        let commits = room::session_commits(&repos, named.activity.monitors(), cx);
        let findings_count =
            room::session_council_finding_count(&repos, &session_id, named.activity.monitors(), cx);
        let commits_el = named
            .details_open
            .then(|| room::commits_section(&commits, repos.len() > 1, window, cx));

        let mut changed_count = 0usize;
        let mut docs_count = 0usize;
        let mut running_procs = 0usize;
        let mut ci_failed = false;
        let mut ci_running = false;
        let mut ci_passed = false;
        for r in &repos {
            if let Some(st) = Repo::get(cx, &r.path).and_then(Repo::status) {
                changed_count += st.changes.len();
                docs_count += st
                    .changes
                    .iter()
                    .filter(|c| render::is_markdown(&c.path))
                    .count();
            }
            running_procs += procs::runs_in(cx, &scope_id, &r.path)
                .filter(|p| p.read(cx).running())
                .count();
            if let Some(p) = named
                .activity
                .monitors()
                .get(&r.path)
                .and_then(|m| m.latest(cx))
                .filter(|res| res.error.is_none())
                .and_then(|res| res.value.as_ref()?.first())
            {
                match p.status {
                    PipelineStatus::Failed => ci_failed = true,
                    PipelineStatus::Running | PipelineStatus::Pending => ci_running = true,
                    PipelineStatus::Success => ci_passed = true,
                    _ => {}
                }
            }
        }
        let changes_label = if changed_count > 0 {
            format!("{changed_count} changed")
        } else {
            "Changes".into()
        };
        let preview_label = if docs_count > 0 {
            format!(
                "{docs_count} {}",
                if docs_count == 1 { "doc" } else { "docs" }
            )
        } else {
            "Preview".into()
        };
        let (council_label, council_signal) = if findings_count > 0 {
            (
                format!(
                    "{findings_count} {}",
                    if findings_count == 1 {
                        "finding"
                    } else {
                        "findings"
                    }
                ),
                Some(Signal::Wait),
            )
        } else {
            ("Council".into(), None)
        };
        let (ci_label, ci_signal) = if ci_failed {
            ("CI ✗".into(), Some(Signal::Fail))
        } else if ci_running {
            ("CI …".into(), Some(Signal::Pulse))
        } else if ci_passed {
            ("CI ✓".into(), Some(Signal::Ready))
        } else {
            ("CI".into(), None)
        };
        let procs_label = if running_procs > 0 {
            format!("{running_procs} running")
        } else {
            "Processes".into()
        };

        let t = theme(cx);
        let overlaps = named.overlaps.as_ref().and_then(|i| i.loaded(cx));
        let mission = named.mission.loaded(cx).and_then(|r| r.value.as_ref());
        let narrow = named.narrow;
        let stacked = narrow || named.board_narrow;
        let details_open = named.details_open;
        let done_expanded = named.board.done_expanded;
        let turns_count = turns.len();
        let chats_count = chats.len();
        let commits_count = commits.len();
        let details_meta = format!(
            "{chats_count} {} · {turns_count} {} · {commits_count} {}",
            if chats_count == 1 { "chat" } else { "chats" },
            if turns_count == 1 { "turn" } else { "turns" },
            if commits_count == 1 {
                "commit"
            } else {
                "commits"
            },
        );
        let has_group =
            !group.messages.is_empty() || !group.watches.is_empty() || !group.plans.is_empty();

        let chips = div()
            .id("room.chips")
            .test_support()
            .flex()
            .flex_wrap()
            .min_w_0()
            .max_w_full()
            .items_center()
            .gap(space::XS)
            .child(screens::count_chip(
                "room.chip.changes",
                "panel.changes",
                changes_label,
                (changed_count > 0).then_some(Signal::Wait),
                cx,
            ))
            .child(screens::count_chip(
                "room.chip.preview",
                "room.preview",
                preview_label,
                None,
                cx,
            ))
            .child(screens::count_chip(
                "room.chip.council",
                "room.council",
                council_label,
                council_signal,
                cx,
            ))
            .child(screens::count_chip(
                "room.chip.ci",
                "room.ci",
                ci_label,
                ci_signal,
                cx,
            ))
            .child(screens::count_chip(
                "room.chip.processes",
                "room.processes",
                procs_label,
                (running_procs > 0).then_some(Signal::Ready),
                cx,
            ));

        let room_head = ui::band(div(), cx)
            .flex()
            .flex_none()
            .flex_wrap()
            .min_w_0()
            .items_center()
            .justify_between()
            .gap(space::SM)
            .min_h(room_size::band())
            .px(space::LG)
            .py(space::XS)
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(space::SM)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(text::small())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child("Conductor"),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(format!(
                                "{} {}",
                                snap.total_cards,
                                if snap.total_cards == 1 {
                                    "worker"
                                } else {
                                    "workers"
                                }
                            )),
                    ),
            )
            .child(chips);

        let mission_el = board::mission_block(&session_name, mission, cx);
        let conductor_el = board::conductor_summary(
            &scope_id,
            &chats,
            &snap,
            selected,
            group.watches.len(),
            group.inbox_total,
            cx,
        );
        let task_list = named.tasks.list(cx);
        let (task_workers, unmatched_workers) =
            board::partition_rail_workers(&scope_id, &snap, &task_list, cx);
        let tasks_el = named.tasks.render(&task_list, &task_workers, cx);
        let workers_el =
            board::workers_section(&unmatched_workers, extra_running, named.rail_done_open, cx);
        let repos_el = status::compact_block(
            &repos,
            named.activity.monitors(),
            &task_list,
            &group.plans,
            cx,
        );
        let details_section = div()
            .id("room.details")
            .test_support()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(space::SM)
            .pt(space::SM)
            .border_t_1()
            .border_color(t.line)
            .child(
                ui::pressable("room.details.toggle")
                    .test_support()
                    .role(Role::Button)
                    .tab_index(0)
                    .aria_label("Chats, turns & commits")
                    .aria_expanded(details_open)
                    .w_full()
                    .min_w_0()
                    .justify_between()
                    .gap(space::SM)
                    .py(space::XS)
                    .rounded(radius::ITEM)
                    .hover(|s| s.bg(t.hover))
                    .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
                    .on_hint_click(cx.listener(|this, _, _, cx| {
                        if let Some(named) = this.named.as_mut() {
                            named.details_open = !named.details_open;
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap(space::XS)
                            .child(tree::chevron(details_open))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(text::label())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.muted)
                                    .child("CHATS, TURNS & COMMITS"),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(details_meta),
                    ),
            )
            .when(details_open, |d| {
                d.child(chats::block(
                    chats,
                    &turns,
                    &named.expanded_turns,
                    &named.expanded_chats,
                    cx,
                ))
                .children(commits_el)
            });

        let left_body = div()
            .id("room.left")
            .test_support()
            .flex()
            .flex_col()
            .min_w_0()
            .when(!narrow, |d| d.flex_1().min_h_0().overflow_y_scroll())
            .p(space::MD)
            .gap(space::SM)
            .child(mission_el)
            .children(conductor_el)
            .child(tasks_el)
            .when(!waiting.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(space::XS)
                        .child(section_label("overview.needsYou", "Needs you", cx))
                        .children(waiting),
                )
            })
            .when_some(overlaps, |d, overlaps| {
                if let Some(error) = &overlaps.error {
                    return d.child(
                        div()
                            .text_color(theme(cx).warning)
                            .child(format!("Could not check worktree overlap · {error}")),
                    );
                }
                let rows = overlaps.value.as_deref().unwrap_or_default();
                d.children(overlaps::block(
                    rows,
                    named.overlaps_open,
                    &named.overlap_files,
                    cx,
                ))
            })
            .children(workers_el)
            .when(has_group, |d| d.child(room::group_section(&group, cx)))
            .children(repos_el)
            .child(details_section)
            .when(start, |d| d.child(start_actions(cx)));

        let prompt_bar = div()
            .id("room.prompt")
            .test_support()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::SM)
            .p(space::MD)
            .border_t_1()
            .border_color(t.line)
            .bg(t.card)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    window.focus(&this.focus, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(ui::input(&named.prompt, cx).id("room.prompt.input")),
            )
            .child(
                ui::primary_button("room.prompt.send", "Send", cx)
                    .test_support()
                    .h(segment::height())
                    .on_hint_click(cx.listener(|this, _, w, cx| this.send_quick_prompt(w, cx))),
            );

        let left_col = div()
            .id("room.leftCol")
            .test_support()
            .flex()
            .flex_col()
            .min_w_0()
            .when(!narrow, |d| {
                d.flex_none()
                    .w(room_size::LEFT)
                    .h_full()
                    .min_h_0()
                    .border_r_1()
                    .border_color(t.line)
            })
            .when(narrow, |d| {
                d.flex_none().w_full().border_b_1().border_color(t.line)
            })
            .child(left_body)
            .child(prompt_bar);

        let board_col = board::board_view(&snap, selected, narrow, stacked, done_expanded, cx);

        let body = if narrow {
            div()
                .id("room.scroll")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .overflow_y_scroll()
                .child(left_col)
                .child(board_col)
        } else {
            div()
                .id("room.split")
                .flex()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .overflow_hidden()
                .child(left_col)
                .child(board_col)
        };

        let room_this = cx.weak_entity();
        div()
            .id("session.room")
            .test_support()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(board::handle_key))
            .flex()
            .flex_col()
            .flex_1()
            .size_full()
            .min_w_0()
            .min_h_0()
            .on_prepaint(move |bounds, window, cx| {
                let next_narrow = bounds.size.width < room_size::TWO_COL;
                window.defer(cx, move |_, cx| {
                    let _ = room_this.update(cx, |this, cx| {
                        if let Some(named) = this.named.as_mut()
                            && named.narrow != next_narrow
                        {
                            named.narrow = next_narrow;
                            cx.notify();
                        }
                    });
                });
            })
            .child(room_head)
            .child(body)
            .into_any_element()
    }
}

fn worktree_problems(set: &Workset, cx: &App) -> Option<AnyElement> {
    let workspace = Workspace::get(cx);
    let gone = set.worktrees_gone();
    let mut problem_repos = Vec::new();
    let labels = set
        .members
        .iter()
        .filter(|m| m.state != MemberState::Ready)
        .map(|m| {
            problem_repos.push(m.repo.clone());
            let name = workspace.name_of(&m.repo);
            let name = if name == m.repo {
                util::folder_name(name)
            } else {
                name
            };
            let state = if m.state.is_gone() {
                "Worktree removed"
            } else {
                m.state.label()
            };
            format!("{name} · {state}")
        })
        .collect::<Vec<_>>();
    if labels.is_empty() {
        return None;
    }
    let archive_id = set.id.clone();
    let drop_id = set.id.clone();
    let set = set.clone();
    Some(
        ui::card(div(), cx)
            .id("overview.worktreeState")
            .test_support()
            .aria_label(if gone {
                "Worktree removed"
            } else {
                "Checkout problem"
            })
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space::MD)
            .p(space::MD)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(text::small())
                    .text_color(if gone {
                        theme(cx).muted
                    } else {
                        theme(cx).wait
                    })
                    .when(gone, |d| {
                        d.child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme(cx).fg)
                                .child("Worktree removed"),
                        )
                    })
                    .children(labels.into_iter().map(|label| div().child(label))),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(space::XS)
                    .child(
                        ui::quiet_button("overview.archiveSession", "Archive session", cx)
                            .test_support()
                            .h(segment::height())
                            .on_hint_click(move |_, _, cx| {
                                super::provision::archive_now(archive_id.clone(), cx);
                            }),
                    )
                    .child(
                        ui::button("overview.dropMember", "Drop from session", cx)
                            .test_support()
                            .h(segment::height())
                            .on_hint_click(move |_, _, cx| {
                                super::provision::drop_members_now(
                                    drop_id.clone(),
                                    problem_repos.clone(),
                                    cx,
                                );
                            }),
                    )
                    .child(
                        ui::button("overview.provision", "Worktree details…", cx)
                            .test_support()
                            .h(segment::height())
                            .on_hint_click(move |_, w, cx| {
                                super::provision::recover(set.clone(), w, cx)
                            }),
                    ),
            )
            .into_any_element(),
    )
}

fn start_actions(cx: &App) -> impl IntoElement + use<> {
    div()
        .id("overview.start")
        .test_support()
        .flex()
        .flex_wrap()
        .gap(space::SM)
        .child(
            ui::quiet_button("overview.chat", "New chat", cx)
                .test_support()
                .on_hint_click(|_, _, cx| crate::chat::new_session_chat(cx)),
        )
        .child(
            ui::button("overview.openFile", "Open a file…", cx)
                .test_support()
                .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "file.goto")),
        )
        .child(
            ui::button("overview.terminal", "Terminal", cx)
                .test_support()
                .on_hint_click(|_, w, cx| {
                    search::choose_checkout(
                        "Choose checkout for terminal",
                        |repo, w, cx| {
                            crate::terminal::open_tab(repo, w, cx);
                        },
                        w,
                        cx,
                    )
                }),
        )
}

struct ActionFocus {
    handle: FocusHandle,
    _subs: [Subscription; 2],
}

pub(super) fn action_focus(
    key: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) -> (FocusHandle, bool) {
    let state = window.use_keyed_state(key.into(), cx, |window, cx| {
        let handle = cx.focus_handle().tab_index(0).tab_stop(true);
        let subs = [
            cx.on_focus_in(&handle, window, |_, window, cx| {
                window.refresh();
                cx.notify();
            }),
            cx.on_focus_out(&handle, window, |_, _, window, cx| {
                window.refresh();
                cx.notify();
            }),
        ];
        ActionFocus {
            handle,
            _subs: subs,
        }
    });
    let handle = state.read(cx).handle.clone();
    let focused = handle.is_focused(window);
    (handle, focused)
}

pub(super) fn section_label<L: Into<SharedString>>(
    id: &'static str,
    label: L,
    cx: &App,
) -> impl IntoElement + use<L> {
    let label: SharedString = label.into();
    div()
        .id(id)
        .test_support()
        .aria_label(label.clone())
        .min_w_0()
        .truncate()
        .text_size(text::label())
        .text_color(theme(cx).muted)
        .font_weight(FontWeight::SEMIBOLD)
        .child(label.to_uppercase())
}

fn heading(id: &'static str, label: &'static str, cx: &App) -> impl IntoElement + use<> {
    div()
        .id(id)
        .test_support()
        .aria_label(label)
        .flex_none()
        .text_size(text::page())
        .text_color(theme(cx).fg)
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

fn sync_line(s: &RepoStatus) -> Option<String> {
    s.head.as_ref()?;
    let upstream = s.upstream.as_deref()?;
    if s.upstream_gone {
        return Some(format!("{upstream} is gone"));
    }
    Some(match (s.ahead, s.behind) {
        (0, 0) => format!("Up to date with {upstream}"),
        (ahead, 0) => format!("↑{ahead} ahead of {upstream}"),
        (0, behind) => format!("↓{behind} behind {upstream}"),
        (ahead, behind) => format!("↑{ahead} ↓{behind} diverged from {upstream}"),
    })
}

fn file_row(repo: &str, change: &FileChange, cx: &App) -> impl IntoElement + use<> {
    let t = theme(cx);
    let st = util::status_of(change);
    let diff = DiffDoc {
        repo: repo.into(),
        path: change.path.clone(),
        orig_path: change.orig_path.clone(),
        left: Side::Head,
        right: Side::Worktree,
    };
    let menu_doc = diff.clone();
    let tip = ui::change_tip(&change.path, change.orig_path.as_deref());
    ui::pressable(SharedString::from(format!(
        "overview.file.{repo}/{}",
        change.path
    )))
    .test_support()
    .tab_index(0)
    .role(Role::Button)
    .aria_label(change.path.clone())
    .h(room_size::row())
    .w_full()
    .min_w_0()
    .gap(space::SM)
    .pl(space::XL)
    .pr(space::MD)
    .rounded(radius::BADGE)
    .hover(|d| d.bg(t.hover))
    .focus_visible(|d| d.bg(t.hover).shadow(vec![ui::marker(cx)]))
    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
    .child(ui::status(st, cx))
    .child(ui::change_label(
        &change.path,
        change.orig_path.as_deref(),
        st,
        cx,
    ))
    .on_context_menu(move |cx| crate::files::change_menu(menu_doc.clone(), st, cx))
    .on_hint_click(move |e, w, cx| {
        if e.modifiers().alt {
            dock::open_beside(Doc::Diff(diff.clone()), true, true, w, cx);
        } else {
            show_diff(cx, diff.clone(), false);
        }
    })
}
