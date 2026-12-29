//! What the agents of a mission wrote to each other, and what they wait for.

use std::collections::HashSet;

use gpui_kit::{App, Context};
use kernel::inbox::{DETACHED, Messages, View, workers};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::Icon;
use kit::controls::dot;
use kit::patterns::{ListRow, list_row};
use kit::tokens::ICON_SMALL;

use super::{CardKind, Team, cards, display_name};
use crate::{chat, util};

const LAST: usize = 8;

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

pub(super) fn rows(open: &HashSet<(String, String)>, cx: &Context<Team>) -> Vec<ListRow> {
    let w = Workspace::get(cx);
    let Some(inbox) = Messages::in_scope(w.scope().id(), cx) else {
        return vec![];
    };
    let members = members(inbox, cx);
    let mut workers = cards(cx);
    workers.retain(|card| card.kind == CardKind::Worker);
    let name = |id: &str| match workers.iter().find(|card| card.key == id) {
        _ if id == DETACHED => "Detached".into(),
        Some(card) => display_name(card, None, cx),
        None => chat::name_of(id, cx),
    };
    let mut told: Vec<_> = members
        .iter()
        .flat_map(|to| inbox.inbox(to).iter().map(move |m| (to, m)))
        .collect();
    let old = told.len().saturating_sub(LAST);
    let told = told.drain(old..).rev().enumerate().map(|(i, (to, m))| {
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
