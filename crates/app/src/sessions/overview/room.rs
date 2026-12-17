//! Data feeds and views for the Session Room: turn cards (snapshots + restore),
//! Group (inbox + watches), Commits ahead of base, and shared data builders for room screens.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use detached_core::git::snapshot::Skip;
use detached_core::processes::{Agents, Entry as ProcEntry};
use detached_core::types::{FileChange, RepoInfo, Side};
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, Context, Entity, EntityId, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, div,
    prelude::FluentBuilder, relative,
};
use kernel::doc::{DiffDoc, Doc};
use kernel::inbox::{DETACHED, Messages, Watch};
use kernel::proc::{self as procs, State as ProcState};
use kernel::resource::Interest;
use kernel::session::plan_loop::{self, StepView};
use kernel::session::{Back, Item, RestoreAction, State as RunState};
use kernel::workspace::Workspace;

use super::activity::MonitoredRepo;
use super::{Overview, section_label};
use crate::{chat, dock, util};
use ui::key_hints::HintClick;
use ui::theme::{mono, room, segment};
use ui::{self, Signal, radius, space, text, theme};

pub(super) struct TurnSnapshot {
    pub at: (usize, usize),
    pub entry: String,
    pub change: String,
    pub repo: String,
    pub repo_name: String,
    pub start: String,
    pub end: String,
    pub files: Vec<FileChange>,
    pub back: Back,
}

pub(super) struct SessionTurn {
    pub number: usize,
    pub chat: Entity<chat::Chat>,
    pub model: String,
    pub duration: Option<String>,
    pub running: bool,
    pub busy: bool,
    pub summary: String,
    pub snapshots: Vec<TurnSnapshot>,
}

pub(super) fn session_turns(cx: &App) -> Vec<SessionTurn> {
    let w = Workspace::get(cx);
    let Some(ws) = w.id() else {
        return vec![];
    };
    let sid = w.session_id();
    let mut turns = Vec::new();

    for (.., chat_entity) in chat::open(cx) {
        let c = chat_entity.read(cx);
        if !c.owned_by(ws, sid) {
            continue;
        }
        let mut seq = 0usize;
        let default_model = c
            .model
            .as_deref()
            .filter(|m| !m.is_empty() && *m != "default")
            .unwrap_or(c.provider.name)
            .to_string();
        let busy = c.busy(cx);
        let running_now = c
            .current()
            .is_some_and(|s| s.read(cx).state == RunState::Running);
        let live_elapsed = c.current().and_then(|s| s.read(cx).turn_at()).map(|t| {
            format_ms(
                cx.background_executor()
                    .now()
                    .saturating_duration_since(t)
                    .as_millis() as u64,
            )
        });

        let mut cur: Option<SessionTurn> = None;
        for (at, item) in c.feed(cx) {
            match item {
                Item::User(prompt) => {
                    if let Some(prev) = cur.take() {
                        turns.push(prev);
                    }
                    seq += 1;
                    let summary = first_non_empty(prompt).unwrap_or_else(|| "Prompt".into());
                    cur = Some(SessionTurn {
                        number: seq,
                        chat: chat_entity.clone(),
                        model: default_model.clone(),
                        duration: None,
                        running: false,
                        busy,
                        summary,
                        snapshots: Vec::new(),
                    });
                }
                Item::Woken => {
                    if let Some(prev) = cur.take() {
                        turns.push(prev);
                    }
                    seq += 1;
                    cur = Some(SessionTurn {
                        number: seq,
                        chat: chat_entity.clone(),
                        model: default_model.clone(),
                        duration: None,
                        running: false,
                        busy,
                        summary: "Woken on new messages".into(),
                        snapshots: Vec::new(),
                    });
                }
                Item::Text(text) => {
                    if let (Some(t), Some(line)) = (cur.as_mut(), first_non_empty(text)) {
                        t.summary = line;
                    }
                }
                Item::Changes {
                    id,
                    repo: snap_repo,
                    start,
                    end,
                    files,
                    back,
                } => {
                    if let Some(t) = cur.as_mut() {
                        t.snapshots.push(TurnSnapshot {
                            at,
                            entry: c.sessions[at.0].read(cx).entry_id().to_owned(),
                            change: id.clone(),
                            repo: snap_repo.clone(),
                            repo_name: w.name_of(snap_repo).to_string(),
                            start: start.clone(),
                            end: end.clone(),
                            files: files.clone(),
                            back: back.clone(),
                        });
                    }
                }
                Item::End {
                    ms, config, record, ..
                } => {
                    if let Some(mut t) = cur.take() {
                        let metrics = record.as_ref().map(|r| &r.metrics);
                        let model = metrics
                            .and_then(|m| m.model.as_deref())
                            .or(config.model.as_deref());
                        if let Some(m) = model.filter(|m| !m.is_empty()) {
                            t.model = m.to_string();
                        }
                        let ms = metrics.map_or(*ms, |m| m.duration_ms);
                        if ms > 0 {
                            t.duration = Some(format_ms(ms));
                        }
                        turns.push(t);
                    }
                }
                _ => {}
            }
        }
        if let Some(mut t) = cur {
            t.running = running_now;
            if t.running {
                t.duration = live_elapsed;
                if let Some(model) = c
                    .current()
                    .and_then(|s| s.read(cx).turn_metrics())
                    .and_then(|m| m.model.as_ref())
                {
                    t.model = model.clone();
                }
            }
            turns.push(t);
        }
    }

    turns.reverse();
    turns
}

