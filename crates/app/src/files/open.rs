//! Files the system hands over: Finder, Explorer, `detached <file>` and a second process's socket call.

use std::path::PathBuf;

use detached_core::error::Error;
use detached_core::links::{self, LinkTarget};
use detached_core::sessions::MAIN;
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use gpui_kit::App;
use kernel::calls::{OpenedFile, Scope, ScopeId};
use kernel::doc::Doc;
use kernel::own::set_own;
use kernel::workspace::{self, View, Workspace};

/// The files among a command line's arguments, absolute; anything else is named on stderr.
pub fn cli_paths(args: &[String]) -> Vec<PathBuf> {
    let paths = args.iter().skip(1).filter(|a| !a.starts_with('-'));
    let file = |a: &String| {
        let path = std::path::absolute(a).unwrap_or(a.into());
        path.is_file().then_some(path).or_else(|| {
            eprintln!("not a file: {a}");
            None
        })
    };
    paths.filter_map(file).collect()
}

/// The files among the `file://` URLs the OS hands over.
pub fn url_paths(urls: &[String]) -> Vec<PathBuf> {
    let url = |u: &String| url::Url::parse(u).ok()?.to_file_path().ok();
    urls.iter().filter_map(url).collect()
}

/// Opens what the OS hands to the running app, as the URLs arrive.
pub fn listen(mut urls: mpsc::UnboundedReceiver<Vec<String>>, cx: &mut App) {
    kernel::spawn(cx, async move |cx| {
        while let Some(urls) = urls.next().await {
            let paths = url_paths(&urls);
            if paths.is_empty() {
                continue;
            }
            let shown = cx.update(|cx| crate::owner::show(Default::default(), cx));
            if shown.await.is_ok() {
                cx.update(|cx| open_paths(cx, paths));
            }
        }
    })
    .detach();
}

pub(super) enum OpenFrom {
    System,
    Link(Scope, Option<u32>),
    AddedRepo(Scope, String),
}

pub fn open_paths(cx: &mut App, paths: Vec<PathBuf>) {
    open_in(cx, paths, OpenFrom::System);
}

/// Opens a link met on the machine of `scope`: its files in a tab, its `localhost` by a forward.
pub(crate) fn open_link_in(scope: &Scope, url: &str, cx: &mut App) {
    match links::policy(url, None) {
        Ok(LinkTarget::File(path)) if !scope.id().is_local() => {
            open_file_in(scope, path, None, cx);
        }
        _ => crate::util::open_link_of(&scope.id().machine, url, cx),
    }
}

/// Opens `path` as the machine of `scope` has it, `~/` being its home.
pub(crate) fn open_file_in(scope: &Scope, path: PathBuf, line: Option<u32>, cx: &mut App) {
    open_in(cx, vec![path], OpenFrom::Link(scope.clone(), line));
}

