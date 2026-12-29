use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Duration;

use detached_core::adapters::{PROVIDERS, Provider};
use detached_core::backend::{self, Spec, Update};
use detached_core::chat_index;
use detached_core::error::{Error, Result};
use detached_core::run_record;
use detached_core::sessions::{self, ledger, ledger::Record};
use detached_core::state::{AppState, Cancel};
use gpui::{App, Entity, Task};

use crate::blocking::{self, FRAME};
use crate::calls::{Machine, Scope};
use crate::inbox;
use crate::resource::{self, Policy, Resource};

use super::own::without_news;
use super::{Item, Sessions, all, backend_for, history_changed};

/// The past sessions in the spec's folder, newest first, each archived as the host's index says.
pub fn past(spec: Spec, cx: &App) -> Task<Result<Vec<backend::Past>>> {
    let core = crate::core(cx).clone();
    blocking::run(cx, move || listed(&core, &spec))
}

pub(crate) fn listed(core: &AppState, spec: &Spec) -> Result<Vec<backend::Past>> {
    chat_index::retry_pending(core);
    let mut all = backend_for(core, spec.provider).past(core, spec)?;
    for p in &mut all {
        p.cwd = Some(spec.repo.clone());
    }
    apply_index(core, spec.provider, &mut all);
    Ok(all)
}

fn apply_index(core: &AppState, provider: &Provider, all: &mut Vec<backend::Past>) {
    let index = chat_index::index(core);
    all.retain_mut(|p| {
        p.provider = provider.id.into();
        if let Some(e) = index.get(&p.id) {
            p.owned = e.owner.as_deref() == Some(provider.id);
            if p.owned
                && let Some(cwd) = e
                    .cwd
                    .as_ref()
                    .filter(|p| sessions::chat_owner(core, p).is_some())
            {
                p.cwd = Some(cwd.clone());
            }
            p.tag = e.archived.then(|| "archived".into());
            if let Some(title) = &e.title {
                p.title.clone_from(title);
            }
            return !e.deleted_by.iter().any(|id| id == provider.id);
        }
        true
    });
}

/// The missions of the machine of `scope`; the last it gave, while it does not answer.
pub fn missions_of(scope: &Scope, cx: &App) -> Task<Result<Record>> {
    let asked = scope.ledger(cx);
    let Machine::Host(host) = scope.id().machine.clone() else {
        return cx.spawn(async move |_| asked.await.map(Record::now));
    };
    let core = crate::core(cx).clone();
    let closed = || Err(crate::app_closed());
    crate::spawn_or(cx, closed, async move |cx| {
        let asked = asked.await;
        let job = move || match asked {
            Ok(lines) => {
                let record = Record::now(lines);
                record.keep(&core, &host).ok();
                Ok(record)
            }
            Err(error) => match Record::kept(&core, &host) {
                Some(mut record) => {
                    record.kept = true;
                    Ok(record)
                }
                None => Err(error),
            },
        };
        cx.update(|cx| blocking::run(cx, job)).await
    })
}

/// Drops the record of a machine that is not paired any more.
pub fn forget_missions_of(host: String, cx: &App) {
    let core = crate::core(cx).clone();
    blocking::run(cx, move || ledger::forget(&core, &host)).detach();
}

pub const fn history_policy<T>() -> Policy<T> {
    Policy {
        fresh_for: Some(Duration::from_secs(60)),
        poll: None,
    }
}

pub fn scoped_past(
    scope: crate::calls::Scope,
    query: crate::calls::ChatQuery,
    key: String,
    cx: &mut App,
) -> Entity<Resource<Vec<backend::Past>>> {
    resource::named_for_view(
        cx,
        scope,
        key,
        history_policy(),
        vec![resource::On::ChatHistory],
        move |scope, cx| scope.chat_history(cx, query.clone()),
    )
}

pub fn past_of(
    provider: &'static Provider,
    folder: &str,
    cx: &mut App,
) -> Entity<Resource<Vec<backend::Past>>> {
    let folder = folder.to_string();
    resource::get_for_view(cx, format!("past:{}:{folder}", provider.id), || {
        Resource::new(history_policy(), move |cx| {
            let core = crate::core(cx).clone();
            let spec = Spec::new(provider, &folder, backend::Kind::Chat);
            move || listed(&core, &spec)
        })
        .on(resource::On::ChatHistory)
    })
}