pub(super) struct GroupMessage {
    pub from: String,
    pub to: String,
    pub text: String,
    pub unread: bool,
}

pub(super) struct SessionGroup {
    pub name: Option<String>,
    pub members: Vec<String>,
    pub messages: Vec<GroupMessage>,
    pub inbox_total: usize,
    pub watches: Vec<Watch>,
    pub plans: Vec<StepView>,
}

/// Reads the saved groups and inboxes of the room's conversations.
pub(super) fn session_group(cx: &App) -> SessionGroup {
    let w = Workspace::get(cx);
    let scope = w.scope().id();
    let (Some(ws), Some(inbox)) = (w.id(), Messages::in_scope(scope, cx)) else {
        return SessionGroup {
            name: None,
            members: vec![],
            messages: vec![],
            inbox_total: 0,
            watches: vec![],
            plans: vec![],
        };
    };
    let sid = w.session_id();
    let repo_paths: HashSet<&str> = w.session_repos().iter().map(|r| r.path.as_str()).collect();
    let conv_ids: Vec<String> = chat::open(cx)
        .into_iter()
        .filter(|(.., c)| c.read(cx).owned_by(ws, sid))
        .filter_map(|(.., c)| c.read(cx).conversation(cx).map(String::from))
        .collect();

    let group = conv_ids.iter().find_map(|id| inbox.group(id));
    let mut member_ids: Vec<String> = match group {
        Some(g) => g.members.clone(),
        None => conv_ids.clone(),
    };
    for id in &conv_ids {
        if !member_ids.contains(id) {
            member_ids.push(id.clone());
        }
    }
    let members = member_ids.iter().map(|id| chat::name_of(id, cx)).collect();

    let mut messages = Vec::new();
    for to_id in &member_ids {
        let to_name = chat::name_of(to_id, cx);
        for m in inbox.inbox(to_id) {
            let from = if m.from == DETACHED {
                "Detached".into()
            } else {
                chat::name_of(&m.from, cx)
            };
            messages.push(GroupMessage {
                from,
                to: to_name.clone(),
                text: util::clip(&short_ids(m.text.trim()), 160),
                unread: !m.read,
            });
        }
    }
    let inbox_total = messages.len();
    messages.reverse();
    messages.truncate(8);

    let id_set: HashSet<&str> = member_ids.iter().map(String::as_str).collect();
    let watches = inbox
        .watches()
        .filter(|watch| {
            id_set.contains(watch.watcher.as_str()) || repo_paths.contains(watch.repo.as_str())
        })
        .cloned()
        .collect();

    let mut plans: Vec<_> = plan_loop::plans(scope, cx)
        .filter(|p| p.workset == sid)
        .cloned()
        .collect();
    plans.sort_by(|a, b| a.step.plan.cmp(&b.step.plan));
    SessionGroup {
        name: group.map(|g| g.name.clone()),
        members,
        messages,
        inbox_total,
        watches,
        plans,
    }
}

