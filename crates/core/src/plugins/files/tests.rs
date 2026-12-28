use std::env::consts::EXE_SUFFIX;
use std::fs;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::Duration;

use serde_json::json;

use super::*;
use crate::error::Error;
use crate::git::testutil::Sandbox;
use crate::plugins::{accept, check, git, install, list, mcp, set_on};
use crate::store::Files;

fn setup(sb: &Sandbox, scope: &Scope, id: &str, name: &str, toml: &str) -> Plugin {
    let bin = sb.path("bin");
    fs::create_dir_all(&bin).unwrap();
    let exe = bin.join(format!("fake-files{EXE_SUFFIX}"));
    if !exe.exists() {
        fs::copy(crate::testutil::fake_files(), &exe).unwrap();
    }
    sb.state.env.write().unwrap().path = bin.display().to_string();
    let tag = match scope {
        Scope::Global => format!("global-{id}"),
        Scope::Workspace(ws) => format!("ws-{ws}-{id}"),
    };
    let src = sb.path("src").join(tag);
    fs::create_dir_all(&src).unwrap();
    fs::write(
        src.join("plugin.toml"),
        format!("detached = 3\nid = \"{id}\"\nname = \"{name}\"\n{toml}"),
    )
    .unwrap();
    let p = install(&sb.state, &src, scope).unwrap();
    set_on(&sb.state, &p, true).unwrap();
    accept(&sb.state, &p).unwrap();
    let ws = match scope {
        Scope::Global => None,
        Scope::Workspace(ws) => Some(ws.as_str()),
    };
    list(&sb.state, ws)
        .unwrap()
        .into_iter()
        .find(|p| p.scope == *scope && p.manifest.id == id)
        .unwrap()
}

#[test]
fn takes_matches_last_extension_whole_name_multiple_plugins_and_ignores_off_or_unaccepted() {
    let sb = Sandbox::new();
    let first = setup(
        &sb,
        &Scope::Global,
        "alpha",
        "Alpha",
        "[[files]]\nextensions = [\"demo\"]\nrun = [\"fake-files\", \"--tag\", \"A\"]\nprivate = \"Demos\"\n",
    );
    let _second = setup(
        &sb,
        &Scope::Global,
        "beta",
        "Beta",
        "[[files]]\nextensions = [\"demo\"]\nnames = [\"Makefile\"]\nrun = [\"fake-files\", \"--tag\", \"B\"]\n",
    );

    // Two plugins for one extension; last extension matches compound names and uppercase.
    let takers = takes(&sb.state, None, Path::new("/repo/foo.bar.demo")).unwrap();
    let ids: Vec<&str> = takers.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, ["alpha", "beta"]);
    assert_eq!(takers[0].private.as_deref(), Some("Demos"));
    assert_eq!(
        takes(&sb.state, None, Path::new("/repo/API.DEMO"))
            .unwrap()
            .len(),
        2
    );
    assert!(
        takes(&sb.state, None, Path::new("/repo/a.demo.txt"))
            .unwrap()
            .is_empty()
    );

    // Whole name match.
    let make = takes(&sb.state, None, Path::new("/repo/Makefile")).unwrap();
    assert_eq!(make.len(), 1);
    assert_eq!(make[0].id, "beta");

    // A plugin that is off takes nothing.
    set_on(&sb.state, &first, false).unwrap();
    let after_off = takes(&sb.state, None, Path::new("test.demo")).unwrap();
    assert_eq!(after_off.len(), 1);
    assert_eq!(after_off[0].id, "beta");

    // A plugin waiting for consent takes nothing.
    let src = sb.path("src/unaccepted");
    fs::create_dir_all(&src).unwrap();
    fs::write(
        src.join("plugin.toml"),
        "detached = 3\nid = \"gamma\"\nname = \"Gamma\"\n[[files]]\nextensions = [\"demo\"]\nrun = [\"fake-files\"]\n",
    )
    .unwrap();
    let unaccepted = install(&sb.state, &src, &Scope::Global).unwrap();
    set_on(&sb.state, &unaccepted, true).unwrap();
    let after_unaccepted = takes(&sb.state, None, Path::new("test.demo")).unwrap();
    assert_eq!(after_unaccepted.len(), 1);
    assert_eq!(after_unaccepted[0].id, "beta");
}

