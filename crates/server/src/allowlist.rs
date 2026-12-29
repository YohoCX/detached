use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use detached_server::{
    AllowlistRequest, CLOCK_SKEW_SECONDS, EndpointId, Enroll, GRANT_DOMAIN, Grant, INVITE_SECONDS,
    Message, SecretKey, Signed, Snapshot,
};
use hyper::StatusCode;
use iroh_relay::server::{Access, AccessControl, ClientRequest, ConnectionId, clients::Clients};
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;

type Reply<T = ()> = std::result::Result<T, StatusCode>;

#[derive(Clone, Serialize, Deserialize)]
struct Saved {
    relay: EndpointId,
    code: Option<[u8; 32]>,
    host: Option<EndpointId>,
    snapshot: Option<Snapshot>,
    invite_floor: u64,
    admissions: Vec<Admission>,
}

impl Saved {
    fn enabled(&self) -> bool {
        self.snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.enabled)
    }

    fn allows(&self, endpoint: EndpointId) -> bool {
        self.snapshot.as_ref().is_some_and(|snapshot| {
            snapshot.enabled
                && (self.host == Some(endpoint) || snapshot.devices.contains(&endpoint))
        })
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Admission {
    grant: Grant,
    endpoint: EndpointId,
    used: bool,
}

enum Permission {
    Paired,
    Temporary(u64),
    Revoked,
}

struct State {
    saved: Saved,
    connections: HashMap<ConnectionId, (EndpointId, Permission)>,
}

struct Inner {
    path: PathBuf,
    directory: File,
    _lock: File,
    /// Serializes disk commits; always taken before `state` and never held by async hooks.
    io: Mutex<()>,
    state: Mutex<State>,
}

#[derive(Clone)]
pub(crate) struct Allowlist {
    pub(crate) relay: EndpointId,
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Allowlist {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Allowlist")
            .field("relay", &self.relay)
            .finish_non_exhaustive()
    }
}

impl Allowlist {
    pub(crate) fn open(directory: &Path) -> Result<(Self, Option<[u8; 32]>)> {
        private_dir(directory)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(directory.join("lock"))?;
        lock.try_lock().context("Relay state is already in use")?;
        let path = directory.join("allowlist.json");
        let directory = File::open(directory)?;
        let saved: Saved = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let saved = Saved {
                    relay: SecretKey::generate().public(),
                    code: Some(SecretKey::generate().to_bytes()),
                    host: None,
                    snapshot: None,
                    invite_floor: 0,
                    admissions: Vec::new(),
                };
                save(&path, &saved)?;
                directory.sync_all()?;
                saved
            }
            Err(error) => return Err(error.into()),
        };
        let printed_code = saved.code.filter(|_| saved.host.is_none());
        Ok((
            Self {
                relay: saved.relay,
                inner: Arc::new(Inner {
                    path,
                    directory,
                    _lock: lock,
                    io: Mutex::new(()),
                    state: Mutex::new(State {
                        saved,
                        connections: HashMap::new(),
                    }),
                }),
            },
            printed_code,
        ))
    }

    pub(crate) fn enroll(&self, message: Message<Enroll>) -> Reply {
        let io = self.inner.io.lock().unwrap();
        let next = {
            let state = self.inner.state.lock().unwrap();
            if state.saved.host == Some(message.endpoint) {
                None
            } else {
                let code = state.saved.code.ok_or(StatusCode::CONFLICT)?;
                let expected = Enroll::new(&code, self.relay, message.endpoint);
                if !bool::from(expected.proof.ct_eq(&message.body.proof)) {
                    return Err(StatusCode::FORBIDDEN);
                }
                let mut next = state.saved.clone();
                next.code = None;
                next.host = Some(message.endpoint);
                Some(next)
            }
        };
        match next {
            Some(next) => self.commit(&io, next, |_| {}),
            None => self.sync_directory(),
        }
    }

    pub(crate) fn update(
        &self,
        message: Message<AllowlistRequest>,
        now: u64,
    ) -> Reply<Option<Snapshot>> {
        let AllowlistRequest::Sync(snapshot) = message.body else {
            let state = self.inner.state.lock().unwrap();
            if state.saved.host != Some(message.endpoint) {
                return Err(StatusCode::FORBIDDEN);
            }
            return Ok(state.saved.snapshot.clone());
        };
        let io = self.inner.io.lock().unwrap();
        let next = {
            let state = self.inner.state.lock().unwrap();
            if state.saved.host != Some(message.endpoint) {
                return Err(StatusCode::FORBIDDEN);
            }
            let same = match &state.saved.snapshot {
                Some(current) if &snapshot == current => true,
                Some(current) if snapshot.revision <= current.revision => {
                    return Err(StatusCode::CONFLICT);
                }
                _ => false,
            };
            (!same).then(|| {
                let mut next = state.saved.clone();
                if !snapshot.enabled {
                    next.invite_floor = snapshot.revision.saturating_add(1);
                }
                next.admissions.retain_mut(|admission| {
                    admission.used |=
                        !snapshot.enabled || snapshot.devices.contains(&admission.endpoint);
                    admission.grant.expires_at > now
                });
                next.snapshot = Some(snapshot);
                next
            })
        };
        match next {
            Some(next) => self.commit(&io, next, |state| state.reconcile(now))?,
            None => self.sync_directory()?,
        }
        Ok(None)
    }

    pub(crate) fn verify_grant(&self, grant: &Signed, now: u64) -> Reply<Grant> {
        let grant = grant
            .verify::<Grant>(self.relay, GRANT_DOMAIN)
            .ok_or(StatusCode::FORBIDDEN)?;
        let state = self.inner.state.lock().unwrap();
        if state.saved.host != Some(grant.endpoint) {
            return Err(StatusCode::FORBIDDEN);
        }
        let snapshot = state
            .saved
            .snapshot
            .as_ref()
            .filter(|snapshot| snapshot.enabled)
            .ok_or(StatusCode::FORBIDDEN)?;
        let mut grant = grant.body;
        if grant.expires_at <= now {
            return Err(StatusCode::GONE);
        }
        if grant.expires_at - now > INVITE_SECONDS + CLOCK_SKEW_SECONDS {
            return Err(StatusCode::BAD_REQUEST);
        }
        grant.expires_at = grant.expires_at.min(now.saturating_add(INVITE_SECONDS));
        if grant.revision < state.saved.invite_floor || grant.revision > snapshot.revision {
            return Err(StatusCode::CONFLICT);
        }
        Ok(grant)
    }

    pub(crate) fn reserve_grant(&self, endpoint: EndpointId, grant: Grant, now: u64) -> Reply {
        let io = self.inner.io.lock().unwrap();
        let next = {
            let state = self.inner.state.lock().unwrap();
            let snapshot = state
                .saved
                .snapshot
                .as_ref()
                .filter(|snapshot| snapshot.enabled)
                .ok_or(StatusCode::FORBIDDEN)?;
            if grant.revision < state.saved.invite_floor || grant.revision > snapshot.revision {
                return Err(StatusCode::CONFLICT);
            }

            let mut next = state.saved.clone();
            next.admissions
                .retain(|admission| admission.grant.expires_at > now);
            if next.allows(endpoint) {
                return Err(StatusCode::CONFLICT);
            }
            let mut replay = false;
            for admission in &next.admissions {
                if admission.grant.nonce == grant.nonce {
                    if admission.endpoint == endpoint && !admission.used {
                        replay = true;
                        break;
                    }
                    return Err(StatusCode::CONFLICT);
                }
                if admission.endpoint == endpoint && !admission.used {
                    return Err(StatusCode::CONFLICT);
                }
            }
            if replay {
                None
            } else {
                if next.admissions.len() >= 256 {
                    return Err(StatusCode::TOO_MANY_REQUESTS);
                }
                next.admissions.push(Admission {
                    grant,
                    endpoint,
                    used: false,
                });
                Some(next)
            }
        };
        match next {
            Some(next) => self.commit(&io, next, |_| {}),
            None => self.sync_directory(),
        }
    }

    #[cfg(test)]
    pub(crate) fn reserve(&self, message: Message<Signed>, now: u64) -> Reply {
        let grant = self.verify_grant(&message.body, now)?;
        self.reserve_grant(message.endpoint, grant, now)
    }

    fn admit(&self, endpoint: EndpointId, connection: ConnectionId, now: u64) -> Reply {
        {
            let mut state = self.inner.state.lock().unwrap();
            if state.saved.allows(endpoint) {
                state
                    .connections
                    .insert(connection, (endpoint, Permission::Paired));
                return Ok(());
            }
            if !state.saved.enabled() {
                return Err(StatusCode::FORBIDDEN);
            }
        }
        let io = self.inner.io.lock().unwrap();
        let (next, expires_at) = {
            let mut state = self.inner.state.lock().unwrap();
            if state.saved.allows(endpoint) {
                state
                    .connections
                    .insert(connection, (endpoint, Permission::Paired));
                return Ok(());
            }
            if !state.saved.enabled() {
                return Err(StatusCode::FORBIDDEN);
            }
            let index = state
                .saved
                .admissions
                .iter()
                .position(|admission| {
                    admission.endpoint == endpoint
                        && !admission.used
                        && admission.grant.expires_at > now
                        && admission.grant.revision >= state.saved.invite_floor
                })
                .ok_or(StatusCode::FORBIDDEN)?;
            let mut next = state.saved.clone();
            let admission = &mut next.admissions[index];
            let expires_at = admission.grant.expires_at;
            admission.used = true;
            (next, expires_at)
        };
        self.commit(&io, next, |_| {})?;
        self.inner
            .state
            .lock()
            .unwrap()
            .connections
            .insert(connection, (endpoint, Permission::Temporary(expires_at)));
        Ok(())
    }

    pub(crate) fn disconnect_revoked(&self, clients: &Clients, now: u64) {
        let mut state = self.inner.state.lock().unwrap();
        state.reconcile(now);
        // iroh may still be between the access hook and connection registration.
        for (&id, &(endpoint, ref permission)) in &state.connections {
            if matches!(permission, Permission::Revoked) {
                clients.disconnect(endpoint, Some(id));
            }
        }
    }

    fn commit(
        &self,
        _io: &MutexGuard<'_, ()>,
        next: Saved,
        after: impl FnOnce(&mut State),
    ) -> Reply {
        storage(save(&self.inner.path, &next))?;
        {
            let mut state = self.inner.state.lock().unwrap();
            state.saved = next;
            after(&mut state);
        }
        self.sync_directory()
    }

    fn sync_directory(&self) -> Reply {
        storage(self.inner.directory.sync_all().map_err(Into::into))
    }
}