pub(super) struct SessionCommit {
    pub repo: String,
    pub repo_name: String,
    pub sha: String,
    pub short_sha: String,
    pub subject: String,
    pub time: i64,
}

/// Replaceable seam for F8's fixed-base commits ahead across all repos in the session.
pub(super) fn session_commits(
    repos: &[RepoInfo],
    monitors: &HashMap<String, MonitoredRepo>,
    cx: &App,
) -> Vec<SessionCommit> {
    let mut out = Vec::new();
    for repo in repos {
        let Some(list) = monitors.get(&repo.path).and_then(|m| m.commits(cx)) else {
            continue;
        };
        for c in list {
            let short_sha = c.sha.get(..7).unwrap_or(&c.sha).to_string();
            out.push(SessionCommit {
                repo: repo.path.clone(),
                repo_name: repo.name.clone(),
                sha: c.sha.clone(),
                short_sha,
                subject: c.subject.clone(),
                time: c.time,
            });
        }
    }
    out.sort_by_key(|c| Reverse(c.time));
    out
}

pub(super) fn session_council_finding_count(
    repos: &[RepoInfo],
    session: &str,
    monitors: &HashMap<String, MonitoredRepo>,
    cx: &App,
) -> usize {
    repos
        .iter()
        .filter_map(|repo| Some((repo, monitors.get(&repo.path)?.rounds(cx)?)))
        .map(|(repo, rounds)| rounds.open_finding_count(&repo.path, Some(session), false, cx))
        .sum()
}

pub(super) struct RoomProcess {
    pub repo: String,
    pub repo_name: String,
    pub name: String,
    pub detail: String,
    pub signal: Signal,
    pub state_text: String,
}

pub(super) fn session_processes(
    repos: &[RepoInfo],
    defs: &HashMap<String, Interest<Vec<ProcEntry>>>,
    cx: &App,
) -> Vec<RoomProcess> {
    let mut out = Vec::new();
    let scope = Workspace::get(cx).scope().id();
    for repo in repos {
        let mut seen = HashSet::new();
        if let Some(entries) = defs
            .get(&repo.path)
            .and_then(|i| i.loaded(cx))
            .filter(|r| r.error.is_none())
            .and_then(|r| r.value.as_ref())
        {
            for entry in entries {
                seen.insert(entry.name.clone());
                let run = procs::get_in(cx, scope, &repo.path, &entry.name);
                let (signal, state_text) = match run.as_ref().map(|p| p.read(cx)) {
                    Some(p) => proc_status(p),
                    None => (Signal::Neutral, "stopped".into()),
                };
                let detail = match &entry.def {
                    Ok(def) => {
                        let agents = match def.agents {
                            Agents::Off => "agents: off",
                            Agents::Read => "agents: read log",
                            Agents::Start => "agents: start + read log",
                        };
                        format!("{agents} · {}", util::clip(&def.command, 48))
                    }
                    Err(e) => e.clone(),
                };
                out.push(RoomProcess {
                    repo: repo.path.clone(),
                    repo_name: repo.name.clone(),
                    name: entry.name.clone(),
                    detail,
                    signal,
                    state_text,
                });
            }
        }
        for p in procs::runs_in(cx, scope, &repo.path) {
            let p = p.read(cx);
            if p.running() && seen.insert(p.name.clone()) {
                let (signal, state_text) = proc_status(p);
                out.push(RoomProcess {
                    repo: repo.path.clone(),
                    repo_name: repo.name.clone(),
                    name: p.name.clone(),
                    detail: "running".into(),
                    signal,
                    state_text,
                });
            }
        }
    }
    out
}

