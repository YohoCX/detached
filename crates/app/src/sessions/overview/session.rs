use std::collections::{HashMap, HashSet};

use detached_core::types::{PipelineStatus, RepoInfo};
use gpui_kit::base::{ObservedElement, TestSupportExt};
use gpui_kit::component::input::InputState;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, EntityId, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Role, Stateful, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};
use kernel::{
    calls::ScopeId, proc as procs, repo::Repo, resource::Interest, workset, workspace::Workspace,
};

use super::{
    NamedOverview, Overview, PendingBoardFocus, activity, board, chats, overlaps, room, screens,
    section_label, status, worktree_problems,
};
use crate::chat;
use crate::repos::status::CheckoutStatus;
use ui::key_hints::HintClick;
use ui::theme::{mono, room as room_size, segment};
use ui::{self, Signal, radius, space, text, theme, tree};

pub(super) struct SessionData {
    pub scope_id: ScopeId,
    pub session_id: String,
    pub chats: Vec<chat::SessionChat>,
    pub snap: board::Snapshot,
    pub waiting: Vec<AnyElement>,
    pub extra_running: Vec<AnyElement>,
    pub start: bool,
}

pub(super) struct RoomCounts {
    pub changed: usize,
    pub docs: usize,
    pub running_procs: usize,
    pub findings: usize,
    pub ci_failed: bool,
    pub ci_running: bool,
    pub ci_passed: bool,
}

pub(super) struct MissionColumn<'a> {
    pub session_name: &'a str,
    pub scope_id: &'a ScopeId,
    pub repos: &'a [RepoInfo],
    pub snap: &'a board::Snapshot,
    pub selected: Option<(usize, usize)>,
    pub chats: Vec<chat::SessionChat>,
    pub turns: &'a [room::SessionTurn],
    pub group: &'a room::SessionGroup,
    pub waiting: Vec<AnyElement>,
    pub extra_running: Vec<AnyElement>,
    pub commits_count: usize,
    pub commits_el: Option<AnyElement>,
}

impl Overview {
    /// Points the board at the conductor another view asked for.
    pub(super) fn take_pending_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let named = self
            .named
            .get_or_insert_with(|| NamedOverview::new(window, cx));
        if !cx
            .try_global::<PendingBoardFocus>()
            .is_some_and(|p| p.scope == named.scope && p.session == named.session)
        {
            return;
        }
        let pending = cx.remove_global::<PendingBoardFocus>();
        let (scope, session) = (named.scope.clone(), named.session.clone());
        let chats = chat::chats_of(&scope, &session, cx);
        named
            .board
            .focus_from_action(pending.conductor, &scope, &session, &chats, cx);
        let focus = self.focus.clone();
        window.defer(cx, move |window, cx| window.focus(&focus, cx));
    }

    pub(super) fn sync_session(
        &mut self,
        repos: &[RepoInfo],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<SessionData> {
        self.named
            .get_or_insert_with(|| NamedOverview::new(window, cx));
        let has_repos = !repos.is_empty();

        let (scope_id, session_id) = {
            let named = self.named.as_mut()?;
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
        let (snap, mut waiting, extra_running) = {
            let named = self.named.as_mut()?;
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

        Some(SessionData {
            scope_id,
            session_id,
            chats,
            snap,
            waiting,
            extra_running,
            start,
        })
    }
}

pub(super) fn mission_column(
    named: &NamedOverview,
    col: MissionColumn<'_>,
    cx: &Context<Overview>,
) -> ObservedElement<Stateful<Div>> {
    let mission = named.mission.loaded(cx).and_then(|r| r.value.as_ref());
    let has_group = !col.group.messages.is_empty()
        || !col.group.watches.is_empty()
        || !col.group.plans.is_empty();

    let mission_el = board::mission_block(col.session_name, mission, cx);
    let conductor_el = board::conductor_summary(
        col.scope_id,
        &col.chats,
        col.snap,
        col.selected,
        col.group.watches.len(),
        col.group.inbox_total,
        cx,
    );
    let task_list = named.tasks.list(cx);
    let (task_workers, unmatched_workers) =
        board::partition_rail_workers(col.scope_id, col.snap, &task_list, cx);
    let tasks_el = named.tasks.render(&task_list, &task_workers, cx);
    let workers_el = board::workers_section(
        &unmatched_workers,
        col.extra_running,
        named.rail_done_open,
        cx,
    );
    let repos_el = status::compact_block(
        col.repos,
        named.activity.monitors(),
        &task_list,
        &col.group.plans,
        cx,
    );
    let details_el = details_section(
        named,
        col.chats,
        col.turns,
        col.commits_count,
        col.commits_el,
        cx,
    );

    div()
        .id("room.left")
        .test_support()
        .flex()
        .flex_col()
        .min_w_0()
        .p(space::MD)
        .gap(space::SM)
        .child(mission_el)
        .children(conductor_el)
        .child(tasks_el)
        .when(!col.waiting.is_empty(), |d| {
            d.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space::XS)
                    .child(section_label("overview.needsYou", "Needs you", cx))
                    .children(col.waiting),
            )
        })
        .children(overlaps_section(named, cx))
        .children(workers_el)
        .when(has_group, |d| d.child(room::group_section(col.group, cx)))
        .children(repos_el)
        .child(details_el)
}

