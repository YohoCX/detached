//! Files the system hands over: Finder, Explorer, `detached <file>` and a second process's socket call.

use std::path::{Path, PathBuf};

use detached_core::error::Error;
use detached_core::links::{self, LinkTarget};
use detached_core::sessions::MAIN;
use detached_core::types::Content;
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use gpui_kit::{App, AsyncApp};
use kernel::calls::{FileData, FileSource, OpenedFile, Scope, ScopeId};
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
    AddedRepo(Scope, String, Option<(String, gpui_kit::AnyWindowHandle)>),
}

pub fn open_paths(cx: &mut App, paths: Vec<PathBuf>) {
    open_in(cx, paths, OpenFrom::System);
}

/// Opens a link met on the machine of `scope`: its files in a tab, its `localhost` by a forward.
pub(crate) fn open_link_in(scope: &Scope, url: &str, cx: &mut App) {
    if !scope.id().is_local()
        && let Ok(LinkTarget::File(path)) = links::policy_on(url, Some(Path::new("~")), true)
    {
        let path = if detached_core::any_path::home_tail(url).is_some() {
            PathBuf::from(url)
        } else {
            path
        };
        open_file_in(scope, path, None, cx);
    } else {
        crate::util::open_link_of(&scope.id().machine, url, cx);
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
    let (scope, line, added, replace) = match from {
        OpenFrom::System => (None, None, None, None),
        OpenFrom::Link(scope, line) => (Some(scope), line, None, None),
        OpenFrom::AddedRepo(scope, repo, replace) => {
            (Some(scope), None, Some((MAIN.into(), repo)), replace)
        }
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
        let (scope, job, scopes) = cx.update(|cx| {
            let scope = scope.unwrap_or_else(|| Scope::local(Workspace::home(cx).workspace));
            let mut scopes = vec![scope.id().clone()];
            if from_os {
                scopes.extend(Workspace::all(cx).map(|w| w.local_id().clone()));
            }
            let places = scopes.iter().flat_map(|id| places(id, cx));
            let places = places.chain(added).collect();
            let job = scope.resolve_files(cx, paths, places);
            (scope, job, scopes)
        });
        match job.await {
            Ok(targets) if targets.is_empty() && !from_os => {
                report_missing(scope, named, scopes[0].is_local(), cx).await;
            }
            Ok(targets) => {
                let first = if from_os { targets.len() } else { 1 };
                for mut target in targets.into_iter().take(first) {
                    let replace = replace.clone();
                    cx.update(|cx| {
                        let w = workspace.read(cx).view(cx);
                        let stayed = here(w) == clicked
                            || (clicked.0.workspace.is_empty() && w.scope_id() == &scopes[0]);
                        if !from_os && !stayed {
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
                        if let Some((old, win)) = replace
                            && matches!(target.doc, Doc::File(_))
                            && win
                                .update(cx, |_, window, cx| {
                                    crate::panel::replace_file(
                                        Doc::Loose(old),
                                        target.doc.clone(),
                                        window,
                                        cx,
                                    );
                                })
                                .is_ok()
                        {
                            return;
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

async fn report_missing(scope: Scope, named: String, local: bool, cx: &mut AsyncApp) {
    let folder = cx
        .update(|cx| scope.read_file(cx, FileSource::Loose(named.clone()), false))
        .await
        .is_ok_and(|read| matches!(read.data, FileData::Content(Content::Folder)));
    cx.update(|cx| {
        let there = if local { "" } else { " on that machine" };
        let why = if folder {
            format!("{named} is a folder{there}.")
        } else {
            format!("There is no file {named}{there}.")
        };
        super::markdown::link_error(Error::Other(why), cx);
    });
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
pub(super) use tests::RemoteProbe;

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;
    use futures::SinkExt;
    use gpui_kit::{Entity, TestAppContext};
    use kernel::activity::Activity;
    use kernel::calls::{Pipe, serve_local};
    use kernel::remote::{LinkState, Remote};

    use super::*;

    pub(crate) struct RemoteProbe {
        pub scope: Scope,
        pub sent: Rc<RefCell<Vec<Vec<String>>>>,
        _remote: Entity<Remote>,
        _host: TestAppContext,
        _dirs: [tempfile::TempDir; 2],
    }

    fn record_resolve_paths(frame: &[u8], log: &RefCell<Vec<Vec<String>>>) {
        if let Some(body) = frame.get(4..)
            && let Ok(v) = serde_json::from_slice::<serde_json::Value>(body)
            && let Some(paths) = v["start"]["call"]["resolveFiles"]["paths"].as_array()
        {
            let paths = paths
                .iter()
                .filter_map(|p| p.as_str().map(str::to_owned))
                .collect();
            log.borrow_mut().push(paths);
        }
    }

    impl RemoteProbe {
        pub(crate) fn new(cx: &mut TestAppContext) -> Self {
            cx.executor().allow_parking();
            let client_sb = Sandbox::new();
            cx.update(|cx| kernel::init(Arc::new(client_sb.state), cx));
            kernel::wait_until(cx, |cx| !kernel::invalidate::rescanning(cx));
            let mut host = cx.new_app();
            host.executor().allow_parking();
            let host_sb = Sandbox::new();
            host.update(|cx| kernel::init(Arc::new(host_sb.state), cx));
            kernel::wait_until(&mut host, |cx| !kernel::invalidate::rescanning(cx));
            let ws = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());

            let sent = Rc::new(RefCell::new(Vec::<Vec<String>>::new()));
            let (pipe_tx, mut pipe_rx) = mpsc::unbounded::<Pipe>();
            let log = sent.clone();
            host.update(|cx| {
                kernel::spawn(cx, async move |cx| {
                    while let Some(outer) = pipe_rx.next().await {
                        let (mut outer_tx, mut outer_rx) = (outer.tx, outer.rx);
                        let (inner, server) = Pipe::pair();
                        let (mut inner_tx, mut inner_rx) = (inner.tx, inner.rx);
                        let log = log.clone();
                        cx.update(|cx| serve_local(cx, server)).detach();
                        cx.spawn(async move |_| {
                            while let Some(frame) = outer_rx.next().await {
                                record_resolve_paths(&frame, &log);
                                if inner_tx.send(frame).await.is_err() {
                                    break;
                                }
                            }
                        })
                        .detach();
                        cx.spawn(async move |_| {
                            while let Some(frame) = inner_rx.next().await {
                                if outer_tx.send(frame).await.is_err() {
                                    break;
                                }
                            }
                        })
                        .detach();
                    }
                })
                .detach();
            });

            let remote = cx.update(|cx| {
                Remote::connect(
                    "win".into(),
                    ws,
                    move || {
                        let (client, server) = Pipe::pair();
                        let ready = pipe_tx
                            .unbounded_send(server)
                            .map(|()| client)
                            .map_err(|_| Error::Other("test host closed".into()));
                        std::future::ready(ready)
                    },
                    cx,
                )
            });
            kernel::wait_until(cx, |cx| {
                let r = remote.read(cx);
                r.state() == &LinkState::Online && Workspace::get(cx).loaded_in(r.scope().id())
            });
            let scope = cx.read(|cx| remote.read(cx).scope().clone());
            Self {
                scope,
                sent,
                _remote: remote,
                _host: host,
                _dirs: [client_sb.dir, host_sb.dir],
            }
        }
    }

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

    #[gpui_kit::test]
    fn remote_open_link_in_normalizes_windows_file_urls_and_drive_paths(cx: &mut TestAppContext) {
        let probe = RemoteProbe::new(cx);
        let local_opens = Arc::new(std::sync::Mutex::new(Vec::<PathBuf>::new()));
        let seen = local_opens.clone();
        cx.update(|cx| {
            crate::util::set_reveal_runner(
                move |p| {
                    seen.lock().unwrap().push(p.to_path_buf());
                    Ok(())
                },
                cx,
            );
        });
        for (url, expected) in [
            ("file:///C:/repo/main.rs", "C:/repo/main.rs"),
            ("file://localhost/C:/repo/main.rs", "C:/repo/main.rs"),
            (r"C:\repo\main.rs", r"C:\repo\main.rs"),
            ("file:///home/dev/main.rs", "/home/dev/main.rs"),
            ("~/notes.txt", "~/notes.txt"),
            (r"~\notes.txt", r"~\notes.txt"),
        ] {
            probe.sent.borrow_mut().clear();
            cx.update(|cx| open_link_in(&probe.scope, url, cx));
            kernel::wait_until(cx, |_| !probe.sent.borrow().is_empty());
            assert_eq!(probe.sent.borrow()[0], [expected], "{url}");
        }
        let refused_notices = |cx: &App| {
            Activity::global(cx)
                .read(cx)
                .notices
                .iter()
                .filter(|n| n.title == "Link not opened")
                .count()
        };
        for refused in [
            "file://server/share/x",
            "~//etc/passwd",
            "~/\u{202E}bad.txt",
        ] {
            probe.sent.borrow_mut().clear();
            let before = cx.read(refused_notices);
            cx.update(|cx| open_link_in(&probe.scope, refused, cx));
            cx.run_until_parked();
            assert!(probe.sent.borrow().is_empty(), "{refused}");
            assert_eq!(cx.read(refused_notices), before + 1, "{refused}");
        }
        assert!(local_opens.lock().unwrap().is_empty());
    }
}