fn proc_status(p: &procs::Proc) -> (Signal, String) {
    match &p.state {
        ProcState::Running if p.ready => (Signal::Ready, "ready".into()),
        ProcState::Running => (Signal::Pulse, "running".into()),
        ProcState::Starting => (Signal::Pulse, "starting".into()),
        ProcState::Failed(e) => (Signal::Fail, format!("failed: {e}")),
        ProcState::Exited(Some(0)) | ProcState::Stopped => (Signal::Neutral, "stopped".into()),
        ProcState::Exited(Some(c)) => (Signal::Fail, format!("exited {c}")),
        ProcState::Exited(None) => (Signal::Neutral, "stopped".into()),
    }
}

pub(super) fn turn_card(
    ix: usize,
    turn: &SessionTurn,
    expanded: &HashSet<(EntityId, (usize, usize))>,
    cx: &Context<Overview>,
) -> AnyElement {
    let t = theme(cx);
    let signal = if turn.running {
        Signal::Pulse
    } else {
        Signal::Neutral
    };
    let meta = match &turn.duration {
        Some(dur) => format!("{} · {dur}", turn.model),
        None => turn.model.clone(),
    };
    let summary_tip = turn.summary.clone();
    let chat = turn.chat.clone();
    div()
        .id(("room.turn", ix))
        .test_support()
        .flex()
        .flex_col()
        .gap(space::XS)
        .py(space::XS)
        .border_b_1()
        .border_color(t.line)
        .child(
            div()
                .flex()
                .min_w_0()
                .overflow_hidden()
                .items_center()
                .justify_between()
                .gap(space::SM)
                .child(
                    ui::pressable_shrink(("room.turn.open", ix))
                        .test_support()
                        .flex_1()
                        .gap(space::SM)
                        .text_size(text::small())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.fg)
                        .on_hint_click(move |_, _, cx| chat::show_chat(&chat, cx))
                        .child(ui::signal_dot(signal, cx))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(format!("Turn #{}", turn.number)),
                        ),
                )
                .child({
                    let tip = meta.clone();
                    div()
                        .id(("room.turn.metrics", ix))
                        .test_support()
                        .aria_label(meta)
                        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                        .flex()
                        .flex_initial()
                        .min_w_0()
                        .max_w(relative(0.65))
                        .overflow_hidden()
                        .items_center()
                        .gap(space::XS)
                        .font_family(mono(cx))
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(div().min_w_0().truncate().child(turn.model.clone()))
                        .when_some(turn.duration.as_ref(), |d, dur| {
                            d.child(div().flex_none().child("·")).child(ui::metric(
                                dur.clone(),
                                room::dur_min(),
                                cx,
                            ))
                        })
                }),
        )
        .child(
            div()
                .id(("room.turn.summary", ix))
                .min_w_0()
                .truncate()
                .text_size(text::small())
                .text_color(t.muted)
                .tooltip(move |w, cx| Tooltip::new(summary_tip.clone()).build(w, cx))
                .child(turn.summary.clone()),
        )
        .children(
            turn.snapshots
                .iter()
                .enumerate()
                .map(|(si, snap)| snapshot_bar(ix * 16 + si, turn, snap, expanded, cx)),
        )
        .into_any_element()
}

