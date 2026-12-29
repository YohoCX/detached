use super::*;
use detached_core::api;
use futures::channel::oneshot;
use gpui_kit::TestAppContext;

fn prepare(text: &str, links: &Links, breaks: bool) -> String {
    let options = markdown_options_in(Scope::local(String::new()), links.clone(), false);
    Options { breaks, ..options }.prepare(text)
}

fn repo(path: &str) -> Links {
    Links::Repo {
        repo: "/r".into(),
        rev: None,
        path: path.into(),
    }
}

fn agent() -> Links {
    Links::Agent {
        folder: "/r".into(),
        rev: None,
    }
}

fn gitlab() -> Links {
    Links::Forge {
        project_url: "https://git.example.com/gitlab/group/app".into(),
        base_url: "https://git.example.com/gitlab".into(),
        gitlab: true,
    }
}

fn github() -> Links {
    Links::Forge {
        project_url: "https://github.com/owner/app".into(),
        base_url: "https://github.com".into(),
        gitlab: false,
    }
}

#[test]
fn agent_image_policy_blocks_every_url() {
    let links = agent();
    for url in [
        "https://example.invalid/a.png",
        "http://example.invalid/a.png",
        "data:image/png;base64,abc",
        "a.png",
    ] {
        assert_eq!(image_url(&links, url), None);
    }
}

#[test]
fn agent_file_links_resolve_in_the_deepest_repo_and_keep_the_line() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    let folder = repo.join("docs");
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("a b.txt");
    std::fs::write(&file, "text").unwrap();
    std::fs::write(folder.join("Dockerfile"), "text").unwrap();
    let repos = [dir.path(), &repo].map(|p| p.to_str().unwrap().to_owned());
    let uri = Url::from_file_path(&file).unwrap();
    let localhost = uri.as_str().replacen("file://", "file://localhost", 1);
    let urls = [
        ("a%20b.txt:2".into(), "a b.txt", 2),
        (format!("{}#L3", file.display()), "a b.txt", 3),
        (format!("{uri}#L4"), "a b.txt", 4),
        (format!("{uri}:5"), "a b.txt", 5),
        ("Dockerfile:6".into(), "Dockerfile", 6),
        (format!("{localhost}#L7"), "a b.txt", 7),
    ];
    for (url, path, line) in urls {
        let Some(AgentFile::Repo(loc)) = agent_file(&url, &folder, &repos, None).unwrap() else {
            panic!("{url} should open in the repo");
        };
        assert_eq!(loc.repo, repos[1]);
        assert_eq!(loc.path, format!("docs/{path}"));
        assert_eq!(loc.line, Some(line));
    }
}

#[test]
fn agent_file_links_match_multi_segment_repo_names() {
    let dir = tempfile::tempdir().unwrap();
    let api = dir.path().join("group/api");
    let web = dir.path().join("group/web");
    std::fs::create_dir_all(&api).unwrap();
    std::fs::create_dir_all(&web).unwrap();
    std::fs::write(api.join("shared.txt"), "api").unwrap();
    std::fs::write(web.join("shared.txt"), "web").unwrap();
    let api_str = os::canonical(&api).unwrap().to_str().unwrap().to_owned();
    let web_str = os::canonical(&web).unwrap().to_str().unwrap().to_owned();
    let repos = vec![
        (Some("group/api".into()), api_str.clone()),
        (Some("group/web".into()), web_str.clone()),
    ];
    let Some(AgentFile::Repo(loc)) =
        agent_file_in("group/web/shared.txt#L2", dir.path(), &repos, None, None).unwrap()
    else {
        panic!("multi-segment prefixed link should resolve to group/web");
    };
    assert_eq!(loc.repo, web_str);
    assert_eq!(loc.path, "shared.txt");
    assert_eq!(loc.line, Some(2));
}

