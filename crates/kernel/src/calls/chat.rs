use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use detached_core::adapters::{PROVIDERS, Provider};
use detached_core::backend::{History, Kind, Part, Past, Prompt, Setting, Spec, Update, random};
use detached_core::error::{Error, Result};
use detached_core::sessions::{self, MAIN};
use detached_core::state::AppState;
use gpui::{App, Entity, Task};
use serde::{Deserialize, Serialize};

use super::{Call, Reply, Scope, ScopeId, WriteOutcome, invalid};
use crate::chat::{self, Chat};
use crate::inbox::{self, MessageAction};
use crate::session::{self, Answer, Item, PromptState, RestoreAction, Submission};
use crate::waiting::{self, Waiting};
use crate::workspace::Workspace;

#[derive(Clone, Serialize, Deserialize)]
pub enum ChatQuery {
    Past {
        provider: String,
        repo: String,
    },
    Workset {
        provider: String,
        workset: String,
    },
    Archive {
        provider: String,
        folders: Vec<String>,
        #[serde(default)]
        archived: BTreeMap<String, Vec<String>>,
    },
    Transcript {
        provider: String,
        repo: String,
        id: String,
    },
    Attachments {
        paths: Vec<PathBuf>,
        repos: Vec<String>,
    },
}

#[derive(Serialize, Deserialize)]
pub struct ArchiveHistory {
    #[serde(flatten)]
    pub history: History,
    #[serde(default)]
    pub scratch: BTreeMap<String, String>,
    #[serde(default)]
    pub homes: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize)]
pub struct ChatRef {
    pub workspace: String,
    pub workset: String,
    pub id: String,
}

#[derive(Serialize, Deserialize)]
pub enum OpenChat {
    Mission,
    Worker {
        entry: String,
    },
    New {
        workset: String,
        repo: Option<String>,
        prompt: Option<(String, Prompt)>,
    },
    Resume {
        workset: String,
        repo: String,
        provider: String,
        id: String,
    },
}

#[derive(Serialize, Deserialize)]
pub enum ChatAction {
    Prompt {
        receipt: String,
        prompt: Prompt,
    },
    Stop {
        entry: String,
    },
    Messages {
        entry: String,
        action: MessageAction,
    },
    StopTask {
        entry: String,
        task: String,
    },
    Restart {
        entry: String,
    },
    Setting(Setting),
    TogglePlugin(String),
    SaveDefaults,
    Provider(String),
    Trust {
        fingerprint: String,
        accept: bool,
    },
    Restore {
        entry: String,
        change: String,
        action: RestoreAction,
    },
    End,
}

#[derive(Serialize, Deserialize)]
pub enum AskAnswer {
    Permission(Answer),
    Questions(BTreeMap<String, String>),
}

#[derive(Clone, Serialize, Deserialize)]
pub struct HistoryEdit {
    pub provider: String,
    pub repo: String,
    pub id: String,
    /// None deletes the conversation.
    pub archived: Option<bool>,
}

#[derive(Serialize, Deserialize)]
pub struct Attachment {
    pub part: Part,
    pub size: usize,
    pub outside: bool,
}

pub const IMAGE_MAX: usize = 5 << 20;
const TEXT_MAX: usize = 100_000;

impl Attachment {
    pub fn load(path: &Path, repos: &[String]) -> Result<Self> {
        use std::io::Read as _;

        let real = detached_core::os::canonical(path)?;
        let metadata = real.metadata()?;
        if !metadata.is_file() {
            return Err(Error::Other("Not a file".into()));
        }
        let size = metadata.len() as usize;
        let mime = match path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_lowercase)
            .as_deref()
        {
            Some("png") => Some("image/png"),
            Some("jpg" | "jpeg") => Some("image/jpeg"),
            Some("gif") => Some("image/gif"),
            Some("webp") => Some("image/webp"),
            _ => None,
        };
        let read = |limit: usize| -> Result<Vec<u8>> {
            let mut data = Vec::new();
            std::fs::File::open(&real)?
                .take(limit as u64 + 1)
                .read_to_end(&mut data)?;
            Ok(data)
        };
        let part = match mime {
            Some(mime) => Part::Image {
                mime: mime.into(),
                data: if size <= IMAGE_MAX {
                    read(IMAGE_MAX)?
                } else {
                    vec![]
                },
            },
            None => Part::File {
                path: path.into(),
                text: if size <= TEXT_MAX {
                    let data = read(TEXT_MAX)?;
                    (data.len() <= TEXT_MAX && !data[..data.len().min(8192)].contains(&0))
                        .then(|| String::from_utf8(data).ok())
                        .flatten()
                } else {
                    None
                },
            },
        };
        let outside = !repos
            .iter()
            .filter_map(|r| detached_core::os::canonical(Path::new(r)).ok())
            .any(|r| real.starts_with(r));
        let size = match &part {
            Part::Image { data, .. } => size.max(data.len()),
            _ => size,
        };
        Ok(Self {
            part,
            size,
            outside,
        })
    }
}

