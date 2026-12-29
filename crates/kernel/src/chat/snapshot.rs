use std::collections::{BTreeMap, BTreeSet, HashMap};

use detached_core::chat_settings::Choices;
use detached_core::error::{Error, Result};
use detached_core::trust::Project;
use detached_core::types::RepoInfo;
use gpui::{App, AppContext};
use serde::{Deserialize, Serialize};

use super::registry::{Chats, all, by_id, insert};
use super::settings::provider;
use super::{Chat, Cut, Next, Preparing};
use crate::calls::ScopeId;
use crate::session;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Snapshot {
    number: u32,
    repo: String,
    owner: Option<(String, String)>,
    checkouts: Vec<RepoInfo>,
    #[serde(default)]
    all_repos: bool,
    provider: String,
    #[serde(default)]
    next: Option<(String, Choices)>,
    sessions: Vec<session::Snapshot>,
    #[serde(default)]
    earlier: usize,
    topic: Option<String>,
    title: Option<String>,
    mode: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    #[serde(default)]
    disabled_plugins: BTreeSet<String>,
    review: Option<Project>,
    #[serde(default)]
    review_of: Option<String>,
    configured: bool,
    resumed: bool,
    terminal: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cut: Option<Cut>,
    #[serde(default)]
    preparing: Option<Preparing>,
}

pub(crate) fn capture(
    scope: &ScopeId,
    transcripts: &mut session::Transcripts,
    cx: &App,
) -> BTreeMap<String, Snapshot> {
    all(scope, cx)
        .map(|chat| {
            let chat = chat.read(cx);
            let snapshot = Snapshot {
                number: chat.number,
                repo: chat.repo.clone(),
                owner: chat.owner.clone(),
                checkouts: chat.checkouts.clone(),
                all_repos: chat.all_repos,
                provider: chat.provider.id.into(),
                next: (chat.next.as_ref()).map(|n| (n.provider.id.into(), n.choices.clone())),
                earlier: chat.earlier,
                sessions: chat
                    .sessions
                    .iter()
                    .map(|s| transcripts.chat(&chat.id, s.read(cx), cx))
                    .collect(),
                topic: chat.topic.clone(),
                title: chat.title(cx).map(String::from),
                mode: chat.mode.clone(),
                model: chat.model.clone(),
                effort: chat.effort.clone(),
                disabled_plugins: chat.disabled_plugins.clone(),
                review: chat.review.clone(),
                review_of: chat.review_of.clone(),
                configured: chat.configured,
                resumed: chat.resumed,
                terminal: chat.terminal,
                cut: chat.cut,
                preparing: chat.preparing.clone(),
            };
            (chat.id.clone(), snapshot)
        })
        .collect()
}

pub(crate) fn project_items(
    scope: &ScopeId,
    updates: session::ChatDeltas,
    cx: &mut App,
) -> Result<()> {
    for (id, mut entries) in updates {
        let chat = by_id(scope, &id, cx).ok_or_else(crate::calls::invalid)?;
        chat.update(cx, |chat, cx| {
            for session in &chat.sessions {
                if let Some(items) = entries.remove(session.read(cx).entry_id()) {
                    session.update(cx, |s, cx| s.project_items(items, cx))?;
                }
            }
            if !entries.is_empty() {
                return Err(crate::calls::invalid());
            }
            cx.notify();
            Ok(())
        })?;
    }
    Ok(())
}

pub(crate) fn project(
    scope: &ScopeId,
    mut patch: BTreeMap<String, Option<Snapshot>>,
    fresh: bool,
    cx: &mut App,
) -> Result<()> {
    if fresh {
        for chat in all(scope, cx) {
            patch.entry(chat.read(cx).id.clone()).or_insert(None);
        }
        cx.default_global::<Chats>();
    }
    for (id, snapshot) in patch {
        let Some(snapshot) = snapshot else {
            if let Some(chat) = cx
                .default_global::<Chats>()
                .chats
                .get_mut(scope)
                .and_then(|chats| chats.remove(&id))
            {
                chat.update(cx, |_, cx| cx.notify());
            }
            continue;
        };
        let existed = by_id(scope, &id, cx);
        let before = existed.as_ref().map(|chat| chat.read(cx).summary(cx));
        let chat = existed.unwrap_or_else(|| {
            let chat = cx.new(|_| {
                let mut chat = Chat::new(
                    scope.clone(),
                    snapshot.repo.clone(),
                    snapshot.number,
                    snapshot.owner.clone(),
                    vec![],
                    provider(&snapshot.provider),
                    Choices::default(),
                );
                chat.id = id;
                chat
            });
            insert(scope.clone(), chat.clone(), cx);
            chat
        });
        chat.update(cx, |chat, cx| {
            let had = chat.conversation(cx).is_some();
            let previous: HashMap<_, _> = chat
                .sessions
                .iter()
                .map(|s| (s.read(cx).entry_id().to_owned(), s))
                .collect();
            chat.sessions = snapshot
                .sessions
                .into_iter()
                .map(|s| {
                    let existing = previous.get(&s.entry_id).copied();
                    s.project(scope, existing, cx)
                })
                .collect::<Result<_>>()?;
            chat.owner = snapshot.owner;
            chat.checkouts = snapshot.checkouts;
            chat.all_repos = snapshot.all_repos;
            chat.provider = provider(&snapshot.provider);
            chat.next = snapshot.next.map(|(id, choices)| Next {
                provider: provider(&id),
                choices,
            });
            chat.earlier = snapshot.earlier.min(chat.sessions.len().saturating_sub(1));
            chat.topic = snapshot.topic;
            chat.title = snapshot.title;
            chat.mode = snapshot.mode;
            chat.model = snapshot.model;
            chat.effort = snapshot.effort;
            chat.disabled_plugins = snapshot.disabled_plugins;
            (chat.review, chat.review_of) = (snapshot.review, snapshot.review_of);
            chat.configured = snapshot.configured;
            chat.resumed = snapshot.resumed;
            chat.terminal = snapshot.terminal;
            chat.cut = snapshot.cut;
            chat.preparing = snapshot.preparing;
            if !had {
                chat.take_draft(cx);
            }
            cx.notify();
            Ok::<_, Error>(())
        })?;
        if let Some(before) = before
            && chat.read(cx).summary(cx) != before
        {
            cx.default_global::<Chats>();
        }
    }
    Ok(())
}
