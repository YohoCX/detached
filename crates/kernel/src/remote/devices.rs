use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use detached_core::error::{Error, Result};
use futures::channel::oneshot;
use futures::lock::{Mutex, MutexGuard};
use gpui::{App, AsyncApp, Global, Subscription, Task};
use serde::{Deserialize, Serialize};

use crate::activity::{Activity, Notice, ToastAction};
use crate::blocking;

const LIFETIME: Duration = Duration::from_secs(300);
const FILE: &str = "remote-devices.json";
const RECENT_CHANGES: usize = 128;
/// Said on this side when the other one reads other words.
pub const DIFFER: &str = "The words on the other computer differ, so nothing was connected";

type Resolution = std::result::Result<(), String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Access {
    Off,
    Unknown,
    Revoked,
}

impl From<Access> for Error {
    fn from(access: Access) -> Self {
        Self::Other(
            match access {
                Access::Off => "Remote access is off",
                Access::Unknown => "This device is unknown to the host",
                Access::Revoked => "This device was revoked",
            }
            .into(),
        )
    }
}

pub use detached_core::remote::{
    AdmissionGrant, Devices, Invite, InviteRoutes, InviteStatus, Knock, Reply,
};

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Change {
    revision: u64,
    endpoint: String,
    name: String,
    paired: bool,
    #[serde(default)]
    repaired: bool,
}

#[derive(Default)]
struct Delivered(HashMap<String, (String, BTreeMap<u64, String>)>);

impl Global for Delivered {}

struct InviteRouting(fn(u64, SystemTime, &App) -> Option<InviteRoutes>);

impl Global for InviteRouting {}

pub fn serve_invite_routes(
    routes: fn(u64, SystemTime, &App) -> Option<InviteRoutes>,
    cx: &mut App,
) {
    cx.set_global(InviteRouting(routes));
}