pub(crate) fn history(
    core: &AppState,
    provider: &'static Provider,
    folders: &[String],
) -> backend::History {
    let mut history = backend_for(core, provider).archive_past(core, provider, folders);
    apply_index(core, provider, &mut history.chats);
    history
}

/// A transcript as the messages and tool calls it shows, the chunks of each put together.
pub fn messages(updates: Vec<Update>) -> Vec<Item> {
    let mut out: Vec<Item> = vec![];
    let mut split = false;
    let mut tools = HashMap::new();
    for update in updates {
        match update {
            Update::Tool(tool) => {
                if let Some(&i) = tools.get(&tool.id) {
                    if let Item::Tool(was) = &mut out[i] {
                        was.update(tool.hidden());
                    }
                } else {
                    tools.insert(tool.id.clone(), out.len());
                    out.push(Item::Tool(tool.hidden()));
                }
            }
            Update::User(text) => match (out.last_mut(), without_news(&text)) {
                (_, "") => {}
                (Some(Item::User(was)), text) if !split => was.push_str(text),
                (_, text) => out.push(Item::User(text.into())),
            },
            Update::Text(text) => match out.last_mut() {
                Some(Item::Text(was)) if !split => was.push_str(&text),
                _ => out.push(Item::Text(text)),
            },
            Update::Attached(chips) => out.push(Item::Attached(chips)),
            Update::Note(text) => {
                tools.clear();
                out.push(Item::Note(text));
            }
            _ => {
                split = true;
                continue;
            }
        }
        split = matches!(out.last(), Some(Item::Tool(_) | Item::Note(_)));
    }
    out
}

/// What was said, without the values an agent set.
fn read_transcript(
    core: &AppState,
    provider: &'static Provider,
    repo: &str,
    id: &str,
) -> Result<Vec<Update>> {
    let spec = Spec::new(provider, repo, backend::Kind::Chat);
    let mut updates = backend_for(core, provider).transcript(core, &spec, id)?;
    for update in &mut updates {
        if let Update::Tool(tool) = update {
            **tool = std::mem::take(&mut **tool).hidden();
        }
    }
    Ok(updates)
}

/// The conversation of `id` joined with every earlier one its chat had, with handover lines.
pub(crate) fn read_whole_transcript(
    core: &AppState,
    provider: &'static Provider,
    repo: &str,
    id: &str,
) -> Result<Vec<Update>> {
    let index = chat_index::index(core);
    let chain = crate::chat::earlier_in(&index, id);
    if chain.is_empty() {
        return read_transcript(core, provider, repo, id);
    }
    let mut all = Vec::new();
    let mut last: Option<&'static Provider> = None;
    for (p, cid, cwd) in chain {
        let Ok(part) = read_transcript(core, p, cwd.as_deref().unwrap_or(repo), &cid) else {
            continue;
        };
        if part.is_empty() {
            continue;
        }
        if let Some(prev) = last {
            all.push(Update::Note(super::renew::divider(prev.id != p.id, p)));
        }
        all.extend(part);
        last = Some(p);
    }
    let head = read_transcript(core, provider, repo, id)?;
    if !head.is_empty() {
        if let Some(prev) = last {
            all.push(Update::Note(super::renew::divider(
                prev.id != provider.id,
                provider,
            )));
        }
        all.extend(head);
    }
    Ok(all)
}

