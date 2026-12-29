//! The repositories in their own folders: their branch, their changes and what comes next.

use detached_core::sessions::MAIN;
use detached_core::types::{RepoInfo, RepoStatus};
use gpui_kit::{App, InteractiveElement, IntoElement, MouseButton, ParentElement, Window, div};
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::Icon;
use kit::controls::button;
use kit::patterns::{ListRow, Section, list_row, section};
use kit::tokens::ICON_SMALL;

use super::super::changes;
use super::super::tell::tell_repo;
use crate::repos::status::{RemoteStand, remote_stand, stands};
use crate::{repos, sessions};

type Open = fn(String, &mut Window, &mut App);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Commit,
    Push,
    Pull,
}

fn step(status: &RepoStatus) -> Option<Step> {
    if status.in_progress.is_some() {
        return None;
    }
    if !status.changes.is_empty() {
        return Some(Step::Commit);
    }
    match remote_stand(status) {
        RemoteStand::NotPushed => Some(Step::Push),
        RemoteStand::Tracked { ahead, .. } if ahead > 0 => Some(Step::Push),
        RemoteStand::Tracked { behind, .. } if behind > 0 => Some(Step::Pull),
        RemoteStand::Tracked { .. } | RemoteStand::None => None,
    }
}

pub(crate) fn has_work(status: &RepoStatus) -> bool {
    status.in_progress.is_some() || step(status).is_some()
}

/// Where it stands: `main, 1 to push, 2 files not committed`.
fn words(status: &RepoStatus) -> String {
    let branch = status.branch.as_deref().unwrap_or("no branch");
    let (_, stands) = stands(status);
    let words: Vec<_> = std::iter::once(branch.to_owned()).chain(stands).collect();
    words.join(", ")
}

fn go(step: Step, repo: &str, name: &str, status: &RepoStatus, window: &mut Window, cx: &mut App) {
    let branch = status.branch.as_deref().unwrap_or("HEAD");
    let ask = match step {
        Step::Pull => return repos::pull(repo.to_owned(), cx),
        Step::Commit => format!("Commit the work that is not committed yet in {name}."),
        Step::Push if status.behind > 0 => {
            format!("Bring what is new on the server into `{branch}` of {name}, then push it.")
        }
        Step::Push => format!("Push `{branch}` of {name}."),
    };
    if !Workspace::get(cx).switching() {
        sessions::enter(MAIN, window, cx);
    }
    tell_repo(repo.to_owned(), ask, cx).detach();
}

/// The row of a repository with its next step; a click on it is `open`.
pub(crate) fn checkout(at: usize, repo: &RepoInfo, open: Open, cx: &App) -> ListRow {
    let (path, name) = (&repo.path, &repo.name);
    let shown = path.clone();
    let row = list_row(("mission.checkout", at), name.clone())
        .leading(Icon::Repo.size(ICON_SMALL))
        .on_click(move |_, w, cx| open(shown.clone(), w, cx));
    let status = match Repo::get(cx, path).and_then(|r| r.status.as_ref()) {
        None => {
            let state = match Workspace::get(cx).scope().is_connected() {
                true => "Reading…",
                false => "Offline",
            };
            return row.under(state);
        }
        Some(Err(error)) => {
            let error = crate::util::first_line(error);
            return row.tone(Tone::Bad).under(error.to_string());
        }
        Some(Ok(status)) => status,
    };
    let row = row.under(words(status));
    if repo.read_only {
        return row;
    }
    let Some(step) = step(status) else {
        return row;
    };
    let (label, icon, tip) = match step {
        Step::Commit => ("Commit", Icon::Agent, "Asks the agent to commit"),
        Step::Push => ("Push", Icon::Agent, "Asks the agent to push"),
        Step::Pull => ("Pull", Icon::Down, "Brings in what is new on the server"),
    };
    let (path, name, status) = (path.clone(), name.clone(), status.clone());
    let next = button(("mission.checkout.next", at), label)
        .icon(icon)
        .tip(tip)
        .on_click(move |_, w, cx| go(step, &path, &name, &status, w, cx));
    // A press on the button is not one on the row.
    let next = div()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(next);
    row.trailing(next.into_any_element())
}

/// Nothing without repositories.
pub(super) fn group(cx: &App) -> Option<Section> {
    let repos = Workspace::get(cx).session_repos();
    let rows = repos.iter().enumerate();
    let rows: Vec<_> = rows
        .map(|(at, repo)| checkout(at, repo, changes::show_repo, cx))
        .collect();
    (!rows.is_empty()).then(|| {
        section("mission.checkouts", "Repositories")
            .count(rows.len())
            .rows(rows)
    })
}

#[cfg(test)]
mod tests {
    use detached_core::types::{FileChange, InProgress};

    use super::*;

    fn status(files: usize, ahead: u32, behind: u32) -> RepoStatus {
        let file = FileChange {
            path: "a".into(),
            orig_path: None,
            index: '.',
            worktree: 'M',
            conflicted: false,
        };
        RepoStatus {
            branch: Some("main".into()),
            head: Some("0123456789".into()),
            upstream: Some("origin/main".into()),
            upstream_gone: false,
            unpushed: false,
            ahead,
            behind,
            changes: vec![file; files],
            last_commit: None,
            in_progress: None,
        }
    }

    #[test]
    fn a_repository_commits_first_then_pushes_and_pulls_when_nothing_is_its_own() {
        assert_eq!(step(&status(2, 1, 1)), Some(Step::Commit));
        assert_eq!(step(&status(0, 1, 1)), Some(Step::Push));
        assert_eq!(step(&status(0, 0, 1)), Some(Step::Pull));
        assert_eq!(step(&status(0, 0, 0)), None);
        let stopped = RepoStatus {
            in_progress: Some(InProgress::Merge),
            ..status(1, 0, 0)
        };
        assert_eq!(step(&stopped), None, "a merge ends first");
        assert!(has_work(&stopped));
        assert_eq!(
            words(&stopped),
            "main, a merge is not finished, 1 file not committed"
        );
        assert!(has_work(&status(0, 0, 1)));
        assert!(!has_work(&status(0, 0, 0)));
        let said = "main, 3 to pull, 1 to push, 2 files not committed";
        assert_eq!(words(&status(2, 1, 3)), said);
        assert_eq!(words(&status(0, 0, 0)), "main");

        let never_pushed = RepoStatus {
            branch: Some("feat".into()),
            upstream: None,
            unpushed: true,
            ..status(0, 0, 0)
        };
        assert_eq!(step(&never_pushed), Some(Step::Push));
        assert!(has_work(&never_pushed));
        assert_eq!(words(&never_pushed), "feat, not pushed");

        let no_remote = RepoStatus {
            upstream: None,
            unpushed: false,
            ..status(0, 0, 0)
        };
        assert_eq!(step(&no_remote), None);
        assert!(!has_work(&no_remote));
        assert_eq!(words(&no_remote), "main");
    }
}