#[test]
fn agent_file_links_distinguish_external_missing_and_unsupported_targets() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let file = dir.path().join("repo-outside.json");
    std::fs::write(&file, "{}").unwrap();
    let repos = [repo.to_str().unwrap().to_owned()];
    let Some(AgentFile::External(path)) =
        agent_file("../repo-outside.json", &repo, &repos, None).unwrap()
    else {
        panic!("the file should open externally");
    };
    assert_eq!(path, os::canonical(&file).unwrap());
    assert!(agent_file("missing.json", &repo, &repos, None).is_err());
    for url in [
        "",
        "#heading",
        "javascript:alert(1)",
        "//host/file",
        "file://host/file",
    ] {
        assert!(
            agent_file(url, &repo, &repos, None).unwrap().is_none(),
            "{url}"
        );
    }
}

#[test]
fn agent_file_links_open_external_documents_as_data() {
    for ext in [
        "json", "XLSX", "xls", "docx", "doc", "pptx", "odt", "ods", "rtf", "numbers", "pages",
        "key",
    ] {
        assert!(is_data(&Path::new("report").with_extension(ext)), "{ext}");
    }
    for ext in ["exe", "bat", "cmd", "ps1", "sh", "app"] {
        assert!(!is_data(&Path::new("report").with_extension(ext)), "{ext}");
    }
}

#[test]
fn agent_file_links_reject_network_paths_during_parsing() {
    for url in [
        r"\\host.invalid\share\file.txt",
        r"/\host.invalid/share/file.txt",
        "//host.invalid/share/file.txt",
        "%5c%5Chost.invalid%5cshare%5cfile.txt",
        "%2F%2fhost.invalid/share/file.txt",
        "file://host.invalid/share/file.txt",
        "file://localhost//host.invalid/share/file.txt",
        "file://localhost/%5chost.invalid/share/file.txt",
        "FILE:////host.invalid/share/file.txt",
        "file:///%5chost.invalid/share/file.txt",
        "file:///%2Fhost.invalid/share/file.txt",
        r"\\?\C:\file.txt",
        r"\\.\C:\file.txt",
    ] {
        assert!(local_path(url).is_none(), "{url}");
    }
}

#[test]
fn agent_file_links_refuse_directory_links_on_windows() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target");
    std::fs::create_dir(&target).unwrap();
    std::fs::write(target.join("report.json"), "{}").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target, dir.path().join("alias")).unwrap();
    #[cfg(windows)]
    assert!(
        std::process::Command::new("cmd")
            .args(["/D", "/C", "mklink", "/J", "alias", "target"])
            .current_dir(dir.path())
            .status()
            .unwrap()
            .success()
    );
    let file = agent_file("alias/report.json", dir.path(), &[], None).unwrap();
    assert_eq!(file.is_none(), cfg!(windows));
    let repos = [dir.path().join("alias").to_str().unwrap().to_owned()];
    let file = agent_file("target/report.json", dir.path(), &repos, None)
        .unwrap()
        .unwrap();
    assert_eq!(matches!(file, AgentFile::Repo(_)), cfg!(unix));
}

#[test]
fn agent_file_links_treat_nested_checkouts_and_git_metadata_as_external() {
    let sb = detached_core::git::testutil::Sandbox::new();
    let repo = sb.dir.path();
    sb.git(repo, &["init", "-q"]);
    let nested = repo.join("nested");
    std::fs::create_dir(&nested).unwrap();
    sb.git(&nested, &["init", "-q"]);
    std::fs::write(nested.join("README.md"), "nested").unwrap();
    let repos = [repo.to_str().unwrap().to_owned()];
    for url in ["nested/README.md", ".git/config"] {
        let Some(AgentFile::External(path)) = agent_file(url, repo, &repos, None).unwrap() else {
            panic!("{url} should use external handling");
        };
        assert_eq!(path, os::canonical(&repo.join(url)).unwrap());
    }
}

#[test]
fn agent_file_links_never_substitute_non_utf8_filename_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    let uri = Url::from_directory_path(repo).unwrap();
    let encoded_uri = format!("{uri}a%FF.txt");
    let urls = ["a%FF.txt", &encoded_uri];
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let name = OsStr::from_bytes(b"a\xff.txt");
        std::fs::write(repo.join("a\u{fffd}.txt"), "different").unwrap();
        let repos = [repo.to_str().unwrap().to_owned()];
        for url in urls {
            assert_eq!(local_path(url).unwrap().file_name(), Some(name));
            assert!(agent_file(url, repo, &repos, None).is_err());
        }
        #[cfg(not(target_os = "macos"))]
        {
            let original = repo.join(name);
            std::fs::write(&original, "original").unwrap();
            for url in urls {
                let Some(AgentFile::External(path)) = agent_file(url, repo, &repos, None).unwrap()
                else {
                    panic!("{url} must preserve the original native filename");
                };
                assert_eq!(path, os::canonical(&original).unwrap());
            }
        }
    }
    #[cfg(not(unix))]
    for url in urls {
        assert!(local_path(url).is_none(), "{url}");
    }
}