/// Conversation ids of `workspace` whose saved user or agent words contain `query`.
pub(crate) fn search_words(
    core: &AppState,
    workspace: &str,
    query: &str,
    folders: &[String],
    cancel: &Cancel,
) -> Result<Vec<String>> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Ok(vec![]);
    }
    let mut seen = HashSet::new();
    let mut chats = Vec::new();
    let mut unhomed = false;
    let index = chat_index::index(core);
    for (id, entry) in &index {
        if entry.archived {
            continue;
        }
        let provider = entry
            .home
            .as_ref()
            .and_then(|h| h.provider.as_deref())
            .or(entry.owner.as_deref())
            .and_then(|p| PROVIDERS.into_iter().find(|one| one.id == p));
        let Some(provider) = provider else { continue };
        if entry.deleted_by.iter().any(|d| d == provider.id) {
            continue;
        }
        let Some(cwd) = entry.cwd.as_deref() else {
            unhomed = true;
            continue;
        };
        let belongs = entry
            .home
            .as_ref()
            .is_some_and(|h| h.workspace == workspace)
            || (entry.home.is_none()
                && (sessions::chat_owner(core, cwd).is_some_and(|(ws, _)| ws == workspace)
                    || folders.iter().any(|f| f == cwd)));
        if belongs && seen.insert(id.clone()) {
            chats.push((provider, cwd.to_owned(), id.clone()));
        }
    }
    if unhomed && !folders.is_empty() {
        for provider in PROVIDERS {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            for past in history(core, provider, folders).chats {
                if past.owned
                    && !past.archived()
                    && let Some(cwd) = past.cwd
                    && seen.insert(past.id.clone())
                {
                    chats.push((provider, cwd, past.id));
                }
            }
        }
    }
    let mut found = Vec::new();
    for (provider, repo, id) in chats {
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        let Ok(updates) = read_transcript(core, provider, &repo, &id) else {
            continue;
        };
        let matched = messages(updates).into_iter().any(|item| match item {
            Item::Text(text) => text.to_lowercase().contains(&needle),
            _ => item
                .asked()
                .is_some_and(|text| text.to_lowercase().contains(&needle)),
        });
        if matched {
            found.push(id);
        }
    }
    Ok(found)
}

pub fn transcript<T: Send + 'static>(
    provider: &'static Provider,
    repo: String,
    id: String,
    map: impl FnOnce(Vec<Update>) -> T + Send + 'static,
    cx: &App,
) -> Task<Result<T>> {
    let core = crate::core(cx).clone();
    blocking::run(cx, move || {
        read_transcript(&core, provider, &repo, &id).map(map)
    })
}

pub fn owned(provider: &'static Provider, id: String, cx: &App) -> Task<bool> {
    let core = crate::core(cx).clone();
    blocking::run(cx, move || chat_index::owned(&core, &id, provider.id))
}

/// Archives or unarchives the past session `id` in the host's index.
pub fn archive(id: String, archived: bool, cx: &App) -> Task<Result<()>> {
    let core = crate::core(cx).clone();
    let save = blocking::run(cx, move || chat_index::archive(&core, &id, archived));
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            save.await?;
            cx.update(history_changed);
            Ok(())
        },
    )
}

/// Titles conversation `id` with `by`, for its owner or its agent.
pub fn retitle(
    id: String,
    title: String,
    by: fn(&AppState, &str, &str) -> Result<String>,
    cx: &App,
) -> Task<Result<String>> {
    let core = crate::core(cx).clone();
    let save = blocking::run(cx, move || by(&core, &id, &title));
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let title = save.await?;
            cx.update(history_changed);
            Ok(title)
        },
    )
}

pub(crate) async fn wait_closed(ids: &[String], cx: &mut gpui::AsyncApp) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let deadline = cx.background_executor().now() + Duration::from_secs(10);
    while cx.update(|cx| {
        let sessions = cx.global::<Sessions>();
        ids.iter()
            .any(|id| sessions.loading.contains(id) || sessions.open.contains_key(id))
    }) {
        if cx.background_executor().now() >= deadline {
            return Err(Error::Other("The agent is still closing this chat.".into()));
        }
        cx.background_executor().timer(FRAME).await;
    }
    Ok(())
}

