use std::fs;
use std::sync::Arc;

use detached_core::git::testutil::Sandbox;
use gpui::TestAppContext;

use super::*;

#[test]
fn preview_candidates_keep_index_order_and_report_readme_availability() {
    let sb = Sandbox::new();
    let repo = sb.path("repo");
    let docs = repo.join("docs");
    fs::create_dir_all(&docs).unwrap();
    fs::write(
        docs.join("INDEX.md"),
        "- docs/b.md — src/b — read when editing B.\n- docs/a.md — src/a — read when editing A.\n",
    )
    .unwrap();
    fs::write(docs.join("a.md"), "# A\n").unwrap();
    fs::write(docs.join("b.md"), "# B\n").unwrap();
    fs::write(repo.join("README.md"), "# Home\n").unwrap();
    let Reply::PreviewDocs(preview) = preview_docs(repo.to_str().unwrap()).unwrap() else {
        panic!("Expected preview candidates");
    };
    assert_eq!(preview.paths, ["docs/b.md", "docs/a.md"]);
    assert!(preview.readme);
}

#[test]
fn resolves_to_the_deepest_checkout_and_keeps_ties_in_order() {
    let sb = Sandbox::new();
    let outer = sb.path("outer");
    let inner = outer.join("inner");
    fs::create_dir_all(&inner).unwrap();
    let file = inner.join("a.txt");
    let loose = sb.path("loose.txt");
    fs::write(&file, "tracked").unwrap();
    fs::write(&loose, "loose").unwrap();
    let place = |session: &str, path: &Path| (session.into(), path.display().to_string());
    let places = [
        place("one", &outer),
        place("two", &inner),
        place("three", &inner),
    ];
    let home = sb.path("home");
    let in_home = home.join("notes.txt");
    fs::write(&in_home, "home").unwrap();
    let opened = resolve(&file, &places, Some(&home)).unwrap();
    assert_eq!(opened.session.as_deref(), Some("two"));
    assert!(matches!(opened.doc, Doc::File(loc) if loc.path == "a.txt"));
    assert_eq!(
        resolve(&loose, &places, Some(&home)).unwrap().doc,
        Doc::Loose(os::canonical(&loose).unwrap().display().to_string())
    );
    assert_eq!(
        resolve(Path::new("~/notes.txt"), &places, Some(&home))
            .unwrap()
            .doc,
        Doc::Loose(os::canonical(&in_home).unwrap().display().to_string())
    );
    assert!(resolve(Path::new("~//notes.txt"), &places, Some(&home)).is_none());
    assert!(resolve(&outer, &places, Some(&home)).is_none());
    assert!(resolve(&inner.join("missing"), &places, Some(&home)).is_none());
    assert!(resolve(Path::new("a.txt"), &places, Some(&home)).is_none());

    for (repo, path, want) in [
        ("/ws/app", "src/main.rs", "/ws/app/src/main.rs"),
        (r"C:\ws\app", "src/main.rs", r"C:\ws\app\src\main.rs"),
    ] {
        let source = FileSource::Repo {
            repo: repo.into(),
            rev: None,
            path: path.into(),
        };
        assert_eq!(source.draft_path(), Some(PathBuf::from(want)), "{repo}");
    }
    assert_eq!(
        FileSource::Repo {
            repo: r"C:\ws\app".into(),
            rev: Some("HEAD".into()),
            path: "src/main.rs".into(),
        }
        .draft_path(),
        None
    );
}