#[test]
fn agent_file_links_use_the_review_tree_for_relative_paths() {
    let sb = detached_core::git::testutil::Sandbox::new();
    let repo = sb.dir.path();
    sb.git(repo, &["init", "-q"]);
    let rev = sb.commit(repo, "reviewed.txt", "reviewed", "review");
    std::fs::rename(repo.join("reviewed.txt"), repo.join("local.txt")).unwrap();
    let review = Some((&sb.state, rev.as_str()));
    let Some(AgentFile::Repo(loc)) =
        agent_file("./docs/../reviewed.txt:7", repo, &[], review).unwrap()
    else {
        panic!("the file should open from the review tree");
    };
    assert_eq!(loc.rev, Some(rev.clone()));
    assert_eq!(loc.path, "reviewed.txt");
    assert_eq!(loc.line, Some(7));
    let error = agent_file("local.txt", repo, &[], review).err().unwrap();
    assert!(error.to_string().contains("local.txt"));
}

#[gpui_kit::test]
fn agent_file_links_leave_the_new_session_preview_alone(cx: &mut TestAppContext) {
    use detached_core::git::testutil::Sandbox;
    use kernel::doc::Doc;
    use kernel::workspace::Event;

    let sb = Sandbox::new();
    let repo = sb.path("repo");
    std::fs::create_dir(&repo).unwrap();
    sb.git(&repo, &["init", "-q"]);
    sb.commit(&repo, "README.md", "readme", "initial");
    api::add_folder(&sb.state, None, repo.to_str().unwrap().into()).unwrap();
    api::assign_ids(&sb.state).unwrap();
    let ready = cx.update(|cx| {
        kernel::init(Arc::new(sb.state), cx);
        let (tx, rx) = oneshot::channel();
        let mut tx = Some(tx);
        cx.subscribe(&Workspace::global(cx), move |_, event, _| {
            if matches!(event, Event::Switched)
                && let Some(tx) = tx.take()
            {
                tx.send(()).unwrap();
            }
        })
        .detach();
        rx
    });
    cx.executor().allow_parking();
    cx.foreground_executor().block_test(ready).unwrap();
    kernel::wait_until(cx, |cx| !kernel::invalidate::rescanning(cx));
    let preview = Doc::from(Location {
        repo: repo.display().to_string(),
        path: "preview.txt".into(),
        rev: None,
        line: None,
        doc: None,
    });
    let job = cx.update(|cx| {
        let w = Workspace::get(cx);
        assert_eq!(w.repos().len(), 1);
        let ws = w.id().unwrap().to_owned();
        let other = serde_json::from_value(serde_json::json!({
            "id": "other", "name": "Other", "members": [], "created": 0
        }))
        .unwrap();
        let job = open_agent_link("README.md", &repo, None, cx);
        Workspace::global(cx).update(cx, |w, cx| {
            w.session_saved(&ws, other, true, cx);
            assert_eq!(w.view(cx).session_id(), "other");
            w.set_shown(Some(preview.clone()), cx);
        });
        job
    });
    cx.foreground_executor().block_test(job);
    cx.read(|cx| assert_eq!(Workspace::get(cx).shown(), Some(&preview)));
}

#[test]
fn loose_markdown_resolves_links_and_keeps_inline_images_in_its_folder() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("docs");
    let path = folder.join("guide.md");
    assert_eq!(
        loose_path("img/a%20b.svg", &path),
        Some(folder.join("img/a b.svg"))
    );
    assert_eq!(
        loose_path("../other.md", &path),
        Some(dir.path().join("other.md"))
    );
    let links = Links::Loose { path };
    assert_eq!(
        image_url(&links, "img/a%20b.svg").as_deref(),
        Some("img/a%20b.svg")
    );
    assert_eq!(image_url(&links, "../a.svg"), None);
    assert_eq!(image_url(&links, "//example.com/a.svg"), None);
    assert_eq!(image_url(&links, "file:///a.svg"), None);
}

