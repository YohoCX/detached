//! Messages between agent sessions: each session's inbox, the owner's groups, wake and its cap, a
//! group's Stop, and `watch`. A message is data the receiver reads with `detached_read`; the wake
//! prompt carries none of it.

mod council;
mod mirror;
mod moved;
mod prune;
mod stop;
mod store;
mod watch;

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use detached_core::backend;
use detached_core::error::{Error, Result};
use detached_core::host::SendAct;
use detached_core::inbox::{Dispatch, ObservedActivity, Saved, WorkerOutcome, WorkerReport};
pub use detached_core::inbox::{Group, Inbox, Message};
use gpui::{App, AsyncApp, Entity, Task};
use serde::{Deserialize, Serialize};

use crate::calls::ScopeId;
use crate::resource::Interest;
use crate::session::{self, Session, State};
use crate::workspace::Workspace;

pub(crate) use council::{council, council_msg, deliver_council, track_council, untrack_council};
pub(crate) use mirror::{Patch, apply, project};
pub(crate) use moved::{awaited, rename};
use stop::FINISH_WORK;
pub(crate) use stop::stop_for_finish;
pub use stop::{stop, stops_with};
use store::{Arrival, GlobalMessages, save_in_background, write, write_checked, write_debounced};
pub(crate) use store::{init, ready, written};
use watch::WATCH;
pub(crate) use watch::watch_in;
pub use watch::{Watch, watch};

/// The wake prompt.
pub const WAKE: &str = "You have new messages";
/// Ordinary woken turns a group runs without a user turn between.
pub const CAP: u32 = 5;
/// The sender of what `watch` puts in an inbox.
pub const DETACHED: &str = "detached";

pub const HELD: &str = "New messages wait: this group's woken turns are held after 5 without a \
    message from you, or after a Stop. Your next message lets them go on.";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Wake {
    Retry,
    Message,
    Plugin,
    Watch,
    Report,
}

#[derive(Default)]
struct Budget {
    turns: u32,
    stopped: bool,
}

#[derive(Default)]
pub struct Messages {
    local: View,
    mirrors: HashMap<ScopeId, View>,
    mirrored_workers: HashMap<ScopeId, BTreeMap<String, Entity<Session>>>,
    loaded: bool,
    woken: HashMap<String, Budget>,
    next: u64,
    watches: HashMap<u64, Box<dyn Any>>,
    prune: Option<Interest<()>>,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct View {
    pub saved: Saved,
    /// 0.11.2 does not read a view without it.
    #[serde(default, skip_deserializing)]
    plans: [(); 0],
    watches: Vec<Watch>,
    workers: BTreeSet<String>,
    #[serde(default)]
    working: BTreeMap<String, session::Snapshot>,
}

#[derive(Clone, Serialize, Deserialize)]
pub enum MessageAction {
    Join(Option<String>),
    Wake(bool),
}

fn problem(cx: &mut App, why: &str) {
    crate::activity::say(why, true, cx);
}

impl Messages {
    pub fn global(cx: &App) -> Entity<Messages> {
        cx.global::<GlobalMessages>().entity.clone()
    }

    pub fn get(cx: &App) -> &View {
        &cx.global::<GlobalMessages>().entity.read(cx).local
    }

    pub fn in_scope<'a>(scope: &ScopeId, cx: &'a App) -> Option<&'a View> {
        let messages = cx.global::<GlobalMessages>().entity.read(cx);
        if scope.is_local() {
            Some(&messages.local)
        } else {
            messages.mirrors.get(scope)
        }
    }

    fn circle(&self, id: &str) -> String {
        self.local.group(id).map_or(id.into(), |g| g.name.clone())
    }
}

impl View {
    /// Session `id`'s group.
    pub fn group(&self, id: &str) -> Option<&Group> {
        group(&self.saved, id)
    }

    pub fn inbox(&self, id: &str) -> &[Message] {
        self.saved.inboxes.get(id).map_or(&[], |i| &i.messages)
    }

    pub fn watches(&self) -> impl Iterator<Item = &Watch> {
        self.watches.iter()
    }

