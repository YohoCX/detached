use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::accounts::{self, RemoteUrl};
use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::runner::{Kind, Opts, out, run};
use crate::settings::{Settings, kept};
use crate::state::AppState;
use crate::types::{Account, ForgeHosts, HostAccount, Project};

#[derive(Debug, Clone)]
pub struct Remote {
    pub name: String,
    /// Host after `ssh -G`.
    pub url: RemoteUrl,
    pub account: Option<Account>,
    /// Several accounts fit and none is chosen.
    pub ambiguous: bool,
}

impl Remote {
    /// The project on the account's host, the base URL's sub-path stripped.
    pub fn project(&self) -> Result<Project> {
        let host = &self.url.host;
        let a = match (&self.account, self.ambiguous) {
            (Some(a), _) => a,
            (None, true) => {
                return Err(Error::Other(format!(
                    "Several accounts fit {host}; choose one in Settings"
                )));
            }
            (None, false) => {
                return Err(Error::Other(format!(
                    "No account for {host}; add one in Settings"
                )));
            }
        };
        let base = accounts::parse_remote(&a.base_url)
            .ok_or_else(|| Error::Other(format!("bad base URL {}", a.base_url)))?;
        let mut path = self.url.path.as_str();
        if !self.url.ssh {
            path = path.strip_prefix(&base.path).unwrap_or(path);
        }
        let path = path.trim_matches('/');
        Ok(Project {
            host: base.host,
            path: path.strip_suffix(".git").unwrap_or(path).into(),
        })
    }
}

fn ssh_host(env: &Env, host: &str) -> Option<String> {
    let ssh = crate::env::which("ssh", &env.path)?;
    let mut cmd = Command::new(ssh);
    crate::os::group(&mut cmd)
        .args(["-G", "--", host])
        .env("PATH", &env.path)
        .stdin(Stdio::null());
    let o = crate::proc::probe_output(&mut cmd, Duration::from_secs(3)).ok()?;
    if !o.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&o.stdout);
    let h = text.lines().find_map(|l| l.strip_prefix("hostname "))?;
    Some(h.trim().to_ascii_lowercase())
}

/// A remote URL as the forge sees it: ssh aliases resolved, `ssh.github.com` as `github.com`.
pub fn resolve_url(env: &Env, url: &str) -> Option<RemoteUrl> {
    let mut u = accounts::parse_remote(url)?;
    if u.ssh
        && let Some(h) = ssh_host(env, &u.host)
    {
        u.host = h;
    }
    if u.host == "ssh.github.com" {
        u.host = "github.com".into();
    }
    Some(u)
}

/// The repo's forge account for the host, else the only fitting one, else the repo's git
/// credential account when it fits; with none, whether several fit.
pub fn account(
    s: &Settings,
    accounts: &[Account],
    repo: &str,
    url: &RemoteUrl,
) -> (Option<Account>, bool) {
    let repo = Path::new(repo);
    let chosen = kept(&s.forge_accounts, repo).find_map(|h| h.get(&url.host));
    if let Some(a) = chosen.and_then(|id| accounts.iter().find(|a| a.id == *id)) {
        return (Some(a.clone()), false);
    }
    let fit: Vec<&Account> = accounts.iter().filter(|a| accounts::fits(a, url)).collect();
    let m1 = kept(&s.repo_accounts, repo).next();
    match fit.iter().find(|a| fit.len() == 1 || Some(&a.id) == m1) {
        Some(a) => (Some((*a).clone()), false),
        None => (None, fit.len() > 1),
    }
}

/// The repo's remotes that name a forge project, by their fetch URL.
pub fn remotes(state: &AppState, repo: &Path) -> Result<Vec<Remote>> {
    let all = crate::git::remotes::remotes(&state.env(), repo)?;
    with_accounts(state, repo, all)
}

fn with_accounts(state: &AppState, repo: &Path, all: Vec<(String, String)>) -> Result<Vec<Remote>> {
    let env = state.env();
    let accounts = accounts::load(&state.config_dir)?;
    let settings = state.get_settings();
    let key = repo.to_str().unwrap_or_default();
    let mut v: Vec<Remote> = vec![];
    let mut seen = vec![];
    for (name, url) in all {
        if seen.contains(&name) {
            continue;
        }
        seen.push(name.clone());
        if let Some(url) = resolve_url(&env, &url) {
            let (account, ambiguous) = account(&settings, &accounts, key, &url);
            v.push(Remote {
                name,
                url,
                account,
                ambiguous,
            });
        }
    }
    Ok(v)
}

/// The saved MR remote while it exists, else `origin`, else the only remote.
pub fn mr_remote(s: &Settings, repo: &str, names: &[&str]) -> Option<String> {
    let saved = kept(&s.mr_remotes, Path::new(repo))
        .next()
        .map(String::as_str);
    saved
        .filter(|r| names.contains(r))
        .or(names.contains(&"origin").then_some("origin"))
        .or((names.len() == 1).then(|| names[0]))
        .map(String::from)
}

