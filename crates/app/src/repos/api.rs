//! What other verticals call to check out.

use detached_core::error::{Error, Result};
use detached_core::git::error_summary;
use detached_core::types::{CheckoutResult, RepoInfo};
use gpui_kit::{App, Context, Global, Subscription, Task, Window};

pub use detached_core::types::CheckoutTarget;

pub(crate) use super::list::{behind, open_add};
pub use super::picker::{RepoScope, apply_repo_scope, repo_controls, repo_menu};
pub(crate) use super::places::LOCAL_NAME;
pub use super::repository::{RepoTab, open, open_tab, register_tab, shown};

use super::sync::{Kind, pull_button, sync_one};
use super::{GlobalState, State, places};
use kernel::activity::{Activity, Level, Notice, ToastAction};
use kernel::calls::{BranchEdit, BranchResult, Scope, ScopeId, WorkspaceEdit};
use kernel::invalidate;
use kernel::repo::Repo;
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::controls::Button;

use crate::pages::{self, Work};
use crate::util::{folder_name, in_folder};

/// Moves the branch of `repo` forward to what its server has, and says how it went.
pub(crate) fn pull(repo: String, cx: &mut App) {
    sync_one(Kind::Pull, repo, cx);
}

/// Pulls the repositories in `behind`; none for a single one, which has a button of its own.
pub(crate) fn pull_all(behind: Vec<String>, cx: &mut App) -> Option<Button> {
    let id = Workspace::get(cx).scope().id().clone();
    let running = State::global(cx).read(cx).sync.get(&id);
    let pulling = running.is_some_and(|bulk| bulk.kind == Kind::Pull);
    (behind.len() > 1 || pulling).then(|| pull_button("today.pull", "Pull all", behind, cx))
}

/// Redraws `V` as Fetch and Pull of several repositories go on.
pub(crate) fn observe_sync<V: 'static>(cx: &mut Context<V>) -> Subscription {
    let state = State::global(cx);
    cx.observe(&state, |_, _, cx| cx.notify())
}

/// Home, with `repo` picked for the new mission.
pub(super) fn start_mission(repo: String, window: &mut Window, cx: &mut App) {
    let work = Work {
        repos: vec![repo],
        ..Work::default()
    };
    pages::new_work(work, window, cx);
}

/// Smart checkout with its dialogs and notices; the task ends after the repo's status refresh.
pub fn checkout(cx: &mut App, repo: &str, target: CheckoutTarget) -> Task<()> {
    let scope = Workspace::get(cx).scope().clone();
    checkout_in(cx, &scope, repo, target)
}

pub(crate) fn checkout_in(
    cx: &mut App,
    scope: &Scope,
    repo: &str,
    target: CheckoutTarget,
) -> Task<()> {
    let from = branch_before(cx, scope.id(), repo);
    let (name, rev) = match &target {
        CheckoutTarget::Rev { sha } => (kit::fmt::short_sha(sha, 10).to_string(), true),
        CheckoutTarget::Local { name } | CheckoutTarget::Remote { name, .. } => {
            (name.clone(), false)
        }
    };
    let repo = repo.to_string();
    let done = scope.edit_branch(cx, repo.clone(), BranchEdit::Checkout(target));
    let scope = scope.id().clone();
    kernel::spawn(cx, async move |cx| {
        let result = done.await.and_then(|reply| match reply {
            BranchResult::CheckedOut(result) => Ok(result),
            _ => Err(Error::Other("Invalid checkout result".into())),
        });
        cx.update(|cx| finish_checkout(cx, &scope, &repo, &name, from, rev, result));
        if !scope.is_local() {
            cx.update(|cx| invalidate::status_in(cx, &scope, &repo))
                .await;
        }
    })
}

pub(crate) fn branch_before(cx: &App, scope: &ScopeId, repo: &str) -> Option<String> {
    Repo::get_in(cx, scope, repo).and_then(|r| r.status()?.branch.clone())
}

pub(crate) fn finish_checkout(
    cx: &mut App,
    scope: &ScopeId,
    repo: &str,
    name: &str,
    from: Option<String>,
    rev: bool,
    result: Result<CheckoutResult>,
) {
    use CheckoutResult::{Carried, Switched};
    if !rev && matches!(result, Ok(Switched { .. } | Carried { .. })) {
        State::global(cx).update(cx, |s, _| {
            let list = s
                .recent
                .entry((scope.clone(), repo.to_owned()))
                .or_default();
            *list = recent(list, name, from.as_deref());
        });
    }
    let (notice, details) = match result {
        Ok(result) => checkout_notice(repo, name, result),
        Err(error) => {
            let details = error.to_string();
            let notice = Notice {
                level: Level::Error,
                title: format!("Checkout of {name} failed"),
                body: Some(error_summary(&details)),
                ..Notice::default()
            };
            (notice, Some(details))
        }
    };
    Activity::global(cx).update(cx, |activity, cx| {
        activity.notify_with_details(notice, details, cx);
    });
}

