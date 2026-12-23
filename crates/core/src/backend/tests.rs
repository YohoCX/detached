use super::{quota_limited, transient};

#[test]
fn a_status_or_type_decides_before_the_text() {
    assert!(transient(Some(529), None, ""));
    assert!(transient(Some(408), Some("invalid_request_error"), ""));
    assert!(!transient(
        Some(401),
        Some("overloaded_error"),
        "Overloaded"
    ));
    assert!(!transient(Some(501), None, "API Error: 501"));
    assert!(transient(None, Some("overloaded_error"), ""));
    assert!(!transient(
        None,
        Some("authentication_error"),
        "connection error"
    ));
    assert!(transient(
        None,
        None,
        "API Error: 500 Internal server error"
    ));
    assert!(transient(None, None, "API Error: Connection error."));
    assert!(!transient(None, None, "Prompt is too long"));
    assert!(!transient(None, None, "Invalid API key"));
    assert!(quota_limited("RESOURCE_EXHAUSTED: try later"));
    assert!(quota_limited("error: quota_exceeded"));
    assert!(quota_limited("HTTP 429 Too Many Requests"));
    assert!(!quota_limited("Invalid API key"));
}

#[test]
fn auto_gradle_scope_is_shared_by_worktrees_but_not_other_repositories() {
    let sb = crate::git::testutil::Sandbox::new();
    let core = &sb.state;
    let repo = sb.clone_pair("main");
    let linked = sb.path("linked");
    sb.git(
        &repo,
        &[
            "worktree",
            "add",
            "--detach",
            linked.to_str().unwrap(),
            "HEAD",
        ],
    );
    let other = sb.clone_pair("different");
    let mut env = core.env.write().unwrap();
    env.vars.retain(|(key, _)| key != "GRADLE_USER_HOME");
    env.vars.push(("GRADLE_USER_HOME".into(), String::new()));
    env.login = std::sync::Arc::new(vec![]);
    drop(env);
    let auto = |repo: &std::path::Path| {
        let mut spec = super::Spec::new(
            &crate::adapters::CODEX,
            repo.to_str().unwrap(),
            super::Kind::Chat,
        );
        spec.trusted = true;
        spec.mode = super::Mode::Auto.as_str().into();
        spec
    };
    let open = |spec: &super::Spec| spec.agent_temp(core, &mut vec![], false).unwrap().unwrap();
    let first = open(&auto(&repo));
    let second = open(&auto(&linked));
    let different = open(&auto(&other));
    assert_ne!(first.path(), second.path());
    let cache = first.writable_gradle_home().unwrap().to_path_buf();
    assert_eq!(Some(cache.as_path()), second.writable_gradle_home());
    assert_ne!(Some(cache.as_path()), different.writable_gradle_home());
    assert!(
        cache.starts_with(
            crate::os::canonical(&core.cache_dir)
                .unwrap()
                .join("gradle-auto")
        )
    );
    std::fs::write(cache.join("download"), "fixture").unwrap();
    drop(first);
    assert_eq!(
        std::fs::read_to_string(cache.join("download")).unwrap(),
        "fixture"
    );
    let mut room = auto(&sb.path("chat"));
    room.session_chat = true;
    room.extra_dirs = vec![linked.to_str().unwrap().into()];
    assert_eq!(Some(cache.as_path()), open(&room).writable_gradle_home());
    room.trusted = false;
    assert!(room.agent_temp(core, &mut vec![], false).unwrap().is_none());
}