#[test]
fn loose_markdown_resolves_links_and_images_for_both_unix_and_windows_paths() {
    let cases = [
        (
            "/work/docs/guide.md",
            "/work/docs/img/a b.svg",
            "/work/other.md",
        ),
        (
            r"C:\work\docs\guide.md",
            r"C:\work\docs\img\a b.svg",
            r"C:\work\other.md",
        ),
    ];
    for (from, img, parent) in cases {
        let path = PathBuf::from(from);
        assert_eq!(
            loose_path("img/a%20b.svg", &path),
            Some(PathBuf::from(img)),
            "{from}"
        );
        assert_eq!(
            loose_path("../other.md#top", &path),
            Some(PathBuf::from(parent)),
            "{from}"
        );
        assert_eq!(
            loose_image_path("img/a%20b.svg", &path).as_deref(),
            Some("img/a b.svg"),
            "{from}"
        );
        assert_eq!(loose_image_path("../a.svg", &path), None, "{from}");
        let links = Links::Loose { path: path.clone() };
        assert_eq!(
            image_url(&links, "img/a%20b.svg").as_deref(),
            Some("img/a%20b.svg"),
            "{from}"
        );
        for bad in [
            "https://example.com/a.md",
            "//host/share/a.md",
            r"\\host\share\a.md",
            "file:///a.md",
            "/D:/evil.md",
        ] {
            assert_eq!(loose_path(bad, &path), None, "{from}: {bad}");
        }
    }
}

#[gpui_kit::test]
fn remote_agent_links_keep_host_path_syntax_across_oses(cx: &mut TestAppContext) {
    use gpui_kit::{AppContext, Context, IntoElement, Render, WindowOptions, div};

    struct Blank;
    impl Render for Blank {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    let probe = super::super::open::RemoteProbe::new(cx);
    cx.update(|cx| {
        Workspace::global(cx).update(cx, |w, cx| w.open_scope(probe.scope.clone(), cx));
    });
    let window = cx.update(|cx| {
        gpui_kit::init(cx);
        gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| Blank))
            .unwrap()
            .0
    });

    let cases = [
        (
            r"C:\work\app",
            "./src/main.rs:10",
            r"C:\work\app\src\main.rs",
        ),
        (
            "/home/dev/repo",
            "src/main.rs:10",
            "/home/dev/repo/src/main.rs",
        ),
        (r"C:\work\app", "~/notes.md", "~/notes.md"),
        (r"C:\work\app", r"~\notes.md", r"~\notes.md"),
        (
            r"C:\work\app",
            r"C:\work\app\src\main.rs:10",
            r"C:\work\app\src\main.rs",
        ),
        (
            r"C:\work\app",
            "file:///C:/work/app/src/main.rs#L10",
            "C:/work/app/src/main.rs",
        ),
        (
            r"C:\work\app",
            "file://localhost/C:/work/app/src/main.rs#L10",
            "C:/work/app/src/main.rs",
        ),
        (
            "/home/dev/repo",
            "/home/dev/repo/src/main.rs:10",
            "/home/dev/repo/src/main.rs",
        ),
        (
            "/home/dev/repo",
            "file:///home/dev/repo/src/main.rs#L10",
            "/home/dev/repo/src/main.rs",
        ),
    ];
    for (folder, url, expected) in cases {
        probe.sent.borrow_mut().clear();
        let links = Links::Agent {
            folder: folder.into(),
            rev: None,
        };
        cx.update(|cx| {
            window
                .update(cx, |_, window, cx| {
                    open_link(&probe.scope, &links, false, url, window, cx);
                })
                .unwrap();
        });
        kernel::wait_until(cx, |_| !probe.sent.borrow().is_empty());
        assert_eq!(probe.sent.borrow()[0], [expected], "{folder} -> {url}");
    }

    let win_links =
        ["https://example.invalid/doc", r"C:\work\app\src\main.rs:10"].map(str::to_owned);
    assert_eq!(
        first_agent_file_link(&win_links, false),
        Some(r"C:\work\app\src\main.rs:10")
    );
    assert_eq!(
        first_agent_file_link(&win_links, true).is_some(),
        cfg!(windows)
    );
    cx.read(|cx| {
        assert!(
            agent_link_menu(
                probe.scope.clone(),
                r"C:\work\app".into(),
                None,
                false,
                r"C:\work\app\src\main.rs:10".into(),
                cx,
            )
            .is_some()
        );
    });
}

