use std::path::{Path, PathBuf};

use detached_core::api;
use detached_core::error::{Error, Result};
use detached_core::git::worktree::RECIPE;
use detached_core::state::AppState;
use detached_core::store::{Kind, RepoStore};
use detached_core::types::{PullResult, RepoStatus};
use gpui::{App, Task};
use serde::{Deserialize, Serialize};

use super::{Call, Reply, Scope, ScopeId, WriteOutcome, invalid};
use crate::activity::Activity;
use crate::invalidate;
use crate::workspace::Workspace;

#[derive(Serialize, Deserialize)]
pub enum SyncOp {
    Fetch,
    Pull,
    PullConfirmed(Box<RepoStatus>),
    Prune,
}

#[derive(Serialize, Deserialize)]
pub enum WorktreeEdit {
    Create { branch: String },
    Remove { path: String, force: bool },
}

#[derive(Serialize, Deserialize)]
pub struct WorktreeRecipe {
    pub path: String,
    pub trusted: bool,
}

impl Scope {
    pub fn sync(&self, cx: &App, repo: String, op: SyncOp) -> Task<Result<Option<PullResult>>> {
        self.edit(cx, Call::Sync { repo, op }, |reply| match reply {
            Reply::Synced(result) => Ok(result),
            _ => Err(invalid()),
        })
    }

    pub fn worktree_recipe(&self, cx: &App, repo: String) -> Task<Result<Option<WorktreeRecipe>>> {
        self.query(cx, Call::WorktreeRecipe { repo }, |reply| match reply {
            Reply::WorktreeRecipe(recipe) => Ok(recipe),
            _ => Err(invalid()),
        })
    }

    pub fn edit_worktree(
        &self,
        cx: &App,
        repo: String,
        edit: WorktreeEdit,
    ) -> Task<WriteOutcome<String>> {
        self.write_call(
            cx,
            None,
            Call::EditWorktree { repo, edit },
            |reply| match reply {
                Reply::WorktreeEdited(message) => Ok(message),
                _ => Err(invalid()),
            },
        )
    }
}

pub(super) fn sync(repo: String, op: SyncOp, scope: &ScopeId, cx: &mut App) -> Task<Result<Reply>> {
    let label = match op {
        SyncOp::Fetch => "Fetch",
        SyncOp::Pull | SyncOp::PullConfirmed(_) => "Pull",
        SyncOp::Prune => "Prune",
    };
    let path = repo.clone();
    let scope = scope.clone();
    let done = Activity::global(cx).update(cx, |a, cx| {
        a.run_op_in(
            scope.clone(),
            &repo,
            label,
            move |core, id, p| match op {
                SyncOp::Fetch => api::fetch(core, &path, id, p).map(|()| None),
                SyncOp::Pull => api::pull(core, &path, id, p).map(Some),
                SyncOp::PullConfirmed(expected) => {
                    api::pull_confirmed(core, &path, &expected, id, p).map(Some)
                }
                SyncOp::Prune => api::prune(core, &path, id, p).map(|()| None),
            },
            cx,
        )
    });
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let result = done.await;
            cx.update(|cx| {
                invalidate::refs(cx, &scope, &repo);
                invalidate::fetched(cx, &scope, &repo);
            });
            result.map(Reply::Synced)
        },
    )
}

pub(super) fn worktree_recipe(core: &AppState, repo: &str) -> Result<Reply> {
    let store = RepoStore::open(core, Path::new(repo))?;
    let recipe = store
        .list(core, Kind::Recipes)?
        .into_iter()
        .find(|item| item.name == RECIPE)
        .map(|item| WorktreeRecipe {
            path: item.path.display().to_string(),
            trusted: item.trusted,
        });
    Ok(Reply::WorktreeRecipe(recipe))
}

