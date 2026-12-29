use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::mem::take;
use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};

use detached_core::backend::{self, Event, Prompt, Spec, Update};
use detached_core::chat_index;
use detached_core::chat_settings::SecondOpinion;
use detached_core::error::Result;
use detached_core::host as tools;
use detached_core::limits as quota;
use detached_core::logger::Level;
use detached_core::plugins::PluginFilter;
use detached_core::run_record::LimitShare;
use detached_core::sessions;
use detached_core::state::Cancel;
use detached_core::trust;
use detached_core::types::RepoInfo;
use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{App, AppContext, Context, Entity};

use super::access::{Access, OpenOpts, Started, Worker, access, start};
use super::events::{events, record, wake};
use super::guard::{guard, guarded};
use super::tools::{SessionPlugins, host_tools};
use super::{
    CONTINUE_ASSEMBLY, End, Item, Rows, Seat, Session, Sessions, State, Told, backend_name_for,
    configured_name, prompt_rows, resources, transcript,
};
use crate::agents::Agents;
use crate::blocking;
use crate::calls::ScopeId;
use crate::host::Identity;
use crate::inbox::{self, Wake};
use crate::settings::Settings;
use crate::waiting;
use crate::workspace::Workspace;

impl Session {
    /// Starts a session, or resumes the past session `past`, with its kind's host tools.
    pub fn open(spec: Spec, past: Option<String>, cx: &mut App) -> Entity<Session> {
        Session::open_as(spec, past, None, cx)
    }

    pub(crate) fn open_scoped_with_plugins(
        spec: Spec,
        past: Option<String>,
        repos: Vec<RepoInfo>,
        plugins: PluginFilter,
        cx: &mut App,
    ) -> Entity<Session> {
        Self::open_with(
            spec,
            past,
            OpenOpts {
                repos: Some(repos),
                plugins,
                ..OpenOpts::default()
            },
            cx,
        )
    }

    pub fn open_in_workset(
        spec: Spec,
        past: Option<String>,
        repos: Vec<RepoInfo>,
        owner: (String, String),
        cx: &mut App,
    ) -> Entity<Session> {
        Self::open_in_workset_with_plugins(spec, past, repos, owner, PluginFilter::default(), cx)
    }

    pub(crate) fn open_in_workset_with_plugins(
        mut spec: Spec,
        past: Option<String>,
        repos: Vec<RepoInfo>,
        owner: (String, String),
        plugins: PluginFilter,
        cx: &mut App,
    ) -> Entity<Session> {
        let workset = (spec.kind == backend::Kind::Chat).then_some(owner);
        spec.session_chat = workset.as_ref().is_some_and(|(ws, id)| {
            sessions::chat_owner(crate::core(cx), &spec.repo) == Some((ws.as_str(), id.as_str()))
        });
        spec.second_opinion = SecondOpinion::read(Settings::get(cx));
        Self::open_with(
            spec,
            past,
            OpenOpts {
                repos: Some(repos),
                workset,
                plugins,
                ..OpenOpts::default()
            },
            cx,
        )
    }

    /// `open` for a council participant in its seat.
    pub fn open_as(
        spec: Spec,
        past: Option<String>,
        seat: Option<Seat>,
        cx: &mut App,
    ) -> Entity<Session> {
        Self::open_with(
            spec,
            past,
            OpenOpts {
                seat,
                ..OpenOpts::default()
            },
            cx,
        )
    }

    pub(crate) fn open_council(
        spec: Spec,
        past: Option<String>,
        seat: Seat,
        scope: &ScopeId,
        cx: &mut App,
    ) -> Entity<Session> {
        let owner = (scope.workspace.clone(), sessions::MAIN.to_owned());
        Self::open_with(
            spec,
            past,
            OpenOpts {
                seat: Some(seat),
                workset: Some(owner),
                ..OpenOpts::default()
            },
            cx,
        )
    }

