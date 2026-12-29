use std::cmp::Ordering;
use std::collections::BTreeMap;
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

mod diff;
#[cfg(test)]
mod tests;

pub(super) use diff::diff_plugin;
pub use diff::{ManifestDiff, SectionDiff};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitSource {
    pub url: String,
    pub rev: String,
    pub commit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subdir: Option<String>,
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
    let Some((next_rev, fetch_ref, target_commit)) = pick_target(&git, &branches, &tags)? else {
        return Ok(None);
    };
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

fn is_commit_rev(rev: &str) -> bool {
    ((7..=40).contains(&rev.len()) || rev.len() == 64) && rev.bytes().all(|b| b.is_ascii_hexdigit())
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
) -> Result<Option<(String, String, String)>> {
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
        return Ok(Some((
            git.rev.clone(),
            format!("refs/heads/{branch_name}"),
            head.clone(),
        )));
    }
    if !explicit_tag && is_commit_rev(&git.rev) && !tags.contains_key(tag_name) {
        let short = &git.rev[..git.rev.len().min(7)];
        return Err(other(format!("Pinned to {short}, it has no updates")));
    }
    let (tag, sha) =
        newest_tag(tags, tag_name).ok_or_else(|| other("No tags found in repository"))?;
    if !is_newer_tag(&tag, tag_name) {
        return Ok(None);
    }
    let fetch_ref = format!("refs/tags/{tag}");
    Ok(Some((tag, fetch_ref, sha)))
}

fn is_newer_tag(candidate: &str, current: &str) -> bool {
    match (parse_semver(candidate), parse_semver(current)) {
        (Some(cand), Some(cur)) => cand > cur,
        (None, None) => natural_cmp(candidate, current) == Ordering::Greater,
        _ => false,
    }
}

fn parse_semver(tag: &str) -> Option<semver::Version> {
    let s = tag.strip_prefix(['v', 'V']).unwrap_or(tag);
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

fn parse_num(bytes: &[u8]) -> u128 {
    std::str::from_utf8(bytes)
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut ai, mut bi) = (a.as_bytes(), b.as_bytes());
    while !ai.is_empty() && !bi.is_empty() {
        if ai[0].is_ascii_digit() && bi[0].is_ascii_digit() {
            let an = ai.iter().take_while(|c| c.is_ascii_digit()).count();
            let bn = bi.iter().take_while(|c| c.is_ascii_digit()).count();
            let ord = parse_num(&ai[..an])
                .cmp(&parse_num(&bi[..bn]))
                .then_with(|| an.cmp(&bn));
            if ord != Ordering::Equal {
                return ord;
            }
            (ai, bi) = (&ai[an..], &bi[bn..]);
        } else {
            let ord = ai[0].cmp(&bi[0]);
            if ord != Ordering::Equal {
                return ord;
            }
            (ai, bi) = (&ai[1..], &bi[1..]);
        }
    }
    ai.len().cmp(&bi.len())
}

#[cfg(test)]
mod update_tests {
    use super::tests::{bare_repo, commit_all, plugin_toml, put, tag};
    use super::*;
    use crate::git::testutil::Sandbox;
    use crate::plugins::{BLOCK, Cmd, accept, list, set_on, spec};
    use serde_json::{Value, json};

    fn update_git(state: &AppState, p: &Plugin, upd: &GitUpdate) -> Plugin {
        let to = Some(upd.next_commit.as_str());
        let staged = fetch_git_update(state, p, &upd.next_rev, to, &Cancel::default());
        staged.unwrap().replace(state, p).unwrap()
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

        let updated = update_git(&sb.state, &p, &upd);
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
        update_git(&sb.state, &broken, &upd);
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
        let updated = update_git(&sb.state, &p_tag, &tag_upd);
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