#[derive(Serialize, Deserialize)]
pub enum Command {
    List,
    SetEnabled(bool),
    Invite,
    Approve { knock: String },
    Deny { knock: String },
    Revoke { endpoint: String },
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Stored {
    enabled: bool,
    revision: u64,
    paired: BTreeMap<String, String>,
    revoked: BTreeSet<String>,
    #[serde(default)]
    last_seen: BTreeMap<String, i64>,
}

impl Stored {
    fn load(path: &Path) -> Result<Self> {
        match fs::read(path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    fn save(&self, path: &Path) -> Result<std::io::Result<()>> {
        let parent = path
            .parent()
            .ok_or_else(|| Error::Other("Missing device directory".into()))?;
        fs::create_dir_all(parent)?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(&mut tmp, self)?;
        tmp.as_file().sync_all()?;
        tmp.persist(path).map_err(|error| error.error)?;
        // A failed directory sync cannot undo the rename.
        Ok(detached_core::os::sync_dir(parent))
    }
}

struct IssuedInvite {
    issuer: Option<String>,
    deadline: Instant,
    expires_at: SystemTime,
    status: InviteStatus,
    reply: Option<oneshot::Sender<Resolution>>,
    /// The device that knocked reads the same words.
    agreed: bool,
    /// Approved here before the device answered, and by whom.
    approved: Option<Option<String>>,
    /// Its words differed once: the code lets nobody in any more.
    spent: bool,
}

impl IssuedInvite {
    fn accepts_knock(&self, now: Instant) -> bool {
        self.deadline > now
            && !self.spent
            && matches!(
                self.status,
                InviteStatus::Waiting | InviteStatus::Refused(_)
            )
    }

    fn pending(&self, now: Instant) -> Option<&Knock> {
        match &self.status {
            InviteStatus::Pending(knock) if self.deadline > now => Some(knock),
            _ => None,
        }
    }
}

#[derive(Default)]
struct Authority {
    serial: Rc<Mutex<()>>,
    stored: Option<Stored>,
    invites: BTreeMap<String, IssuedInvite>,
    lapsed: VecDeque<String>,
    online: BTreeMap<String, usize>,
    live_seen: BTreeMap<String, i64>,
    changes: VecDeque<(Change, Option<String>)>,
}

impl Global for Authority {}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

pub(crate) fn peer_connected(cx: &mut App, endpoint: &str) {
    let state = cx.default_global::<Authority>();
    *state.online.entry(endpoint.to_owned()).or_insert(0) += 1;
    state.live_seen.insert(endpoint.to_owned(), unix_now());
}

pub(crate) fn peer_disconnected(cx: &mut App, endpoint: &str) {
    let state = cx.default_global::<Authority>();
    if let Some(count) = state.online.get_mut(endpoint) {
        *count = count.saturating_sub(1);
        if *count == 0 {
            state.online.remove(endpoint);
        }
    }
    state.live_seen.insert(endpoint.to_owned(), unix_now());
}

pub(crate) fn access(cx: &App, endpoint: &str) -> std::result::Result<(), Access> {
    let stored = cx
        .try_global::<Authority>()
        .and_then(|state| state.stored.as_ref());
    match stored {
        Some(state) if state.revoked.contains(endpoint) => Err(Access::Revoked),
        Some(state) if state.enabled && state.paired.contains_key(endpoint) => Ok(()),
        Some(state) if state.enabled => Err(Access::Unknown),
        _ => Err(Access::Off),
    }
}

pub fn snapshot(cx: &App) -> Option<Devices> {
    let state = cx.try_global::<Authority>()?;
    let stored = state.stored.as_ref()?;
    let now = cx.background_executor().now();
    let mut last_seen = stored.last_seen.clone();
    for (id, ts) in &state.live_seen {
        if stored.paired.contains_key(id) {
            last_seen.insert(id.clone(), *ts);
        }
    }
    let online = state
        .online
        .iter()
        .filter(|(id, count)| **count > 0 && stored.paired.contains_key(*id))
        .map(|(id, _)| id.clone())
        .collect();
    Some(Devices {
        enabled: stored.enabled,
        revision: stored.revision,
        paired: stored.paired.clone(),
        pending: state
            .invites
            .values()
            .filter_map(|invite| invite.pending(now).cloned())
            .collect(),
        last_seen,
        online,
    })
}

pub fn observe(cx: &mut App, changed: impl FnMut(&mut App) + 'static) -> Subscription {
    cx.observe_global::<Authority>(changed)
}

pub(super) fn changes_after(revision: u64, peer: Option<&str>, cx: &App) -> Vec<Change> {
    cx.try_global::<Authority>()
        .into_iter()
        .flat_map(|state| &state.changes)
        .filter(|(change, actor)| {
            change.revision > revision
                && !(change.paired && peer.is_some() && peer == actor.as_deref())
        })
        .map(|(change, _)| change.clone())
        .collect()
}

pub(super) fn announce_remote(host: &str, boot: &str, change: Change, cx: &mut App) {
    let (seen_boot, seen) = cx
        .default_global::<Delivered>()
        .0
        .entry(host.into())
        .or_default();
    if seen_boot != boot {
        *seen_boot = boot.into();
        seen.clear();
    }
    if seen
        .range(change.revision..)
        .any(|(_, endpoint)| endpoint == &change.endpoint)
    {
        return;
    }
    seen.insert(change.revision, change.endpoint.clone());
    if seen.len() > RECENT_CHANGES {
        seen.pop_first();
    }
    announce(Some(host.into()), change, cx);
}

fn announce(host: Option<String>, change: Change, cx: &mut App) {
    let Change {
        endpoint,
        name,
        paired,
        repaired,
        ..
    } = change;
    Activity::global(cx).update(cx, |a, cx| {
        let old = a.notices.iter().find(|notice| {
            matches!(&notice.action, Some((_, ToastAction::RevokeDevice { host: h, endpoint: e, .. }))
                if h == &host && e == &endpoint)
        });
        if let Some(old) = old {
            a.dismiss(old.id, cx);
        }
        let title = if repaired {
            format!("{name} was already paired; reconnected")
        } else if paired {
            format!("New device paired: {name}")
        } else {
            format!("Device revoked: {name}")
        };
        a.notify(
            Notice {
                title,
                action: paired.then(|| {
                    ("Revoke".into(), ToastAction::RevokeDevice { host, endpoint, name })
                }),
                ..Notice::default()
            },
            cx,
        );
    });
}

fn serial(cx: &mut App) -> Rc<Mutex<()>> {
    cx.try_global::<Authority>()
        .map(|state| state.serial.clone())
        .unwrap_or_else(|| cx.default_global::<Authority>().serial.clone())
}

async fn load(cx: &AsyncApp, _guard: &MutexGuard<'_, ()>) -> Result<()> {
    let load = cx.update(|cx| {
        if cx.global::<Authority>().stored.is_some() {
            return None;
        }
        let path = crate::core(cx).data_dir.join(FILE);
        Some(blocking::run(cx, move || Stored::load(&path)))
    });
    if let Some(load) = load {
        let stored = load.await?;
        cx.update(|cx| cx.global_mut::<Authority>().stored = Some(stored));
    }
    Ok(())
}

pub(crate) async fn ready(cx: &AsyncApp) -> Result<()> {
    if cx.update(|cx| {
        cx.try_global::<Authority>()
            .is_some_and(|state| state.stored.is_some())
    }) {
        return Ok(());
    }
    let serial = cx.update(serial);
    let guard = serial.lock().await;
    load(cx, &guard).await
}

pub fn local(cx: &mut App, command: Command) -> Task<Result<Reply>> {
    execute(cx, None, command)
}

pub fn invite_status(cx: &App, code: &str) -> Result<InviteStatus> {
    let now = cx.background_executor().now();
    let state = cx.try_global::<Authority>();
    match state.and_then(|state| state.invites.get(code)) {
        Some(invite) if invite.deadline > now => Ok(invite.status.clone()),
        Some(_) => Err(Error::Other("Invitation expired".into())),
        None if state.is_some_and(|state| state.lapsed.iter().any(|c| c == code)) => {
            Err(Error::Other("Invitation expired".into()))
        }
        None => Err(Error::Other("Invitation was already resolved".into())),
    }
}

pub(crate) fn execute(cx: &mut App, peer: Option<String>, command: Command) -> Task<Result<Reply>> {
    let serial = serial(cx);
    let (send, receive) = oneshot::channel();
    crate::spawn(cx, async move |cx| {
        let guard = serial.lock().await;
        let result = async {
            load(cx, &guard).await?;
            command_on_host(cx, peer, command).await
        }
        .await;
        let _ = send.send(result);
    })
    .detach();
    cx.spawn(async move |_| receive.await.map_err(|_| crate::calls::closed())?)
}

async fn command_on_host(cx: &AsyncApp, peer: Option<String>, command: Command) -> Result<Reply> {
    if let Some(endpoint) = &peer {
        cx.update(|cx| access(cx, endpoint))?;
    }
    let mut next = cx
        .update(|cx| cx.global::<Authority>().stored.clone())
        .ok_or_else(crate::calls::closed)?;
    let mut resolved = None;
    let mut revoked = None;
    let mut change = None;
    match command {
        Command::List => {
            return cx
                .update(|cx| snapshot(cx))
                .map(Reply::List)
                .ok_or_else(crate::calls::closed);
        }
        Command::SetEnabled(enabled) => next.enabled = enabled,
        Command::Invite => {
            if !next.enabled {
                return Err(Access::Off.into());
            }
            let code = random_code()?;
            let deadline = cx.background_executor().now() + LIFETIME;
            let expires_at = SystemTime::now() + LIFETIME;
            let routes = peer.as_ref().and_then(|_| {
                cx.update(|cx| (cx.try_global::<InviteRouting>()?.0)(next.revision, expires_at, cx))
            });
            cx.update(|cx| {
                cx.global_mut::<Authority>().invites.insert(
                    code.clone(),
                    IssuedInvite {
                        issuer: peer,
                        deadline,
                        expires_at,
                        status: InviteStatus::Waiting,
                        reply: None,
                        agreed: false,
                        approved: None,
                        spent: false,
                    },
                );
                expire(cx, code.clone(), deadline);
            });
            return Ok(Reply::Invite(Invite {
                code,
                expires_at,
                routes,
            }));
        }
        Command::Approve { ref knock } | Command::Deny { ref knock } => {
            let now = cx.background_executor().now();
            let (code, device) = cx
                .update(|cx| {
                    cx.global::<Authority>()
                        .invites
                        .iter()
                        .find_map(|(code, invite)| {
                            let pending = invite.pending(now)?;
                            (pending.id == *knock).then(|| (code.clone(), pending.clone()))
                        })
                })
                .ok_or_else(|| {
                    Error::Other("Pairing request expired or was already resolved".into())
                })?;
            let approved = matches!(command, Command::Approve { .. });
            if approved && device.host.is_some() {
                let waits = cx.update(|cx| {
                    let invites = &mut cx.global_mut::<Authority>().invites;
                    let invite = invites.get_mut(&code).filter(|invite| !invite.agreed)?;
                    invite.approved = Some(peer.clone());
                    Some(())
                });
                if waits.is_some() {
                    return Ok(Reply::Done);
                }
            }
            if approved {
                next.revoked.remove(&device.endpoint);
                next.last_seen.insert(device.endpoint.clone(), unix_now());
                next.paired
                    .insert(device.endpoint.clone(), device.name.clone());
                change = Some((device.endpoint, device.name, true));
            }
            resolved = Some((code, approved));
        }
        Command::Revoke { endpoint } => {
            let Some(name) = next.paired.remove(&endpoint) else {
                return Err(Error::Other("This device is not paired".into()));
            };
            next.last_seen.remove(&endpoint);
            next.revoked.insert(endpoint.clone());
            change = Some((endpoint.clone(), name, false));
            revoked = Some(endpoint);
        }
    }
    let changed = cx.update(|cx| cx.global::<Authority>().stored.as_ref() != Some(&next));
    let enabled = next.enabled;
    let mut synced = Ok(());
    if changed {
        synced = save(cx, &mut next).await?;
    }
    cx.update(|cx| {
        let change = change.map(|(endpoint, name, paired)| Change {
            revision: next.revision,
            endpoint,
            name,
            paired,
            repaired: false,
        });
        let state = cx.global_mut::<Authority>();
        state.stored = Some(next);
        if let Some((code, approved)) = resolved {
            resolve(
                state.invites.remove(&code),
                approved.then_some(()).ok_or("Pairing denied"),
            );
        }
        if let Some(ref endpoint) = revoked {
            state.online.remove(endpoint);
            state.live_seen.remove(endpoint);
        }
        if !enabled || revoked.is_some() {
            state.invites.retain(|_, invite| {
                let remove = !matches!(invite.status, InviteStatus::Repaired(_))
                    && (!enabled || invite.issuer.as_ref() == revoked.as_ref());
                if remove && let Some(result) = invite.reply.take() {
                    let _ = result.send(Err("Invitation cancelled".into()));
                }
                !remove
            });
        }
        if changed {
            super::disconnect(cx);
        }
        if let Some(change) = change {
            publish(cx, change, peer);
        }
    });
    synced?;
    Ok(Reply::Done)
}

async fn save(cx: &AsyncApp, next: &mut Stored) -> Result<std::io::Result<()>> {
    next.revision += 1;
    let path = cx.update(|cx| crate::core(cx).data_dir.join(FILE));
    let stored = next.clone();
    cx.update(|cx| blocking::run(cx, move || stored.save(&path)))
        .await
}

fn publish(cx: &mut App, change: Change, actor: Option<String>) {
    let changes = &mut cx.global_mut::<Authority>().changes;
    if changes.len() == RECENT_CHANGES {
        changes.pop_front();
    }
    changes.push_back((change.clone(), actor));
    announce(None, change, cx);
}

fn expire(cx: &mut App, code: String, deadline: Instant) {
    let serial = serial(cx);
    crate::spawn(cx, async move |cx| {
        let executor = cx.background_executor();
        executor
            .timer(deadline.saturating_duration_since(executor.now()))
            .await;
        let _guard = serial.lock().await;
        cx.update(|cx| {
            let state = cx.global_mut::<Authority>();
            if state
                .invites
                .get(&code)
                .is_some_and(|invite| invite.deadline == deadline)
            {
                if state.lapsed.len() == RECENT_CHANGES {
                    state.lapsed.pop_front();
                }
                state.lapsed.push_back(code.clone());
                resolve(state.invites.remove(&code), Err("Invitation expired"));
            }
        });
    })
    .detach();
}

fn resolve(invite: Option<IssuedInvite>, result: std::result::Result<(), &str>) {
    if let Some(pending) = invite.and_then(|invite| invite.reply) {
        let _ = pending.send(result.map_err(str::to_owned));
    }
}

/// What the device that knocked says of the words; pairs it when it was approved already.
pub(super) async fn answered(id: &str, same: bool, cx: &AsyncApp) -> Result<()> {
    let serial = cx.update(serial);
    let _guard = serial.lock().await;
    let approved = cx.update(|cx| {
        let invites = &mut cx.global_mut::<Authority>().invites;
        let mut invites = invites.values_mut();
        let invite = invites.find(
            |invite| matches!(&invite.status, InviteStatus::Pending(knock) if knock.id == id),
        )?;
        if same {
            invite.agreed = true;
            return invite.approved.take();
        }
        invite.spent = true;
        invite.status = InviteStatus::Refused(DIFFER.into());
        if let Some(reply) = invite.reply.take() {
            let _ = reply.send(Err(DIFFER.into()));
        }
        None
    });
    match approved {
        Some(by) => {
            let knock = id.to_owned();
            (command_on_host(cx, by, Command::Approve { knock }).await).map(drop)
        }
        None => Ok(()),
    }
}

pub(super) fn knock(
    cx: &App,
    endpoint: String,
    asks: super::Asks,
) -> Task<Result<(Knock, oneshot::Receiver<Resolution>)>> {
    let (send, receive) = oneshot::channel();
    crate::spawn(cx, async move |cx| {
        let serial = cx.update(serial);
        let guard = serial.lock().await;
        let result = async {
            load(cx, &guard).await?;
            knock_on_host(cx, endpoint, &asks).await
        }
        .await;
        if let Err(error) = &result {
            cx.update(|cx| {
                let now = cx.background_executor().now();
                if let Some(invite) = cx.global_mut::<Authority>().invites.get_mut(&asks.code)
                    && invite.accepts_knock(now)
                {
                    invite.status = InviteStatus::Refused(error.to_string());
                }
            });
        }
        let _ = send.send(result);
    })
    .detach();
    cx.spawn(async move |_| receive.await.map_err(|_| crate::calls::closed())?)
}

pub(super) async fn withdraw_knock(id: &str, cx: &AsyncApp) {
    let serial = cx.update(serial);
    let _guard = serial.lock().await;
    cx.update(|cx| {
        let state = cx.global_mut::<Authority>();
        if let Some(invite) = state
            .invites
            .values_mut()
            .find(|invite| matches!(&invite.status, InviteStatus::Pending(knock) if knock.id == id))
        {
            invite.reply = None;
            (invite.agreed, invite.approved) = (false, None);
            invite.status = InviteStatus::Waiting;
        }
    });
}

async fn knock_on_host(
    cx: &AsyncApp,
    endpoint: String,
    asks: &super::Asks,
) -> Result<(Knock, oneshot::Receiver<Resolution>)> {
    let (code, name) = (asks.code.as_str(), asks.name.trim());
    if name.is_empty() || name.len() > 128 {
        return Err(Error::Other("Invalid device name".into()));
    }
    let now = cx.background_executor().now();
    let (knock, next) = cx.update(|cx| {
        let state = cx.global::<Authority>();
        let stored = state.stored.as_ref().ok_or_else(crate::calls::closed)?;
        if !stored.enabled {
            return Err(Access::Off.into());
        }
        if state.invites.values().any(|invite| {
            invite
                .pending(now)
                .is_some_and(|knock| knock.endpoint == endpoint)
        }) {
            return Err(Error::Other(
                "This device already has a pending request".into(),
            ));
        }
        let invite = state
            .invites
            .get(code)
            .filter(|invite| invite.accepts_knock(now))
            .ok_or_else(|| Error::Other("Invitation is invalid, expired or already used".into()))?;
        let next = access(cx, &endpoint).is_ok().then(|| stored.clone());
        Ok((
            Knock {
                id: random_code()?,
                endpoint,
                name: name.to_owned(),
                expires_at: invite.expires_at,
                host: (asks.both)
                    .then(|| super::host_info(cx).endpoint_id)
                    .flatten(),
            },
            next,
        ))
    })?;
    let (send, receive) = oneshot::channel();
    if let Some(mut next) = next {
        next.paired
            .insert(knock.endpoint.clone(), knock.name.clone());
        let synced = save(cx, &mut next).await?;
        cx.update(|cx| {
            let deadline = cx.background_executor().now() + LIFETIME;
            let change = Change {
                revision: next.revision,
                endpoint: knock.endpoint.clone(),
                name: knock.name.clone(),
                paired: true,
                repaired: true,
            };
            let state = cx.global_mut::<Authority>();
            state.stored = Some(next);
            let invite = state.invites.get_mut(code).expect("locked invitation");
            invite.status = InviteStatus::Repaired(knock.name.clone());
            invite.deadline = deadline;
            expire(cx, code.to_owned(), deadline);
            publish(cx, change, None);
            if let Err(error) = synced {
                crate::activity::say(error.to_string(), true, cx);
            }
        });
        let _ = send.send(Ok(()));
    } else {
        cx.update(|cx| {
            let state = cx.global_mut::<Authority>();
            let invite = state.invites.get_mut(code).expect("locked invitation");
            invite.status = InviteStatus::Pending(knock.clone());
            invite.reply = Some(send);
        });
    }
    Ok((knock, receive))
}

fn random_code() -> Result<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|error| Error::Other(error.to_string()))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    fn asks(code: String, name: String) -> crate::remote::Asks {
        crate::remote::Asks {
            version: crate::remote::Version::current(),
            code,
            name,
            both: false,
        }
    }