    /// Stays closed and notifies when its transcript or read error is ready.
    pub fn past(mut spec: Spec, id: String, cx: &mut App) -> Entity<Session> {
        spec.tools = None;
        let read = transcript(
            spec.provider,
            spec.repo.clone(),
            id.clone(),
            |updates| {
                let (mut items, mut whole, mut tools) = (vec![], 0, HashMap::new());
                for update in updates {
                    record(&mut items, &mut whole, &mut tools, update);
                }
                items
            },
            cx,
        );
        let workspace = Workspace::get(cx).local_id().clone();
        let past = Self::ended(spec, Some(id), workspace, cx);
        past.update(cx, |s, cx| {
            s.task(cx, async move |this, cx| {
                let read = read.await;
                this.update(cx, |s, cx| {
                    match read {
                        Ok(items) => {
                            s.history = items.len();
                            prompt_rows::splice(&mut s.prompt_rows, 0, 0, items.len());
                            s.items.splice(0..0, items);
                            s.structure_rev += 1;
                            s.reindex_tools(0);
                            s.forget_heard();
                        }
                        Err(e) => s.fail(e.to_string()),
                    }
                    cx.notify();
                })
                .ok();
            });
        });
        past
    }

    /// A session without an agent, for what a chat holds until it opens one.
    pub(crate) fn ended(
        spec: Spec,
        id: Option<String>,
        workspace: ScopeId,
        cx: &mut App,
    ) -> Entity<Session> {
        cx.new(|cx| {
            let who = Identity::of(spec.kind, &spec.repo);
            let backend = configured_name(spec.provider, cx);
            let usage = id.as_ref().and_then(|id| crate::chat::context_of(id, cx));
            let mut s = Self::new(spec, id, who, None, workspace, backend);
            (s.state, s.usage) = (State::Ended(End::Closed), usage);
            s
        })
    }

    #[cfg(any(test, feature = "testutil"))]
    pub fn test_session(spec: Spec, cx: &mut App) -> Entity<Session> {
        cx.new(|cx| {
            let who = Identity::of(spec.kind, &spec.repo);
            let workspace = Workspace::get(cx).local_id().clone();
            let backend = configured_name(spec.provider, cx);
            let mut s = Self::new(spec, None, who, None, workspace, backend);
            s.state = State::Running;
            s
        })
    }

    fn open_identity(
        spec: &Spec,
        seat: Option<&Seat>,
        has_workset: bool,
        worker: Option<&Worker>,
    ) -> Identity {
        let mut who = seat.map_or_else(|| Identity::of(spec.kind, &spec.repo), |s| s.who.clone());
        if let Some(worker) = worker {
            who = Identity::fix();
            if let Worker::Step(_) = worker {
                who.can = &["proc", "report_step", "ask_lead"];
            }
        } else if has_workset {
            who.can = match spec.session_chat {
                true => &[
                    "proc",
                    "define",
                    "env",
                    "gate",
                    "send",
                    "watch",
                    "council",
                    "assemble",
                    "work",
                    "answer",
                    "track",
                    "name",
                    "finish",
                    "finish_session",
                    "title",
                    "jira",
                    "tracker",
                    "forge",
                ],
                false => &[
                    "proc",
                    "define",
                    "env",
                    "gate",
                    "send",
                    "watch",
                    "council",
                    "assemble",
                    "work",
                    "answer",
                    "finish_session",
                    "title",
                    "jira",
                    "tracker",
                    "forge",
                ],
            };
        }
        who
    }