#[test]
fn trusted_chat_toolchain_env_preserves_owner_paths_without_creating_a_cache() {
    let sandbox = crate::git::testutil::Sandbox::new();
    let core = &sandbox.state;
    let home = sandbox.path("home");
    std::fs::create_dir_all(&home).unwrap();
    let mut env = core.env.write().unwrap();
    env.vars.retain(|(key, _)| key != "HOME");
    env.vars.extend([
        ("HOME".into(), home.to_string_lossy().into_owned()),
        ("GRADLE_USER_HOME".into(), String::new()),
        ("ANDROID_HOME".into(), "/sdk".into()),
        ("JAVA_HOME".into(), String::new()),
    ]);
    env.login = std::sync::Arc::new(vec![("JAVA_HOME".into(), "/jdk".into())]);
    drop(env);
    for provider in [&crate::adapters::CODEX, &crate::adapters::CLAUDE] {
        let mut spec = super::Spec::new(provider, "/checkout", super::Kind::Chat);
        let mut vars = vec![];
        assert!(spec.agent_temp(core, &mut vars, false).unwrap().is_none());
        assert!(vars.is_empty());
        spec.trusted = true;
        spec.mode = super::Mode::Auto.as_str().into();
        let _auto = spec.agent_temp(core, &mut vars, false).unwrap().unwrap();
        assert!(!vars.iter().any(|(key, _)| key == "GRADLE_USER_HOME"));
        spec.mode = super::Mode::Full.as_str().into();
        let _full = spec.agent_temp(core, &mut vars, false).unwrap().unwrap();
        let get = |name: &str| {
            vars.iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.as_os_str())
        };
        assert_eq!(get("JAVA_HOME"), Some(std::ffi::OsStr::new("/jdk")));
        assert_eq!(get("ANDROID_HOME"), Some(std::ffi::OsStr::new("/sdk")));
        let cache = core.cache_dir.join("gradle");
        assert_eq!(get("GRADLE_USER_HOME"), Some(cache.as_os_str()));
        assert!(!cache.exists());
        spec.kind = super::Kind::Verifier;
        assert!(spec.agent_temp(core, &mut vec![], false).unwrap().is_none());
    }
    std::fs::create_dir(home.join(".gradle")).unwrap();
    let mut vars = vec![];
    crate::proc::toolchains(core, &mut vars, true);
    assert!(!vars.iter().any(|(key, _)| key == "GRADLE_USER_HOME"));
}

use std::path::{Path, PathBuf};

const WORDS: &[&str] = &[
    "control_request",
    "can_use_tool",
    "stream-json",
    "sdkMcpServers",
    "settingSources",
    "_meta",
    "configOptions",
    "api.anthropic.com",
    "MultiEdit",
    "old_string",
    "notebook_path",
    "codex-acp",
    "CLAUDE.md",
    "TargetFile",
    "AbsolutePath",
    "NotebookEdit",
];

fn crates() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