fn mr_name(state: &AppState, repo: &Path, all: &[(String, String)]) -> Option<String> {
    let mut names: Vec<&str> = all.iter().map(|(n, _)| n.as_str()).collect();
    names.dedup();
    let key = repo.to_str().unwrap_or_default();
    mr_remote(&state.get_settings(), key, &names)
}

pub fn hosts(state: &AppState, repo: &Path) -> Result<ForgeHosts> {
    let all = crate::git::remotes::remotes(&state.env(), repo)?;
    let mr_remote = mr_name(state, repo, &all);
    let mut hosts: Vec<HostAccount> = vec![];
    for r in with_accounts(state, repo, all)? {
        match hosts.iter_mut().find(|h| h.host == r.url.host) {
            Some(h) => h.remotes.push(r.name),
            None => hosts.push(HostAccount {
                host: r.url.host,
                remotes: vec![r.name],
                account_id: r.account.map(|a| a.id),
                ambiguous: r.ambiguous,
                fits: None,
            }),
        }
    }
    Ok(ForgeHosts { hosts, mr_remote })
}

/// The remote holding the repo's MRs.
pub fn mr(state: &AppState, repo: &Path) -> Result<Remote> {
    let all = crate::git::remotes::remotes(&state.env(), repo)?;
    let name = mr_name(state, repo, &all)
        .ok_or_else(|| Error::Other("No MR remote; choose one in Settings".into()))?;
    with_accounts(state, repo, all)?
        .into_iter()
        .find(|r| r.name == name)
        .ok_or_else(|| Error::Other(format!("Remote {name} is not on a forge")))
}

/// A branch of a remote.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub remote: String,
    pub branch: String,
    /// The remote-tracking ref's SHA, when it exists.
    pub sha: Option<String>,
}

fn known(env: &Env, repo: &Path, (remote, branch): (String, String)) -> Result<Source> {
    let tracking = format!("refs/remotes/{remote}/{branch}^{{commit}}");
    let args = ["rev-parse", "-q", "--verify", &tracking];
    let sha = run(env, repo, &args, Kind::Read, Opts::default())?;
    Ok(Source {
        remote,
        branch,
        sha: Some(sha.text().trim().to_string()).filter(|s| !s.is_empty()),
    })
}

/// The remote and branch that `reference` is pushed to, none where no remote is chosen for it, and those it follows.
/// Only a push refspec sends it under another name than its own: what it follows may be a branch of many.
pub(super) fn places(
    env: &Env,
    repo: &Path,
    reference: &str,
) -> Result<[Option<(String, String)>; 2]> {
    let fmt = concat!(
        "--format=%(refname)%00%(push:remotename)%00%(push:remoteref)",
        "%00%(upstream:remotename)%00%(upstream:remoteref)"
    );
    let lines = out(env, repo, &["for-each-ref", fmt, reference], Kind::Read)?;
    let fields = lines.lines().find_map(|line| {
        let f: Vec<&str> = line.split('\0').collect();
        (f.len() == 5 && f[0] == reference).then_some(f)
    });
    let Some(f) = fields else {
        return Ok([None, None]);
    };
    let at = |remote: &str, branch: &str| {
        let branch = branch.strip_prefix("refs/heads/")?;
        (!matches!(remote, "" | ".")).then(|| (remote.to_string(), branch.to_string()))
    };
    let to = if f[2].is_empty() { reference } else { f[2] };
    Ok([at(f[1], to), at(f[3], f[4])])
}

/// Where the branch `reference` is pushed.
pub(crate) fn pushes_to(env: &Env, repo: &Path, reference: &str) -> Result<Option<Source>> {
    let [push, _] = places(env, repo, reference)?;
    push.map(|at| known(env, repo, at)).transpose()
}

pub(super) fn head(env: &Env, repo: &Path) -> Result<Option<String>> {
    let args = ["symbolic-ref", "-q", "HEAD"];
    let head = run(env, repo, &args, Kind::Read, Opts::default())?;
    Ok(Some(head.text().trim().to_string()).filter(|head| !head.is_empty()))
}

/// The current branch on its forge, to read of it.
pub fn source(env: &Env, repo: &Path) -> Result<Option<Source>> {
    let head = head(env, repo)?;
    head.map_or(Ok(None), |head| source_ref(env, repo, &head))
}

/// Where `reference` is pushed, or what it follows on that remote while nothing is there under its own name.
pub(super) fn source_ref(env: &Env, repo: &Path, reference: &str) -> Result<Option<Source>> {
    let [push, follows] = places(env, repo, reference)?;
    let Some(push) = push else { return Ok(None) };
    let follows = follows.filter(|f| f.0 == push.0 && *f != push);
    let push = known(env, repo, push)?;
    match follows {
        Some(at) if push.sha.is_none() => known(env, repo, at).map(Some),
        _ => Ok(Some(push)),
    }
}
