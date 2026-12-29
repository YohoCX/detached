//! What opens a chat: a new mission, a worker's, one more on a checkout, a past conversation.

use std::sync::Arc;

use super::*;
use crate::ui_state;

/// What an agent reads of the conversation its mission goes on with, in the mission's own folder.
pub const EARLIER: &str = "earlier-chat.md";

/// Why a past conversation cannot go on.
pub const GONE: &str = "Folder is gone; open this chat read-only from History.";

/// A chat to show: its workset, folder, conversation and first prompt.
type Place = (
    String,
    Option<String>,
    Option<(&'static Provider, String)>,
    Option<(String, Prompt)>,
);

pub(in crate::calls) fn open(open: OpenChat, scope: &ScopeId, cx: &mut App) -> Task<Result<Reply>> {
    let scope = scope.clone();
    let core = crate::core(cx).clone();
    match open {
        OpenChat::Worker { entry } => return Task::ready(worker(&entry, &scope, cx)),
        OpenChat::Mission => return mission(scope, None, cx),
        OpenChat::Start(start) => return begin(scope, *start, cx),
        OpenChat::GoOn(earlier) => return mission(scope, Some(earlier), cx),
        OpenChat::Tab {
            workset,
            repo,
            n,
            gone,
        } => return tab(scope, workset, repo, n, gone, cx),
        _ => {}
    }
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            // The index says which place a conversation just out of History had.
            let (ready, indexed) = oneshot::channel();
            cx.update(|cx| chat::when_indexed(cx, move |_| _ = ready.send(())));
            _ = indexed.await;
            let mut past = None;
            if let OpenChat::New {
                workset,
                repo: None,
                prompt: None,
            } = &open
                && workset != MAIN
            {
                match cx.update(|cx| own(workset, &scope, cx)) {
                    Some(Own::Open(chat)) => {
                        return Ok(cx.update(|cx| opened(&chat, &scope, workset.clone(), cx)));
                    }
                    Some(Own::Past(resume)) => past = Some(resume),
                    None => {}
                }
            }
            let ws = scope.workspace.clone();
            let find = move || match past {
                Some(past) => find(&core, &ws, past),
                None => find(&core, &ws, open),
            };
            let place = cx.update(|cx| crate::blocking::run(cx, find)).await?;
            cx.update(|cx| match place {
                Some(place) => show(place, &scope, cx),
                None => {
                    session::history_changed(cx);
                    Err(error(GONE))
                }
            })
        },
    )
}

enum Own {
    Open(Entity<Chat>),
    Past(OpenChat),
}

/// The one chat a mission has, of which who asks for a new one may not have heard yet.
fn own(workset: &str, scope: &ScopeId, cx: &App) -> Option<Own> {
    let core = crate::core(cx);
    let ws = scope.workspace.as_str();
    let is_own = |folder: &str| sessions::chat_owner(core, folder) == Some((ws, workset));
    if let Some(chat) = chat::all(scope, cx).find(|c| is_own(&c.read(cx).repo)) {
        return Some(Own::Open(chat.clone()));
    }
    let (id, provider, folder, _) = chat::placed(ws, workset, cx)
        .into_iter()
        .find(|(_, _, folder, _)| is_own(folder))?;
    Some(Own::Past(OpenChat::Resume {
        workset: workset.into(),
        repo: folder.into(),
        provider: provider.id.into(),
        id: id.into(),
    }))
}

fn worker(entry: &str, scope: &ScopeId, cx: &mut App) -> Result<Reply> {
    let run = session::all(cx)
        .find(|s| {
            let s = s.read(cx);
            s.workspace() == scope && s.entry_id() == entry && s.is_worker()
        })
        .ok_or_else(|| error("The worker has ended"))?;
    if let Some(chat) = chat::all(scope, cx).find(|c| c.read(cx).sessions.contains(&run)) {
        let workset = chat.read(cx).owner().map_or(MAIN, |(_, id)| id).into();
        return Ok(opened(chat, scope, workset, cx));
    }
    let s = run.read(cx);
    let workset: String = s.who.workset.as_ref().map_or(MAIN, |(_, id)| id).into();
    let repo = s.spec.repo.clone();
    let number = chat::next_number(scope, &repo, cx);
    let checkouts = s.who.repos_in(scope, cx).to_vec();
    let chat = chat::local(
        scope.workspace.clone(),
        workset.clone(),
        repo,
        number,
        checkouts,
        cx,
    );
    chat.update(cx, |chat, cx| chat.attach_worker(run, cx));
    Ok(opened(&chat, scope, workset, cx))
}