#[gpui::test]
fn a_host_save_with_a_lost_reply_can_be_reconciled_and_retried(cx: &mut TestAppContext) {
    use futures::{StreamExt, channel::mpsc};
    use std::time::Duration;

    use crate::calls::{Pipe, Request, Response, serve_local};
    use crate::remote::{LinkState, Remote};
    use crate::workspace::Workspace;

    let mut host = cx.new_app();
    let sb = Sandbox::new();
    let repo = sb.clone_pair("host");
    sb.commit(&repo, "notes.txt", "base\n", "notes");
    let file = repo.join("notes.txt");
    let repo = repo.display().to_string();
    let (workspace, _) = api::add_folder_in(&sb.state, None, repo.clone()).unwrap();
    let Sandbox { dir: _host, state } = sb;
    host.update(|cx| crate::init(Arc::new(state), cx));
    crate::wait_until(&mut host, |cx| {
        Workspace::get(cx).id() == Some(workspace.as_str())
    });
    let _client = crate::boot(cx);
    let (tx, mut incoming) = mpsc::unbounded();
    let remote = cx.update(|cx| {
        Remote::connect(
            "home".into(),
            workspace,
            move || {
                let (client, host) = Pipe::pair();
                tx.unbounded_send(host).unwrap();
                std::future::ready(Ok(client))
            },
            cx,
        )
    });
    let executor = cx.foreground_executor().clone();
    let pipe = executor.block_test(incoming.next()).unwrap();
    let feed = host.update(|cx| serve_local(cx, pipe));
    crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
    let scope = cx.read(|cx| remote.read(cx).scope().clone());
    let source = FileSource::Repo {
        repo,
        rev: None,
        path: "notes.txt".into(),
    };
    let attempt = |cx: &TestAppContext, text: &str, base: &str| {
        cx.read(|cx| {
            scope.save_file(
                cx,
                source.clone(),
                text.into(),
                Some(diff::text_version(base)),
            )
        })
    };
    let saved = attempt(cx, "edited", "base\n");
    let mut caller = executor.block_test(incoming.next()).unwrap();
    let (mut proxy, server) = Pipe::pair();
    let _write = host.update(|cx| serve_local(cx, server));
    executor.block_test(async {
        let request: Request = caller.recv().await.unwrap();
        proxy.send(&request).await.unwrap();
        let accepted: Response = proxy.recv().await.unwrap();
        assert!(matches!(accepted.reply, Reply::Accepted));
        caller.send(&accepted).await.unwrap();
        let written: Response = proxy.recv().await.unwrap();
        assert!(matches!(
            written.reply,
            Reply::FileSaved(diff::TextWrite::Saved(_))
        ));
    });
    drop(caller);
    drop(feed);
    assert!(matches!(executor.block_test(saved), WriteOutcome::Unknown));
    crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Reconnecting);
    let refused = attempt(cx, "offline", "edited\n");
    assert!(matches!(
        executor.block_test(refused),
        WriteOutcome::Refused(_)
    ));
    assert_eq!(fs::read_to_string(&file).unwrap(), "edited\n");

    cx.executor().advance_clock(Duration::from_secs(1));
    let pipe = executor.block_test(incoming.next()).unwrap();
    let _feed = host.update(|cx| serve_local(cx, pipe));
    crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
    let read = cx.read(|cx| scope.read_file(cx, source.clone(), false));
    let pipe = executor.block_test(incoming.next()).unwrap();
    let _read = host.update(|cx| serve_local(cx, pipe));
    assert!(matches!(
        executor.block_test(read).unwrap().data,
        FileData::Content(Content::Text { text, .. }) if text == "edited\n"
    ));

    fs::write(&file, "host changed\n").unwrap();
    let mut retry = |cx: &TestAppContext, base| {
        let saved = attempt(cx, "edited again", base);
        let pipe = executor.block_test(incoming.next()).unwrap();
        let _write = host.update(|cx| serve_local(cx, pipe));
        executor.block_test(saved)
    };
    assert!(matches!(
        retry(cx, "edited\n"),
        WriteOutcome::Confirmed(diff::TextWrite::Conflict(Some(text))) if text == "host changed\n"
    ));
    assert_eq!(fs::read_to_string(&file).unwrap(), "host changed\n");
    assert!(matches!(
        retry(cx, "host changed\n"),
        WriteOutcome::Confirmed(diff::TextWrite::Saved(text)) if text == "edited again\n"
    ));
    assert_eq!(fs::read_to_string(&file).unwrap(), "edited again\n");
}