fn snapshot_bar(
    key: usize,
    turn: &SessionTurn,
    snap: &TurnSnapshot,
    expanded: &HashSet<(EntityId, (usize, usize))>,
    cx: &Context<Overview>,
) -> AnyElement {
    let t = theme(cx);
    let n = snap.files.len();
    let files_label = if n == 1 {
        "1 file".to_string()
    } else {
        format!("{n} files")
    };
    let title = format!(
        "Snapshot #{} · {} · {files_label}",
        turn.number, snap.repo_name
    );
    let expand_key = (turn.chat.entity_id(), snap.at);
    let is_open = expanded.contains(&expand_key);

    let first_diff = snap.files.first().map(|f| {
        Doc::Diff(DiffDoc {
            repo: snap.repo.clone(),
            path: f.path.clone(),
            orig_path: f.orig_path.clone(),
            left: Side::Rev {
                rev: snap.start.clone(),
            },
            right: Side::Rev {
                rev: snap.end.clone(),
            },
        })
    });
    let diff_btn = ui::quiet_button(("room.turn.diff", key), "Turn diff", cx)
        .test_support()
        .h(room::chip())
        .on_hint_click(cx.listener(move |this, _, w, cx| {
            if let Some(doc) = first_diff.clone() {
                dock::open_beside(doc, false, false, w, cx);
            }
            if n > 1 {
                this.toggle_turn_files(expand_key, cx);
            }
        }));

    let online = chat::connected(turn.chat.read(cx), cx);
    let restore = |action: RestoreAction| {
        let (chat, entry, change) = (turn.chat.clone(), snap.entry.clone(), snap.change.clone());
        move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, cx: &mut App| {
            chat::command(
                &chat,
                kernel::calls::ChatAction::Restore {
                    entry: entry.clone(),
                    change: change.clone(),
                    action: action.clone(),
                },
                cx,
            );
        }
    };
    let restore_action = |label: &'static str| {
        (!turn.busy && online).then(|| {
            ui::quiet_button(("room.turn.restore", key), label, cx)
                .test_support()
                .h(room::chip())
                .on_hint_click(restore(RestoreAction::Plan))
                .into_any_element()
        })
    };

    let (status_badge, action_el, detail_el) = match &snap.back {
        Back::Idle => (None, restore_action("Restore…"), None),
        Back::Working => (None, Some(ui::spinner(t.muted).into_any_element()), None),
        Back::Done { .. } => (Some("Restored"), restore_action("Undo restore…"), None),
        Back::Failed(err) => (
            None,
            restore_action("Restore…"),
            Some(
                div()
                    .text_size(text::label())
                    .text_color(t.fail)
                    .child(format!("Cannot restore: {err}"))
                    .into_any_element(),
            ),
        ),
        Back::Planned { id, plan } => {
            let todo: Vec<&str> = plan
                .changes
                .iter()
                .filter(|c| c.skip.is_none())
                .map(|c| c.path.as_str())
                .collect();
            let shown = if is_open {
                todo.len()
            } else {
                todo.len().min(3)
            };
            let revert_line = todo[..shown].join(", ");
            let more = (todo.len() > 3).then(|| {
                let label = if is_open {
                    "Show fewer paths".into()
                } else {
                    format!("+{} more paths", todo.len() - 3)
                };
                ui::quiet_button(("room.turn.plan.expand", key), label, cx)
                    .test_support()
                    .role(gpui_kit::Role::Button)
                    .aria_expanded(is_open)
                    .tab_index(0)
                    .on_hint_click(
                        cx.listener(move |this, _, _, cx| this.toggle_turn_files(expand_key, cx)),
                    )
            });
            let notes: Vec<String> = plan
                .changes
                .iter()
                .filter_map(|c| {
                    let why = match c.skip {
                        Some(Skip::Edited) => "kept (edited since turn)",
                        Some(Skip::Ignored) => "kept (ignored)",
                        Some(Skip::Submodule) => "kept (submodule)",
                        None if c.edited && !c.remove => "reverted over later edits",
                        None => return None,
                    };
                    Some(format!("{}: {why}", c.path))
                })
                .collect();
            let confirm = (!todo.is_empty() && !turn.busy && online).then(|| {
                let label = if todo.len() == 1 {
                    "Restore 1 file".to_string()
                } else {
                    format!("Restore {} files", todo.len())
                };
                ui::primary_button(("room.turn.confirm", key), label, cx)
                    .test_support()
                    .h(room::chip())
                    .on_hint_click(restore(RestoreAction::Confirm(id.clone())))
            });
            let cancel = ui::quiet_button(("room.turn.cancel", key), "Cancel", cx)
                .test_support()
                .h(room::chip())
                .on_hint_click(restore(RestoreAction::Cancel(id.clone())));
            let preview = ui::card_inset(div(), cx)
                .id(("room.turn.plan", key))
                .test_support()
                .flex()
                .flex_col()
                .gap(space::XS)
                .p(space::SM)
                .text_size(text::label())
                .text_color(t.muted)
                .when(!revert_line.is_empty(), |d| {
                    d.child(format!("Will restore: {revert_line}"))
                })
                .children(more)
                .children(notes.into_iter().map(|line| div().child(line)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(space::XS)
                        .pt(space::XS)
                        .child(cancel)
                        .children(confirm),
                )
                .into_any_element();
            (None, None, Some(preview))
        }
    };

    let file_list = is_open.then(|| {
        div()
            .flex()
            .flex_col()
            .gap(space::XXS)
            .pt(space::XS)
            .children(snap.files.iter().enumerate().map(|(fi, f)| {
                let doc = Doc::Diff(DiffDoc {
                    repo: snap.repo.clone(),
                    path: f.path.clone(),
                    orig_path: f.orig_path.clone(),
                    left: Side::Rev {
                        rev: snap.start.clone(),
                    },
                    right: Side::Rev {
                        rev: snap.end.clone(),
                    },
                });
                ui::row(("room.turn.file", key * 32 + fi), false, cx)
                    .test_support()
                    .h(segment::height())
                    .gap(space::SM)
                    .on_hint_click(move |_, w, cx| {
                        dock::open_beside(doc.clone(), false, false, w, cx)
                    })
                    .child(ui::status(util::status_of(f), cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .child(f.path.clone()),
                    )
            }))
    });

    let title_tip = title.clone();
    div()
        .id(("room.turn.snapshot", key))
        .test_support()
        .flex()
        .flex_col()
        .min_w_0()
        .gap(space::XS)
        .pl(space::SM)
        .py(space::XXS)
        .border_l_2()
        .border_color(t.line)
        .child(
            div()
                .id(("room.turn.snapshot.title", key))
                .w_full()
                .min_w_0()
                .truncate()
                .font_family(mono(cx))
                .text_size(text::label())
                .text_color(t.fg)
                .tooltip(move |w, cx| Tooltip::new(title_tip.clone()).build(w, cx))
                .child(title),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .min_w_0()
                .items_center()
                .gap(space::XS)
                .child(diff_btn)
                .children(action_el)
                .when_some(status_badge, |d, badge| {
                    d.child(
                        div()
                            .flex_none()
                            .text_size(text::label())
                            .text_color(t.ready)
                            .child(badge),
                    )
                }),
        )
        .children(file_list)
        .children(detail_el)
        .into_any_element()
}

pub(super) fn group_section(group: &SessionGroup, cx: &App) -> AnyElement {
    let t = theme(cx);
    let head_label = match &group.name {
        Some(name) => format!("Group · {name}"),
        None => "Group · inbox & watches".into(),
    };
    let watch_count = match group.watches.len() {
        0 => None,
        1 => Some("1 watch".to_string()),
        n => Some(format!("{n} watches")),
    };
    let empty = group.messages.is_empty() && group.watches.is_empty() && group.plans.is_empty();
    div()
        .id("room.group")
        .test_support()
        .flex()
        .flex_col()
        .gap(space::SM)
        .pt(space::MD)
        .border_t_1()
        .border_color(t.line)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(space::SM)
                .child(section_label("room.group.head", head_label, cx))
                .when_some(watch_count, |d, count| {
                    d.child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(count),
                    )
                }),
        )
        .when(empty, |d| {
            d.child(
                div()
                    .id("room.group.empty")
                    .test_support()
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(if group.members.is_empty() {
                        "No group messages or watches.".to_string()
                    } else {
                        format!("{} in group · no messages yet.", group.members.join(", "))
                    }),
            )
        })
        .children(
            group.plans.iter().map(|p| {
                crate::sessions::attention::plan_row(Workspace::get(cx).scope().id(), p, cx)
            }),
        )
        .children(group.messages.iter().enumerate().map(|(i, msg)| {
            let full = format!("{} → {}: {}", msg.from, msg.to, msg.text);
            let tip = SharedString::from(format!("{} → {}\n{}", msg.from, msg.to, msg.text));
            div()
                .id(("room.group.msg", i))
                .test_support()
                .aria_label(full)
                .tooltip(move |w, cx| {
                    let tip = tip.clone();
                    Tooltip::element(move |_, _| tip.clone().test_text(tip.clone())).build(w, cx)
                })
                .flex()
                .flex_col()
                .min_w_0()
                .gap(space::XXS)
                .py(space::XS)
                .border_b_1()
                .border_color(t.line)
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(space::SM)
                        .when(msg.unread, |d| d.child(ui::signal_dot(Signal::Wait, cx)))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(text::label())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.fg)
                                .child(format!("{} → {}", msg.from, msg.to)),
                        ),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(msg.text.clone()),
                )
        }))
        .when(!group.watches.is_empty(), |d| {
            d.child(div().flex().flex_wrap().min_w_0().gap(space::XS).children(
                group.watches.iter().enumerate().map(|(i, w)| {
                    let label = format!("watch: {}", w.target);
                    let tip = label.clone();
                    ui::card(div(), cx)
                        .id(("room.watch", i))
                        .test_support()
                        .aria_label(label.clone())
                        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                        .flex()
                        .items_center()
                        .gap(space::XS)
                        .h(room::chip())
                        .max_w_full()
                        .min_w_0()
                        .overflow_hidden()
                        .px(space::MD)
                        .rounded(radius::ITEM)
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(ui::signal_dot(Signal::Neutral, cx))
                        .child(div().min_w_0().truncate().child(label))
                }),
            ))
        })
        .into_any_element()
}