    pub(super) fn open_with(
        mut spec: Spec,
        past: Option<String>,
        opts: OpenOpts,
        cx: &mut App,
    ) -> Entity<Session> {
        let OpenOpts {
            seat,
            repos,
            workset,
            worker,
            plugins: plugin_filter,
        } = opts;
        let s = cx.new(|cx| {
            let sources = Workspace::sources(cx);
            let scope = workset.as_ref().map_or_else(
                || Workspace::get(cx).local_id().clone(),
                |(ws, _)| ScopeId::local(ws.clone()),
            );
            let workset = workset.filter(|(_, id)| id != sessions::MAIN);
            let mut who =
                Self::open_identity(&spec, seat.as_ref(), workset.is_some(), worker.as_ref());
            let core = (workset.is_some() && worker.is_none()).then(|| crate::core(cx).clone());
            let repos = if spec.session_chat {
                vec![]
            } else {
                repos.unwrap_or_else(|| who.repos_in(&scope, cx).to_vec())
            };
            sources.update(cx, |s, cx| {
                for repo in &repos {
                    s.hold_in(&scope, &repo.path, cx);
                }
            });
            let entity_id = cx.entity_id();
            let held = cx.on_release(move |s: &mut Session, cx| {
                crate::keep_awake::session_active(cx, entity_id, false);
                if !matches!(s.state, State::Ended(_)) {
                    s.tell(Level::Info, "is let go");
                }
                s.cancel_plugins();
                s.interrupt_run(cx);
                if !s.replies.is_empty() {
                    waiting::asks_removed(cx, s.replies.keys().map(String::as_str));
                }
                let repos = s.who.repos.take().unwrap_or_default();
                sources.update(cx, |all, _| {
                    for repo in &repos {
                        all.release_in(&s.workspace, &repo.path);
                    }
                });
            });
            who.repos = Some(repos);
            who.workset = workset;
            let allow_plugins =
                spec.kind == backend::Kind::Chat && who.council.is_none() && who.subject.is_none();
            let plugin_filter = Arc::new(RwLock::new(plugin_filter));
            let plugin_cancel = Arc::new(Mutex::new(Cancel::default()));
            let tx = cx.global::<Sessions>().tx.clone();
            let plugins = allow_plugins.then(|| {
                let workspace = (!scope.workspace.is_empty()).then(|| scope.workspace.clone());
                Arc::new(SessionPlugins {
                    core: crate::core(cx).clone(),
                    workspace,
                    repo: std::path::PathBuf::from(&spec.repo),
                    filter: plugin_filter.clone(),
                    cancel: plugin_cancel.clone(),
                    me: cx.weak_entity(),
                    tx: tx.clone(),
                    warm: Default::default(),
                }) as Arc<dyn tools::PluginHost>
            });
            spec.guard = guard(&spec, &who, cx);
            spec.tools = Some(host_tools(who.clone(), cx.weak_entity(), tx, core, plugins));
            let backend = configured_name(spec.provider, cx);
            let mut s = Self::new(spec, past, who, seat, scope, backend);
            s.plugin_filter = plugin_filter;
            s.plugin_cancel = plugin_cancel;
            s.worker = worker;
            if matches!(s.worker, Some(Worker::Step(_))) {
                cx.observe(&crate::settings::Settings::global(cx), |s, _, _| {
                    _ = s.changed.unbounded_send(());
                })
                .detach();
            }
            s._held = Some(held);
            s.start(cx);
            s
        });
        if !matches!(s.read(cx).state, State::Ended(_)) {
            let all = &mut cx.global_mut::<Sessions>().all;
            all.retain(|s| s.upgrade().is_some());
            all.push(s.downgrade());
        }
        let (mut told, mut state) = (Told::default(), "");
        s.read(cx).tell_state(&mut state);
        cx.observe(&s, move |s, cx| {
            let live = s.read(cx);
            live.tell_state(&mut state);
            let active =
                !matches!(live.state, State::Ended(_)) && (live.busy() || !live.replies.is_empty());
            let sampling = live.is_working() && live.process_tree().is_some();
            let news = live.is_worker() && told.news(live);
            crate::keep_awake::session_active(cx, s.entity_id(), active);
            crate::chat::wake_host(cx);
            if news {
                inbox::changed(cx);
            }
            if sampling {
                resources::watch(cx);
            }
        })
        .detach();
        s
    }