#[test]
fn read_marks_run_lines_filters_wrong_lines_ignores_unknowns_and_rejects_over_2mb() {
    let sb = Sandbox::new();
    let p = setup(
        &sb,
        &Scope::Global,
        "demo",
        "Demo",
        "[[files]]\nextensions = [\"demo\"]\nrun = [\"fake-files\"]\n",
    );
    let cancel = Cancel::default();

    let text = "run alpha\nbadline junk\nwarn careful\nrun beta\n";
    let res = read(
        &sb.state,
        &p,
        (Path::new("a.demo"), text),
        None,
        &cancel,
        None,
    )
    .unwrap();
    assert_eq!(
        res.marks,
        vec![
            Mark {
                line: 1,
                title: "alpha".into()
            },
            Mark {
                line: 4,
                title: "beta".into()
            },
        ]
    );
    assert_eq!(
        res.colors,
        vec![
            Color {
                line: 1,
                start: 0,
                end: 3,
                kind: ColorKind::Keyword
            },
            Color {
                line: 4,
                start: 0,
                end: 3,
                kind: ColorKind::Keyword
            },
        ]
    );
    assert_eq!(
        res.problems,
        vec![Problem {
            line: 3,
            level: ProblemLevel::Warning,
            message: "careful".into(),
            start: None,
            end: None,
        }]
    );
    assert!(res.environments);

    // Text over 2 MB is refused before sending.
    let huge = "a".repeat(MAX_TEXT_BYTES + 1);
    let err = read(
        &sb.state,
        &p,
        (Path::new("a.demo"), &huge),
        None,
        &cancel,
        None,
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("2 MB"), "{err}");
}

#[test]
fn run_asks_host_once_caps_parts_and_cancel_stops_both_sides() {
    let sb = Sandbox::new();
    let p = setup(
        &sb,
        &Scope::Global,
        "demo",
        "Demo",
        "[[files]]\nextensions = [\"demo\"]\nrun = [\"fake-files\"]\n",
    );
    let cancel = Cancel::default();
    let path = Path::new("a.demo");

    // Host ask inside a run.
    let mut asked = Vec::new();
    let mut host = |method: &str, params: Value| -> Result<Value> {
        asked.push((
            method.to_owned(),
            params["arg"].clone(),
            params["environment"].clone(),
        ));
        Ok(json!({ "reply": "from-host" }))
    };
    let out = run(
        &sb.state,
        &p,
        &RunInput {
            path,
            text: "run greet\n",
            mark: 1,
            environment: Some("dev"),
        },
        &cancel,
        Some(&mut host),
    )
    .unwrap();
    assert_eq!(
        asked,
        vec![("host/echo".into(), json!("greet"), json!("dev"))]
    );
    assert_eq!(out.title, "greet");
    assert_eq!(out.state, RunState::Good);
    assert_eq!(out.parts.len(), 3);
    assert_eq!(out.parts[0].kind, PartKind::Text);
    assert!(out.parts[0].text.as_deref().unwrap().contains("from-host"));
    assert_eq!(out.parts[1].kind, PartKind::Json);
    assert_eq!(out.parts[2].kind, PartKind::Table);
    assert_eq!(out.parts[2].columns, ["arg", "env"]);
    assert_eq!(out.parts[2].rows, vec![vec!["greet", "dev"]]);

    // Parts are capped with a note that they were cut.
    let big = run(
        &sb.state,
        &p,
        &RunInput {
            path,
            text: "run big\n",
            mark: 1,
            environment: None,
        },
        &cancel,
        None,
    )
    .unwrap();
    assert_eq!(big.parts.len(), MAX_PARTS);
    assert!(big.truncated.is_some());
    assert!(big.parts[0].text.as_deref().unwrap().len() <= MAX_PART_BYTES);
    assert!(big.parts[0].truncated.is_some());
    assert_eq!(big.parts[1].rows.len(), MAX_TABLE_ROWS);
    assert!(big.parts[1].truncated.is_some());

    // Cancel in the middle stops both sides.
    let (pid_tx, pid_rx) = mpsc::channel::<u32>();
    let run_cancel = Cancel::default();
    let res = std::thread::scope(|s| {
        let h = s.spawn(|| {
            let mut on_host = |method: &str, params: Value| -> Result<Value> {
                if method == "host/started"
                    && let Some(pid) = params["pid"].as_u64()
                {
                    let _ = pid_tx.send(pid as u32);
                }
                Ok(json!({}))
            };
            run(
                &sb.state,
                &p,
                &RunInput {
                    path,
                    text: "run hang\n",
                    mark: 1,
                    environment: None,
                },
                &run_cancel,
                Some(&mut on_host),
            )
        });
        let pid = pid_rx
            .recv_timeout(crate::testutil::scaled(Duration::from_secs(10)))
            .unwrap();
        run_cancel.store(true, Ordering::SeqCst);
        let out = h.join().unwrap();
        crate::testutil::eventually("cancelled file run plugin exited", || {
            !crate::testutil::alive(pid)
        });
        out
    });
    assert!(matches!(res, Err(Error::Cancelled)), "{res:?}");
}