pub(super) fn commits_section(
    commits: &[SessionCommit],
    multi_repo: bool,
    window: &mut gpui_kit::Window,
    cx: &mut App,
) -> AnyElement {
    let scope = Workspace::get(cx).scope().id().clone();
    let peek_focus: Vec<_> = commits
        .iter()
        .take(12)
        .map(|c| {
            super::action_focus(
                scope.ui_key("room.commit.peek", &[&c.repo, &c.sha]),
                window,
                cx,
            )
        })
        .collect();
    let t = theme(cx);
    let heading = if commits.is_empty() {
        "Commits".to_string()
    } else {
        format!("Commits · {} ahead of base", commits.len())
    };
    div()
        .id("room.commits")
        .test_support()
        .flex()
        .flex_col()
        .gap(space::XS)
        .pt(space::MD)
        .border_t_1()
        .border_color(t.line)
        .child(section_label("room.commits.head", heading, cx))
        .when(commits.is_empty(), |d| {
            d.child(
                div()
                    .id("room.commits.empty")
                    .test_support()
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child("No commits ahead of base."),
            )
        })
        .children(commits.iter().take(12).zip(peek_focus).enumerate().map(
            |(i, (c, (peek_handle, peek_focused)))| {
                let repo = c.repo.clone();
                let label = format!("{} {} ({})", c.short_sha, c.subject, c.repo_name);
                let ql_items: Vec<_> = commits
                    .iter()
                    .take(12)
                    .map(|c| crate::shell::popups::QuickLookItem::Commit {
                        repo: c.repo.clone(),
                        repo_name: c.repo_name.clone(),
                        sha: c.sha.clone(),
                        subject: c.subject.clone(),
                    })
                    .collect();
                let tip = label.clone();
                let peek = ui::quiet_button(("room.commit.peek", i), "Peek", cx)
                    .test_support()
                    .track_focus(&peek_handle)
                    .opacity(0.)
                    .group_hover(ui::HOVER, |s| s.opacity(1.))
                    .focus(|s| s.opacity(1.))
                    .h(room::chip())
                    .on_hint_click(move |_, w, cx| {
                        crate::shell::popups::open_quick_look(ql_items.clone(), i, None, w, cx);
                    });
                ui::row(("room.commit", i), false, cx)
                    .test_support()
                    .group(ui::HOVER)
                    .role(Role::Button)
                    .aria_label(label)
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                    .h(room::row())
                    .gap(space::SM)
                    .on_hint_click(move |_, w, cx| {
                        dock::open_doc(Doc::Log { repo: repo.clone() }, true, w, cx);
                    })
                    .child(
                        div()
                            .flex_none()
                            .w(room::sha())
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(c.short_sha.clone()),
                    )
                    .child(
                        div()
                            .id(("room.commit.subject", i))
                            .test_support()
                            .flex_1()
                            .min_w(relative(0.3))
                            .truncate()
                            .text_size(text::small())
                            .text_color(t.fg)
                            .child(c.subject.clone()),
                    )
                    .when(multi_repo, |d| {
                        d.child(
                            div()
                                .flex_initial()
                                .min_w_0()
                                .max_w(room::commit_repo_max())
                                .truncate()
                                .font_family(mono(cx))
                                .text_size(text::label())
                                .text_color(t.muted)
                                .child(c.repo_name.clone()),
                        )
                    })
                    .child(ui::hover_slot_tabbable(
                        div().h(room::row()),
                        peek,
                        t.panel_bg.blend(t.hover),
                        peek_focused,
                    ))
            },
        ))
        .into_any_element()
}

