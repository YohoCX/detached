use super::*;

const HOME: &str = "/Users/tester";

fn check(url: &str) -> std::result::Result<LinkTarget, Refusal> {
    policy(url, Some(Path::new(HOME)))
}

fn check_for(url: &str, windows: bool) -> std::result::Result<LinkTarget, Refusal> {
    policy_on(url, Some(Path::new(HOME)), windows)
}

fn address(url: &str) -> std::result::Result<LinkTarget, Refusal> {
    Ok(LinkTarget::Address(url.to_owned()))
}

fn file(path: &str) -> std::result::Result<LinkTarget, Refusal> {
    Ok(LinkTarget::File(PathBuf::from(path)))
}

fn file_facts(path: &Path) -> FileFacts {
    os::canonical(path).map_or_else(|_| FileFacts::default(), |real| facts_of_real(&real))
}

#[test]
fn web_and_mail_addresses_require_a_host_or_recipient() {
    for url in [
        "https://example.invalid/path",
        "http://example.invalid",
        "HTTPS://Example.invalid/a?b#c",
        "https://user:pw@example.invalid:8443/x",
        "https://[::1]:8080/",
        "mailto:someone@example.invalid",
        "mailto:someone@example.invalid?subject=hi",
    ] {
        assert_eq!(check(url), address(url), "{url}");
    }
    for url in [
        "https://",
        "https:///path",
        "http://:80/",
        "https:example.invalid",
    ] {
        assert_eq!(check(url), Err(Refusal::NoHost), "{url}");
    }
    for url in ["mailto:", "mailto:?subject=x", "mailto: "] {
        assert_eq!(check(url), Err(Refusal::NoRecipient), "{url}");
    }
}

#[test]
fn schemes_outside_the_allowlist_are_refused_by_name() {
    for (url, scheme) in [
        ("javascript:alert(1)", "javascript"),
        ("ssh://host", "ssh"),
        ("ftp://x", "ftp"),
        ("FTP://x", "ftp"),
        ("data:text/html,x", "data"),
        ("vscode://file/x", "vscode"),
    ] {
        let refusal = check(url).unwrap_err();
        assert_eq!(refusal, Refusal::Scheme(scheme.to_owned()), "{url}");
        assert_eq!(
            refusal.reason(),
            format!("scheme {scheme} is not supported")
        );
    }
    assert_eq!(check(""), Err(Refusal::Empty));
}

#[test]
fn control_invisible_and_bidi_characters_are_refused() {
    for url in [
        "https://example.invalid/\u{202E}gpj.exe",
        "https://exa\u{200B}mple.invalid",
        "https://example.invalid/\u{2066}x",
        "https://example.invalid/\u{7}",
        "https://example.invalid/\u{9B}",
        "/tmp/\u{FEFF}file",
        "mailto:a\u{00AD}b@example.invalid",
        "file:///tmp/a%E2%80%AEb",
        "file:///tmp/a%00b",
    ] {
        assert_eq!(check(url), Err(Refusal::Characters), "{url:?}");
    }
    assert_eq!(
        check("https://example.invalid/\u{FFFD}"),
        Err(Refusal::Encoding)
    );
    assert_eq!(check("file:///tmp/%FF"), Err(Refusal::Encoding));
    assert_eq!(check("file:///tmp/%G1"), Err(Refusal::Encoding));
    assert_eq!(check("file:///tmp/%2"), Err(Refusal::Encoding));
}

