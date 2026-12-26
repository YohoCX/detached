//! Archiving, unarchiving and deleting a conversation.

use detached_core::backend::{Kind, Spec};
use detached_core::error::Result;
use gpui::{App, Task};

use super::{HistoryEdit, error, provider};
use crate::calls::{Reply, ScopeId};
use crate::{chat, session, workset};

/// Archive and Delete stop the agent first.
pub(in crate::calls) fn history_edit(
    edit: HistoryEdit,
    scope: &ScopeId,
    cx: &mut App,
) -> Task<Result<Reply>> {
    let HistoryEdit {
        provider: p,
        repo,
        id,
        archived,
    } = edit;
    let provider = match provider(&p) {
        Ok(p) => p,
        Err(e) => return Task::ready(Err(e)),
    };
    let open: Vec<_> = chat::all(scope, cx)
        .filter(|c| c.read(cx).provider.id == provider.id && c.read(cx).shows(&id, cx))
        .cloned()
        .collect();
    if open.iter().any(|c| c.read(cx).terminal) {
        return Task::ready(Err(error("The conversation is in a terminal now")));
    }
    let core = crate::core(cx).clone();
    let checked = crate::blocking::run(cx, {
        let id = id.clone();
        let repo = repo.clone();
        move || {
            let spec = Spec::new(provider, &repo, Kind::Chat);
            session::listed(&core, &spec).map(|past| past.iter().any(|p| p.id == id && p.owned))
        }
    });
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            if !checked.await? {
                return Err(error(
                    "The conversation is no longer available in this folder",
                ));
            }
            if archived != Some(false) {
                let works = cx.update(|cx| {
                    let busy = open.iter().filter(|c| c.read(cx).busy(cx));
                    busy.flat_map(|c| c.read(cx).sessions.clone()).collect()
                });
                workset::end_agents(works, cx).await;
            }
            let done = cx.update(|cx| {
                if open
                    .iter()
                    .any(|c| c.read(cx).busy(cx) || c.read(cx).terminal)
                {
                    return Task::ready(Err(error("Stop the chat before changing its history")));
                }
                match archived {
                    Some(archived) => session::archive(id.clone(), archived, cx),
                    None => {
                        for chat in &open {
                            chat::close(chat, cx);
                        }
                        chat::forget_conversation(&id, cx);
                        session::delete(Spec::new(provider, &repo, Kind::Chat), id.clone(), cx)
                    }
                }
            });
            done.await?;
            if archived == Some(true) {
                cx.update(|cx| {
                    for chat in &open {
                        if !chat.read(cx).busy(cx) && !chat.read(cx).terminal {
                            chat.update(cx, |chat, cx| chat.put_by(&id, cx));
                            chat::close(chat, cx);
                        }
                    }
                });
            }
            Ok(Reply::Written)
        },
    )
}