    pub(super) fn new(
        spec: Spec,
        id: Option<String>,
        who: Identity,
        seat: Option<Seat>,
        workspace: ScopeId,
        backend_name: backend::Name,
    ) -> Self {
        let (changed, changes) = mpsc::unbounded();
        let backend = super::backend(backend_name);
        Self {
            entry_id: backend::random(),
            runtime_generation: None,
            mirrored_revision: 0,
            mirrored_queue: vec![],
            mirrored_keys: None,
            mirrored_worker: false,
            mirrored_turn_began_ms: None,
            mirrored_metrics: None,
            mirrored_resources: None,
            mirrored_caps: super::snapshot::MirroredCaps::default(),
            mirrored_recovering: false,
            blocks: backend.caps().blocks,
            backend_name,
            backend,
            workspace,
            spec,
            who,
            seat,
            worker: None,
            worker_scope: None,
            plugin_filter: Arc::new(RwLock::new(PluginFilter::default())),
            plugin_cancel: Arc::new(Mutex::new(Cancel::default())),
            step_tree: None,
            tokens: 0,
            failure: None,
            state: State::Starting,
            items: Rows::default(),
            structure_rev: 0,
            last_item_rev: 0,
            id,
            config: vec![],
            usage: None,
            cost: None,
            version: None,
            models: vec![],
            commands: None,
            account: None,
            tasks: vec![],
            parts: vec![],
            limits: None,
            lacks: vec![],
            history: 0,
            queue: VecDeque::new(),
            removed: VecDeque::new(),
            steering: None,
            given: None,
            prompt_states: BTreeMap::new(),
            prompt_rows: BTreeMap::new(),
            images: false,
            unsent: None,
            gives_back: false,
            returned: vec![],
            heard: vec![],
            replayed: vec![],
            editing: None,
            refused: false,
            picked: vec![],
            open: None,
            access: Access::default(),
            rules: vec![],
            replies: HashMap::new(),
            told_waits: HashSet::new(),
            assembly: None,
            assembly_resume: None,
            gate_op: None,
            turn: None,
            last_snapshots: vec![],
            last_run: None,
            ending: None,
            finishing: false,
            cancelled: false,
            whole: 0,
            tools: HashMap::new(),
            tool_times: Default::default(),
            done: false,
            woken: false,
            wake_pending: false,
            wake_due: None,
            trust_wake: false,
            renewal: Default::default(),
            restarts: vec![],
            restart_at: None,
            restart_at_ms: None,
            resume: false,
            resume_at: None,
            resume_wakes: false,
            out_until: None,
            retry_at: None,
            retries: 0,
            wake_counted: false,
            changed,
            changes: Some(changes),
            _watch: None,
            _held: None,
            _tasks: vec![],
            _model_check: None,
            hidden: false,
            hibernation: None,
            wake_retry: None,
            wake_retries: 0,
        }
    }

    fn reserve_past(
        &mut self,
        past: Option<&str>,
        me: &gpui::WeakEntity<Self>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(id) = past else {
            return true;
        };
        let me_id = me.entity_id();
        let owner = cx.global::<Sessions>().open.get(id).copied();
        let live = super::all(cx).any(|s| {
            let sid = s.entity_id();
            if sid == me_id {
                return false;
            }
            let run = s.read(cx);
            !matches!(run.state, State::Ended(_))
                && run.ending.is_none()
                && (owner == Some(sid) || (run.id.as_deref() == Some(id) && run.open.is_some()))
        });
        if live {
            self.reject_duplicate(cx);
            super::recovery::drop_from_all(cx, me_id);
            return false;
        }
        let g = cx.global_mut::<Sessions>();
        if g.open.contains_key(id) || g.terminal.contains_key(id) || !g.loading.insert(id.into()) {
            g.waiting.push(me.clone());
            return false;
        }
        true
    }