#[test]
fn paths_open_only_from_root_home_or_windows_drive() {
    assert_eq!(check("/tmp/a b.txt"), file("/tmp/a b.txt"));
    assert_eq!(
        check("~/notes.md"),
        Ok(LinkTarget::File(Path::new(HOME).join("notes.md")))
    );
    assert_eq!(
        check_for(r"~\notes.md", true),
        Ok(LinkTarget::File(Path::new(HOME).join("notes.md")))
    );
    assert_eq!(check_for(r"~\notes.md", false), Err(Refusal::RelativePath));
    assert_eq!(
        check_for(r"~\\server\share", true),
        Err(Refusal::RelativePath)
    );
    assert_eq!(policy_on(r"~\notes.md", None, true), Err(Refusal::Missing));
    assert_eq!(
        check_for(r"C:\Users\me\notes.md", true),
        file(r"C:\Users\me\notes.md")
    );
    assert_eq!(check_for("c:/notes.txt", true), file("c:/notes.txt"));
    assert_eq!(
        check_for(r"C:\Users\me\notes.md", false),
        Err(Refusal::Scheme("c".to_owned()))
    );
    assert_eq!(
        check_for("c:/notes.txt", false),
        Err(Refusal::Scheme("c".to_owned()))
    );
    assert_eq!(
        check(r"C:\Users\me\notes.md"),
        if cfg!(windows) {
            file(r"C:\Users\me\notes.md")
        } else {
            Err(Refusal::Scheme("c".to_owned()))
        }
    );
    assert_eq!(policy("~/notes.md", None), Err(Refusal::Missing));
    for url in [
        "notes.md",
        "./notes.md",
        "../x",
        "~",
        "~user/x",
        "~//etc/passwd",
        "src/main.rs",
    ] {
        assert_eq!(check(url), Err(Refusal::RelativePath), "{url}");
    }
    for url in [
        "//server/share/x",
        r"\\server\share\x",
        r"/\server/share/x",
        r"\??\C:\x",
    ] {
        assert_eq!(check(url), Err(Refusal::RemoteFile), "{url}");
    }
}

#[test]
fn file_addresses_are_local_and_decoded() {
    assert_eq!(check("file:///tmp/a%20b.txt"), file("/tmp/a b.txt"));
    assert_eq!(check("file://localhost/tmp/x"), file("/tmp/x"));
    assert_eq!(check("FILE://LOCALHOST/tmp/x"), file("/tmp/x"));
    assert_eq!(check("file:/tmp/x"), file("/tmp/x"));
    assert_eq!(check("file:///tmp/x?query#frag"), file("/tmp/x"));
    assert_eq!(
        check("file:///tmp/%D0%BF%D1%83%D1%82%D1%8C"),
        file("/tmp/путь")
    );
    assert_eq!(
        check_for("file:///C:/Users/me/a%20b.txt", true),
        file("C:/Users/me/a b.txt")
    );
    assert_eq!(
        check_for("file://localhost/C:/Users/me/notes.md", true),
        file("C:/Users/me/notes.md")
    );
    assert_eq!(
        check_for("file:///C:/Users/me/notes.md", false),
        file("/C:/Users/me/notes.md")
    );
    for url in [
        "file://server/share/x",
        "file:////server/share/x",
        "file://localhost//server/share/x",
        "file:///%2Fserver/share/x",
        "file:///%5Cserver/share/x",
    ] {
        assert_eq!(check(url), Err(Refusal::RemoteFile), "{url}");
    }
    assert_eq!(check("file:tmp/x"), Err(Refusal::RelativePath));
}