impl State {
    fn reconcile(&mut self, now: u64) {
        for (endpoint, permission) in self.connections.values_mut() {
            *permission = match *permission {
                Permission::Revoked => Permission::Revoked,
                Permission::Temporary(expires_at) if expires_at <= now => Permission::Revoked,
                _ if self.saved.allows(*endpoint) => Permission::Paired,
                Permission::Temporary(expires_at) if self.saved.enabled() => {
                    Permission::Temporary(expires_at)
                }
                _ => Permission::Revoked,
            };
        }
    }
}

impl AccessControl for Allowlist {
    async fn on_connect(&self, request: &ClientRequest) -> Access {
        let allowlist = self.clone();
        let endpoint = request.endpoint_id();
        let connection = request.connection_id();
        match tokio::task::spawn_blocking(move || allowlist.admit(endpoint, connection, now()))
            .await
        {
            Ok(Ok(())) => Access::Allow,
            Ok(Err(_)) | Err(_) => Access::Deny { reason: None },
        }
    }

    fn on_disconnect(&self, _endpoint: EndpointId, connection: ConnectionId) {
        self.inner
            .state
            .lock()
            .unwrap()
            .connections
            .remove(&connection);
    }
}

fn storage(result: Result<()>) -> Reply {
    result.map_err(|error| {
        eprintln!("Relay state could not be saved: {error}");
        StatusCode::INTERNAL_SERVER_ERROR
    })
}

