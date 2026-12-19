//! Host-owned chats and their session chains.

use std::cell::OnceCell;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use detached_core::adapters::{self, CLAUDE, Config, PROVIDERS, Provider};
use detached_core::backend::{
    Chip, Kind, Model, Part, Prompt, Setting, SlashCommand, Spec, StopReason, Update, random,
};
use detached_core::chat_index::{self, Entry, Home};
use detached_core::chat_settings::{Choices, Preset};
use detached_core::error::{Error, Result};
use detached_core::plugins::PluginFilter;
use detached_core::sessions::MAIN;
use detached_core::trust::{self, Project};
use detached_core::types::RepoInfo;
use futures::channel::oneshot;
use gpui::{
    App, AppContext, Context, Entity, EntityId, EventEmitter, Global, Subscription, Task,
    WeakEntity,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::activity::Activity;
use crate::blocking;
use crate::calls::ScopeId;
use crate::session::{self, Answer, End, Item, PromptState, Session, State as Run, Submission};
use crate::settings::Settings;
use crate::ui_state;
use crate::workspace::Workspace;

const COMMANDS: &str = "chat.commands";

#[derive(Clone)]
pub struct ArchivedChat {
    pub repo: String,
    pub provider: &'static Provider,
    pub id: String,
    pub title: String,
    pub archived: bool,
}

/// A trust check's number, what it read, and whether that is trusted.
type Check = (u64, Project, bool);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// A question or a permission waits for the user.
    Waiting,
    Working,
    Done,
    /// By the user.
    Stopped,
    /// The agent exited, could not start or lost its trust, or the last turn failed.
    Failed,
    /// No turn yet.
    Idle,
}

pub struct Chat {
    id: String,
    scope: ScopeId,
    pub number: u32,
    pub repo: String,
    pub owner: Option<(String, String)>,
    pub checkouts: Vec<RepoInfo>,
    pub all_repos: bool,
    pub provider: &'static Provider,
    pub sessions: Vec<Entity<Session>>,
    pub topic: Option<String>,
    /// A mirror's title, from its host's index.
    title: Option<String>,
    mode: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub disabled_plugins: BTreeSet<String>,
    /// The repo's own settings, for the user to trust.
    pub review: Option<Project>,
    /// The key of the settings put off or trusted here, whatever their bytes.
    dismissed: Option<String>,
    accepted: Option<String>,
    /// Checks begun, and the latest whose answer is shown: an older one may finish later.
    checks: u64,
    seen: u64,
    remembered: Option<Vec<SlashCommand>>,
    configured: bool,
    /// It shows a past conversation.
    resumed: bool,
    visible: bool,
    pub terminal: bool,
    was_busy: bool,
    /// The conversation and home last written to the index.
    home: Option<(String, Home)>,
    archived_redirect: Option<ArchivedChat>,
    redirected: bool,
    gone_notified: bool,
    _watch: Vec<Subscription>,
    _work: Vec<Task<()>>,
}

impl Chat {
    pub fn owner(&self) -> Option<(&str, &str)> {
        self.owner.as_ref().map(|(w, s)| (w.as_str(), s.as_str()))
    }

    pub fn owned_by(&self, workspace: &str, session: &str) -> bool {
        self.owner
            .as_ref()
            .is_some_and(|(w, s)| w == workspace && s == session)
    }

    pub(crate) fn session_ids(&self, cx: &App) -> Vec<String> {
        self.sessions
            .iter()
            .filter_map(|s| s.read(cx).id.clone())
            .collect()
    }

    fn new(
        scope: ScopeId,
        repo: String,
        number: u32,
        owner: Option<(String, String)>,
        checkouts: Vec<RepoInfo>,
        provider: &'static Provider,
        choices: Choices,
    ) -> Self {
        Self {
            id: random(),
            scope,
            number,
            repo,
            owner,
            checkouts,
            all_repos: false,
            provider,
            sessions: vec![],
            topic: None,
            title: None,
            mode: choices.mode,
            model: choices.model,
            effort: choices.effort,
            disabled_plugins: BTreeSet::new(),
            review: None,
            dismissed: None,
            accepted: None,
            checks: 0,
            seen: 0,
            remembered: None,
            configured: false,
            resumed: false,
            visible: false,
            terminal: false,
            was_busy: false,
            home: None,
            archived_redirect: None,
            redirected: false,
            gone_notified: false,
            _watch: vec![],
            _work: vec![],
        }
    }

    pub fn has_archived_redirect(&self) -> bool {
        self.archived_redirect.is_some()
    }

    pub fn was_redirected(&self) -> bool {
        self.redirected
    }

    pub fn take_archived_redirect(&mut self) -> Option<ArchivedChat> {
        let taken = self.archived_redirect.take();
        if taken.is_some() {
            self.redirected = true;
        }
        taken
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn scope(&self) -> &ScopeId {
        &self.scope
    }

    pub fn is_mirror(&self) -> bool {
        !self.scope.is_local()
    }

    pub fn current(&self) -> Option<&Entity<Session>> {
        self.sessions.last()
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    pub fn queued<'a>(&self, cx: &'a App) -> Vec<&'a str> {
        self.current()
            .map_or_else(Vec::new, |s| s.read(cx).queued_text())
    }

    pub fn unqueue(&mut self, i: usize, edit: bool, cx: &mut Context<Self>) {
        let Some(s) = self.current().cloned() else {
            return;
        };
        if let Some(prompt) = s.update(cx, |s, cx| s.unqueue(i, cx)).filter(|_| edit) {
            cx.emit(Returned(prompt));
        }
        cx.notify();
    }

