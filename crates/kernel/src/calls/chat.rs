mod history;
mod open;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use detached_core::adapters::{PROVIDERS, Provider};
use detached_core::backend::{History, Kind, Part, Past, Prompt, Setting, Spec, Update, random};
use detached_core::error::{Error, Result};
use detached_core::sessions::{self, Beginning, MAIN};
use detached_core::state::{AppState, Cancel};
use futures::channel::oneshot;
use gpui::{App, Entity, Task};
use serde::{Deserialize, Serialize};

use super::{Call, Reply, Scope, ScopeId, WriteOutcome, invalid, written};
use crate::chat::{self, Chat};
use crate::inbox::{self, MessageAction};
use crate::session::{self, Answer, Item, PromptState, QueueEdit, RestoreAction, Submission};
use crate::waiting::{self, Waiting};
use crate::workspace::Workspace;

pub use history::UNARCHIVE_GONE;
pub(super) use history::history_edit;
pub(super) use open::open;
pub use open::{EARLIER, GONE};

#[derive(Clone, Serialize, Deserialize)]
pub enum ChatQuery {
    Past {
        provider: String,
        repo: String,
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
    Search {
        query: String,
        #[serde(default)]
        folders: Vec<String>,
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

/// A past conversation, whether its folder is there or not.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Earlier {
    pub provider: String,
    pub repo: String,
    pub id: String,
    pub title: String,
}

/// Work given to a new mission. Without repositories its agent picks them.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Start {
    pub begin: Beginning,
    pub provider: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub prompt: Prompt,
    /// The same one again leads to the mission it has begun.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub enum OpenChat {
    Mission,
    /// A new mission with its repositories and first message.
    Start(Box<Start>),
    /// A new mission that knows a past conversation.
    GoOn(Earlier),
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
    /// The chat of a tab that a restart left without one.
    Tab {
        workset: String,
        repo: String,
        n: u32,
        /// Who asks can read `Reply::ChatGone`.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        gone: bool,
    },
}

/// What stands in a tab that was asked for.
pub enum TabChat {
    Open(ChatRef),
    /// Its folder is no more, and it can only be read.
    Gone(Earlier),
    Ended,
}

#[derive(Serialize, Deserialize)]
pub enum ChatAction {
    Prompt {
        receipt: String,
        prompt: Prompt,
        #[serde(default)]
        waits: bool,
    },
    /// Changes a message that waits; only for a machine that gave its key.
    Queue {
        entry: String,
        key: u64,
        edit: QueueEdit,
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
    /// Goes on with the turn a limit stopped, before its reset.
    TryNow {
        entry: String,
    },
    Restart {
        entry: String,
        /// Does not wait for what the agent does now.
        #[serde(default)]
        now: bool,
    },
    Setting(Setting),
    TogglePlugin(String),
    SaveDefaults,
    Provider(String),
    /// Goes on with this agent, as the limit of the chat's own is out.
    GoOnWith(String),
    Trust {
        fingerprint: String,
        accept: bool,
    },
    Restore {
        entry: String,
        change: String,
        action: RestoreAction,
    },
    /// Tries again to make the worktrees of a mission.
    Prepare,
    End,
}

#[derive(Serialize, Deserialize)]
pub enum AskAnswer {
    Permission(Answer),
    Questions(BTreeMap<String, String>),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
pub const TEXT_MAX: usize = 100_000;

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

