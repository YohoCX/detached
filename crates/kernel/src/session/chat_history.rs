use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use detached_core::adapters::Provider;
use detached_core::backend::{self, Spec, Update};
use detached_core::chat_index;
use detached_core::error::{Error, Result};
use detached_core::run_record;
use detached_core::sessions::{self, ledger, ledger::Record};
use detached_core::state::AppState;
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
    let (scope, core) = (scope.clone(), crate::core(cx).clone());
    let closed = || Err(crate::app_closed());
    crate::spawn_or(cx, closed, async move |cx| {
        let asked = asked.await;
        let away = !scope.is_connected();
        let job = move || match asked {
            Ok(lines) => {
                let record = Record::now(lines);
                record.keep(&core, &host).ok();
                Ok(record)
            }
            Err(error) => (Record::kept(&core, &host).filter(|_| away)).ok_or(error),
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
