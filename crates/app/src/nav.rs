use gpui_kit::{App, Window};
use kernel::{
    doc::{DocRef, Location},
    nav,
    workspace::Workspace,
};

use crate::actions::{self, Registration};
use crate::dock::{focus_seen, open_history};
use crate::pages;

pub fn register(cx: &mut App) -> Vec<Registration> {
    let back = |w: &mut Window, cx: &mut App| travel(false, w, cx);
    let forward = |w: &mut Window, cx: &mut App| travel(true, w, cx);
    vec![
        actions::register(cx, "nav.back", back),
        actions::register(cx, "nav.forward", forward),
    ]
}

fn visible(loc: &Location, repo: Option<&str>, cx: &App) -> bool {
    if let Some(repo) = repo {
        return loc.doc.is_none() && loc.repo == repo;
    }
    let repo = match &loc.doc {
        _ if !loc.repo.is_empty() => loc.repo.as_str(),
        Some(
            DocRef::Mr { repo, .. } | DocRef::Job { repo, .. } | DocRef::CheckLog { repo, .. },
        ) => repo.as_str(),
        None => "",
    };
    if loc.doc.is_some() && repo.is_empty() {
        return true;
    }
    Workspace::get(cx)
        .session_repos()
        .iter()
        .any(|r| r.path == repo)
}

/// Out of the peek first, then among the places of the mission or repository, then among the pages.
fn travel(forward: bool, w: &mut Window, cx: &mut App) {
    if pages::is_floating(w, cx) {
        if !forward && !pages::pop_over(w, cx) {
            pages::close_over(w, cx);
        }
        return;
    }
    let at = pages::current(w, cx);
    let repo = at.of.filter(|_| at.id == pages::REPOSITORY);
    if pages::is_open(pages::MISSION, w, cx) || repo.is_some() {
        while let Some(loc) = nav::step(cx, forward) {
            if visible(&loc, repo.as_deref(), cx) {
                return open_history(loc.into(), w, cx);
            }
        }
    }
    if pages::step(forward, w, cx) && pages::is_open(pages::MISSION, w, cx) {
        focus_seen(w, cx);
    }
}
