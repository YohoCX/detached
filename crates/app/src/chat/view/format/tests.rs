use detached_core::backend::{Tool, format_model_id as friendly_model_id};
use serde_json::json;

use super::{ask_input, fold_input};

#[test]
fn a_model_id_reads_as_its_family_and_version() {
    assert_eq!(friendly_model_id("claude-opus-4-5-20251101"), "Opus 4.5");
    assert_eq!(
        friendly_model_id("claude-sonnet-4-5-20250929[1m]"),
        "Sonnet 4.5 (1M)"
    );
    assert_eq!(friendly_model_id("claude-fable-5-1"), "Fable 5.1");
    assert_eq!(friendly_model_id("good"), "Good");
}

#[test]
fn ask_input_shows_bash_in_full_and_formats_other_tools() {
    let long = "x".repeat(250);
    let bash = Tool {
        kind: Some("Bash".into()),
        title: Some(long[..200].into()),
        input: Some(json!({"command": format!("{long}\nrm -rf /"), "timeout": 5000})),
        ..Tool::default()
    };
    assert_eq!(
        ask_input(&bash),
        Some((format!("{long}\nrm -rf /\ntimeout: 5000"), true))
    );

    let write = Tool {
        kind: Some("Write".into()),
        title: Some("notes.txt".into()),
        input: Some(json!({"file_path": "notes.txt", "content": "a\nb"})),
        ..Tool::default()
    };
    let (text, full) = ask_input(&write).unwrap();
    assert!(!full);
    assert!(text.contains("file_path: notes.txt"), "{text}");
    assert!(text.contains("content:\na\nb"), "{text}");

    let bare = Tool {
        kind: Some("edit".into()),
        title: Some("Write notes.txt".into()),
        input: None,
        ..Tool::default()
    };
    assert_eq!(ask_input(&bare), None);
}

#[test]
fn estimate_and_council_lines_omit_zero_and_unavailable_fields() {
    let input = json!({
        "scope": {"items": 2, "files": 4, "repos": 1, "owner_decisions": 0, "fits_context": true},
        "estimate": {"duration_ms": null, "samples": 0, "limit_share": {}}
    });
    assert_eq!(
        super::estimate_lines(&input),
        ["2 items, about 4 files in 1 repository"]
    );

    let no_limit = json!({
        "scope": {"items": 1, "files": 1, "repos": 1, "owner_decisions": 0, "fits_context": true},
        "estimate": {"duration_ms": 60_000, "samples": 5, "limit_share": {}}
    });
    assert_eq!(
        super::estimate_lines(&no_limit),
        [
            "1 item, about 1 file in 1 repository",
            "About 1 min, as 5 similar runs took"
        ]
    );

    let council = Tool {
        kind: Some(kernel::council::launch::KIND.into()),
        input: Some(json!({
            "repo": "solo",
            "subject": "Question: Why?",
            "budget": 5000,
            "estimate": null,
            "trusted": true,
            "why": "marked",
            "who": {"agent": {"provider": "codex", "model": "gpt-5.5"},
                "agents": {"verifier": {"provider": "claude", "effort": "high"}}}
        })),
        ..Tool::default()
    };
    let same_place = super::council_lines(&council, Some("solo"));
    assert!(!same_place.iter().any(|l| l.starts_with("Repo:")));
    assert!(!same_place.iter().any(|l| l.contains("No estimate")));
    assert_eq!(
        same_place[..3],
        [
            "Question: Why?",
            "Everyone: Codex, gpt-5.5",
            "Verifier: Claude, High effort"
        ]
    );

    for other in ["api", "my-solo", "solo-tools · web (feat/solo)"] {
        let lines = super::council_lines(&council, Some(other));
        assert!(
            lines.iter().any(|l| l == "Repo: solo"),
            "non-exact checkout {other:?} keeps Repo line: {lines:?}"
        );
    }
}

