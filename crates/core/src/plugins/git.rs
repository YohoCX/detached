use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{
    MAX, Plugin, Scope, Source, State, entry, home, inside, install_from, manifest, other, plugin,
    replace_from, root,
};
use crate::error::{Error, Result};
use crate::git::runner::{self, Cred, Kind, Opts};
use crate::state::{AppState, Cancel};
use crate::store::{self, Files};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitSource {
    pub url: String,
    pub rev: String,
    pub commit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subdir: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SectionDiff {
    #[serde(default)]
    pub added: Vec<String>,
    #[serde(default)]
    pub removed: Vec<String>,
    #[serde(default)]
    pub changed: Vec<String>,
}

impl SectionDiff {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestDiff {
    pub old_version: String,
    pub new_version: String,
    pub commands: SectionDiff,
    pub secrets: SectionDiff,
    pub hooks: SectionDiff,
    pub mcp: SectionDiff,
    pub skills: SectionDiff,
}

impl ManifestDiff {
    pub fn is_empty(&self) -> bool {
        self.old_version == self.new_version
            && self.commands.is_empty()
            && self.secrets.is_empty()
            && self.hooks.is_empty()
            && self.mcp.is_empty()
            && self.skills.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitUpdate {
    pub current_rev: String,
    pub current_commit: String,
    pub next_rev: String,
    pub next_commit: String,
    pub files_changed: bool,
    pub diff: ManifestDiff,
}

struct Checkout {
    _tmp: tempfile::TempDir,
    dir: PathBuf,
    commit: String,
}

pub struct GitCheckout {
    _tmp: tempfile::TempDir,
    src: PathBuf,
    source: GitSource,
}

impl GitCheckout {
    pub fn install(self, state: &AppState, scope: &Scope) -> Result<Plugin> {
        install_from(state, &self.src, scope, Source::Git(self.source))
    }

    pub fn replace(self, state: &AppState, p: &Plugin) -> Result<Plugin> {
        replace_from(state, p, &self.src, Source::Git(self.source))?;
        Ok(plugin(
            state,
            &p.scope,
            &root(state, &p.scope)?,
            &p.manifest.id,
        ))
    }
}

pub fn fetch_git(
    state: &AppState,
    url: &str,
    rev: &str,
    subdir: Option<&str>,
    cancel: &Cancel,
) -> Result<GitCheckout> {
    let url = crate::git::arg(url.trim())?;
    let rev = crate::git::arg(rev.trim())?;
    let sub = clean_subdir(subdir)?;
    let checkout = fetch_repo(state, url, rev, cancel)?;
    let src = resolve_subdir(&checkout.dir, sub.as_ref().map(|(p, _)| p.as_path()))?;
    Ok(GitCheckout {
        _tmp: checkout._tmp,
        src,
        source: GitSource {
            url: url.into(),
            rev: rev.into(),
            commit: checkout.commit,
            subdir: sub.map(|(_, s)| s),
        },
    })
}

/// Shallow-fetches `url` at `rev` (tag, branch, or full SHA) with hooks off and no submodules,
/// validates and copies the plugin folder (or `subdir`) into `scope`, off.
pub fn install_git(
    state: &AppState,
    url: &str,
    rev: &str,
    subdir: Option<&str>,
    scope: &Scope,
    cancel: &Cancel,
) -> Result<Plugin> {
    fetch_git(state, url, rev, subdir, cancel)?.install(state, scope)
}

/// Checks the remote for a newer tag (or branch head if installed from a branch) and diffs
/// `plugin.toml` and skills without changing installed files.
pub fn check_git_update(
    state: &AppState,
    p: &Plugin,
    cancel: &Cancel,
) -> Result<Option<GitUpdate>> {
    let git = git_source(state, p)?;
    let (branches, tags) = ls_remote(state, &git.url, cancel)?;
    let (next_rev, fetch_ref, target_commit) = pick_target(&git, &branches, &tags)?;
    if target_commit == git.commit {
        return Ok(None);
    }
    let sub = clean_subdir(git.subdir.as_deref())?;
    let checkout = fetch_repo(state, &git.url, &fetch_ref, cancel)?;
    if checkout.commit == git.commit {
        return Ok(None);
    }
    let src = resolve_subdir(&checkout.dir, sub.as_ref().map(|(p, _)| p.as_path()))?;
    let (new_files, new_links) = store::read_capped(&src, MAX)?;
    if manifest(&new_files, &new_links)?.id != p.manifest.id {
        return Err(other(format!("Expected plugin {}", p.manifest.id)));
    }
    let files_changed = store::hash(&new_files, &new_links) != p.hash;
    // A broken install diffs against nothing, so its update can still repair it.
    let old_files = match p.state {
        State::Broken(_) => Files::new(),
        _ => store::read_capped(&home(state, p)?, MAX)?.0,
    };
    let diff = diff_plugin(&old_files, &new_files)?;
    Ok(Some(GitUpdate {
        current_rev: git.rev,
        current_commit: git.commit,
        next_rev,
        next_commit: checkout.commit,
        files_changed,
        diff,
    }))
}

pub fn fetch_git_update(
    state: &AppState,
    p: &Plugin,
    rev: &str,
    expected_commit: Option<&str>,
    cancel: &Cancel,
) -> Result<GitCheckout> {
    let git = git_source(state, p)?;
    let rev = crate::git::arg(rev.trim())?;
    let sub = clean_subdir(git.subdir.as_deref())?;
    let checkout = fetch_update_ref(state, &git.url, rev, expected_commit, cancel)?;
    if let Some(want) = expected_commit
        && checkout.commit != want
    {
        return Err(other(format!(
            "Remote ref {rev} moved since check; check again."
        )));
    }
    let src = resolve_subdir(&checkout.dir, sub.as_ref().map(|(p, _)| p.as_path()))?;
    Ok(GitCheckout {
        _tmp: checkout._tmp,
        src,
        source: GitSource {
            url: git.url,
            rev: rev.into(),
            commit: checkout.commit,
            subdir: sub.map(|(_, s)| s),
        },
    })
}

/// Copies the fetched files at `rev` over `p`, keeping the old consent hash so `p` awaits review.
pub fn update_git(
    state: &AppState,
    p: &Plugin,
    rev: &str,
    expected_commit: Option<&str>,
    cancel: &Cancel,
) -> Result<Plugin> {
    fetch_git_update(state, p, rev, expected_commit, cancel)?.replace(state, p)
}

fn fetch_update_ref(
    state: &AppState,
    url: &str,
    rev: &str,
    expected_commit: Option<&str>,
    cancel: &Cancel,
) -> Result<Checkout> {
    let first = fetch_repo(state, url, rev, cancel);
    let try_qualified = !rev.starts_with("refs/")
        && !is_full_sha(rev)
        && match &first {
            Ok(c) => expected_commit.is_some_and(|want| c.commit != want),
            Err(Error::Git { stderr, .. }) => {
                stderr.contains("matches more than one") || stderr.contains("ambiguous")
            }
            Err(_) => false,
        };
    if !try_qualified {
        return first;
    }
    // A bare name can match both a branch and a tag on the remote; try qualified refs.
    for prefix in ["refs/tags/", "refs/heads/"] {
        match fetch_repo(state, url, &format!("{prefix}{rev}"), cancel) {
            Ok(c) if expected_commit.is_none_or(|want| c.commit == want) => return Ok(c),
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            _ => {}
        }
    }
    first
}

fn git_source(state: &AppState, p: &Plugin) -> Result<GitSource> {
    match entry(state, &p.scope, &p.manifest.id).source {
        Some(Source::Git(git)) => Ok(git),
        _ => Err(other(format!(
            "{} was not installed from Git",
            p.manifest.id
        ))),
    }
}

fn clean_subdir(subdir: Option<&str>) -> Result<Option<(PathBuf, String)>> {
    let Some(raw) = subdir.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let rel = inside(raw)?;
    if rel.as_os_str().is_empty() {
        return Ok(None);
    }
    let norm = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/");
    Ok(Some((rel, norm)))
}

fn resolve_subdir(checkout: &Path, sub: Option<&Path>) -> Result<PathBuf> {
    let root = checkout.canonicalize()?;
    let Some(sub) = sub else {
        return Ok(root);
    };
    let target = checkout.join(sub);
    if !target.is_dir() {
        return Err(other(format!(
            "Subfolder {} was not found in the repository",
            sub.display()
        )));
    }
    let canon = target.canonicalize()?;
    if !canon.starts_with(&root) {
        return Err(other(format!(
            "Subfolder {} leaves the repository",
            sub.display()
        )));
    }
    Ok(canon)
}

fn safe_args(hooks: &Path) -> Vec<String> {
    vec![
        "-c".into(),
        format!("core.hooksPath={}", hooks.display()),
        "-c".into(),
        "submodule.recurse=false".into(),
        "-c".into(),
        "core.fsmonitor=false".into(),
    ]
}

fn safe_cred(hooks: &Path) -> Cred {
    Cred {
        args: safe_args(hooks),
        env: Vec::new(),
    }
}

fn network_cred(state: &AppState, repo: &Path, hooks: &Path, url: &str) -> Result<Cred> {
    let mut cred =
        crate::accounts::credentials(state, repo, &[url.to_string()])?.unwrap_or_default();
    cred.args.extend(safe_args(hooks));
    Ok(cred)
}

fn sha_want_rejected(stderr: &str) -> bool {
    let s = stderr.to_ascii_lowercase();
    s.contains("couldn't find remote ref")
        || s.contains("unadvertised object")
        || s.contains("not our ref")
        || (s.contains("want ") && s.contains("not valid"))
}

fn fetch_repo(state: &AppState, url: &str, rev: &str, cancel: &Cancel) -> Result<Checkout> {
    let tmp = tempfile::tempdir()?;
    let hooks = tmp.path().join("hooks");
    let repo = tmp.path().join("repo");
    fs::create_dir(&hooks)?;
    fs::create_dir(&repo)?;
    let local_cred = safe_cred(&hooks);
    let net_cred = network_cred(state, &repo, &hooks, url)?;
    let env = state.env();
    let run_git = |args: &[&str], kind: Kind| {
        let cred = if kind == Kind::Network {
            &net_cred
        } else {
            &local_cred
        };
        runner::run(
            &env,
            &repo,
            args,
            kind,
            Opts {
                cred: Some(cred),
                cancel: Some(cancel),
                ..Default::default()
            },
        )?
        .ok()
    };
    run_git(&["init", "-q"], Kind::Write)?;
    let shallow = run_git(
        &[
            "fetch",
            "--depth=1",
            "--no-tags",
            "--no-recurse-submodules",
            "--",
            url,
            rev,
        ],
        Kind::Network,
    );
    let commit = match shallow {
        Ok(_) => run_git(
            &["rev-parse", "--verify", "FETCH_HEAD^{commit}"],
            Kind::Read,
        )?
        .text()
        .trim()
        .to_string(),
        Err(Error::Cancelled) => return Err(Error::Cancelled),
        // Bare repos and servers without allowAnySHA1InWant reject unadvertised SHAs in shallow want.
        Err(Error::Git { stderr, .. }) if is_full_sha(rev) && sha_want_rejected(&stderr) => {
            run_git(
                &[
                    "fetch",
                    "--no-recurse-submodules",
                    "--",
                    url,
                    "+refs/heads/*:refs/remotes/origin/*",
                    "+refs/tags/*:refs/tags/*",
                ],
                Kind::Network,
            )?;
            let spec = format!("{rev}^{{commit}}");
            run_git(&["rev-parse", "--verify", &spec], Kind::Read)
                .map_err(|e| match e {
                    Error::Cancelled => Error::Cancelled,
                    Error::Git { .. } => other(format!("Ref {rev} was not found")),
                    other => other,
                })?
                .text()
                .trim()
                .to_string()
        }
        Err(Error::Git { stderr, .. }) if stderr.contains("couldn't find remote ref") => {
            return Err(other(format!("Ref {rev} was not found")));
        }
        Err(e) => return Err(e),
    };
    run_git(
        &[
            "checkout",
            "-q",
            "--detach",
            "--no-recurse-submodules",
            &commit,
        ],
        Kind::Write,
    )?;
    Ok(Checkout {
        _tmp: tmp,
        dir: repo,
        commit,
    })
}

fn is_full_sha(rev: &str) -> bool {
    (rev.len() == 40 || rev.len() == 64) && rev.bytes().all(|b| b.is_ascii_hexdigit())
}

fn ls_remote(
    state: &AppState,
    url: &str,
    cancel: &Cancel,
) -> Result<(BTreeMap<String, String>, BTreeMap<String, String>)> {
    let url = crate::git::arg(url.trim())?;
    let tmp = tempfile::tempdir()?;
    let hooks = tmp.path().join("hooks");
    fs::create_dir(&hooks)?;
    let cred = network_cred(state, tmp.path(), &hooks, url)?;
    let out = runner::run(
        &state.env(),
        tmp.path(),
        &["ls-remote", "--heads", "--tags", "--", url],
        Kind::Network,
        Opts {
            cred: Some(&cred),
            cancel: Some(cancel),
            ..Default::default()
        },
    )?
    .ok()?
    .text();
    let mut branches = BTreeMap::new();
    let mut tags = BTreeMap::new();
    let mut peeled = BTreeMap::new();
    for line in out.lines() {
        let Some((sha, name)) = line.split_once('\t') else {
            continue;
        };
        if let Some(branch) = name.strip_prefix("refs/heads/") {
            branches.insert(branch.to_string(), sha.to_string());
        } else if let Some(tag) = name.strip_prefix("refs/tags/") {
            if let Some(base) = tag.strip_suffix("^{}") {
                peeled.insert(base.to_string(), sha.to_string());
            } else {
                tags.insert(tag.to_string(), sha.to_string());
            }
        }
    }
    tags.extend(peeled);
    Ok((branches, tags))
}

fn pick_target(
    git: &GitSource,
    branches: &BTreeMap<String, String>,
    tags: &BTreeMap<String, String>,
) -> Result<(String, String, String)> {
    let explicit_head = git.rev.starts_with("refs/heads/");
    let explicit_tag = git.rev.starts_with("refs/tags/");
    let branch_name = git.rev.strip_prefix("refs/heads/").unwrap_or(&git.rev);
    let tag_name = git.rev.strip_prefix("refs/tags/").unwrap_or(&git.rev);
    if explicit_head
        || (!explicit_tag && branches.contains_key(branch_name) && !tags.contains_key(tag_name))
    {
        let head = branches
            .get(branch_name)
            .ok_or_else(|| other(format!("Branch {branch_name} was not found")))?;
        return Ok((
            git.rev.clone(),
            format!("refs/heads/{branch_name}"),
            head.clone(),
        ));
    }
    let (tag, sha) =
        newest_tag(tags, tag_name).ok_or_else(|| other("No tags found in repository"))?;
    let fetch_ref = format!("refs/tags/{tag}");
    Ok((tag, fetch_ref, sha))
}

fn parse_semver(tag: &str) -> Option<semver::Version> {
    let s = tag
        .strip_prefix('v')
        .or_else(|| tag.strip_prefix('V'))
        .unwrap_or(tag);
    semver::Version::parse(s).ok()
}

fn newest_tag(tags: &BTreeMap<String, String>, current_tag: &str) -> Option<(String, String)> {
    let current_pre = parse_semver(current_tag).is_some_and(|v| !v.pre.is_empty());
    let semvers: Vec<_> = tags
        .iter()
        .filter_map(|(name, sha)| Some((parse_semver(name)?, name, sha)))
        .collect();
    if !semvers.is_empty() {
        let best = if !current_pre && semvers.iter().any(|(v, _, _)| v.pre.is_empty()) {
            semvers
                .iter()
                .filter(|(v, _, _)| v.pre.is_empty())
                .max_by(|(a, ..), (b, ..)| a.cmp(b))
        } else {
            semvers.iter().max_by(|(a, ..), (b, ..)| a.cmp(b))
        };
        return best.map(|(_, name, sha)| ((*name).clone(), (*sha).clone()));
    }
    tags.iter()
        .max_by(|(a, _), (b, _)| natural_cmp(a, b))
        .map(|(name, sha)| (name.clone(), sha.clone()))
}

fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut ai, mut bi) = (a.as_bytes(), b.as_bytes());
    while !ai.is_empty() && !bi.is_empty() {
        if ai[0].is_ascii_digit() && bi[0].is_ascii_digit() {
            let an = ai.iter().take_while(|c| c.is_ascii_digit()).count();
            let bn = bi.iter().take_while(|c| c.is_ascii_digit()).count();
            let av: u128 = std::str::from_utf8(&ai[..an])
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let bv: u128 = std::str::from_utf8(&bi[..bn])
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let ord = av.cmp(&bv).then_with(|| an.cmp(&bn));
            if ord != Ordering::Equal {
                return ord;
            }
            ai = &ai[an..];
            bi = &bi[bn..];
        } else {
            let ord = ai[0].cmp(&bi[0]);
            if ord != Ordering::Equal {
                return ord;
            }
            ai = &ai[1..];
            bi = &bi[1..];
        }
    }
    ai.len().cmp(&bi.len())
}

fn diff_plugin(old_files: &Files, new_files: &Files) -> Result<ManifestDiff> {
    let old = if old_files.is_empty() {
        toml::Table::new()
    } else {
        parse_table(old_files)?
    };
    let new = parse_table(new_files)?;
    let str_field = |t: &toml::Table, k: &str| {
        t.get(k)
            .and_then(toml::Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    Ok(ManifestDiff {
        old_version: str_field(&old, "version"),
        new_version: str_field(&new, "version"),
        commands: diff_sets(extract_commands(&old), extract_commands(&new)),
        secrets: diff_sets(extract_secrets(&old), extract_secrets(&new)),
        hooks: diff_sets(extract_hooks(&old), extract_hooks(&new)),
        mcp: diff_sets(extract_mcp(&old), extract_mcp(&new)),
        skills: diff_skills(&old, old_files, &new, new_files),
    })
}

fn parse_table(files: &Files) -> Result<toml::Table> {
    let bytes = files
        .get(Path::new("plugin.toml"))
        .ok_or_else(|| other("No plugin.toml in the folder"))?;
    let text = std::str::from_utf8(bytes).map_err(|_| other("plugin.toml is not UTF-8"))?;
    toml::from_str(text).map_err(|e| other(format!("plugin.toml: {}", e.message())))
}

fn diff_sets(old: BTreeSet<String>, new: BTreeSet<String>) -> SectionDiff {
    SectionDiff {
        added: new.difference(&old).cloned().collect(),
        removed: old.difference(&new).cloned().collect(),
        changed: Vec::new(),
    }
}

fn fmt_argv(v: &toml::Value) -> Option<String> {
    let arr = v.as_array()?;
    let parts: Vec<&str> = arr.iter().filter_map(toml::Value::as_str).collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

fn extract_commands(t: &toml::Table) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if let Some(tabs) = t.get("tabs").and_then(toml::Value::as_array) {
        for tab in tabs.iter().filter_map(toml::Value::as_table) {
            let id = tab.get("id").and_then(toml::Value::as_str).unwrap_or("?");
            if let Some(cmd) = tab.get("source").and_then(fmt_argv) {
                out.insert(format!("tab {id} source: {cmd}"));
            }
            if let Some(cmd) = tab.get("tui").and_then(fmt_argv) {
                out.insert(format!("tab {id} tui: {cmd}"));
            }
            if let Some(actions) = tab.get("actions").and_then(toml::Value::as_array) {
                for a in actions.iter().filter_map(toml::Value::as_table) {
                    let aid = a.get("id").and_then(toml::Value::as_str).unwrap_or("?");
                    if let Some(cmd) = a.get("run").and_then(fmt_argv) {
                        out.insert(format!("tab {id} action {aid}: {cmd}"));
                    }
                }
            }
        }
    }
    if let Some(wt) = t.get("worktree").and_then(toml::Value::as_table) {
        for key in ["install", "teardown"] {
            if let Some(cmd) = wt.get(key).and_then(fmt_argv) {
                out.insert(format!("worktree {key}: {cmd}"));
            }
        }
    }
    for (section, label) in [("actions", "action"), ("schedules", "schedule")] {
        if let Some(items) = t.get(section).and_then(toml::Value::as_array) {
            for item in items.iter().filter_map(toml::Value::as_table) {
                let id = item.get("id").and_then(toml::Value::as_str).unwrap_or("?");
                if let Some(cmd) = item.get("run").and_then(fmt_argv) {
                    out.insert(format!("{label} {id}: {cmd}"));
                }
            }
        }
    }
    for section in ["tracker", "docs"] {
        if let Some(cmd) = t
            .get(section)
            .and_then(toml::Value::as_table)
            .and_then(|s| s.get("run"))
            .and_then(fmt_argv)
        {
            out.insert(format!("{section}: {cmd}"));
        }
    }
    out
}

fn extract_secrets(t: &toml::Table) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let Some(items) = t.get("secrets").and_then(toml::Value::as_array) else {
        return out;
    };
    for s in items.iter().filter_map(toml::Value::as_table) {
        let Some(name) = s.get("name").and_then(toml::Value::as_str) else {
            continue;
        };
        let mut desc = name.to_string();
        if s.get("required").and_then(toml::Value::as_bool) == Some(true) {
            desc.push_str(" (required)");
        }
        if let Some(def) = s.get("default").and_then(toml::Value::as_str) {
            desc.push_str(&format!(" (default: {def})"));
        }
        out.insert(desc);
    }
    out
}

fn extract_hooks(t: &toml::Table) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let Some(items) = t.get("hooks").and_then(toml::Value::as_array) else {
        return out;
    };
    for h in items.iter().filter_map(toml::Value::as_table) {
        let id = h.get("id").and_then(toml::Value::as_str).unwrap_or("?");
        let on = h
            .get("on")
            .and_then(toml::Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(toml::Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        let branches = h
            .get("branches")
            .and_then(toml::Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(toml::Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .filter(|s| !s.is_empty());
        let run = h.get("run").and_then(fmt_argv).unwrap_or_default();
        let mut line = format!("{id} [{on}]");
        if let Some(branches) = branches {
            line.push_str(&format!(" ({branches})"));
        }
        if !run.is_empty() {
            line.push_str(&format!(" -> {run}"));
        }
        out.insert(line);
    }
    out
}

fn extract_mcp(t: &toml::Table) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let Some(mcp) = t.get("mcp").and_then(toml::Value::as_table) else {
        return out;
    };
    if let Some(cmd) = mcp.get("run").and_then(fmt_argv) {
        out.insert(format!("run: {cmd}"));
    }
    for key in ["prefix", "exposure"] {
        if let Some(val) = mcp.get(key).and_then(toml::Value::as_str) {
            out.insert(format!("{key}: {val}"));
        }
    }
    for (key, label) in [("tools", "tool"), ("always_confirm", "always_confirm")] {
        if let Some(arr) = mcp.get(key).and_then(toml::Value::as_array) {
            for item in arr.iter().filter_map(toml::Value::as_str) {
                out.insert(format!("{label}: {item}"));
            }
        }
    }
    out
}

fn extract_skills<'a>(t: &toml::Table, files: &'a Files) -> BTreeMap<String, &'a [u8]> {
    let mut out = BTreeMap::new();
    let explicit = t.get("skills").and_then(toml::Value::as_str);
    let dir = explicit.unwrap_or("skills");
    let Ok(base) = inside(dir) else {
        return out;
    };
    for (path, bytes) in files {
        let Ok(rel) = path.strip_prefix(&base) else {
            continue;
        };
        if rel.file_name() == Some("SKILL.md".as_ref()) {
            let name = rel
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(|p| {
                    p.components()
                        .filter_map(|c| match c {
                            Component::Normal(s) => s.to_str(),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join("/")
                })
                .unwrap_or_else(|| dir.to_string());
            out.insert(name, bytes.as_slice());
        }
    }
    if out.is_empty() && explicit.is_some() {
        out.insert(dir.to_string(), &[]);
    }
    out
}

fn diff_skills(
    old_t: &toml::Table,
    old_files: &Files,
    new_t: &toml::Table,
    new_files: &Files,
) -> SectionDiff {
    let old = extract_skills(old_t, old_files);
    let new = extract_skills(new_t, new_files);
    let mut diff = SectionDiff::default();
    for (k, v) in &new {
        match old.get(k) {
            None => diff.added.push(k.clone()),
            Some(prev) if prev != v => diff.changed.push(k.clone()),
            Some(_) => {}
        }
    }
    for k in old.keys() {
        if !new.contains_key(k) {
            diff.removed.push(k.clone());
        }
    }
    diff
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;
    use crate::plugins::{BLOCK, Cmd, accept, list, set_on, spec};
    use serde_json::{Value, json};

    fn put(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// Creates a bare repo `bare.git` and a working clone `work` to push commits and tags from.
    fn bare_repo(sb: &Sandbox, name: &str) -> (PathBuf, PathBuf) {
        let root = sb.dir.path();
        let bare = root.join(format!("{name}.git"));
        let work = root.join(name);
        sb.git(root, &["init", "-q", "--bare", bare.to_str().unwrap()]);
        sb.git(
            root,
            &[
                "clone",
                "-q",
                bare.to_str().unwrap(),
                work.to_str().unwrap(),
            ],
        );
        (bare, work)
    }

    fn commit_all(sb: &Sandbox, work: &Path, msg: &str) -> String {
        sb.git(work, &["add", "-A"]);
        sb.git(work, &["commit", "-qm", msg]);
        sb.git(work, &["push", "-q", "origin", "HEAD:main"]);
        sb.git(work, &["rev-parse", "HEAD"])
    }

    fn tag(sb: &Sandbox, work: &Path, name: &str) {
        sb.git(work, &["tag", "-a", name, "-m", name]);
        sb.git(work, &["push", "-q", "origin", name]);
    }

    fn plugin_toml(id: &str, version: &str, cmd: &str) -> String {
        format!(
            "detached = 1\nid = \"{id}\"\nname = \"Demo\"\nversion = \"{version}\"\n\n\
             [[tabs]]\nid = \"rows\"\ntitle = \"Rows\"\nsource = [\"sh\", \"-c\", \"{cmd}\"]\n"
        )
    }

    fn block(sb: &Sandbox) -> Value {
        sb.state
            .get_settings()
            .other
            .get(BLOCK)
            .cloned()
            .unwrap_or_default()
    }

    #[test]
    fn install_from_tag_records_source_and_updates_to_newer_tag_needing_consent() {
        let sb = Sandbox::new();
        let (bare, work) = bare_repo(&sb, "demo-plugin");
        put(
            &work.join("plugin.toml"),
            &plugin_toml("demo", "0.1.0", "echo []"),
        );
        let c1 = commit_all(&sb, &work, "v0.1.0");
        tag(&sb, &work, "v0.1.0");

        let url = bare.display().to_string();
        let p = install_git(
            &sb.state,
            &url,
            "v0.1.0",
            None,
            &Scope::Global,
            &Cancel::default(),
        )
        .unwrap();
        assert_eq!(p.state, State::Off);
        assert_eq!(
            p.git,
            Some(GitSource {
                url: url.clone(),
                rev: "v0.1.0".into(),
                commit: c1.clone(),
                subdir: None,
            })
        );
        assert_eq!(
            block(&sb)["global"]["demo"]["source"],
            json!({"url": url, "rev": "v0.1.0", "commit": c1})
        );

        set_on(&sb.state, &p, true).unwrap();
        let p = list(&sb.state, None).unwrap().pop().unwrap();
        assert_eq!(p.state, State::Consent);
        accept(&sb.state, &p).unwrap();
        let p = list(&sb.state, None).unwrap().pop().unwrap();
        assert_eq!(p.state, State::On);
        let old_hash = p.hash.clone();

        // Already up to date before pushing a newer tag.
        assert_eq!(
            check_git_update(&sb.state, &p, &Cancel::default()).unwrap(),
            None
        );

        put(
            &work.join("plugin.toml"),
            &plugin_toml("demo", "0.2.0", "echo '[1]'"),
        );
        let c2 = commit_all(&sb, &work, "v0.2.0");
        tag(&sb, &work, "v0.2.0");

        let upd = check_git_update(&sb.state, &p, &Cancel::default())
            .unwrap()
            .expect("update available");
        assert_eq!(upd.current_rev, "v0.1.0");
        assert_eq!(upd.current_commit, c1);
        assert_eq!(upd.next_rev, "v0.2.0");
        assert_eq!(upd.next_commit, c2);
        assert_eq!(upd.diff.old_version, "0.1.0");
        assert_eq!(upd.diff.new_version, "0.2.0");
        assert_eq!(
            upd.diff.commands.removed,
            vec!["tab rows source: sh -c echo []"]
        );
        assert_eq!(
            upd.diff.commands.added,
            vec!["tab rows source: sh -c echo '[1]'"]
        );

        // Check does not alter installed files or consent state.
        let still = list(&sb.state, None).unwrap().pop().unwrap();
        assert_eq!(still.state, State::On);
        assert_eq!(still.hash, old_hash);

        let updated = update_git(
            &sb.state,
            &p,
            &upd.next_rev,
            Some(&upd.next_commit),
            &Cancel::default(),
        )
        .unwrap();
        assert_ne!(updated.hash, old_hash);
        assert_eq!(updated.state, State::Consent);
        assert_eq!(updated.git.as_ref().unwrap().rev, "v0.2.0");
        assert_eq!(updated.git.as_ref().unwrap().commit, c2);
        assert!(spec(&sb.state, &updated, Cmd::Source("rows"), sb.dir.path()).is_err());

        accept(&sb.state, &updated).unwrap();
        let accepted = list(&sb.state, None).unwrap().pop().unwrap();
        assert_eq!(accepted.state, State::On);
    }

    #[test]
    fn a_git_install_keeps_tracked_files_its_gitignore_lists() {
        let sb = Sandbox::new();
        let (bare, work) = bare_repo(&sb, "built");
        put(
            &work.join("plugin.toml"),
            &plugin_toml("built", "0.1.0", "echo []"),
        );
        put(&work.join(".gitignore"), "dist/\n");
        put(&work.join("dist/run.js"), "run");
        sb.git(&work, &["add", "-f", "dist/run.js"]);
        commit_all(&sb, &work, "v0.1.0");
        let url = bare.display().to_string();
        let p = install_git(
            &sb.state,
            &url,
            "main",
            None,
            &Scope::Global,
            &Cancel::default(),
        )
        .unwrap();
        assert!(p.dir.join("dist").join("run.js").is_file());
    }

    #[test]
    fn a_broken_git_install_repairs_through_its_update() {
        let sb = Sandbox::new();
        let (bare, work) = bare_repo(&sb, "fixme");
        put(
            &work.join("plugin.toml"),
            &plugin_toml("fixme", "0.1.0", "echo []"),
        );
        commit_all(&sb, &work, "v0.1.0");
        tag(&sb, &work, "v0.1.0");
        let url = bare.display().to_string();
        let p = install_git(
            &sb.state,
            &url,
            "v0.1.0",
            None,
            &Scope::Global,
            &Cancel::default(),
        )
        .unwrap();
        put(&p.dir.join("plugin.toml"), "not = [toml");
        let broken = list(&sb.state, None).unwrap().pop().unwrap();
        assert!(matches!(broken.state, State::Broken(_)));

        put(
            &work.join("plugin.toml"),
            &plugin_toml("fixme", "0.2.0", "echo []"),
        );
        commit_all(&sb, &work, "v0.2.0");
        tag(&sb, &work, "v0.2.0");
        let upd = check_git_update(&sb.state, &broken, &Cancel::default())
            .unwrap()
            .expect("update available");
        assert_eq!(upd.diff.new_version, "0.2.0");
        update_git(
            &sb.state,
            &broken,
            &upd.next_rev,
            Some(&upd.next_commit),
            &Cancel::default(),
        )
        .unwrap();
        let fixed = list(&sb.state, None).unwrap().pop().unwrap();
        assert!(
            !matches!(fixed.state, State::Broken(_)),
            "{:?}",
            fixed.state
        );
        assert_eq!(fixed.manifest.version, "0.2.0");
    }

    #[test]
    fn install_at_sha_branch_and_subdir_and_refuse_missing_ref() {
        let sb = Sandbox::new();
        let (bare, work) = bare_repo(&sb, "multi");
        put(
            &work.join("plugins/sub/plugin.toml"),
            &plugin_toml("sub-plugin", "0.1.0", "echo 1"),
        );
        let c1 = commit_all(&sb, &work, "first");
        put(
            &work.join("plugins/sub/plugin.toml"),
            &plugin_toml("sub-plugin", "0.2.0", "echo 2"),
        );
        let c2 = commit_all(&sb, &work, "second");
        let url = bare.display().to_string();

        // Install at an older (non-tip) full SHA with a subdir.
        let p = install_git(
            &sb.state,
            &url,
            &c1,
            Some("plugins/sub"),
            &Scope::Global,
            &Cancel::default(),
        )
        .unwrap();
        assert_eq!(p.manifest.id, "sub-plugin");
        assert_eq!(p.manifest.version, "0.1.0");
        assert_eq!(
            p.git,
            Some(GitSource {
                url: url.clone(),
                rev: c1.clone(),
                commit: c1,
                subdir: Some("plugins/sub".into()),
            })
        );

        // Install from a branch into a workspace, resolving to its commit at install;
        // check_git_update follows that branch's head.
        let ws = sb.state.save_workspace("Work".into(), None).unwrap();
        let ws_scope = Scope::Workspace(ws.clone());
        let bp = install_git(
            &sb.state,
            &url,
            "main",
            Some("plugins/sub"),
            &ws_scope,
            &Cancel::default(),
        )
        .unwrap();
        assert_eq!(bp.git.as_ref().unwrap().rev, "main");
        assert_eq!(bp.git.as_ref().unwrap().commit, c2);
        assert_eq!(
            check_git_update(&sb.state, &bp, &Cancel::default()).unwrap(),
            None
        );

        put(
            &work.join("plugins/sub/plugin.toml"),
            &plugin_toml("sub-plugin", "0.3.0", "echo 3"),
        );
        let c3 = commit_all(&sb, &work, "third");
        let upd = check_git_update(&sb.state, &bp, &Cancel::default())
            .unwrap()
            .expect("branch moved");
        assert_eq!(upd.next_rev, "main");
        assert_eq!(upd.next_commit, c3);
        assert_eq!(upd.diff.new_version, "0.3.0");

        // Non-existent ref is refused cleanly and leaves nothing behind.
        let missing = install_git(
            &sb.state,
            &url,
            "v9.9.9-does-not-exist",
            Some("plugins/sub"),
            &Scope::Global,
            &Cancel::default(),
        )
        .unwrap_err()
        .to_string();
        assert!(missing.contains("not found"), "{missing}");
    }

    #[test]
    fn manifest_diff_reports_commands_secrets_hooks_mcp_and_skills() {
        let old_toml = r#"
detached = 2
id = "outline"
name = "Outline"
version = "0.1.0"
skills = "skills"

[[secrets]]
name = "API_KEY"
required = true

[[hooks]]
id = "ci"
on = ["pipeline.failed"]
run = ["python3", "notify.py"]

[mcp]
run = ["uvx", "mcp-outline==1.2.0"]
tools = ["search_documents", "read_document"]

[[tabs]]
id = "t"
title = "T"
source = ["echo", "old"]
"#;
        let new_toml = r#"
detached = 2
id = "outline"
name = "Outline"
version = "0.2.0"
skills = "skills"

[[secrets]]
name = "API_KEY"
required = true

[[secrets]]
name = "API_URL"
default = "https://docs.example.com"

[[hooks]]
id = "ci"
on = ["pipeline.failed", "mr.merged"]
branches = ["main"]
run = ["python3", "notify.py"]

[mcp]
run = ["uvx", "mcp-outline==1.3.0"]
tools = ["search_documents", "list_collections"]

[[tabs]]
id = "t"
title = "T"
source = ["echo", "new"]
"#;
        let mut old_files = Files::new();
        old_files.insert("plugin.toml".into(), old_toml.into());
        old_files.insert("skills/find-docs/SKILL.md".into(), b"v1".to_vec());
        old_files.insert("skills/old-skill/SKILL.md".into(), b"gone".to_vec());

        let mut new_files = Files::new();
        new_files.insert("plugin.toml".into(), new_toml.into());
        new_files.insert("skills/find-docs/SKILL.md".into(), b"v2".to_vec());
        new_files.insert("skills/new-skill/SKILL.md".into(), b"added".to_vec());

        let diff = diff_plugin(&old_files, &new_files).unwrap();
        assert_eq!(diff.old_version, "0.1.0");
        assert_eq!(diff.new_version, "0.2.0");
        assert_eq!(diff.commands.removed, vec!["tab t source: echo old"]);
        assert_eq!(diff.commands.added, vec!["tab t source: echo new"]);
        assert_eq!(
            diff.secrets.added,
            vec!["API_URL (default: https://docs.example.com)"]
        );
        assert!(diff.secrets.removed.is_empty());
        assert_eq!(
            diff.hooks.removed,
            vec!["ci [pipeline.failed] -> python3 notify.py"]
        );
        assert_eq!(
            diff.hooks.added,
            vec!["ci [pipeline.failed, mr.merged] (main) -> python3 notify.py"]
        );
        assert!(
            diff.mcp
                .removed
                .contains(&"run: uvx mcp-outline==1.2.0".to_string())
        );
        assert!(
            diff.mcp
                .added
                .contains(&"run: uvx mcp-outline==1.3.0".to_string())
        );
        assert!(
            diff.mcp
                .removed
                .contains(&"tool: read_document".to_string())
        );
        assert!(
            diff.mcp
                .added
                .contains(&"tool: list_collections".to_string())
        );
        assert_eq!(diff.skills.added, vec!["new-skill"]);
        assert_eq!(diff.skills.removed, vec!["old-skill"]);
        assert_eq!(diff.skills.changed, vec!["find-docs"]);
    }

    #[test]
    fn install_git_enforces_size_cap_and_disables_hooks_and_submodules() {
        let sb = Sandbox::new();
        let (bare, work) = bare_repo(&sb, "guarded");
        put(
            &work.join("plugin.toml"),
            &plugin_toml("guarded", "0.1.0", "echo []"),
        );
        // Add a submodule gitlink; install_git must not recurse into it.
        let (sub_bare, sub_work) = bare_repo(&sb, "submod");
        put(&sub_work.join("secret.txt"), "should-not-checkout");
        commit_all(&sb, &sub_work, "sub");
        sb.git(
            &work,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "-q",
                sub_bare.to_str().unwrap(),
                "vendor",
            ],
        );
        commit_all(&sb, &work, "with-sub");
        tag(&sb, &work, "v0.1.0");

        // Configure a global post-checkout hook that would touch a marker if hooks ran.
        #[cfg(unix)]
        let marker = {
            use std::os::unix::fs::PermissionsExt;
            let hooks_dir = sb.path("global-hooks");
            let marker = sb.path("hook-ran");
            fs::create_dir_all(&hooks_dir).unwrap();
            let hook = hooks_dir.join("post-checkout");
            fs::write(&hook, format!("#!/bin/sh\ntouch {}\n", marker.display())).unwrap();
            fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
            let global_cfg = sb.path("home/.gitconfig");
            let mut cfg = fs::read_to_string(&global_cfg).unwrap();
            cfg.push_str(&format!(
                "\n[core]\n\thooksPath = {}\n",
                hooks_dir.display()
            ));
            fs::write(&global_cfg, cfg).unwrap();
            marker
        };

        let url = bare.display().to_string();
        let p = install_git(
            &sb.state,
            &url,
            "v0.1.0",
            None,
            &Scope::Global,
            &Cancel::default(),
        )
        .unwrap();
        assert!(!p.dir.join("vendor/secret.txt").exists());
        #[cfg(unix)]
        assert!(!marker.exists(), "git post-checkout hook must not run");

        // Over 8 MB is refused cleanly.
        let (big_bare, big_work) = bare_repo(&sb, "big-plugin");
        put(
            &big_work.join("plugin.toml"),
            &plugin_toml("big-plugin", "0.1.0", "echo []"),
        );
        fs::write(big_work.join("blob"), vec![0u8; MAX as usize]).unwrap();
        commit_all(&sb, &big_work, "big");
        tag(&sb, &big_work, "v0.1.0");
        let err = install_git(
            &sb.state,
            &big_bare.display().to_string(),
            "v0.1.0",
            None,
            &Scope::Global,
            &Cancel::default(),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("more than 8 MB"), "{err}");
        assert!(!sb.path("config/plugins/big-plugin").exists());
    }

    #[test]
    fn subdir_unrelated_commit_reports_files_unchanged_and_ambiguous_tag_branch_updates() {
        let sb = Sandbox::new();
        let (bare, work) = bare_repo(&sb, "mono");
        put(
            &work.join("plugins/p/plugin.toml"),
            &plugin_toml("mono-p", "0.1.0", "echo 1"),
        );
        put(&work.join("README.md"), "v1");
        let c1 = commit_all(&sb, &work, "init");
        tag(&sb, &work, "v0.1.0");
        let url = bare.display().to_string();

        let p = install_git(
            &sb.state,
            &url,
            "main",
            Some("plugins/p"),
            &Scope::Global,
            &Cancel::default(),
        )
        .unwrap();
        assert_eq!(p.git.as_ref().unwrap().commit, c1);

        // Unrelated commit outside subdir: files_changed is false.
        put(&work.join("README.md"), "v2");
        let c2 = commit_all(&sb, &work, "docs only");
        let upd = check_git_update(&sb.state, &p, &Cancel::default())
            .unwrap()
            .expect("branch moved");
        assert_eq!(upd.next_commit, c2);
        assert!(upd.diff.is_empty());
        assert!(!upd.files_changed);

        // Remote has both a branch `v0.2.0` and a tag `v0.2.0` pointing to different commits.
        let p_tag = install_git(
            &sb.state,
            &url,
            "v0.1.0",
            Some("plugins/p"),
            &Scope::Workspace(sb.state.save_workspace("W".into(), None).unwrap()),
            &Cancel::default(),
        )
        .unwrap();
        sb.git(&work, &["push", "-q", "origin", "HEAD:refs/heads/v0.2.0"]);
        put(
            &work.join("plugins/p/plugin.toml"),
            &plugin_toml("mono-p", "0.2.0", "echo 2"),
        );
        let c_tag = commit_all(&sb, &work, "release v0.2.0");
        tag(&sb, &work, "v0.2.0");

        let tag_upd = check_git_update(&sb.state, &p_tag, &Cancel::default())
            .unwrap()
            .expect("tag update");
        assert_eq!(tag_upd.next_rev, "v0.2.0");
        assert_eq!(tag_upd.next_commit, c_tag);
        assert!(tag_upd.files_changed);
        let updated = update_git(
            &sb.state,
            &p_tag,
            &tag_upd.next_rev,
            Some(&tag_upd.next_commit),
            &Cancel::default(),
        )
        .unwrap();
        assert_eq!(updated.git.as_ref().unwrap().commit, c_tag);
        assert_eq!(updated.manifest.version, "0.2.0");

        assert!(safe_cred(sb.dir.path()).env.is_empty());
        assert!(sha_want_rejected(
            "error: Server does not allow request for unadvertised object"
        ));
        assert!(!sha_want_rejected(
            "fatal: Authentication failed for 'https://x'"
        ));
        assert!(!sha_want_rejected(
            "fatal: '/missing' does not appear to be a git repository"
        ));
    }
}