#[test]
fn colors_count_characters_and_what_lies_outside_the_text_is_dropped() {
    let color =
        |start: Value, end: Value| json!({"line": 1, "start": start, "end": end, "kind": "string"});
    let parsed = parse_read_result(
        &json!({
            "marks": [
                {"line": 0, "title": "a"}, {"line": 3, "title": "a"}, {"line": -1, "title": "a"},
                {"line": 4_294_967_297_u64, "title": "a"}, {"line": "1", "title": "a"},
                {"line": 1}, 5, {"line": 2, "title": "two\nlines\u{1b}[0m"},
            ],
            "colors": [
                color(json!(1), json!(2)), color(json!(0), json!(3)), color(json!(1), json!(1)),
                color(json!(-1), json!(1)), color(json!(0), json!(u64::MAX)), color(json!("0"), json!(1)),
            ],
            "problems": {"line": 1},
            "environments": "yes",
        }),
        "\u{e9}\u{1f600}\r\n",
    )
    .unwrap();
    assert_eq!(
        parsed,
        ReadResult {
            marks: vec![Mark {
                line: 2,
                title: "two lines [0m".into()
            }],
            colors: vec![Color {
                line: 1,
                start: 1,
                end: 2,
                kind: ColorKind::String
            }],
            ..Default::default()
        }
    );
    assert!(parse_read_result(&json!([]), "").is_err());

    let marks = vec![json!({"line": 1, "title": "x".repeat(10_000)}); MAX_LINE_NOTES + 1];
    let parsed = parse_read_result(&json!({ "marks": marks }), "").unwrap();
    assert_eq!(parsed.marks.len(), MAX_LINE_NOTES);
    assert_eq!(parsed.marks[0].title.len(), MAX_LABEL_CHARS);
}

#[test]
fn a_result_is_cleaned_and_a_state_of_a_later_version_is_not_good() {
    let parsed = parse_run_result(&json!({
        "title": 7,
        "state": "odd",
        "parts": [
            {"title": "a\nb", "kind": "text", "text": "one\r\n\ttwo\u{7}"},
            {"kind": "table", "columns": ["x\ny", 1], "rows": [["a\nb", null, {"k": true}], "no"]},
            {"kind": "table", "columns": vec!["c".repeat(MAX_PART_BYTES); 100]},
            {"kind": ["text"]},
        ],
    }))
    .unwrap();
    assert_eq!((parsed.title.as_str(), parsed.state), ("", RunState::Warns));
    assert_eq!(parsed.parts.len(), 3);
    assert_eq!(parsed.parts[0].title, "a b");
    assert_eq!(parsed.parts[0].text.as_deref(), Some("one\n\ttwo"));
    assert_eq!(parsed.parts[1].columns, ["x y", "1"]);
    assert_eq!(parsed.parts[1].rows, [["a b", "", "{\"k\":true}"]]);
    assert_eq!(parsed.parts[2].columns.len(), MAX_TABLE_COLS);
    assert!(parsed.parts[2].truncated.is_some());
    let bytes: usize = parsed.parts[2].columns.iter().map(String::len).sum();
    assert!(bytes <= MAX_PART_BYTES);
}