#[test]
fn fold_input_folds_after_six_lines_or_long_single_line() {
    assert_eq!(fold_input("a\nb\nc\nd\ne\nf"), None);
    assert_eq!(
        fold_input("1\n2\n3\n4\n5\n6\n7\n8"),
        Some(("1\n2\n3\n4\n5\n6".into(), "Show all 8 lines".into()))
    );
    let wide = "a".repeat(500);
    let (preview, label) = fold_input(&wide).unwrap();
    assert_eq!(preview, format!("{}…", "a".repeat(480)));
    assert_eq!(label, "Show full input");
}

#[test]
fn ask_diff_builds_unified_diff_for_edit_multiedit_and_write() {
    use super::{DiffLine, ask_diff, diff_text};

    let edit = Tool {
        kind: Some("Edit".into()),
        title: Some("src/lib.rs".into()),
        input: Some(json!({
            "file_path": "src/lib.rs",
            "old_string": "a\nb\nc",
            "new_string": "a\nB\nc",
            "replace_all": true
        })),
        ..Tool::default()
    };
    let lines = ask_diff(&edit).unwrap();
    assert_eq!(
        lines,
        vec![
            (DiffLine::Header, "--- src/lib.rs (replace all)".into()),
            (DiffLine::Context, "a".into()),
            (DiffLine::Removed, "b".into()),
            (DiffLine::Added, "B".into()),
            (DiffLine::Context, "c".into()),
        ]
    );
    assert_eq!(
        diff_text(&lines),
        "--- src/lib.rs (replace all)\n a\n-b\n+B\n c"
    );

    let multi = Tool {
        kind: Some("MultiEdit".into()),
        input: Some(json!({
            "file_path": "a.rs",
            "edits": [
                {"old_string": "x", "new_string": "y"},
                {"old_string": "p", "new_string": "q"}
            ]
        })),
        ..Tool::default()
    };
    assert_eq!(
        diff_text(&ask_diff(&multi).unwrap()),
        "--- a.rs\n-x\n+y\n@@\n-p\n+q"
    );

    let write = Tool {
        kind: Some("Write".into()),
        input: Some(json!({"file_path": "notes.txt", "content": "one\ntwo"})),
        ..Tool::default()
    };
    assert_eq!(
        diff_text(&ask_diff(&write).unwrap()),
        "+++ notes.txt\n+one\n+two"
    );

    let changes = Tool {
        kind: Some("edit".into()),
        title: Some("a.rs, b.rs".into()),
        input: Some(json!({
            "changes": [
                {"path": "a.rs", "diff": "@@ -1 +1 @@\n-old\n+new"},
                {"path": "b.rs", "diff": "--- b.rs\n+++ b.rs\n@@ -1 +1 @@\n-x\n+y"}
            ]
        })),
        ..Tool::default()
    };
    assert_eq!(
        diff_text(&ask_diff(&changes).unwrap()),
        "--- a.rs\n@@ -1 +1 @@\n-old\n+new\n--- b.rs\n+++ b.rs\n@@ -1 +1 @@\n-x\n+y"
    );

    let bash = Tool {
        kind: Some("Bash".into()),
        input: Some(json!({"command": "ls"})),
        ..Tool::default()
    };
    assert!(ask_diff(&bash).is_none());
}

#[test]
fn fold_diff_folds_by_lines_and_char_budget() {
    use super::{DiffLine, diff_text, fold_diff};

    let short = vec![
        (DiffLine::Header, "+++ a.rs".into()),
        (DiffLine::Added, "ok".into()),
    ];
    assert!(fold_diff(&short).is_none());

    let wide = vec![
        (DiffLine::Header, "+++ min.js".into()),
        (DiffLine::Added, "x".repeat(500)),
    ];
    let (preview, label) = fold_diff(&wide).unwrap();
    assert_eq!(label, "Show full diff");
    assert!(diff_text(&preview).ends_with('…'));

    let many: Vec<_> = (1..=8)
        .map(|n| (DiffLine::Added, format!("line {n}")))
        .collect();
    let (preview, label) = fold_diff(&many).unwrap();
    assert_eq!(preview.len(), 6);
    assert_eq!(label, "Show all 8 lines");
}