#[test]
fn file_check_refuses_missing_executable_app_code_running_and_hyperlink_scripts() {
    let plain = FileFacts {
        exists: true,
        ..FileFacts::default()
    };
    let directory = FileFacts {
        directory: true,
        executable: true,
        ..plain
    };
    let runs = FileFacts {
        runs_code: true,
        ..plain
    };
    let script = FileFacts {
        script: true,
        ..plain
    };
    for kind in [LinkKind::Hyperlink, LinkKind::Text] {
        assert_eq!(file_check(plain, kind), Ok(()));
        assert_eq!(file_check(directory, kind), Ok(()));
        assert_eq!(
            file_check(
                FileFacts {
                    executable: true,
                    ..plain
                },
                kind
            ),
            Err(Refusal::Executable)
        );
        assert_eq!(
            file_check(
                FileFacts {
                    application: true,
                    ..directory
                },
                kind
            ),
            Err(Refusal::Application)
        );
        assert_eq!(
            file_check(FileFacts::default(), kind),
            Err(Refusal::Missing)
        );
        assert_eq!(file_check(runs, kind), Err(Refusal::RunsCode));
        assert_eq!(
            file_check(
                FileFacts {
                    executable: true,
                    ..runs
                },
                kind
            ),
            Err(Refusal::Executable)
        );
        assert_eq!(
            file_check(
                FileFacts {
                    directory: true,
                    ..runs
                },
                kind
            ),
            Err(Refusal::RunsCode)
        );
        assert_eq!(
            file_check(
                FileFacts {
                    script: true,
                    ..runs
                },
                kind
            ),
            Err(Refusal::RunsCode)
        );
    }
    assert_eq!(
        file_check(script, LinkKind::Hyperlink),
        Err(Refusal::Script)
    );
    let text = file_check(script, LinkKind::Text);
    assert_eq!(
        text,
        if cfg!(windows) {
            Err(Refusal::Script)
        } else {
            Ok(())
        }
    );
}

#[test]
fn file_facts_detects_apps_code_running_documents_and_scripts() {
    let dir = tempfile::tempdir().unwrap();
    let plain = dir.path().join("plain.txt");
    std::fs::write(&plain, "text").unwrap();
    let app = dir.path().join("Fake.app");
    std::fs::create_dir_all(app.join("Contents").join("MacOS")).unwrap();

    assert_eq!(
        file_facts(&plain),
        FileFacts {
            exists: true,
            ..FileFacts::default()
        }
    );
    let folder = file_facts(dir.path());
    assert!(folder.exists && folder.directory && !folder.application && !folder.runs_code);
    assert!(file_facts(&app).application);
    assert_eq!(
        file_facts(&dir.path().join("missing")),
        FileFacts::default()
    );

    let facts_of = |name: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, "").unwrap();
        let facts = file_facts(&path);
        assert!(facts.exists && !facts.executable, "{name}");
        (facts.runs_code, facts.script)
    };
    for name in [
        "x.terminal",
        "x.fileloc",
        "x.inetloc",
        "x.webloc",
        "x.jar",
        "x.desktop",
        "x.exe",
        "x.bat",
        "x.cmd",
        "x.lnk",
        "x.url",
        "x.hta",
    ] {
        assert_eq!(facts_of(name), (true, false), "{name}");
    }
    for name in ["x.command", "x.tool"] {
        assert_eq!(facts_of(name), (true, true), "{name}");
    }
    for name in ["x.py", "x.sh", "x.applescript", "x.scpt", "x.js", "x.mjs"] {
        assert_eq!(facts_of(name), (false, true), "{name}");
    }
    for name in ["x.txt", "x.pdf", "x.rs", "x.html"] {
        assert_eq!(facts_of(name), (false, false), "{name}");
    }
    assert!(
        open_file(&dir.path().join("x.command"), None)
            .unwrap_err()
            .to_string()
            .contains("runs code")
    );
    assert!(
        open_file(&dir.path().join("x.py"), None)
            .unwrap_err()
            .to_string()
            .contains("script")
    );
    assert!(
        open_file(&app, None)
            .unwrap_err()
            .to_string()
            .contains("application")
    );
}

#[test]
fn resolve_file_refuses_network_bidi_missing_and_code_running_paths() {
    let dir = tempfile::tempdir().unwrap();
    let plain = dir.path().join("plain.txt");
    std::fs::write(&plain, "text").unwrap();
    let cmd = dir.path().join("evil.command");
    std::fs::write(&cmd, "echo hi\n").unwrap();

    assert_eq!(
        resolve_file(&plain, LinkKind::Hyperlink),
        Ok(os::canonical(&plain).unwrap())
    );
    assert_eq!(
        resolve_file(&cmd, LinkKind::Hyperlink),
        Err(Refusal::RunsCode)
    );
    assert_eq!(
        resolve_file(&dir.path().join("missing"), LinkKind::Hyperlink),
        Err(Refusal::Missing)
    );
    for network in [
        r"\\server\share\doc.txt",
        r"\\?\UNC\server\share\doc.txt",
        "//server/share/doc.txt",
    ] {
        assert_eq!(
            resolve_file(Path::new(network), LinkKind::Hyperlink),
            Err(Refusal::RemoteFile),
            "{network}"
        );
    }
    assert_eq!(
        resolve_file(Path::new("/tmp/\u{202E}report.pdf"), LinkKind::Hyperlink),
        Err(Refusal::Characters)
    );
}