    fn open(&mut self, past: Option<String>, cx: &mut Context<Self>) -> Entity<Session> {
        let previous = self.current().cloned();
        self.remembered = None;
        let mut spec = Spec::new(self.provider, &self.repo, Kind::Chat);
        spec.mode = self.mode().into();
        spec.model = self.model.clone();
        spec.effort = self.effort.clone();
        spec.validate_choices = !self.resumed;
        let repos = if self.all_repos
            && self.scope.is_local()
            && self.owner.as_ref().is_some_and(|(ws, id)| {
                let w = Workspace::get(cx);
                id == MAIN && w.id() == Some(ws.as_str()) && w.session_id() == MAIN
            }) {
            Workspace::get(cx).session_repos().to_vec()
        } else {
            self.checkouts.clone()
        };
        if self.all_repos {
            spec.session_repos = repos
                .iter()
                .map(|r| (r.name.clone(), r.path.clone()))
                .collect();
        }
        let filter = PluginFilter::Exclude(self.disabled_plugins.clone());
        let s = match self.owner.clone() {
            Some(owner) => {
                Session::open_in_workset_with_plugins(spec, past, repos, owner, filter, cx)
            }
            None => Session::open_scoped_with_plugins(spec, past, repos, filter, cx),
        };
        s.update(cx, |s, cx| {
            s.set_visible(self.visible, cx);
            if let Some(previous) = &previous {
                s.take_over(previous, cx);
            }
        });
        self.track(s.clone(), cx);
        s
    }

    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.is_mirror() || self.visible == visible {
            return;
        }
        self.visible = visible;
        if let Some(s) = self.current() {
            if visible && !self.terminal && s.read(cx).state == Run::Ended(End::Hibernated) {
                self.reopen(cx);
            } else {
                s.update(cx, |s, cx| s.set_visible(visible, cx));
            }
        }
    }

    fn reopen(&mut self, cx: &mut Context<Self>) {
        if self.redirect_gone(cx) {
            return;
        }
        if let Some(id) = self.current().map(|s| s.read(cx).id.clone()) {
            self.open(id, cx);
        }
    }

    pub(crate) fn wake_past(
        &mut self,
        provider: &'static Provider,
        id: String,
        home: Option<Home>,
        cx: &mut Context<Self>,
    ) {
        if self.terminal || self.live(cx).is_some() || !std::path::Path::new(&self.repo).is_dir() {
            return;
        }
        if self.current().is_none() || self.current().is_some_and(|s| s.read(cx).is_passive()) {
            self.provider = provider;
            self.resumed = true;
            self.mode = Some(detached_core::backend::Mode::Ask.as_str().into());
            if let Some(home) = home {
                self.mode = home.mode.or(self.mode.take());
                self.model = home.model;
                self.effort = home.effort;
                self.all_repos = home.all_repos;
                self.disabled_plugins = home.disabled_plugins;
            }
            self.open(Some(id), cx);
        }
    }

    pub fn can_restart(&self, cx: &App) -> bool {
        !self.terminal
            && self.current().is_some_and(|s| {
                matches!(
                    s.read(cx).state,
                    Run::Ended(End::Crashed(_) | End::Failed(_))
                )
            })
    }

    pub fn restart(&mut self, cx: &mut Context<Self>) {
        if !self.is_mirror() && self.can_restart(cx) {
            self.reopen(cx);
        }
    }

    pub fn can_continue_in_terminal(&self, cx: &App) -> bool {
        !self.is_mirror()
            && !self.terminal
            && adapters::resume_arg(self.provider).is_some()
            && self.current().is_some_and(|s| {
                let s = s.read(cx);
                s.id.as_deref().is_some_and(|id| self.shows(id, cx))
                    && s.quiet()
                    && matches!(s.state, Run::Idle | Run::Ended(_))
            })
    }

    pub fn reserve_terminal(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<(Entity<Session>, String, oneshot::Receiver<()>)> {
        if !self.can_continue_in_terminal(cx) {
            return None;
        }
        let session = self.current()?.clone();
        let id = session.read(cx).id.clone()?;
        let ready = session::reserve_terminal(&id, cx)?;
        self.terminal = true;
        session.update(cx, |s, cx| s.end(cx));
        cx.notify();
        Some((session, id, ready))
    }

    pub fn finish_terminal(
        &mut self,
        session: &Entity<Session>,
        result: std::result::Result<Vec<Update>, String>,
        cx: &mut Context<Self>,
    ) {
        if self.is_mirror() {
            return;
        }
        self.terminal = false;
        if self.current() == Some(session) {
            session.update(cx, |s, cx| match result {
                Ok(updates) => s.append_transcript(updates, cx),
                Err(e) => {
                    s.fail(format!("Continue in terminal: {e}"));
                    cx.notify();
                }
            });
        }
        cx.notify();
    }

    fn track(&mut self, s: Entity<Session>, cx: &mut Context<Self>) {
        self._watch
            .push(cx.observe(&s, |c, s, cx| c.changed(s, cx)));
        self.sessions.push(s);
        cx.notify();
    }

    pub fn attach_worker(&mut self, worker: Entity<Session>, cx: &mut Context<Self>) {
        if self.is_mirror() {
            return;
        }
        let run = worker.read(cx);
        self.provider = run.spec.provider;

        self.checkouts = run.who.repos_in(run.workspace(), cx).to_vec();
        self.track(worker, cx);
    }

    pub fn live(&self, cx: &App) -> Option<Entity<Session>> {
        let s = self.current()?;
        (!matches!(s.read(cx).state, Run::Ended(_))).then(|| s.clone())
    }

    /// Sends `text` to the session, or to a new one that resumes the conversation.
    pub fn send(&mut self, prompt: impl Into<Prompt>, cx: &mut Context<Self>) -> bool {
        self.submit(prompt.into().into(), cx)
    }

    pub fn can_requeue(&self, cx: &App) -> bool {
        !self.is_mirror()
            && !self.terminal
            && self.live(cx).is_none_or(|s| !s.read(cx).is_worker())
            && (!self.is_new(cx)
                || (Settings::ready(cx) && provider_config(cx).shows(self.provider)))
    }

    pub fn requeue(&mut self, submission: Submission, cx: &mut Context<Self>) -> bool {
        if !self.can_requeue(cx) {
            return false;
        }
        if let Some(run) = self.live(cx).filter(|run| run.read(cx).can_reinsert()) {
            run.update(cx, |run, cx| run.reinsert_queued(submission, cx));
            cx.notify();
            true
        } else {
            self.submit(submission, cx)
        }
    }

    pub(crate) fn submit(&mut self, mut submission: Submission, cx: &mut Context<Self>) -> bool {
        if self.is_mirror()
            || self.terminal
            || self.live(cx).is_some_and(|s| s.read(cx).is_worker())
        {
            return false;
        }
        if self.redirect_gone(cx) {
            return false;
        }
        let prompt = &submission.prompt;
        if self.is_new(cx) {
            if !can_start(cx) {
                return false;
            }
            if !provider_config(cx).shows(self.provider) {
                Activity::global(cx).update(cx, |a, cx| {
                    a.say(
                        format!(
                            "{} is disabled. Select an enabled provider to send this message.",
                            self.provider.name
                        ),
                        false,
                        cx,
                    )
                });
                return false;
            }
        }
        let s = self
            .live(cx)
            .unwrap_or_else(|| self.open(self.conversation(cx).map(String::from), cx));
        self.topic
            .get_or_insert_with(|| match prompt.text.is_empty() {
                true => prompt
                    .chips()
                    .first()
                    .map_or_else(String::new, |c| c.name.clone()),
                false => prompt.text.clone(),
            });
        self.keep_attachments(&mut submission.prompt, cx);
        s.update(cx, |s, cx| s.submit(submission, cx));
        cx.notify();
        true
    }

    /// How many attachments the chat's messages and queue carry, which numbers the next ones.
    pub fn attachments(&self, cx: &App) -> usize {
        let queued = self.current().map(|s| s.read(cx).queued());
        let queued = queued.iter().flatten().map(|(_, chips)| chips.len());
        let sent = self.feed(cx).map(|(_, it)| match it {
            Item::Attached(chips) => chips.len(),
            _ => 0,
        });
        sent.chain(queued).sum()
    }

    /// Numbers the prompt's parts and copies each into the chat's folder.
    fn keep_attachments(&self, prompt: &mut Prompt, cx: &App) {
        if prompt.parts.is_empty() || !prompt.chips.is_empty() {
            return;
        }
        let dir = crate::core(cx).data_dir.join("chats").join(&self.id);
        let first = self.attachments(cx);
        prompt.chips = (prompt.parts.iter().enumerate())
            .map(|(i, part)| {
                let chip = part.chip();
                let n = first + i + 1;
                Chip {
                    name: chip.numbered(n),
                    saved: Some(dir.join(format!("{n}-{}", chip.name))),
                    ..chip
                }
            })
            .collect();
        let copies: Vec<_> = (prompt.parts.iter().cloned())
            .zip(prompt.chips.iter().filter_map(|c| c.saved.clone()))
            .collect();
        let write = blocking::run(cx, move || {
            std::fs::create_dir_all(&dir)?;
            for (part, to) in copies {
                match part {
                    Part::Image { data, .. } => detached_core::store::atomic(&to, &data)?,
                    Part::File { text: Some(t), .. } => {
                        detached_core::store::atomic(&to, t.as_bytes())?
                    }
                    Part::File { path, .. } => {
                        std::fs::copy(path, to)?;
                    }
                }
            }
            Ok::<_, Error>(())
        });
        crate::spawn(cx, async move |cx| {
            if let Err(e) = write.await {
                cx.update(|cx| {
                    Activity::global(cx).update(cx, |a, cx| {
                        a.say(format!("Could not save chat attachment: {e}"), true, cx)
                    });
                });
            }
        })
        .detach();
    }

    fn changed(&mut self, s: Entity<Session>, cx: &mut Context<Self>) {
        if Some(&s) == self.current() {
            let run = s.read(cx);
            if let Some(repos) = run.who.repos.as_ref()
                && self.checkouts != *repos
            {
                self.checkouts = repos.clone();
            }
            if (run.wake_requested() || run.restart_due(cx)) && !self.terminal {
                self.reopen(cx);
                return;
            }
            if !run.is_passive()
                && self.sessions[0].read(cx).is_passive()
                && has_messages(&run.items[..run.history])
                && self.sessions[1..self.sessions.len() - 1]
                    .iter()
                    .all(|s| !has_messages(&s.read(cx).items))
            {
                drop(self._watch.remove(0));
                self.sessions.remove(0);
            }
            let replayed = !run.is_passive()
                && run.history != 0
                && self.sessions[..self.sessions.len() - 1]
                    .iter()
                    .any(|s| has_messages(&s.read(cx).items));
            let (commands, returned, unsent, mut back, ended, kept) = s.update(cx, |s, _| {
                if replayed {
                    s.discard_replayed();
                }
                let ended = matches!(s.state, Run::Ended(End::Trust));
                let kept = std::mem::take(&mut s.refused)
                    .then(|| ["mode", "model", "effort"].map(|k| s.option(k).map(String::from)));
                let commands = s
                    .commands
                    .as_ref()
                    .filter(|c| Some(*c) != self.remembered.as_ref());
                let (returned, unsent) = (s.returned.take(), s.unsent.take());
                let back = match returned.is_some() || unsent.is_some() {
                    true => std::mem::take(&mut s.kept),
                    false => vec![],
                };
                (commands.cloned(), returned, unsent, back, ended, kept)
            });
            if let Some(text) = returned {
                cx.emit(Returned(Prompt {
                    text,
                    parts: std::mem::take(&mut back),
                    ..Prompt::default()
                }));
                if self.first_user(cx).is_none() {
                    self.topic = None;
                }
            }
            if let Some([mode, model, effort]) = kept {
                self.mode = mode.or(self.mode.take());
                (self.model, self.effort) =
                    (model.or(self.model.take()), effort.or(self.effort.take()));
            }
            if !self.is_mirror()
                && let Some(commands) = commands
            {
                let key = self.command_key();
                let saved = ui_state::value(COMMANDS, cx).and_then(Value::as_object);
                if let Ok(value) = serde_json::to_value(&commands) {
                    let mut all = saved.cloned().unwrap_or_default();
                    if all.get(&key) != Some(&value) {
                        all.insert(key, value);
                        ui_state::set(COMMANDS, &all, cx);
                    }
                    let keys: Vec<String> = all.keys().cloned().collect();
                    if !keys.is_empty() {
                        prune_commands(keys, cx);
                    }
                }
                self.remembered = Some(commands);
            }
            if let Some(text) = unsent {
                let queued = s.update(cx, |s, _| std::mem::take(&mut s.queue));
                self.send(
                    Prompt {
                        text,
                        parts: back,
                        ..Prompt::default()
                    },
                    cx,
                );
                for p in queued {
                    self.submit(p, cx);
                }
            }
            let busy = s.read(cx).busy();
            if (self.was_busy && !busy) || ended {
                self.check_trust(cx);
            }
            self.was_busy = busy;
            self.place(cx);
        }
        cx.notify();
    }

    /// Writes where the conversation lives and its settings to the index, for a restart or a
    /// resume to find.
    fn place(&mut self, cx: &mut Context<Self>) {
        let Some((workspace, session)) = self.owner.clone().filter(|_| !self.is_mirror()) else {
            return;
        };
        let Some(id) = self
            .sessions
            .iter()
            .rev()
            .find_map(|s| s.read(cx).id.clone())
        else {
            return;
        };
        let home = Home {
            workspace,
            session,
            provider: Some(self.provider.id.into()),
            tab: Some(self.number),
            mode: self.mode.clone(),
            model: self.model.clone(),
            effort: self.effort.clone(),
            all_repos: self.all_repos,
            disabled_plugins: self.disabled_plugins.clone(),
            ..Home::default()
        };
        if self.home.as_ref() == Some(&(id.clone(), home.clone())) || !self.shows(&id, cx) {
            return;
        }
        self.home = Some((id.clone(), home.clone()));
        let title = self.topic(cx).and_then(|t| t.lines().next());
        let home = Home {
            title: title.map(|t| t.chars().take(200).collect()),
            at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64),
            ..home
        };
        let cwd = self.repo.clone();
        if let Some(all) = cx.default_global::<Index>().all.as_mut() {
            chat_index::place_in(all, &id, &cwd, home.clone());
        }
        let core = crate::core(cx).clone();
        update_index(cx, move || chat_index::place(&core, &id, &cwd, home));
    }

    /// Shows the conversation the index places in this chat's tab, as a restored tab does.
    fn rebind(&mut self, cx: &mut Context<Self>) {
        if self.is_mirror() || !self.untouched(cx) {
            return;
        }
        let Some((workspace, session)) = self.owner() else {
            return;
        };
        if !Path::new(&self.repo).is_dir() {
            if let Some(archived) =
                archived_at_cached(workspace, session, &self.repo, self.number, cx)
            {
                if !archived.archived {
                    session::archive(archived.id.clone(), true, cx).detach();
                }
                self.archived_redirect = Some(archived);
                cx.notify();
                return;
            }
            let lookup = archived_at(
                workspace.to_owned(),
                session.to_owned(),
                self.repo.clone(),
                self.number,
                cx,
            );
            self.work(cx, async move |this, cx| {
                let Some(archived) = lookup.await else {
                    return;
                };
                this.update(cx, |chat, cx| {
                    if !chat.untouched(cx) {
                        return;
                    }
                    if !archived.archived {
                        session::archive(archived.id.clone(), true, cx).detach();
                    }
                    chat.archived_redirect = Some(archived);
                    cx.notify();
                })
                .ok();
            });
            return;
        }
        let found = entries(cx).find_map(|(id, e, h, p)| {
            (h.workspace == workspace
                && h.session == session
                && h.tab == Some(self.number)
                && e.cwd.as_deref() == Some(self.repo.as_str()))
            .then(|| (p, id.clone()))
        });
        if let Some((p, id)) = found {
            self.open_past(p, id, cx);
        }
    }

    fn redirect_gone(&mut self, cx: &mut Context<Self>) -> bool {
        if self.is_mirror() {
            return false;
        }
        let existing_id = self.conversation(cx).map(String::from);
        if !folder_gone(&self.repo, existing_id.is_some(), cx) {
            return false;
        }
        if let Some(id) = existing_id {
            let title = self
                .topic(cx)
                .map(String::from)
                .or_else(|| entry_title(&id, cx).map(String::from))
                .unwrap_or_else(|| "Earlier chat".into());
            session::archive(id.clone(), true, cx).detach();
            self.archived_redirect = Some(ArchivedChat {
                repo: self.repo.clone(),
                provider: self.provider,
                id,
                title,
                archived: true,
            });
            cx.notify();
        } else if !self.gone_notified {
            self.gone_notified = true;
            Activity::global(cx).update(cx, |a, cx| {
                a.say("Folder is gone; cannot start a chat there.", false, cx)
            });
            cx.notify();
        }
        true
    }

    fn command_key(&self) -> String {
        format!("{}\0{}", self.provider.id, self.repo)
    }

    pub fn commands(&self, cx: &App) -> Option<Vec<SlashCommand>> {
        if let Some(commands) = self.current().and_then(|s| s.read(cx).commands.as_ref()) {
            return Some(commands.clone());
        }
        if self.is_mirror() {
            return None;
        }
        let cached = ui_state::value(COMMANDS, cx);
        let project = |key: &str| Vec::deserialize(cached?.get(key)?).ok();
        project(&self.command_key())
            .or_else(|| {
                if self.provider.id == CLAUDE.id {
                    project(&self.repo)
                } else {
                    None
                }
            })
            .or_else(|| {
                let choices = Preset::read(Settings::get(cx))
                    .providers
                    .remove(self.provider.id)?;
                choices.commands.or_else(|| choices.cli.map(|_| Vec::new()))
            })
    }

    pub fn prompt_state(&self, receipt: &str, cx: &App) -> Option<PromptState> {
        self.sessions
            .iter()
            .rev()
            .find_map(|s| s.read(cx).prompt_state(receipt))
    }

    pub fn busy(&self, cx: &App) -> bool {
        self.current().is_some_and(|s| s.read(cx).busy())
    }

    pub fn can_stop(&self, cx: &App) -> bool {
        if self.busy(cx) {
            return true;
        }
        let Some(id) = self.current().and_then(|s| s.read(cx).id.as_deref()) else {
            return false;
        };
        let messages = crate::inbox::Messages::in_scope(&self.scope, cx);
        let group = messages.and_then(|m| m.group(id));
        let includes = |member: &str| {
            member == id || group.is_some_and(|g| g.members.iter().any(|m| m == member))
        };
        session::plan_loop::plans(&self.scope, cx).any(|p| {
            p.state != session::plan_loop::StepState::Stopping
                && (includes(&p.conductor) || p.step.worker.as_deref().is_some_and(includes))
        }) || messages.is_some_and(|m| m.has_worker(id, &self.scope, cx))
    }

    /// Stops the group's turns, returns queued prompts, and closes sessions without per-task stop.
    pub fn stop(&self, cx: &mut Context<Self>) {
        if self.is_mirror() {
            return;
        }
        if let Some(s) = self.current() {
            crate::inbox::stop(cx, s);
        }
    }

    pub fn set_provider(&mut self, p: &'static Provider, cx: &mut Context<Self>) {
        if self.is_mirror() {
            return;
        }
        if self.provider.id == p.id || !self.is_new(cx) || !provider_config(cx).shows(p) {
            return;
        }
        self.end(cx);
        self.apply(p, choices(&Preset::read(Settings::get(cx)), p));
        self.configured = true;
        self.check_trust(cx);
    }

    fn apply(&mut self, p: &'static Provider, choices: Choices) {
        (self.provider, self.mode, self.model, self.effort) =
            (p, choices.mode, choices.model, choices.effort);
    }

    pub fn mode(&self) -> &str {
        self.mode
            .as_deref()
            .unwrap_or(detached_core::backend::Mode::Auto.as_str())
    }

    pub fn refresh_defaults(&mut self, cx: &mut Context<Self>) {
        if self.is_mirror() {
            return;
        }
        let Some((p, choices)) = defaults(cx) else {
            return;
        };
        if p.id == self.provider.id
            && choices.mode == self.mode
            && choices.model == self.model
            && choices.effort == self.effort
        {
            return;
        }
        self.end(cx);
        self.apply(p, choices);
    }

    pub fn set(&mut self, setting: Setting, cx: &mut Context<Self>) -> Result<()> {
        if self.is_mirror() {
            return Err(Error::Other("The chat belongs to a remote host".into()));
        }
        if let Some(s) = self.live(cx) {
            s.update(cx, |s, cx| {
                let result = s.set(setting.clone());
                if result.is_err() {
                    cx.notify();
                }
                result
            })?;
        }
        self.configured = true;
        match setting {
            Setting::Mode(m) => self.mode = Some(m),
            Setting::Model(m) => self.model = Some(m),
            Setting::Effort(e) => self.effort = Some(e),
        }
        self.place(cx);
        cx.notify();
        Ok(())
    }

    pub fn plugin_enabled(&self, id: &str) -> bool {
        !self.disabled_plugins.contains(id)
    }

    pub fn toggle_plugin(&mut self, id: String, cx: &mut Context<Self>) -> Result<()> {
        if self.is_mirror() {
            return Err(Error::Other("The chat belongs to a remote host".into()));
        }
        if self.live(cx).is_some_and(|s| s.read(cx).is_worker()) {
            return Err(Error::Other(
                "A worker's plugins are fixed by its conductor.".into(),
            ));
        }
        if !self.disabled_plugins.remove(&id) {
            self.disabled_plugins.insert(id);
        }
        self.configured = true;
        if let Some(s) = self.live(cx) {
            let filter = PluginFilter::Exclude(self.disabled_plugins.clone());
            s.update(cx, |s, _| s.set_plugin_filter(filter));
        }
        self.place(cx);
        cx.notify();
        Ok(())
    }

    pub(crate) fn save_defaults(&self, cx: &App) -> Task<Result<()>> {
        let p = self.provider.id;
        let session = self.current().map(|s| s.read(cx));
        let opened = session.filter(|s| s.version.is_some());
        let choice = |key, fallback: &Option<String>| {
            match opened {
                Some(s) => s.option(key).map(String::from),
                _ => fallback.clone(),
            }
            .filter(|v| !v.is_empty())
        };
        let mode = session
            .and_then(Session::configured_mode)
            .map_or_else(|| self.mode().to_string(), String::from);
        let model = choice("model", &self.model).filter(|m| m != "default");
        let effort = choice("effort", &self.effort);
        let opened = opened.is_some();
        let core = crate::core(cx).clone();
        blocking::run(cx, move || {
            Preset::save(&core, move |preset| {
                let effort = effort.filter(|e| {
                    opened
                        || cached_efforts(preset, p, model.as_deref()).is_none_or(|v| v.contains(e))
                });
                preset.provider = p.into();
                let choices = preset.choices(p);
                (choices.model, choices.effort, choices.mode) = (model, effort, Some(mode));
            })
            .map(drop)
        })
    }

    pub fn answer(&self, id: &str, answer: Answer, cx: &mut Context<Self>) -> Result<()> {
        let Some(s) = self.ask_session(id, cx) else {
            return Err(Error::Other("The ask is no longer waiting.".into()));
        };
        s.update(cx, |s, cx| s.answer(id, answer, cx))
    }

    pub fn answer_questions(
        &self,
        id: &str,
        answers: BTreeMap<String, String>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let Some(s) = self.ask_session(id, cx) else {
            return Err(Error::Other("The ask is no longer waiting.".into()));
        };
        s.update(cx, |s, cx| s.answer_questions(id, answers, cx))
    }

    fn ask_session(&self, id: &str, cx: &App) -> Option<Entity<Session>> {
        self.sessions
            .iter()
            .rev()
            .find(|s| {
                s.read(cx)
                    .items
                    .iter()
                    .rev()
                    .any(|i| matches!(i, Item::Ask { id: ask_id, .. } if ask_id == id))
            })
            .cloned()
    }

    pub fn feed<'a>(
        &'a self,
        cx: &'a App,
    ) -> impl DoubleEndedIterator<Item = ((usize, usize), &'a Item)> + 'a {
        self.sessions.iter().enumerate().flat_map(move |(k, s)| {
            let s = s.read(cx);
            let history = if s.history == 0 && s.state == Run::Starting {
                s.items.len()
            } else {
                s.history
            };
            let earlier = OnceCell::new();
            s.items.iter().enumerate().filter_map(move |(i, it)| {
                let shown = k == 0
                    || i >= history
                    || matches!(it, Item::Note(_) | Item::Error(_))
                    || !earlier.get_or_init(|| {
                        self.sessions[..k]
                            .iter()
                            .any(|s| has_messages(&s.read(cx).items))
                    });
                (shown && !matches!(it, Item::Text(t) | Item::Thought(t) if t.trim().is_empty()))
                    .then_some(((k, i), it))
            })
        })
    }

    /// Where in `feed` the agent last cleared its context: a `/clear` its session lists, whose
    /// turn ended well.
    pub fn cleared(&self, feed: &[((usize, usize), &Item)], cx: &App) -> Option<usize> {
        let lists = |k: usize| {
            self.sessions
                .get(k)
                .and_then(|s| s.read(cx).commands.as_deref())
                .is_some_and(|commands| commands.iter().any(|c| c.name == "clear"))
        };
        let ended = |i: usize| {
            let end = feed[i + 1..].iter().find_map(|(_, it)| match it {
                Item::End { stop, .. } => Some(*stop == Some(StopReason::EndTurn)),
                Item::User(_) => Some(false),
                _ => None,
            });
            end.unwrap_or(false)
        };
        (0..feed.len()).rev().find(|&i| {
            let ((k, _), it) = feed[i];
            matches!(it, Item::User(t) if t.trim() == "/clear") && lists(k) && ended(i)
        })
    }

    /// Reads the repo's own settings and whether the user trusts them.
    fn check(&mut self, cx: &mut Context<Self>) -> Task<Option<Check>> {
        self.checks += 1;
        let n = self.checks;
        let core = crate::core(cx).clone();
        let repo = self.repo.clone();
        blocking::run(cx, move || {
            let p = trust::project(&core.env(), std::path::Path::new(&repo)).ok()?;
            let trusted = trust::trusted(&core.config_dir, &repo, &p);
            Some((n, p, trusted))
        })
    }

    /// Shows the repo's settings for review until they are trusted or put off.
    fn saw(&mut self, (n, p, trusted): Check) {
        if n < self.seen {
            return;
        }
        self.seen = n;
        let trusted = trusted || self.accepted.as_ref() == Some(&p.key);
        let asked_before = self.dismissed.as_ref() == Some(&p.key);
        self.review = (!trusted && !asked_before).then_some(p);
    }

    pub fn check_trust(&mut self, cx: &mut Context<Self>) {
        if self.is_mirror() {
            return;
        }
        let check = self.check(cx);
        self.work(cx, async move |this, cx| {
            if let Some(c) = check.await {
                this.update(cx, |s, cx| {
                    s.saw(c);
                    cx.notify();
                })
                .ok();
            }
        });
    }

    pub(crate) fn review_settings(
        &mut self,
        fingerprint: String,
        accept: bool,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let stale = || Error::Other("The agent settings changed. Review them again.".into());
        let Some(p) = self
            .review
            .as_ref()
            .filter(|p| p.fingerprint == fingerprint)
        else {
            return Task::ready(Err(stale()));
        };
        if self.is_mirror() {
            return Task::ready(Err(stale()));
        }
        if !accept {
            self.dismissed = Some(p.key.clone());
            self.review = None;
            cx.notify();
            return Task::ready(Ok(()));
        }
        let core = crate::core(cx).clone();
        let repo = self.repo.clone();
        let p = p.clone();
        self.accepted = Some(p.key.clone());
        self.review = None;
        let saved = blocking::run(cx, move || {
            let current = trust::project(&core.env(), std::path::Path::new(&repo))?;
            if current.key != p.key {
                return Err(stale());
            }
            trust::trust(&core.config_dir, &repo, &current)
                .map_err(|e| Error::Other(format!("Cannot save the trust: {e}")))
        });
        cx.notify();
        crate::spawn_entity_or(
            cx,
            || Err(crate::app_closed()),
            async move |this, cx| {
                let saved = saved.await;
                this.update(cx, |c, cx| {
                    if saved.is_ok() {
                        if let Some(s) = c.live(cx).filter(|s| !s.read(cx).spec.trusted) {
                            s.update(cx, |s, cx| {
                                s.note(
                                    "Trusted: the repo's settings load from the next message."
                                        .into(),
                                );
                                s.cancel_and_end(cx);
                            });
                        }
                    } else {
                        c.accepted = None;
                        c.check_trust(cx);
                    }
                    cx.notify();
                })
                .ok();
                saved
            },
        )
    }

    fn work(
        &mut self,
        cx: &mut Context<Self>,
        f: impl AsyncFnOnce(gpui::WeakEntity<Self>, &mut gpui::AsyncApp) + 'static,
    ) {
        self._work.retain(|t| !t.is_ready());
        self._work.push(crate::spawn_entity(cx, f));
    }

    /// Shows `p`'s past conversation `id` in place of this one, with its last settings; the next
    /// message goes on with it.
    pub fn open_past(&mut self, p: &'static Provider, id: String, cx: &mut Context<Self>) {
        if self.is_mirror() {
            return;
        }
        self.end(cx);
        self.apply(p, Choices::default());
        let saved = index(cx).and_then(|all| all.get(&id)?.home.clone());
        self.all_repos = saved.as_ref().is_some_and(|h| h.all_repos);
        self.disabled_plugins = saved
            .as_ref()
            .map(|h| h.disabled_plugins.clone())
            .unwrap_or_default();
        if let Some(h) = saved.filter(|h| h.provider.as_deref() == Some(p.id)) {
            (self.mode, self.model, self.effort) = (h.mode, h.model, h.effort);
        }
        self.resumed = true;
        let s = Session::past(Spec::new(p, &self.repo, Kind::Chat), id, cx);
        self.track(s, cx);
        self.place(cx);
    }

    /// Where the chat stands, for its icon in the lists.
    pub fn state(&self, cx: &App) -> State {
        let Some(s) = self.current() else {
            return State::Idle;
        };
        if s.read(cx).is_waiting() {
            return State::Waiting;
        }
        let s = s.read(cx);
        // A background task can wake the agent again, so the chat is not done while one runs.
        if s.busy() || !s.tasks.is_empty() {
            return State::Working;
        }
        match &s.state {
            Run::Ended(End::Crashed(_) | End::Failed(_)) => return State::Failed,
            Run::Ended(End::Trust) if !s.spec.session_chat => return State::Failed,
            _ => {}
        }
        let mut all = (self.sessions.iter().rev()).flat_map(|s| s.read(cx).items.iter().rev());
        match all.find_map(|i| match i {
            Item::End { stop, .. } => Some(*stop),
            _ => None,
        }) {
            Some(Some(StopReason::Cancelled)) => State::Stopped,
            Some(Some(_)) => State::Done,
            Some(None) => State::Failed,
            None => State::Idle,
        }
    }

    pub fn shows(&self, id: &str, cx: &App) -> bool {
        self.conversation(cx) == Some(id)
    }

    /// The conversation this chat shows or goes on with: once something was said or a past one
    /// opened.
    pub fn conversation<'a>(&'a self, cx: &'a App) -> Option<&'a str> {
        let said = self.sessions.iter().any(|s| {
            let s = s.read(cx);
            s.history > 0 || s.items.iter().any(|i| matches!(i, Item::User(_)))
        });
        let id = self
            .sessions
            .iter()
            .rev()
            .find_map(|s| s.read(cx).id.as_deref());
        id.filter(|_| said || self.resumed)
    }

    /// Nothing said and nothing loaded yet.
    pub fn is_new(&self, cx: &App) -> bool {
        !self.resumed
            && self.topic(cx).is_none()
            && !self.busy(cx)
            && self.conversation(cx).is_none()
    }

    pub fn untouched(&self, cx: &App) -> bool {
        !self.configured && self.is_new(cx)
    }

    /// Its title, else the first thing the user said, to tell chats apart.
    pub fn topic<'a>(&'a self, cx: &'a App) -> Option<&'a str> {
        self.title(cx)
            .or(self.first_user(cx))
            .or(self.topic.as_deref())
    }

    /// The title its owner or its agent gave it.
    pub fn title<'a>(&'a self, cx: &'a App) -> Option<&'a str> {
        self.title
            .as_deref()
            .or_else(|| title_of(self.conversation(cx)?, cx))
    }

    fn first_user<'a>(&'a self, cx: &'a App) -> Option<&'a str> {
        self.feed(cx).find_map(|(_, i)| match i {
            Item::User(t) => Some(t.as_str()),
            _ => None,
        })
    }

    fn summary(&self, cx: &App) -> Summary {
        Summary {
            state: self.state(cx),
            busy: self.busy(cx),
            is_new: self.is_new(cx),
            has_archived_redirect: self.archived_redirect.is_some(),
            provider: self.provider.id,
            owner: self.owner.clone(),
            conversation: self.conversation(cx).map(str::to_owned),
            topic: self.topic(cx).map(str::to_owned),
            title: self.title(cx).map(str::to_owned),
            current: self.current().map(Entity::entity_id),
        }
    }

    /// Ends the live sessions when the chat closes or changes conversations.
    pub fn end(&mut self, cx: &mut Context<Self>) {
        if self.is_mirror() {
            return;
        }
        for s in self.sessions.drain(..) {
            s.update(cx, |s, cx| s.end(cx));
        }
        self._watch.clear();
        (self.topic, self.resumed) = (None, false);
        self.configured = false;
        self.was_busy = false;
        cx.notify();
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        if self.is_mirror() {
            return;
        }
        self.end(cx);
        self.disabled_plugins.clear();
        if let Some((p, choices)) = defaults(cx) {
            self.apply(p, choices);
        }
        self.check_trust(cx);
    }
}

