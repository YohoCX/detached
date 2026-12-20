use std::collections::{BTreeMap, BTreeSet, HashMap};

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
use crate::resource::{self, Input, On};
use crate::session::{ChatDeltas, HistoryRevision, Transcripts};
use crate::settings::Settings;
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
type SettingsView = (u64, detached_core::settings::Settings);

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Snapshot {
    pub(super) listing: Listing,
    pub(super) statuses: Statuses,
    pub(super) settings: SettingsView,
    pub(super) agents: agents::Projection,
    pub(super) ops: Vec<Op>,
    pub(super) processes: Vec<RunView>,
    pub(super) devices: Option<Devices>,
    pub(super) chats: BTreeMap<String, chat::Snapshot>,
    pub(super) transcripts: ChatDeltas,
    pub(super) councils: council::Projection,
    pub(super) waiting: waiting::Snapshot,
    pub(super) acceptance: acceptance::Snapshot,
    pub(super) fixes: fixes::Snapshot,
    pub(super) messages: inbox::View,
    pub(super) history: u64,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Patch {
    pub(super) listing: Option<Listing>,
    pub(super) statuses: HashMap<String, Option<Status>>,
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
    pub(super) messages: Option<inbox::View>,
    pub(super) history_changed: bool,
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
            && !self.history_changed
    }
}

impl Snapshot {
    pub(super) fn capture(
        scope: &ScopeId,
        transcripts: &mut Transcripts,
        cx: &App,
    ) -> Option<Self> {
        let (listing, statuses) = Workspace::get(cx).projection(scope, cx)?;
        let settings = Settings::global(cx).read(cx);
        let snapshot = Self {
            listing,
            statuses,
            settings: (settings.revision()?, (**settings).clone()),
            agents: agents::Projection::capture(cx),
            ops: Activity::global(cx)
                .read(cx)
                .ops_in(scope)
                .cloned()
                .collect(),
            processes: proc::capture(scope, cx),
            devices: devices::snapshot(cx),
            chats: chat::capture(scope, transcripts, cx),
            transcripts: std::mem::take(&mut transcripts.chats),
            councils: council::Projection::capture(scope, cx),
            waiting: waiting::capture(scope, transcripts, cx),
            acceptance: acceptance::capture(scope, cx),
            fixes: fixes::capture(scope, transcripts, cx),
            messages: inbox::capture(scope, transcripts, cx),
            history: cx.try_global::<HistoryRevision>().map_or(0, |h| h.0),
        };
        transcripts.retain_seen();
        Some(snapshot)
    }

    pub(super) fn patch(&self, before: &Self) -> Patch {
        let mut statuses: HashMap<_, _> = self
            .statuses
            .iter()
            .filter(|(path, status)| before.statuses.get(*path) != Some(*status))
            .map(|(path, status)| (path.clone(), Some(status.clone())))
            .collect();
        statuses.extend(
            before
                .statuses
                .keys()
                .filter(|path| !self.statuses.contains_key(*path))
                .map(|path| (path.clone(), None)),
        );
        let mut chats: BTreeMap<_, _> = self
            .chats
            .iter()
            .filter(|(id, chat)| before.chats.get(*id) != Some(*chat))
            .map(|(id, chat)| (id.clone(), Some(chat.clone())))
            .collect();
        chats.extend(
            before
                .chats
                .keys()
                .filter(|id| !self.chats.contains_key(*id))
                .map(|id| (id.clone(), None)),
        );
        Patch {
            transcripts: self.transcripts.clone(),
            chats,
            councils: self.councils.patch(&before.councils),
            acceptance: (before.acceptance != self.acceptance).then(|| self.acceptance.clone()),
            fixes: (before.fixes != self.fixes).then(|| self.fixes.clone()),
            messages: (before.messages != self.messages).then(|| self.messages.clone()),
            waiting: (before.waiting != self.waiting).then(|| self.waiting.clone()),
            history_changed: before.history != self.history,
            listing: (before.listing != self.listing).then(|| self.listing.clone()),
            statuses,
            settings: (before.settings.0 != self.settings.0).then(|| self.settings.clone()),
            agents: (before.agents != self.agents).then(|| self.agents.clone()),
            ops: (before.ops != self.ops).then(|| self.ops.clone()),
            processes: (before.processes != self.processes).then(|| self.processes.clone()),
            devices: self
                .devices
                .as_ref()
                .filter(|_| before.devices != self.devices)
                .cloned(),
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
        Body::Snapshot(snapshot) => (
            Patch {
                listing: Some(snapshot.listing),
                statuses: snapshot
                    .statuses
                    .into_iter()
                    .map(|(path, status)| (path, Some(status)))
                    .collect(),
                settings: Some(snapshot.settings),
                agents: Some(snapshot.agents),
                ops: Some(snapshot.ops),
                processes: Some(snapshot.processes),
                devices: snapshot.devices,
                waiting: Some(snapshot.waiting),
                acceptance: Some(snapshot.acceptance),
                fixes: Some(snapshot.fixes),
                messages: Some(snapshot.messages),
                councils: snapshot.councils.full(),
                history_changed: false,
                transcripts: snapshot.transcripts,
                chats: snapshot
                    .chats
                    .into_iter()
                    .map(|(id, chat)| (id, Some(chat)))
                    .collect(),
            },
            true,
        ),
        Body::Update(patch) => (patch, false),
        Body::Pulse | Body::Refused(_) => return Ok(None),
    };
    if let Some((revision, value)) = patch.settings {
        Settings::project_remote(cx, &id.machine, &ticket.boot, revision, value, opening);
    }
    if let Some(agents) = patch.agents {
        agents.apply(id, cx);
    }
    if patch.listing.is_some() || !patch.statuses.is_empty() {
        Workspace::global(cx).update(cx, |workspace, cx| {
            if fresh && let Some((_, old)) = workspace.projection(id, cx) {
                for path in old.into_keys() {
                    patch.statuses.entry(path).or_insert(None);
                }
            }
            if let Some(listing) = patch.listing {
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
                    .entry(workspace.path_key_in(id, &path).to_owned())
                    .or_insert(None);
                if value.is_some() {
                    *status = value;
                }
            }
            for (path, status) in statuses {
                if workspace.repo_in(id, &path).is_some() {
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
    Ok(patch.devices)
}

#[derive(Serialize, Deserialize)]
pub(super) struct Frame {
    pub(super) ticket: Ticket,
    pub(super) seq: u64,
    pub(super) body: Body,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(super) invalidations: BTreeSet<On>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) device_changes: Vec<devices::Change>,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum Control {
    Ack(u64),
    Watch { watches: WatchSet },
}

#[derive(Serialize, Deserialize)]
pub(super) enum Body {
    Snapshot(Snapshot),
    Update(Patch),
    Pulse,
    Refused(Access),
}
