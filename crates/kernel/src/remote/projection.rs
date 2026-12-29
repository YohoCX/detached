use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use detached_core::error::Result;
use detached_core::sessions::Workset;
use detached_core::types::{RepoInfo, RepoStatus};
use gpui::App;
use serde::{Deserialize, Serialize};

use crate::activity::{Activity, Op};
use crate::agents;
use crate::calls::{Scope, ScopeId};
use crate::chat;
use crate::council::fixes;
use crate::council::live as council;
use crate::inbox;
use crate::invalidate::WatchSet;
use crate::proc::{self, RunView};
use crate::pty::{self, Shell};
use crate::resource::{self, Input, On};
use crate::session::{ChatDeltas, HistoryRevision, Transcripts};
use crate::settings::Settings;
use crate::usage::Recorded;
use crate::waiting;
use crate::workset::acceptance;
use crate::workspace::Workspace;

use super::devices::{self, Access, Devices};
use super::{Ticket, protocol};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Listing {
    pub(crate) repos: Vec<RepoInfo>,
    pub(crate) aliases: HashMap<String, String>,
    pub(crate) sessions: Vec<Workset>,
}

type Status = std::result::Result<RepoStatus, String>;
pub(crate) type Statuses = HashMap<String, Status>;
type SettingsView = (u64, Arc<detached_core::settings::Settings>);

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Snapshot {
    pub(super) listing: Arc<Listing>,
    pub(super) statuses: Arc<Statuses>,
    pub(super) settings: SettingsView,
    pub(super) chats: BTreeMap<String, chat::Snapshot>,
    pub(super) transcripts: ChatDeltas,
    #[serde(flatten)]
    pub(super) rest: Arc<Rest>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Rest {
    pub(super) agents: agents::Projection,
    pub(super) ops: Vec<Op>,
    pub(super) processes: Vec<RunView>,
    pub(super) devices: Option<Devices>,
    pub(super) councils: council::Projection,
    pub(super) waiting: waiting::Snapshot,
    pub(super) acceptance: acceptance::Snapshot,
    pub(super) fixes: fixes::Snapshot,
    pub(super) messages: inbox::View,
    pub(super) history: u64,
    #[serde(default)]
    pub(super) recorded: u64,
    /// None from a machine that does not tell of its shells.
    #[serde(default)]
    pub(super) shells: Option<Vec<Shell>>,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Patch {
    pub(super) listing: Option<Arc<Listing>>,
    pub(super) statuses: BTreeMap<String, Option<Status>>,
    pub(super) settings: Option<SettingsView>,
    pub(super) agents: Option<agents::Projection>,
    pub(super) ops: Option<Vec<Op>>,
    pub(super) processes: Option<Vec<RunView>>,
    pub(super) devices: Option<Devices>,
    pub(super) chats: BTreeMap<String, Option<chat::Snapshot>>,
    pub(super) transcripts: ChatDeltas,
    pub(super) councils: council::Patch,
    pub(super) waiting: Option<waiting::Snapshot>,
    pub(super) acceptance: Option<acceptance::Snapshot>,
    pub(super) fixes: Option<fixes::Snapshot>,
    /// All of the messages, for a client that takes no `mail`.
    pub(super) messages: Option<inbox::View>,
    #[serde(default, skip_serializing_if = "inbox::Patch::is_empty")]
    pub(super) mail: inbox::Patch,
    pub(super) history_changed: bool,
    /// Turn records were written.
    #[serde(default)]
    pub(super) recorded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) shells: Option<Vec<Shell>>,
}

impl Patch {
    pub(super) fn is_empty(&self) -> bool {
        self.listing.is_none()
            && self.statuses.is_empty()
            && self.settings.is_none()
            && self.agents.is_none()
            && self.ops.is_none()
            && self.processes.is_none()
            && self.devices.is_none()
            && self.chats.is_empty()
            && self.transcripts.is_empty()
            && self.councils.is_empty()
            && self.waiting.is_none()
            && self.acceptance.is_none()
            && self.fixes.is_none()
            && self.messages.is_none()
            && self.mail.is_empty()
            && !self.history_changed
            && !self.recorded
            && self.shells.is_none()
    }
}

/// What `after` has that `before` had not, and None for what is gone.
pub(crate) fn changes<'a, V: Clone + PartialEq + 'a>(
    before: impl IntoIterator<Item = (&'a String, &'a V)>,
    after: impl IntoIterator<Item = (&'a String, &'a V)>,
) -> BTreeMap<String, Option<V>> {
    let mut before: HashMap<_, _> = before.into_iter().collect();
    let mut changes: BTreeMap<_, _> = after
        .into_iter()
        .filter(|(id, value)| before.remove(id) != Some(*value))
        .map(|(id, value)| (id.clone(), Some(value.clone())))
        .collect();
    changes.extend(before.into_keys().map(|id| (id.clone(), None)));
    changes
}

impl Snapshot {
    /// `last` still has the listing and statuses unless `moved`, and non-chat parts unless `other`.
    pub(super) fn capture(
        scope: &ScopeId,
        transcripts: &mut Transcripts,
        last: Option<&Self>,
        moved: bool,
        other: bool,
        cx: &App,
    ) -> Option<Self> {
        let (listing, statuses) = match last {
            Some(last) if !moved => (last.listing.clone(), last.statuses.clone()),
            _ => {
                let (listing, statuses) = Workspace::get(cx).projection(scope, cx)?;
                (listing.into(), statuses.into())
            }
        };
        let settings = Settings::global(cx).read(cx);
        let revision = settings.revision()?;
        let settings = match last {
            Some(last) if last.settings.0 == revision => last.settings.clone(),
            _ => (revision, Arc::new((**settings).clone())),
        };
        let chats = chat::capture(scope, transcripts, cx);
        let chat_deltas = std::mem::take(&mut transcripts.chats);
        let full = other || last.is_none();
        let rest = match last {
            Some(last) if !full => last.rest.clone(),
            _ => Arc::new(Rest {
                agents: agents::Projection::capture(cx),
                ops: Activity::global(cx)
                    .read(cx)
                    .ops_in(scope)
                    .cloned()
                    .collect(),
                processes: proc::capture(scope, cx),
                devices: devices::snapshot(cx),
                councils: council::Projection::capture(scope, cx),
                waiting: waiting::capture(scope, transcripts, cx),
                acceptance: acceptance::capture(scope, cx),
                fixes: fixes::capture(scope, transcripts, cx),
                messages: inbox::capture(scope, transcripts, cx),
                history: cx.try_global::<HistoryRevision>().map_or(0, |h| h.0),
                recorded: cx.try_global::<Recorded>().map_or(0, |r| r.0),
                shells: Some(pty::capture(scope, cx)),
            }),
        };
        // Only prune baselines when every subsystem's transcripts were visited.
        if full {
            transcripts.retain_seen();
        }
        Some(Self {
            listing,
            statuses,
            settings,
            chats,
            transcripts: chat_deltas,
            rest,
        })
    }

    /// `mail`: the client takes the messages in parts.
    pub(super) fn patch(&self, before: &Self, mail: bool) -> Patch {
        let statuses = match Arc::ptr_eq(&self.statuses, &before.statuses) {
            true => BTreeMap::new(),
            false => changes(&*before.statuses, &*self.statuses),
        };
        let listed = Arc::ptr_eq(&self.listing, &before.listing) || self.listing == before.listing;
        let mut patch = Patch {
            transcripts: self.transcripts.clone(),
            chats: changes(&before.chats, &self.chats),
            listing: (!listed).then(|| self.listing.clone()),
            statuses,
            settings: (before.settings.0 != self.settings.0).then(|| self.settings.clone()),
            ..Patch::default()
        };
        if !Arc::ptr_eq(&self.rest, &before.rest) {
            let (r, br) = (&*self.rest, &*before.rest);
            patch.councils = r.councils.patch(&br.councils);
            patch.acceptance = (br.acceptance != r.acceptance).then(|| r.acceptance.clone());
            patch.fixes = (br.fixes != r.fixes).then(|| r.fixes.clone());
            patch.messages = (!mail && br.messages != r.messages).then(|| r.messages.clone());
            patch.mail = match mail {
                true => r.messages.patch(&br.messages),
                false => inbox::Patch::default(),
            };
            patch.waiting = (br.waiting != r.waiting).then(|| r.waiting.clone());
            patch.history_changed = br.history != r.history;
            patch.recorded = br.recorded != r.recorded;
            patch.shells = (br.shells != r.shells).then(|| r.shells.clone()).flatten();
            patch.agents = (br.agents != r.agents).then(|| r.agents.clone());
            patch.ops = (br.ops != r.ops).then(|| r.ops.clone());
            patch.processes = (br.processes != r.processes).then(|| r.processes.clone());
            patch.devices = r
                .devices
                .as_ref()
                .filter(|_| br.devices != r.devices)
                .cloned();
        }
        patch
    }

    fn into_patch(self) -> Patch {
        let rest = Arc::unwrap_or_clone(self.rest);
        Patch {
            listing: Some(self.listing),
            statuses: Arc::unwrap_or_clone(self.statuses)
                .into_iter()
                .map(|(path, status)| (path, Some(status)))
                .collect(),
            settings: Some(self.settings),
            agents: Some(rest.agents),
            ops: Some(rest.ops),
            processes: Some(rest.processes),
            devices: rest.devices,
            waiting: Some(rest.waiting),
            acceptance: Some(rest.acceptance),
            fixes: Some(rest.fixes),
            messages: Some(rest.messages),
            mail: inbox::Patch::default(),
            councils: rest.councils.full(),
            history_changed: false,
            recorded: false,
            shells: rest.shells,
            transcripts: self.transcripts,
            chats: self
                .chats
                .into_iter()
                .map(|(id, chat)| (id, Some(chat)))
                .collect(),
        }
    }
}

pub(super) fn apply(
    scope: &Scope,
    ticket: &Ticket,
    body: Body,
    opening: bool,
    cx: &mut App,
) -> Result<Option<Devices>> {
    let id = scope.id();
    let (mut patch, fresh) = match body {
        Body::Snapshot(snapshot) => (snapshot.into_patch(), true),
        Body::Update(patch) => (*patch, false),
        Body::Pulse | Body::Refused(_) => return Ok(None),
    };
    if let Some((revision, value)) = patch.settings {
        let value = Arc::unwrap_or_clone(value);
        Settings::project_remote(cx, &id.machine, &ticket.boot, revision, value, opening);
    }
    if let Some(agents) = patch.agents {
        agents.apply(id, cx);
    }
    if patch.listing.is_some() || !patch.statuses.is_empty() {
        Workspace::global(cx).update(cx, |workspace, cx| {
            if fresh && let Some((_, old)) = workspace.view(cx).projection(id, cx) {
                for path in old.into_keys() {
                    patch.statuses.entry(path).or_insert(None);
                }
            }
            if let Some(listing) = patch.listing.map(Arc::unwrap_or_clone) {
                workspace.project(
                    scope.clone(),
                    listing.repos,
                    listing.aliases,
                    listing.sessions,
                    cx,
                );
            }
            let mut statuses = HashMap::new();
            for (path, value) in patch.statuses {
                let status = statuses
                    .entry(workspace.view(cx).path_key_in(id, &path).to_owned())
                    .or_insert(None);
                if value.is_some() {
                    *status = value;
                }
            }
            for (path, status) in statuses {
                if workspace.view(cx).repo_in(id, &path).is_some() {
                    workspace.project_status_value(id, &path, status, cx);
                }
            }
        });
    }
    chat::project(id, patch.chats, fresh, cx)?;
    chat::project_items(id, patch.transcripts, cx)?;
    if let Some(messages) = patch.messages {
        inbox::project(id, messages, cx)?;
    }
    inbox::apply(id, patch.mail, cx)?;
    if let Some(acceptance) = patch.acceptance {
        acceptance::project(id, acceptance, cx);
    }
    if let Some(fixes) = patch.fixes {
        fixes::project(id, fixes, cx)?;
    }
    if let Some(waiting) = patch.waiting {
        waiting::project(id, waiting, cx)?;
    }
    if patch.history_changed {
        resource::input(cx, Input::Scoped(id, &BTreeSet::from([On::ChatHistory])));
    }
    if patch.recorded {
        resource::input(cx, Input::Scoped(id, &BTreeSet::from([On::Turns])));
        // Counted here, the turn would go back to the machine it came from.
        cx.default_global::<Recorded>();
    }
    if !patch.councils.apply(id, fresh, cx) {
        return Err(protocol());
    }
    if let Some(ops) = patch.ops {
        Activity::global(cx).update(cx, |activity, cx| {
            activity.project_ops(id.clone(), ticket.boot.clone(), ops, cx);
        });
    }
    if let Some(processes) = patch.processes {
        proc::project(id, processes, cx);
    }
    if let Some(shells) = patch.shells {
        pty::project(id, ticket.boot.clone(), shells, cx);
    }
    Ok(patch.devices)
}

#[derive(Serialize, Deserialize)]
pub(super) struct Frame {
    pub(super) ticket: Ticket,
    pub(super) seq: u64,
    pub(super) body: Body,
    #[serde(
        default,
        skip_serializing_if = "BTreeSet::is_empty",
        deserialize_with = "read_invalidations"
    )]
    pub(super) invalidations: BTreeSet<On>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) device_changes: Vec<devices::Change>,
}

/// Skips invalidations added by a newer host on the same protocol.
fn read_invalidations<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<BTreeSet<On>, D::Error> {
    let raw = Vec::<serde_json::Value>::deserialize(deserializer)?;
    Ok(raw
        .into_iter()
        .filter_map(|value| serde_json::from_value(value).ok())
        .collect())
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum Control {
    Ack(u64),
    Watch { watches: WatchSet },
}

#[derive(Serialize, Deserialize)]
pub(super) enum Body {
    Snapshot(Box<Snapshot>),
    Update(Box<Patch>),
    Pulse,
    Refused(Access),
}