pub struct Returned(pub Prompt);

impl EventEmitter<Returned> for Chat {}

#[derive(PartialEq, Eq)]
struct Summary {
    state: State,
    busy: bool,
    is_new: bool,
    has_archived_redirect: bool,
    provider: &'static str,
    owner: Option<(String, String)>,
    conversation: Option<String>,
    topic: Option<String>,
    title: Option<String>,
    current: Option<EntityId>,
}

#[derive(Default)]
pub struct Chats {
    chats: HashMap<ScopeId, BTreeMap<String, Entity<Chat>>>,
    numbers: HashMap<(ScopeId, String), u32>,
}

impl Global for Chats {}

#[derive(Default)]
struct HostChats;

impl Global for HostChats {}

pub(crate) fn observe_host(cx: &mut App, mut wake: impl FnMut() + 'static) -> Subscription {
    cx.observe_global::<HostChats>(move |_| wake())
}

pub fn all<'a>(scope: &ScopeId, cx: &'a App) -> impl Iterator<Item = &'a Entity<Chat>> {
    cx.try_global::<Chats>()
        .and_then(|chats| chats.chats.get(scope))
        .into_iter()
        .flat_map(|chats| chats.values())
}

pub fn locals(cx: &App) -> impl Iterator<Item = &Entity<Chat>> {
    cx.try_global::<Chats>()
        .into_iter()
        .flat_map(|chats| &chats.chats)
        .filter(|(scope, _)| scope.is_local())
        .flat_map(|(_, chats)| chats.values())
}