    pub(crate) fn has_worker(&self, id: &str, scope: &ScopeId, cx: &App) -> bool {
        let group = self.group(id);
        let includes = |worker: &str| {
            worker == id || group.is_some_and(|g| g.members.iter().any(|m| m == worker))
        };
        if scope.is_local() {
            active_workers(cx).any(|worker| includes(&worker))
        } else {
            self.workers.iter().any(|worker| includes(worker))
        }
    }
}

fn active_workers(cx: &App) -> impl Iterator<Item = String> {
    session::all(cx).filter_map(move |s| {
        let s = s.read(cx);
        (s.is_worker() && s.busy()).then(|| s.id.clone()).flatten()
    })
}

pub fn workers<'a>(scope: &ScopeId, cx: &'a App) -> impl Iterator<Item = Entity<Session>> + 'a {
    let (local, remote) = if scope.is_local() {
        (Some(session::all(cx)), None)
    } else {
        (
            None,
            Messages::global(cx).read(cx).mirrored_workers.get(scope),
        )
    };
    local
        .into_iter()
        .flatten()
        .filter(|s| s.read(cx).is_worker())
        .chain(
            remote
                .into_iter()
                .flat_map(|workers| workers.values().cloned()),
        )
}

pub(crate) fn changed(cx: &mut App) {
    Messages::global(cx).update(cx, |_, cx| cx.notify());
}

pub(crate) fn capture(scope: &ScopeId, transcripts: &mut session::Transcripts, cx: &App) -> View {
    let local = Messages::get(cx);
    let mut ids: HashSet<_> = crate::chat::all(scope, cx)
        .flat_map(|chat| &chat.read(cx).sessions)
        .filter_map(|s| s.read(cx).id.clone())
        .collect();
    let worksets = Workspace::get(cx).sessions_in(scope);
    for workset in std::iter::once(detached_core::sessions::MAIN)
        .chain(worksets.iter().map(|set| set.id.as_str()))
    {
        ids.extend(
            crate::chat::placed(&scope.workspace, workset, cx)
                .into_iter()
                .map(|(id, ..)| id)
                .filter(|id| {
                    local
                        .saved
                        .inboxes
                        .get(*id)
                        .is_some_and(|i| i.messages.iter().any(|m| m.report))
                })
                .map(str::to_owned),
        );
    }
    for group in &local.saved.groups {
        if group.members.iter().any(|id| ids.contains(id)) {
            ids.extend(group.members.iter().cloned());
        }
    }
    View {
        plans: [],
        saved: Saved {
            dispatches: HashMap::new(),
            councils: HashMap::new(),
            watches: HashMap::new(),
            groups: local.saved.groups.clone(),
            inboxes: local
                .saved
                .inboxes
                .iter()
                .filter(|(id, _)| ids.contains(*id))
                .map(|(id, inbox)| (id.clone(), inbox.clone()))
                .collect(),
            wake: local.saved.wake.intersection(&ids).cloned().collect(),
        },
        watches: local
            .watches()
            .filter(|w| {
                ids.contains(&w.watcher) || Workspace::get(cx).repo_in(scope, &w.repo).is_some()
            })
            .cloned()
            .collect(),
        workers: active_workers(cx).filter(|id| ids.contains(id)).collect(),
        working: session::all(cx)
            .filter_map(|s| {
                let s = s.read(cx);
                (s.workspace() == scope
                    && s.is_worker()
                    && (!matches!(
                        s.state,
                        State::Ended(session::End::Closed | session::End::Hibernated)
                    ) || s.busy()
                        || s.is_waiting()))
                .then(|| (s.entry_id().into(), transcripts.capture("worker", s, cx)))
            })
            .collect(),
    }
}

fn fresh_name(saved: &Saved) -> String {
    let taken = |n: &usize| saved.groups.iter().any(|g| g.name == format!("Group {n}"));
    format!("Group {}", (1..).find(|n| !taken(n)).unwrap_or(1))
}

fn group<'a>(saved: &'a Saved, id: &str) -> Option<&'a Group> {
    saved
        .groups
        .iter()
        .find(|g| g.members.iter().any(|m| m == id))
}