    #[gpui::test]
    fn device_toasts_deduplicate_across_subscriptions_and_retire_revoked_actions(
        cx: &mut TestAppContext,
    ) {
        let _app = crate::boot(cx);
        let pair = Change {
            revision: 1,
            endpoint: "laptop".into(),
            name: "Laptop".into(),
            paired: true,
            repaired: false,
        };
        cx.update(|cx| {
            announce_remote("home", "boot", pair.clone(), cx);
            announce_remote("home", "boot", pair.clone(), cx);
            announce_remote("studio", "boot", pair.clone(), cx);
        });
        cx.read(|cx| {
            let notices = &Activity::global(cx).read(cx).notices;
            assert_eq!(
                notices
                    .iter()
                    .filter(|n| n.title == "New device paired: Laptop")
                    .count(),
                2
            );
        });
        cx.update(|cx| {
            announce_remote(
                "home",
                "boot",
                Change {
                    revision: 2,
                    paired: false,
                    ..pair
                },
                cx,
            );
        });
        cx.read(|cx| {
            let notices = &Activity::global(cx).read(cx).notices;
            assert!(notices.iter().any(|n| n.title == "Device revoked: Laptop"));
            assert!(!notices.iter().any(|n| matches!(
                &n.action,
                Some((_, ToastAction::RevokeDevice { host: Some(host), .. })) if host == "home"
            )));
        });
    }