/// The branch that is checked out, and three before it.
const RECENT: usize = 4;

/// `name` first, then the branch left, then the rest.
fn recent(list: &[String], name: &str, from: Option<&str>) -> Vec<String> {
    let from = from.filter(|f| *f != name);
    let rest = list
        .iter()
        .map(String::as_str)
        .filter(|b| *b != name && Some(*b) != from);
    let all = [name].into_iter().chain(from).chain(rest);
    all.take(RECENT).map(String::from).collect()
}

fn checkout_notice(repo: &str, name: &str, r: CheckoutResult) -> (Notice, Option<String>) {
    let switched = |warning: Option<String>, carried: &str| {
        let notice = Notice {
            level: if warning.is_some() {
                Level::Warn
            } else {
                Level::Info
            },
            title: format!("Checked out {name}{carried}"),
            body: warning.as_deref().map(error_summary),
            ..Notice::default()
        };
        (notice, warning)
    };
    match r {
        CheckoutResult::Switched { warning } => switched(warning, ""),
        CheckoutResult::Carried { warning } => switched(warning, ", local changes carried over"),
        CheckoutResult::Refused { error } => (
            Notice {
                level: Level::Error,
                title: format!("Checkout of {name} refused"),
                body: Some(error_summary(&error)),
                ..Notice::default()
            },
            Some(error),
        ),
        CheckoutResult::StashKept {
            stash,
            stash_message,
            conflicts,
            on_original_branch,
            error,
        } => (
            Notice {
                level: Level::Error,
                title: if on_original_branch {
                    format!("Checkout of {name} failed, your changes are kept in a stash")
                } else {
                    format!("Checked out {name}, your changes did not apply cleanly")
                },
                body: Some(format!(
                    "{}\nStash kept: {stash_message} ({}){}",
                    error_summary(&error),
                    kit::fmt::short_sha(&stash, 10),
                    if conflicts.is_empty() {
                        ""
                    } else {
                        "\nConflicts:"
                    }
                )),
                repo: Some(repo.into()),
                files: conflicts,
                ..Notice::default()
            },
            Some(error),
        ),
    }
}

pub(crate) fn workspace_then(
    scope: &Scope,
    edit: WorkspaceEdit,
    cx: &App,
    then: impl FnOnce(Option<String>, &mut App) + 'static,
) -> Task<()> {
    let done = scope.edit_workspace(cx, edit);
    kernel::spawn(cx, async move |cx| {
        let result = done.await;
        cx.update(|cx| match result {
            Ok(id) => then(id, cx),
            Err(error) => kernel::activity::say(error.to_string(), true, cx),
        });
    })
}

/// Takes a repository off the list, or a whole added folder, with `Undo` in the notice.
pub(super) fn take_off(scope: &Scope, path: String, cx: &mut App) {
    let folder = is_added(scope, &path, cx);
    let w = Workspace::get(cx);
    let inside = |r: &&RepoInfo| in_folder(&r.path, &path);
    let inside: Vec<_> = w.repos().iter().filter(inside).collect();
    let locked: Vec<_> = inside.iter().filter(|r| r.read_only).collect();
    let undo = match folder {
        true if !locked.is_empty() && locked.len() == inside.len() => {
            vec![WorkspaceEdit::AddKnowledgeFolder(path.clone())]
        }
        _ => {
            let workspace = scope.id().workspace.clone();
            let back = match (folder, path.clone()) {
                (true, path) => WorkspaceEdit::AddFolder(path),
                (false, path) => WorkspaceEdit::IncludeRepo { workspace, path },
            };
            let lock = locked.iter().map(|r| WorkspaceEdit::SetReadOnly {
                path: r.path.clone(),
                read_only: true,
            });
            [back].into_iter().chain(lock).collect()
        }
    };
    let undo = ToastAction::EditWorkspace {
        scope: scope.id().clone(),
        edits: undo,
    };
    let said = Notice {
        title: format!("{} is off the list", folder_name(&path)),
        action: Some(("Undo".into(), undo)),
        duration_ms: Some(10_000),
        ..Notice::default()
    };
    workspace_then(scope, off(path, folder), cx, |_, cx| {
        kernel::activity::notify(said, cx);
    })
    .detach();
}

/// Puts the repository in the folder `now` in the place of the one at `path`.
pub(super) fn relocate(scope: &Scope, path: String, now: String, cx: &mut App) {
    let folder = is_added(scope, &path, cx);
    let edits = [WorkspaceEdit::AddFolder(now), off(path, folder)];
    kernel::calls::edit_workspaces(scope.id(), edits.into(), cx);
}