#[cfg(unix)]
#[test]
fn file_facts_detects_executable_bits_and_symlinks_to_apps() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let tool = dir.path().join("tool");
    std::fs::write(&tool, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    let facts = file_facts(&tool);
    assert!(facts.exists && facts.executable && !facts.directory);
    assert_eq!(file_check(facts, LinkKind::Text), Err(Refusal::Executable));

    let app = dir.path().join("Fake.app");
    std::fs::create_dir_all(app.join("Contents").join("MacOS")).unwrap();
    let alias = dir.path().join("notes.txt");
    std::os::unix::fs::symlink(&app, &alias).unwrap();
    assert!(file_facts(&alias).application);
    assert_eq!(
        file_check(file_facts(&alias), LinkKind::Text),
        Err(Refusal::Application)
    );

    let plain = dir.path().join("payload.txt");
    std::fs::write(&plain, "hello").unwrap();
    let bat_link = dir.path().join("run.bat");
    std::os::unix::fs::symlink(&plain, &bat_link).unwrap();
    assert_eq!(
        resolve_file(&bat_link, LinkKind::Hyperlink),
        Ok(os::canonical(&plain).unwrap())
    );
}

#[test]
fn split_place_parses_lines_columns_ranges_and_anchors() {
    for (raw, path, line) in [
        ("src/pay.rs:12", "src/pay.rs", Some(12)),
        ("src/pay.rs:12:5", "src/pay.rs", Some(12)),
        ("src/pay.rs:12-20", "src/pay.rs", Some(12)),
        ("docs/guide.md#L12", "docs/guide.md", Some(12)),
        ("docs/guide.md#L12-L20", "docs/guide.md", Some(12)),
        ("docs/guide.md#L12C5", "docs/guide.md", Some(12)),
        ("#L40", "", Some(40)),
        ("file:///tmp/a.rs:5:2", "file:///tmp/a.rs", Some(5)),
        (
            "file://localhost/tmp/a.rs#L7",
            "file://localhost/tmp/a.rs",
            Some(7),
        ),
        (r"C:\work\a.rs:42:7", r"C:\work\a.rs", Some(42)),
        (r"C:\work\a.rs#L12-L20", r"C:\work\a.rs", Some(12)),
        ("Dockerfile:6", "Dockerfile", Some(6)),
        ("a:b.md:5", "a:b.md", Some(5)),
        ("", "", None),
        ("README.md:0", "README.md:0", None),
        ("README.md:0:5", "README.md:0:5", None),
        ("README.md:1:0", "README.md:1:0", None),
        ("README.md:1-0", "README.md:1-0", None),
        ("README.md#L0", "README.md#L0", None),
        ("README.md#L1-L0", "README.md#L1-L0", None),
        ("README.md#L1C0", "README.md#L1C0", None),
        ("README.md#setup", "README.md#setup", None),
        (":5", ":5", None),
        (":1:5", ":1:5", None),
        ("a:b.md", "a:b.md", None),
        ("ssh://host:22", "ssh://host:22", None),
        ("http://localhost:8080", "http://localhost:8080", None),
        (
            "https://example.invalid/a#L12",
            "https://example.invalid/a#L12",
            None,
        ),
        (r"C:\x", r"C:\x", None),
        (r"C:\123", r"C:\123", None),
    ] {
        assert_eq!(split_place(raw), (path, line), "{raw}");
    }
}