    /// Starts or resumes the session. A resume of an id open in a live session is refused; one
    /// still loading or ending waits for it, so no earlier close can follow it.
    pub(super) fn start(&mut self, cx: &mut Context<Self>) {
        if self.state != State::Starting {
            return;
        }
        let (core, me, past) = (crate::core(cx).clone(), cx.weak_entity(), self.id.clone());
        if !self.reserve_past(past.as_deref(), &me, cx) {
            return;
        }
        let g = cx.global::<Sessions>();
        let spec = Spec {
            exit_guard: self.spec.exit_guard.take(),
            ..self.spec.clone()
        };
        let (tx, changed) = (g.tx.clone(), self.changed.clone());
        let (accept, room) = (self.accept(), self.room());
        let workspace = (self.workspace.is_local() && !self.workspace.workspace.is_empty())
            .then(|| self.workspace.workspace.clone());
        let plugin_skills = self.who.allows_plugin_skills() && spec.kind == backend::Kind::Chat;
        blocking::run(cx, move || {
            let name = backend_name_for(&core, spec.provider);
            let limits = super::backend(name).caps_for(spec.provider).limits;
            let starting = me.clone();
            let _ = tx.unbounded_send(Box::new(move |cx| {
                let _ = starting.update(cx, |s, _| s.set_backend(name));
            }));
            let mut events = events(me.clone(), past.clone(), tx.clone());
            let provider = spec.provider.id;
            let mut account = None;
            let quota_tx = tx.clone();
            let owner = (past.is_none() && spec.kind == backend::Kind::Chat).then_some(provider);
            let repo = spec.repo.clone();
            let state = core.clone();
            let share_me = me.clone();
            let events = Box::new(move |mut event| {
                let mut share = None;
                let saved = match &event {
                    Event::Opened(opened) if limits => {
                        account.clone_from(&opened.account);
                        Some(quota::select(&state, provider, account.as_ref()))
                    }
                    Event::Update(Update::Limits {
                        windows,
                        before_turn,
                    }) if !windows.is_empty() => {
                        match quota::record(&state, provider, account.as_ref(), windows) {
                            Ok(previous) => {
                                if !before_turn {
                                    share = Some(LimitShare::between(&previous, windows));
                                }
                                Some(Ok(()))
                            }
                            Err(error) => Some(Err(error)),
                        }
                    }
                    _ => None,
                };
                if let Some(saved) = saved {
                    let _ = quota_tx.unbounded_send(Box::new(move |cx| match saved {
                        Ok(()) => crate::invalidate::limits_changed(cx),
                        Err(error) => crate::activity::background(
                            format!("Could not save {provider} limits: {error}"),
                            cx,
                        ),
                    }));
                }
                if let Some(share) = share {
                    let session = share_me.clone();
                    let _ = quota_tx.unbounded_send(Box::new(move |cx| {
                        let _ = session.update(cx, |s, _| {
                            if let Some(turn) = &mut s.turn {
                                for entry in share {
                                    turn.metrics.add_limit_share(entry);
                                }
                            }
                        });
                    }));
                }
                if let (Some(provider), Event::Opened(o)) = (owner, &mut event)
                    && let Err(error) = chat_index::created_in(&state, &o.id, provider, Some(&repo))
                {
                    let note = format!("Could not save chat ownership: {error}");
                    o.note = Some(
                        o.note
                            .take()
                            .map_or_else(|| note.clone(), |was| format!("{was}\n{note}")),
                    );
                }
                events(event);
            });
            let started = start(
                &core,
                name,
                spec.clone(),
                past.as_deref(),
                guarded(&spec, events),
                accept,
                (room, workspace, plugin_skills),
            );
            let started = started.map(|mut s| {
                let trees: Vec<&Path> = s.access.trees.iter().map(|t| Path::new(&t.path)).collect();
                if !trees.is_empty() {
                    let watch = trust::watch_all(&trees, spec.provider.trust, move || {
                        let _ = changed.unbounded_send(());
                    });
                    if let Ok(watch) = watch {
                        s.watch = Some(watch);
                    }
                }
                s
            });
            let _ = tx.unbounded_send(Box::new(move |cx| {
                // A gone session drops `started` here, which sends its close before the id is free.
                me.update(cx, |s, cx| s.started(started, cx)).ok();
                if let Some(id) = past {
                    cx.global_mut::<Sessions>().loading.remove(&id);
                    wake(cx);
                }
            }));
        })
        .detach();
    }

