//! Host-owned chats and their session chains.

use std::collections::BTreeSet;

use detached_core::adapters::{self, Provider};
use detached_core::backend::{Chip, Kind, Part, Prompt, SlashCommand, Spec, Update, random};
use detached_core::chat_index::Home;
use detached_core::chat_settings::Choices;
use detached_core::error::{Error, Result};
use detached_core::plugins::PluginFilter;
use detached_core::sessions::MAIN;
use detached_core::trust::Project;
use detached_core::types::RepoInfo;
use futures::channel::oneshot;
use gpui::{App, Context, Entity, EventEmitter, Subscription, Task};
use serde_json::Value;

use crate::blocking;
use crate::calls::ScopeId;
use crate::session::{self, End, Item, QueueEdit, Session, State as Run, Submission};
use crate::settings::Settings;
use crate::ui_state;
use crate::workspace::Workspace;

mod feed;
mod index;
mod kept;
mod prepare;
mod registry;
mod renew;
mod reopen;
mod settings;
mod snapshot;

use feed::has_messages;

pub(crate) use kept::forget_mission;
pub use kept::{
    DRAFT, KeptPart, delete_copies, draft_file, forget as forget_kept, forget_conversation,
    keep_said, said, save_part,
};
pub use prepare::{Held, Preparing};

pub use index::{
    archived_at, archived_at_cached, entry_title, history_owned, owned_by, placed, restore,
    title_of, when_indexed,
};
pub(crate) use index::{context_of, init, number_of};
pub use registry::{
    Chats, all, by_host_id, by_id, close, close_under, close_workspace, find, local, locals,
    mirrors,
};
pub(crate) use registry::{close_under_task, end, next_number, observe_host, wake_host};
pub(crate) use renew::renew_all;
pub use renew::{Next, outdated};
pub(crate) use reopen::open_conductor;
use settings::{COMMANDS, defaults, prune_commands};
pub use settings::{
    can_start, default_provider_in, provider, provider_config, provider_config_in, providers,
    providers_in,
};
pub(crate) use snapshot::{Snapshot, capture, project, project_items};