pub(super) fn edit_worktree(
    repo: String,
    edit: WorktreeEdit,
    scope: &ScopeId,
    cx: &mut App,
) -> Task<Result<Reply>> {
    let label = match edit {
        WorktreeEdit::Create { .. } => "New worktree",
        WorktreeEdit::Remove { .. } => "Remove worktree",
    };
    let repos = Workspace::get(cx).repos_in(scope);
    let Some(info) = repos.iter().find(|r| r.path == repo) else {
        return Task::ready(Err(Error::Other(
            "The repository is no longer listed".into(),
        )));
    };
    let main = info.worktree_of.as_ref().unwrap_or(&info.path);
    let folder = repos.iter().find(|r| &r.path == main).unwrap_or(info);
    let (main, folder) = (main.clone(), folder.folder.clone());
    let path = repo.clone();
    let done = Activity::global(cx).update(cx, |a, cx| {
        a.run_op_in(
            scope.clone(),
            &repo,
            label,
            move |core, id, p| match edit {
                WorktreeEdit::Create { branch } => {
                    let created =
                        api::create_worktree(core, &path, &main, &folder, &branch, id, p)?;
                    Ok((format!("Created {created}"), None))
                }
                WorktreeEdit::Remove { path: tree, force } => {
                    api::remove_worktree(core, &path, &tree, force, id, p)?;
                    let root = PathBuf::from(&tree);
                    let real = detached_core::os::real(&root);
                    Ok((
                        format!("Removed {tree}; its branch stays"),
                        Some((root, real)),
                    ))
                }
            },
            cx,
        )
    });
    let scope = scope.clone();
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let result = done.await;
            cx.update(|cx| {
                if let Ok((_, Some(root))) = &result {
                    crate::chat::close_under(&scope, vec![root.clone()], cx);
                    crate::session::history_changed(cx);
                }
                invalidate::rescan(cx);
            });
            result.map(|(msg, _)| Reply::WorktreeEdited(msg))
        },
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;
    use gpui::TestAppContext;

    use super::*;
    use crate::remote::{LinkState, Remote};
    use crate::repo::Repo;
    use crate::wait_until;

    #[gpui::test]
    fn a_host_sync_checks_confirmation_and_refreshes_the_subscribed_workspace(
        cx: &mut TestAppContext,
    ) {
        let _client = crate::boot(cx);
        let sb = Sandbox::new();
        let checkout = sb.clone_pair("project");
        let editor = sb.clone_pair("editor");
        let path = checkout.display().to_string();
        sb.state.add_folder(None, path.clone()).unwrap();
        let home = sb.state.get_settings().workspaces[0].id.clone();
        let other = sb.state.save_workspace("Other".into(), None).unwrap();
        sb.git(&editor, &["push", "-q", "origin", "main:obsolete"]);
        sb.git(&checkout, &["fetch", "-q"]);
        sb.git(&editor, &["push", "-q", "origin", "--delete", "obsolete"]);
        let before = api::repo_status(&sb.state, &path).unwrap();
        sb.git(
            &checkout,
            &["switch", "-qc", "topic", "--track", "origin/main"],
        );
        let next = sb.commit(&editor, "g", "new\n", "incoming");
        sb.git(&editor, &["push", "-q"]);

        let Sandbox { dir: _host, state } = sb;
        let core = Arc::new(state);
        let mut host = cx.new_app();
        host.update(|cx| crate::init(core.clone(), cx));
        wait_until(&mut host, |cx| !invalidate::rescanning(cx));
        host.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch(other.clone(), cx)));
        wait_until(&mut host, |cx| {
            Workspace::get(cx).id() == Some(other.as_str())
        });
        let remote =
            host.read(|server| cx.update(|cx| Remote::loopback("host".into(), home, server, cx)));
        wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
        let scope = cx.read(|cx| remote.read(cx).scope().clone());
        let foreground = cx.foreground_executor().clone();
        let sync = |cx: &TestAppContext, op| {
            foreground.block_test(cx.read(|cx| scope.sync(cx, path.clone(), op)))
        };
        let stale = sync(cx, SyncOp::PullConfirmed(Box::new(before.clone())));
        assert!(matches!(stale, Err(Error::Other(e)) if e.contains("checkout changed")));
        let actual = api::repo_status(&core, &path).unwrap();
        assert_eq!(actual.head, before.head);
        assert_eq!(actual.behind, 0);

        assert_eq!(sync(cx, SyncOp::Fetch).unwrap(), None);
        let status = |cx: &App| Repo::get_in(cx, scope.id(), &path)?.status().cloned();
        wait_until(cx, |cx| status(cx).is_some_and(|s| s.behind == 1));
        let confirmed = cx.read(status).unwrap();
        assert!(matches!(
            sync(cx, SyncOp::PullConfirmed(Box::new(confirmed))).unwrap(),
            Some(PullResult::FastForwarded { to, .. }) if to == next
        ));
        wait_until(cx, |cx| {
            status(cx).and_then(|s| s.head).as_ref() == Some(&next)
        });
        assert_eq!(sync(cx, SyncOp::Prune).unwrap(), None);
        let branches = foreground
            .block_test(cx.read(|cx| scope.branches(cx, path.clone())))
            .unwrap();
        assert!(!branches.remote.iter().any(|b| b.name == "obsolete"));
        cx.read(|cx| {
            assert!(Workspace::get(cx).scope().id().is_local());
            assert!(Activity::global(cx).read(cx).ops.is_empty());
        });
        host.read(|cx| assert_eq!(Workspace::get(cx).id(), Some(other.as_str())));
    }
}
