//! Data feeds and views for the Stillness Session Room: turn cards (snapshots + restore),
//! Group (inbox + watches), Commits ahead of base, and the Preview / Council & CI / Processes & Files lenses.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use detached_core::council::track::Fate;
use detached_core::git::snapshot::Skip;
use detached_core::processes::{Agents, Entry as ProcEntry};
use detached_core::types::{Content, FileChange, RepoInfo, Side};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, Entity, EntityId, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Role, StatefulInteractiveElement, Styled, Task,
    div, prelude::FluentBuilder, relative,
};
use kernel::calls::{FileData, FileSource, PreviewDocs};
use kernel::council::live;
use kernel::doc::{DiffDoc, Doc, Location};
use kernel::inbox::{DETACHED, Messages, Watch};
use kernel::proc::{self as procs, State as ProcState};
use kernel::repo::Repo;
use kernel::resource::{self, Interest, On, Policy};
use kernel::session::plan_loop::{self, StepView};
use kernel::session::{Back, Item, RestoreAction, State as RunState};
use kernel::workspace::Workspace;

use super::activity::MonitoredRepo;
use super::{Overview, section_label};
use crate::files::{Links, Markdown, is_markdown, show_diff};
use crate::ui::key_hints::HintClick;
use crate::ui::theme::{mono, room, segment};
use crate::ui::{self, Signal, radius, space, text, theme};
use crate::{actions, chat, council, dock, forge, processes, util};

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

pub(super) struct RoomFinding {
    pub repo: String,
    pub repo_name: String,
    pub task: String,
    pub round: String,
    pub id: String,
    pub title: String,
    pub ready: bool,
}

pub(super) fn session_council_findings(
    repos: &[RepoInfo],
    monitors: &HashMap<String, MonitoredRepo>,
    cx: &App,
) -> Vec<RoomFinding> {
    let mut out = Vec::new();
    for repo in repos {
        let Some(rounds) = monitors.get(&repo.path).and_then(|m| m.rounds(cx)) else {
            continue;
        };
        for (task, entry) in &rounds.tasks {
            let Some(track) = entry.track.as_ref().filter(|t| !t.running) else {
                continue;
            };
            for thread in track
                .threads
                .iter()
                .filter(|t| matches!(t.fate, Fate::Open | Fate::FixReady))
            {
                let Some((round, id)) = track
                    .rounds
                    .iter()
                    .zip(&thread.marks)
                    .rev()
                    .find_map(|(r, m)| Some((r, m.as_ref()?.finding()?)))
                else {
                    continue;
                };
                out.push(RoomFinding {
                    repo: repo.path.clone(),
                    repo_name: repo.name.clone(),
                    task: task.clone(),
                    round: round.clone(),
                    id: id.to_string(),
                    title: thread.title.clone(),
                    ready: thread.fate == Fate::FixReady,
                });
            }
        }
    }
    out
}

pub(super) struct RoomProcess {
    pub repo: String,
    pub repo_name: String,
    pub name: String,
    pub detail: String,
    pub running: bool,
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
                let (running, signal, state_text) = match run.as_ref().map(|p| p.read(cx)) {
                    Some(p) => proc_status(p),
                    None => (false, Signal::Neutral, "stopped".into()),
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
                    running,
                    signal,
                    state_text,
                });
            }
        }
        for p in procs::runs_in(cx, scope, &repo.path) {
            let p = p.read(cx);
            if p.running() && seen.insert(p.name.clone()) {
                let (running, signal, state_text) = proc_status(p);
                out.push(RoomProcess {
                    repo: repo.path.clone(),
                    repo_name: repo.name.clone(),
                    name: p.name.clone(),
                    detail: "running".into(),
                    running,
                    signal,
                    state_text,
                });
            }
        }
    }
    out
}