#[test]
fn a_probe_uses_a_private_directory() {
    #[cfg(unix)]
    if std::env::var_os("DETACHED_TEST_PROBE_UMASK").is_none() {
        let out = std::process::Command::new("sh")
            .args(["-c", "umask 000; exec \"$@\"", "sh"])
            .arg(std::env::current_exe().unwrap())
            .args([
                "backend::tests::a_probe_uses_a_private_directory",
                "--exact",
                "--nocapture",
            ])
            .env("DETACHED_TEST_PROBE_UMASK", "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
        return;
    }
    let dir = super::probe_dir().unwrap();
    assert!(dir.path().is_dir());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            dir.path().metadata().unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
}

/// The protocol words in the files under `dir`, tests aside.
fn leaks(dir: &Path) -> Vec<String> {
    let mut found = vec![];
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let path = e.path();
        if e.file_name() == "tests" || e.file_name() == "tests.rs" {
            continue;
        }
        if path.is_dir() {
            found.extend(leaks(&path));
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        // Whole words only: `symlink_metadata` is no `_meta`.
        let ident = |c: char| c.is_alphanumeric() || c == '_';
        let words = WORDS.iter().filter(|w| {
            text.match_indices(*w).any(|(at, _)| {
                !text[..at].ends_with(ident) && !text[at + w.len()..].starts_with(ident)
            })
        });
        found.extend(words.map(|w| format!("{}: {w}", path.display())));
    }
    found
}

#[test]
fn no_protocol_word_is_named_above_the_seam() {
    for dir in ["kernel/src", "ui/src", "render/src", "app/src"] {
        assert_eq!(leaks(&crates().join(dir)), Vec::<String>::new());
    }
    let planted = tempfile::tempdir().unwrap();
    let tests = planted.path().join("tests");
    std::fs::create_dir(&tests).unwrap();
    std::fs::write(tests.join("real.rs"), "_meta").unwrap();
    std::fs::write(planted.path().join("tests.rs"), "_meta").unwrap();
    std::fs::write(planted.path().join("view.rs"), "// settingSources").unwrap();
    assert_eq!(leaks(planted.path()).len(), 1);
}

#[test]
fn the_app_does_not_depend_on_the_acp_crate() {
    for manifest in ["ui/Cargo.toml", "render/Cargo.toml", "app/Cargo.toml"] {
        let toml = std::fs::read_to_string(crates().join(manifest)).unwrap();
        assert!(
            !toml.contains("detached-acp") && !toml.contains("../acp"),
            "{manifest}"
        );
    }
}

#[test]
fn modes_efforts_and_tool_labels_unify_across_providers() {
    use super::{Mode, effort_label, tool_label};
    use crate::adapters::{ANTIGRAVITY, CLAUDE, CODEX};

    for (raw, want) in [
        ("auto", Mode::Auto),
        ("edits", Mode::Edits),
        ("plan", Mode::Plan),
        ("ask", Mode::Ask),
        ("full", Mode::Full),
    ] {
        assert_eq!(Mode::parse(raw), Some(want), "{raw}");
    }
    assert_eq!(Mode::parse("acceptEdits"), None);
    assert_eq!(
        [Mode::Auto, Mode::Edits, Mode::Plan, Mode::Ask, Mode::Full].map(Mode::label),
        ["Auto", "Edits", "Plan", "Manual", "Full access"]
    );

    assert_eq!(CLAUDE.wire_mode("edits"), Some("acceptEdits"));
    assert_eq!(CODEX.wire_mode("edits"), Some("workspace-write"));
    assert_eq!(ANTIGRAVITY.wire_mode("edits"), Some("accept-edits"));
    assert_eq!(CLAUDE.wire_mode("ask"), Some("default"));
    assert_eq!(CODEX.wire_mode("ask"), Some("read-only"));
    assert_eq!(ANTIGRAVITY.wire_mode("ask"), Some("default"));
    assert_eq!(ANTIGRAVITY.wire_mode("full"), None);
    assert_eq!(
        ANTIGRAVITY.full_flag(),
        Some("--dangerously-skip-permissions")
    );
    assert_eq!(CLAUDE.wire_mode("full"), Some("bypassPermissions"));
    assert_eq!(CODEX.wire_mode("full"), Some("agent-full-access"));
    assert_eq!(CODEX.canonical_mode("agent"), "auto");
    assert_eq!(ANTIGRAVITY.canonical_mode("accept-edits"), "edits");

    assert_eq!(
        [
            effort_label("low"),
            effort_label("xhigh"),
            effort_label("max")
        ],
        ["Low", "Extra", "Max"]
    );
    assert_eq!(
        [
            tool_label("execute"),
            tool_label("edit"),
            tool_label("read"),
            tool_label("Bash")
        ],
        ["Run", "Edit", "Read", "Bash"]
    );
}

#[test]
fn a_lead_hears_when_its_work_needs_a_second_opinion() {
    use super::{Kind, SESSION_CHAT_INSTRUCTIONS, Spec};
    use crate::adapters::CLAUDE;
    use crate::chat_settings::SecondOpinion;

    let told = |chat, opinion| {
        let mut spec = Spec::new(&CLAUDE, "/scratch", Kind::Chat);
        (spec.session_chat, spec.second_opinion) = (chat, opinion);
        spec.instructions().unwrap_or_default()
    };
    let big = told(true, SecondOpinion::BigChanges);
    assert!(big.contains("several repositories or more than about 300 lines"));
    assert!(big.contains("data, access or money"));
    assert!(told(true, SecondOpinion::Always).contains("any work ready, big or small"));
    assert_eq!(told(true, SecondOpinion::Off), SESSION_CHAT_INSTRUCTIONS);
    assert_eq!(told(false, SecondOpinion::Always), "");
}

#[test]
fn instructions_list_session_repos_when_present() {
    use super::{Kind, Spec};
    use crate::adapters::CLAUDE;

    let mut spec = Spec::new(&CLAUDE, "/work", Kind::Chat);
    assert_eq!(spec.instructions(), None);
    spec.session_repos = vec![
        ("api".into(), "/work/api".into()),
        ("web".into(), "/work/web".into()),
    ];
    let text = spec.instructions().unwrap();
    assert!(text.contains("- api (/work/api)"));
    assert!(text.contains("- web (/work/web)"));
    assert!(text.contains("detached_read"));
}

#[test]
fn tool_output_tail_keeps_last_64k_on_char_boundary() {
    let mut tool = super::Tool::default();
    tool.append_output("HEAD");
    // 3-byte UTF-8 chars straddling the 64 KiB boundary.
    let mid = "€".repeat(super::TOOL_OUTPUT / 3 + 10);
    tool.append_output(&mid);
    tool.append_output("TAIL");
    let text = tool.output_text();
    assert!(text.len() <= super::TOOL_OUTPUT);
    assert!(text.len() >= super::TOOL_OUTPUT - 2);
    assert!(text.ends_with("TAIL"));
    assert!(!text.contains("HEAD"));

    let huge = format!("START{}END", "é".repeat(super::TOOL_OUTPUT));
    let tail = super::output_tail(&huge);
    assert!(tail.len() <= super::TOOL_OUTPUT);
    assert!(tail.ends_with("END"));
    assert!(!tail.contains("START"));
}
