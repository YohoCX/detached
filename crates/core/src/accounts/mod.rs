pub mod store;
#[cfg(test)]
mod tests;

use std::fmt::Display;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{Error, Result};
use crate::forge;
use crate::git::runner::Cred;
use crate::said::{Denied, NO_TOKEN};
use crate::state::AppState;
use crate::types::{Account, AccountInput, HostAccount, VerifyResult};

const FILE: &str = "accounts.json";

pub fn load(dir: &Path) -> Result<Vec<Account>> {
    let of = |e: &dyn Display| Error::Other(format!("{FILE} cannot be read: {e}"));
    match std::fs::read(dir.join(FILE)) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| of(&e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(of(&e)),
    }
}

fn store(dir: &Path, accounts: &[Account]) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    crate::store::atomic(&dir.join(FILE), &serde_json::to_vec_pretty(accounts)?)
}

fn new_id() -> String {
    static N: AtomicU32 = AtomicU32::new(0);
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!(
        "acc-{:x}-{}",
        t.as_nanos(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

/// Uses the same normalization as account saving.
pub fn valid_base_url(url: &str) -> bool {
    https(url.trim().trim_end_matches('/')).is_some()
}

/// Creates or updates an account; a `None` token keeps the stored one.
pub fn save(state: &AppState, input: AccountInput) -> Result<Account> {
    let base_url = input.base_url.trim().trim_end_matches('/').to_string();
    if !valid_base_url(&base_url) {
        return Err(Error::Other("Base URL must start with https://".into()));
    }
    let _lock = state.accounts_lock.lock().unwrap();
    let mut accounts = load(&state.config_dir)?;
    if let Some(id) = &input.id
        && !accounts.iter().any(|a| a.id == *id)
    {
        return Err(Error::Other(format!("unknown account {id}")));
    }
    let token = input
        .token
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());
    let account = Account {
        id: input.id.unwrap_or_else(new_id),
        provider: input.provider,
        base_url,
        username: input.username.trim().to_string(),
        label: input.label.trim().to_string(),
    };
    match accounts.iter_mut().find(|a| a.id == account.id) {
        Some(a) => *a = account.clone(),
        None => accounts.push(account.clone()),
    }
    let write = || store(&state.config_dir, &accounts);
    match token {
        Some(token) => store::with_token(&*state.tokens, &account.id, Some(token), write)?,
        None => write()?,
    }
    state.settings_changed();
    Ok(account)
}

/// Saves the account once the service takes its token; git over https uses the name it answers with.
pub fn sign_in(state: &AppState, mut input: AccountInput) -> Result<Account> {
    let token = input.token.as_deref().map_or("", str::trim);
    if !token.is_empty() && valid_base_url(&input.base_url) {
        match forge::verify(&input.provider, input.base_url.trim(), token) {
            VerifyResult::Ok { user } => input.username = user,
            VerifyResult::Failed { status, error } => return Err(refused(status, error.into())),
        }
    }
    save(state, input)
}

/// Why a service did not let a token in.
pub(crate) fn refused(status: Option<u16>, error: String) -> Error {
    Error::Other(match status {
        Some(401 | 403) => format!("The service did not take this token: {error}"),
        _ => format!("The token could not be checked: {error}"),
    })
}

/// Deletes the account, its token and every repo override pointing at it.
pub fn remove(state: &AppState, id: &str) -> Result<()> {
    let _lock = state.accounts_lock.lock().unwrap();
    let accounts = load(&state.config_dir)?;
    let left: Vec<_> = accounts.iter().filter(|a| a.id != id).cloned().collect();
    store::with_token(&*state.tokens, id, None, || {
        store(&state.config_dir, &left)?;
        let forgotten = state.update(|s| {
            s.repo_accounts.retain(|_, a| a != id);
            s.forge_accounts.retain(|_, hosts| {
                hosts.retain(|_, a| a != id);
                !hosts.is_empty()
            });
            Ok(())
        });
        forgotten
            .inspect_err(|_| _ = store(&state.config_dir, &accounts))
            .map(drop)
    })
}

pub fn verify(state: &AppState, id: &str) -> Result<VerifyResult> {
    let account = load(&state.config_dir)?
        .into_iter()
        .find(|a| a.id == id)
        .ok_or_else(|| Error::Other(format!("unknown account {id}")))?;
    Ok(match state.tokens.get(id)? {
        Some(token) => forge::verify(&account.provider, &account.base_url, &token),
        None => VerifyResult::Failed {
            status: None,
            error: Denied::NoToken(NO_TOKEN.into()),
        },
    })
}

/// Remote names grouped by https host, with the account each host resolves to.
pub fn repo_accounts(state: &AppState, repo: &Path) -> Result<Vec<HostAccount>> {
    // Same URLs as `credentials` gets: `insteadOf` applied, push URLs included.
    let remotes = crate::git::remotes::remotes(&state.env(), repo)?;
    let accounts = load(&state.config_dir)?;
    let over = repo_override(state, repo);
    let mut hosts: Vec<HostAccount> = vec![];
    for (name, url) in &remotes {
        let Some((host, account, ambiguous, fits)) = resolve(&accounts, over.as_deref(), url)
        else {
            continue;
        };
        match hosts.iter_mut().find(|h| h.host == host) {
            Some(h) => {
                if !h.remotes.contains(name) {
                    h.remotes.push(name.clone());
                }
                if h.account_id.is_none() {
                    h.account_id = account.map(|a| a.id.clone());
                }
                h.ambiguous = h.account_id.is_none() && (h.ambiguous || ambiguous);
                for id in fits {
                    if !h.fits.contains(&id) {
                        h.fits.push(id);
                    }
                }
            }
            None => hosts.push(HostAccount {
                host,
                remotes: vec![name.clone()],
                account_id: account.map(|a| a.id.clone()),
                ambiguous,
                fits,
            }),
        }
    }
    Ok(hosts)
}

/// Credential arguments for the https remotes in `remote_urls` that have a matched account.
pub fn credentials(state: &AppState, repo: &Path, remote_urls: &[String]) -> Result<Option<Cred>> {
    let accounts = load(&state.config_dir)?;
    let over = repo_override(state, repo);
    let mut seen = vec![];
    let mut cred = Cred::default();
    for (host, account, _, _) in remote_urls
        .iter()
        .filter_map(|u| resolve(&accounts, over.as_deref(), u))
    {
        if seen.contains(&host) {
            continue;
        }
        seen.push(host.clone());
        let Some(account) = account else { continue };
        let Some(token) = state.tokens.get(&account.id)? else {
            continue;
        };
        let n = cred.env.len() / 2;
        let key = format!("credential.https://{host}.helper");
        cred.args.extend([
            "-c".into(),
            format!("{key}="),
            "-c".into(),
            format!(
                r#"{key}=!f() {{ test "$1" = get && printf "username=%s\npassword=%s\n" "$WB_USER_{n}" "$WB_TOKEN_{n}"; }}; f"#
            ),
        ]);
        cred.env
            .push((format!("WB_USER_{n}"), account.username.clone()));
        cred.env.push((format!("WB_TOKEN_{n}"), token));
    }
    Ok((!cred.args.is_empty()).then_some(cred))
}

fn repo_override(state: &AppState, repo: &Path) -> Option<String> {
    let s = state.settings.lock().unwrap();
    s.repo_accounts.get(repo.to_str()?).cloned()
}

/// A remote URL's host and path (`/group/app.git`). The host is lowercased and keeps its port for
/// https; for ssh it is the bare host name, before any `ssh -G` resolution.
#[derive(Debug, Clone, PartialEq)]
pub struct RemoteUrl {
    pub ssh: bool,
    pub host: String,
    pub path: String,
}

/// Parses https, `ssh://` and scp-style (`git@host:group/app.git`) URLs; None for anything else.
pub fn parse_remote(url: &str) -> Option<RemoteUrl> {
    let (ssh, authority, path) = if let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://").filter(|_| test_http(url)))
    {
        let (a, p) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        (false, a, p.to_string())
    } else if let Some(rest) = url.strip_prefix("ssh://") {
        let (a, p) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        (true, a, p.to_string())
    } else {
        // scp-style needs a colon before any slash, else it is a local path.
        let (a, p) = url.split_once(':')?;
        let drive = a.len() == 1 && p.starts_with(['/', '\\']);
        if a.contains('/') || url.contains("://") || drive {
            return None;
        }
        (true, a, format!("/{p}"))
    };
    let mut host = authority.rsplit('@').next()?.to_ascii_lowercase();
    if ssh && let Some((h, _port)) = host.rsplit_once(':') {
        host = h.to_string();
    }
    (!host.is_empty()).then(|| RemoteUrl {
        ssh,
        host,
        path: path.trim_end_matches('/').to_string(),
    })
}

/// `http://127.0.0.1…` or `http://localhost…`: taken as https only in tests and e2e, for local fakes.
pub fn test_http(url: &str) -> bool {
    cfg!(any(test, feature = "e2e"))
        && url
            .strip_prefix("http://")
            .and_then(|r| r.split([':', '/']).next())
            .is_some_and(|h| h == "127.0.0.1" || h == "localhost")
}

/// An account fits an https remote on host and base-path prefix, an ssh remote on host name alone.
pub fn fits(account: &Account, remote: &RemoteUrl) -> bool {
    let Some(base) = parse_remote(&account.base_url).filter(|b| !b.ssh) else {
        return false;
    };
    if remote.ssh {
        return base.host.split(':').next() == Some(remote.host.as_str());
    }
    base.host == remote.host
        && remote
            .path
            .strip_prefix(&base.path)
            .is_some_and(|r| r.is_empty() || r.starts_with('/'))
}

fn https(url: &str) -> Option<(String, String)> {
    parse_remote(url)
        .filter(|r| !r.ssh)
        .map(|r| (r.host, r.path))
}

/// The https host of `url`, its account (override first, else the only fitting one) and
/// whether several accounts fit with no override.
fn resolve<'a>(
    accounts: &'a [Account],
    over: Option<&str>,
    url: &str,
) -> Option<(String, Option<&'a Account>, bool, Vec<String>)> {
    let remote = parse_remote(url).filter(|r| !r.ssh)?;
    let fits: Vec<&Account> = accounts.iter().filter(|a| fits(a, &remote)).collect();
    let account = match fits.iter().find(|a| Some(a.id.as_str()) == over) {
        Some(a) => Some(*a),
        None if fits.len() == 1 => Some(fits[0]),
        None => None,
    };
    let ids = fits.iter().map(|a| a.id.clone()).collect();
    Some((
        remote.host,
        account,
        account.is_none() && fits.len() > 1,
        ids,
    ))
}