fn mission(scope: ScopeId, earlier: Option<Earlier>, cx: &mut App) -> Task<Result<Reply>> {
    if !chat::can_start(cx) {
        return Task::ready(Err(error("Enable an agent to start a mission")));
    }
    let core = crate::core(cx).clone();
    let done = crate::blocking::run(cx, move || -> Result<_> {
        let earlier = earlier.map(|e| Ok::<_, Error>((provider(&e.provider)?, e.read(&core)?, e)));
        let earlier = earlier.transpose()?;
        let workspace = (!scope.workspace.is_empty()).then_some(scope.workspace.as_str());
        let (workspace, mut set) = sessions::new_mission(&core, workspace)?;
        let repo = scratch(&core, &workspace, &set.id)?;
        let mut agent = None;
        if let Some((provider, text, e)) = earlier {
            sessions::prepare_chat(&core, &repo)?;
            std::fs::write(Path::new(&repo).join(EARLIER), text)?;
            // A title that no mission may have leaves the usual name.
            if let Ok(name) = sessions::name_by_prompt(&core, &workspace, &set.id, &e.title) {
                set.name = name;
            }
            agent = Some(provider);
        }
        Ok((workspace, set, repo, agent))
    });
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let (workspace, set, repo, agent) = done.await?;
            cx.update(|cx| {
                let scope = ScopeId::local(workspace);
                crate::workset::publish(&scope, Some(&set), cx);
                let chat =
                    chat::local(scope.workspace.clone(), set.id.clone(), repo, 0, vec![], cx);
                chat.update(cx, |chat, cx| {
                    if let Some(agent) = agent {
                        chat.set_provider(agent, cx);
                    }
                    chat.check_trust(cx);
                });
                Ok(opened(&chat, &scope, set.id, cx))
            })
        },
    )
}

/// The last missions that `Start` began: its receipt, their workspace and id.
const BEGUN: &str = "missions.begun";
const BEGUNS: usize = 32;
type Begun = (String, String, String);

/// One start at a time: the same one may come again before the first has made its mission.
#[derive(Default)]
struct OneStart(Arc<futures::lock::Mutex<()>>);

impl gpui::Global for OneStart {}

fn begin(scope: ScopeId, start: Start, cx: &mut App) -> Task<Result<Reply>> {
    let agent = match provider(&start.provider) {
        Ok(p) if chat::provider_config(cx).shows(p) => p,
        _ => return Task::ready(Err(error("This agent is not available"))),
    };
    if let Err(e) = whole(&start.prompt) {
        return Task::ready(Err(e));
    }
    let core = crate::core(cx).clone();
    let one = cx.default_global::<OneStart>().0.clone();
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let _one = one.lock().await;
            let begun = cx.update(|cx| {
                let all: Vec<Begun> = ui_state::get(BEGUN, cx).unwrap_or_default();
                all.into_iter()
                    .rfind(|b| Some(&b.0) == start.receipt.as_ref())
            });
            if let Some((_, ws, id)) = begun {
                let at = ScopeId::local(ws.clone());
                let open = OpenChat::New {
                    workset: id.clone(),
                    repo: None,
                    prompt: None,
                };
                let live = move || {
                    let set = sessions::get(&core, &ws, &id);
                    set.is_ok_and(|set| set.archived.is_none())
                };
                if cx.update(|cx| crate::blocking::run(cx, live)).await {
                    return cx.update(|cx| self::open(open, &at, cx)).await;
                }
            }
            let made = cx.update(|cx| mission(scope, None, cx));
            let Reply::ChatOpened(at) = made.await? else {
                return Err(invalid());
            };
            cx.update(|cx| {
                let scope = ScopeId::local(at.workspace.clone());
                let chat = chat::by_id(&scope, &at.id, cx).ok_or_else(invalid)?;
                chat.update(cx, |chat, cx| {
                    chat.set_provider(agent, cx);
                    if let Some(model) = start.model {
                        chat.set(Setting::Model(model), cx)?;
                    }
                    if let Some(effort) = start.effort {
                        chat.set(Setting::Effort(effort), cx)?;
                    }
                    let mut first = Submission::from(start.prompt);
                    first.prompt.chips.clear();
                    check(chat, &first.prompt, cx)?;
                    chat.begin(start.begin, first, cx);
                    Ok::<_, Error>(())
                })?;
                if let Some(receipt) = start.receipt {
                    let mut all: Vec<Begun> = ui_state::get(BEGUN, cx).unwrap_or_default();
                    all.push((receipt, at.workspace.clone(), at.workset.clone()));
                    ui_state::set(BEGUN, &all[all.len().saturating_sub(BEGUNS)..], cx);
                }
                Ok(Reply::ChatOpened(at))
            })
        },
    )
}

