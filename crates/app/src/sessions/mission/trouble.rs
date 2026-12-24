//! What keeps the repositories of a mission from going on.

use detached_core::sessions::{MemberState, Workset};
use detached_core::types::InProgress;
use gpui_kit::{AnyElement, App, IntoElement};
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::controls::button;
use kit::patterns::banner;

use super::super::away::archive_now;
use super::super::provision;
use super::super::tell::tell;
use super::facts::set;

pub(super) fn banners(cx: &App) -> Vec<AnyElement> {
    let trees = set(cx).and_then(|set| trees(set, cx));
    let trees = trees.map(IntoElement::into_any_element);
    trees.into_iter().chain(stopped(cx)).collect()
}

/// Worktrees that are gone or could not be made, with what can be done about them.
fn trees(set: &Workset, cx: &App) -> Option<impl IntoElement + use<>> {
    let w = Workspace::get(cx);
    let broken: Vec<_> = (set.members.iter())
        .filter(|m| m.state != MemberState::Ready && m.state != MemberState::Provisioning)
        .collect();
    let first = broken.first()?;
    let state = match first.state.is_gone() {
        true => "its worktree is gone".to_owned(),
        false => first.state.label().to_lowercase(),
    };
    let names: Vec<_> = broken.iter().map(|m| w.name_of(&m.repo)).collect();
    let repos: Vec<_> = broken.iter().map(|m| m.repo.clone()).collect();
    let (archived, dropped, whole) = (set.clone(), set.id.clone(), set.clone());
    let out = button("mission.archive", "Archive")
        .quiet()
        .on_click(move |_, w, cx| archive_now(archived.clone(), w, cx));
    let less = button("mission.drop", "Go on without it")
        .quiet()
        .on_click(move |_, _, cx| provision::drop_members_now(dropped.clone(), repos.clone(), cx));
    let again = button("mission.recover", "Repair…")
        .on_click(move |_, w, cx| provision::recover(whole.clone(), w, cx));
    let words = format!("{}: {state}", names.join(", "));
    Some(
        banner("mission.trees", words)
            .tone(Tone::Waits)
            .button(out)
            .button(less)
            .button(again),
    )
}

pub(super) fn unfinished(op: &InProgress) -> &'static str {
    match op {
        InProgress::Merge => "a merge is not finished",
        InProgress::Rebase => "a rebase is not finished",
        InProgress::CherryPick => "a cherry-pick is not finished",
        InProgress::Revert => "a revert is not finished",
        InProgress::Bisect => "a bisect is not finished",
    }
}

/// Merges and rebases left in the middle, and work on no branch.
fn stopped(cx: &App) -> Vec<AnyElement> {
    let repos = Workspace::get(cx).session_repos().iter().enumerate();
    let one = |(at, repo): (usize, &detached_core::types::RepoInfo)| {
        let status = Repo::get(cx, &repo.path)?.status()?;
        let what = match &status.in_progress {
            Some(op) => unfinished(op),
            None if status.branch.is_none() && set(cx).is_some() => "it is on no branch",
            None => return None,
        };
        let words = format!("{}: {what}", repo.name);
        let ask = format!(
            "In {}, {what}. Bring it in order and say what you did.",
            repo.name
        );
        let ask = button("mission.order", "Ask the agent").on_click(move |_, _, cx| {
            tell(ask.clone(), cx);
        });
        Some(
            banner(("mission.stopped", at), words)
                .tone(Tone::Waits)
                .button(ask)
                .into_any_element(),
        )
    };
    repos.filter_map(one).collect()
}