#[test]
fn loads_relative_images_from_the_repo_and_links_insecure_ones() {
    let md =
        "![a](img/a.png) ![b](/b.svg) ![c](https://x/c.png) ![d](http://x/d.png) ![e](../e.gif)";
    let links = repo("docs/README.md");
    let want = md.replace("![d](http://x/d.png)", "[d](<http://x/d.png>)");
    assert_eq!(prepare(md, &links, false), want);
    let urls = [
        "img/a.png",
        "/b.svg",
        "https://x/c.png",
        "http://x/d.png",
        "../e.gif",
    ];
    let urls = urls.map(|u| image_url(&links, u));
    let want = ["docs/img/a.png", "b.svg", "https://x/c.png", "", "e.gif"];
    assert_eq!(urls, want.map(|u| (!u.is_empty()).then(|| u.to_string())));
    assert_eq!(
        prepare("![](http://x/a_b.png) ![]()", &links, false),
        r"[http\:\/\/x\/a\_b\.png](<http://x/a_b.png>) "
    );
}

#[test]
fn resolves_repo_links() {
    assert_eq!(
        repo_path("b.md#part", "docs/a.md").as_deref(),
        Some("docs/b.md")
    );
    assert_eq!(
        repo_path("b.md", "docs/a#b%2Fc/guide.md").as_deref(),
        Some("docs/a#b%2Fc/b.md")
    );
    assert_eq!(
        repo_path("../src/x%20y.ts?plain=1", "docs/a.md").as_deref(),
        Some("src/x y.ts")
    );
    assert_eq!(
        repo_path("/LICENSE", "docs/deep/a.md").as_deref(),
        Some("LICENSE")
    );
}

#[test]
fn repo_markdown_paths_reject_decoded_network_prefixes_and_invalid_utf8() {
    for url in [
        r"\\localhost\share\file.txt",
        "/%2f%2fhost/share/file.txt",
        "a%ff.txt",
    ] {
        assert!(repo_path(url, "docs/a.md").is_none(), "{url}");
    }
}

#[test]
fn resolves_links_against_the_project_and_the_base_url() {
    let cases = [
        (
            "/uploads/abc/x.png",
            gitlab(),
            "https://git.example.com/gitlab/group/app/uploads/abc/x.png",
        ),
        (
            "/group/other",
            gitlab(),
            "https://git.example.com/gitlab/group/other",
        ),
        (
            "docs/a.md",
            gitlab(),
            "https://git.example.com/gitlab/group/app/docs/a.md",
        ),
        ("../b", github(), "https://github.com/owner/b"),
        ("/uploads/x", github(), "https://github.com/uploads/x"),
        ("https://a.b/c", gitlab(), "https://a.b/c"),
        ("#top", gitlab(), "#top"),
    ];
    for (url, links, want) in cases {
        assert_eq!(resolve_url(url, &links), want, "{url}");
    }
}

#[test]
fn shows_gitlab_uploads_and_non_https_images_as_links() {
    let md = "![shot](/uploads/abc/x.png) ![plain](http://x/y.png) ![ok](https://x/z.png)";
    assert_eq!(
        prepare(md, &gitlab(), true),
        "[shot](<https://git.example.com/gitlab/group/app/uploads/abc/x.png>) [plain](<http://x/y.png>) ![ok](https://x/z.png)"
    );
    assert_eq!(
        resolve_url("src/a.ts", &gitlab()),
        "https://git.example.com/gitlab/group/app/src/a.ts"
    );
}
