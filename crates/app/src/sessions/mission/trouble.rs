//! What keeps the repositories of a mission from going on.

use std::collections::BTreeMap;

use detached_core::sessions::{Member, MemberState, Workset};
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
    let mut trees = set(cx).map_or(vec![], |set| trees(set, cx));
    trees.extend(stopped(facts, cx));
    trees
}

/// Worktrees that are being made, are gone, or could not be made, with what can be done about them.
fn trees(set: &Workset, cx: &App) -> Vec<AnyElement> {
    let w = Workspace::get(cx);
    let scope = w.scope().clone();
    let tag = provision::again(&set.id);
    let mut runs = Activity::global(cx).read(cx).ops_in(w.scope().id());
    let again = runs.any(|op| op.tag.as_ref() == Some(&tag));
    let broken = set.members.iter().filter(|m| match m.state {
        MemberState::Ready => false,
        MemberState::Provisioning => m.error.is_some(),
        _ => true,
    });
    let (making, broken): (Vec<_>, Vec<_>) = broken.partition(|m| again || m.busy);
    let (gone, rest): (Vec<_>, Vec<_>) = broken.into_iter().partition(|m| m.state.is_gone());
    let names = |of: &[&Member]| {
        let names: Vec<_> = of.iter().map(|m| w.name_of(&m.repo)).collect();
        names.join(", ")
    };
    let making = (!making.is_empty()).then(|| {
        let end = if again { " again" } else { "" };
        let words = format!("{}: making the worktree{end}", names(&making));
        banner("mission.making", words).tone(Tone::Runs)
    });
    let trouble = |id, of: &[&Member], first: bool| {
        let mut states = BTreeMap::<_, Vec<_>>::new();
        for m in of {
            states.entry(m.state.label()).or_default().push(*m);
        }
        let states = states.iter();
        let words = states.map(|(state, of)| format!("{}: {}", names(of), state.to_lowercase()));
        let words = words.collect::<Vec<_>>().join("; ");
        let (scope, archived) = (scope.clone(), set.clone());
        let out = button("mission.archive", "Archive")
            .quiet()
            .on_click(move |_, w, cx| archive_now(scope.clone(), archived.clone(), w, cx));
        let banner = banner(id, words).tone(Tone::Waits);
        (!of.is_empty()).then(|| if first { banner.button(out) } else { banner })
    };
    let gone = trouble("mission.gone", &gone, true).map(|banner| {
        let repos: Vec<_> = gone.iter().map(|m| m.repo.clone()).collect();
        let (scope, id, less, whole) = (scope.clone(), set.id.clone(), repos.clone(), set.clone());
        let less = button("mission.drop", "Go on without it")
            .quiet()
            .on_click(move |_, _, cx| {
                provision::drop_members_now(scope.clone(), id.clone(), less.clone(), cx);
            });
        let again = button("mission.again", "Make it again").on_click(move |_, w, cx| {
            provision::make_again(&whole, repos.clone(), w, cx);
        });
        banner.button(less).button(again)
    });
    let rest = trouble("mission.trees", &rest, gone.is_none()).map(|banner| {
        let (scope, whole) = (scope.clone(), set.clone());
        banner.button(
            button("mission.recover", "Repair…").on_click(move |_, w, cx| {
                provision::recover(scope.clone(), whole.clone(), w, cx);
            }),
        )
    });
    let all = [making, gone, rest].into_iter().flatten();
    all.map(IntoElement::into_any_element).collect()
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