    /// Takes the started session in, unless it ended meanwhile: dropped, it closes.
    fn started(&mut self, started: Result<Started>, cx: &mut Context<Self>) {
        if self.state != State::Starting {
            return;
        }
        let s = match started {
            Ok(s) => s,
            Err(e) => {
                let why = e.to_string();
                self.fail(why.clone());
                self.close(End::Failed(why), cx);
                // The agent may be gone since it was last looked for.
                return Agents::global(cx).update(cx, |a, cx| a.load(cx));
            }
        };
        self.set_backend(s.backend_name);
        self.open = Some(s.session);
        if let (Some(guard), Some(agent)) = (&self.spec.guard, self.process_tree()) {
            guard.runs_as(agent);
        }
        self.spec.trusted = s.access.trusted;
        self.spec.extra_dirs.clone_from(&s.access.dirs);
        if let Some(repos) = &s.access.repos {
            self.scope(repos.clone(), cx);
        }
        self.access = s.access;
        // Its `Opened` may come before this or after.
        if self.version.is_some() {
            self.ready(cx);
        }
        cx.notify();
        if matches!(self.state, State::Ended(_)) {
            return;
        }
        self._watch = s.watch;
        let Some(mut changes) = self.changes.take() else {
            return;
        };
        // One recheck at a time, for every change that came while one ran.
        self.task(cx, async move |this, cx| {
            while changes.next().await.is_some() {
                while changes.try_recv().is_ok() {}
                let Ok(found) = this.update(cx, |s, cx| {
                    let (core, spec) = (crate::core(cx).clone(), s.spec.clone());
                    let (accept, room) = (s.accept(), s.room());
                    blocking::run(cx, move || {
                        access(&core, &spec, accept.as_deref(), room.as_ref())
                    })
                }) else {
                    return;
                };
                let found = found.await;
                if this.update(cx, |s, cx| s.recheck(found.ok(), cx)).is_err() {
                    return;
                }
            }
        });
    }

    /// Started: idle, its history before it, the settings picked meanwhile applied and a queued
    /// prompt sent.
    pub(super) fn ready(&mut self, cx: &mut Context<Self>) {
        if self.moves_in(cx) {
            return;
        }
        (self.state, self.history) = (State::Idle, self.items.len());
        if self.workspace.is_local() && self.who.council.is_none() {
            crate::hooks::session_started(
                &self.workspace.workspace,
                &self.spec.repo,
                self.id.as_deref(),
                self.who.workset.as_ref().map(|(_, id)| id.as_str()),
                self.spec.provider.id,
                self.is_worker(),
                cx,
            );
        }
        for setting in std::mem::take(&mut self.picked) {
            let _ = self.set(setting);
        }
        self.renewed();
        let resume = take(&mut self.resume);
        let assembly = self.assembly_resume.take();
        let given = self.given.take();
        let (heard, given) = match given {
            Some(given) if given.is_heard(&self.items) => (given.receipt, None),
            given => (None, given),
        };
        self.heard.extend(heard);
        self.forget_heard();
        if assembly
            .as_ref()
            .is_some_and(|expected| expected != &self.access)
        {
            self.return_queue();
            self.close(End::Trust, cx);
            return;
        }
        if let Some(at) = self.resume_at {
            self.wait_for_reset(
                at,
                self.resume_wakes || self.wake_due == Some(Wake::Retry),
                cx,
            );
        } else if let Some(given) = given {
            // It stands in the run before.
            self.give(given, cx);
        } else if let Some(p) = self.queue.pop_front() {
            self.submit(p, cx);
        } else if let Some(retry) = self.retry_at.take() {
            self.wait_to_retry(retry, cx);
        } else if assembly.is_some() {
            self.push_item(Item::User(CONTINUE_ASSEMBLY.into()));
            self.prepare_prompt(Prompt::from(CONTINUE_ASSEMBLY).into(), true, cx);
        } else if resume {
            self.go_on(cx);
        }
        if self.wake_due != Some(Wake::Retry)
            && self
                .id
                .as_deref()
                .is_some_and(|id| inbox::pending_report(cx, id))
        {
            self.wake_due = Some(Wake::Report);
        }
        if let Some(why) = self.wake_due.take() {
            self.wake(why, cx);
        }
        self.arm_hibernation(cx);
    }

    /// The repos the session snapshots: its own, or each one of its workspace in its folder.
    pub fn repos(&self, cx: &App) -> Vec<String> {
        let all = self.who.repos_in(&self.workspace, cx);
        if self.spec.session_chat || !self.spec.session_repos.is_empty() {
            return all.iter().map(|r| r.path.clone()).collect();
        }
        if all.iter().any(|r| r.path == self.spec.repo) {
            return vec![self.spec.repo.clone()];
        }
        let folder = Path::new(&self.spec.repo);
        let inside = all
            .iter()
            .filter(|r| Path::new(&r.path).starts_with(folder));
        let inside: Vec<String> = inside.map(|r| r.path.clone()).collect();
        match inside.is_empty() {
            true => vec![self.spec.repo.clone()],
            false => inside,
        }
    }
}