fn leave(saved: &mut Saved, id: &str) {
    for g in &mut saved.groups {
        g.members.retain(|m| m != id);
    }
    saved.groups.retain(|g| !g.members.is_empty());
}

/// Moves session `id` into group `name`, made if new, or out of its group with None; a group left
/// empty goes.
pub fn join(cx: &mut App, id: &str, name: Option<String>) {
    let done = action(cx, id, MessageAction::Join(name));
    save_in_background(cx, done);
}

/// Groups `worker` with `conductor`; `wake` also turns the conductor's wake on.
pub(super) fn join_worker(
    cx: &App,
    conductor: String,
    worker: String,
    wake: bool,
) -> Task<Result<()>> {
    let session_group = prune::workset_group(cx, &conductor);
    write(
        cx,
        move |saved| {
            prune::group_worker(saved, conductor, worker, wake, session_group);
            Ok(true)
        },
        None,
    )
}

pub(crate) fn dispatch(cx: &App, worker: String, dispatch: Dispatch) -> Task<Result<()>> {
    let session_group = prune::workset_group(cx, &dispatch.conductor);
    write(
        cx,
        move |saved| {
            if saved.dispatches.contains_key(&worker)
                || saved
                    .inboxes
                    .get(&dispatch.conductor)
                    .is_some_and(|i| i.messages.iter().any(|m| m.report && m.from == worker))
            {
                return Err(Error::Other(
                    "The provider reused an earlier worker conversation.".into(),
                ));
            }
            prune::group_worker(
                saved,
                dispatch.conductor.clone(),
                worker.clone(),
                true,
                session_group,
            );
            saved.dispatches.insert(worker, dispatch);
            Ok(true)
        },
        None,
    )
}

pub(crate) fn dispatch_info(cx: &App, worker: &str) -> Option<Dispatch> {
    Messages::get(cx).saved.dispatches.get(worker).cloned()
}

pub(crate) fn record_activity(cx: &App, worker: String, title: String) -> Task<Result<()>> {
    let at = detached_core::os::now();
    write_debounced(cx, move |saved| {
        let Some(dispatch) = saved.dispatches.get_mut(&worker) else {
            return Ok(false);
        };
        if dispatch
            .activity
            .as_ref()
            .is_some_and(|activity| activity.title == title)
        {
            return Ok(false);
        }
        dispatch.activity = Some(ObservedActivity { title, at });
        Ok(true)
    })
}

pub(crate) fn action(cx: &App, id: &str, action: MessageAction) -> Task<Result<()>> {
    let id = id.to_string();
    write(
        cx,
        move |saved| {
            let name = match action {
                MessageAction::Join(name) => name,
                MessageAction::Wake(true) => return Ok(saved.wake.insert(id)),
                MessageAction::Wake(false) => return Ok(saved.wake.remove(&id)),
            };
            if group(saved, &id).map(|g| &g.name) == name.as_ref() {
                return Ok(false);
            }
            leave(saved, &id);
            if let Some(name) = name {
                match saved.groups.iter_mut().find(|g| g.name == name) {
                    Some(g) => g.members.push(id),
                    None => saved.groups.push(Group {
                        name,
                        members: vec![id],
                    }),
                }
            }
            Ok(true)
        },
        None,
    )
}

pub fn set_wake(cx: &mut App, id: &str, on: bool) {
    let done = action(cx, id, MessageAction::Wake(on));
    save_in_background(cx, done);
}

/// `from`'s message to a session of its group.
pub fn send(cx: &App, from: &str, m: &SendAct) -> Task<Result<String>> {
    send_checked(cx, from, m, None)
}

fn send_checked(
    cx: &App,
    from: &str,
    m: &SendAct,
    generation: Option<Generation>,
) -> Task<Result<String>> {
    let to = m.to.clone();
    let done = deliver_checked(
        cx,
        to.clone(),
        Wake::Message,
        Message {
            id: backend::random(),
            from: from.into(),
            text: m.text.clone(),
            reply_to: m.reply_to.clone(),
            read: false,
            read_bytes: 0,
            report: false,
            worker: None,
        },
        generation,
    );
    cx.spawn(async move |_| {
        done.await?;
        Ok(format!("Sent to {to}."))
    })
}