    #[gpui::test]
    fn a_local_invitation_only_shows_its_own_knock(cx: &mut TestAppContext) {
        let _host = crate::boot(cx);
        let foreground = cx.foreground_executor();
        let run = |command| {
            foreground
                .block_test(cx.update(|cx| local(cx, command)))
                .unwrap()
        };
        let invite = || match run(Command::Invite) {
            Reply::Invite(invite) => invite.code,
            _ => panic!("expected an invitation"),
        };
        run(Command::SetEnabled(true));
        let first = invite();
        let second = invite();
        let status = |code: &str| cx.read(|cx| invite_status(cx, code));
        assert_eq!(status(&first).unwrap(), InviteStatus::Waiting);
        assert!(
            foreground
                .block_test(cx.update(|cx| {
                    knock(cx, "laptop-key".into(), asks(second.clone(), " ".into()))
                }))
                .is_err()
        );
        assert_eq!(status(&first).unwrap(), InviteStatus::Waiting);
        assert_eq!(
            status(&second).unwrap(),
            InviteStatus::Refused("Invalid device name".into())
        );
        let (device, resolution) = foreground
            .block_test(cx.update(|cx| {
                knock(
                    cx,
                    "laptop-key".into(),
                    asks(second.clone(), "Laptop".into()),
                )
            }))
            .unwrap();
        assert_eq!(status(&first).unwrap(), InviteStatus::Waiting);
        assert_eq!(
            status(&second).unwrap(),
            InviteStatus::Pending(device.clone())
        );
        run(Command::Deny { knock: device.id });
        assert!(foreground.block_test(resolution).unwrap().is_err());
        assert!(status(&second).is_err());
        cx.executor().advance_clock(LIFETIME);
        let message = |code: &str| status(code).unwrap_err().to_string();
        assert!(message(&first).contains("expired"));
        assert!(message(&second).contains("already resolved"));
    }

