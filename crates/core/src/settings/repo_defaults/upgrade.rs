//! Shares out, once, the values that earlier versions kept for each repository: what most have
//! becomes the workspace's, what differs stays with its repository. The value in force changes for
//! none of them.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

use crate::council::marks::{self, Council};
use crate::error::{Error, Result};
use crate::git::{discovery, pull};
use crate::knowledge;
use crate::processes::{self, gate};
use crate::secrets::{self, Layers, Values};
use crate::sessions::tasks::Goes;
use crate::settings::{FILE, Settings, Workspace};
use crate::state::AppState;
use crate::store::{RepoStore, Scope};

use super::edit::{forget_repo_trust, forget_workspace_trust};
use super::{
    BLOCK, Block, CheckException, CheckSpec, Defaults, Effective, RepoException, Resolver,
    TrustSetting, WorkspaceDefaults, effective, norm, places, put, stored_checks, trust_for,
};

/// The settings this reads and writes.
const BLOCKS: [&str; 4] = [BLOCK, pull::BLOCK, Goes::BLOCK, marks::BLOCK];

enum Check {
    /// From the settings.
    Kept(Option<CheckSpec>),
    /// A file of this machine that goes to the settings.
    Moves(CheckSpec),
    /// The repository's file stays and goes before the settings.
    Stays,
    /// Its file may not run, so nothing else may run instead.
    Blocked,
}

struct Repo {
    path: String,
    now: Effective,
    check: Check,
    /// None when they cannot be read.
    values: Option<Values>,
}

fn stored_check(core: &AppState, path: &Path) -> Result<Option<Check>> {
    let stored = stored_checks(core, path)?;
    let Some(item) = stored.first() else {
        return Ok(None);
    };
    Ok(Some(match processes::load(item) {
        Err(_) => Check::Blocked,
        Ok(def)
            if item.scope == Scope::Local
                && stored.len() == 1
                && def.ready.is_none()
                && !knowledge::is_read_only(core, path) =>
        {
            Check::Moves(CheckSpec::from_def(&def))
        }
        Ok(_) => Check::Stays,
    }))
}

/// The repositories of `w`; a worktree counts as one when its main checkout is not among them.
fn repos(
    core: &AppState,
    settings: &Settings,
    w: &Workspace,
    layers: Option<&Layers>,
) -> Vec<Repo> {
    let found = discovery::discover(&w.folders, &w.excluded_repos);
    let mains: Vec<_> = (found.iter().filter(|r| r.worktree_of.is_none()))
        .map(|r| norm(Path::new(&r.path)))
        .collect();
    let resolver = Resolver::new(settings, &w.id);
    let council: Council = settings.block(marks::BLOCK).unwrap_or_default();
    let alone = |main: &str| !mains.contains(&norm(Path::new(main)));
    found
        .iter()
        .filter(|r| r.worktree_of.as_deref().is_none_or(alone))
        .map(|r| {
            let path = Path::new(&r.path);
            let mut now = resolver.of(&r.path);
            let mark = trust_for(core, &council, &r.path);
            now.trust.value =
                mark.map_or_else(Default::default, |(m, _)| TrustSetting::from_mark(&m));
            let store = RepoStore::open(core, path);
            Repo {
                path: r.path.clone(),
                check: match stored_check(core, path) {
                    Ok(found) => found.unwrap_or_else(|| Check::Kept(now.check.value.clone())),
                    Err(_) => Check::Blocked,
                },
                values: layers
                    .zip(store.ok())
                    .and_then(|(l, s)| l.of_repository(&s).ok()),
                now,
            }
        })
        .collect()
}

/// The value that at least two have and no other has more often; `safe` wins a tie.
fn most<V: Ord>(values: impl Iterator<Item = V>, safe: &V) -> Option<V> {
    let mut counts = BTreeMap::new();
    for value in values {
        *counts.entry(value).or_insert(0) += 1;
    }
    let (value, n) = (counts.into_iter()).max_by_key(|(value, n)| (*n, value == safe))?;
    (n > 1).then_some(value)
}

struct Plan {
    shared: WorkspaceDefaults,
    values: Option<Values>,
    moved: Vec<String>,
}