#[test]
fn an_update_that_gains_files_asks_again_and_a_shadowed_plugin_takes_none() {
    let sb = Sandbox::new();
    let mcp = "[mcp]\nrun = [\"fake-files\"]\n";
    let old = setup(&sb, &Scope::Global, "grows", "Grows", mcp);
    let hash = old.hash.clone();
    let path = Path::new("a.demo");
    assert!(takes(&sb.state, None, path).unwrap().is_empty());

    let src = sb.path("src/global-grows");
    let toml = format!(
        "detached = 3\nid = \"grows\"\nname = \"Grows\"\n{mcp}[[files]]\nextensions = [\"demo\"]\n"
    );
    fs::write(src.join("plugin.toml"), toml).unwrap();
    crate::plugins::update(&sb.state, &old, &src).unwrap();
    let new = list(&sb.state, None).unwrap().remove(0);
    assert_ne!(new.hash, hash);
    assert_eq!(new.state, State::Consent);
    assert!(takes(&sb.state, None, path).unwrap().is_empty());
    assert!(read(&sb.state, &new, (path, ""), None, &Cancel::default(), None).is_err());
    // A copy from before the update does not get past the check at the start of the process.
    let stale = Plugin {
        state: State::On,
        ..new.clone()
    };
    assert!(
        read(
            &sb.state,
            &stale,
            (path, ""),
            None,
            &Cancel::default(),
            None
        )
        .is_err()
    );

    accept(&sb.state, &new).unwrap();
    assert_eq!(takes(&sb.state, None, path).unwrap().len(), 1);
    let ws = sb.state.save_workspace("A".into(), None).unwrap();
    setup(&sb, &Scope::Workspace(ws.clone()), "grows", "Own", mcp);
    assert!(takes(&sb.state, Some(&ws), path).unwrap().is_empty());
}

#[test]
fn complete_returns_items_and_rejects_over_2mb() {
    let sb = Sandbox::new();
    let p = setup(
        &sb,
        &Scope::Global,
        "demo",
        "Demo",
        "[[files]]\nextensions = [\"demo\"]\nrun = [\"fake-files\"]\n",
    );
    let cancel = Cancel::default();
    let comp = complete(
        &sb.state,
        &p,
        &CompleteInput {
            path: Path::new("a.demo"),
            text: "ru",
            line: 1,
            column: 2,
        },
        &cancel,
        None,
    )
    .unwrap();
    assert_eq!(
        comp.items,
        vec![Completion {
            label: "run".into(),
            insert: "run ".into(),
            about: Some("Run a demo line".into()),
        }]
    );

    let huge = "x".repeat(MAX_TEXT_BYTES + 1);
    let err = complete(
        &sb.state,
        &p,
        &CompleteInput {
            path: Path::new("a.demo"),
            text: &huge,
            line: 1,
            column: 0,
        },
        &cancel,
        None,
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("2 MB"), "{err}");
}

