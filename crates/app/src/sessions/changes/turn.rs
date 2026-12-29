//! What the last turn of the mission's chat changed.

use detached_core::types::Side;
use gpui_kit::App;
use kernel::chat::Chat;
use kernel::doc::{DiffDoc, Doc};
use kernel::session::Item;
use kernel::workspace::Workspace;

use super::super::changed::ChangedFile;
use crate::chat;

struct Turn<'a> {
    has_turn: bool,
    seen_end: bool,
    recorded: Option<(i64, i64)>,
    changes: Vec<&'a Item>,
}

fn last_turn<'a>(items: impl DoubleEndedIterator<Item = &'a Item>) -> Turn<'a> {
    let mut turn = Turn {
        has_turn: false,
        seen_end: false,
        recorded: None,
        changes: Vec::new(),
    };
    let mut seen_body = false;
    for item in items.rev() {
        match item {
            Item::Note(_) | Item::Error(_) => {}
            Item::End { ms, record, .. } => {
                if turn.seen_end || seen_body {
                    break;
                }
                turn.seen_end = true;
                turn.has_turn = true;
                turn.recorded = record.as_deref().map(|r| {
                    (
                        r.finished_at_ms.saturating_sub(*ms as i64),
                        r.finished_at_ms,
                    )
                });
            }
            Item::PastTurn(_) => {
                if turn.seen_end || seen_body {
                    break;
                }
                turn.seen_end = true;
                turn.has_turn = true;
            }
            Item::User(_) | Item::Attached(_) | Item::Woken => {
                turn.has_turn = true;
                break;
            }
            Item::Changes { .. } => {
                seen_body = true;
                turn.has_turn = true;
                turn.changes.push(item);
            }
            _ => {
                seen_body = true;
                turn.has_turn = true;
            }
        }
    }
    turn
}

fn turn_time(chat: &Chat, turn: &Turn<'_>, cx: &App) -> Option<(i64, i64)> {
    if !turn.has_turn {
        return None;
    }
    if let Some(times) = turn.recorded {
        return Some(times);
    }
    let current = chat.current().map(|s| s.read(cx));
    if let Some(began) = current.as_ref().and_then(|s| s.turn_began_ms()) {
        return Some((began, i64::MAX));
    }
    if chat.busy(cx) {
        return Some((detached_core::os::now_ms() as i64, i64::MAX));
    }
    if turn.seen_end
        && let Some(r) = current.as_ref().and_then(|s| s.last_run())
    {
        return Some((
            r.finished_at_ms
                .saturating_sub(r.metrics.duration_ms as i64),
            r.finished_at_ms,
        ));
    }
    Some((i64::MIN, i64::MIN))
}

fn changes_of(turn: &Turn<'_>, repo: &str) -> Vec<ChangedFile> {
    let mut last = Vec::new();
    for item in &turn.changes {
        if let Item::Changes {
            repo: of,
            start,
            end,
            files,
            ..
        } = item
            && of == repo
        {
            last.extend(files.iter().map(|change| ChangedFile {
                doc: DiffDoc {
                    repo: repo.into(),
                    path: change.path.clone(),
                    orig_path: change.orig_path.clone(),
                    left: Side::Rev { rev: start.clone() },
                    right: Side::Rev { rev: end.clone() },
                },
                change: change.clone(),
                lines: None,
            }));
        }
    }
    last.sort_by(|a, b| kit::fmt::natural(&a.doc.path, &b.doc.path));
    last
}

pub(super) fn files(repo: &str, cx: &App) -> Vec<ChangedFile> {
    let w = Workspace::get(cx);
    let Some(ws) = w.id() else {
        return vec![];
    };
    let shown = w.shown();
    let chats = chat::open(cx);
    let best = chats
        .iter()
        .filter_map(|(.., entity)| {
            let chat = entity.read(cx);
            if !chat.owned_by(ws, w.session_id()) {
                return None;
            }
            let turn = last_turn(chat.feed(cx).map(|(_, item)| item));
            let time = turn_time(chat, &turn, cx)?;
            let active = matches!(
                shown,
                Some(Doc::Chat { repo, n }) if repo == &chat.repo && *n == chat.number
            );
            Some((time, active, turn))
        })
        .max_by_key(|(time, active, _)| (*time, *active));
    let Some((.., turn)) = best else {
        return vec![];
    };
    changes_of(&turn, repo)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use detached_core::backend::{StopReason, TurnConfig};
    use detached_core::run_record::{Metrics, TurnKind, TurnOutcome, TurnRecord};
    use detached_core::types::FileChange;
    use kernel::session::Back;

    use super::*;

    fn change(repo: &str, path: &str) -> Item {
        Item::Changes {
            id: "1".into(),
            repo: repo.into(),
            start: "a".into(),
            end: "b".into(),
            files: vec![FileChange {
                path: path.into(),
                orig_path: None,
                index: 'M',
                worktree: '.',
                conflicted: false,
            }],
            lines: None,
            back: Back::Idle,
        }
    }

    fn end(finished_at_ms: i64, ms: u64) -> Item {
        Item::End {
            stop: Some(StopReason::EndTurn),
            ms,
            config: TurnConfig::default(),
            record: Some(Arc::new(TurnRecord {
                id: "r".into(),
                session: "s".into(),
                provider: "agent".into(),
                kind: TurnKind::Mission,
                finished_at_ms,
                metrics: Metrics {
                    duration_ms: ms,
                    ..Default::default()
                },
                outcome: TurnOutcome::Stopped(StopReason::EndTurn),
                cost: None,
                cost_per_turn: false,
                scope: None,
                effort: None,
                mission: None,
            })),
        }
    }

    #[test]
    fn last_turn_stops_at_empty_and_attachment_only_turns() {
        let noop = [
            Item::User("Edit".into()),
            change("api", "a.rs"),
            end(1_000, 10),
            Item::User("Thanks".into()),
            Item::Text("Welcome".into()),
            end(2_000, 5),
        ];
        let turn = last_turn(noop.iter());
        assert!(turn.has_turn);
        assert_eq!(turn.recorded, Some((1_995, 2_000)));
        assert!(changes_of(&turn, "api").is_empty());

        let attached = [
            Item::User("Edit".into()),
            change("api", "a.rs"),
            end(1_000, 10),
            Item::Attached(vec![]),
            Item::Text("Seen".into()),
            end(3_000, 10),
        ];
        let turn = last_turn(attached.iter());
        assert!(changes_of(&turn, "api").is_empty());

        let woken = [
            Item::User("Edit".into()),
            change("api", "a.rs"),
            end(1_000, 10),
            Item::Woken,
            Item::Text("Noted".into()),
            end(4_000, 10),
        ];
        assert!(changes_of(&last_turn(woken.iter()), "api").is_empty());
    }

    #[test]
    fn last_turn_keeps_changes_before_trailing_notes_and_filters_by_repo() {
        let items = [
            Item::User("Both".into()),
            Item::Attached(vec![]),
            change("api", "a.rs"),
            change("web", "b.rs"),
            end(5_000, 50),
            Item::Note("idle".into()),
        ];
        let turn = last_turn(items.iter());
        assert_eq!(turn.recorded, Some((4_950, 5_000)));
        assert_eq!(changes_of(&turn, "api").len(), 1);
        assert_eq!(changes_of(&turn, "api")[0].doc.path, "a.rs");
        assert_eq!(changes_of(&turn, "web")[0].doc.path, "b.rs");
        assert!(changes_of(&turn, "docs").is_empty());
    }
}
