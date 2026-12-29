use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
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

pub(crate) struct Allowlist {
    pub(crate) relay: EndpointId,
    path: PathBuf,
    directory: File,
    _lock: File,
    state: Mutex<State>,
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
                path,
                directory,
                _lock: lock,
                state: Mutex::new(State {
                    saved,
                    connections: HashMap::new(),
                }),
            },
            printed_code,
        ))
    }

    pub(crate) fn enroll(&self, message: Message<Enroll>) -> Reply {
        let mut state = self.state.lock().unwrap();
        if state.saved.host == Some(message.endpoint) {
            return self.sync_directory();
        }
        let code = state.saved.code.ok_or(StatusCode::CONFLICT)?;
        let expected = Enroll::new(&code, self.relay, message.endpoint);
        if !bool::from(expected.proof.ct_eq(&message.body.proof)) {
            return Err(StatusCode::FORBIDDEN);
        }
        let mut next = state.saved.clone();
        next.code = None;
        next.host = Some(message.endpoint);
        self.commit(&mut state, next)
    }

    pub(crate) fn update(
        &self,
        message: Message<AllowlistRequest>,
        now: u64,
    ) -> Reply<Option<Snapshot>> {
        let mut state = self.state.lock().unwrap();
        if state.saved.host != Some(message.endpoint) {
            return Err(StatusCode::FORBIDDEN);
        }
        let AllowlistRequest::Sync(snapshot) = message.body else {
            return Ok(state.saved.snapshot.clone());
        };
        if let Some(current) = &state.saved.snapshot {
            if &snapshot == current {
                self.sync_directory()?;
                return Ok(None);
            }
            if snapshot.revision <= current.revision {
                return Err(StatusCode::CONFLICT);
            }
        }

        let mut next = state.saved.clone();
        if !snapshot.enabled {
            next.invite_floor = snapshot.revision.saturating_add(1);
        }
        next.admissions.retain_mut(|admission| {
            admission.used |= !snapshot.enabled || snapshot.devices.contains(&admission.endpoint);
            admission.grant.expires_at > now
        });
        next.snapshot = Some(snapshot);
        let saved = self.commit(&mut state, next);
        state.reconcile(now);
        saved?;
        Ok(None)
    }

    pub(crate) fn verify_grant(&self, grant: &Signed, now: u64) -> Reply<Grant> {
        let grant = grant
            .verify::<Grant>(self.relay, GRANT_DOMAIN)
            .ok_or(StatusCode::FORBIDDEN)?;
        let state = self.state.lock().unwrap();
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
        let mut state = self.state.lock().unwrap();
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
        for admission in &next.admissions {
            if admission.grant.nonce == grant.nonce {
                return if admission.endpoint == endpoint && !admission.used {
                    self.sync_directory()
                } else {
                    Err(StatusCode::CONFLICT)
                };
            }
            if admission.endpoint == endpoint && !admission.used {
                return Err(StatusCode::CONFLICT);
            }
        }
        if next.admissions.len() >= 256 {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
        next.admissions.push(Admission {
            grant,
            endpoint,
            used: false,
        });
        self.commit(&mut state, next)
    }

    #[cfg(test)]
    pub(crate) fn reserve(&self, message: Message<Signed>, now: u64) -> Reply {
        let grant = self.verify_grant(&message.body, now)?;
        self.reserve_grant(message.endpoint, grant, now)
    }

    fn admit(&self, endpoint: EndpointId, connection: ConnectionId, now: u64) -> Reply {
        let mut state = self.state.lock().unwrap();
        let permission = if state.saved.allows(endpoint) {
            Permission::Paired
        } else {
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
            self.commit(&mut state, next)?;
            Permission::Temporary(expires_at)
        };
        state.connections.insert(connection, (endpoint, permission));
        Ok(())
    }

    pub(crate) fn disconnect_revoked(&self, clients: &Clients, now: u64) {
        let mut state = self.state.lock().unwrap();
        state.reconcile(now);
        // iroh may still be between the access hook and connection registration.
        for (&id, &(endpoint, ref permission)) in &state.connections {
            if matches!(permission, Permission::Revoked) {
                clients.disconnect(endpoint, Some(id));
            }
        }
    }

    fn commit(&self, state: &mut State, next: Saved) -> Reply {
        storage(save(&self.path, &next))?;
        state.saved = next;
        self.sync_directory()
    }

    fn sync_directory(&self) -> Reply {
        storage(self.directory.sync_all().map_err(Into::into))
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
        match self.admit(request.endpoint_id(), request.connection_id(), now()) {
            Ok(()) => Access::Allow,
            Err(_) => Access::Deny { reason: None },
        }
    }

    fn on_disconnect(&self, _endpoint: EndpointId, connection: ConnectionId) {
        self.state.lock().unwrap().connections.remove(&connection);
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

        let backup = relay.path.with_extension("backup");
        fs::rename(&relay.path, &backup).unwrap();
        fs::create_dir(&relay.path).unwrap();
        assert_eq!(sync(&relay, 2, &[]), Err(StatusCode::INTERNAL_SERVER_ERROR));
        assert!(relay.admit(device, connection(device), 0).is_ok());
        fs::remove_dir(&relay.path).unwrap();
        fs::rename(&backup, &relay.path).unwrap();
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
            relay.state.lock().unwrap().connections[&joined_id].1,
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
            relay.state.lock().unwrap().connections[&conn].1,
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
}