/// Whether the folder at `path` was added itself, not found in an added one.
fn is_added(scope: &Scope, path: &str, cx: &App) -> bool {
    let all = Settings::in_scope(cx, scope.id()).map_or(&[][..], |s| &s.workspaces);
    let of = all.iter().find(|w| w.id == scope.id().workspace);
    of.is_some_and(|w| w.folders.iter().any(|f| f == path))
}

fn off(path: String, folder: bool) -> WorkspaceEdit {
    match folder {
        true => WorkspaceEdit::RemoveFolder(path),
        false => WorkspaceEdit::ExcludeRepo(path),
    }
}

pub(crate) fn cancel_selection(cx: &mut App) {
    if let Some(g) = cx.try_global::<GlobalState>() {
        g.0.clone().update(cx, |s, _| s.selection.clear());
    }
}

pub(crate) fn remove_host_scopes(host: &str, cx: &mut App) {
    if let Some(g) = cx.try_global::<GlobalState>() {
        g.0.clone().update(cx, |s, _| {
            s.selection.clear();
            s.hosts.retain(
                |id, _| !matches!(&id.machine, kernel::calls::Machine::Host(h) if h == host),
            );
        });
    }
}

pub(crate) fn open_places_sessions(query: String, window: &mut Window, cx: &mut App) {
    places::open_sessions(query, window, cx);
}

/// Goes to a workspace of any machine, and there to `session` if given.
pub(crate) fn open_place(
    target: ScopeId,
    session: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    places::open(target, session, window, cx);
}

struct WorkspaceActivity(fn(&App) -> (usize, usize));

impl Global for WorkspaceActivity {}

/// Counts working and waiting missions in the workspace open in this window.
pub(crate) fn register_workspace_activity(cx: &mut App, f: fn(&App) -> (usize, usize)) {
    cx.set_global(WorkspaceActivity(f));
}

pub(super) fn workspace_activity(cx: &App) -> Option<(usize, usize)> {
    Some((cx.try_global::<WorkspaceActivity>()?.0)(cx))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice(r: CheckoutResult) -> (Level, String, Option<String>) {
        let (n, _) = checkout_notice("/r", "other", r);
        (n.level, n.title, n.body)
    }

    #[test]
    fn a_switch_is_info_or_warn_with_its_warning_and_says_when_changes_came_along() {
        let switched = CheckoutResult::Switched { warning: None };
        assert_eq!(
            notice(switched),
            (Level::Info, "Checked out other".into(), None)
        );
        let carried = CheckoutResult::Carried {
            warning: Some("hook failed".into()),
        };
        let title = "Checked out other, local changes carried over".to_string();
        assert_eq!(
            notice(carried),
            (Level::Warn, title, Some("hook failed".into()))
        );
    }

    #[test]
    fn a_refusal_is_an_error_with_its_reason() {
        let refused = CheckoutResult::Refused {
            error: "would be overwritten".into(),
        };
        let title = "Checkout of other refused".to_string();
        assert_eq!(
            notice(refused),
            (Level::Error, title, Some("would be overwritten".into()))
        );
    }

    #[test]
    fn a_kept_stash_is_named_with_its_conflicts_on_or_off_the_original_branch() {
        let kept = |on_original_branch, conflicts: &[&str]| CheckoutResult::StashKept {
            stash: "0123456789abcdef".into(),
            stash_message: "detached: main -> other".into(),
            conflicts: conflicts.iter().map(|c| c.to_string()).collect(),
            on_original_branch,
            error: "CONFLICT".into(),
        };
        let (n, _) = checkout_notice("/r", "other", kept(false, &["README.md"]));
        assert_eq!(n.level, Level::Error);
        assert_eq!(
            n.title,
            "Checked out other, your changes did not apply cleanly"
        );
        let body = "CONFLICT\nStash kept: detached: main -> other (0123456789)\nConflicts:";
        assert_eq!(n.body.as_deref(), Some(body));
        assert_eq!(
            (n.repo.as_deref(), &n.files[..]),
            (Some("/r"), &["README.md".to_string()][..])
        );

        let (n, _) = checkout_notice("/r", "other", kept(true, &[]));
        let title = "Checkout of other failed, your changes are kept in a stash";
        assert_eq!(n.title, title);
        let body = "CONFLICT\nStash kept: detached: main -> other (0123456789)";
        assert_eq!(n.body.as_deref(), Some(body));
    }

    #[test]
    fn recent_puts_the_branch_first_and_the_one_left_second_without_repeats_up_to_4() {
        let list = |l: &[&str]| l.iter().map(|b| b.to_string()).collect::<Vec<_>>();
        assert_eq!(recent(&[], "a", None), ["a"]);
        assert_eq!(
            recent(&list(&["x", "a", "main"]), "a", Some("main")),
            ["a", "main", "x"]
        );
        assert_eq!(recent(&list(&["main"]), "main", Some("main")), ["main"]);
        assert_eq!(
            recent(&list(&["1", "2", "3"]), "a", Some("b")),
            ["a", "b", "1", "2"]
        );
    }
}