pub(super) fn open_in(cx: &mut App, paths: Vec<PathBuf>, from: OpenFrom) {
    if paths.is_empty() {
        return;
    }
    let (scope, line, added) = match from {
        OpenFrom::System => (None, None, None),
        OpenFrom::Link(scope, line) => (Some(scope), line, None),
        OpenFrom::AddedRepo(scope, repo) => (Some(scope), None, Some((MAIN.into(), repo))),
    };
    let from_os = scope.is_none();
    let here = |w: View| (w.scope_id().clone(), w.session_id().to_owned());
    let clicked = here(Workspace::get(cx));
    let named = paths[0].display().to_string();
    let id = scope.as_ref().map(|s| s.id().clone());
    let workspace = Workspace::global(cx);
    let settled = |w: View| !w.switching() && (w.loaded() || !w.scope_id().is_local());
    let loaded = move |cx: &App| match &id {
        Some(id) => Workspace::get(cx).loaded_in(id),
        None => Workspace::all(cx).all(settled),
    };
    let listed = (!loaded(cx)).then(|| {
        let (tx, rx) = oneshot::channel();
        let mut tx = Some(tx);
        let sub = workspace::observe_all(cx, move |cx| {
            if loaded(cx)
                && let Some(tx) = tx.take()
            {
                tx.send(()).ok();
            }
        });
        (sub, rx)
    });
    kernel::spawn(cx, async move |cx| {
        if let Some((_sub, listed)) = listed {
            listed.await.ok();
        }
        let (job, scopes) = cx.update(|cx| {
            let scope = scope.unwrap_or_else(|| Scope::local(Workspace::home(cx).workspace));
            let mut scopes = vec![scope.id().clone()];
            if from_os {
                scopes.extend(Workspace::all(cx).map(|w| w.local_id().clone()));
            }
            let places = scopes.iter().flat_map(|id| places(id, cx));
            let places = places.chain(added).collect();
            (scope.resolve_files(cx, paths, places), scopes)
        });
        match job.await {
            Ok(targets) if targets.is_empty() && !from_os => cx.update(|cx| {
                let there = if scopes[0].is_local() {
                    ""
                } else {
                    " on that machine"
                };
                let gone = format!("There is no file {named}{there}.");
                super::markdown::link_error(Error::Other(gone), cx);
            }),
            Ok(targets) => {
                let first = if from_os { targets.len() } else { 1 };
                for mut target in targets.into_iter().take(first) {
                    cx.update(|cx| {
                        let w = workspace.read(cx).view(cx);
                        if !from_os && here(w) != clicked {
                            return;
                        }
                        let id = scopes.iter().find(|id| holds(id, &target, cx));
                        let id = id.unwrap_or(&scopes[0]).clone();
                        let session = target
                            .session
                            .unwrap_or_else(|| w.session_id_in(&id).into());
                        if let Doc::File(loc) = &mut target.doc {
                            loc.line = line;
                            kernel::nav::visit_in(cx, &id, loc);
                        }
                        if from_os {
                            let outside = super::view::FromOutside(target.doc.clone());
                            let window = Workspace::window_of(&id, cx).or(workspace::window(cx));
                            cx.at_window(window, |cx| set_own(outside, cx));
                        }
                        workspace.update(cx, |w, cx| {
                            w.show_in_scope(id.clone(), session, target.doc, true, cx);
                        });
                    });
                }
                if from_os {
                    cx.update(|cx| cx.activate(true));
                }
            }
            Err(error) => cx.update(|cx| super::markdown::link_error(error, cx)),
        }
    })
    .detach();
}

/// Whether `file` is of a repository or mission of the workspace `id`.
fn holds(id: &ScopeId, file: &OpenedFile, cx: &App) -> bool {
    let (Some(session), Doc::File(loc)) = (&file.session, &file.doc) else {
        return false;
    };
    let own = |(of, repo): (String, String)| of == *session && repo == loc.repo;
    places(id, cx).into_iter().any(own)
}

fn places(id: &ScopeId, cx: &App) -> Vec<(String, String)> {
    let w = Workspace::get(cx);
    let mains = w.repos_in(id).iter().filter(|r| r.worktree_of.is_none());
    let mut places: Vec<_> = mains.map(|r| (MAIN.to_string(), r.path.clone())).collect();
    for s in w.sessions_in(id).iter().filter(|s| s.visible()) {
        let members = s.members.iter().filter(|m| m.state.usable());
        places.extend(members.map(|m| (s.id.clone(), m.path.clone())));
    }
    places.sort_by_key(|(session, _)| session != w.session_id_in(id));
    places
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn arguments_that_are_files_stay_and_are_made_absolute() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("b.rs");
        std::fs::write(&file, "").unwrap();
        let file = file.to_string_lossy();
        let dir = dir.path().to_string_lossy();
        let args = strings(&["detached", "--smoke", "-psn_0_1", &file, &dir, "missing.md"]);
        assert_eq!(cli_paths(&args), [PathBuf::from(&*file)]);
        assert!(cli_paths(&strings(&["detached"])).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn file_urls_become_paths() {
        let urls = strings(&["file:///tmp/a%20b.rs", "https://example.com/x"]);
        assert_eq!(url_paths(&urls), [PathBuf::from("/tmp/a b.rs")]);
    }
}