struct Generation {
    conversation: String,
    runtime: String,
}

impl Generation {
    fn matches(&self, cx: &App) -> bool {
        let current = shell_generation(cx, &self.conversation);
        current.as_deref() == Some(self.runtime.as_str())
    }
}

fn shell_generation(cx: &App, id: &str) -> Option<String> {
    session::all(cx).find_map(|s| {
        let s = s.read(cx);
        (s.workspace().is_local()
            && s.id.as_deref() == Some(id)
            && !matches!(s.state, State::Ended(_)))
        .then_some(s.runtime_generation())
        .flatten()
        .map(String::from)
    })
}

#[cfg(unix)]
fn shell_senders(cx: &App, tab: u64) -> Result<Vec<String>> {
    let Some((workspace, cwd)) = crate::pty::Ptys::get(cx).tab_context(tab) else {
        return Err(Error::Other(detached_core::owner::REFUSED.into()));
    };
    let mut ids: Vec<_> = session::all(cx)
        .filter_map(|s| {
            let s = s.read(cx);
            if s.workspace().is_local()
                && s.workspace().workspace == workspace
                && std::path::Path::new(&s.spec.repo) == cwd
                && s.who.can.contains(&"send")
                && s.runtime_generation().is_some()
                && !matches!(s.state, State::Ended(_))
            {
                s.id.clone()
            } else {
                None
            }
        })
        .collect();
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

#[cfg(unix)]
fn shell_sender(cx: &App, tab: u64, from: &str) -> Result<()> {
    if shell_senders(cx, tab)?.iter().any(|id| id == from) {
        return Ok(());
    }
    Err(Error::Other(
        "The sending conversation is not active in this terminal’s checkout".into(),
    ))
}

#[cfg(unix)]
pub fn shell_peers(
    cx: &App,
    tab: u64,
    from: Option<&str>,
) -> Result<Vec<detached_core::owner::PeerGroup>> {
    use detached_core::owner::{Peer, PeerGroup};
    let senders = if let Some(from) = from {
        shell_sender(cx, tab, from)?;
        vec![from.to_string()]
    } else {
        shell_senders(cx, tab)?
    };
    Ok(senders
        .into_iter()
        .map(|from| {
            let peers = group(&Messages::get(cx).saved, &from)
                .into_iter()
                .flat_map(|group| &group.members)
                .filter(|id| **id != from)
                .map(|id| Peer {
                    conversation: id.clone(),
                    generation: shell_generation(cx, id),
                })
                .collect();
            PeerGroup { from, peers }
        })
        .collect())
}

#[cfg(unix)]
pub fn shell_send(
    cx: &App,
    tab: u64,
    request: detached_core::owner::ShellMessage,
) -> Task<Result<String>> {
    if let Err(e) = shell_sender(cx, tab, &request.from) {
        return Task::ready(Err(e));
    }
    if request.text.trim().is_empty() || request.text.len() > 64 * 1024 {
        return Task::ready(Err(Error::Other(
            "A shell message needs 1 to 65536 bytes of text".into(),
        )));
    }
    let generation = request.generation.map(|runtime| Generation {
        conversation: request.to.clone(),
        runtime,
    });
    send_checked(
        cx,
        &request.from,
        &SendAct {
            to: request.to,
            text: request.text,
            reply_to: None,
        },
        generation,
    )
}

/// Keeps a worker's final report in its conductor's inbox before publishing the notice.
pub fn report(cx: &App, from: &str, to: &str, text: String) -> Task<Result<()>> {
    report_as(cx, from, to, format!("report:{from}"), text)
}

pub(crate) async fn save_report(
    cx: &mut AsyncApp,
    worker: &str,
    conductor: &str,
    text: String,
    outcome: WorkerOutcome,
) {
    let mut warned = false;
    loop {
        let saved = cx
            .update(|cx| {
                deliver(
                    cx,
                    conductor.into(),
                    Wake::Report,
                    Message {
                        id: format!("report:{worker}"),
                        from: worker.into(),
                        text: text.clone(),
                        reply_to: None,
                        read: false,
                        read_bytes: 0,
                        report: true,
                        worker: Some(WorkerReport {
                            brief: String::new(),
                            outcome,
                            wake_suppressed: false,
                        }),
                    },
                )
            })
            .await;
        let Err(e) = saved else { return };
        if !warned {
            let why =
                format!("Could not save worker {worker}’s report: {e}. Retrying in one minute.");
            cx.update(|cx| {
                if let Some(s) = live(cx, conductor) {
                    s.update(cx, |s, cx| {
                        s.note(why.clone());
                        cx.notify();
                    });
                }
                problem(cx, &why);
            });
            warned = true;
        }
        cx.background_executor()
            .timer(std::time::Duration::from_secs(60))
            .await;
    }
}

pub(crate) fn report_as(
    cx: &App,
    from: &str,
    to: &str,
    id: String,
    text: String,
) -> Task<Result<()>> {
    deliver(
        cx,
        to.into(),
        Wake::Report,
        Message {
            id,
            from: from.into(),
            text,
            reply_to: None,
            read: false,
            read_bytes: 0,
            report: true,
            worker: None,
        },
    )
}

pub(crate) fn deliver_plugin(
    cx: &App,
    plugin_id: &str,
    to: String,
    text: String,
) -> Task<Result<()>> {
    deliver(
        cx,
        to,
        Wake::Plugin,
        Message {
            id: backend::random(),
            from: format!("plugin:{plugin_id}"),
            text,
            reply_to: None,
            read: false,
            read_bytes: 0,
            report: false,
            worker: None,
        },
    )
}

fn deliver(cx: &App, to: String, why: Wake, message: Message) -> Task<Result<()>> {
    deliver_checked(cx, to, why, message, None)
}

fn deliver_checked(
    cx: &App,
    to: String,
    why: Wake,
    message: Message,
    generation: Option<Generation>,
) -> Task<Result<()>> {
    let arrival = Some(Arrival {
        to: to.clone(),
        id: message.id.clone(),
        why,
    });
    write_checked(
        cx,
        move |saved| {
            let mut message = message;
            let from = &message.from;
            if why == Wake::Message
                && (from == &to || !group(saved, from).is_some_and(|g| g.members.contains(&to)))
            {
                return Err(Error::Other(format!(
                    "{to} is not another session of this one's group: `group` lists those `send` reaches."
                )));
            }
            let mut worker_finished = false;
            if message.report
                && message.id.strip_prefix("report:") == Some(from.as_str())
                && saved
                    .dispatches
                    .get(from)
                    .is_some_and(|d| d.conductor == to)
                && let Some(dispatch) = saved.dispatches.remove(from)
            {
                leave(saved, from);
                worker_finished = true;
                if let Some(worker) = &mut message.worker {
                    worker.brief = dispatch.brief;
                    worker.wake_suppressed = dispatch
                        .stop
                        .is_some_and(|stop| stop.initiator == FINISH_WORK);
                }
            }
            let mut untracked = false;
            if message.report
                && let Some(run) = message
                    .id
                    .strip_prefix("council:")
                    .filter(|r| !r.contains(':'))
                && let Some(active) = saved.councils.get_mut(run)
            {
                let before = active.askers.len();
                active.askers.retain(|a| a != &to);
                untracked = active.askers.len() != before || active.askers.is_empty();
                if active.askers.is_empty() {
                    saved.councils.remove(run);
                }
            }
            if let Some(n) = message.id.strip_prefix(WATCH).and_then(|n| n.parse().ok()) {
                saved.watches.remove(&n);
            }
            let inbox = Arc::make_mut(saved.inboxes.entry(to).or_default());
            if message.report
                && let Some(kept) = inbox.messages.iter().find(|m| m.id == message.id)
            {
                return if kept.text == message.text {
                    Ok(untracked || worker_finished)
                } else {
                    Err(Error::Other("This worker's report is already kept.".into()))
                };
            }
            inbox.messages.push(message);
            inbox.prune_read();
            Ok(true)
        },
        arrival,
        generation,
    )
}

fn wake(cx: &mut App, id: &str, why: Wake) {
    if !Messages::get(cx).saved.wake.contains(id) {
        return;
    }
    if let Some(s) = session::wake_target(cx, id) {
        s.update(cx, |s, cx| s.wake(why, cx));
    }
}

fn report_wake_suppressed(message: &Message) -> bool {
    message.worker.as_ref().is_some_and(|w| w.wake_suppressed)
}

fn has_report(saved: &Saved, id: &str) -> bool {
    saved.inboxes.get(id).is_some_and(|i| {
        i.messages
            .iter()
            .any(|m| (m.report || m.id.starts_with(WATCH)) && !m.read && !report_wake_suppressed(m))
    })
}

pub(crate) fn pending_report(cx: &App, id: &str) -> bool {
    let saved = &Messages::get(cx).saved;
    saved.wake.contains(id) && has_report(saved, id)
}

/// Whether `id` has a message it has not read.
pub(crate) fn unread(cx: &App, id: &str) -> bool {
    let inboxes = &Messages::get(cx).saved.inboxes;
    inboxes
        .get(id)
        .is_some_and(|i| i.messages.iter().any(|m| !m.read))
}

/// The open session with conversation `id`.
fn live(cx: &App, id: &str) -> Option<Entity<Session>> {
    session::wake_target(cx, id).filter(|s| !matches!(s.read(cx).state, State::Ended(_)))
}

/// An explicit Stop holds all wakes. The count holds ordinary wakes only.
pub(crate) fn spend(cx: &mut App, id: &str, why: Wake, mode: backend::Mode) -> bool {
    let capped = counts(why, mode);
    Messages::global(cx).update(cx, |m, _| {
        let key = m.circle(id);
        let budget = m.woken.entry(key).or_default();
        if budget.stopped || (capped && budget.turns >= CAP) {
            return false;
        }
        budget.turns += u32::from(capped);
        true
    })
}

pub(crate) fn counts(why: Wake, mode: backend::Mode) -> bool {
    matches!(why, Wake::Message | Wake::Plugin)
        || (why == Wake::Watch && !matches!(mode, backend::Mode::Auto | backend::Mode::Full))
}

/// Gives back the count of a woken turn that failed before the agent ran.
pub(crate) fn refund(cx: &mut App, id: &str) {
    Messages::global(cx).update(cx, |m, _| {
        let key = m.circle(id);
        if let Some(budget) = m.woken.get_mut(&key) {
            budget.turns = budget.turns.saturating_sub(1);
        }
    });
}

/// A user's turn in `id`: its group may be woken again.
pub(crate) fn user_turn(cx: &mut App, id: &str) {
    Messages::global(cx).update(cx, |m, _| {
        let key = m.circle(id);
        m.woken.remove(&key);
    });
}

pub(crate) fn mark_read(cx: &App, id: String, read: HashMap<String, usize>) -> Task<Result<()>> {
    write(
        cx,
        move |saved| {
            let mut changed = false;
            if let Some(inbox) = saved.inboxes.get_mut(&id) {
                let inbox = Arc::make_mut(inbox);
                for m in &mut inbox.messages {
                    if let Some(&end) = read.get(&m.id)
                        && !m.read
                        && (end > m.read_bytes || end == m.text.len())
                    {
                        m.read_bytes = end;
                        m.read = end == m.text.len();
                        changed = true;
                    }
                }
                changed |= inbox.prune_read();
            }
            Ok(changed)
        },
        None,
    )
}

pub(crate) fn forget(cx: &mut App, id: String) -> Task<Result<()>> {
    Messages::global(cx).update(cx, |m, cx| {
        m.local.watches.retain(|w| {
            if w.watcher != id {
                return true;
            }
            m.watches.remove(&w.id);
            false
        });
        cx.notify();
    });
    write(
        cx,
        move |saved| {
            let grouped = group(saved, &id).is_some();
            leave(saved, &id);
            let woke = saved.wake.remove(&id);
            let had_inbox = saved.inboxes.remove(&id).is_some();
            let dispatched = saved.dispatches.remove(&id).is_some();
            let watches = saved.watches.len();
            saved.watches.retain(|_, w| w.watcher != id);
            let watched = saved.watches.len() != watches;
            Ok(grouped || woke || had_inbox || dispatched || watched)
        },
        None,
    )
}

#[cfg(test)]
mod tests;
