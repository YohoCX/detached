use std::collections::BTreeMap;
use std::sync::Arc;

use detached_core::adapters;
use detached_core::backend::{
    self, Account, Chip, Config, ContextPart, Failure, Limit, Model, Piece, SlashCommand, Spec,
};
use detached_core::error::{Error, Result};
use detached_core::run_record::{Metrics, TurnRecord};
use detached_core::types::RepoInfo;
use gpui::{App, AppContext, Entity};
use serde::{Deserialize, Serialize};

use super::prompt_rows::PromptRows;
use super::renew::Renewal;
use super::transcript::Transcript;
use super::{PromptState, Retry, Session, State, resources};
use crate::calls::ScopeId;
use crate::host::Identity;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SnapshotBackend {
    Acp,
    Direct,
    Codex,
}

impl From<backend::Name> for SnapshotBackend {
    fn from(name: backend::Name) -> Self {
        match name {
            backend::Name::Acp => Self::Acp,
            backend::Name::Direct => Self::Direct,
            backend::Name::Codex => Self::Codex,
        }
    }
}

impl From<SnapshotBackend> for backend::Name {
    fn from(name: SnapshotBackend) -> Self {
        match name {
            SnapshotBackend::Acp => Self::Acp,
            SnapshotBackend::Direct => Self::Direct,
            SnapshotBackend::Codex => Self::Codex,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MirroredCaps {
    pub(super) limits: bool,
    pub(super) stop_task: bool,
    pub(super) steer: bool,
}

impl From<backend::Caps> for MirroredCaps {
    fn from(caps: backend::Caps) -> Self {
        Self {
            limits: caps.limits,
            stop_task: caps.stop_task,
            steer: caps.steer,
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Snapshot {
    pub(crate) entry_id: String,
    provider: String,
    repo: String,
    kind: backend::Kind,
    session_chat: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    session_repos: Vec<(String, String)>,
    mode: String,
    model: Option<String>,
    effort: Option<String>,
    workset: Option<(String, String)>,
    repos: Vec<RepoInfo>,
    worker: bool,
    metrics: Option<Metrics>,
    queued: Vec<(String, Vec<Chip>)>,
    /// Of those of `queued` that can still be changed: all but the one that goes to the agent now.
    #[serde(default)]
    queue_keys: Option<Vec<u64>>,
    /// Beside `queue_keys`; empty for one that was not sent from a window elsewhere.
    #[serde(default)]
    queue_receipts: Option<Vec<String>>,
    prompt_states: BTreeMap<String, PromptState>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    prompt_rows: PromptRows,
    tokens: u64,
    failure: Option<Failure>,
    state: State,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) items: Option<Transcript>,
    id: Option<String>,
    config: Vec<Config>,
    usage: Option<(u64, u64)>,
    cost: Option<f64>,
    version: Option<String>,
    models: Vec<Model>,
    commands: Option<Vec<SlashCommand>>,
    account: Option<Account>,
    tasks: Vec<backend::Task>,
    parts: Vec<ContextPart>,
    images: bool,
    limits: Option<Vec<Limit>>,
    lacks: Vec<Piece>,
    history: usize,
    last_run: Option<Arc<TurnRecord>>,
    #[serde(default)]
    resources: Option<resources::Usage>,
    #[serde(default)]
    backend: Option<SnapshotBackend>,
    #[serde(default)]
    caps: Option<MirroredCaps>,
    #[serde(default)]
    limits_support: bool,
    #[serde(default)]
    recovering: bool,
    #[serde(default)]
    turn_began_ms: Option<i64>,
    #[serde(default)]
    renewal: Renewal,
    #[serde(default)]
    resume_at: Option<u64>,
    #[serde(default)]
    out_until: Option<u64>,
    #[serde(default)]
    retry_due: Option<u64>,
    #[serde(default)]
    stopping: bool,
}

impl Snapshot {
    pub(super) fn capture(s: &Session, items: Option<Transcript>, cx: &App) -> Self {
        Self {
            entry_id: s.entry_id.clone(),
            provider: s.spec.provider.id.into(),
            repo: s.spec.repo.clone(),
            kind: s.spec.kind,
            session_chat: s.spec.session_chat,
            session_repos: s.spec.session_repos.clone(),
            mode: s.spec.mode.clone(),
            model: s.spec.model.clone(),
            effort: s.spec.effort.clone(),
            workset: s.who.workset.clone(),
            repos: s.who.repos_in(&s.workspace, cx).to_vec(),
            worker: s.is_worker(),
            metrics: s.turn_metrics().cloned(),
            queued: s.queued(),
            queue_keys: Some(s.queue.iter().map(|s| s.queue_key).collect()),
            queue_receipts: Some(
                s.queue
                    .iter()
                    .map(super::Submission::receipt_shown)
                    .collect(),
            ),
            prompt_states: s.prompt_states.clone(),
            prompt_rows: s.prompt_rows.clone(),
            tokens: s.tokens,
            failure: s.failure.clone(),
            state: s.state.clone(),
            items,
            id: s.id.clone(),
            config: s.config.clone(),
            usage: s.usage,
            cost: s.cost,
            version: s.version.clone(),
            models: s.models.clone(),
            commands: s.commands.clone(),
            account: s.account.clone(),
            tasks: s.tasks.clone(),
            parts: s.parts.clone(),
            images: s.images,
            limits: s.limits.clone(),
            lacks: s.lacks.clone(),
            history: s.history,
            last_run: s.last_run.clone(),
            resources: s.resources(cx),
            backend: Some(s.backend_name.into()),
            caps: Some(s.caps()),
            limits_support: s.supports_limits(),
            recovering: s.recovering(),
            turn_began_ms: s.turn_began_ms(),
            renewal: s.renewal.clone(),
            resume_at: s.resume_at,
            out_until: s.out_until,
            retry_due: s.retry_at.map(|retry| retry.due),
            stopping: s.stopping(),
        }
    }

    /// Its new rows, when nothing else of it moved since `before`.
    pub(crate) fn rows_alone(&self, before: &Self) -> Option<Transcript> {
        let mut same = before.clone();
        same.items = self.items.clone();
        (same == *self).then_some(same.items)?
    }

    pub(crate) fn project(
        self,
        scope: &ScopeId,
        existing: Option<&Entity<Session>>,
        cx: &mut App,
    ) -> Result<Entity<Session>> {
        let session = existing
            .filter(|s| s.read(cx).entry_id == self.entry_id)
            .cloned()
            .unwrap_or_else(|| {
                cx.new(|_| {
                    let provider = crate::chat::provider(&self.provider);
                    let spec = Spec::new(provider, &self.repo, self.kind);
                    let backend = self
                        .backend
                        .map(backend::Name::from)
                        .unwrap_or_else(|| adapters::Config::default().backend(provider));
                    let mut s =
                        Session::new(spec, None, Identity::owner(), None, scope.clone(), backend);
                    s.entry_id.clone_from(&self.entry_id);
                    s
                })
            });
        session.update(cx, |s, cx| {
            self.apply(s)?;
            cx.notify();
            Ok::<_, Error>(())
        })?;
        Ok(session)
    }

    fn apply(self, s: &mut Session) -> Result<()> {
        if let Some(items) = self.items {
            let change = items.apply(&mut s.items, &mut s.mirrored_revision)?;
            s.note_change(change);
        }
        let provider = crate::chat::provider(&self.provider);
        s.spec.provider = provider;
        let backend = self
            .backend
            .map(backend::Name::from)
            .unwrap_or_else(|| adapters::Config::default().backend(provider));
        s.set_backend(backend);
        s.mirrored_caps = self.caps.unwrap_or_else(|| {
            let caps = s.backend.caps_for(provider);
            MirroredCaps {
                limits: self.limits_support,
                stop_task: caps.stop_task,
                steer: caps.steer,
            }
        });
        s.spec.repo = self.repo;
        s.spec.kind = self.kind;
        s.spec.session_chat = self.session_chat;
        s.spec.session_repos = self.session_repos;
        s.spec.mode = self.mode;
        s.spec.model = self.model;
        s.spec.effort = self.effort;
        s.who.workset = self.workset;
        s.who.repos = Some(self.repos);
        s.mirrored_worker = self.worker;
        s.mirrored_metrics = self.metrics;
        if s.mirrored_queue != self.queued {
            s.mirrored_queue = self.queued;
            s.structure_rev += 1;
        }
        let receipts = self.queue_receipts.unwrap_or_default().into_iter();
        let receipts = receipts.map(Some).chain(std::iter::repeat(None));
        s.mirrored_keys = (self.queue_keys).map(|keys| keys.into_iter().zip(receipts).collect());
        s.prompt_states = self.prompt_states;
        s.prompt_rows = self.prompt_rows;
        s.tokens = self.tokens;
        s.failure = self.failure;
        s.state = self.state;
        s.id = self.id;
        s.config = self.config;
        s.usage = self.usage;
        s.cost = self.cost;
        s.version = self.version;
        s.models = self.models;
        s.commands = self.commands;
        s.account = self.account;
        s.tasks = self.tasks;
        s.parts = self.parts;
        s.images = self.images;
        s.limits = self.limits;
        s.lacks = self.lacks;
        s.history = self.history;
        s.last_run = self.last_run;
        s.mirrored_resources = self.resources;
        s.mirrored_recovering = self.recovering;
        s.mirrored_turn_began_ms = self.turn_began_ms;
        s.renewal = self.renewal;
        s.resume_at = self.resume_at;
        s.out_until = self.out_until;
        s.retry_at = self.retry_due.map(|due| Retry { due, wake: false });
        s.cancelled = self.stopping;
        s.who.session.clone_from(&s.id);
        Ok(())
    }
}