#[test]
fn files_without_run_shares_mcp_process_including_host_asks() {
    let sb = Sandbox::new();
    let p = setup(
        &sb,
        &Scope::Global,
        "shared",
        "Shared",
        "[mcp]\nrun = [\"fake-files\"]\n\n[[files]]\nextensions = [\"demo\"]\n",
    );
    let cancel = Cancel::default();
    let mcp_pid = mcp::call_tool(&sb.state, &p, "demo_ping", json!({}), &cancel).unwrap()
        ["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();

    let mut host_pid = String::new();
    let mut host = |_: &str, params: Value| -> Result<Value> {
        host_pid = params["pid"].as_u64().unwrap().to_string();
        Ok(json!({ "ok": true }))
    };
    let out = run(
        &sb.state,
        &p,
        &RunInput {
            path: Path::new("a.demo"),
            text: "run ping\n",
            mark: 1,
            environment: None,
        },
        &cancel,
        Some(&mut host),
    )
    .unwrap();
    assert_eq!(out.state, RunState::Good);
    assert_eq!(
        mcp_pid, host_pid,
        "[[files]] without run must share [mcp]'s process"
    );

    // A tool and a run at the same time are each heard by their own host.
    let tool = |n: usize| {
        let mut asked = Vec::new();
        let mut host = |_: &str, params: Value| {
            asked.push(params);
            Ok(json!(format!("tool {n}")))
        };
        let args = json!({ "ask": n });
        let out =
            mcp::call_tool_with_host(&sb.state, &p, "demo_ping", args, &cancel, Some(&mut host));
        assert_eq!(asked, [json!(n)]);
        assert_eq!(out.unwrap()["content"][0]["text"], format!("\"tool {n}\""));
    };
    let run_one = |n: usize| {
        let mut asked = Vec::new();
        let mut host = |_: &str, params: Value| {
            asked.push(params["arg"].clone());
            Ok(json!(null))
        };
        let text = format!("run {n}");
        let input = RunInput {
            path: Path::new("a.demo"),
            text: &text,
            mark: 1,
            environment: None,
        };
        let out = run(&sb.state, &p, &input, &cancel, Some(&mut host)).unwrap();
        assert_eq!(asked, [json!(n.to_string())]);
        assert_eq!(out.title, n.to_string());
    };
    std::thread::scope(|s| {
        for n in 0..8 {
            s.spawn(move || if n % 2 == 0 { tool(n) } else { run_one(n) });
        }
    });
}

#[test]
fn plugin_check_test_and_git_diff_cover_files_section() {
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::copy(
        crate::testutil::fake_files(),
        bin.join(format!("fake-files{EXE_SUFFIX}")),
    )
    .unwrap();
    let mut dirs = vec![bin];
    if let Some(existing) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&existing));
    }
    let path_env = std::env::join_paths(dirs)
        .unwrap()
        .to_string_lossy()
        .into_owned();

    let standalone = tmp.path().join("demo-files");
    fs::create_dir_all(&standalone).unwrap();
    fs::write(
        standalone.join("plugin.toml"),
        "detached = 3\nid = \"demo-files\"\nname = \"Demo Files\"\n\
         [[files]]\nextensions = [\"demo\"]\nrun = [\"fake-files\"]\nprivate = \"Demos\"\n",
    )
    .unwrap();
    assert!(
        check::check(&standalone).is_empty(),
        "{:?}",
        check::check(&standalone)
    );
    let report = check::test_plugin(
        &standalone,
        &check::TestOptions {
            env: vec![("PATH".into(), path_env.clone())],
            ..Default::default()
        },
        &Cancel::default(),
    )
    .unwrap();
    assert_eq!(report.files.as_ref().map(|f| f.handlers), Some(1));

    // Plugin with both [mcp] and [[files]] sharing [mcp] tests both in one run.
    let shared = tmp.path().join("shared-files");
    fs::create_dir_all(&shared).unwrap();
    fs::write(
        shared.join("plugin.toml"),
        "detached = 3\nid = \"shared-files\"\nname = \"Shared\"\n\
         [mcp]\nrun = [\"fake-files\"]\n[[files]]\nextensions = [\"demo\"]\n",
    )
    .unwrap();
    assert!(
        check::check(&shared).is_empty(),
        "{:?}",
        check::check(&shared)
    );
    let shared_rep = check::test_plugin(
        &shared,
        &check::TestOptions {
            env: vec![("PATH".into(), path_env)],
            ..Default::default()
        },
        &Cancel::default(),
    )
    .unwrap();
    assert_eq!(shared_rep.tools.len(), 1);
    assert_eq!(shared_rep.files.as_ref().map(|f| f.handlers), Some(1));

    // plugin check catches v2 + [[files]], bad extensions, slashes in names, unknown keys.
    let bad = tmp.path().join("bad-files");
    fs::create_dir_all(&bad).unwrap();
    fs::write(
        bad.join("plugin.toml"),
        "detached = 2\nid = \"bad\"\nname = \"Bad\"\n\
         [[files]]\nextensions = [\"HTTP\"]\nnames = [\"a/b\"]\nprivate = \"x/y\"\nextra = 1\n",
    )
    .unwrap();
    let problems = check::check(&bad);
    let keys: Vec<&str> = problems.iter().map(|p| p.key.as_str()).collect();
    for want in [
        "files",
        "files[0].extra",
        "files[0].extensions[0]",
        "files[0].names[0]",
        "files[0].private",
        "files[0]",
    ] {
        assert!(keys.contains(&want), "missing {want} in {problems:?}");
    }

    // git diff covers [[files]] additions and changes.
    let mut old = Files::new();
    old.insert(
        "plugin.toml".into(),
        b"detached = 3\nid = \"f\"\nname = \"F\"\nversion = \"0.1.0\"\n\
          [[files]]\nextensions = [\"http\"]\nrun = [\"old\"]\n"
            .to_vec(),
    );
    let mut new = Files::new();
    new.insert(
        "plugin.toml".into(),
        b"detached = 3\nid = \"f\"\nname = \"F\"\nversion = \"0.2.0\"\n\
          [[files]]\nextensions = [\"http\", \"rest\"]\nprivate = \"Requests\"\nrun = [\"new\"]\n"
            .to_vec(),
    );
    let diff = git::diff_plugin(&old, &new).unwrap();
    assert_eq!(diff.commands.removed, vec!["files [http]: old"]);
    assert_eq!(
        diff.commands.added,
        vec!["files [http, rest] (private: Requests): new"]
    );
}