/// Cuts words of 12+ hex digits with a letter, such as shas and plan ids, and UUIDs to their
/// first 8.
fn short_ids(text: &str) -> String {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let hex = |c: char| matches!(c, '0'..='9' | 'a'..='f');
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(word) {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let end = rest.find(|c| !word(c)).unwrap_or(rest.len());
        let uuid = rest.get(..36).is_some_and(|id| {
            id.char_indices().all(|(i, c)| match i {
                8 | 13 | 18 | 23 => c == '-',
                _ => hex(c),
            }) && !rest[36..].starts_with(word)
        });
        let id = &rest[..if uuid { 36 } else { end }];
        let short = (uuid || (id.len() >= 12 && id.chars().all(hex)))
            && id.chars().any(|c| c.is_ascii_alphabetic());
        out.push_str(if short { &id[..8] } else { id });
        rest = &rest[id.len()..];
    }
    out + rest
}

fn first_non_empty(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    Some(util::clip(line, 140))
}

fn format_ms(ms: u64) -> String {
    let secs = Duration::from_millis(ms).as_secs();
    if secs < 60 {
        format!("{secs}s")
    } else {
        format!("{}m {:02}s", secs / 60, secs % 60)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn short_ids_cut_hex_ids_and_uuids_but_not_numbers_or_words() {
        let text = "sha 0123456789abcdef0123, plan 3f2a9c1e-7b4d-4e8a-9f00-1234567890ab; \
                    id 123456789012345 x0123456789abcdef deadbeefcafe_x abc.";
        assert_eq!(
            super::short_ids(text),
            "sha 01234567, plan 3f2a9c1e; id 123456789012345 x0123456789abcdef deadbeefcafe_x abc."
        );
    }
}
