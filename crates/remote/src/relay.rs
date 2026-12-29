use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use detached_server::{
    ADMISSION_DOMAIN, ADMISSION_PATH, ALLOWLIST_DOMAIN, ALLOWLIST_PATH, AllowlistRequest,
    CLOCK_SKEW_SECONDS, ENROLL_DOMAIN, ENROLL_PATH, Enroll, GRANT_DOMAIN, Grant, IDENTITY_PATH,
    INVITE_SECONDS, Identity, Signed, parse_enrollment_code,
};
use futures::future::join_all;
use iroh::{Endpoint, EndpointId, RelayConfig, RelayMap, RelayMode, RelayUrl, SecretKey, Watcher};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::Link;

pub use detached_server::Snapshot as Roster;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnedRelay {
    pub url: RelayUrl,
    pub id: EndpointId,
}

/// The last answer of an own relay to a device-list sync.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RelaySync {
    Ok,
    /// 403: the relay does not recognise this computer as its host any more.
    UnknownHost,
    /// 409: the relay has a newer revision of the list.
    Conflict,
    /// Any other HTTP status or transport failure.
    Failed(String),
}

impl RelaySync {
    pub fn error(&self) -> Option<String> {
        match self {
            Self::Ok => None,
            Self::UnknownHost => {
                Some("It does not know this computer any more, add it again".into())
            }
            Self::Conflict => Some("It has a newer list of devices".into()),
            Self::Failed(error) => Some(format!("Could not update its list of devices: {error}")),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Relays {
    pub public: bool,
    pub owned: Vec<OwnedRelay>,
}

impl Default for Relays {
    fn default() -> Self {
        Self {
            public: true,
            owned: Vec::new(),
        }
    }
}

impl Relays {
    pub fn urls(&self) -> Result<Vec<RelayUrl>> {
        Ok(self.map()?.urls())
    }

    pub(crate) fn map(&self) -> Result<RelayMap> {
        let map = if self.public {
            RelayMode::Default.relay_map()
        } else {
            RelayMap::empty()
        };
        for relay in &self.owned {
            route(&relay.url, ALLOWLIST_PATH)?;
            map.insert(
                relay.url.clone(),
                Arc::new(RelayConfig::from(relay.url.clone())),
            );
        }
        Ok(map)
    }
}

impl Link {
    pub async fn relay_identity(&self, url: RelayUrl) -> Result<Identity> {
        let http = self.http().clone();
        self.spawn(async move {
            let identity: Identity = http
                .get(route(&url, IDENTITY_PATH)?)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            Ok(Identity::new(identity.relay))
        })
        .await
    }

    pub async fn enroll(&self, relay: OwnedRelay, code: &str) -> Result<()> {
        let (domain, code) =
            parse_enrollment_code(code).context("Invalid relay enrollment code")?;
        ensure!(
            same_domain(&relay.url, domain),
            "Relay domain does not match the code"
        );
        let proof = Enroll::new(&code, relay.id, self.id());
        let signed = Signed::sign(self.key(), relay.id, ENROLL_DOMAIN, proof)?;
        let http = self.http().clone();
        self.spawn(async move { post(&http, &relay, ENROLL_PATH, &signed).await })
            .await
    }

    pub fn grant(
        &self,
        relay: &OwnedRelay,
        revision: u64,
        expires_at: SystemTime,
    ) -> Result<Signed> {
        let expires_at = expires_at.duration_since(UNIX_EPOCH)?.as_secs();
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        ensure!(
            expires_at > now && expires_at <= now + INVITE_SECONDS + CLOCK_SKEW_SECONDS,
            "Relay admission must expire within five minutes"
        );
        Ok(Signed::sign(
            self.key(),
            relay.id,
            GRANT_DOMAIN,
            Grant {
                nonce: SecretKey::generate().to_bytes(),
                revision,
                expires_at: expires_at.min(now + INVITE_SECONDS),
            },
        )?)
    }

    pub async fn admit(&self, relay: OwnedRelay, host: EndpointId, grant: Signed) -> Result<()> {
        ensure!(
            grant
                .verify::<Grant>(relay.id, GRANT_DOMAIN)
                .is_some_and(|grant| grant.endpoint == host),
            "Invalid relay admission grant"
        );
        let signed = Signed::sign(self.key(), relay.id, ADMISSION_DOMAIN, grant)?;
        let http = self.http().clone();
        self.spawn(async move { post(&http, &relay, ADMISSION_PATH, &signed).await })
            .await
    }

    pub fn sync_roster(&self, relays: Vec<OwnedRelay>, roster: Roster) {
        self.watch_roster(Sync { relays, roster }, false);
    }

    pub async fn sync_roster_now(&self, relays: Vec<OwnedRelay>, roster: Roster) -> Result<()> {
        if relays.is_empty() {
            return Ok(());
        }
        let need: Vec<EndpointId> = relays.iter().map(|relay| relay.id).collect();
        let target = roster.revision;
        let done = move |synced: &BTreeMap<EndpointId, u64>| {
            need.iter()
                .all(|id| synced.get(id).is_some_and(|&rev| rev >= target))
        };
        if done(&self.synced_revisions().borrow()) {
            return Ok(());
        }
        let mut rx = self.synced_revisions().subscribe();
        self.watch_roster(Sync { relays, roster }, true);
        self.spawn(async move {
            tokio::time::timeout(crate::link::DIAL, rx.wait_for(done))
                .await
                .context("Own relay did not confirm the device list in time")??;
            Ok(())
        })
        .await
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Sync {
    relays: Vec<OwnedRelay>,
    pub(crate) roster: Roster,
}

const SYNC_OK: Duration = Duration::from_secs(30);
const SYNC_RETRY: Duration = Duration::from_secs(3);
const SYNC_RETRY_MAX: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SyncWait {
    Ok,
    Retry,
    Refused,
}

fn next_sync_delay(wait: SyncWait, backoff: &mut Duration) -> Duration {
    match wait {
        SyncWait::Ok => {
            *backoff = SYNC_RETRY;
            SYNC_OK
        }
        SyncWait::Retry => {
            let delay = *backoff;
            *backoff = (*backoff * 2).min(SYNC_RETRY_MAX);
            delay
        }
        SyncWait::Refused => {
            *backoff = SYNC_RETRY_MAX;
            SYNC_RETRY_MAX
        }
    }
}

pub(crate) async fn sync(
    endpoint: Endpoint,
    http: reqwest::Client,
    mut updates: watch::Receiver<Option<Sync>>,
    status: watch::Sender<BTreeMap<RelayUrl, RelaySync>>,
    synced: watch::Sender<BTreeMap<EndpointId, u64>>,
) {
    let mut home = endpoint.home_relay_status();
    let mut backoff = SYNC_RETRY;
    loop {
        let current = updates.borrow_and_update().clone();
        let mut wait = SyncWait::Ok;
        let mut results = BTreeMap::new();
        if let Some(current) = current.filter(|current| !current.relays.is_empty()) {
            let (endpoint, http, roster, synced) = (&endpoint, &http, &current.roster, &synced);
            let pushes = current.relays.iter().map(|relay| async move {
                let outcome = push_allowlist(http, endpoint.secret_key(), relay, roster).await;
                if outcome == RelaySync::Ok {
                    synced.send_modify(|map| {
                        map.entry(relay.id)
                            .and_modify(|rev| *rev = (*rev).max(roster.revision))
                            .or_insert(roster.revision);
                    });
                }
                (relay.url.clone(), outcome)
            });
            for (url, outcome) in join_all(pushes).await {
                match &outcome {
                    RelaySync::Ok => {}
                    RelaySync::Failed(_) => wait = SyncWait::Retry,
                    RelaySync::UnknownHost | RelaySync::Conflict => {
                        if wait == SyncWait::Ok {
                            wait = SyncWait::Refused;
                        }
                    }
                }
                results.insert(url, outcome);
            }
        }
        status.send_if_modified(|saved| {
            if *saved == results {
                return false;
            }
            *saved = results;
            true
        });
        let delay = next_sync_delay(wait, &mut backoff);
        let reset = tokio::select! {
            change = updates.changed() => {
                if change.is_err() {
                    break;
                }
                true
            }
            change = home.updated() => {
                if change.is_err() {
                    break;
                }
                true
            }
            _ = tokio::time::sleep(delay) => false,
            _ = endpoint.closed() => break,
        };
        if reset {
            backoff = SYNC_RETRY;
        }
    }
}

async fn push_allowlist(
    http: &reqwest::Client,
    key: &SecretKey,
    relay: &OwnedRelay,
    roster: &Roster,
) -> RelaySync {
    let signed = match Signed::sign(
        key,
        relay.id,
        ALLOWLIST_DOMAIN,
        AllowlistRequest::Sync(roster.clone()),
    ) {
        Ok(signed) => signed,
        Err(e) => return RelaySync::Failed(e.to_string()),
    };
    let url = match route(&relay.url, ALLOWLIST_PATH) {
        Ok(url) => url,
        Err(e) => return RelaySync::Failed(e.to_string()),
    };
    let response = match http.post(url).json(&signed).send().await {
        Ok(response) => response,
        Err(e) => return RelaySync::Failed(e.to_string()),
    };
    match response.status() {
        reqwest::StatusCode::NO_CONTENT => RelaySync::Ok,
        reqwest::StatusCode::FORBIDDEN => RelaySync::UnknownHost,
        reqwest::StatusCode::CONFLICT => RelaySync::Conflict,
        status => RelaySync::Failed(format!("Unexpected relay response ({status})")),
    }
}

async fn post(http: &reqwest::Client, relay: &OwnedRelay, path: &str, body: &Signed) -> Result<()> {
    let response = http
        .post(route(&relay.url, path)?)
        .json(body)
        .send()
        .await?;
    let status = response.error_for_status()?.status();
    ensure!(
        status == reqwest::StatusCode::NO_CONTENT,
        "Unexpected relay response ({status})"
    );
    Ok(())
}

fn same_domain(url: &RelayUrl, domain: &str) -> bool {
    url.host_str()
        .is_some_and(|host| host.eq_ignore_ascii_case(domain))
}

fn route(url: &RelayUrl, path: &str) -> Result<reqwest::Url> {
    ensure!(
        url.scheme() == "https"
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "Own relay must have an HTTPS address"
    );
    Ok(url.join(path)?)
}

pub(crate) fn http(tls: rustls::ClientConfig) -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(3))
        .tls_backend_preconfigured(tls)
        .build()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_backoff_doubles_to_cap_and_resets_on_success() {
        let mut backoff = SYNC_RETRY;
        let delays: Vec<_> = (0..6)
            .map(|_| next_sync_delay(SyncWait::Retry, &mut backoff))
            .collect();
        assert_eq!(delays, [3, 6, 12, 24, 48, 60].map(Duration::from_secs));
        assert_eq!(next_sync_delay(SyncWait::Ok, &mut backoff), SYNC_OK);
        assert_eq!(next_sync_delay(SyncWait::Retry, &mut backoff), SYNC_RETRY);
        assert_eq!(
            next_sync_delay(SyncWait::Refused, &mut backoff),
            SYNC_RETRY_MAX
        );
    }

    #[test]
    fn enroll_domain_check_ignores_ascii_case() {
        let url: RelayUrl = "https://Relay.Example.TEST".parse().unwrap();
        assert!(same_domain(&url, "Relay.Example.TEST"));
        assert!(same_domain(&url, "relay.example.test"));
        assert!(!same_domain(&url, "other.example.test"));
    }
}