pub fn by_host_id(host: &str, id: &str, cx: &App) -> Option<Entity<Chat>> {
    cx.try_global::<Chats>()?
        .chats
        .iter()
        .filter(|(scope, _)| {
            matches!(&scope.machine, crate::calls::Machine::Host(h) if h == host)
                && Workspace::get(cx).scope_in(scope).is_some()
        })
        .find_map(|(_, chats)| chats.get(id))
        .cloned()
}

/// Session `workset`'s chat on `repo` numbered `n`; a chat without an owner is Main's.
pub fn find(scope: &ScopeId, workset: &str, repo: &str, n: u32, cx: &App) -> Option<Entity<Chat>> {
    all(scope, cx)
        .find(|chat| {
            let chat = chat.read(cx);
            chat.repo == repo
                && chat.number == n
                && chat.owner().map_or(MAIN, |(_, id)| id) == workset
        })
        .cloned()
}

pub fn by_id(scope: &ScopeId, id: &str, cx: &App) -> Option<Entity<Chat>> {
    cx.try_global::<Chats>()?.chats.get(scope)?.get(id).cloned()
}

pub(crate) fn next_number(scope: &ScopeId, repo: &str, cx: &App) -> u32 {
    cx.try_global::<Chats>()
        .and_then(|all| all.numbers.get(&(scope.clone(), repo.to_owned())))
        .copied()
        .unwrap_or(0)
}