fn plan(w: &Workspace, settings: &Settings, kept: WorkspaceDefaults, repos: &[Repo]) -> Plan {
    let base = Resolver::new(settings, &w.id).defaults;
    let old = kept.defaults;
    // What a missing folder holds would get the shared values unseen, so none may allow more.
    let whole = w.folders.iter().all(|f| Path::new(f).is_dir());

    let fetch = (old.fetch)
        .or_else(|| most(repos.iter().map(|r| r.now.fetch.value), &base.fetch))
        .unwrap_or(base.fetch);
    let goes = (old.work_goes)
        .or_else(|| {
            most(
                repos.iter().map(|r| r.now.work_goes.value),
                &Goes::MergeRequest,
            )
        })
        .filter(|_| whole)
        .unwrap_or(base.work_goes);
    let trust = (old.trust)
        .or_else(|| {
            let trusts = repos.iter().map(|r| r.now.trust.value.clone());
            most(trusts, &TrustSetting::default())
        })
        .filter(|_| whole)
        .unwrap_or(base.trust);
    let checks = repos.iter().filter_map(|r| match &r.check {
        Check::Kept(check) => Some(check.clone()),
        Check::Moves(check) => Some(Some(check.clone())),
        Check::Blocked => Some(None),
        Check::Stays => None,
    });
    let check = (old.check).or_else(|| most(checks, &None).flatten().filter(|_| whole));
    let read = repos.iter().any(|r| r.values.is_some()) && old.environments.is_none();
    let of = |r: &Repo| r.values.clone().unwrap_or_default();
    let values = (read && whole)
        .then(|| most(repos.iter().map(of), &Values::new()))
        .flatten()
        .unwrap_or_default();

    let mut exceptions = kept.exceptions;
    let mut moved = vec![];
    for r in repos {
        let was = exceptions.remove(&r.path).unwrap_or_default();
        let own = RepoException {
            fetch: Some(r.now.fetch.value).filter(|v| *v != fetch),
            work_goes: Some(r.now.work_goes.value).filter(|v| *v != goes),
            check: match &r.check {
                Check::Kept(now) => Some(now.clone()).filter(|v| *v != check),
                Check::Moves(now) => Some(Some(now.clone())).filter(|v| *v != check),
                Check::Blocked => check.is_some().then_some(None),
                Check::Stays => was.check.map(Option::from),
            }
            .map(CheckException::from),
            trust: Some(r.now.trust.value.clone()).filter(|v| *v != trust),
            skills: was.skills,
            environments: match read {
                true => Some(of(r))
                    .filter(|v| *v != values)
                    .map(|v| secrets::names(&v)),
                false => was.environments,
            },
        };
        let repeats = !values.is_empty() && own.environments.is_none();
        if repeats || matches!(r.check, Check::Moves(_)) {
            moved.push(r.path.clone());
        }
        if !own.is_empty() {
            exceptions.insert(r.path.clone(), own);
        }
    }
    let all = pull::auto_fetch_seconds(settings) > 0;
    let environments = match read {
        true => Some(secrets::names(&values)).filter(|names| !names.is_empty()),
        false => old.environments,
    };
    let defaults = Defaults {
        fetch: Some(fetch).filter(|v| *v != all),
        work_goes: Some(goes).filter(|v| *v != Goes::default()),
        check,
        trust: Some(trust).filter(|v| *v != TrustSetting::default()),
        skills: old.skills,
        environments,
    };
    Plan {
        shared: WorkspaceDefaults {
            defaults,
            exceptions,
        },
        values: Some(values).filter(|v| !v.is_empty()),
        moved,
    }
}

fn share(core: &AppState, settings: &Settings, mut block: Block) -> Result<()> {
    let layers = Layers::read(core).ok();
    let mut listed = vec![];
    for w in &settings.workspaces {
        let repos = repos(core, settings, w, layers.as_ref());
        let kept = block.workspaces.remove(&w.id).unwrap_or_default();
        let plan = plan(w, settings, kept, &repos);
        if let Some(values) = plan.values {
            secrets::set_workspace(core, &w.id, values)?;
        }
        block.moved.extend(plan.moved);
        if plan.shared != WorkspaceDefaults::default() {
            block.workspaces.insert(w.id.clone(), plan.shared);
        }
        listed.extend(repos.into_iter().map(|r| r.path));
    }
    block.upgraded = true;
    core.update(|s| {
        let same = |name: &&str| s.other.get(*name) == settings.other.get(*name);
        if s.workspaces != settings.workspaces || !BLOCKS.iter().all(same) {
            return Err(Error::Other("The settings changed meanwhile.".into()));
        }
        let file = core.config_dir.join(FILE);
        if !s.workspaces.is_empty() && file.exists() {
            std::fs::copy(&file, file.with_extension("json.before-0.11.1"))?;
        }
        for repo in &listed {
            pull::forget(s, repo)?;
            Goes::forget(s, repo)?;
            forget_repo_trust(s, repo)?;
        }
        for w in &settings.workspaces {
            forget_workspace_trust(s, &w.id)?;
        }
        put(s, &block);
        Ok(())
    })
    .map(drop)
}

/// Takes from the stores of `repo` what every workspace that has it says the same way.
fn tidy(core: &AppState, settings: &Settings, repo: &str) -> Result<()> {
    let path = Path::new(repo);
    let layers = Layers::read(core)?;
    let values = layers.of_repository(&RepoStore::open(core, path)?)?;
    let check = match stored_check(core, path)? {
        Some(Check::Moves(check)) => Some(check),
        _ => None,
    };
    let (mut checked, mut shared) = (check.is_some(), !values.is_empty());
    let held: Vec<_> = places(settings, path).collect();
    if held.is_empty() {
        return Ok(());
    }
    for (w, repo) in held {
        let now = effective(settings, &w.id, &repo);
        checked &= now.check.value == check;
        shared &= !now.environments.is_own() && layers.of_workspace(&w.id) == values;
    }
    if checked {
        processes::remove(core, path, gate::NAME)?;
    }
    if shared {
        secrets::clear_repository(core, path)?;
    }
    Ok(())
}

pub(crate) fn upgrade(core: &AppState) -> Result<()> {
    let settings = core.get_settings();
    // A block that a later version wrote stays as it is.
    let block = match settings.other.get(BLOCK) {
        Some(block) => Block::deserialize(block)?,
        None => Block::default(),
    };
    let named = settings.workspaces.iter().all(|w| !w.id.is_empty());
    if !block.upgraded && named {
        share(core, &settings, block)?;
    }
    let settings = core.get_settings();
    let block: Block = settings.block(BLOCK).unwrap_or_default();
    if block.moved.is_empty() {
        return Ok(());
    }
    let left: Vec<_> = (block.moved.into_iter())
        .filter(|repo| tidy(core, &settings, repo).is_err())
        .collect();
    core.change_block(BLOCK, |block: &mut Block| block.moved = left)
        .map(drop)
}
