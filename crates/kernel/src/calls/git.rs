use std::path::{Path, PathBuf};

use detached_core::api;
use detached_core::error::{Error, Result};
use detached_core::git::worktree::RECIPE;
use detached_core::state::AppState;
use detached_core::store::{Kind, RepoStore};
use detached_core::types::PullResult;
use gpui::{App, Task};
use serde::{Deserialize, Serialize};

use super::{Call, Reply, Scope, ScopeId, WriteOutcome, invalid};
use crate::activity::Activity;
use crate::invalidate;
use crate::repo::Repo;
use crate::workset;
use crate::workspace::Workspace;

#[derive(Clone, Copy, Serialize, Deserialize)]
pub enum SyncOp {
    Fetch,
    Pull,
    Prune,
}

impl SyncOp {
    /// What it is called among the running operations.
    pub fn label(self) -> &'static str {
        match self {
            Self::Fetch => "Fetch",
            Self::Pull => "Pull",
            Self::Prune => "Prune",
        }
    }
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
        let scope = self.id.clone();
        let path = repo.clone();
        let task = self.edit(cx, Call::Sync { repo, op }, |reply| match reply {
            Reply::Synced(result) => Ok(result),
            _ => Err(invalid()),
        });
        if scope.is_local() {
            return task;
        }
        crate::spawn_or(
            cx,
            || Err(crate::app_closed()),
            async move |cx| {
                let result = task.await;
                cx.update(|cx| {
                    Repo::update_in(cx, &scope, &path, |r, cx| r.record_sync(&result, cx));
                });
                result
            },
        )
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
    let path = repo.clone();
    let scope = scope.clone();
    let done = Activity::global(cx).update(cx, |a, cx| {
        a.run_op_in(
            scope.clone(),
            &repo,
            op.label(),
            move |core, id, p| match op {
                SyncOp::Fetch => api::fetch(core, &path, id, p).map(|()| None),
                SyncOp::Pull => api::pull(core, &path, id, p).map(Some),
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
                Repo::update_in(cx, &scope, &repo, |r, cx| r.record_sync(&result, cx));
                invalidate::refs(cx, &scope, &repo);
                invalidate::fetched_family(cx, &scope, &repo);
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
    let label = match &edit {
        WorktreeEdit::Create { .. } => "New worktree",
        WorktreeEdit::Remove { path, .. } => {
            if let Some(why) = workset::blocker_in(scope, path, cx) {
                return Task::ready(Err(Error::Other(format!("Refused: {why}"))));
            }
            "Remove worktree"
        }
    };
    let repos = Workspace::get(cx).repos_in(scope);
    let info = repos
        .iter()
        .find(|r| r.path == repo)
        .or_else(|| match &edit {
            WorktreeEdit::Remove { path, .. } => repos
                .iter()
                .find(|r| r.path == *path && r.worktree_of.as_deref() == Some(repo.as_str())),
            WorktreeEdit::Create { .. } => None,
        });
    let Some(info) = info else {
        return Task::ready(Err(Error::Other(
            "The repository is no longer listed".into(),
        )));
    };
    let main = info.worktree_of.as_ref().unwrap_or(&info.path);
    let folder = repos.iter().find(|r| &r.path == main).unwrap_or(info);
    let (main, folder) = (main.clone(), folder.folder.clone());
    let main_repo = main.clone();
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
                if result.is_ok() {
                    invalidate::process_definitions_changed(cx, &scope, &main_repo);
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
    use crate::wait_until;

    #[gpui::test]
    fn a_worktree_tells_what_is_lost_and_stays_while_something_works_in_it(
        cx: &mut TestAppContext,
    ) {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("project");
        let tree = sb.path("topic");
        let path = tree.display().to_string();
        sb.git(&repo, &["worktree", "add", "-qb", "topic", &path]);
        std::fs::write(tree.join("draft"), "wip").unwrap();
        let repo = repo.display().to_string();
        sb.state.add_folder(None, repo.clone()).unwrap();
        let Sandbox { dir: _dir, state } = sb;
        cx.update(|cx| crate::init(Arc::new(state), cx));
        wait_until(cx, |cx| !invalidate::rescanning(cx));
        let foreground = cx.foreground_executor().clone();
        let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
        let lost = cx.read(|cx| scope.inspect_worktree(cx, repo.clone(), path.clone()));
        let lost = foreground.block_test(lost).unwrap().unwrap();
        assert_eq!((lost.untracked, lost.changes), (1, 0));

        let remove = |cx: &TestAppContext| {
            let (path, force) = (path.clone(), true);
            let edit = WorktreeEdit::Remove { path, force };
            foreground.block_test(cx.read(|cx| scope.edit_worktree(cx, repo.clone(), edit)))
        };
        cx.update(|cx| workset::register_shell_blocker(cx, |_, _| Some("make".into())));
        let refused = remove(cx);
        assert!(matches!(refused, WriteOutcome::Refused(e) if e.to_string().contains("make")));
        assert!(tree.join("draft").exists());
        cx.update(|cx| workset::register_shell_blocker(cx, |_, _| None));
        #[cfg(unix)]
        let (ptys, shell, ws) = {
            use detached_core::proc::pty::CommandBuilder;

            let ptys = cx.read(crate::pty::Ptys::get);
            ptys.set_emulator(|_| {
                Ok(crate::pty::Emulator {
                    change: Box::new(|_| {}),
                    snapshot: None,
                })
            });
            let ws = scope.id().workspace.clone();
            let place = crate::pty::Place::new(ws.clone(), tree.clone());
            let sh = Some(CommandBuilder::new("/bin/sh"));
            let shell = ptys.open_shell(place, sh, None).unwrap();
            assert!(ptys.keeps(&ws, shell));
            (ptys, shell, ws)
        };
        assert!(matches!(remove(cx), WriteOutcome::Confirmed(_)));
        assert!(!tree.exists());
        #[cfg(unix)]
        assert!(!ptys.keeps(&ws, shell));
    }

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
        assert_eq!(sync(cx, SyncOp::Fetch).unwrap(), None);
        let status = |cx: &App| Repo::get_in(cx, scope.id(), &path)?.status().cloned();
        wait_until(cx, |cx| status(cx).is_some_and(|s| s.behind == 1));
        assert!(matches!(
            sync(cx, SyncOp::Pull).unwrap(),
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

    #[gpui::test]
    fn an_unlisted_repository_is_refused_except_removing_its_listed_worktree(
        cx: &mut TestAppContext,
    ) {
        let sb = Sandbox::new();
        let outside = sb.clone_pair("outside");
        let other = sb.clone_pair("other");
        let repos = sb.path("repos");
        std::fs::create_dir_all(&repos).unwrap();
        let listed = repos.join("orphan");
        let unlisted = sb.path("unlisted");
        let listed_path = listed.display().to_string();
        let unlisted_path = unlisted.display().to_string();
        sb.git(
            &outside,
            &["worktree", "add", "-qb", "orphan", &listed_path],
        );
        sb.git(
            &outside,
            &["worktree", "add", "-qb", "unlisted", &unlisted_path],
        );
        sb.state
            .add_folder(None, repos.display().to_string())
            .unwrap();
        let Sandbox { dir: _dir, state } = sb;
        cx.update(|cx| crate::init(Arc::new(state), cx));
        wait_until(cx, |cx| !invalidate::rescanning(cx));
        let foreground = cx.foreground_executor().clone();
        let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
        let (main, tree) = cx.read(|cx| {
            let repos = Workspace::get(cx).repos_in(scope.id());
            let wt = repos.iter().find(|r| r.worktree_of.is_some()).unwrap();
            (wt.worktree_of.clone().unwrap(), wt.path.clone())
        });
        let run = |repo: String, edit: WorktreeEdit| {
            foreground.block_test(cx.read(|cx| scope.edit_worktree(cx, repo, edit)))
        };
        let refused = |outcome: WriteOutcome<String>| matches!(outcome, WriteOutcome::Refused(e) if e.to_string().contains("no longer listed"));
        assert!(refused(run(
            main.clone(),
            WorktreeEdit::Create {
                branch: "nope".into(),
            },
        )));
        assert!(refused(run(
            main.clone(),
            WorktreeEdit::Remove {
                path: unlisted_path,
                force: false,
            },
        )));
        assert!(refused(run(
            other.display().to_string(),
            WorktreeEdit::Remove {
                path: tree.clone(),
                force: false,
            },
        )));
        assert!(matches!(
            run(
                main,
                WorktreeEdit::Remove {
                    path: tree,
                    force: false,
                },
            ),
            WriteOutcome::Confirmed(_)
        ));
        assert!(!listed.exists());
        assert!(unlisted.exists());
    }

    #[gpui::test]
    fn manual_fetch_and_prune_invalidate_linked_worktrees_in_the_same_family(
        cx: &mut TestAppContext,
    ) {
        use crate::resource::{self, Interest, On, Policy};

        let sb = Sandbox::new();
        let main = sb.clone_pair("project");
        let editor = sb.clone_pair("editor");
        sb.git(&main, &["push", "-q", "origin", "main:topic"]);
        let tree = sb.path("topic");
        let tree_arg = tree.display().to_string();
        sb.git(
            &main,
            &[
                "worktree",
                "add",
                "--track",
                "-qb",
                "topic",
                &tree_arg,
                "origin/topic",
            ],
        );
        let main_path = main.display().to_string();
        sb.state.add_folder(None, main_path.clone()).unwrap();

        sb.git(&editor, &["fetch", "-q"]);
        sb.git(
            &editor,
            &["switch", "-qc", "topic", "--track", "origin/topic"],
        );
        sb.commit(&editor, "g", "new\n", "incoming");
        sb.git(&editor, &["push", "-q", "origin", "topic"]);

        let Sandbox { dir: _dir, state } = sb;
        cx.update(|cx| crate::init(Arc::new(state), cx));
        wait_until(cx, |cx| !invalidate::rescanning(cx));

        let (scope, wt_path) = cx.read(|cx| {
            let w = Workspace::get(cx);
            let wt = w
                .repos()
                .iter()
                .find(|r| r.worktree_of.is_some())
                .unwrap()
                .path
                .clone();
            (w.scope().clone(), wt)
        });
        let make = |cx: &mut App, key: &str, on: On| {
            let r = resource::named(
                cx,
                scope.clone(),
                key.into(),
                Policy {
                    fresh_for: None,
                    poll: None,
                },
                vec![on],
                |_, _| Task::ready(Ok(())),
            );
            Interest::new(r, cx)
        };
        let wt_fetched = cx.update(|cx| make(cx, "wt.fetched", On::Fetched(wt_path.clone())));
        let wt_refs = cx.update(|cx| make(cx, "wt.refs", On::Refs(wt_path.clone())));
        wait_until(cx, |cx| {
            wt_fetched.loaded(cx).is_some()
                && wt_refs.loaded(cx).is_some()
                && Repo::get_in(cx, scope.id(), &wt_path)
                    .and_then(Repo::status)
                    .is_some()
        });
        let fetched_before = cx.read(|cx| wt_fetched.read(cx).loads());
        let refs_before = cx.read(|cx| wt_refs.read(cx).loads());

        let foreground = cx.foreground_executor().clone();
        foreground
            .block_test(cx.read(|cx| scope.sync(cx, main_path.clone(), SyncOp::Fetch)))
            .unwrap();
        wait_until(cx, |cx| {
            wt_fetched.read(cx).loads() > fetched_before
                && Repo::get_in(cx, scope.id(), &wt_path)
                    .and_then(Repo::status)
                    .is_some_and(|s| s.behind == 1)
        });
        assert_eq!(
            cx.read(|cx| wt_refs.read(cx).loads()),
            refs_before,
            "fetching main must not reload linked worktree logs via On::Refs"
        );

        let fetched_before_prune = cx.read(|cx| wt_fetched.read(cx).loads());
        foreground
            .block_test(cx.read(|cx| scope.sync(cx, main_path, SyncOp::Prune)))
            .unwrap();
        wait_until(cx, |cx| wt_fetched.read(cx).loads() > fetched_before_prune);
    }
}
