//! What the pipelines of the missions' merge requests were at when a page last read them.

use std::collections::HashMap;

use gpui_kit::{App, Global};
use kernel::calls::ScopeId;
use kernel::forge as kforge;
use kernel::repo::Repo;
use kernel::workspace::Workspace;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pipe {
    /// Not read at this commit, so nobody can say that it passed.
    Unread,
    /// Its server could not be read.
    Unknown,
    Failed,
    /// Cancelled or waiting for a person's approval.
    Stopped,
    /// That of the merge request with this number.
    Runs(u64),
    /// It passed, or there is none.
    Calm,
}

/// By checkout, with the commit it was read at.
#[derive(Default)]
struct Seen(HashMap<(ScopeId, String), (String, Pipe)>);

impl Global for Seen {}

/// Its key and its commit; `path` may name it by an alias.
fn place(path: &str, cx: &App) -> Option<((ScopeId, String), String)> {
    let repo = Repo::get(cx, path)?;
    let scope = Workspace::get(cx).scope().id().clone();
    Some(((scope, repo.path.clone()), repo.status()?.head.clone()?))
}

/// Keeps what `path` is at; whether that is news.
pub(super) fn keep(path: &str, at: Pipe, cx: &mut App) -> bool {
    let Some((key, head)) = place(path, cx) else {
        return false;
    };
    let seen = &mut cx.default_global::<Seen>().0;
    // A server that is down takes away nothing it said of this commit before.
    if at == Pipe::Unknown && seen.get(&key).is_some_and(|(of, _)| *of == head) {
        return false;
    }
    let new = (head, at);
    seen.insert(key, new.clone()).as_ref() != Some(&new)
}

pub(super) fn of(path: &str, cx: &App) -> Pipe {
    let Some(status) = Repo::get(cx, path).and_then(Repo::status) else {
        return Pipe::Unread;
    };
    let seen = place(path, cx).and_then(|(key, head)| {
        let (at, pipe) = cx.try_global::<Seen>()?.0.get(&key)?;
        (*at == head).then_some(*pipe)
    });
    match seen {
        Some(Pipe::Runs(mr)) if !followed(path, mr, cx) => Pipe::Unread,
        Some(pipe) => pipe,
        // Only a pushed branch has a merge request.
        None if status.upstream.is_some() => Pipe::Unread,
        None => Pipe::Calm,
    }
}

/// Whether a page still reads the pipelines of `mr`, so that their end will be seen.
fn followed(path: &str, mr: u64, cx: &App) -> bool {
    let scope = Workspace::get(cx).scope().id();
    kforge::loaded_pipelines_in(cx, scope, path, Some(mr))
        .is_some_and(|r| r.read(cx).error.is_none())
}
