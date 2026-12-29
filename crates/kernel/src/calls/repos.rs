use std::collections::{HashMap, HashSet};
use std::path::Path;

use detached_core::api;
use detached_core::error::Result;
use detached_core::git::branches::{own_commit_subjects, own_commit_subjects_for_branches};
use detached_core::git::clone;
use detached_core::state::AppState;
use detached_core::tracker::extract_keys;
use detached_core::types::{
    Branches, CheckoutResult, CheckoutTarget, DeleteResult, Folders, RepoInfo,
};
use gpui::{App, Task};
use serde::{Deserialize, Serialize};

use super::{Call, Reply, Scope, ScopeId, invalid};
use crate::activity::{self, Activity};
use crate::blocking;
use crate::invalidate::{self, RepoList};
use crate::workspace::Workspace;

/// The label of the operation that clones a link.
pub const CLONE: &str = "Clone";

/// The folder a clone of `url` gets in `parent`; its operation has it for a repository.
pub fn clone_path(url: &str, parent: &str) -> String {
    let name = clone::folder_of(url).unwrap_or(url);
    detached_core::any_path::join(parent, name)
}

/// What the commits beyond the default branch are asked of.
#[derive(Serialize, Deserialize)]
pub enum OwnCommits {
    Rev {
        rev: String,
        upstream: Option<String>,
    },
    /// Each branch whose name has no key of `projects`.
    Branches {
        branches: Branches,
        projects: HashSet<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum WorkspaceEdit {
    AddFolder(String),
    AddKnowledgeFolder(String),
    /// Clones the link into a new folder of `parent`.
    Clone {
        url: String,
        parent: String,
    },
    RemoveFolder(String),
    ExcludeRepo(String),
    IncludeRepo {
        workspace: String,
        path: String,
    },
    Relocate {
        from: String,
        to: String,
    },
    SetReadOnly {
        path: String,
        read_only: bool,
    },
    Save {
        name: String,
        from: Option<String>,
    },
    Remove(String),
    Refresh,
}

#[derive(Serialize, Deserialize)]
pub enum BranchEdit {
    Checkout(CheckoutTarget),
    Create {
        name: String,
        start: String,
        checkout: bool,
    },
    Delete {
        name: String,
        force: bool,
    },
    SetUpstream {
        branch: String,
        upstream: Option<String>,
    },
    DeleteRemote {
        remote: String,
        name: String,
        /// Whether commits that only it holds are answered instead.
        #[serde(default)]
        asks: bool,
    },
}

#[derive(Serialize, Deserialize)]
pub enum BranchResult {
    Done,
    CheckedOut(CheckoutResult),
    Created(Option<std::result::Result<CheckoutResult, String>>),
    Deleted(DeleteResult),
}

impl Scope {
    pub fn folders(&self, cx: &App, path: Option<String>) -> Task<Result<Folders>> {
        self.query(cx, Call::Folders { path }, |reply| match reply {
            Reply::Folders(folders) => Ok(folders),
            _ => Err(invalid()),
        })
    }

    /// The repositories in a folder that is not added yet.
    pub fn find_repos(&self, cx: &App, folder: String) -> Task<Result<Vec<RepoInfo>>> {
        self.query(cx, Call::FindRepos { folder }, |reply| match reply {
            Reply::FoundRepos(repos) => Ok(repos),
            _ => Err(invalid()),
        })
    }

    pub fn branches(&self, cx: &App, repo: String) -> Task<Result<Branches>> {
        self.query(cx, Call::Branches { repo }, |reply| match reply {
            Reply::Branches(branches) => Ok(branches),
            _ => Err(invalid()),
        })
    }

    /// The subjects of a repository's own commits: by branch, as `local:<name>` and
    /// `remote:<remote>/<name>`, or by the asked commit.
    pub fn own_commits(
        &self,
        cx: &App,
        repo: String,
        of: OwnCommits,
    ) -> Task<Result<HashMap<String, Vec<String>>>> {
        self.query(cx, Call::OwnCommits { repo, of }, |reply| match reply {
            Reply::OwnCommits(subjects) => Ok(subjects),
            _ => Err(invalid()),
        })
    }

    pub fn edit_workspace(&self, cx: &App, edit: WorkspaceEdit) -> Task<Result<Option<String>>> {
        self.edit(cx, Call::EditWorkspace(edit), |reply| match reply {
            Reply::WorkspaceEdited(id) => Ok(id),
            _ => Err(invalid()),
        })
    }

    pub fn edit_branch(
        &self,
        cx: &App,
        repo: String,
        edit: BranchEdit,
    ) -> Task<Result<BranchResult>> {
        self.edit(cx, Call::EditBranch { repo, edit }, |reply| match reply {
            Reply::BranchEdited(result) => Ok(result),
            _ => Err(invalid()),
        })
    }
}

/// Runs `edits` one after another in the workspace of `scope`, which may be out of sight by now.
pub fn edit_workspaces(scope: &ScopeId, edits: Vec<WorkspaceEdit>, cx: &mut App) {
    let Some(scope) = Workspace::get(cx).scope_in(scope).cloned() else {
        return activity::say("Host workspace is unavailable", true, cx);
    };
    crate::spawn(cx, async move |cx| {
        for edit in edits {
            let done = cx.update(|cx| scope.edit_workspace(cx, edit));
            if let Err(error) = done.await {
                return cx.update(|cx| activity::say(error.to_string(), true, cx));
            }
        }
    })
    .detach();
}

pub(super) fn own_commits(core: &AppState, id: u64, repo: &str, of: OwnCommits) -> Result<Reply> {
    let (env, repo) = (core.env(), Path::new(repo));
    let subjects = match of {
        OwnCommits::Rev { rev, upstream } => {
            let own = own_commit_subjects(&env, repo, &rev, upstream.as_deref())?;
            HashMap::from([(rev, own)])
        }
        OwnCommits::Branches { branches, projects } => core.op(id, |cancel| {
            let named = |name: &str| !extract_keys(name, &projects).is_empty();
            own_commit_subjects_for_branches(&env, repo, &branches, named, cancel)
        })?,
    };
    Ok(Reply::OwnCommits(subjects))
}

pub(super) fn edit_workspace(
    edit: WorkspaceEdit,
    scope: &ScopeId,
    cx: &mut App,
) -> Task<Result<Reply>> {
    if matches!(edit, WorkspaceEdit::Refresh) {
        invalidate::rescan(cx);
        return Task::ready(Ok(Reply::WorkspaceEdited(None)));
    }
    let core = crate::core(cx).clone();
    let id = match &edit {
        WorkspaceEdit::IncludeRepo { workspace, .. } => workspace.clone(),
        _ => scope.workspace.clone(),
    };
    let workspace = (!id.is_empty()).then(|| id.clone());
    let removed_ws = match &edit {
        WorkspaceEdit::Remove(id) => Some(id.clone()),
        _ => None,
    };
    let done = if let WorkspaceEdit::Clone { url, parent } = edit {
        clone_repo(url, parent, scope, cx)
    } else {
        blocking::run(cx, move || change_workspace(&core, id, edit))
    };
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let (id, list) = done.await?;
            cx.update(|cx| {
                if let Some(ws) = removed_ws {
                    let scope = ScopeId::local(ws.clone());
                    crate::chat::close_workspace(&ws, cx);
                    crate::resource::input(cx, crate::resource::Input::Revoked(&scope));
                    crate::session::history_changed(cx);
                }
                if let Some(list) = list {
                    invalidate::listed(cx, workspace.or_else(|| id.clone()), list);
                } else {
                    invalidate::rescan(cx);
                }
            });
            Ok(Reply::WorkspaceEdited(id))
        },
    )
}