#[test]
fn resolve_file_matches_longest_session_repo_and_relative_paths() {
    use super::resolve_file;

    let at = |p: &str| match cfg!(windows) {
        true => format!("C:{}", p.replace('/', "\\")),
        false => p.to_string(),
    };
    let repos = vec![at("/ws"), at("/ws/api"), at("/ws/api-v2")];
    let loc = resolve_file(&repos, &at("/ws/api"), &at("/ws/api-v2/src/main.rs"), false).unwrap();
    assert_eq!(loc.repo, at("/ws/api-v2"));
    assert_eq!(loc.path, "src/main.rs");

    let rel = resolve_file(&repos, &at("/ws"), "api/README.md", true).unwrap();
    assert_eq!(rel.repo, at("/ws/api"));
    assert_eq!(rel.path, "README.md");

    let local = resolve_file(&repos, &at("/ws/api"), "lib.rs", true).unwrap();
    assert_eq!(local.repo, at("/ws/api"));
    assert_eq!(local.path, "lib.rs");

    let api = at("/ws/api");
    assert!(resolve_file(&repos, &api, "a.rs, b.rs", false).is_none());
    assert!(resolve_file(&repos, &api, "Edit notes.txt", false).is_none());
    assert!(resolve_file(&repos, &api, &at("/etc/hosts"), true).is_none());
    assert!(resolve_file(&repos, &api, "../api-v2/src/main.rs", true).is_none());
}

#[test]
fn resolve_file_handles_both_unix_and_windows_paths() {
    use super::resolve_file;

    let unix = ["/ws", "/ws/api", "/ws/api-v2"].map(str::to_owned);
    let win = [r"C:\ws", r"C:\ws\api", r"C:\ws\api-v2"].map(str::to_owned);
    let unc = [r"\\host\share\api".to_owned()];
    for (repos, default, raw, allow, want) in [
        (
            &unix[..],
            "/ws/api",
            "/ws/api-v2/src/main.rs",
            false,
            Some(("/ws/api-v2", "src/main.rs")),
        ),
        (
            &unix[..],
            "/ws",
            "./api/src/./README.md",
            true,
            Some(("/ws/api", "src/README.md")),
        ),
        (&unix[..], "/ws/api", ".", true, None),
        (&unix[..], "/ws/api", "/etc/hosts", true, None),
        (&unix[..], "/ws/api", "../api-v2/src/main.rs", true, None),
        (
            &win[..],
            r"C:\ws\api",
            r"C:\ws\api-v2\src\main.rs",
            false,
            Some((r"C:\ws\api-v2", "src/main.rs")),
        ),
        (
            &win[..],
            r"C:\ws",
            r".\api\README.md",
            true,
            Some((r"C:\ws\api", "README.md")),
        ),
        (
            &win[..],
            r"C:\ws",
            "api/README.md",
            true,
            Some((r"C:\ws\api", "README.md")),
        ),
        (&win[..], r"C:\ws\api", r"D:\other\hosts", true, None),
        (&win[..], r"C:\ws\api", r"..\api-v2\src\main.rs", true, None),
        (
            &unc[..],
            r"\\host\share\api",
            r"\\host\share\api\src\lib.rs",
            false,
            Some((r"\\host\share\api", "src/lib.rs")),
        ),
    ] {
        let got = resolve_file(repos, default, raw, allow).map(|l| (l.repo, l.path));
        assert_eq!(
            got.as_ref().map(|(r, p)| (r.as_str(), p.as_str())),
            want,
            "{default} -> {raw}"
        );
    }
}

