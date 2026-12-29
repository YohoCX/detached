//! Read-only knowledge base repositories: per-workspace settings block and write guards.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::git::discovery;
pub(crate) use crate::os::real as norm;
use crate::settings::Settings;
use crate::state::AppState;
use crate::types::RepoInfo;

pub const BLOCK: &str = "knowledge";

/// Workspace id -> read-only repository or folder paths.
pub type Map = BTreeMap<String, Vec<String>>;

fn covers(entry: &Path, target: &Path) -> bool {
    target == entry || target.starts_with(entry)
}

fn repo_main(path: &Path) -> Option<PathBuf> {
    for dir in path.ancestors() {
        let dot = dir.join(".git");
        if let Ok(meta) = std::fs::symlink_metadata(&dot) {
            let main = discovery::worktree_of(dir, &dot);
            return main.filter(|_| meta.is_file()).map(PathBuf::from);
        }
    }
    None
}

pub fn paths(settings: &Settings, workspace: &str) -> Vec<String> {
    settings
        .block::<Map>(BLOCK)
        .and_then(|mut m| m.remove(workspace))
        .unwrap_or_default()
}

pub fn is_read_only_in(
    settings: &Settings,
    workspace: &str,
    path: &Path,
    worktree_of: Option<&str>,
) -> bool {
    let entries = paths(settings, workspace);
    if entries.is_empty() {
        return false;
    }
    let target = norm(path);
    let main = worktree_of.map(|m| norm(Path::new(m)));
    entries.iter().any(|entry| {
        let entry = norm(Path::new(entry));
        covers(&entry, &target) || main.as_deref().is_some_and(|m| covers(&entry, m))
    })
}

/// Whether the workspace leaves `at` out; a folder added inside of an excluded one is in.
pub(crate) fn excluded(w: &crate::settings::Workspace, at: &Path) -> bool {
    w.excluded_repos.iter().any(|out| {
        let out = norm(Path::new(out));
        let mut folders = w.folders.iter().map(|f| norm(Path::new(f)));
        covers(&out, at) && !folders.any(|f| f != out && covers(&out, &f) && covers(&f, at))
    })
}

fn in_workspace(w: &crate::settings::Workspace, target: &Path, main: Option<&Path>) -> bool {
    let matched =
        |p: &Path| w.folders.iter().any(|f| covers(&norm(Path::new(f)), p)) && !excluded(w, p);
    matched(target) || main.is_some_and(matched)
}

/// Read-only in every workspace that holds `path`; a workspace that works in it may write.
pub fn is_read_only(state: &AppState, path: &Path) -> bool {
    let settings = state.get_settings();
    let Some(map) = settings.block::<Map>(BLOCK) else {
        return false;
    };
    if map.is_empty() {
        return false;
    }
    let target = norm(path);
    let main = repo_main(&target).map(|m| norm(&m));
    let mut holders = settings
        .workspaces
        .iter()
        .filter(|w| in_workspace(w, &target, main.as_deref()))
        .peekable();
    holders.peek().is_some()
        && holders.all(|w| {
            map.get(&w.id).is_some_and(|entries| {
                entries.iter().any(|entry| {
                    let entry = norm(Path::new(entry));
                    covers(&entry, &target) || main.as_deref().is_some_and(|m| covers(&entry, m))
                })
            })
        })
}

fn update_map(settings: &mut Settings, f: impl FnOnce(&mut Map)) {
    let Some(mut map) = settings.block::<Map>(BLOCK) else {
        return;
    };
    f(&mut map);
    if map.is_empty() {
        settings.other.remove(BLOCK);
    } else if let Ok(v) = serde_json::to_value(map) {
        settings.other.insert(BLOCK.into(), v);
    }
}