impl Scope {
    pub fn stop_agent(&self, cx: &App, entry: String) -> Task<Result<()>> {
        self.edit(cx, Call::StopAgent(entry), super::written)
    }

    pub fn open_chat(&self, cx: &App, open: OpenChat) -> Task<Result<ChatRef>> {
        self.edit(cx, Call::OpenChat(open), |r| match r {
            Reply::ChatOpened(chat) => Ok(chat),
            _ => Err(invalid()),
        })
    }

    pub fn chat_action(
        &self,
        cx: &App,
        chat: String,
        action: ChatAction,
    ) -> Task<WriteOutcome<()>> {
        self.write_call(cx, None, Call::ChatAction { chat, action }, written)
    }

    pub fn prompt_receipt(
        &self,
        cx: &App,
        chat: String,
        receipt: String,
    ) -> Task<Result<Option<PromptState>>> {
        self.query(
            cx,
            Call::PromptReceipt { chat, receipt },
            |reply| match reply {
                Reply::PromptReceipt(state) => Ok(state),
                _ => Err(invalid()),
            },
        )
    }

    pub fn answer_ask(
        &self,
        cx: &App,
        entry: String,
        id: String,
        answer: AskAnswer,
    ) -> Task<Result<()>> {
        self.edit(cx, Call::AnswerAsk { entry, id, answer }, written)
    }

    pub fn edit_chat_history(&self, cx: &App, edit: HistoryEdit) -> Task<Result<()>> {
        self.edit(cx, Call::EditChatHistory(edit), written)
    }

    pub fn retitle_chat(&self, cx: &App, id: String, title: String) -> Task<Result<()>> {
        self.edit(cx, Call::RetitleChat { id, title }, written)
    }

    pub fn chat_history(&self, cx: &App, query: ChatQuery) -> Task<Result<Vec<Past>>> {
        self.query(cx, Call::ChatQuery(query), |r| match r {
            Reply::ChatHistory(chats) => Ok(chats),
            _ => Err(invalid()),
        })
    }

    pub fn chat_archive(
        &self,
        cx: &App,
        provider: String,
        folders: Vec<String>,
        archived: BTreeMap<String, Vec<String>>,
    ) -> Task<Result<ArchiveHistory>> {
        self.query(
            cx,
            Call::ChatQuery(ChatQuery::Archive {
                provider,
                folders,
                archived,
            }),
            |r| match r {
                Reply::ChatArchive(history) => Ok(history),
                _ => Err(invalid()),
            },
        )
    }

    pub fn chat_transcript(
        &self,
        cx: &App,
        provider: String,
        repo: String,
        id: String,
    ) -> Task<Result<Vec<Update>>> {
        self.query(
            cx,
            Call::ChatQuery(ChatQuery::Transcript { provider, repo, id }),
            |r| match r {
                Reply::ChatTranscript(updates) => Ok(updates),
                _ => Err(invalid()),
            },
        )
    }

    pub fn chat_attachments(
        &self,
        cx: &App,
        paths: Vec<PathBuf>,
        repos: Vec<String>,
    ) -> Task<Result<Vec<std::result::Result<Attachment, String>>>> {
        self.query(
            cx,
            Call::ChatQuery(ChatQuery::Attachments { paths, repos }),
            |r| match r {
                Reply::ChatAttachments(files) => Ok(files),
                _ => Err(invalid()),
            },
        )
    }
}

fn written(reply: Reply) -> Result<()> {
    match reply {
        Reply::Written => Ok(()),
        _ => Err(invalid()),
    }
}

fn provider(id: &str) -> Result<&'static Provider> {
    PROVIDERS
        .into_iter()
        .find(|p| p.id == id)
        .ok_or_else(|| error("Unknown agent"))
}

