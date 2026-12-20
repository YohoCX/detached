use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use serde::Deserialize;

use crate::error::Result;
use crate::state::AppState;
use crate::store::{self, RepoStore};

use super::Store;

impl Store {
    /// Records a `refs/detached/loop/` backup prefix owned by plan `id`.
    pub fn record_plan_ref(&self, id: &str, prefix: &str) -> Result<()> {
        let path = self.plan_path(id, "refs")?;
        let mut lines = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.into()),
        };
        if !lines.lines().any(|l| l == prefix) {
            if !lines.is_empty() && !lines.ends_with('\n') {
                lines.push('\n');
            }
            lines.push_str(prefix);
            lines.push('\n');
            if let Some(dir) = path.parent() {
                fs::create_dir_all(dir)?;
            }
            store::atomic(&path, lines.as_bytes())?;
        }
        Ok(())
    }

    /// Deletes every turn record belonging to `session`.
    pub fn delete_session_turns(&self, session: &str) -> Result<usize> {
        let mut removed = BTreeSet::new();
        self.delete_session_turn_ids(session, &mut removed)?;
        if let Some(usage) = &self.usage {
            usage.delete_session(session, &mut removed)?;
        }
        Ok(removed.len())
    }

    fn delete_session_turn_ids(&self, session: &str, removed: &mut BTreeSet<String>) -> Result<()> {
        #[derive(Deserialize)]
        struct TurnMeta {
            id: String,
            session: String,
        }
        let dir = self.runs.join("turns");
        store::no_links(&dir)?;
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "json") || !entry.file_type()?.is_file() {
                continue;
            }
            let Ok(bytes) = fs::read(&path) else {
                continue;
            };
            let Ok(rec) = serde_json::from_slice::<TurnMeta>(&bytes) else {
                continue;
            };
            if rec.session == session {
                match fs::remove_file(&path) {
                    Ok(()) => {
                        removed.insert(rec.id);
                    }
                    Err(e) if e.kind() == ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
            }
        }
        Ok(())
    }
}

/// Deletes every turn record for `session` across `repos` and the global store.
pub fn delete_chat_turns(core: &AppState, session: &str, repos: &[&Path]) -> Result<usize> {
    let mut seen = BTreeSet::new();
    let mut removed = BTreeSet::new();
    let mut first_err = None;
    let mut sweep = |store: Store| {
        if seen.insert(store.runs.clone())
            && let Err(e) = store.delete_session_turn_ids(session, &mut removed)
        {
            first_err.get_or_insert(e);
        }
    };
    let mut unresolved = false;
    for repo in repos {
        if repo.as_os_str().is_empty() {
            continue;
        }
        match RepoStore::open(core, repo).and_then(|r| Store::from_repo(core, r)) {
            Ok(store) => sweep(store),
            Err(_) => unresolved = true,
        }
    }
    if unresolved {
        for repo in core.all_repos() {
            if let Ok(store) =
                RepoStore::open(core, Path::new(&repo.path)).and_then(|r| Store::from_repo(core, r))
            {
                sweep(store);
            }
        }
    }
    if let Ok(global) = Store::open_global(core) {
        sweep(global);
    }
    if let Err(e) = super::summary::delete_session_summaries(core, session, &mut removed) {
        first_err.get_or_insert(e);
    }
    if let Some(err) = first_err {
        return Err(err);
    }
    Ok(removed.len())
}

#[cfg(test)]
mod tests {
    use super::super::{Metrics, TurnKind, TurnOutcome, TurnRecord};
    use super::*;
    use crate::backend::StopReason;
    use crate::git::testutil::Sandbox;

    fn chat_turn(id: &str, session: &str) -> TurnRecord {
        TurnRecord {
            id: id.into(),
            session: session.into(),
            provider: "claude".into(),
            kind: TurnKind::Chat,
            finished_at_ms: 1,
            metrics: Metrics::default(),
            outcome: TurnOutcome::Stopped(StopReason::EndTurn),
            cost: None,
            cost_per_turn: true,
            scope: None,
            effort: None,
        }
    }

    #[test]
    fn delete_chat_turns_removes_only_matching_session() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("repo");
        let repo_store = Store::open(&sb.state, &repo).unwrap();
        let global_store = Store::open_global(&sb.state).unwrap();
        repo_store.save_turn(&chat_turn("r1", "chat-a")).unwrap();
        repo_store.save_turn(&chat_turn("r2", "chat-b")).unwrap();
        global_store.save_turn(&chat_turn("g1", "chat-a")).unwrap();
        global_store.save_turn(&chat_turn("g2", "chat-b")).unwrap();

        let removed = delete_chat_turns(&sb.state, "chat-a", &[repo.as_path()]).unwrap();
        assert_eq!(removed, 2);
        assert_eq!(
            repo_store
                .turns()
                .unwrap()
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            ["r2"]
        );
        assert_eq!(
            global_store
                .turns()
                .unwrap()
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            ["g2"]
        );
    }

    #[test]
    fn delete_chat_turns_finds_turns_after_linked_worktree_is_removed() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("repo");
        let folder = repo.parent().unwrap().display().to_string();
        sb.state.add_folder(None, folder).unwrap();
        let linked = sb.path("linked");
        sb.git(
            &repo,
            &["worktree", "add", "-qb", "linked", linked.to_str().unwrap()],
        );
        let linked_store = Store::open(&sb.state, &linked).unwrap();
        linked_store.save_turn(&chat_turn("w1", "chat-a")).unwrap();
        linked_store.save_turn(&chat_turn("w2", "chat-b")).unwrap();
        sb.git(
            &repo,
            &["worktree", "remove", "--force", linked.to_str().unwrap()],
        );
        assert!(!linked.exists());

        let removed = delete_chat_turns(&sb.state, "chat-a", &[linked.as_path()]).unwrap();
        assert_eq!(removed, 1);
        let main = Store::open(&sb.state, &repo).unwrap();
        assert_eq!(
            main.turns()
                .unwrap()
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            ["w2"]
        );
    }

    #[test]
    fn delete_session_turns_removes_mirrored_usage_summaries_for_that_repo() {
        let sb = Sandbox::new();
        let repo_a = sb.clone_pair("repo-a");
        let repo_b = sb.clone_pair("repo-b");
        let store_a = Store::open(&sb.state, &repo_a).unwrap();
        let store_b = Store::open(&sb.state, &repo_b).unwrap();

        let mut a1 = chat_turn("a1", "chat-a");
        a1.metrics.model = Some("model-a".into());
        let mut b1 = chat_turn("b1", "chat-a");
        b1.metrics.model = Some("model-b".into());
        store_a.save_turn(&a1).unwrap();
        store_b.save_turn(&b1).unwrap();

        assert_eq!(store_a.delete_session_turns("chat-a").unwrap(), 1);
        assert!(store_a.turns().unwrap().is_empty());
        assert_eq!(store_b.turns().unwrap().len(), 1);
        let report = crate::usage::report_at(&sb.state, crate::usage::Period::All, 1000).unwrap();
        assert_eq!(report.totals.turns, 1);
        assert_eq!(crate::usage::seen_models(&sb.state).unwrap(), ["model-b"]);
    }
}