#[derive(Clone)]
pub struct ArchivedChat {
    pub repo: String,
    pub provider: &'static Provider,
    pub id: String,
    pub title: String,
    pub archived: bool,
}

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
    next: Option<Next>,
    pub sessions: Vec<Entity<Session>>,
    /// How many of `sessions`, the first ones, are earlier conversations, brought back to read.
    earlier: usize,
    pub topic: Option<String>,
    /// A mirror's title, from its host's index.
    title: Option<String>,
    mode: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub disabled_plugins: BTreeSet<String>,
    /// The settings of a repo, for the user to trust.
    pub review: Option<Project>,
    /// Which repo of the mission `review` is of; none for the chat's own.
    pub review_of: Option<String>,
    /// The settings put off or trusted here: their repo and key, whatever their bytes.
    dismissed: BTreeSet<(String, String)>,
    accepted: BTreeSet<(String, String)>,
    /// The repo's own settings were read and are not trusted.
    untrusted: bool,
    /// Checks begun, and the latest whose answer is shown: an older one may finish later.
    checks: u64,
    seen: u64,
    remembered: Option<Vec<SlashCommand>>,
    configured: bool,
    /// It shows a past conversation.
    resumed: bool,
    visible: bool,
    pub terminal: bool,
    /// A window here has a box for it, where messages come back to.
    pub has_box: bool,
    was_busy: bool,
    /// The conversation and home last written to the index.
    home: Option<(String, Home)>,
    preparing: Option<Preparing>,
    start: Option<prepare::Start>,
    archived_redirect: Option<ArchivedChat>,
    redirected: bool,
    gone_notified: bool,
    kept: kept::Keeping,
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
            next: None,
            sessions: vec![],
            earlier: 0,
            topic: None,
            title: None,
            mode: choices.mode,
            model: choices.model,
            effort: choices.effort,
            disabled_plugins: BTreeSet::new(),
            review: None,
            review_of: None,
            dismissed: BTreeSet::new(),
            accepted: BTreeSet::new(),
            untrusted: false,
            checks: 0,
            seen: 0,
            remembered: None,
            configured: false,
            resumed: false,
            visible: false,
            terminal: false,
            has_box: false,
            was_busy: false,
            home: None,
            preparing: None,
            start: None,
            archived_redirect: None,
            redirected: false,
            gone_notified: false,
            kept: kept::Keeping::default(),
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

    fn open(&mut self, past: Option<String>, cx: &mut Context<Self>) -> Entity<Session> {
        let past = if self.turn_over(cx) { None } else { past };
        let previous = self.current().cloned();
        self.remembered = None;
        let mut spec = Spec::new(self.provider, &self.repo, Kind::Chat);
        spec.mode = self.mode().into();
        spec.model = self.model.clone();
        spec.effort = self.effort.clone();
        spec.validate_choices = !self.resumed;
        let on_main = self.all_repos
            && self.scope.is_local()
            && self.owner.as_ref().is_some_and(|(_, id)| id == MAIN);
        let shown = Workspace::all(cx)
            .find(|w| on_main && w.scope_id() == &self.scope && w.session_id() == MAIN);
        let repos = shown.map_or_else(|| self.checkouts.clone(), |w| w.session_repos().to_vec());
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
            let sleeps = s.read(cx).state == Run::Ended(End::Hibernated);
            if visible && !self.terminal && sleeps && self.next.is_none() {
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
        if let Some(id) = self.current().map(|s| s.read(cx).resumes()) {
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
            // One that never was in a chat of ours asks before it acts.
            self.mode = Some(detached_core::backend::Mode::Ask.as_str().into());
            if let Some(home) = home {
                self.mode = home.mode;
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
            && !self.agent_missing(cx)
            && self.current().is_some_and(|s| {
                matches!(
                    s.read(cx).state,
                    Run::Ended(End::Crashed(_) | End::Failed(_))
                )
            })
    }

    /// Whether `restart` works: on an agent that failed, or on a live one, whose process it swaps.
    pub fn restartable(&self, cx: &App) -> bool {
        self.can_restart(cx)
            || !self.terminal && self.current().is_some_and(|s| s.read(cx).can_renew())
    }

    pub fn restart(&mut self, cx: &mut Context<Self>) {
        if self.is_mirror() || !self.restartable(cx) {
            return;
        }
        match self.live(cx) {
            Some(s) => s.update(cx, |s, cx| s.renew(cx)),
            None => self.reopen(cx),
        }
    }

    /// `restart` that does not wait for what the agent does now.
    pub fn restart_now(&mut self, cx: &mut Context<Self>) {
        match self.live(cx) {
            Some(s) => s.update(cx, Session::renew_now),
            None => self.restart(cx),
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

    /// `send`, but while the agent works the prompt waits for its next turn.
    pub fn queue(&mut self, prompt: impl Into<Prompt>, cx: &mut Context<Self>) -> bool {
        self.submit(Submission::from(prompt.into()).waits(true), cx)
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
        self.kept
            .edited
            .take_if(|(place, _)| *place == submission.place);
        let queues = |run: &Entity<Session>| {
            let run = run.read(cx);
            run.can_reinsert() || run.is_passive()
        };
        if let Some(run) = self.current().filter(|run| queues(run)).cloned() {
            run.update(cx, |run, cx| run.reinsert_queued(submission, cx));
            cx.notify();
            true
        } else {
            self.submit(submission, cx)
        }
    }

    /// Changes the message `key` that waits.
    pub(crate) fn edit_queue(
        &mut self,
        key: u64,
        edit: QueueEdit,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let run = self.current().cloned();
        let changed = match (run, edit) {
            (Some(run), QueueEdit::Restore) if self.can_requeue(cx) => run
                .update(cx, |run, _| run.take_removed(key))
                .is_some_and(|back| self.requeue(back, cx)),
            (Some(run), edit) => {
                let sends = matches!(edit, QueueEdit::Send);
                let changed = run.update(cx, |run, cx| run.edit_queue(key, edit, cx));
                if changed && sends && self.live(cx).is_none() && !self.terminal {
                    self.reopen(cx);
                }
                changed
            }
            (None, _) => false,
        };
        let gone = || Error::Other("The message no longer waits".into());
        changed.then_some(()).ok_or_else(gone)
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
        self.keep_attachments(&mut submission.prompt, cx);
        submission = match self.hold(submission) {
            Some(submission) => submission,
            None => {
                self.keep(cx);
                cx.notify();
                return true;
            }
        };
        let prompt = &submission.prompt;
        if self.is_new(cx) {
            if !can_start(cx) {
                return false;
            }
            if !provider_config(cx).shows(self.provider) {
                crate::activity::say(
                    format!(
                        "{} is disabled. Select an enabled provider to send this message.",
                        self.provider.name
                    ),
                    false,
                    cx,
                );
                return false;
            }
        }
        let was_live = self.live(cx).is_some();
        let s = self
            .live(cx)
            .unwrap_or_else(|| self.open(self.conversation(cx).map(String::from), cx));
        if self.topic.is_none() {
            let topic = topic_of(prompt);
            if let Some((ws, set)) = self.owner().filter(|(_, set)| *set != MAIN) {
                name_mission(ws, set, &topic, cx);
            }
            self.topic = Some(topic);
        }
        // What goes at once goes before what was brought back.
        let first = (!submission.waits && !was_live).then_some(submission.queue_key);
        s.update(cx, |s, cx| {
            s.submit(submission, cx);
            if let Some(key) = first {
                s.move_queued(key, 0, cx);
            }
        });
        self.keep(cx);
        cx.notify();
        true
    }

    /// How many attachments the chat's messages and queue carry, which numbers the next ones.
    pub fn attachments(&self, cx: &App) -> usize {
        let held = self.start.iter().flat_map(|s| &s.held);
        let held = held.map(|s| s.prompt.parts.len());
        let queued = self.current().map(|s| s.read(cx).queued());
        let queued = queued.into_iter().flatten().map(|(_, chips)| chips.len());
        let sent = self.feed(cx).map(|(_, it)| match it {
            Item::Attached(chips) => chips.len(),
            _ => 0,
        });
        sent.chain(held).chain(queued).sum()
    }

    /// Numbers the prompt's parts and copies each into the chat's folder.
    fn keep_attachments(&mut self, prompt: &mut Prompt, cx: &App) {
        if prompt.parts.is_empty() || !prompt.chips.is_empty() {
            return;
        }
        let dir = self.files(cx);
        let first = self.attachments(cx);
        prompt.chips = (prompt.parts.iter().enumerate())
            .map(|(i, part)| {
                let chip = part.chip();
                self.kept.copied += 1;
                Chip {
                    name: chip.numbered(first + i + 1),
                    saved: Some(dir.join(format!("{}-{}", self.kept.copied, chip.name))),
                    ..chip
                }
            })
            .collect();
        let to = prompt.chips.iter().filter_map(|c| c.saved.clone());
        for (part, to) in prompt.parts.iter().cloned().zip(to) {
            // A file sent by its path may be of any size, and it stays where it is.
            let any_size = matches!(part, Part::File { text: None, .. });
            let copy = move || save_part(part, &to);
            let copied = match any_size {
                true => blocking::run(cx, copy),
                false => blocking::save(cx, copy),
            };
            crate::spawn(cx, async move |cx| {
                if let Err(e) = copied.await {
                    let e = format!("Could not save chat attachment: {e}");
                    cx.update(|cx| crate::activity::say(e, true, cx));
                }
            })
            .detach();
        }
    }

    fn changed(&mut self, s: Entity<Session>, cx: &mut Context<Self>) {
        if Some(&s) == self.current() {
            let repos = s.read(cx).who.repos.as_ref();
            if let Some(repos) = repos.filter(|r| self.checkouts != **r).cloned() {
                self.checkouts = repos;
                self.check_trust(cx);
            }
            let run = s.read(cx);
            if (run.wake_requested() || run.restart_due(cx)) && !self.terminal {
                self.reopen(cx);
                return;
            }
            if !run.is_passive()
                && self.sessions[self.earlier].read(cx).is_passive()
                && has_messages(&run.items[..run.history])
                && self.sessions[self.earlier + 1..self.sessions.len() - 1]
                    .iter()
                    .all(|s| !has_messages(&s.read(cx).items))
            {
                drop(self._watch.remove(self.earlier));
                self.sessions.remove(self.earlier);
            }
            let replayed = !run.is_passive()
                && run.history != 0
                && self.sessions[self.earlier..self.sessions.len() - 1]
                    .iter()
                    .any(|s| has_messages(&s.read(cx).items));
            let (commands, returned, unsent, back, ended, kept) = s.update(cx, |s, _| {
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
                let back = match returned.is_some() {
                    true => std::mem::take(&mut s.kept),
                    false => vec![],
                };
                (commands.cloned(), returned, unsent, back, ended, kept)
            });
            if let Some(text) = returned {
                let prompt = Prompt {
                    text,
                    parts: back,
                    ..Prompt::default()
                };
                if self.has_box || self.live(cx).is_some() {
                    cx.emit(Returned(prompt));
                    if self.first_user(cx).is_none() {
                        self.topic = None;
                    }
                } else {
                    s.update(cx, |s, _| s.queue.push_back(prompt.into()));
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
            if let Some(first) = unsent {
                let queued = s.update(cx, |s, _| std::mem::take(&mut s.queue));
                for p in std::iter::once(first).chain(queued) {
                    if !self.submit(p.clone(), cx)
                        && let Some(prompt) = s.update(cx, |s, _| s.return_prompt(p))
                    {
                        cx.emit(Returned(prompt));
                    }
                }
            }
            let busy = s.read(cx).busy();
            if (self.was_busy && !busy) || ended {
                self.check_trust(cx);
            }
            self.was_busy = busy;
            self.place(cx);
            if !busy {
                self.keep_context(&s, cx);
            }
            self.keep(cx);
        }
        cx.notify();
    }

    fn work(
        &mut self,
        cx: &mut Context<Self>,
        f: impl AsyncFnOnce(gpui::WeakEntity<Self>, &mut gpui::AsyncApp) + 'static,
    ) {
        self._work.retain(|t| !t.is_ready());
        self._work.push(crate::spawn_entity(cx, f));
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
        (self.next, self.earlier) = (None, 0);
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

fn topic_of(prompt: &Prompt) -> String {
    match prompt.parts.first() {
        Some(part) if prompt.text.is_empty() => part.chip().name,
        _ => prompt.text.clone(),
    }
}

/// Gives a mission nobody named its first prompt's first line.
fn name_mission(ws: &str, id: &str, prompt: &str, cx: &mut App) {
    let scope = ScopeId::local(ws.to_owned());
    let (core, ws) = (crate::core(cx).clone(), ws.to_owned());
    let (id, prompt) = (id.to_owned(), prompt.to_owned());
    let named = crate::blocking::run(cx, move || {
        detached_core::sessions::name_by_prompt(&core, &ws, &id, &prompt)
    });
    crate::spawn(cx, async move |cx| {
        if named.await.is_ok() {
            cx.update(|cx| crate::workset::publish(&scope, None, cx));
        }
    })
    .detach();
}

#[cfg(test)]
mod tests;