    #[gpui::test]
    fn paired_devices_can_repair_but_revoked_devices_need_approval(cx: &mut TestAppContext) {
        let _host = crate::boot(cx);
        let foreground = cx.foreground_executor();
        let run = |command| {
            foreground
                .block_test(cx.update(|cx| local(cx, command)))
                .unwrap()
        };
        let invite = || match run(Command::Invite) {
            Reply::Invite(invite) => invite.code,
            _ => panic!("expected an invitation"),
        };
        let submit = |code: &str, name: &str| {
            foreground.block_test(
                cx.update(|cx| knock(cx, "mac-key".into(), asks(code.to_owned(), name.to_owned()))),
            )
        };
        let roster = || cx.read(|cx| snapshot(cx).unwrap());
        run(Command::SetEnabled(true));
        let (device, resolution) = submit(&invite(), "Mac").unwrap();
        run(Command::Approve { knock: device.id });
        foreground.block_test(resolution).unwrap().unwrap();

        let expired = invite();
        cx.executor().advance_clock(LIFETIME);
        assert!(submit(&expired, "Mac").is_err());
        assert!(submit("invalid code", "Mac").is_err());
        for name in ["Mac", "Office Mac"] {
            let revision = roster().revision;
            let code = invite();
            let (_, mut resolution) = submit(&code, name).unwrap();
            assert_eq!(resolution.try_recv().unwrap(), Some(Ok(())));
            assert_eq!(
                cx.read(|cx| invite_status(cx, &code)).unwrap(),
                InviteStatus::Repaired(name.into())
            );
            assert!(submit(&code, name).is_err());
            let devices = roster();
            assert_eq!(
                devices.paired,
                BTreeMap::from([("mac-key".into(), name.into())])
            );
            assert!(devices.pending.is_empty());
            assert_eq!(devices.revision, revision + 1);
            let changes = cx.read(|cx| changes_after(revision, None, cx));
            assert_eq!(changes.len(), 1);
            assert!(changes[0].paired && changes[0].repaired);
        }
        let path = cx.read(|cx| crate::core(cx).data_dir.join(FILE));
        assert_eq!(Stored::load(&path).unwrap().paired, roster().paired);

        run(Command::Revoke {
            endpoint: "mac-key".into(),
        });
        let code = invite();
        let (device, mut resolution) = submit(&code, "Office Mac").unwrap();
        assert_eq!(resolution.try_recv().unwrap(), None);
        assert_eq!(cx.read(|cx| access(cx, "mac-key")), Err(Access::Revoked));
        assert!(roster().paired.is_empty());
        assert_eq!(roster().pending, std::slice::from_ref(&device));
        run(Command::Approve { knock: device.id });
        foreground.block_test(resolution).unwrap().unwrap();
    }