    /// The chat of tab `n` on `repo`, opened again if need be.
    pub fn open_tab(
        &self,
        cx: &App,
        workset: String,
        repo: String,
        n: u32,
    ) -> Task<Result<TabChat>> {
        // An older host knows only the one chat of a mission.
        let open = match self.is_older() && workset != MAIN {
            true => OpenChat::New {
                workset,
                repo: None,
                prompt: None,
            },
            false => OpenChat::Tab {
                workset,
                repo,
                n,
                gone: true,
            },
        };
        self.edit(cx, Call::OpenChat(open), |r| match r {
            Reply::ChatOpened(chat) => Ok(TabChat::Open(chat)),
            Reply::ChatGone(past) => Ok(TabChat::Gone(past)),
            Reply::Written => Ok(TabChat::Ended),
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

    /// Ends the chat; `said` in it goes to History.
    pub fn end_chat(&self, cx: &App, chat: String, said: Option<HistoryEdit>) -> Task<Result<()>> {
        let action = ChatAction::End;
        let ended = self.edit(cx, Call::ChatAction { chat, action }, written);
        let Some(said) = said.filter(|_| self.is_older()) else {
            return ended;
        };
        let scope = self.clone();
        crate::spawn_or(
            cx,
            || Err(crate::app_closed()),
            async move |cx| {
                ended.await?;
                cx.update(|cx| scope.edit_chat_history(cx, said)).await
            },
        )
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

    pub fn search_chats(
        &self,
        cx: &App,
        query: String,
        folders: Vec<String>,
    ) -> Task<Result<Vec<String>>> {
        self.query(
            cx,
            Call::ChatQuery(ChatQuery::Search { query, folders }),
            |r| match r {
                Reply::ChatSearch(ids) => Ok(ids),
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

fn provider(id: &str) -> Result<&'static Provider> {
    PROVIDERS
        .into_iter()
        .find(|p| p.id == id)
        .ok_or_else(|| error("Unknown agent"))
}

fn error(message: &str) -> Error {
    Error::Other(message.into())
}

pub(super) fn query(
    core: &AppState,
    workspace: &str,
    query: ChatQuery,
    cancel: &Cancel,
) -> Result<Reply> {
    match query {
        ChatQuery::Past { provider: p, repo } => {
            let spec = Spec::new(provider(&p)?, &repo, Kind::Chat);
            session::listed(core, &spec).map(Reply::ChatHistory)
        }
        ChatQuery::Archive {
            provider: p,
            mut folders,
            archived,
        } => {
            let provider = provider(&p)?;
            let index = detached_core::chat_index::index(core);
            let mut homes = BTreeMap::new();
            let mut preceded = std::collections::HashSet::new();
            for (id, entry) in &index {
                if let Some(home) = &entry.home
                    && home.workspace == workspace
                    && let Some(after) = &home.after
                    && let Some(owner) = home.provider.as_deref().or(entry.owner.as_deref())
                    && !entry.deleted_by.iter().any(|d| d == owner)
                {
                    preceded.insert(after.as_str());
                }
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
                if preceded.contains(p.id.as_str()) {
                    return false;
                }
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
        } => session::read_whole_transcript(core, provider(&p)?, &repo, &id)
            .map(Reply::ChatTranscript),
        ChatQuery::Search { query, folders } => {
            session::search_words(core, workspace, &query, &folders, cancel).map(Reply::ChatSearch)
        }
        ChatQuery::Attachments { paths, repos } => Ok(Reply::ChatAttachments(
            paths
                .iter()
                .map(|path| Attachment::load(path, &repos).map_err(|e| e.to_string()))
                .collect(),
        )),
    }
}

pub(super) fn stop_agent(entry: String, scope: &ScopeId, cx: &mut App) -> Task<Result<Reply>> {
    let Some(agent) = session::all(cx).find(|s| {
        let s = s.read(cx);
        s.workspace() == scope
            && s.entry_id() == entry
            && (s.is_working() || s.state == session::State::Starting || s.busy() || s.is_waiting())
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
        let done = chat::end(&chat, cx);
        return cx.spawn(async move |_| done.await.map(|()| Reply::Written));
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
        ChatAction::Prompt {
            receipt,
            prompt,
            waits,
        } => {
            if chat.prompt_state(&receipt, cx).is_none() {
                send(
                    chat,
                    Submission::new(prompt, Some(receipt)).waits(waits),
                    cx,
                )?;
            }
        }
        ChatAction::Queue { entry, key, edit } if current(&entry, cx) => {
            chat.edit_queue(key, edit, cx)?;
        }
        ChatAction::Stop { entry } if current(&entry, cx) => chat.stop(cx),
        ChatAction::TryNow { entry } if current(&entry, cx) => {
            if let Some(s) = chat.current().cloned() {
                s.update(cx, session::Session::try_now);
            }
        }
        ChatAction::Restart { entry, now } if current(&entry, cx) && chat.restartable(cx) => {
            match now {
                true => chat.restart_now(cx),
                false => chat.restart(cx),
            }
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
                && (chat.agent().parse_mode(mode)).is_none_or(|m| !chat.ways(cx).contains(&m))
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
        ChatAction::GoOnWith(id) => {
            let p = provider(&id)?;
            if !chat.go_on_with(p, cx) {
                return Err(error(&format!("{} cannot go on here now", p.name)));
            }
        }
        ChatAction::Prepare => chat.prepare(cx),
        _ => return Err(error("The chat has changed")),
    }
    Ok(())
}

/// Whether any agent can take `prompt`.
fn whole(prompt: &Prompt) -> Result<()> {
    if prompt.text.trim().is_empty() && prompt.parts.is_empty() {
        return Err(error("Write a prompt or attach a file"));
    }
    if prompt.parts.iter().any(|part| match part {
        Part::Image { data, .. } => data.is_empty() || data.len() > IMAGE_MAX,
        _ => false,
    }) {
        return Err(error("Images must be between 1 byte and 5 MB"));
    }
    Ok(())
}

/// Whether the chat's agent can take `prompt`.
fn check(chat: &Chat, prompt: &Prompt, cx: &App) -> Result<()> {
    whole(prompt)?;
    if chat.takes_no_images(cx) && prompt.parts.iter().any(|p| matches!(p, Part::Image { .. })) {
        return Err(error("This agent takes no images"));
    }
    Ok(())
}

fn send(chat: &mut Chat, mut submission: Submission, cx: &mut gpui::Context<Chat>) -> Result<()> {
    // The chat numbers and copies the parts itself.
    submission.prompt.chips.clear();
    check(chat, &submission.prompt, cx)?;
    chat.submit(submission, cx)
        .map_err(|_| error("The chat cannot accept a prompt"))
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