impl Earlier {
    /// The conversation as Markdown: a new conversation cannot take over another folder's, nor
    /// another agent's.
    fn read(&self, core: &AppState) -> Result<String> {
        let updates =
            session::read_whole_transcript(core, provider(&self.provider)?, &self.repo, &self.id)?;
        Ok(format_earlier(
            &self.title,
            &self.repo,
            session::messages(updates),
            TEXT_MAX,
        ))
    }
}

fn format_earlier(title: &str, repo: &str, items: Vec<Item>, limit: usize) -> String {
    let head = format!("# {title}\n\nIt was in {repo}.\n");
    let parts: Vec<String> = items
        .into_iter()
        .filter_map(|item| match item {
            Item::User(_) if item.own_line().is_some() => None,
            Item::User(words) => Some(format!("\n## The person\n\n{words}\n")),
            Item::Attached(files) => {
                let names: Vec<_> = files.into_iter().map(|file| file.name).collect();
                Some(format!("\n- Attached: {}\n", names.join(", ")))
            }
            Item::Text(words) => Some(format!("\n## The agent\n\n{words}\n")),
            Item::Note(line) => Some(format!("\n---\n\n{line}\n")),
            Item::Tool(tool) => Some(format!(
                "\n- {}\n",
                tool.title.or(tool.kind).unwrap_or_default()
            )),
            _ => None,
        })
        .collect();
    let total = head.len() + parts.iter().map(String::len).sum::<usize>();
    if total <= limit {
        return std::iter::once(head).chain(parts).collect();
    }
    let notice = "\nEarlier messages were left out to keep this file short.\n";
    let room = limit.saturating_sub(head.len() + notice.len());
    let mut used = 0;
    let mut keep = parts.len();
    for (i, part) in parts.iter().enumerate().rev() {
        if used + part.len() > room {
            break;
        }
        used += part.len();
        keep = i;
    }
    let mut text = head;
    text.push_str(notice);
    if keep == parts.len() {
        if let Some(last) = parts.last()
            && room > 0
        {
            let mut at = last.len().saturating_sub(room);
            while !last.is_char_boundary(at) {
                at += 1;
            }
            text.push_str(&last[at..]);
        }
    } else {
        for part in &parts[keep..] {
            text.push_str(part);
        }
    }
    text
}

