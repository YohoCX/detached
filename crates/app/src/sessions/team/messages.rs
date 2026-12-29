//! What the agents of a mission wrote to each other, and what they wait for.

use std::collections::HashSet;

use detached_core::inbox::Message;
use detached_core::sessions::tasks::List as TasksList;
use gpui_kit::{App, Context};
use kernel::inbox::{DETACHED, Messages, View, workers};
use kernel::workset::{agents, tasks as workset_tasks};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::Icon;
use kit::controls::dot;
use kit::patterns::{ListRow, list_row};
use kit::tokens::ICON_SMALL;

use super::{CardKind, Team, cards, display_name};
use crate::{chat, util};

const LAST: usize = 8;
const PER_INBOX: usize = 2;

/// The mission's chats and workers, with those who write to them.
fn members(inbox: &View, cx: &App) -> Vec<String> {
    let w = Workspace::get(cx);
    let (scope, set) = (w.scope().id(), w.session_id());
    let chats = chat::open(cx).into_iter().filter_map(|(.., c)| {
        let c = c.read(cx);
        let own = c.owned_by(&scope.workspace, set);
        c.conversation(cx).filter(|_| own).map(String::from)
    });
    let own = |of: &(String, String)| of.0 == scope.workspace && of.1 == set;
    let runs = workers(scope, cx).filter_map(|s| {
        let run = s.read(cx);
        run.id
            .clone()
            .filter(|_| run.who.workset.as_ref().is_some_and(own))
    });
    let own: Vec<String> = chats.chain(runs).collect();
    let others = own.iter().filter_map(|id| inbox.group(id));
    let others = others.flat_map(|g| g.members.iter().cloned());
    let mut seen = HashSet::new();
    (own.iter().cloned().chain(others))
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

fn pick<'a>(inboxes: &[(&'a String, &'a [Message])]) -> Vec<(&'a String, &'a Message)> {
    let mut dated: Vec<_> = inboxes
        .iter()
        .enumerate()
        .flat_map(|(i, (to, msgs))| {
            msgs.iter()
                .enumerate()
                .filter_map(move |(j, m)| Some((m.at?, j, i, *to, m)))
        })
        .collect();
    dated.sort_by(|a, b| (b.0, b.1, b.2).cmp(&(a.0, a.1, a.2)));
    let mut out: Vec<_> = dated
        .into_iter()
        .take(LAST)
        .map(|(.., to, m)| (to, m))
        .collect();
    if out.len() < LAST {
        for step in 0..PER_INBOX {
            for (to, msgs) in inboxes {
                if out.len() >= LAST {
                    break;
                }
                let mut undated = msgs.iter().rev().filter(|m| m.at.is_none());
                if let Some(m) = undated.nth(step) {
                    out.push((*to, m));
                }
            }
        }
    }
    out
}

pub(super) fn rows(
    open: &HashSet<(String, String)>,
    tasks: Option<&TasksList>,
    cx: &Context<Team>,
) -> Vec<ListRow> {
    let w = Workspace::get(cx);
    let Some(inbox) = Messages::in_scope(w.scope().id(), cx) else {
        return vec![];
    };
    let members = members(inbox, cx);
    let mut workers = cards(cx);
    workers.retain(|card| card.kind == CardKind::Worker);
    let name = |id: &str| {
        if id == DETACHED {
            return "Detached".into();
        }
        if let Some(card) = workers.iter().find(|card| card.key == id) {
            return display_name(card, tasks, cx);
        }
        if let Some(task) = tasks.and_then(|list| workset_tasks::of(list, id)) {
            return agents::name(Some(&task.title), None, None);
        }
        chat::name_of(id, cx)
    };
    let inboxes: Vec<_> = members.iter().map(|to| (to, inbox.inbox(to))).collect();
    let told = pick(&inboxes).into_iter().enumerate().map(|(i, (to, m))| {
        let (tone, word) = match m.read {
            true => (Tone::Dim, "Read"),
            false => (Tone::Waits, "Not read yet"),
        };
        let text = short_ids(m.said());
        let key = (to.clone(), m.id.clone());
        let unfolded = open.contains(&key);
        let row = list_row(
            ("team.message", i),
            format!("{} to {}", name(&m.from), name(to)),
        )
        .leading(dot(tone, word))
        .on_click(cx.listener(move |team, _, _, cx| team.toggle_message(key.clone(), cx)));
        match unfolded {
            true => row.under(text).whole(),
            false => row.under(util::clip(&text, 160)),
        }
    });
    let here = |repo: &str| w.session_repos().iter().any(|r| r.path == repo);
    let waits = inbox
        .watches()
        .filter(|watch| members.contains(&watch.watcher) || here(&watch.repo));
    let waits = waits.enumerate().map(|(i, watch)| {
        list_row(("team.watch", i), watch.target.clone())
            .leading(Icon::History.size(ICON_SMALL))
            .aside(format!("{} waits", name(&watch.watcher)))
    });
    told.chain(waits).collect()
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

#[cfg(test)]
mod tests {
    use detached_core::inbox::Message;

    use super::pick;

    fn msg(id: &str, at: Option<i64>) -> Message {
        let mut m = Message::new(id.into(), "from".into(), id.into());
        m.at = at;
        m
    }

    #[test]
    fn short_ids_cut_hex_ids_and_uuids_but_not_numbers_or_words() {
        let text = "sha 0123456789abcdef0123, plan 3f2a9c1e-7b4d-4e8a-9f00-1234567890ab; \
                    id 123456789012345 x0123456789abcdef deadbeefcafe_x abc.";
        assert_eq!(
            super::short_ids(text),
            "sha 01234567, plan 3f2a9c1e; id 123456789012345 x0123456789abcdef deadbeefcafe_x abc."
        );
    }

    #[test]
    fn pick_orders_by_time_and_caps_undated_inboxes() {
        let lead = "lead".to_owned();
        let worker = "worker".to_owned();
        let lead_msgs = vec![msg("lead-old", Some(50)), msg("lead-new", Some(200))];
        let worker_msgs: Vec<_> = (1..=10)
            .map(|n| msg(&format!("w-{n}"), Some(n * 10)))
            .collect();
        let got = pick(&[(&lead, &lead_msgs), (&worker, &worker_msgs)]);
        let ids: Vec<_> = got.iter().map(|(_, m)| m.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "lead-new", "w-10", "w-9", "w-8", "w-7", "w-6", "w-5", "lead-old"
            ]
        );

        let old_lead = vec![msg("l1", None), msg("l2", None), msg("l3", None)];
        let old_worker: Vec<_> = (1..=10).map(|n| msg(&format!("u-{n}"), None)).collect();
        let got = pick(&[(&lead, &old_lead), (&worker, &old_worker)]);
        let ids: Vec<_> = got.iter().map(|(_, m)| m.id.as_str()).collect();
        assert_eq!(ids, ["l3", "u-10", "l2", "u-9"]);
    }
}