fn save(path: &Path, saved: &Saved) -> Result<()> {
    let parent = path.parent().context("Missing state directory")?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut tmp, saved)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(crate) fn private_dir(path: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    ensure!(
        fs::metadata(path)?.permissions().mode() & 0o077 == 0,
        "Relay directory must be private (chmod 700): {}",
        path.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use detached_server::ALLOWLIST_DOMAIN;
    use iroh_relay::http::ProtocolVersion;

    use super::*;

    fn message<T>(relay: &Allowlist, endpoint: EndpointId, body: T) -> Message<T> {
        Message {
            relay: relay.relay,
            endpoint,
            body,
        }
    }

    fn enroll(relay: &Allowlist, code: [u8; 32], host: EndpointId) {
        relay
            .enroll(message(relay, host, Enroll::new(&code, relay.relay, host)))
            .unwrap();
    }

    fn snapshot(revision: u64, enabled: bool, devices: &[EndpointId]) -> AllowlistRequest {
        AllowlistRequest::Sync(Snapshot {
            revision,
            enabled,
            devices: devices.iter().copied().collect(),
        })
    }

    fn connection(endpoint: EndpointId) -> ConnectionId {
        ClientRequest::new(
            endpoint,
            ProtocolVersion::V2,
            hyper::Request::new(()).into_parts().0,
        )
        .connection_id()
    }

    #[test]
    fn interrupted_sync_keeps_the_last_revision_and_retry_survives_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("relay");
        let (relay, code) = Allowlist::open(&path).unwrap();
        let host = SecretKey::generate();
        let device = SecretKey::generate().public();
        let id = relay.relay;
        enroll(&relay, code.unwrap(), host.public());
        let sync = |relay: &Allowlist, revision, devices: &[EndpointId]| {
            relay
                .update(
                    message(relay, host.public(), snapshot(revision, true, devices)),
                    0,
                )
                .map(|_| ())
        };
        sync(&relay, 1, &[device]).unwrap();

        let backup = relay.inner.path.with_extension("backup");
        fs::rename(&relay.inner.path, &backup).unwrap();
        fs::create_dir(&relay.inner.path).unwrap();
        assert_eq!(sync(&relay, 2, &[]), Err(StatusCode::INTERNAL_SERVER_ERROR));
        assert!(relay.admit(device, connection(device), 0).is_ok());
        fs::remove_dir(&relay.inner.path).unwrap();
        fs::rename(&backup, &relay.inner.path).unwrap();
        drop(relay);

        let (relay, _) = Allowlist::open(&path).unwrap();
        assert_eq!(relay.relay, id);
        assert!(relay.admit(device, connection(device), 0).is_ok());
        let retry = Signed::sign(&host, id, ALLOWLIST_DOMAIN, snapshot(2, true, &[])).unwrap();
        relay
            .update(retry.verify(id, ALLOWLIST_DOMAIN).unwrap(), 0)
            .unwrap();
        drop(relay);

        let (relay, code) = Allowlist::open(&path).unwrap();
        assert!(code.is_none());
        relay
            .update(retry.verify(id, ALLOWLIST_DOMAIN).unwrap(), 0)
            .unwrap();
        assert_eq!(sync(&relay, 1, &[device]), Err(StatusCode::CONFLICT));
        assert_eq!(sync(&relay, 2, &[device]), Err(StatusCode::CONFLICT));
        assert_eq!(
            relay.admit(device, connection(device), 0),
            Err(StatusCode::FORBIDDEN)
        );
    }

    #[test]
    fn admissions_expire_and_consumption_survives_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("relay");
        let (relay, code) = Allowlist::open(&path).unwrap();
        let host = SecretKey::generate();
        let expired = SecretKey::generate().public();
        let joined = SecretKey::generate().public();
        enroll(&relay, code.unwrap(), host.public());
        relay
            .update(message(&relay, host.public(), snapshot(1, true, &[])), 0)
            .unwrap();

        let reserve = |relay: &Allowlist, endpoint, nonce, now| {
            let grant = Grant {
                nonce: [nonce; 32],
                revision: 1,
                expires_at: 100,
            };
            let grant = Signed::sign(&host, relay.relay, GRANT_DOMAIN, grant).unwrap();
            relay.reserve(message(relay, endpoint, grant), now)
        };
        let joined_id = connection(joined);
        reserve(&relay, expired, 1, 99).unwrap();
        reserve(&relay, joined, 2, 99).unwrap();
        assert_eq!(reserve(&relay, expired, 1, 100), Err(StatusCode::GONE));
        assert_eq!(
            relay.admit(expired, connection(expired), 100),
            Err(StatusCode::FORBIDDEN)
        );
        relay.admit(joined, joined_id, 99).unwrap();
        relay.disconnect_revoked(&Clients::default(), 100);
        assert!(matches!(
            relay.inner.state.lock().unwrap().connections[&joined_id].1,
            Permission::Revoked
        ));
        drop(relay);

        let (relay, _) = Allowlist::open(&path).unwrap();
        assert_eq!(reserve(&relay, joined, 2, 99), Err(StatusCode::CONFLICT));
        assert_eq!(
            relay.admit(joined, connection(joined), 99),
            Err(StatusCode::FORBIDDEN)
        );
        relay
            .update(message(&relay, host.public(), snapshot(2, false, &[])), 99)
            .unwrap();
        relay
            .update(message(&relay, host.public(), snapshot(3, true, &[])), 99)
            .unwrap();
        assert_eq!(reserve(&relay, joined, 3, 99), Err(StatusCode::CONFLICT));
    }

    #[test]
    fn admissions_tolerate_clock_skew_and_cap_ttl() {
        let dir = tempfile::tempdir().unwrap();
        let (relay, code) = Allowlist::open(&dir.path().join("relay")).unwrap();
        let host = SecretKey::generate();
        let guest = SecretKey::generate().public();
        let too_far = SecretKey::generate().public();
        enroll(&relay, code.unwrap(), host.public());
        let now = 1_000;
        relay
            .update(message(&relay, host.public(), snapshot(1, true, &[])), now)
            .unwrap();

        let reserve = |endpoint, nonce, expires_at| {
            let grant = Grant {
                nonce: [nonce; 32],
                revision: 1,
                expires_at,
            };
            let grant = Signed::sign(&host, relay.relay, GRANT_DOMAIN, grant).unwrap();
            relay.reserve(message(&relay, endpoint, grant), now)
        };
        assert_eq!(
            reserve(too_far, 1, now + INVITE_SECONDS + 61),
            Err(StatusCode::BAD_REQUEST)
        );
        reserve(guest, 2, now + INVITE_SECONDS + 60).unwrap();
        let conn = connection(guest);
        relay.admit(guest, conn, now).unwrap();
        relay.disconnect_revoked(&Clients::default(), now + INVITE_SECONDS);
        assert!(matches!(
            relay.inner.state.lock().unwrap().connections[&conn].1,
            Permission::Revoked
        ));
    }

    #[test]
    fn pending_enrollment_code_is_returned_on_reopen_until_enrolled() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("relay");
        let (relay, first) = Allowlist::open(&path).unwrap();
        let id = relay.relay;
        let code = first.unwrap();
        drop(relay);

        let (relay, second) = Allowlist::open(&path).unwrap();
        assert_eq!(relay.relay, id);
        assert_eq!(second, Some(code));
        enroll(&relay, code, SecretKey::generate().public());
        drop(relay);

        let (relay, third) = Allowlist::open(&path).unwrap();
        assert_eq!(relay.relay, id);
        assert!(third.is_none());
    }

    #[tokio::test]
    async fn on_connect_offloads_blocking_admission_and_does_not_stall_async_hooks() {
        let dir = tempfile::tempdir().unwrap();
        let (relay, code) = Allowlist::open(&dir.path().join("relay")).unwrap();
        let host = SecretKey::generate();
        let paired = SecretKey::generate().public();
        let guest = SecretKey::generate().public();
        enroll(&relay, code.unwrap(), host.public());
        let ts = now();
        relay
            .update(
                message(&relay, host.public(), snapshot(1, true, &[paired])),
                ts,
            )
            .unwrap();
        let grant = Grant {
            nonce: [9; 32],
            revision: 1,
            expires_at: ts + INVITE_SECONDS,
        };
        let grant = Signed::sign(&host, relay.relay, GRANT_DOMAIN, grant).unwrap();
        relay.reserve(message(&relay, guest, grant), ts).unwrap();

        let request = |endpoint| {
            ClientRequest::new(
                endpoint,
                ProtocolVersion::V2,
                hyper::Request::new(()).into_parts().0,
            )
        };
        struct Hold {
            release: Option<std::sync::mpsc::Sender<()>>,
            thread: Option<std::thread::JoinHandle<()>>,
        }

        impl Drop for Hold {
            fn drop(&mut self) {
                drop(self.release.take());
                if let Some(thread) = self.thread.take() {
                    let _ = thread.join();
                }
            }
        }

        let (locked_tx, locked_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let hold = Hold {
            release: Some(release_tx),
            thread: Some(std::thread::spawn({
                let relay = relay.clone();
                move || {
                    let _io = relay.inner.io.lock().unwrap();
                    let _ = locked_tx.send(());
                    let _ = release_rx.recv();
                }
            })),
        };
        locked_rx.await.unwrap();

        let guest_req = request(guest);
        let guest_conn = guest_req.connection_id();
        let guest_connect = tokio::spawn({
            let relay = relay.clone();
            async move { relay.on_connect(&guest_req).await }
        });
        tokio::task::yield_now().await;

        let paired_req = request(paired);
        let paired_conn = paired_req.connection_id();
        assert!(matches!(
            tokio::time::timeout(
                std::time::Duration::from_secs(2),
                relay.on_connect(&paired_req),
            )
            .await
            .unwrap(),
            Access::Allow
        ));
        relay.disconnect_revoked(&Clients::default(), ts);
        relay.on_disconnect(paired, paired_conn);
        assert!(!guest_connect.is_finished());

        drop(hold);
        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_secs(2), guest_connect)
                .await
                .unwrap()
                .unwrap(),
            Access::Allow
        ));
        assert!(
            relay
                .inner
                .state
                .lock()
                .unwrap()
                .connections
                .contains_key(&guest_conn)
        );
    }
}