pub(super) fn left_column(
    named: &NamedOverview,
    column: ObservedElement<Stateful<Div>>,
    cx: &Context<Overview>,
) -> AnyElement {
    let t = theme(cx);
    let narrow = named.narrow;
    let prompt_bar = prompt_bar(&named.prompt, cx);

    div()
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
        .child(column.when(!narrow, |d| d.flex_1().min_h_0().overflow_y_scroll()))
        .child(prompt_bar)
        .into_any_element()
}

fn prompt_bar(prompt: &Entity<InputState>, cx: &Context<Overview>) -> AnyElement {
    let t = theme(cx);
    div()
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
                .child(ui::input(prompt, cx).id("room.prompt.input")),
        )
        .child(
            ui::primary_button("room.prompt.send", "Send", cx)
                .test_support()
                .h(segment::height())
                .on_hint_click(cx.listener(|this, _, w, cx| this.send_quick_prompt(w, cx))),
        )
        .into_any_element()
}

fn overlaps_section(named: &NamedOverview, cx: &Context<Overview>) -> Option<AnyElement> {
    let overlaps = named.overlaps.as_ref().and_then(|i| i.loaded(cx))?;
    if let Some(error) = &overlaps.error {
        return Some(
            div()
                .text_color(theme(cx).warning)
                .child(format!("Could not check worktree overlap · {error}"))
                .into_any_element(),
        );
    }
    let rows = overlaps.value.as_deref().unwrap_or_default();
    overlaps::block(rows, named.overlaps_open, &named.overlap_files, cx)
}

pub(super) fn room_counts(
    repos: &[RepoInfo],
    scope_id: &ScopeId,
    monitors: &HashMap<String, activity::MonitoredRepo>,
    findings: usize,
    cx: &App,
) -> RoomCounts {
    let mut counts = RoomCounts {
        changed: 0,
        docs: 0,
        running_procs: 0,
        findings,
        ci_failed: false,
        ci_running: false,
        ci_passed: false,
    };
    for r in repos {
        if let Some(st) = Repo::get(cx, &r.path).and_then(Repo::status) {
            counts.changed += st.changes.len();
            counts.docs += st
                .changes
                .iter()
                .filter(|c| kit::markdown::is_markdown(&c.path))
                .count();
        }
        counts.running_procs += procs::runs_in(cx, scope_id, &r.path)
            .filter(|p| p.read(cx).running())
            .count();
        if let Some(p) = monitors
            .get(&r.path)
            .and_then(|m| m.latest(cx))
            .filter(|res| res.error.is_none())
            .and_then(|res| res.value.as_ref()?.first())
        {
            match p.status {
                PipelineStatus::Failed => counts.ci_failed = true,
                PipelineStatus::Running | PipelineStatus::Pending => counts.ci_running = true,
                PipelineStatus::Success => counts.ci_passed = true,
                _ => {}
            }
        }
    }
    counts
}

pub(super) fn room_chips(counts: &RoomCounts, cx: &App) -> AnyElement {
    let changes_label = if counts.changed > 0 {
        format!("{} changed", counts.changed)
    } else {
        "Changes".into()
    };
    let preview_label = if counts.docs > 0 {
        format!(
            "{} {}",
            counts.docs,
            if counts.docs == 1 { "doc" } else { "docs" }
        )
    } else {
        "Preview".into()
    };
    let (council_label, council_signal) = if counts.findings > 0 {
        (
            format!(
                "{} {}",
                counts.findings,
                if counts.findings == 1 {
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
    let (ci_label, ci_signal) = if counts.ci_failed {
        ("CI ✗".into(), Some(Signal::Fail))
    } else if counts.ci_running {
        ("CI …".into(), Some(Signal::Pulse))
    } else if counts.ci_passed {
        ("CI ✓".into(), Some(Signal::Ready))
    } else {
        ("CI".into(), None)
    };
    let procs_label = if counts.running_procs > 0 {
        format!("{} running", counts.running_procs)
    } else {
        "Processes".into()
    };

    div()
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
            (counts.changed > 0).then_some(Signal::Wait),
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
            (counts.running_procs > 0).then_some(Signal::Ready),
            cx,
        ))
        .into_any_element()
}

pub(super) fn room_header(total_cards: usize, counts: &RoomCounts, cx: &App) -> AnyElement {
    let t = theme(cx);
    ui::band(div(), cx)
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
                            "{total_cards} {}",
                            if total_cards == 1 {
                                "worker"
                            } else {
                                "workers"
                            }
                        )),
                ),
        )
        .child(room_chips(counts, cx))
        .into_any_element()
}

fn details_section(
    named: &NamedOverview,
    chats: Vec<chat::SessionChat>,
    turns: &[room::SessionTurn],
    commits_count: usize,
    commits_el: Option<AnyElement>,
    cx: &Context<Overview>,
) -> AnyElement {
    let t = theme(cx);
    let details_open = named.details_open;
    let chats_count = chats.len();
    let turns_count = turns.len();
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

    div()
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
                turns,
                &named.expanded_turns,
                &named.expanded_chats,
                cx,
            ))
            .children(commits_el)
        })
        .into_any_element()
}