fn error(message: &str) -> Error {
    Error::Other(message.into())
}

pub(super) fn query(core: &AppState, workspace: &str, query: ChatQuery) -> Result<Reply> {
    match query {
        ChatQuery::Past { provider: p, repo } => {
            let spec = Spec::new(provider(&p)?, &repo, Kind::Chat);
            session::listed(core, &spec).map(Reply::ChatHistory)
        }
        ChatQuery::Workset {
            provider: p,
            workset,
        } => {
            let folders = session::chat_folders(core, workspace, Some(&workset));
            Ok(Reply::ChatHistory(
                session::history(core, provider(&p)?, &folders).chats,
            ))
        }
        ChatQuery::Archive {
            provider: p,
            mut folders,
            archived,
        } => {
            let provider = provider(&p)?;
            let index = detached_core::chat_index::index(core);
            let mut homes = BTreeMap::new();
            for (id, entry) in &index {
                let Some(cwd) = &entry.cwd else { continue };
                if let Some(home) = &entry.home
                    && home
                        .provider
                        .as_ref()
                        .or(entry.owner.as_ref())
                        .is_some_and(|p| p == provider.id)
                {
                    if home.workspace == workspace {
                        folders.push(cwd.clone());
                    }
                    homes.insert(id.as_str(), home);
                } else if entry.owner.as_deref() == Some(provider.id)
                    && sessions::chat_owner(core, cwd).is_some_and(|(ws, _)| ws == workspace)
                {
                    folders.push(cwd.clone());
                }
            }
            folders.sort();
            folders.dedup();
            let mut history = session::history(core, provider, &folders);
            let members: std::collections::HashSet<_> = archived.values().flatten().collect();
            let mut scratch = BTreeMap::new();
            let mut owners = BTreeMap::new();
            history.chats.retain(|p| {
                let Some(cwd) = &p.cwd else { return false };
                if let Some(home) = homes.get(p.id.as_str()) {
                    if home.workspace != workspace {
                        return false;
                    }
                    owners.insert(p.id.clone(), home.session.clone());
                    return archived.contains_key(&home.session) || !p.owned || p.archived();
                }
                let owner = sessions::chat_owner(core, cwd);
                if let Some((ws, id)) = owner {
                    if ws != workspace {
                        return false;
                    }
                    scratch.insert(cwd.clone(), id.to_owned());
                    return archived.contains_key(id) || !p.owned || p.archived();
                }
                members.contains(cwd) || !p.owned || p.archived()
            });
            Ok(Reply::ChatArchive(ArchiveHistory {
                history,
                scratch,
                homes: owners,
            }))
        }
        ChatQuery::Transcript {
            provider: p,
            repo,
            id,
        } => session::read_transcript(core, provider(&p)?, &repo, &id).map(Reply::ChatTranscript),
        ChatQuery::Attachments { paths, repos } => Ok(Reply::ChatAttachments(
            paths
                .iter()
                .map(|path| Attachment::load(path, &repos).map_err(|e| e.to_string()))
                .collect(),
        )),
    }
}