/// None when the conversation's folder is gone.
fn find(core: &AppState, ws: &str, open: OpenChat) -> Result<Option<Place>> {
    match open {
        OpenChat::New {
            workset,
            repo,
            prompt,
        } => {
            let repo = match repo {
                Some(repo) => Some(repo),
                None if workset == MAIN => None,
                None => Some(scratch(core, ws, &workset)?),
            };
            Ok(Some((workset, repo, None, prompt)))
        }
        OpenChat::Resume {
            workset,
            repo,
            provider: p,
            id,
        } => {
            let provider = provider(&p)?;
            if !Path::new(&repo).is_dir() {
                let _ = detached_core::chat_index::archive(core, &id, true);
                return Ok(None);
            }
            let spec = Spec::new(provider, &repo, Kind::Chat);
            if !session::listed(core, &spec)?.iter().any(|p| p.id == id) {
                return Err(error("The conversation is no longer available"));
            }
            let workset = sessions::chat_owner(core, &repo)
                .filter(|(workspace, _)| *workspace == ws)
                .map_or(workset, |(_, id)| id.to_owned());
            Ok(Some((workset, Some(repo), Some((provider, id)), None)))
        }
        OpenChat::Mission
        | OpenChat::Start(_)
        | OpenChat::GoOn(_)
        | OpenChat::Worker { .. }
        | OpenChat::Tab { .. } => unreachable!(),
    }
}

/// Refuses a chat in `workset` where none can open.
fn may_open(workset: &str, scope: &ScopeId, cx: &mut App) -> Result<()> {
    if !chat::can_start(cx) {
        return Err(error("Enable an agent to open a chat"));
    }
    let mut sets = Workspace::get(cx).sessions_in(scope).iter();
    if workset != MAIN && !sets.any(|s| s.id == workset && s.visible()) {
        return Err(error("The workset is no longer available"));
    }
    Ok(())
}

/// Opens the chat of a tab as a restart of this machine does; `Written` when it has ended, or its
/// folder is `gone` and who asks cannot read that.
fn tab(
    scope: ScopeId,
    workset: String,
    repo: String,
    n: u32,
    gone: bool,
    cx: &mut App,
) -> Task<Result<Reply>> {
    let (tx, rx) = oneshot::channel();
    chat::when_indexed(cx, move |cx| {
        let open = |cx: &mut App| {
            if let Some(chat) = chat::find(&scope, &workset, &repo, n, cx) {
                return Ok(opened(&chat, &scope, workset, cx));
            }
            let ws = scope.workspace.clone();
            let past = chat::archived_at_cached(&ws, &workset, &repo, n, cx);
            let is_gone = !Path::new(&repo).is_dir();
            if past.as_ref().is_some_and(|past| past.archived) {
                return Ok(Reply::Written);
            }
            if let Some(past) = past.filter(|_| is_gone) {
                session::archive(past.id.clone(), true, cx).detach();
                return Ok(match gone {
                    true => Reply::ChatGone(Earlier {
                        provider: past.provider.id.into(),
                        repo: past.repo,
                        id: past.id,
                        title: past.title,
                    }),
                    false => Reply::Written,
                });
            }
            may_open(&workset, &scope, cx)?;
            let checkouts: Vec<_> = Waiting::get(cx).checkouts(&ws, &workset).cloned().collect();
            if !belongs(&repo, &workset, &checkouts, &scope, cx) {
                return Err(error("The chat folder is outside this workset"));
            }
            let chat = chat::local(ws, workset.clone(), repo, n, checkouts, cx);
            chat::restore(&chat, cx);
            chat.update(cx, |chat, cx| chat.check_trust(cx));
            Ok(opened(&chat, &scope, workset, cx))
        };
        let _ = tx.send(open(cx));
    });
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |_| rx.await.unwrap_or_else(|_| Err(crate::app_closed())),
    )
}