pub fn local(
    workspace: String,
    workset: String,
    repo: String,
    n: u32,
    checkouts: Vec<RepoInfo>,
    cx: &mut App,
) -> Entity<Chat> {
    let scope = ScopeId::local(workspace.clone());
    if let Some(chat) = find(&scope, &workset, &repo, n, cx) {
        return chat;
    }
    let next = cx
        .default_global::<Chats>()
        .numbers
        .entry((scope.clone(), repo.clone()))
        .or_default();
    *next = (*next).max(n.saturating_add(1));
    let owner = (!workspace.is_empty()).then_some((workspace, workset));
    let (provider, choices) = defaults(cx).unwrap_or((&CLAUDE, Choices::default()));
    let chat = cx.new(|_| Chat::new(scope.clone(), repo, n, owner, checkouts, provider, choices));
    let mut last = chat.read(cx).summary(cx);
    cx.observe(&chat, move |chat, cx| {
        cx.default_global::<HostChats>();
        let next = chat.read(cx).summary(cx);
        if next != last {
            last = next;
            cx.global_mut::<Chats>();
        }
    })
    .detach();
    insert(scope, chat.clone(), cx);
    chat
}

fn insert(scope: ScopeId, chat: Entity<Chat>, cx: &mut App) {
    let id = chat.read(cx).id.clone();
    cx.default_global::<Chats>()
        .chats
        .entry(scope)
        .or_default()
        .insert(id, chat);
    cx.default_global::<HostChats>();
}