#[gpui::test]
fn file_queries_use_the_serving_kernels_git_and_checkout(cx: &mut TestAppContext) {
    let host = cx.new_app();
    let sb = Sandbox::new();
    let work = sb.clone_pair("host");
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#;
    fs::create_dir(work.join("guide")).unwrap();
    let rev = sb.commit(&work, "guide/logo.svg", svg, "image");
    sb.commit(&work, "guide/a.txt", "before\n", "guide");
    fs::write(work.join("guide/a.txt"), "after\n").unwrap();
    fs::write(work.join(".gitignore"), ".cache/\n").unwrap();
    fs::write(work.join("guide/new.txt"), "new\n").unwrap();
    fs::create_dir(work.join(".cache")).unwrap();
    fs::write(work.join(".cache/ignored.txt"), "ignored").unwrap();
    let loose = sb.path("loose.svg");
    fs::write(&loose, svg).unwrap();
    let repo = work.display().to_string();
    let Sandbox {
        dir: _host_dir,
        state,
    } = sb;
    host.update(|cx| crate::init(Arc::new(state), cx));
    let scope = host.read(|cx| Scope::loopback("home".into(), "workspace".into(), cx));

    let client = Sandbox::new();
    let checkout = client.clone_pair("client");
    client.state.env.write().unwrap().vars.extend([
        (
            "GIT_DIR".into(),
            checkout.join(".git").display().to_string(),
        ),
        ("GIT_WORK_TREE".into(), checkout.display().to_string()),
    ]);
    let Sandbox {
        dir: _client_dir,
        state,
    } = client;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    cx.executor().allow_parking();
    let task = cx.read(|cx| {
        let tree = scope.file_tree(cx, repo.clone(), Some(rev.clone()), None);
        let children = scope.file_tree(cx, repo.clone(), None, Some(".cache".into()));
        let file = |path: &str, rev, image| {
            scope.read_file(
                cx,
                FileSource::Repo {
                    repo: repo.clone(),
                    rev,
                    path: path.into(),
                },
                image,
            )
        };
        let text = file("guide/a.txt", None, false);
        let image = file("guide/logo.svg", Some(rev.clone()), true);
        let invalid = file("../loose.svg", None, true);
        let embed = scope.inline_image(cx, repo.clone(), None, "guide/logo.svg".into());
        let loose = scope.read_file(cx, FileSource::Loose(loose.display().to_string()), true);
        let patch = scope.file_patch(
            cx,
            DiffDoc {
                repo: repo.clone(),
                path: "guide/a.txt".into(),
                orig_path: None,
                left: Side::Head,
                right: Side::Worktree,
            },
        );
        let compared = scope.compare_files(cx, repo.clone(), "main".into(), None);
        cx.spawn(async move |_| {
            assert!(
                tree.await
                    .unwrap()
                    .iter()
                    .any(|entry| entry.path == "guide/logo.svg")
            );
            let dir = children.await.unwrap();
            assert_eq!(dir.len(), 1);
            assert_eq!(dir[0].path, ".cache/ignored.txt");
            assert!(dir[0].ignored);
            assert!(matches!(
                text.await.unwrap().data,
                FileData::Content(Content::Text { text, .. }) if text == "after\n"
            ));
            assert!(
                matches!(image.await.unwrap().data, FileData::Image(bytes) if bytes == svg.as_bytes())
            );
            assert!(
                matches!(loose.await.unwrap().data, FileData::Image(bytes) if bytes == svg.as_bytes())
            );
            assert!(matches!(
                invalid.await.unwrap().data,
                FileData::Content(Content::Missing)
            ));
            assert!(
                embed.await
                    .unwrap()
                    .unwrap()
                    .starts_with("data:image/svg+xml;base64,")
            );
            assert!(
                matches!(patch.await.unwrap(), FilePatch::Patch(patch) if patch.contains("-before\n+after"))
            );
            let compared = compared.await.unwrap().1;
            let paths: Vec<_> = compared.iter().map(|c| c.path.as_str()).collect();
            assert_eq!(paths, [".gitignore", "guide/a.txt", "guide/new.txt"]);
        })
    });
    cx.foreground_executor().block_test(task);
}