pub(crate) fn prune_folder(settings: &mut Settings, workspace: &str, removed: &str) {
    let remaining: Vec<PathBuf> = settings
        .workspaces
        .iter()
        .find(|w| w.id == workspace)
        .map(|w| w.folders.iter().map(|f| norm(Path::new(f))).collect())
        .unwrap_or_default();
    let target = norm(Path::new(removed));
    update_map(settings, |map| {
        if let Some(entries) = map.get_mut(workspace) {
            entries.retain(|e| {
                let en = norm(Path::new(e));
                !covers(&target, &en) || remaining.iter().any(|f| covers(f, &en))
            });
            if entries.is_empty() {
                map.remove(workspace);
            }
        }
    });
}

pub(crate) fn prune_excluded(settings: &mut Settings, workspace: &str) {
    let Some(w) = (settings.workspaces.iter().find(|w| w.id == workspace)).cloned() else {
        return;
    };
    update_map(settings, |map| {
        if let Some(entries) = map.get_mut(workspace) {
            entries.retain(|e| !excluded(&w, &norm(Path::new(e))));
            if entries.is_empty() {
                map.remove(workspace);
            }
        }
    });
}

pub(crate) fn prune_workspace(settings: &mut Settings, workspace: &str) {
    update_map(settings, |map| {
        map.remove(workspace);
    });
}

pub fn require_writable(state: &AppState, path: &Path) -> Result<()> {
    if is_read_only(state, path) {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("This repository");
        return Err(Error::Other(format!(
            "{name} is a read-only knowledge base repository."
        )));
    }
    Ok(())
}

fn only_read(entries: &mut Vec<String>, path: String) {
    let target = norm(Path::new(&path));
    entries.retain(|e| !covers(&target, &norm(Path::new(e))));
    if !entries.iter().any(|e| covers(&norm(Path::new(e)), &target)) {
        entries.push(path);
    }
    entries.sort();
}

/// Marks `path` of `workspace` as only read.
pub(crate) fn mark(settings: &mut Settings, workspace: String, path: String) -> Result<()> {
    let mut map: Map = settings.block(BLOCK).unwrap_or_default();
    only_read(map.entry(workspace).or_default(), path);
    settings
        .other
        .insert(BLOCK.into(), serde_json::to_value(map)?);
    Ok(())
}

pub fn set_read_only(
    state: &AppState,
    workspace: &str,
    path: String,
    read_only: bool,
) -> Result<Vec<RepoInfo>> {
    let settings = state.get_settings();
    let ws = settings
        .workspaces
        .iter()
        .find(|w| w.id == workspace)
        .ok_or_else(|| Error::Other(format!("No workspace {workspace}")))?;
    let repos = state.repos_of(ws);
    let target = norm(Path::new(&path));
    state.change_block::<Map>(BLOCK, |map| {
        let entries = map.entry(workspace.to_string()).or_default();
        if read_only {
            only_read(entries, path);
        } else {
            let mut next = Vec::new();
            for entry in entries.drain(..) {
                let entry_norm = norm(Path::new(&entry));
                if covers(&target, &entry_norm) {
                    continue;
                }
                if covers(&entry_norm, &target) {
                    // Making one repo writable inside a read-only folder keeps its siblings read-only.
                    for repo in &repos {
                        if repo.worktree_of.is_some() {
                            continue;
                        }
                        let rn = norm(Path::new(&repo.path));
                        if covers(&entry_norm, &rn) && !covers(&target, &rn) {
                            next.push(repo.path.clone());
                        }
                    }
                } else {
                    next.push(entry);
                }
            }
            *entries = next;
        }
        entries.sort();
        entries.dedup();
        if entries.is_empty() {
            map.remove(workspace);
        }
    })?;
    Ok(state.list_repos(workspace))
}

pub fn add_folder(
    state: &AppState,
    workspace: Option<String>,
    path: String,
    read_only: bool,
) -> Result<(String, Vec<RepoInfo>)> {
    state.add_folder_in(workspace, path, read_only)
}

pub fn repos(state: &AppState, workspace: &str) -> Vec<RepoInfo> {
    state
        .list_repos(workspace)
        .into_iter()
        .filter(|r| r.read_only && r.worktree_of.is_none())
        .collect()
}