fn show(place: Place, scope: &ScopeId, cx: &mut App) -> Result<Reply> {
    let (workset, repo, past, prompt) = place;
    may_open(&workset, scope, cx)?;
    if let Some((provider, id)) = &past {
        if !chat::provider_config(cx).shows(provider) {
            return Err(error("This agent is disabled on the host"));
        }
        if let Some(chat) = chat::all(scope, cx)
            .find(|c| c.read(cx).provider.id == provider.id && c.read(cx).shows(id, cx))
            .cloned()
        {
            let workset = chat.read(cx).owner().map_or(MAIN, |(_, id)| id).to_owned();
            return Ok(opened(&chat, scope, workset, cx));
        }
    }
    if let Some((receipt, _)) = &prompt
        && let Some(existing) = chat::all(scope, cx).find(|c| {
            c.read(cx).owned_by(&scope.workspace, &workset)
                && c.read(cx).prompt_state(receipt, cx).is_some()
        })
    {
        return Ok(opened(existing, scope, workset, cx));
    }
    let checkouts: Vec<_> = Waiting::get(cx)
        .checkouts(&scope.workspace, &workset)
        .cloned()
        .collect();
    let main_session = workset == MAIN && repo.is_none();
    let repo = match repo {
        Some(repo) => repo,
        None => main_chat_folder(&checkouts).ok_or_else(|| error("Select a checkout"))?,
    };
    if !belongs(&repo, &workset, &checkouts, scope, cx) {
        return Err(error("The chat folder is outside this workset"));
    }
    let had = (past.as_ref()).and_then(|(_, id)| chat::number_of(id, scope, &workset, &repo, cx));
    let n = had.unwrap_or_else(|| chat::next_number(scope, &repo, cx));
    let chat = chat::local(
        scope.workspace.clone(),
        workset.clone(),
        repo,
        n,
        checkouts,
        cx,
    );
    chat.update(cx, |chat, cx| -> Result<()> {
        if main_session {
            chat.all_repos = true;
        }
        if let Some((provider, id)) = past {
            chat.open_past(provider, id, cx);
        }
        chat.check_trust(cx);
        if let Some((receipt, prompt)) = prompt {
            send(chat, Submission::new(prompt, Some(receipt)), cx)?;
        }
        Ok(())
    })?;
    Ok(opened(&chat, scope, workset, cx))
}

/// Whether a chat of `workset` may work in `folder`.
fn belongs(
    folder: &str,
    workset: &str,
    checkouts: &[detached_core::types::RepoInfo],
    scope: &ScopeId,
    cx: &App,
) -> bool {
    let place = Path::new(folder);
    let checkout = checkouts.iter().any(|r| {
        r.path == folder
            || workset == MAIN
                && Path::new(&r.path).starts_with(place)
                && place.starts_with(&r.folder)
    }) || workset == MAIN
        && crate::settings::Settings::get(cx)
            .workspaces
            .iter()
            .find(|w| w.id == scope.workspace)
            .is_some_and(|w| w.folders.iter().any(|folder| Path::new(folder) == place));
    let scratch =
        sessions::chat_owner(crate::core(cx), folder) == Some((scope.workspace.as_str(), workset));
    place.is_absolute() && (checkout || scratch)
}

fn main_chat_folder(checkouts: &[detached_core::types::RepoInfo]) -> Option<String> {
    let first = checkouts.first()?;
    if checkouts.iter().all(|r| r.folder == first.folder) {
        Some(first.folder.clone())
    } else {
        Some(first.path.clone())
    }
}

fn scratch(core: &AppState, workspace: &str, workset: &str) -> Result<String> {
    let root =
        sessions::chat_root(core, workspace, workset).ok_or_else(|| error("Select a checkout"))?;
    Ok(root.join(&random()[..16]).to_string_lossy().into_owned())
}

fn opened(chat: &Entity<Chat>, scope: &ScopeId, workset: String, cx: &App) -> Reply {
    let chat = chat.read(cx);
    Reply::ChatOpened(ChatRef {
        workspace: scope.workspace.clone(),
        workset,
        id: chat.id().into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn earlier_handover_keeps_the_newest_messages_within_its_limit() {
        let items = vec![
            Item::User("older".into()),
            Item::Note("The conversation was compacted here".into()),
            Item::User("recent".into()),
            Item::Text("latest answer".into()),
        ];
        let full = format_earlier("Chat", "/repo", items.clone(), 10_000);
        assert!(full.contains("older") && full.contains("compacted") && full.contains("latest"));
        assert!(!full.contains("Earlier messages were left out"));

        let capped = format_earlier("Chat", "/repo", items, 135);
        assert!(capped.len() <= 135, "{}", capped.len());
        assert!(capped.contains("Earlier messages were left out"));
        assert!(capped.contains("recent") && capped.contains("latest answer"));
        assert!(!capped.contains("older"));
    }
}