#[gpui::test]
fn repo_save_refuses_symlinks_and_keeps_the_target_untouched(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo");
    let outside = sb.path("outside.txt");
    fs::write(&outside, "original\n").unwrap();
    let link = repo.join("link.txt");
    detached_core::testutil::symlink_file(&outside, &link).unwrap();
    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    cx.executor().allow_parking();

    let scope = ScopeId::local("ws".into());
    let task = cx.update(|cx| {
        save(
            FileSource::Repo {
                repo: repo.display().to_string(),
                rev: None,
                path: "link.txt".into(),
            },
            "overwritten".into(),
            None,
            &scope,
            cx,
        )
    });
    let err = cx.foreground_executor().block_test(task).err().unwrap();
    assert!(err.to_string().contains("not a regular file"), "{err}");
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(fs::read_to_string(&outside).unwrap(), "original\n");
}

#[gpui::test]
fn compare_and_tree_reuse_cached_repo_status_without_git_status(cx: &mut TestAppContext) {
    use crate::repo::Repo;
    use crate::workspace::Workspace;

    let sb = Sandbox::new();
    let work = sb.clone_pair("repo");
    sb.commit(&work, "a.txt", "base\n", "base");
    sb.git(&work, &["checkout", "-qb", "topic"]);
    sb.commit(&work, "committed.txt", "c\n", "topic");
    fs::write(work.join("a.txt"), "edited\n").unwrap();
    fs::write(work.join("new.txt"), "new\n").unwrap();
    let repo = work.display().to_string();
    api::add_folder_in(&sb.state, None, repo.clone()).unwrap();
    let trace = sb.path("git.trace");
    sb.state
        .env
        .write()
        .unwrap()
        .vars
        .push(("GIT_TRACE".into(), trace.display().to_string()));
    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    crate::wait_until(cx, |cx| {
        !invalidate::rescanning(cx)
            && !invalidate::status_loading(cx, &repo)
            && Repo::get(cx, &repo).and_then(Repo::status).is_some()
            && crate::blocking::idle(cx)
    });
    let read = || -> Vec<String> {
        fs::read_to_string(&trace)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_once("built-in: ").map(|(_, c)| c.to_owned()))
            .collect()
    };
    let before = read().len();
    let (compared, tree) = cx.read(|cx| {
        let scope = Workspace::get(cx).scope();
        (
            scope.compare_files(cx, repo.clone(), "main".into(), None),
            scope.file_tree(cx, repo.clone(), None, None),
        )
    });
    cx.executor().allow_parking();
    let (_, changes) = cx.foreground_executor().block_test(compared).unwrap();
    let entries = cx.foreground_executor().block_test(tree).unwrap();
    let paths: Vec<_> = changes.iter().map(|c| c.path.as_str()).collect();
    assert_eq!(paths, ["a.txt", "committed.txt", "new.txt"]);
    assert!(
        entries
            .iter()
            .any(|e| e.path == "a.txt" && e.change.is_some())
    );
    assert!(
        entries
            .iter()
            .any(|e| e.path == "new.txt" && e.change.as_ref().is_some_and(|c| c.index == '?'))
    );
    let ran = read().split_off(before);
    let statuses = ran.iter().filter(|c| c.starts_with("git status")).count();
    assert_eq!(statuses, 0, "ran git status:\n{}", ran.join("\n"));
}

