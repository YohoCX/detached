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
            relay.url.host_str() == Some(domain),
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

pub(crate) async fn sync(
    endpoint: Endpoint,
    http: reqwest::Client,
    mut updates: watch::Receiver<Option<Sync>>,
    synced: watch::Sender<BTreeMap<EndpointId, u64>>,
) {
    let mut home = endpoint.home_relay_status();
    loop {
        let current = updates.borrow_and_update().clone();
        let mut retry = Duration::from_secs(30);
        if let Some(current) = current.filter(|current| !current.relays.is_empty()) {
            let (endpoint, http, roster, synced) = (&endpoint, &http, &current.roster, &synced);
            let pushes = current.relays.iter().map(|relay| async move {
                let signed = Signed::sign(
                    endpoint.secret_key(),
                    relay.id,
                    ALLOWLIST_DOMAIN,
                    AllowlistRequest::Sync(roster.clone()),
                )?;
                post(http, relay, ALLOWLIST_PATH, &signed).await?;
                synced.send_modify(|map| {
                    map.entry(relay.id)
                        .and_modify(|rev| *rev = (*rev).max(roster.revision))
                        .or_insert(roster.revision);
                });
                Ok::<_, anyhow::Error>(())
            });
            if join_all(pushes).await.iter().any(Result::is_err) {
                retry = Duration::from_secs(3);
            }
        }
        let closed = tokio::select! {
            change = updates.changed() => change.is_err(),
            change = home.updated() => change.is_err(),
            _ = tokio::time::sleep(retry) => false,
            _ = endpoint.closed() => true,
        };
        if closed {
            break;
        }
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