type Changed = (Option<String>, Option<RepoList>);

fn change_workspace(core: &AppState, id: String, edit: WorkspaceEdit) -> Result<Changed> {
    let repos = match edit {
        WorkspaceEdit::AddFolder(path) => {
            let existing = (!id.is_empty()).then_some(id);
            let first = existing.is_none();
            let (id, repos) = api::add_folder_in(core, existing, path)?;
            let list = RepoList::for_workspace(core, &id, repos);
            return Ok((first.then_some(id), Some(list)));
        }
        WorkspaceEdit::AddKnowledgeFolder(path) => {
            let existing = (!id.is_empty()).then_some(id);
            let first = existing.is_none();
            let (id, repos) = api::add_folder_with_mode(core, existing, path, true)?;
            let list = RepoList::for_workspace(core, &id, repos);
            return Ok((first.then_some(id), Some(list)));
        }
        WorkspaceEdit::RemoveFolder(path) => api::remove_folder(core, id.clone(), path)?,
        WorkspaceEdit::ExcludeRepo(path) => api::exclude_repo(core, id.clone(), path)?,
        WorkspaceEdit::IncludeRepo { path, .. } => api::include_repo(core, id.clone(), path)?,
        WorkspaceEdit::Relocate { from, to } => api::relocate_repo(core, id.clone(), from, to)?,
        WorkspaceEdit::SetReadOnly { path, read_only } => {
            api::set_repo_read_only(core, id.clone(), path, read_only)?
        }
        WorkspaceEdit::Save { name, from } => {
            return api::save_workspace(core, name, from).map(|id| (Some(id), None));
        }
        WorkspaceEdit::Remove(id) => {
            return api::remove_workspace(core, id).map(|()| (None, None));
        }
        WorkspaceEdit::Clone { .. } | WorkspaceEdit::Refresh => unreachable!(),
    };
    Ok((None, Some(RepoList::for_workspace(core, &id, repos))))
}