/// The host's chat index, loaded at start and kept in step with the writes made here.
#[derive(Default)]
struct Index {
    all: Option<BTreeMap<String, Entry>>,
    real_cwds: HashMap<String, PathBuf>,
    revision: u64,
    pending: Option<Task<()>>,
    /// Restored chats that wait for the index to show their conversation.
    waiting: Vec<WeakEntity<Chat>>,
}

impl Global for Index {}

pub(crate) fn init(cx: &mut App) {
    load_index(cx);
    cx.observe_global::<session::HistoryRevision>(load_index)
        .detach();
}

fn load_index(cx: &mut App) {
    let core = crate::core(cx).clone();
    update_index(cx, move || Ok(chat_index::index(&core)));
}

fn update_index(
    cx: &mut App,
    edit: impl FnOnce() -> Result<BTreeMap<String, Entry>> + Send + 'static,
) {
    let index = cx.default_global::<Index>();
    index.revision += 1;
    let revision = index.revision;
    let previous = index.pending.take();
    let task = crate::spawn(cx, async move |cx| {
        if let Some(previous) = previous {
            previous.await;
        }
        let result = cx
            .update(|cx| {
                blocking::run(cx, move || {
                    let all = edit()?;
                    let real_cwds = all
                        .values()
                        .filter_map(|e| e.cwd.as_deref())
                        .collect::<HashSet<_>>()
                        .into_iter()
                        .map(|cwd| (cwd.to_owned(), detached_core::os::real(Path::new(cwd))))
                        .collect();
                    Ok::<_, Error>((all, real_cwds))
                })
            })
            .await;
        cx.update(|cx| {
            let (all, real_cwds) = match result {
                Ok(pair) => pair,
                Err(e) => {
                    Activity::global(cx).update(cx, |a, cx| {
                        a.say(format!("Could not save the chat's place: {e}"), true, cx)
                    });
                    return;
                }
            };
            let index = cx.default_global::<Index>();
            if index.revision != revision && index.all.is_some() {
                return;
            }
            index.all = Some(all);
            index.real_cwds = real_cwds;
            for chat in std::mem::take(&mut index.waiting) {
                if let Some(chat) = chat.upgrade() {
                    chat.update(cx, Chat::rebind);
                }
            }
            cx.default_global::<Chats>();
            cx.default_global::<HostChats>();
        });
    });
    cx.default_global::<Index>().pending = Some(task);
}

fn index(cx: &App) -> Option<&BTreeMap<String, Entry>> {
    cx.try_global::<Index>()?.all.as_ref()
}

/// Ownership recorded in the local index, when the conversation has an entry.
pub fn history_owned(id: &str, provider: &str, cx: &App) -> Option<bool> {
    index(cx)?
        .get(id)
        .map(|e| e.owner.as_deref() == Some(provider))
}

/// The title the owner or the agent gave conversation `id`.
pub fn title_of<'a>(id: &str, cx: &'a App) -> Option<&'a str> {
    index(cx)?.get(id)?.title.as_deref()
}

pub fn entry_title<'a>(id: &str, cx: &'a App) -> Option<&'a str> {
    let e = index(cx)?.get(id)?;
    e.title
        .as_deref()
        .or_else(|| e.home.as_ref()?.title.as_deref())
}

/// Whether `repo` is gone on disk; brand-new scratch chats in an active session create on send.
fn folder_gone(repo: &str, has_conversation: bool, cx: &App) -> bool {
    let path = Path::new(repo);
    if path.is_dir() {
        return false;
    }
    if !has_conversation
        && let Some((ws, id)) = detached_core::sessions::chat_owner(crate::core(cx), repo)
    {
        let sets = Workspace::get(cx).sessions_in(&ScopeId::local(ws.into()));
        if let Some(set) = sets.iter().find(|s| s.id == id) {
            return !set.visible();
        }
        if let Some(root) = detached_core::sessions::chat_root(crate::core(cx), ws, id)
            && root.parent().is_some_and(Path::is_dir)
        {
            return false;
        }
    }
    true
}

fn archived_at_in(
    index: &Index,
    workspace: &str,
    session: &str,
    repo: &str,
    repo_real: Option<&Path>,
    tab: u32,
) -> Option<ArchivedChat> {
    let all = index.all.as_ref()?;
    let to_archived = |id: &String, e: &Entry| -> Option<ArchivedChat> {
        let p = e
            .home
            .as_ref()
            .and_then(|h| h.provider.as_deref())
            .or(e.owner.as_deref())?;
        if e.deleted_by.iter().any(|d| d == p) {
            return None;
        }
        let title = e
            .title
            .clone()
            .or_else(|| e.home.as_ref()?.title.clone())
            .unwrap_or_else(|| "Earlier chat".into());
        Some(ArchivedChat {
            repo: repo.into(),
            provider: provider(p),
            id: id.clone(),
            title,
            archived: e.archived,
        })
    };
    let same_home = |e: &Entry| {
        e.home
            .as_ref()
            .is_some_and(|h| h.workspace == workspace && h.session == session)
    };
    let same_cwd = |e: &Entry| {
        let Some(cwd) = e.cwd.as_deref() else {
            return false;
        };
        if cwd == repo {
            return true;
        }
        repo_real.is_some_and(|real| index.real_cwds.get(cwd).is_some_and(|r| r == real))
    };
    if let Some(found) = all
        .iter()
        .filter(|(_, e)| {
            same_home(e) && e.home.as_ref().and_then(|h| h.tab) == Some(tab) && same_cwd(e)
        })
        .find_map(|(id, e)| to_archived(id, e))
    {
        return Some(found);
    }
    all.iter()
        .filter(|(_, e)| (same_home(e) || e.home.is_none()) && same_cwd(e))
        .max_by_key(|(_, e)| e.home.as_ref().map_or(0, |h| h.at))
        .and_then(|(id, e)| to_archived(id, e))
}

fn has_archived_candidate(index: &Index, workspace: &str, session: &str) -> bool {
    index.all.as_ref().is_some_and(|all| {
        all.values().any(|e| {
            e.cwd.is_some()
                && e.home
                    .as_ref()
                    .is_none_or(|h| h.workspace == workspace && h.session == session)
        })
    })
}

/// Pure in-memory archive lookup using exact `cwd` or an already-cached real path.
pub fn archived_at_cached(
    workspace: &str,
    session: &str,
    repo: &str,
    tab: u32,
    cx: &App,
) -> Option<ArchivedChat> {
    let index = cx.try_global::<Index>()?;
    let real = index.real_cwds.get(repo).map(PathBuf::as_path);
    archived_at_in(index, workspace, session, repo, real, tab)
}

/// Archive lookup that resolves `repo`'s canonical path on `blocking::run` when not cached.
pub fn archived_at(
    workspace: String,
    session: String,
    repo: String,
    tab: u32,
    cx: &App,
) -> Task<Option<ArchivedChat>> {
    let Some(index) = cx.try_global::<Index>() else {
        return Task::ready(None);
    };
    if let Some(found) = archived_at_in(
        index,
        &workspace,
        &session,
        &repo,
        index.real_cwds.get(&repo).map(PathBuf::as_path),
        tab,
    ) {
        return Task::ready(Some(found));
    }
    if index.real_cwds.contains_key(&repo) || !has_archived_candidate(index, &workspace, &session) {
        return Task::ready(None);
    }
    let path = repo.clone();
    let resolve = blocking::run(cx, move || detached_core::os::real(Path::new(&path)));
    crate::spawn_or(
        cx,
        || None,
        async move |cx| {
            let real = resolve.await;
            cx.update(|cx| {
                if !cx.has_global::<Index>() {
                    return None;
                }
                let found = {
                    let index = cx.global::<Index>();
                    archived_at_in(index, &workspace, &session, &repo, Some(&real), tab)
                };
                cx.global_mut::<Index>().real_cwds.insert(repo, real);
                found
            })
        },
    )
}