    #[gpui::test]
    fn a_failed_device_save_keeps_the_authority_unchanged(cx: &mut TestAppContext) {
        let _host = crate::boot(cx);
        let path = cx.read(|cx| crate::core(cx).data_dir.join(FILE));
        let foreground = cx.foreground_executor();
        let run = |command| foreground.block_test(cx.update(|cx| local(cx, command)));
        run(Command::List).unwrap();
        fs::create_dir_all(&path).unwrap();
        assert!(run(Command::SetEnabled(true)).is_err());
        assert_eq!(cx.read(|cx| access(cx, "unknown")), Err(Access::Off));
        assert_eq!(cx.read(|cx| snapshot(cx).unwrap().revision), 0);

        fs::remove_dir(&path).unwrap();
        run(Command::SetEnabled(true)).unwrap();
        assert_eq!(cx.read(|cx| access(cx, "unknown")), Err(Access::Unknown));
        let stored = Stored::load(&path).unwrap();
        assert!(stored.enabled);
        assert_eq!(stored.revision, 1);
    }

    #[gpui::test]
    fn peer_presence_updates_online_and_last_seen_until_revoked(cx: &mut TestAppContext) {
        let _host = crate::boot(cx);
        let foreground = cx.foreground_executor();
        let run = |command| {
            foreground
                .block_test(cx.update(|cx| local(cx, command)))
                .unwrap()
        };
        run(Command::SetEnabled(true));
        let Reply::Invite(invite) = run(Command::Invite) else {
            panic!("expected invite");
        };
        let (device, resolution) = foreground
            .block_test(cx.update(|cx| knock(cx, "peer-a".into(), asks(invite.code, "Mac".into()))))
            .unwrap();
        run(Command::Approve { knock: device.id });
        foreground.block_test(resolution).unwrap().unwrap();
        cx.update(|cx| peer_connected(cx, "peer-a"));
        let snap = cx.read(|cx| snapshot(cx).unwrap());
        assert!(snap.online.contains("peer-a"));
        assert!(snap.last_seen.contains_key("peer-a"));

        cx.update(|cx| peer_disconnected(cx, "peer-a"));
        let snap = cx.read(|cx| snapshot(cx).unwrap());
        assert!(!snap.online.contains("peer-a"));
        assert!(snap.last_seen.contains_key("peer-a"));

        run(Command::Revoke {
            endpoint: "peer-a".into(),
        });
        let snap = cx.read(|cx| snapshot(cx).unwrap());
        assert!(!snap.online.contains("peer-a"));
        assert!(!snap.last_seen.contains_key("peer-a"));
    }
}
