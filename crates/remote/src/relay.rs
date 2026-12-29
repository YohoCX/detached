use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use detached_server::{
    ADMISSION_DOMAIN, ADMISSION_PATH, ALLOWLIST_DOMAIN, ALLOWLIST_PATH, AllowlistRequest,
    ENROLL_DOMAIN, ENROLL_PATH, Enroll, GRANT_DOMAIN, Grant, IDENTITY_PATH, INVITE_SECONDS,
    Identity, Signed, parse_enrollment_code,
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
            expires_at > now && expires_at <= now + INVITE_SECONDS,
            "Relay admission must expire within five minutes"
        );
        Ok(Signed::sign(
            self.key(),
            relay.id,
            GRANT_DOMAIN,
            Grant {
                nonce: SecretKey::generate().to_bytes(),
                revision,
                expires_at,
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
        self.watch_roster(Sync { relays, roster });
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Sync {
    relays: Vec<OwnedRelay>,
    roster: Roster,
}

const SYNC_OK: Duration = Duration::from_secs(30);
const SYNC_RETRY: Duration = Duration::from_secs(3);
const SYNC_RETRY_MAX: Duration = Duration::from_secs(60);

fn next_sync_delay(ok: bool, backoff: &mut Duration) -> Duration {
    if ok {
        *backoff = SYNC_RETRY;
        SYNC_OK
    } else {
        let delay = *backoff;
        *backoff = (*backoff * 2).min(SYNC_RETRY_MAX);
        delay
    }
}

pub(crate) async fn sync(
    endpoint: Endpoint,
    http: reqwest::Client,
    mut updates: watch::Receiver<Option<Sync>>,
) {
    let mut home = endpoint.home_relay_status();
    let mut backoff = SYNC_RETRY;
    loop {
        let current = updates.borrow_and_update().clone();
        let mut failed = false;
        if let Some(current) = current.filter(|current| !current.relays.is_empty()) {
            let pushes = current.relays.iter().map(|relay| async {
                let signed = Signed::sign(
                    endpoint.secret_key(),
                    relay.id,
                    ALLOWLIST_DOMAIN,
                    AllowlistRequest::Sync(current.roster.clone()),
                )?;
                post(&http, relay, ALLOWLIST_PATH, &signed).await
            });
            failed = join_all(pushes).await.iter().any(Result::is_err);
        }
        let delay = next_sync_delay(!failed, &mut backoff);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_backoff_doubles_to_cap_and_resets_on_success() {
        let mut backoff = SYNC_RETRY;
        let delays: Vec<_> = (0..6)
            .map(|_| next_sync_delay(false, &mut backoff))
            .collect();
        assert_eq!(delays, [3, 6, 12, 24, 48, 60].map(Duration::from_secs));
        assert_eq!(next_sync_delay(true, &mut backoff), SYNC_OK);
        assert_eq!(next_sync_delay(false, &mut backoff), SYNC_RETRY);
    }
}