fn command_cwd(key: &str) -> &str {
    key.split_once('\0').map_or(key, |(_, cwd)| cwd)
}

fn stale_command_keys(keys: Vec<String>) -> Vec<String> {
    keys.into_iter()
        .filter(|key| {
            let p = Path::new(command_cwd(key));
            p.is_absolute() && !p.is_dir()
        })
        .collect()
}

fn prune_commands(keys: Vec<String>, cx: &App) {
    let check = blocking::run(cx, move || stale_command_keys(keys));
    crate::spawn(cx, async move |cx| {
        let gone = check.await;
        if gone.is_empty() {
            return;
        }
        cx.update(|cx| {
            let Some(mut all) = ui_state::value(COMMANDS, cx)
                .and_then(Value::as_object)
                .cloned()
            else {
                return;
            };
            let before = all.len();
            for key in gone {
                all.remove(&key);
            }
            if all.len() != before {
                ui_state::set(COMMANDS, all, cx);
            }
        });
    })
    .detach();
}

/// The index's placed chats but archived ones, with the provider that shows each unless it
/// deleted it.
fn entries(cx: &App) -> impl Iterator<Item = (&String, &Entry, &Home, &'static Provider)> {
    index(cx).into_iter().flatten().filter_map(|(id, e)| {
        let home = e.home.as_ref().filter(|_| !e.archived)?;
        let p = home.provider.as_deref().or(e.owner.as_deref())?;
        (!e.deleted_by.iter().any(|d| d == p)).then(|| (id, e, home, provider(p)))
    })
}

/// The conversations the index places in `workspace`'s `session`, newest first, as (id,
/// provider, folder, home).
pub fn placed<'a>(
    workspace: &str,
    session: &str,
    cx: &'a App,
) -> Vec<(&'a str, &'static Provider, &'a str, &'a Home)> {
    let mut all: Vec<_> = entries(cx)
        .filter(|(_, _, h, _)| h.workspace == workspace && h.session == session)
        .filter_map(|(id, e, h, p)| Some((id.as_str(), p, e.cwd.as_deref()?, h)))
        .collect();
    all.sort_by_key(|(.., h)| Reverse(h.at));
    all
}

/// Detached's own conversations of `session`, archived ones too, as (id, provider, folder).
pub fn owned_by(
    workspace: &str,
    session: &str,
    cx: &App,
) -> Vec<(String, &'static Provider, String)> {
    index(cx)
        .into_iter()
        .flatten()
        .filter_map(|(id, e)| {
            let (home, owner) = (e.home.as_ref()?, e.owner.as_deref()?);
            let cwd = e.cwd.clone()?;
            (home.workspace == workspace && home.session == session)
                .then(|| (id.clone(), provider(owner), cwd))
        })
        .collect()
}

/// Shows the conversation a restored tab showed in `chat`, now or once the index is loaded.
pub fn restore(chat: &Entity<Chat>, cx: &mut App) {
    let index = cx.default_global::<Index>();
    if index.all.is_some() {
        chat.update(cx, Chat::rebind);
    } else {
        index.waiting.push(chat.downgrade());
    }
}

pub fn close(chat: &Entity<Chat>, cx: &mut App) {
    let data = chat.read(cx);
    if data.is_mirror() {
        return;
    }
    let (scope, id) = (data.scope.clone(), data.id.clone());
    if let Some(chats) = cx.default_global::<Chats>().chats.get_mut(&scope) {
        chats.remove(&id);
    }
    cx.default_global::<HostChats>();
    chat.update(cx, Chat::end);
}

pub fn close_under(scope: &ScopeId, roots: Vec<(PathBuf, PathBuf)>, cx: &mut App) {
    close_under_task(scope, roots, cx).detach();
}

pub(crate) fn close_under_task(
    scope: &ScopeId,
    roots: Vec<(PathBuf, PathBuf)>,
    cx: &mut App,
) -> Task<Vec<String>> {
    if roots.is_empty() {
        return Task::ready(vec![]);
    }
    let mut matched = Vec::new();
    let mut unmatched = Vec::new();
    for chat in all(scope, cx) {
        let repo = &chat.read(cx).repo;
        let path = Path::new(repo);
        if roots
            .iter()
            .any(|(r, real_r)| path.starts_with(r) || path.starts_with(real_r))
        {
            matched.push(chat.clone());
        } else {
            unmatched.push((chat.downgrade(), repo.clone()));
        }
    }
    let mut closed = Vec::new();
    for chat in &matched {
        closed.extend(chat.read(cx).session_ids(cx));
        close(chat, cx);
    }
    if unmatched.is_empty() {
        return Task::ready(closed);
    }
    let check = blocking::run(cx, move || {
        unmatched
            .into_iter()
            .filter(|(_, repo)| {
                let real = detached_core::os::real(Path::new(repo));
                roots.iter().any(|(_, real_r)| real.starts_with(real_r))
            })
            .map(|(chat, _)| chat)
            .collect::<Vec<_>>()
    });
    crate::spawn_or(cx, Vec::new, async move |cx| {
        let to_close = check.await;
        cx.update(|cx| {
            for chat in to_close {
                if let Some(chat) = chat.upgrade() {
                    closed.extend(chat.read(cx).session_ids(cx));
                    close(&chat, cx);
                }
            }
        });
        closed
    })
}

pub fn close_workspace(workspace: &str, cx: &mut App) {
    let scope = ScopeId::local(workspace.into());
    let chats: Vec<_> = all(&scope, cx).cloned().collect();
    for c in &chats {
        close(c, cx);
    }
}

pub fn done(stop: Option<StopReason>) -> bool {
    stop.is_some_and(|s| s != StopReason::Cancelled)
}

pub fn can_start(cx: &mut App) -> bool {
    if Settings::ready(cx) && !providers(cx).is_empty() {
        return true;
    }
    let message = if Settings::ready(cx) {
        "Enable a provider in Settings › Agents to start a chat"
    } else {
        "Agent settings are loading"
    };
    Activity::global(cx).update(cx, |a, cx| a.say(message, false, cx));
    false
}

pub fn provider_config(cx: &App) -> Config {
    provider_config_in(Workspace::get(cx).local_id(), cx)
}

pub fn provider_config_in(scope: &ScopeId, cx: &App) -> Config {
    Settings::in_scope(cx, scope)
        .and_then(|settings| settings.block(adapters::BLOCK))
        .unwrap_or_default()
}

pub fn providers(cx: &App) -> Vec<&'static Provider> {
    let config = provider_config(cx);
    PROVIDERS.into_iter().filter(|p| config.shows(p)).collect()
}

pub fn provider(id: &str) -> &'static Provider {
    PROVIDERS
        .into_iter()
        .find(|p| p.id == id)
        .unwrap_or(&CLAUDE)
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Snapshot {
    number: u32,
    repo: String,
    owner: Option<(String, String)>,
    checkouts: Vec<RepoInfo>,
    #[serde(default)]
    all_repos: bool,
    provider: String,
    sessions: Vec<session::Snapshot>,
    topic: Option<String>,
    title: Option<String>,
    mode: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    #[serde(default)]
    disabled_plugins: BTreeSet<String>,
    review: Option<Project>,
    configured: bool,
    resumed: bool,
    terminal: bool,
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
                configured: chat.configured,
                resumed: chat.resumed,
                terminal: chat.terminal,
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
            chat.topic = snapshot.topic;
            chat.title = snapshot.title;
            chat.mode = snapshot.mode;
            chat.model = snapshot.model;
            chat.effort = snapshot.effort;
            chat.disabled_plugins = snapshot.disabled_plugins;
            chat.review = snapshot.review;
            chat.configured = snapshot.configured;
            chat.resumed = snapshot.resumed;
            chat.terminal = snapshot.terminal;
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

fn has_messages(items: &[Item]) -> bool {
    items.iter().any(|it| match it {
        Item::Note(_) | Item::Error(_) => false,
        Item::Text(t) | Item::Thought(t) => !t.trim().is_empty(),
        _ => true,
    })
}

fn preferred_provider(preset: &Preset, config: &Config) -> Option<&'static Provider> {
    let mut providers = PROVIDERS.into_iter().filter(|p| config.shows(p));
    providers
        .clone()
        .find(|p| p.id == preset.provider)
        .or_else(|| providers.next())
}

pub fn default_provider_in(scope: &ScopeId, cx: &App) -> Option<&'static Provider> {
    let settings = Settings::in_scope(cx, scope)?;
    if scope.is_local() && !Settings::ready(cx) {
        return None;
    }
    preferred_provider(&Preset::read(settings), &provider_config_in(scope, cx))
}