#[test]
fn tool_summary_clips_long_non_paths_and_ask_diff_shortens_change_paths() {
    use super::{ask_diff_in, diff_text, tool_summary_in, tool_title_in};

    let search = Tool {
        kind: Some("WebSearch".into()),
        title: Some("rust gpui ".repeat(20)),
        ..Tool::default()
    };
    let clipped = tool_summary_in(&search, Some("/Users/me/repo"), Some(64));
    assert!(clipped.ends_with('…'), "{clipped}");
    assert!(clipped.chars().count() <= 65, "{clipped}");

    let cmd = Tool {
        kind: Some("Bash".into()),
        title: Some("./gradlew test".into()),
        ..Tool::default()
    };
    assert_eq!(
        tool_title_in(&cmd, Some("/Users/me/repo"), Some(52)).as_deref(),
        Some("./gradlew test")
    );
    let lines = Tool {
        kind: Some("Bash".into()),
        title: Some("cat <<'END'\nbody\nEND".into()),
        ..Tool::default()
    };
    assert!(!tool_summary_in(&lines, None, Some(64)).contains("body"));

    let changes = Tool {
        kind: Some("edit".into()),
        input: Some(json!({
            "changes": [
                {
                    "path": "/Users/me/repo/src/lib.rs",
                    "diff": "@@ -1 +1 @@\n-old\n+new"
                }
            ]
        })),
        ..Tool::default()
    };
    assert_eq!(
        diff_text(&ask_diff_in(&changes, Some("/Users/me/repo")).unwrap()),
        "--- src/lib.rs\n@@ -1 +1 @@\n-old\n+new"
    );
}

#[test]
fn a_call_of_our_own_tools_reads_as_what_it_does() {
    let tool = Tool {
        kind: Some("other".into()),
        title: Some("Run mcp_detached-host-5f4a9e04_detached_act".into()),
        input: Some(serde_json::json!({"action": "finish_session", "args": {}})),
        ..Tool::default()
    };
    assert_eq!(
        super::tool_summary_in(&tool, None, None),
        "Finish the mission"
    );
}

#[test]
fn a_line_that_reads_as_a_head_of_a_patch_is_shown_within_a_hunk() {
    use super::DiffLine::*;
    let patch = "--- a.sql\n+++ a.sql\n@@ -1,2 +1,2 @@\n--- old\n+++ new\n b\n--- b.sql\n";
    let tool = Tool {
        kind: Some("edit".into()),
        input: Some(json!({ "changes": [{ "path": "a.sql", "diff": patch }] })),
        ..Tool::default()
    };
    let lines = super::ask_diff(&tool).unwrap();
    let kinds: Vec<_> = lines.iter().map(|(kind, text)| (*kind, &**text)).collect();
    assert_eq!(
        kinds,
        [
            (Header, "--- a.sql"),
            (Header, "+++ a.sql"),
            (Header, "@@ -1,2 +1,2 @@"),
            (Removed, "-- old"),
            (Added, "++ new"),
            (Context, "b"),
            (Header, "--- b.sql"),
        ]
    );
}

#[test]
fn ask_input_formats_blocked_council_without_raw_json() {
    let tool = Tool {
        kind: Some(kernel::council::launch::KIND.into()),
        input: Some(json!({
            "repo": "api",
            "subject": "Question: Why?",
            "budget": 5000,
            "trusted": true,
            "why": "marked",
            "blocked": true,
            "unaccepted": true,
        })),
        ..Tool::default()
    };
    let (text, whole) = ask_input(&tool).unwrap();
    assert!(whole);
    assert!(text.contains("Repo: api"), "{text}");
    assert!(text.contains("Question: Why?"), "{text}");
    assert!(text.contains(super::COUNCIL_BLOCKED), "{text}");
    assert!(!text.contains("blocked:"), "{text}");
    assert!(!text.contains("\"blocked\""), "{text}");
}