fn proc_status(p: &procs::Proc) -> (bool, Signal, String) {
    match &p.state {
        ProcState::Running if p.ready => (true, Signal::Ready, "ready".into()),
        ProcState::Running => (true, Signal::Pulse, "running".into()),
        ProcState::Starting => (true, Signal::Pulse, "starting".into()),
        ProcState::Failed(e) => (false, Signal::Fail, format!("failed: {e}")),
        ProcState::Exited(Some(0)) | ProcState::Stopped => {
            (false, Signal::Neutral, "stopped".into())
        }
        ProcState::Exited(Some(c)) => (false, Signal::Fail, format!("exited {c}")),
        ProcState::Exited(None) => (false, Signal::Neutral, "stopped".into()),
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
    let chat = turn.chat.clone();
    ui::card(div(), cx)
        .id(("room.turn", ix))
        .test_support()
        .flex()
        .flex_col()
        .gap(space::SM)
        .p(space::MD)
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
                .text_size(text::small())
                .text_color(t.muted)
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
    ui::card_inset(div(), cx)
        .id(("room.turn.snapshot", key))
        .test_support()
        .flex()
        .flex_col()
        .min_w_0()
        .gap(space::XS)
        .px(space::MD)
        .py(space::SM)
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
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .min_w(room::restore_slot())
                        .items_center()
                        .children(action_el),
                )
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
            ui::card(div(), cx)
                .id(("room.group.msg", i))
                .test_support()
                .aria_label(format!("{} → {}: {}", msg.from, msg.to, msg.text))
                .flex()
                .flex_col()
                .gap(space::XXS)
                .px(space::MD)
                .py(space::SM)
                .child(
                    div()
                        .flex()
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

pub(super) fn commits_section(commits: &[SessionCommit], multi_repo: bool, cx: &App) -> AnyElement {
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
        .children(commits.iter().take(12).enumerate().map(|(i, c)| {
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
            ui::row(("room.commit", i), false, cx)
                .test_support()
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
                .child(
                    ui::quiet_button(("room.commit.peek", i), "Peek", cx)
                        .test_support()
                        .h(room::chip())
                        .on_hint_click(move |_, w, cx| {
                            crate::shell::popups::open_quick_look(ql_items.clone(), i, None, w, cx);
                        }),
                )
        }))
        .into_any_element()
}

type LoadedPreview = ((String, String), Result<Entity<Markdown>, String>);

/// View-only markdown preview loader for Lens 2 (Preview).
#[derive(Default)]
pub(super) struct PreviewPane {
    docs: HashMap<String, Interest<PreviewDocs>>,
    selected: Option<(String, String)>,
    loaded: Option<LoadedPreview>,
    load: Option<Task<()>>,
}

impl PreviewPane {
    pub(super) fn sync(&mut self, repos: &[RepoInfo], cx: &mut Context<Overview>) {
        let active: HashSet<&str> = repos.iter().map(|r| r.path.as_str()).collect();
        self.docs.retain(|p, _| active.contains(p.as_str()));
        let scope = Workspace::get(cx).scope().clone();
        for r in repos {
            self.docs.entry(r.path.clone()).or_insert_with(|| {
                let repo = r.path.clone();
                let docs = resource::named_for_view(
                    cx,
                    scope.clone(),
                    format!("preview.docs:{repo}"),
                    Policy {
                        fresh_for: Some(Duration::ZERO),
                        poll: None,
                    },
                    vec![On::Status(repo.clone())],
                    move |scope, cx| scope.preview_docs(cx, repo.clone()),
                );
                Interest::view(docs, cx)
            });
        }
        let candidates = self.candidates(repos, cx);
        if self.selected.as_ref().is_none_or(|sel| {
            !candidates
                .iter()
                .any(|(r, p, _)| (r, p) == (&sel.0, &sel.1))
        }) {
            self.selected = candidates.first().map(|(r, p, _)| (r.clone(), p.clone()));
        }
        if let Some(key) = self.selected.clone() {
            if self.loaded.as_ref().map(|(k, _)| k) != Some(&key) && self.load.is_none() {
                self.start_load(key, cx);
            }
        } else {
            self.loaded = None;
            self.load = None;
        }
    }

    pub(super) fn pick(&mut self, key: (String, String), cx: &mut Context<Overview>) {
        self.selected = Some(key.clone());
        self.loaded = None;
        self.start_load(key, cx);
        cx.notify();
    }

    pub(super) fn selected(&self) -> Option<&(String, String)> {
        self.selected.as_ref()
    }

    fn candidates(&self, repos: &[RepoInfo], cx: &App) -> Vec<(String, String, String)> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for repo in repos {
            if let Some(status) = Repo::get(cx, &repo.path).and_then(Repo::status) {
                for c in &status.changes {
                    if is_markdown(&c.path) && seen.insert((repo.path.clone(), c.path.clone())) {
                        out.push((repo.path.clone(), c.path.clone(), repo.name.clone()));
                    }
                }
            }
        }
        let docs = |repo: &RepoInfo| {
            self.docs
                .get(&repo.path)
                .and_then(|i| i.loaded(cx))
                .filter(|r| r.error.is_none())
                .and_then(|r| r.value.as_ref())
        };
        for repo in repos {
            if let Some(docs) = docs(repo) {
                for path in &docs.paths {
                    if is_markdown(path) && seen.insert((repo.path.clone(), path.clone())) {
                        out.push((repo.path.clone(), path.clone(), repo.name.clone()));
                    }
                }
            }
        }
        if out.is_empty() {
            for repo in repos {
                if docs(repo).is_some_and(|docs| docs.readme) {
                    out.push((repo.path.clone(), "README.md".into(), repo.name.clone()));
                }
            }
        }
        out
    }

    fn start_load(&mut self, key: (String, String), cx: &mut Context<Overview>) {
        let scope = Workspace::get(cx).scope().clone();
        let (repo, path) = key.clone();
        let job = scope.read_file(
            cx,
            FileSource::Repo {
                repo,
                rev: None,
                path,
            },
            false,
        );
        self.load = Some(cx.spawn(async move |this, cx| {
            let result = job.await.map(|read| read.data);
            this.update(cx, |this, cx| {
                if let Some(named) = this.named.as_mut() {
                    named.preview.load = None;
                    if named.preview.selected.as_ref() == Some(&key) {
                        let built = match result {
                            Ok(FileData::Content(Content::Text { text })) => {
                                let links = Links::Repo {
                                    repo: key.0.clone(),
                                    rev: None,
                                    path: key.1.clone(),
                                };
                                Ok(cx.new(|cx| Markdown::new_in(scope, text, links, false, cx)))
                            }
                            Ok(_) => Err("This file cannot be previewed as markdown.".into()),
                            Err(e) => Err(e.to_string()),
                        };
                        named.preview.loaded = Some((key, built));
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub(super) fn render(&self, repos: &[RepoInfo], cx: &Context<Overview>) -> AnyElement {
        let t = theme(cx);
        let candidates = self.candidates(repos, cx);
        if candidates.is_empty() {
            return div()
                .id("room.pane.preview")
                .test_support()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .p(space::XL)
                .gap(space::MD)
                .child(
                    div()
                        .id("room.preview.empty")
                        .test_support()
                        .text_size(text::body())
                        .text_color(t.muted)
                        .child("No markdown files found in this session."),
                )
                .child(
                    ui::quiet_button("room.preview.openFile", "Open a file…", cx)
                        .test_support()
                        .h(segment::height())
                        .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "file.goto")),
                )
                .into_any_element();
        }
        let picker =
            div()
                .flex()
                .flex_wrap()
                .min_w_0()
                .items_center()
                .gap(space::XS)
                .px(space::LG)
                .py(space::SM)
                .border_b_1()
                .border_color(t.line)
                .children(candidates.iter().take(8).enumerate().map(
                    |(i, (repo, path, repo_name))| {
                        let on = self.selected.as_ref() == Some(&(repo.clone(), path.clone()));
                        let key = (repo.clone(), path.clone());
                        let label = if repos.len() > 1 {
                            format!("{repo_name}/{}", util::base_name(path))
                        } else {
                            path.clone()
                        };
                        let tip = if repos.len() > 1 {
                            format!("{repo_name}/{path}")
                        } else {
                            path.clone()
                        };
                        ui::pressable_shrink(("room.preview.pick", i))
                            .test_support()
                            .role(Role::Button)
                            .aria_label(path.clone())
                            .aria_selected(on)
                            .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                            .h(room::chip())
                            .max_w_full()
                            .px(space::MD)
                            .rounded(radius::ITEM)
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(if on { t.fg } else { t.muted })
                            .bg(if on { t.active_bg } else { t.card })
                            .when(on, |d| d.shadow(vec![ui::marker(cx)]))
                            .when(!on, |d| d.hover(|s| s.bg(t.card_hover).text_color(t.fg)))
                            .on_hint_click(cx.listener(move |this, _, _, cx| {
                                if let Some(named) = this.named.as_mut() {
                                    named.preview.pick(key.clone(), cx);
                                }
                            }))
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis_start()
                                    .child(label),
                            )
                    },
                ));
        let body: AnyElement = match &self.loaded {
            Some((_, Ok(md))) => div()
                .id("room.preview.markdown")
                .test_support()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(md.clone())
                .into_any_element(),
            Some((_, Err(e))) => div()
                .p(space::XL)
                .text_size(text::small())
                .text_color(t.fail)
                .child(e.clone())
                .into_any_element(),
            None => ui::loading(cx).into_any_element(),
        };
        div()
            .id("room.pane.preview")
            .test_support()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(picker)
            .child(body)
            .into_any_element()
    }
}

pub(super) fn council_ci_lens(
    repos: &[RepoInfo],
    findings: &[RoomFinding],
    statuses: Vec<AnyElement>,
    pipelines: Option<&(String, Entity<forge::Pipelines>)>,
    cx: &Context<Overview>,
) -> AnyElement {
    let t = theme(cx);
    let live_runs: Vec<_> = live::all(cx)
        .into_iter()
        .filter(|c| {
            let c = c.read(cx);
            repos.iter().any(|r| r.path == c.repo)
                && matches!(c.phase, live::Phase::Preparing | live::Phase::Running)
        })
        .collect();

    let has_live = !live_runs.is_empty();
    let council_section = div()
        .id("room.council")
        .test_support()
        .flex()
        .flex_col()
        .gap(space::SM)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(space::MD)
                .child(section_label("room.council.head", "Council", cx))
                .child(
                    ui::primary_button("room.council.run", "Run Council", cx)
                        .test_support()
                        .h(segment::height())
                        .on_hint_click(|_, w, cx| dock::open("council", w, cx)),
                ),
        )
        .children(live_runs.into_iter().enumerate().map(|(i, run)| {
            let c = run.read(cx);
            let doc = Doc::Council {
                repo: c.repo.clone(),
                task: c.task.clone(),
                round: c.run.clone(),
            };
            let title = format!("{} · {}", chat::label(&c.repo, cx), c.title());
            ui::card_button(("room.council.live", i), cx)
                .test_support()
                .w_full()
                .gap(space::SM)
                .px(space::MD)
                .py(space::SM)
                .on_hint_click(move |_, w, cx| dock::open_doc(doc.clone(), true, w, cx))
                .child(ui::signal_dot(Signal::Pulse, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(text::small())
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
        }))
        .children(findings.iter().enumerate().map(|(i, f)| {
            let (repo, task, round, id) = (
                f.repo.clone(),
                f.task.clone(),
                f.round.clone(),
                f.id.clone(),
            );
            ui::card(div(), cx)
                .id(("room.council.finding", i))
                .test_support()
                .flex()
                .items_center()
                .justify_between()
                .gap(space::MD)
                .px(space::MD)
                .py(space::SM)
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(space::SM)
                        .child(ui::signal_dot(
                            if f.ready { Signal::Ready } else { Signal::Wait },
                            cx,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(text::small())
                                .child(format!("{} · {}", f.repo_name, f.title)),
                        ),
                )
                .child(
                    ui::quiet_button(("room.council.open", i), "Inspect", cx)
                        .test_support()
                        .h(room::chip())
                        .on_hint_click(move |_, _, cx| {
                            council::show_finding(&repo, &task, &round, Some(&id), cx);
                        }),
                )
        }))
        .when(!has_live && findings.is_empty(), |d| {
            d.child(
                div()
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child("No open Council findings."),
            )
        });

    let ci_picker = (repos.len() > 1).then(|| {
        let current = pipelines.map(|(r, _)| r.as_str());
        div()
            .flex()
            .flex_wrap()
            .gap(space::XS)
            .children(repos.iter().enumerate().map(|(i, r)| {
                let on = current == Some(r.path.as_str());
                let path = r.path.clone();
                let tip = r.name.clone();
                ui::pressable_shrink(("room.ci.repo", i))
                    .test_support()
                    .role(Role::Button)
                    .aria_selected(on)
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                    .h(room::chip())
                    .max_w_full()
                    .px(space::MD)
                    .rounded(radius::ITEM)
                    .text_size(text::label())
                    .text_color(if on { t.fg } else { t.muted })
                    .bg(if on { t.active_bg } else { t.card })
                    .when(on, |d| d.shadow(vec![ui::marker(cx)]))
                    .when(!on, |d| d.hover(|s| s.bg(t.card_hover).text_color(t.fg)))
                    .on_hint_click(cx.listener(move |this, _, w, cx| {
                        this.pick_ci_repo(path.clone(), w, cx);
                    }))
                    .child(div().min_w_0().truncate().child(r.name.clone()))
            }))
    });

    div()
        .id("room.pane.council")
        .test_support()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .p(space::LG)
        .gap(space::XL)
        .child(council_section)
        .when(!statuses.is_empty(), |d| {
            d.child(super::status::block(statuses, cx))
        })
        .when_some(pipelines, |d, (_, view)| {
            d.child(
                div()
                    .id("room.ci.pipelines")
                    .test_support()
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .child(section_label("room.ci.head", "Pipelines", cx))
                    .children(ci_picker)
                    .child(
                        ui::card(div(), cx)
                            .min_h(room::PROC_MIN)
                            .overflow_hidden()
                            .child(view.clone()),
                    ),
            )
        })
        .into_any_element()
}

pub(super) fn processes_files_lens(
    repos: &[RepoInfo],
    procs_list: &[RoomProcess],
    embedded_proc: Option<&AnyView>,
    cx: &Context<Overview>,
) -> AnyElement {
    let t = theme(cx);
    let manage_repo = repos.first().map(|r| r.path.clone());
    let procs_section = div()
        .id("room.processes")
        .test_support()
        .flex()
        .flex_col()
        .gap(space::SM)
        .child(
            div()
                .flex()
                .flex_wrap()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap(space::SM)
                .child(section_label(
                    "room.processes.head",
                    "Defined processes",
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .min_w_0()
                        .items_center()
                        .gap(space::XS)
                        .when(manage_repo.is_some(), |d| {
                            let label = if embedded_proc.is_some() {
                                "Hide manager"
                            } else {
                                "Manage inline"
                            };
                            d.child(
                                ui::quiet_button("room.processes.embed", label, cx)
                                    .test_support()
                                    .h(segment::height())
                                    .on_hint_click(cx.listener(|this, _, w, cx| {
                                        this.toggle_inline_processes(w, cx);
                                    })),
                            )
                        })
                        .when_some(manage_repo, |d, repo| {
                            d.child(
                                ui::quiet_button("room.processes.manage", "Open Processes…", cx)
                                    .test_support()
                                    .h(segment::height())
                                    .on_hint_click(move |_, w, cx| {
                                        dock::open_doc(
                                            Doc::Process { repo: repo.clone() },
                                            true,
                                            w,
                                            cx,
                                        );
                                    }),
                            )
                        }),
                ),
        )
        .when(procs_list.is_empty(), |d| {
            d.child(
                div()
                    .id("room.processes.empty")
                    .test_support()
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child("No processes defined in this session."),
            )
        })
        .children(procs_list.iter().enumerate().map(|(i, p)| {
            let (log_repo, log_name) = (p.repo.clone(), p.name.clone());
            let (act_repo, act_name) = (p.repo.clone(), p.name.clone());
            let scope = Workspace::get(cx).scope().clone();
            let running = p.running;
            ui::card(div(), cx)
                .id(("room.proc", i))
                .test_support()
                .flex()
                .items_center()
                .gap(space::MD)
                .px(space::MD)
                .py(space::SM)
                .child(ui::signal_dot(p.signal, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .truncate()
                                .text_size(text::small())
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("{} · {}", p.name, p.repo_name)),
                        )
                        .child(
                            div()
                                .truncate()
                                .font_family(mono(cx))
                                .text_size(text::label())
                                .text_color(t.muted)
                                .child(format!("{} · {}", p.state_text, p.detail)),
                        ),
                )
                .child(
                    ui::quiet_button(("room.proc.log", i), "Log", cx)
                        .test_support()
                        .h(room::chip())
                        .on_hint_click(move |_, w, cx| {
                            processes::show_run(log_repo.clone(), log_name.clone(), w, cx);
                        }),
                )
                .child(if running {
                    ui::quiet_button(("room.proc.stop", i), "Stop", cx)
                        .test_support()
                        .h(room::chip())
                        .on_hint_click(move |_, _, cx| {
                            processes::control(
                                &scope,
                                act_repo.clone(),
                                act_name.clone(),
                                detached_core::host::Op::Stop,
                                cx,
                            );
                        })
                        .into_any_element()
                } else {
                    ui::primary_button(("room.proc.start", i), "Start", cx)
                        .test_support()
                        .h(room::chip())
                        .on_hint_click(move |_, _, cx| {
                            processes::control(
                                &scope,
                                act_repo.clone(),
                                act_name.clone(),
                                detached_core::host::Op::Start,
                                cx,
                            );
                        })
                        .into_any_element()
                })
        }))
        .when_some(embedded_proc, |d, view| {
            d.child(
                ui::card(div(), cx)
                    .id("room.processes.view")
                    .test_support()
                    .h(room::DIFF_MIN)
                    .overflow_hidden()
                    .child(view.clone()),
            )
        });

    let mut touched = Vec::new();
    for repo in repos {
        if let Some(status) = Repo::get(cx, &repo.path).and_then(Repo::status) {
            for c in &status.changes {
                touched.push((repo.path.clone(), repo.name.clone(), c.clone()));
            }
        }
    }
    let files_section = div()
        .id("room.files")
        .test_support()
        .flex()
        .flex_col()
        .gap(space::SM)
        .child(section_label(
            "room.files.head",
            format!("Touched files · {}", touched.len()),
            cx,
        ))
        .when(touched.is_empty(), |d| {
            d.child(
                div()
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child("No modified files in this session."),
            )
        })
        .children(touched.into_iter().enumerate().map(|(i, (repo, name, c))| {
            let loc = Location {
                repo: repo.clone(),
                path: c.path.clone(),
                rev: None,
                line: None,
                doc: None,
            };
            let diff = DiffDoc {
                repo,
                path: c.path.clone(),
                orig_path: c.orig_path.clone(),
                left: Side::Head,
                right: Side::Worktree,
            };
            ui::card(div(), cx)
                .id(("room.file", i))
                .test_support()
                .flex()
                .items_center()
                .gap(space::SM)
                .px(space::MD)
                .py(space::XS)
                .child(ui::status(util::status_of(&c), cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(mono(cx))
                        .text_size(text::small())
                        .child(format!("{name}/{}", c.path)),
                )
                .child(
                    ui::quiet_button(("room.file.open", i), "Open file", cx)
                        .test_support()
                        .h(room::chip())
                        .on_hint_click(move |_, _, cx| crate::files::open(cx, loc.clone())),
                )
                .child(
                    ui::quiet_button(("room.file.diff", i), "Diff", cx)
                        .test_support()
                        .h(room::chip())
                        .on_hint_click(move |e, w, cx| {
                            if e.modifiers().alt {
                                dock::open_beside(Doc::Diff(diff.clone()), true, true, w, cx);
                            } else {
                                show_diff(cx, diff.clone(), true);
                            }
                        }),
                )
        }));

    div()
        .id("room.pane.processes")
        .test_support()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .p(space::LG)
        .gap(space::XL)
        .child(procs_section)
        .child(files_section)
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