/// Deletes an owned conversation and records its provider’s deletion.
pub fn delete(spec: Spec, id: String, cx: &App) -> Task<Result<()>> {
    let core = crate::core(cx).clone();
    let provider = spec.provider.id;
    let scratch = sessions::chat_owner(&core, &spec.repo).is_some();
    let gone = id.clone();
    let delete = move || {
        if !chat_index::owned(&core, &id, spec.provider.id) {
            return Err(Error::Other(
                "Only chats created by Detached can be deleted.".into(),
            ));
        }
        let index = chat_index::index(&core);
        let indexed_cwd = index.get(&id).and_then(|e| e.cwd.as_deref());
        let scratch = scratch
            && indexed_cwd == Some(spec.repo.as_str())
            && !index.iter().any(|(other, e)| {
                other != &id && e.owner.is_some() && e.cwd.as_deref() == Some(spec.repo.as_str())
            });
        backend_for(&core, spec.provider).delete(&core, &spec, &id)?;
        chat_index::deleted(&core, &id, provider)?;
        let mut repos = vec![Path::new(&spec.repo)];
        if let Some(cwd) = indexed_cwd {
            repos.push(Path::new(cwd));
        }
        let _ = run_record::delete_chat_turns(&core, &id, &repos);
        if scratch {
            sessions::remove_chat_dir(&core, &spec.repo)?;
        }
        Ok(())
    };
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            cx.update(|cx| {
                let live: Vec<_> = all(cx)
                    .filter(|s| s.read(cx).id.as_deref() == Some(gone.as_str()))
                    .collect();
                for s in live {
                    s.update(cx, |s, cx| s.end(cx));
                }
            });
            wait_closed(std::slice::from_ref(&gone), cx).await?;
            let delete = cx.update(|cx| {
                if cx.global::<Sessions>().terminal.contains_key(&gone) {
                    return Err(Error::Other(
                        "Close the terminal before deleting this chat.".into(),
                    ));
                }
                Ok(blocking::run(cx, delete))
            })?;
            delete.await?;
            cx.update(|cx| {
                history_changed(cx);
                inbox::forget(cx, gone)
            })
            .await
        },
    )
}

#[cfg(test)]
mod tests {
    use std::fs;

    use detached_core::adapters::CLAUDE;
    use detached_core::chat_index::{self, Home};
    use detached_core::git::testutil::Sandbox;
    use detached_core::state::Cancel;
    use serde_json::json;

    use super::search_words;
    use crate::calls::{Call, ChatQuery};

    fn write_transcript(dir: &std::path::Path, id: &str, user: &str, reply: &str) {
        let lines = [
            json!({
                "type": "user",
                "uuid": "u1",
                "message": {"role": "user", "content": user}
            }),
            json!({
                "type": "assistant",
                "uuid": "a1",
                "parentUuid": "u1",
                "message": {"role": "assistant", "content": [{"type": "text", "text": reply}]}
            }),
        ];
        let body = lines.map(|l| l.to_string()).join("\n");
        fs::write(dir.join(format!("{id}.jsonl")), body).unwrap();
    }

    #[test]
    fn search_words_finds_saved_user_and_assistant_words_in_workspace_only() {
        let mut sb = Sandbox::new();
        let claude = sb.path("claude");
        let projects = claude.join("projects/repo");
        fs::create_dir_all(&projects).unwrap();
        let repo = sb.path("repo");
        fs::create_dir_all(&repo).unwrap();
        let repo = repo.display().to_string();
        sb.state
            .env
            .get_mut()
            .unwrap()
            .vars
            .push(("CLAUDE_CONFIG_DIR".into(), claude.display().to_string()));
        let place = |id: &str, ws: &str, archived: bool| {
            chat_index::created_in(&sb.state, id, CLAUDE.id, Some(&repo)).unwrap();
            chat_index::place(
                &sb.state,
                id,
                &repo,
                Home {
                    workspace: ws.into(),
                    session: "s1".into(),
                    provider: Some(CLAUDE.id.into()),
                    ..Home::default()
                },
            )
            .unwrap();
            if archived {
                chat_index::archive(&sb.state, id, true).unwrap();
            }
        };
        write_transcript(&projects, "c1", "Check the quokka", "Xylophone");
        write_transcript(&projects, "c2", "Check the quokka", "Xylophone");
        write_transcript(&projects, "c3", "Check the quokka", "Xylophone");
        place("c1", "ws1", false);
        place("c2", "ws1", true);
        place("c3", "ws2", false);

        let cancel = Cancel::default();
        assert_eq!(
            search_words(&sb.state, "ws1", "QUOKKA", &[], &cancel).unwrap(),
            ["c1"]
        );
        assert_eq!(
            search_words(&sb.state, "ws1", "xylophone", &[], &cancel).unwrap(),
            ["c1"]
        );
        assert!(
            search_words(&sb.state, "ws1", "missing", &[], &cancel)
                .unwrap()
                .is_empty()
        );

        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(search_words(&sb.state, "ws1", "quokka", &[], &cancel).is_err());

        let call = Call::ChatQuery(ChatQuery::Search {
            query: "quokka".into(),
            folders: vec![],
        });
        assert_eq!(call.level(), 2);
    }
}