pub(super) fn open(open: OpenChat, scope: &ScopeId, cx: &mut App) -> Task<Result<Reply>> {
    let scope = scope.clone();
    let core = crate::core(cx).clone();
    if let OpenChat::Worker { entry } = &open {
        let Some(run) = session::all(cx).find(|s| {
            let s = s.read(cx);
            s.workspace() == &scope && s.entry_id() == entry && s.is_worker()
        }) else {
            return Task::ready(Err(error("The worker has ended")));
        };
        if let Some(chat) = chat::all(&scope, cx).find(|c| c.read(cx).sessions.contains(&run)) {
            let workset = chat.read(cx).owner().map_or(MAIN, |(_, id)| id).into();
            return Task::ready(Ok(opened(chat, &scope, workset, cx)));
        }
        let s = run.read(cx);
        let workset: String = s.who.workset.as_ref().map_or(MAIN, |(_, id)| id).into();
        let repo = s.spec.repo.clone();
        let number = chat::next_number(&scope, &repo, cx);
        let checkouts = s.who.repos_in(&scope, cx).to_vec();
        let chat = chat::local(
            scope.workspace.clone(),
            workset.clone(),
            repo,
            number,
            checkouts,
            cx,
        );
        chat.update(cx, |chat, cx| chat.attach_worker(run, cx));
        return Task::ready(Ok(opened(&chat, &scope, workset, cx)));
    }
    if let OpenChat::Mission = open {
        if !chat::can_start(cx) {
            return Task::ready(Err(error("Enable an agent to start a mission")));
        }
        let done = crate::blocking::run(cx, move || -> Result<_> {
            let workspace = (!scope.workspace.is_empty()).then_some(scope.workspace.as_str());
            let (workspace, set) = sessions::new_mission(&core, workspace)?;
            let repo = scratch(&core, &workspace, &set.id)?;
            Ok((workspace, set, repo))
        });
        return crate::spawn_or(
            cx,
            || Err(crate::app_closed()),
            async move |cx| {
                let (workspace, set, repo) = done.await?;
                cx.update(|cx| {
                    let scope = ScopeId::local(workspace);
                    crate::workset::publish(&scope, Some(&set), cx);
                    let chat =
                        chat::local(scope.workspace.clone(), set.id.clone(), repo, 0, vec![], cx);
                    chat.update(cx, Chat::check_trust);
                    Ok(opened(&chat, &scope, set.id, cx))
                })
            },
        );
    }

    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let scope_for_job = scope.clone();
            let prepared = cx
                .update(|cx| {
                    crate::blocking::run(cx, move || -> Result<_> {
                        let ws = &scope_for_job.workspace;
                        match open {
                            OpenChat::New {
                                workset,
                                repo,
                                prompt,
                            } => {
                                let repo = match repo {
                                    Some(repo) => Some(repo),
                                    None if workset == MAIN => None,
                                    None => Some(scratch(&core, ws, &workset)?),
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
                                    let _ = detached_core::chat_index::archive(&core, &id, true);
                                    return Ok(None);
                                }
                                let spec = Spec::new(provider, &repo, Kind::Chat);
                                if !session::listed(&core, &spec)?.iter().any(|p| p.id == id) {
                                    return Err(error("The conversation is no longer available"));
                                }
                                let workset = sessions::chat_owner(&core, &repo)
                                    .filter(|(workspace, _)| workspace == ws)
                                    .map_or(workset, |(_, id)| id.to_owned());
                                Ok(Some((workset, Some(repo), Some((provider, id)), None)))
                            }
                            OpenChat::Mission | OpenChat::Worker { .. } => unreachable!(),
                        }
                    })
                })
                .await?;
            let Some((workset, repo, past, prompt)) = prepared else {
                cx.update(session::history_changed);
                return Err(error(
                    "Folder is gone; open this chat read-only from the Archive.",
                ));
            };
            cx.update(|cx| {
                if !chat::can_start(cx) {
                    return Err(error("Enable an agent to open a chat"));
                }
                let workspace = Workspace::get(cx);
                if workset != MAIN
                    && !workspace
                        .sessions_in(&scope)
                        .iter()
                        .any(|s| s.id == workset && s.visible())
                {
                    return Err(error("The workset is no longer available"));
                }
                if let Some((provider, id)) = &past {
                    if !chat::provider_config(cx).shows(provider) {
                        return Err(error("This agent is disabled on the host"));
                    }
                    if let Some(chat) = chat::all(&scope, cx)
                        .find(|c| c.read(cx).provider.id == provider.id && c.read(cx).shows(id, cx))
                        .cloned()
                    {
                        let workset = chat.read(cx).owner().map_or(MAIN, |(_, id)| id).to_owned();
                        return Ok(opened(&chat, &scope, workset, cx));
                    }
                }
                if let Some((receipt, _)) = &prompt
                    && let Some(existing) = chat::all(&scope, cx).find(|c| {
                        c.read(cx).owned_by(&scope.workspace, &workset)
                            && c.read(cx).prompt_state(receipt, cx).is_some()
                    })
                {
                    return Ok(opened(existing, &scope, workset, cx));
                }
                let checkouts: Vec<_> = Waiting::get(cx)
                    .checkouts(&scope.workspace, &workset)
                    .cloned()
                    .collect();
                let main_session = workset == MAIN && repo.is_none();
                let repo = match repo {
                    Some(repo) => repo,
                    None => {
                        main_chat_folder(&checkouts).ok_or_else(|| error("Select a checkout"))?
                    }
                };
                let place = Path::new(&repo);
                let checkout = checkouts.iter().any(|r| {
                    r.path == repo
                        || workset == MAIN
                            && Path::new(&r.path).starts_with(place)
                            && place.starts_with(&r.folder)
                }) || workset == MAIN
                    && crate::settings::Settings::get(cx)
                        .workspaces
                        .iter()
                        .find(|w| w.id == scope.workspace)
                        .is_some_and(|w| w.folders.iter().any(|folder| Path::new(folder) == place));
                let scratch = sessions::chat_owner(crate::core(cx), &repo)
                    == Some((&scope.workspace, &workset));
                if !place.is_absolute() || !(checkout || scratch) {
                    return Err(error("The chat folder is outside this workset"));
                }
                let n = chat::next_number(&scope, &repo, cx);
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
                Ok(opened(&chat, &scope, workset, cx))
            })
        },
    )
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