#[gpui::test]
fn check_compare_base_skips_status_and_falls_back_on_older_hosts(cx: &mut TestAppContext) {
    use detached_core::said::Refusal;
    use futures::{SinkExt, StreamExt, channel::mpsc};

    use crate::calls::{Pipe, Request, Response, serve_local};
    use crate::remote::{LinkState, Remote, Version};
    use crate::workspace::Workspace;

    let mut host = cx.new_app();
    let sb = Sandbox::new();
    let work = sb.clone_pair("repo");
    sb.commit(&work, "a.txt", "base\n", "base");
    sb.git(&work, &["checkout", "-qb", "topic"]);
    sb.commit(&work, "committed.txt", "c\n", "topic");
    fs::write(work.join("a.txt"), "edited\n").unwrap();
    fs::write(work.join("new.txt"), "new\n").unwrap();
    let repo = work.display().to_string();
    let (workspace, _) = api::add_folder_in(&sb.state, None, repo.clone()).unwrap();
    let trace = sb.path("git.trace");
    sb.state
        .env
        .write()
        .unwrap()
        .vars
        .push(("GIT_TRACE".into(), trace.display().to_string()));
    let Sandbox { dir: _host, state } = sb;
    host.update(|cx| crate::init(Arc::new(state), cx));
    crate::wait_until(&mut host, |cx| {
        Workspace::get(cx).id() == Some(workspace.as_str())
            && !invalidate::rescanning(cx)
            && crate::blocking::idle(cx)
    });

    let read_gits = || -> Vec<String> {
        fs::read_to_string(&trace)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_once("built-in: ").map(|(_, c)| c.to_owned()))
            .collect()
    };
    let before = read_gits().len();
    let local_scope = host.read(|cx| Workspace::get(cx).scope().clone());
    let ok = host.read(|cx| local_scope.check_compare_base(cx, repo.clone(), "main".into()));
    host.executor().allow_parking();
    host.foreground_executor().block_test(ok).unwrap();
    let ran = read_gits().split_off(before);
    assert_eq!(ran, ["git merge-base HEAD main"]);

    let bad = host.read(|cx| local_scope.check_compare_base(cx, repo.clone(), "missing".into()));
    assert!(matches!(
        host.foreground_executor().block_test(bad),
        Err(Error::Refused(Refusal::BadName(_)))
    ));

    let _client = crate::boot(cx);
    let (tx, mut incoming) = mpsc::unbounded();
    let remote = cx.update(|cx| {
        Remote::connect(
            "home".into(),
            workspace,
            move || {
                let (client, host) = Pipe::pair();
                tx.unbounded_send(host).unwrap();
                std::future::ready(Ok(client))
            },
            cx,
        )
    });
    let executor = cx.foreground_executor().clone();
    let client_feed = executor.block_test(incoming.next()).unwrap();
    let (to_host, host_feed) = Pipe::pair();
    let (mut client_tx, mut client_rx) = (client_feed.tx, client_feed.rx);
    let (mut host_tx, mut host_rx) = (to_host.tx, to_host.rx);
    let _served = host.update(|cx| serve_local(cx, host_feed));
    cx.update(|cx| {
        crate::spawn(cx, async move |_| {
            while let Some(frame) = client_rx.next().await {
                if host_tx.send(frame).await.is_err() {
                    break;
                }
            }
        })
        .detach();
        crate::spawn(cx, async move |_| {
            let Some(first) = host_rx.next().await else {
                return;
            };
            let text = std::str::from_utf8(&first[4..]).unwrap();
            let from = format!(r#""level":{}"#, Version::current().level);
            let body = text.replace(&from, r#""level":1"#);
            let mut framed = (body.len() as u32).to_be_bytes().to_vec();
            framed.extend_from_slice(body.as_bytes());
            if client_tx.send(framed).await.is_err() {
                return;
            }
            while let Some(frame) = host_rx.next().await {
                if client_tx.send(frame).await.is_err() {
                    break;
                }
            }
        })
        .detach();
    });
    crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
    let scope = cx.read(|cx| remote.read(cx).scope().clone());
    assert_eq!(scope.host_level(), 1);

    let checked = cx.read(|cx| scope.check_compare_base(cx, repo, "main".into()));
    let mut caller = executor.block_test(incoming.next()).unwrap();
    let (mut proxy, server) = Pipe::pair();
    let _call = host.update(|cx| serve_local(cx, server));
    executor.block_test(async {
        let request: Request = caller.recv().await.unwrap();
        let Request::Start { call, .. } = &request else {
            panic!("expected a call");
        };
        assert!(matches!(
            call.as_ref(),
            Call::CompareFiles { base, target: None, .. } if base == "main"
        ));
        proxy.send(&request).await.unwrap();
        let reply: Response = proxy.recv().await.unwrap();
        caller.send(&reply).await.unwrap();
    });
    executor.block_test(checked).unwrap();
}
