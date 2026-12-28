//! What keeps the repositories of a mission from going on.

use detached_core::sessions::{MemberState, Workset};
use gpui_kit::{AnyElement, App, IntoElement};
use kernel::activity::Activity;
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::controls::button;
use kit::patterns::banner;

use super::super::away::archive_now;
use super::super::provision;
use super::super::tell::tell;
use super::facts::{Facts, RepoFacts, set};
use crate::repos::status::unfinished;

pub(super) fn banners(facts: &Facts, cx: &App) -> Vec<AnyElement> {
    let trees = set(cx).and_then(|set| trees(set, cx));
    let trees = trees.map(IntoElement::into_any_element);
    trees.into_iter().chain(stopped(facts, cx)).collect()
}

/// Worktrees that are gone or could not be made, with what can be done about them.
fn trees(set: &Workset, cx: &App) -> Option<impl IntoElement + use<>> {
    let w = Workspace::get(cx);
    let broken: Vec<_> = (set.members.iter())
        .filter(|m| m.state != MemberState::Ready && m.state != MemberState::Provisioning)
        .collect();
    let first = broken.first()?;
    let names: Vec<_> = broken.iter().map(|m| w.name_of(&m.repo)).collect();
    let names = names.join(", ");
    let tag = provision::again(&set.id);
    let mut runs = Activity::global(cx).read(cx).ops_in(w.scope().id());
    if runs.any(|op| op.tag.as_ref() == Some(&tag)) {
        let words = format!("{names}: making the worktree again");
        return Some(banner("mission.trees", words).tone(Tone::Runs));
    }
    let state = first.state.label().to_lowercase();
    let repos: Vec<_> = broken.iter().map(|m| m.repo.clone()).collect();
    let gone = broken.iter().all(|m| m.state.is_gone());
    let (archived, dropped, whole) = (set.clone(), set.id.clone(), set.clone());
    let out = button("mission.archive", "Archive")
        .quiet()
        .on_click(move |_, w, cx| archive_now(archived.clone(), w, cx));
    let less = button("mission.drop", "Go on without it")
        .quiet()
        .on_click({
            let repos = repos.clone();
            move |_, _, cx| provision::drop_members_now(dropped.clone(), repos.clone(), cx)
        });
    let again = match gone {
        true => button("mission.again", "Make it again").on_click(move |_, w, cx| {
            provision::make_again(&whole, repos.clone(), w, cx);
        }),
        false => button("mission.recover", "Repair…")
            .on_click(move |_, w, cx| provision::recover(whole.clone(), w, cx)),
    };
    Some(
        banner("mission.trees", format!("{names}: {state}"))
            .tone(Tone::Waits)
            .button(out)
            .button(less)
            .button(again),
    )
}

/// Merges and rebases left in the middle, and work on no branch: each once, for all its repositories.
fn stopped(facts: &Facts, cx: &App) -> Vec<AnyElement> {
    let what = |repo: &RepoFacts| {
        let status = Repo::get(cx, &repo.path)?.status()?;
        match &status.in_progress {
            Some(op) => Some(unfinished(op)),
            None => (facts.row(&repo.path, cx)?.loose).then_some("the work is on no branch"),
        }
    };
    let mut all: Vec<(&str, Vec<&str>)> = Vec::new();
    for repo in &facts.repos {
        let Some(what) = what(repo) else { continue };
        match all.iter_mut().find(|(said, _)| *said == what) {
            Some((_, names)) => names.push(&repo.name),
            None => all.push((what, vec![&repo.name])),
        }
    }
    let one = |(at, (what, names)): (usize, (&str, Vec<&str>))| {
        let names = names.join(", ");
        let ask = format!("In {names}, {what}. Bring it in order and say what you did.");
        let ask = button("mission.order", "Ask the agent").on_click(move |_, _, cx| {
            tell(ask.clone(), cx).detach();
        });
        banner(("mission.stopped", at), format!("{names}: {what}"))
            .tone(Tone::Waits)
            .button(ask)
            .into_any_element()
    };
    all.into_iter().enumerate().map(one).collect()
}