pub(super) fn stop_agent(entry: String, scope: &ScopeId, cx: &mut App) -> Task<Result<Reply>> {
    let Some(agent) = session::all(cx).find(|s| {
        let s = s.read(cx);
        s.workspace() == scope && s.entry_id() == entry && s.is_working()
    }) else {
        return Task::ready(Err(error("The agent has ended")));
    };
    if agent.read(cx).is_worker() {
        inbox::stop(cx, &agent);
    } else {
        agent.update(cx, session::Session::cancel);
    }
    Task::ready(Ok(Reply::Written))
}

pub(super) fn action(
    id: String,
    action: ChatAction,
    scope: &ScopeId,
    cx: &mut App,
) -> Task<Result<Reply>> {
    let Some(chat) = chat::by_id(scope, &id, cx) else {
        return Task::ready(Err(error("The chat is no longer open")));
    };
    if matches!(action, ChatAction::End) {
        chat::close(&chat, cx);
        session::history_changed(cx);
        return Task::ready(Ok(Reply::Written));
    }
    let done = chat.update(cx, |chat, cx| match action {
        ChatAction::Trust {
            fingerprint,
            accept,
        } => chat.review_settings(fingerprint, accept, cx),
        ChatAction::SaveDefaults => chat.save_defaults(cx),
        ChatAction::Messages { entry, action } => match chat.current().map(|s| s.read(cx)) {
            Some(s) if s.entry_id() == entry => match s.id.as_deref() {
                Some(id) => inbox::action(cx, id, action),
                None => Task::ready(Err(error("The conversation has no messages yet"))),
            },
            _ => Task::ready(Err(error("The chat has changed"))),
        },
        ChatAction::Restore {
            entry,
            change,
            action,
        } => {
            if chat.busy(cx) {
                return Task::ready(Err(error("Wait for the running chat to finish")));
            }
            match chat
                .sessions
                .iter()
                .find(|s| s.read(cx).entry_id() == entry)
                .cloned()
            {
                Some(s) => s.update(cx, |s, cx| s.restore(&change, action, cx)),
                None => Task::ready(Err(error("The turn is no longer available"))),
            }
        }
        action => Task::ready(apply(chat, action, cx)),
    });
    cx.spawn(async move |_| done.await.map(|()| Reply::Written))
}

fn apply(chat: &mut Chat, action: ChatAction, cx: &mut gpui::Context<Chat>) -> Result<()> {
    let current = |entry: &str, cx: &App| {
        chat.current()
            .is_some_and(|s| s.read(cx).entry_id() == entry)
    };
    match action {
        ChatAction::Prompt { receipt, prompt } => {
            if chat.prompt_state(&receipt, cx).is_none() {
                send(chat, Submission::new(prompt, Some(receipt)), cx)?;
            }
        }
        ChatAction::Stop { entry } if current(&entry, cx) => chat.stop(cx),
        ChatAction::Restart { entry } if current(&entry, cx) && chat.can_restart(cx) => {
            chat.restart(cx)
        }
        ChatAction::StopTask { entry, task } if current(&entry, cx) => {
            let s = chat
                .current()
                .ok_or_else(|| error("The session has ended"))?
                .read(cx);
            if !s.can_stop_tasks() || !s.tasks.iter().any(|t| t.id == task) {
                return Err(error("The task has ended"));
            }
            s.stop_task(&task);
        }
        ChatAction::Setting(setting) => {
            if chat.terminal {
                return Err(error("The chat is in a terminal"));
            }
            if let Setting::Mode(mode) = &setting
                && chat.provider.mode(mode).is_none()
            {
                return Err(error("This agent does not support that mode"));
            }
            chat.set(setting, cx)?;
        }
        ChatAction::TogglePlugin(id) => {
            if chat.terminal {
                return Err(error("The chat is in a terminal"));
            }
            chat.toggle_plugin(id, cx)?;
        }
        ChatAction::Provider(id) => {
            let p = provider(&id)?;
            if !chat.is_new(cx) || !chat::provider_config(cx).shows(p) {
                return Err(error("This agent is no longer available for the chat"));
            }
            chat.set_provider(p, cx);
        }
        _ => return Err(error("The chat has changed")),
    }
    Ok(())
}