#[test]
fn a_read_gives_cards_and_variables_and_drops_what_is_not_in_the_text() {
    let long = "x".repeat(600);
    let read = parse_read_result(
        &json!({
            "problems": [
                {"line": 1, "level": "error", "message": "a", "start": 0, "end": 3},
                {"line": 1, "level": "error", "message": "b", "start": 2, "end": 4},
                {"line": 2, "level": "error", "message": "c", "start": 0},
            ],
            "cards": [
                {"line": 2, "title": "Sign\nin", "kind": "POST", "new": 1,
                 "head": [{"text": "http://a\n"}, {"variable": "id"}, {"icon": "x"}, 7],
                 "rows": [{"name": "A", "value": [{"text": "1"}]}],
                 "steps": [{"when": "After", "text": "sets a"}],
                 "code": [{"title": "Body", "language": "json", "text": "{\n\u{7}}"}],
                 "first": [1, 2, 9]},
                {"line": 3, "title": "outside"},
                {"title": "nowhere"},
            ],
            "variables": [
                {"name": "a", "state": "value", "text": long, "place": "In this file"},
                {"name": "b", "state": "secret", "text": "s3cret"},
                {"name": "c", "state": "made", "text": "1", "from": 1},
                {"name": "d", "state": "missing", "text": "s3cret", "from": 5},
                {"name": "e", "state": "odd"},
                {"name": " ", "state": "value"},
            ],
        }),
        "GET\nabc",
    )
    .unwrap();
    let spans: Vec<_> = read.problems.iter().map(|p| (p.start, p.end)).collect();
    assert_eq!(spans, [(Some(0), Some(3)), (None, None), (None, None)]);
    assert_eq!(
        read.cards,
        [Card {
            line: 2,
            title: "Sign in".into(),
            about: String::new(),
            kind: "POST".into(),
            head: vec![
                Piece::Text("http://a ".into()),
                Piece::Variable("id".into())
            ],
            rows: vec![Row {
                name: "A".into(),
                value: vec![Piece::Text("1".into())],
            }],
            steps: vec![Step {
                when: "After".into(),
                text: "sets a".into(),
            }],
            code: vec![Code {
                title: "Body".into(),
                language: "json".into(),
                text: "{\n}".into(),
            }],
            first: vec![1],
        }]
    );
    let variables: Vec<_> = read.variables.iter().collect();
    let [a, b, c, d] = variables[..] else {
        panic!("{variables:?}");
    };
    assert_eq!(a.text.as_ref().unwrap().len(), MAX_LABEL_CHARS);
    assert_eq!((&b.text, &d.text, d.from), (&None, &None, None));
    assert_eq!((c.text.as_deref(), c.from), (Some("1"), Some(1)));
}

#[test]
fn detached_http_reads_json_body_with_after_response_lines() {
    let sb = Sandbox::new();
    let bin = sb.path("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::copy(
        crate::testutil::bin("detached-plugins-native", "detached-http"),
        bin.join(format!("detached-http{EXE_SUFFIX}")),
    )
    .unwrap();
    let p = setup(
        &sb,
        &Scope::Global,
        "http",
        "HTTP",
        "[[files]]\nextensions = [\"http\"]\nrun = [\"detached-http\"]\n",
    );
    let text = "POST https://a.test\n\n{\n  \"a\": 1,\n>> ./out.json\n  \"longer_key_name\": \"longer_value\",\n> {% client.global.set('tok', response.status) %}\n  \"after_script_key\": 42\n}";
    let res = read(
        &sb.state,
        &p,
        (Path::new("a.http"), text),
        None,
        &Cancel::default(),
        None,
    )
    .unwrap();
    assert_eq!(res.marks.len(), 1);
    assert_eq!(
        (res.marks[0].line, res.marks[0].title.as_str()),
        (1, "POST /")
    );
    let on = |line: u32| -> Vec<_> {
        res.colors
            .iter()
            .filter(|c| c.line == line)
            .map(|c| (c.start, c.end, c.kind))
            .collect()
    };
    let (str_, num, com) = (ColorKind::String, ColorKind::Number, ColorKind::Comment);
    assert_eq!(on(4), [(2, 5, str_), (7, 8, num)]);
    assert_eq!(on(5), [(0, 13, com)]);
    assert_eq!(on(6), [(2, 19, str_), (21, 35, str_)]);
    assert_eq!(on(7), [(0, 4, com), (23, 28, str_), (47, 49, com)]);
    assert_eq!(on(8), [(2, 20, str_), (22, 24, num)]);
}