/// First workspace containing `path` (by repo path or folder).
pub fn workspace_of(state: &AppState, path: &Path) -> Option<String> {
    let target = norm(path);
    let settings = state.get_settings();
    for w in &settings.workspaces {
        if state
            .repos_of(w)
            .iter()
            .any(|r| norm(Path::new(&r.path)) == target)
            || w.folders
                .iter()
                .any(|f| covers(&norm(Path::new(f)), &target))
        {
            return Some(w.id.clone());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::council::{self, mode::Depth, run::Over, run::Start, tree};
    use crate::git::{branches, checkout, diff, pull, snapshot, testutil::Sandbox, worktree};
    use crate::host::{AssembleAct, AssembleRepo};
    use crate::sessions::Request;
    use crate::state::Cancel;
    use crate::store::{Kind as StoreKind, RepoStore, Scope};
    use crate::types::{CheckoutTarget, PullResult};

    #[test]
    fn setting_round_trips_and_handles_folders_and_single_repo_override() {
        let sb = Sandbox::new();
        let root = sb.path("ws");
        let api = root.join("api");
        let docs = root.join("docs");
        for r in [&api, &docs] {
            std::fs::create_dir_all(r).unwrap();
            sb.git(r, &["init", "-q", "-b", "main"]);
            sb.commit(r, "README.md", "hi\n", "init");
        }
        let folder = root.display().to_string();
        let (ws, repos) = add_folder(&sb.state, None, folder.clone(), false).unwrap();
        assert!(repos.iter().all(|r| !r.read_only));

        let docs_str = docs.display().to_string();
        let api_str = api.display().to_string();
        let repos = set_read_only(&sb.state, &ws, docs_str.clone(), true).unwrap();
        assert!(repos.iter().find(|r| r.path == docs_str).unwrap().read_only);
        assert!(!repos.iter().find(|r| r.path == api_str).unwrap().read_only);

        // Reload from disk and verify round-trip + invalid_blocks clean.
        let disk = Settings::load(&sb.state.config_dir);
        assert!(disk.invalid_blocks().is_empty());
        assert_eq!(paths(&disk, &ws), vec![docs_str.clone()]);

        // Mark whole folder read-only -> both repos become read-only.
        let repos = set_read_only(&sb.state, &ws, folder.clone(), true).unwrap();
        assert!(repos.iter().all(|r| r.read_only));
        assert_eq!(paths(&sb.state.get_settings(), &ws), vec![folder.clone()]);

        // Make one repo writable inside read-only folder -> sibling stays read-only.
        let repos = set_read_only(&sb.state, &ws, api_str.clone(), false).unwrap();
        assert!(!repos.iter().find(|r| r.path == api_str).unwrap().read_only);
        assert!(repos.iter().find(|r| r.path == docs_str).unwrap().read_only);

        // add_folder with read_only: true adds and marks in one go.
        let kb = sb.path("kb");
        std::fs::create_dir_all(&kb).unwrap();
        sb.git(&kb, &["init", "-q", "-b", "main"]);
        sb.commit(&kb, "spec.md", "spec\n", "init");
        let kb_str = kb.display().to_string();
        let (_, repos) = add_folder(&sb.state, Some(ws.clone()), kb_str.clone(), true).unwrap();
        assert!(repos.iter().find(|r| r.path == kb_str).unwrap().read_only);
    }

    #[test]
    fn refuses_every_write_kind_on_read_only_repo_and_allows_fetch_and_fast_forward() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let other = sb.clone_pair("other");
        sb.git(&work, &["branch", "topic"]);
        let head = sb.git(&work, &["rev-parse", "HEAD"]);
        // Seed an existing process, a pinned council ref, and a linked worktree before marking read-only.
        let dev = crate::processes::Definition {
            name: "dev".into(),
            command: "echo hi".into(),
            ..Default::default()
        };
        crate::processes::create(&sb.state, &work, &dev).unwrap();
        sb.git(&work, &["update-ref", "refs/detached/subjects/r1", &head]);
        let wt = sb.path("work-wt");
        sb.git(
            &work,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "wt-branch",
                &wt.display().to_string(),
            ],
        );
        let work_str = work.display().to_string();
        let (ws, _) = add_folder(&sb.state, None, work_str.clone(), true).unwrap();
        let ws2 = sb.state.save_workspace("Other".into(), None).unwrap();
        add_folder(&sb.state, Some(ws2.clone()), work_str.clone(), true).unwrap();
        let cancel = Cancel::default();
        let noop = |_: &str| {};
        let check_ro = |err: crate::error::Error| {
            let msg = err.to_string();
            assert!(
                msg.to_lowercase().contains("read-only"),
                "expected read-only error: {msg}"
            );
        };

        // Git writes refused.
        check_ro(
            checkout::checkout(
                &sb.state,
                &work,
                &CheckoutTarget::Local {
                    name: "topic".into(),
                },
            )
            .unwrap_err(),
        );
        check_ro(branches::create(&sb.state, &work, "b2", "HEAD").unwrap_err());
        check_ro(branches::set_upstream(&sb.state, &work, "main", None).unwrap_err());
        check_ro(branches::delete(&sb.state, &work, "topic", false).unwrap_err());
        check_ro(
            branches::delete_remote(&sb.state, &work, ("origin", "main"), true, &cancel, &noop)
                .unwrap_err(),
        );
        check_ro(branches::prune(&sb.state, &work, &cancel, &noop).unwrap_err());
        check_ro(
            worktree::create(&sb.state, &work, &work, &work, "wt1", None, &cancel, &noop)
                .unwrap_err(),
        );
        check_ro(snapshot::snapshot(&sb.state, &work).unwrap_err());
        check_ro(snapshot::plan(&sb.state, &work, &head, &head).unwrap_err());

        // Process create, update (existing), and remove refused.
        let extra = crate::processes::Definition {
            name: "extra".into(),
            command: "echo extra".into(),
            ..Default::default()
        };
        check_ro(crate::processes::create(&sb.state, &work, &extra).unwrap_err());
        check_ro(crate::processes::save(&sb.state, &work, &dev).unwrap_err());
        check_ro(crate::processes::remove(&sb.state, &work, "dev").unwrap_err());

        // Adopting a linked worktree from another workspace is refused.
        check_ro(
            crate::sessions::adopt(&sb.state, &ws2, "s-adopt", &[wt.display().to_string()])
                .unwrap_err(),
        );

        // Editor save refused.
        let file = work.join("README.md");
        check_ro(diff::save_text_in(&sb.state, &file, "changed\n", None).unwrap_err());

        // Store writes and moves refused.
        let store = RepoStore::open(&sb.state, &work).unwrap();
        check_ro(
            store
                .set_default(&sb.state, StoreKind::Skills, Scope::Shared)
                .unwrap_err(),
        );
        let mut files = BTreeMap::new();
        files.insert(PathBuf::from("SKILL.md"), b"test".to_vec());
        check_ro(
            store
                .write(&sb.state, StoreKind::Skills, "demo", &files)
                .unwrap_err(),
        );

        // Session / mission provisioning refused and excluded from assembly repos.
        assert!(
            crate::sessions::assembly_repositories(&sb.state, &ws)
                .unwrap()
                .is_empty()
        );
        let (_, mission) = crate::sessions::new_mission(&sb.state, Some(&ws)).unwrap();
        let request = Request {
            repo: work_str.clone(),
            branch: "feat".into(),
            base: None,
        };
        check_ro(crate::sessions::begin_add(&sb.state, &ws, &mission.id, &request).unwrap_err());
        check_ro(
            crate::sessions::preview_assembly(
                &sb.state,
                &ws,
                &mission.id,
                &AssembleAct {
                    repos: vec![AssembleRepo {
                        repo: work_str.clone(),
                        branch: None,
                        base: None,
                    }],
                    branch: Some("feat".into()),
                    scope: None,
                },
            )
            .unwrap_err(),
        );

        // Council & Fix trees refused; unpin leaves existing refs untouched.
        council::run::unpin(&sb.state, &work, "r1");
        assert_eq!(
            sb.git(&work, &["rev-parse", "refs/detached/subjects/r1"]),
            head
        );
        check_ro(tree::pinned(&sb.state, &work, "r1", &head).unwrap_err());
        check_ro(tree::finder(&sb.state, &work, "r1", "a", &head).unwrap_err());
        check_ro(tree::merge(&sb.state, &work, "main", "topic").unwrap_err());
        check_ro(tree::discard(&sb.state, &work, "topic").unwrap_err());
        let start = Start {
            repo: work_str.clone(),
            over: Over::Branch,
            branch: "main".into(),
            base: "main".into(),
            mode: "review".into(),
            depth: Depth::Quick,
            ..Start::default()
        };
        check_ro(
            council::run::look(&sb.state, &start, &cancel)
                .err()
                .unwrap(),
        );
        check_ro(
            council::run::prepare(
                &sb.state,
                &start,
                "main",
                "r1",
                std::sync::Arc::new(|| Ok(crate::backend::Probe::Passed)),
                &cancel,
            )
            .err()
            .expect("expected read-only refusal"),
        );

        // Fetch, auto-fetch, and fast-forward pull ("Update") stay allowed.
        let next = sb.commit(&other, "doc.md", "updated\n", "remote update");
        sb.git(&other, &["push", "-q"]);
        pull::fetch(&sb.state, &work, &cancel, &noop).unwrap();
        assert_eq!(sb.git(&work, &["rev-parse", "origin/main"]), next);
        let fetched = pull::auto_fetch(&sb.state, &work, &cancel).unwrap();
        assert!(fetched.is_some_and(|f| f.result.is_ok()));
        let pulled = pull::pull(&sb.state, &work, &cancel, &noop).unwrap();
        assert_eq!(
            pulled,
            PullResult::FastForwarded {
                from: head,
                to: next.clone(),
            }
        );
        assert_eq!(sb.git(&work, &["rev-parse", "HEAD"]), next);

        // Making writable restores write access.
        set_read_only(&sb.state, &ws, work_str, false).unwrap();
        branches::create(&sb.state, &work, "b2", "HEAD").unwrap();
    }

    #[test]
    fn removing_or_excluding_prunes_knowledge_and_allows_readding_writable() {
        let sb = Sandbox::new();
        let docs = sb.path("docs");
        std::fs::create_dir_all(&docs).unwrap();
        sb.git(&docs, &["init", "-q", "-b", "main"]);
        sb.commit(&docs, "guide.md", "hi\n", "init");
        let docs_str = docs.display().to_string();

        // Add read-only, remove folder, re-add writable -> stays writable.
        let (ws1, _) = add_folder(&sb.state, None, docs_str.clone(), true).unwrap();
        assert!(is_read_only(&sb.state, &docs));
        sb.state
            .remove_folder(ws1.clone(), docs_str.clone())
            .unwrap();
        assert!(paths(&sb.state.get_settings(), &ws1).is_empty());
        assert!(!is_read_only(&sb.state, &docs));

        let (_, repos) = add_folder(&sb.state, Some(ws1.clone()), docs_str.clone(), false).unwrap();
        assert!(!repos[0].read_only);
        assert!(!is_read_only(&sb.state, &docs));
        branches::create(&sb.state, &docs, "writable-ok", "HEAD").unwrap();

        // Exclude read-only repo in ws1, add writable in ws2 -> writable in ws2.
        set_read_only(&sb.state, &ws1, docs_str.clone(), true).unwrap();
        assert!(is_read_only(&sb.state, &docs));
        sb.state
            .exclude_repo(ws1.clone(), docs_str.clone())
            .unwrap();
        assert!(!is_read_only(&sb.state, &docs));
        let ws2 = sb.state.save_workspace("Second".into(), None).unwrap();
        let (_, repos2) =
            add_folder(&sb.state, Some(ws2.clone()), docs_str.clone(), false).unwrap();
        assert!(!repos2[0].read_only);
        assert!(!is_read_only(&sb.state, &docs));
        branches::create(&sb.state, &docs, "ws2-ok", "HEAD").unwrap();

        // Removing a workspace drops its knowledge block entry.
        set_read_only(&sb.state, &ws2, docs_str, true).unwrap();
        assert!(!paths(&sb.state.get_settings(), &ws2).is_empty());
        sb.state.remove_workspace(ws2.clone()).unwrap();
        assert!(paths(&sb.state.get_settings(), &ws2).is_empty());
        assert!(!is_read_only(&sb.state, &docs));
    }

    #[test]
    fn a_repo_added_inside_an_excluded_one_is_only_read_as_its_row_says() {
        let sb = Sandbox::new();
        let (outer, inner) = (sb.path("ws/outer"), sb.path("ws/outer/inner"));
        for repo in [&outer, &inner] {
            std::fs::create_dir_all(repo).unwrap();
            sb.git(repo, &["init", "-q", "-b", "main"]);
        }
        let path = |repo: &Path| repo.display().to_string();
        let (ws, _) = add_folder(&sb.state, None, path(&sb.path("ws")), false).unwrap();
        add_folder(&sb.state, Some(ws.clone()), path(&inner), false).unwrap();
        sb.state.exclude_repo(ws.clone(), path(&outer)).unwrap();
        let shown = set_read_only(&sb.state, &ws, path(&inner), true).unwrap();
        assert_eq!(shown.len(), 1);
        assert!(shown[0].read_only);
        assert!(require_writable(&sb.state, &inner).is_err());
        require_writable(&sb.state, &outer).unwrap();
        let settings = sb.state.get_settings();
        let place = |repo: &Path| crate::settings::repo_defaults::place(&settings, repo);
        assert_eq!(place(&inner), Some((ws, path(&inner))));
        assert_eq!(place(&outer), None);
        let ws = &sb.state.get_settings().workspaces[0].id;
        sb.state.include_repo(ws.clone(), path(&outer)).unwrap();
        sb.state.exclude_repo(ws.clone(), path(&outer)).unwrap();
        assert!(require_writable(&sb.state, &inner).is_err());
    }

    #[test]
    fn a_repo_another_workspace_works_in_stays_writable() {
        let sb = Sandbox::new();
        let api = sb.path("api");
        std::fs::create_dir_all(&api).unwrap();
        sb.git(&api, &["init", "-q", "-b", "main"]);
        sb.commit(&api, "README.md", "hi\n", "init");
        let api_str = api.display().to_string();
        let (kb, _) = add_folder(&sb.state, None, api_str.clone(), true).unwrap();
        let work = sb.state.save_workspace("Work".into(), None).unwrap();
        add_folder(&sb.state, Some(work.clone()), api_str, false).unwrap();

        let settings = sb.state.get_settings();
        assert!(is_read_only_in(&settings, &kb, &api, None));
        assert!(!is_read_only_in(&settings, &work, &api, None));
        assert!(!is_read_only(&sb.state, &api));
        snapshot::snapshot(&sb.state, &api).unwrap();
    }

    #[test]
    fn the_folder_of_a_bare_repository_is_no_checkout_of_its_worktrees() {
        let dir = tempfile::tempdir().unwrap();
        let of = |git: &str| {
            let tree = dir.path().join("tree");
            std::fs::create_dir_all(&tree).unwrap();
            let git = dir.path().join(git).join("worktrees/tree");
            std::fs::write(tree.join(".git"), format!("gitdir: {}\n", git.display())).unwrap();
            repo_main(&tree)
        };
        assert_eq!(of("shop/bare.git"), None);
        assert_eq!(of("shop/.git"), Some(dir.path().join("shop")));
    }
}