fn send(chat: &mut Chat, submission: Submission, cx: &mut gpui::Context<Chat>) -> Result<()> {
    let prompt = &submission.prompt;
    if prompt.text.trim().is_empty() && prompt.parts.is_empty() {
        return Err(error("Write a prompt or attach a file"));
    }
    if prompt.parts.iter().any(|part| match part {
        Part::Image { data, .. } => data.is_empty() || data.len() > IMAGE_MAX,
        _ => false,
    }) {
        return Err(error("Images must be between 1 byte and 5 MB"));
    }
    if chat.current().is_some_and(|s| {
        let s = s.read(cx);
        s.version.is_some() && !s.images
    }) && prompt.parts.iter().any(|p| matches!(p, Part::Image { .. }))
    {
        return Err(error("This agent takes no images"));
    }
    chat.submit(submission, cx)
        .then_some(())
        .ok_or_else(|| error("The chat cannot accept a prompt"))
}

pub(super) fn answer(
    entry: String,
    id: String,
    answer: AskAnswer,
    scope: &ScopeId,
    cx: &mut App,
) -> Task<Result<Reply>> {
    let result = (|| {
        let s = waiting::ask_session(&id, scope, &entry, cx)
            .ok_or_else(|| error("The ask is no longer waiting."))?;
        match answer {
            AskAnswer::Permission(answer) => {
                let run = s.read(cx);
                let Some((tool, always)) = run.items.iter().find_map(|item| match item {
                    Item::Ask {
                        id: ask,
                        tool,
                        always,
                        answer: Answer::Waiting,
                        ..
                    } if ask == &id => Some((tool, always)),
                    _ => None,
                }) else {
                    return Err(error("The ask is no longer waiting."));
                };
                let save_council = tool.kind.as_deref() == Some(crate::council::launch::KIND);
                if matches!(answer, Answer::Waiting | Answer::Gone | Answer::Auto)
                    || (answer == Answer::Always && always.is_none() && !save_council)
                    || (answer != Answer::Rejected
                        && tool.input.as_ref().is_some_and(|i| i["blocked"] == true)
                        && save_council)
                {
                    return Err(error("This answer is unavailable for the ask"));
                }
                s.update(cx, |s, cx| s.answer(&id, answer, cx))?;
                if save_council && answer == Answer::Always {
                    crate::agents::set_council(cx, detached_core::adapters::CouncilStart::Free)
                        .detach();
                }
            }
            AskAnswer::Questions(answers) => {
                s.update(cx, |s, cx| s.answer_questions(&id, answers, cx))?
            }
        }
        Ok(Reply::Written)
    })();
    Task::ready(result)
}

pub(super) fn history_edit(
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
    if open
        .iter()
        .any(|c| c.read(cx).busy(cx) || c.read(cx).terminal)
    {
        return Task::ready(Err(error("Stop the chat before changing its history")));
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
            let done = cx.update(|cx| {
                if open
                    .iter()
                    .any(|c| c.read(cx).busy(cx) || c.read(cx).terminal)
                {
                    return Task::ready(Err(error("Stop the chat before changing its history")));
                }
                match archived {
                    Some(archived) => session::archive(id, archived, cx),
                    None => {
                        for chat in &open {
                            chat::close(chat, cx);
                        }
                        session::delete(Spec::new(provider, &repo, Kind::Chat), id, cx)
                    }
                }
            });
            done.await?;
            if archived == Some(true) {
                cx.update(|cx| {
                    for chat in &open {
                        if !chat.read(cx).busy(cx) && !chat.read(cx).terminal {
                            chat::close(chat, cx);
                        }
                    }
                });
            }
            Ok(Reply::Written)
        },
    )
}