fn clone_repo(url: String, parent: String, scope: &ScopeId, cx: &mut App) -> Task<Result<Changed>> {
    let existing = (!scope.workspace.is_empty()).then(|| scope.workspace.clone());
    let first = existing.is_none();
    let path = clone_path(&url, &parent);
    Activity::global(cx).update(cx, |activity, cx| {
        activity.run_op_in(
            scope.clone(),
            &path,
            CLONE,
            move |core, id, progress| {
                let (id, repos) = api::clone_repo(core, existing, &url, &parent, id, progress)?;
                let list = RepoList::for_workspace(core, &id, repos);
                Ok((first.then_some(id), Some(list)))
            },
            cx,
        )
    })
}

pub(super) fn edit_branch(
    repo: String,
    edit: BranchEdit,
    scope: &ScopeId,
    cx: &mut App,
) -> Task<Result<Reply>> {
    let scope = scope.clone();
    let path = repo.clone();
    let created = match &edit {
        BranchEdit::Create { name, start, .. } => Some((name.clone(), start.clone())),
        _ => None,
    };
    let done = if let BranchEdit::Checkout(target) = edit {
        Activity::global(cx).update(cx, |activity, cx| {
            activity.run_op_in(
                scope.clone(),
                &repo,
                "Checkout",
                move |core, _, _| api::checkout(core, &path, &target).map(BranchResult::CheckedOut),
                cx,
            )
        })
    } else if let BranchEdit::DeleteRemote { remote, name, asks } = edit {
        Activity::global(cx).update(cx, |activity, cx| {
            activity.run_op_in(
                scope.clone(),
                &repo,
                &format!("Delete {remote}/{name}"),
                move |core, id, progress| {
                    api::delete_remote_branch(core, &path, (&remote, &name), !asks, id, progress)
                        .map(BranchResult::Deleted)
                },
                cx,
            )
        })
    } else {
        let core = crate::core(cx).clone();
        blocking::run(cx, move || match edit {
            BranchEdit::Create {
                name,
                start,
                checkout,
            } => {
                api::create_branch(&core, &path, &name, &start)?;
                Ok(BranchResult::Created(checkout.then(|| {
                    api::checkout(&core, &path, &CheckoutTarget::Local { name })
                        .map_err(|error| error.to_string())
                })))
            }
            BranchEdit::Delete { name, force } => {
                api::delete_branch(&core, &path, &name, force).map(BranchResult::Deleted)
            }
            BranchEdit::SetUpstream { branch, upstream } => {
                api::set_upstream(&core, &path, &branch, upstream.as_deref())
                    .map(|()| BranchResult::Done)
            }
            BranchEdit::Checkout(_) | BranchEdit::DeleteRemote { .. } => unreachable!(),
        })
    };
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let result = done.await;
            let refreshed = cx.update(|cx| {
                if result.is_ok()
                    && let Some((branch, start)) = created
                {
                    crate::hooks::branch_created(&scope.workspace, &repo, &branch, &start, cx);
                }
                invalidate::refs(cx, &scope, &repo);
                if Workspace::get(cx).repo_in(&scope, &repo).is_some() {
                    invalidate::status_in(cx, &scope, &repo)
                } else {
                    Task::ready(())
                }
            });
            refreshed.await;
            result.map(Reply::BranchEdited)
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

    #[test]
    fn clone_path_keeps_the_parent_folders_path_syntax() {
        let url = "https://example.com/org/app.git";
        for (parent, want) in [
            ("/work/repos", "/work/repos/app"),
            ("/", "/app"),
            (r"C:\work\repos", r"C:\work\repos\app"),
            (r"C:\", r"C:\app"),
            (r"\\host\share\repos", r"\\host\share\repos\app"),
        ] {
            assert_eq!(clone_path(url, parent), want, "{parent}");
        }
    }

    #[gpui::test]
    fn an_inactive_host_workspace_can_be_edited_and_checked_out(cx: &mut TestAppContext) {
        let _client = crate::boot(cx);
        let mut host = cx.new_app();
        let sb = Sandbox::new();
        let repo = sb.clone_pair("project").to_str().unwrap().to_owned();
        let home = detached_core::os::canonical(&sb.path("home")).unwrap();
        let first = api::save_workspace(&sb.state, "First".into(), None).unwrap();
        let second = api::save_workspace(&sb.state, "Second".into(), None).unwrap();
        let Sandbox { dir: _host, state } = sb;
        let core = Arc::new(state);
        host.update(|cx| crate::init(core.clone(), cx));
        crate::wait_until(&mut host, |cx| !invalidate::rescanning(cx));

        let remote = host.read(|server| {
            cx.update(|cx| Remote::loopback("host".into(), first.clone(), server, cx))
        });
        let sibling = cx.update(|cx| {
            let scope = remote.read(cx).scope().clone();
            Remote::workspace(&scope, second.clone(), cx)
        });
        crate::wait_until(cx, |cx| sibling.read(cx).state() == &LinkState::Online);
        let scope = cx.read(|cx| sibling.read(cx).scope().clone());
        let foreground = cx.foreground_executor().clone();
        let folders = cx.read(|cx| scope.folders(cx, None));
        assert_eq!(
            std::path::Path::new(&foreground.block_test(folders).unwrap().path),
            home
        );
        let add = cx.read(|cx| scope.edit_workspace(cx, WorkspaceEdit::AddFolder(repo.clone())));
        foreground.block_test(add).unwrap();
        crate::wait_until(cx, |cx| Repo::get_in(cx, scope.id(), &repo).is_some());

        let create = cx.read(|cx| {
            scope.edit_branch(
                cx,
                repo.clone(),
                BranchEdit::Create {
                    name: "topic".into(),
                    start: "HEAD".into(),
                    checkout: true,
                },
            )
        });
        assert!(matches!(
            foreground.block_test(create).unwrap(),
            BranchResult::Created(Some(Ok(CheckoutResult::Switched { .. })))
        ));
        crate::wait_until(cx, |cx| {
            Repo::get_in(cx, scope.id(), &repo)
                .and_then(Repo::status)
                .and_then(|s| s.branch.as_deref())
                == Some("topic")
        });
        assert_eq!(api::list_repos(&core, &second)[0].path, repo);
        assert!(api::list_repos(&core, &first).is_empty());
        host.read(|cx| assert_eq!(Workspace::get(cx).id(), Some(first.as_str())));
        cx.read(|cx| assert!(api::get_settings(crate::core(cx)).workspaces.is_empty()));
    }

    #[gpui::test]
    fn removing_a_local_workspace_revokes_its_retained_resources(cx: &mut TestAppContext) {
        use crate::resource::{self, Policy};

        let _dir = crate::boot(cx);
        let ws = cx.read(|cx| api::save_workspace(crate::core(cx), "Temp".into(), None).unwrap());
        let scope = Scope::local(ws.clone());
        let id = scope.id().clone();
        let res = cx.update(|cx| {
            resource::named(
                cx,
                scope.clone(),
                "retained.test".into(),
                Policy {
                    fresh_for: None,
                    poll: None,
                },
                vec![],
                |_, _| Task::ready(Ok(1usize)),
            )
        });
        drop(res);
        assert!(cx.read(|cx| resource::find_named::<usize>(cx, &id, "retained.test").is_some()));

        let removed = cx.read(|cx| scope.edit_workspace(cx, WorkspaceEdit::Remove(ws.clone())));
        cx.foreground_executor().block_test(removed).unwrap();
        assert!(cx.read(|cx| resource::find_named::<usize>(cx, &id, "retained.test").is_none()));
    }
}