fn defaults(cx: &App) -> Option<(&'static Provider, Choices)> {
    let preset = Preset::read(Settings::get(cx));
    let p = preferred_provider(&preset, &provider_config(cx))?;
    Some((p, choices(&preset, p)))
}

pub fn cached_efforts<'a>(
    preset: &'a Preset,
    provider: &str,
    model: Option<&str>,
) -> Option<&'a [String]> {
    let models = preset.models(provider);
    let efforts = preset.efforts(provider);
    if !efforts.is_empty() && models.iter().all(|m| m.efforts.is_empty()) {
        Some(efforts)
    } else {
        Model::find(models, model.unwrap_or("default")).map(|m| m.efforts.as_slice())
    }
}

fn choices(preset: &Preset, p: &Provider) -> Choices {
    let mut choices = preset.providers.get(p.id).cloned().unwrap_or_default();
    choices.mode = choices
        .mode
        .and_then(|m| p.mode(&m).map(|s| s.mode.as_str().into()));
    choices
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use detached_core::adapters::ANTIGRAVITY;
    use detached_core::git::testutil::Sandbox;
    use gpui::TestAppContext;

    use super::*;
    use crate::wait_until;

    #[test]
    fn stale_command_cache_entries_are_pruned_while_live_and_opaque_keys_stay() {
        let sb = Sandbox::new();
        let live = sb.path("live");
        let gone = sb.path("gone");
        let gone_legacy = sb.path("gone-legacy");
        std::fs::create_dir_all(&live).unwrap();
        let gone_key = format!("antigravity\0{}", gone.display());
        let legacy_key = gone_legacy.display().to_string();
        let live_key = format!("claude\0{}", live.display());
        let keys = vec![
            gone_key.clone(),
            legacy_key.clone(),
            live_key.clone(),
            "unrelated repo".into(),
        ];
        let stale = stale_command_keys(keys);
        assert_eq!(stale, vec![gone_key, legacy_key]);
        assert!(stale_command_keys(vec![live_key, "unrelated repo".into()]).is_empty());
    }

    #[gpui::test]
    fn a_gone_cwd_on_restart_is_archived_and_redirects_without_starting_an_agent(
        cx: &mut TestAppContext,
    ) {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        sb.state
            .add_folder(None, repo.display().to_string())
            .unwrap();
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let wt = sb.path("wt");
        std::fs::create_dir_all(&wt).unwrap();
        let cwd = wt.display().to_string();
        chat_index::created_in(&sb.state, "orphan-1", ANTIGRAVITY.id, Some(&cwd)).unwrap();
        chat_index::place(
            &sb.state,
            "orphan-1",
            &cwd,
            Home {
                workspace: ws.clone(),
                session: MAIN.into(),
                provider: Some(ANTIGRAVITY.id.into()),
                tab: Some(0),
                title: Some("Console prefix".into()),
                ..Home::default()
            },
        )
        .unwrap();
        std::fs::remove_dir_all(&wt).unwrap();

        let state = Arc::new(sb.state);
        let _dir = sb.dir;
        cx.update(|cx| crate::init(state.clone(), cx));
        wait_until(cx, |cx| index(cx).is_some());

        assert!(chat_index::index(&state)["orphan-1"].archived);
        cx.read(|cx| assert!(placed(&ws, MAIN, cx).is_empty()));

        let chat = cx.update(|cx| local(ws.clone(), MAIN.into(), cwd.clone(), 0, vec![], cx));
        cx.update(|cx| restore(&chat, cx));
        let redirect = chat.update(cx, |c, _| c.take_archived_redirect()).unwrap();
        assert_eq!(redirect.id, "orphan-1");
        assert_eq!(redirect.provider.id, ANTIGRAVITY.id);
        assert_eq!(redirect.title, "Console prefix");
        assert!(chat.read_with(cx, |c, _| c.sessions.is_empty()));

        // Submitting on a gone folder never spawns a session.
        let sent = chat.update(cx, |c, cx| c.send("hello", cx));
        assert!(!sent);
        assert!(chat.read_with(cx, |c, _| c.sessions.is_empty()));
    }

    #[gpui::test]
    fn rebind_archives_and_redirects_when_folder_vanishes_after_index_load(
        cx: &mut TestAppContext,
    ) {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        sb.state
            .add_folder(None, repo.display().to_string())
            .unwrap();
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let wt = sb.path("wt");
        let wt_str = wt.display().to_string();
        sb.git(&repo, &["worktree", "add", "-qb", "active-wt", &wt_str]);
        let set =
            detached_core::sessions::adopt(&sb.state, &ws, "Active", std::slice::from_ref(&wt_str))
                .unwrap();
        let scratch = detached_core::sessions::chat_root(&sb.state, &ws, &set.id)
            .unwrap()
            .join("c1");
        std::fs::create_dir_all(&scratch).unwrap();
        let scratch_str = scratch.display().to_string();
        chat_index::created_in(&sb.state, "scratch-1", ANTIGRAVITY.id, Some(&scratch_str)).unwrap();
        chat_index::place(
            &sb.state,
            "scratch-1",
            &scratch_str,
            Home {
                workspace: ws.clone(),
                session: set.id.clone(),
                provider: Some(ANTIGRAVITY.id.into()),
                tab: Some(0),
                title: Some("Deleted scratch".into()),
                ..Home::default()
            },
        )
        .unwrap();

        let state = Arc::new(sb.state);
        let _dir = sb.dir;
        cx.update(|cx| crate::init(state.clone(), cx));
        wait_until(cx, |cx| index(cx).is_some());
        assert!(!chat_index::index(&state)["scratch-1"].archived);

        // Delete the scratch folder externally after Index has loaded.
        std::fs::remove_dir_all(&scratch).unwrap();

        let chat = cx.update(|cx| {
            local(
                ws.clone(),
                set.id.clone(),
                scratch_str.clone(),
                0,
                vec![],
                cx,
            )
        });
        cx.update(|cx| restore(&chat, cx));
        let redirect = chat.update(cx, |c, _| c.take_archived_redirect()).unwrap();
        assert_eq!(redirect.id, "scratch-1");
        assert!(!redirect.archived);
        wait_until(cx, |_| chat_index::index(&state)["scratch-1"].archived);
    }

    #[gpui::test]
    fn failed_attachment_save_reports_status_error(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let missing = sb.path("missing.txt");
        let state = Arc::new(sb.state);
        let _dir = sb.dir;
        cx.update(|cx| crate::init(state, cx));

        let chat = cx.update(|cx| {
            local(
                "ws".into(),
                MAIN.into(),
                repo.display().to_string(),
                0,
                vec![],
                cx,
            )
        });
        let mut prompt = Prompt {
            parts: vec![Part::File {
                path: missing,
                text: None,
            }],
            ..Prompt::default()
        };
        chat.read_with(cx, |c, cx| c.keep_attachments(&mut prompt, cx));
        wait_until(cx, |cx| {
            Activity::global(cx)
                .read(cx)
                .message
                .as_ref()
                .is_some_and(|m| m.error && m.text.contains("chat attachment"))
        });
    }

    #[gpui::test]
    fn chat_deltas_do_not_wake_chats_global_while_summary_changes_do(cx: &mut TestAppContext) {
        use std::cell::Cell;
        use std::rc::Rc;

        let _dir = crate::boot(cx);
        let ui_wakes = Rc::new(Cell::new(0usize));
        let host_wakes = Rc::new(Cell::new(0usize));
        let (ui_c, host_c) = (ui_wakes.clone(), host_wakes.clone());
        let (_ui_sub, _host_sub, chat) = cx.update(|cx| {
            let ui_sub = cx.observe_global::<Chats>(move |_| ui_c.set(ui_c.get() + 1));
            let host_sub = observe_host(cx, move || host_c.set(host_c.get() + 1));
            let chat = local("ws".into(), MAIN.into(), "/repo".into(), 0, vec![], cx);
            (ui_sub, host_sub, chat)
        });
        cx.run_until_parked();
        // Boot's own jobs may still wake both; count from here.
        let (ui, host) = (ui_wakes.get(), host_wakes.get());

        // Unchanged summary (like a streaming text delta) wakes host projection, not UI Chats.
        chat.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert_eq!(ui_wakes.get(), ui);
        assert!(host_wakes.get() > host);
        let host = host_wakes.get();

        // A summary change (topic/title) wakes both.
        chat.update(cx, |c, cx| {
            c.topic = Some("First prompt".into());
            cx.notify();
        });
        cx.run_until_parked();
        assert!(ui_wakes.get() > ui);
        assert!(host_wakes.get() > host);
    }
}
