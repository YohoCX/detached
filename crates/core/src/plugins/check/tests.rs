use std::env::consts::EXE_SUFFIX;
use std::process::Command;

use super::files::{validate_complete_result, validate_read_result, validate_run_result};
use super::*;
use crate::plugins::files::{
    self as plugin_files, CompleteResult, ReadResult, RunResult, RunState,
};
use crate::plugins::host::SendParams;
use crate::plugins::pipe::RpcCall;
use crate::plugins::rpc::Daemon;
use crate::plugins::valid_file_name;

pub(super) fn put(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

pub(super) fn path_with(bin: &Path) -> String {
    let mut dirs = vec![bin.to_path_buf()];
    if let Some(existing) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&existing));
    }
    std::env::join_paths(dirs)
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

fn fake_mcp_bin(root: &Path) -> PathBuf {
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::copy(
        crate::testutil::fake_mcp(),
        bin.join(format!("fake-mcp{EXE_SUFFIX}")),
    )
    .unwrap();
    bin
}

fn fake_files_bin(root: &Path) -> PathBuf {
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::copy(
        crate::testutil::fake_files(),
        bin.join(format!("fake-files{EXE_SUFFIX}")),
    )
    .unwrap();
    bin
}

#[test]
fn scaffold_creates_valid_plugins_for_every_template_and_rejects_unknown() {
    let dir = tempfile::tempdir().unwrap();
    for (id, tpl, expected_file) in [
        ("demo-mcp", Template::Mcp, "server.py"),
        ("demo-table", Template::Table, "items.py"),
        ("demo-hook", Template::Hook, "hook.py"),
        (
            "demo-skills",
            Template::Skills,
            "skills/demo-skills/SKILL.md",
        ),
        ("demo-tracker", Template::Tracker, "tracker.py"),
        ("demo-files", Template::Files, "files.py"),
        (
            "very-long-plugin-identifier-for-mcp-test",
            Template::Mcp,
            "server.py",
        ),
    ] {
        let out = scaffold(dir.path(), id, tpl).unwrap();
        assert!(out.join("plugin.toml").is_file());
        assert!(out.join(expected_file).is_file(), "{id}: {expected_file}");
        if tpl == Template::Files {
            assert!(out.join("examples/people.csv").is_file());
        }
        assert!(out.join("README.md").is_file());
        let readme = fs::read_to_string(out.join("README.md")).unwrap();
        assert!(readme.contains("detached-cli plugin new"));
        assert!(readme.contains("detached-cli plugin check"));
        let problems = check(&out);
        assert!(problems.is_empty(), "{id}: {problems:?}");
    }
    assert!(scaffold(dir.path(), "demo-mcp", Template::Mcp).is_err());
    for (name, want) in [
        ("mcp", Template::Mcp),
        ("table", Template::Table),
        ("hook", Template::Hook),
        ("skills", Template::Skills),
        ("tracker", Template::Tracker),
        ("files", Template::Files),
    ] {
        assert_eq!(Template::parse(name).unwrap(), want);
    }
    let err = Template::parse("bogus").unwrap_err().to_string();
    assert!(err.contains("Unknown template"), "{err}");
}

#[test]
fn check_accepts_good_manifests_and_reports_all_bad_keys() {
    for example in ["outline", "slack-ci", "linear", "http"] {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/plugins")
            .join(example);
        assert!(check(&dir).is_empty(), "{example}: {:?}", check(&dir));
    }

    let good = tempfile::tempdir().unwrap();
    put(
        &good.path().join("plugin.toml"),
        "detached = 2\nid = \"good\"\nname = \"Good\"\n[mcp]\nrun = [\"python3\", \"{plugin_dir}/srv.py\"]\ntools = [\"ping\"]\nexposure = \"search\"\n",
    );
    put(&good.path().join("srv.py"), "");
    put(
        &good.path().join("skills/find-docs/SKILL.md"),
        "---\nname: find-docs\ndescription: \"Search docs\"\n---\nUse it.\n",
    );
    assert!(check(good.path()).is_empty(), "{:?}", check(good.path()));

    put(
        &good.path().join("plugin.toml"),
        "detached = 2\nid = \"good\"\nname = \"Good\"\n[mcp]\nrun = [\"python3\", \"{plugin_dir}/srv.py\"]\ntools = [\"ping\"]\nexposure = \"direct\"\n",
    );
    assert!(check(good.path()).is_empty(), "{:?}", check(good.path()));

    let bad = tempfile::tempdir().unwrap();
    put(
        &bad.path().join("plugin.toml"),
        "detached = 2\n\
         id = \"Bad_Id\"\n\
         name = \"\"\n\
         extra_root = 1\n\
         themes = [\"missing.json\"]\n\
         [mcp]\n\
         run = [\"uvx\", \"mcp-outline\", \"{plugin_dir}/missing.py\"]\n\
         tools = [\"a_very_long_tool_name_that_exceeds_limit\"]\n\
         bogus_mcp = true\n\
         [[secrets]]\n\
         name = \"DETACHED_LEAK\"\n\
         title = \"Leak\"\n\
         extra_sec = 2\n",
    );
    put(
        &bad.path().join("skills/broken/SKILL.md"),
        "---\nname: wrong-name\n---\nNo description.\n",
    );
    put(&bad.path().join("skills/no-md/notes.txt"), "hi");

    let problems = check(bad.path());
    let keys: Vec<&str> = problems.iter().map(|p| p.key.as_str()).collect();
    for expected in [
        "extra_root",
        "mcp.bogus_mcp",
        "secrets[0].extra_sec",
        "id",
        "name",
        "themes[0]",
        "mcp.run",
        "mcp.run[2]",
        "mcp.tools[0]",
        "secrets[0].name",
        "skills/broken/SKILL.md",
        "skills/no-md",
    ] {
        assert!(
            keys.contains(&expected),
            "missing key {expected} in {problems:?}"
        );
    }

    // Long id with [mcp], no prefix, and no tools cannot expose any tool under 36 chars.
    let long_id = "a-long-plugin-id-with-34-chars-xyz";
    assert_eq!(long_id.len(), 34);
    let long_id_dir = tempfile::tempdir().unwrap();
    put(
        &long_id_dir.path().join("plugin.toml"),
        &format!(
            "detached = 2\nid = \"{long_id}\"\nname = \"Long\"\n[mcp]\nrun = [\"python3\", \"{{plugin_dir}}/srv.py\"]\n"
        ),
    );
    put(&long_id_dir.path().join("srv.py"), "");
    let long_problems = check(long_id_dir.path());
    assert!(
        long_problems.iter().any(|p| p.key == "mcp.prefix"),
        "expected mcp.prefix problem in {long_problems:?}"
    );
}

#[test]
fn check_reports_files_section_problems_in_words() {
    let dir = tempfile::tempdir().unwrap();
    put(
        &dir.path().join("plugin.toml"),
        "detached = 3\nid = \"bad-files\"\nname = \"Bad Files\"\n\
         [[files]]\nprivate = \"bad/dir\"\n",
    );
    let problems = check(dir.path());
    let messages: Vec<(&str, &str)> = problems
        .iter()
        .map(|p| (p.key.as_str(), p.message.as_str()))
        .collect();
    assert!(
        messages
            .iter()
            .any(|(k, m)| *k == "files[0]" && m.contains("extension") && m.contains("name")),
        "missing extension/name error in {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|(k, m)| *k == "files[0].private" && m.contains("slashes")),
        "missing private slash error in {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|(k, m)| *k == "files[0]" && m.contains("run") && m.contains("[mcp]")),
        "missing run/[mcp] error in {messages:?}"
    );

    put(
        &dir.path().join("plugin.toml"),
        "detached = 3\nid = \"bad-bs\"\nname = \"Bad\"\n\
         [[files]]\nextensions = [\"csv\"]\nrun = [\"python3\"]\nprivate = \"a\\\\b\"\n",
    );
    let bs = check(dir.path());
    assert!(
        bs.iter()
            .any(|p| p.key == "files[0].private" && p.message.contains("slashes")),
        "{bs:?}"
    );
}

#[test]
fn check_validates_top_level_binaries_and_binary_placeholder() {
    let sha = "a".repeat(64);
    let good = tempfile::tempdir().unwrap();
    put(
        &good.path().join("plugin.toml"),
        &format!(
            "detached = 2\nid = \"native-hook\"\nname = \"Native Hook\"\n\
             [[hooks]]\nid = \"ci\"\non = [\"pipeline.failed\"]\nrun = [\"{{binary}}\"]\n\
             [binary.linux-x86_64]\nurl = \"https://example.test/bin\"\nsha256 = \"{sha}\"\nsize = 12\n"
        ),
    );
    assert!(check(good.path()).is_empty(), "{:?}", check(good.path()));

    let missing = tempfile::tempdir().unwrap();
    put(
        &missing.path().join("plugin.toml"),
        "detached = 2\nid = \"no-bin\"\nname = \"No Bin\"\n\
         [[hooks]]\nid = \"ci\"\non = [\"pipeline.failed\"]\nrun = [\"{binary}\"]\n",
    );
    let mp = check(missing.path());
    assert!(
        mp.iter().any(|p| p.key == "hooks[0].run[0]"),
        "expected hooks[0].run[0] in {mp:?}"
    );

    let bad = tempfile::tempdir().unwrap();
    put(
        &bad.path().join("plugin.toml"),
        &format!(
            "detached = 2\nid = \"bad-bin\"\nname = \"Bad Bin\"\n\
             [mcp]\nrun = [\"{{binary}}\"]\n\
             [mcp.binary.linux-x86_64]\nurl = \"https://example.test/mcp\"\nsha256 = \"{sha}\"\nsize = 10\n\
             [binary.linux-x86_64]\nurl = \"\"\nsha256 = \"short\"\nsize = 0\nextra = true\n"
        ),
    );
    let bp = check(bad.path());
    let keys: Vec<&str> = bp.iter().map(|p| p.key.as_str()).collect();
    for expected in [
        "binary",
        "binary.linux-x86_64.url",
        "binary.linux-x86_64.size",
        "binary.linux-x86_64.sha256",
        "binary.linux-x86_64.extra",
    ] {
        assert!(keys.contains(&expected), "missing key {expected} in {bp:?}");
    }
}

#[test]
fn test_plugin_runs_fake_mcp_validates_responses_and_redacts_stderr() {
    let tmp = tempfile::tempdir().unwrap();
    let bin = fake_mcp_bin(tmp.path());
    let path_env = path_with(&bin);

    let plugin_dir = tmp.path().join("demo");
    put(
        &plugin_dir.join("plugin.toml"),
        "detached = 2\n\
         id = \"demo\"\n\
         name = \"Demo\"\n\
         [mcp]\n\
         run = [\"fake-mcp\", \"{plugin_dir}/arg.txt\"]\n\
         tools = [\"read_item\", \"write_item\"]\n\
         always_confirm = [\"write_item\"]\n\
         [[secrets]]\n\
         name = \"API_TOKEN\"\n\
         title = \"Token\"\n\
         required = true\n\
         [[secrets]]\n\
         name = \"API_URL\"\n\
         title = \"URL\"\n\
         default = \"https://default.example/api\"\n\
         [[secrets]]\n\
         name = \"OPTIONAL_KEY\"\n\
         title = \"Optional\"\n\
         required = false\n",
    );
    put(&plugin_dir.join("arg.txt"), "ok");

    let cancel = Cancel::default();
    let missing = test_plugin(
        &plugin_dir,
        &TestOptions {
            env: vec![("PATH".into(), path_env.clone())],
            ..Default::default()
        },
        &cancel,
    )
    .unwrap_err()
    .to_string();
    assert!(missing.contains("requires secret API_TOKEN"), "{missing}");

    let secret = "super-secret-token-1234";
    let list_report = test_plugin(
        &plugin_dir,
        &TestOptions {
            env: vec![
                ("PATH".into(), path_env.clone()),
                ("API_TOKEN".into(), secret.into()),
            ],
            ..Default::default()
        },
        &cancel,
    )
    .unwrap();
    assert_eq!(list_report.server_name.as_deref(), Some("fake-mcp"));
    assert_eq!(list_report.tools.len(), 2);
    assert!(list_report.tools[0].read_only);
    assert!(list_report.tools[1].always_confirm);
    assert!(list_report.stderr.contains("fake_mcp ready"));

    let call_report = test_plugin(
        &plugin_dir,
        &TestOptions {
            env: vec![
                ("PATH".into(), path_env.clone()),
                ("API_TOKEN".into(), secret.into()),
            ],
            call: Some(("read_item".into(), json!({"key": "stderr_env:API_TOKEN"}))),
            ..Default::default()
        },
        &cancel,
    )
    .unwrap();
    let call = call_report.call.as_ref().unwrap();
    assert!(!call.is_error);
    assert_eq!(call.result["content"][0]["text"], "logged");
    assert!(
        call_report.stderr.contains("leaked: [redacted]"),
        "{}",
        call_report.stderr
    );
    assert!(!call_report.stderr.contains(secret));
    assert!(call_report.total_latency >= call_report.init_latency);

    let env_report = test_plugin(
        &plugin_dir,
        &TestOptions {
            env: vec![
                ("PATH".into(), path_env.clone()),
                ("API_TOKEN".into(), secret.into()),
                ("API_URL".into(), String::new()),
                ("OPTIONAL_KEY".into(), String::new()),
            ],
            call: Some(("read_item".into(), json!({"key": "env"}))),
            ..Default::default()
        },
        &cancel,
    )
    .unwrap();
    let child_env: BTreeMap<String, String> = serde_json::from_str(
        env_report.call.unwrap().result["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        child_env.get("API_URL").map(String::as_str),
        Some("https://default.example/api")
    );
    assert!(!child_env.contains_key("OPTIONAL_KEY"));

    let args_report = test_plugin(
        &plugin_dir,
        &TestOptions {
            env: vec![
                ("PATH".into(), path_env.clone()),
                ("API_TOKEN".into(), secret.into()),
            ],
            call: Some(("read_item".into(), json!({"key": "args"}))),
            ..Default::default()
        },
        &cancel,
    )
    .unwrap();
    let child_args: Vec<String> = serde_json::from_str(
        args_report.call.unwrap().result["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let expected_arg = crate::os::canonical(&plugin_dir)
        .unwrap()
        .join("arg.txt")
        .to_string_lossy()
        .into_owned();
    assert_eq!(child_args, vec![expected_arg]);

    let hook_err = test_plugin(
        &plugin_dir,
        &TestOptions {
            hook: Some("pipeline.failed".into()),
            ..Default::default()
        },
        &cancel,
    )
    .unwrap_err()
    .to_string();
    assert!(
        hook_err.contains("has no hook listening on pipeline.failed"),
        "{hook_err}"
    );

    let long_dir = tmp.path().join("long-name-plugin");
    put(
        &long_dir.join("plugin.toml"),
        "detached = 2\nid = \"long-name-plugin\"\nname = \"Long\"\n[mcp]\nrun = [\"fake-mcp\", \"--long-tool\"]\n",
    );
    let long_err = test_plugin(
        &long_dir,
        &TestOptions {
            env: vec![("PATH".into(), path_env)],
            ..Default::default()
        },
        &cancel,
    )
    .unwrap_err()
    .to_string();
    assert!(long_err.contains("max 36"), "{long_err}");
}

fn working_python() -> &'static str {
    let ok = |bin: &str| {
        Command::new(bin)
            .args(["-c", "import csv, json, sys"])
            .output()
            .is_ok_and(|o| o.status.success())
    };
    if ok("python3") {
        "python3"
    } else if cfg!(windows) && ok("python") {
        "python"
    } else {
        panic!("python3 is needed for this test")
    }
}

#[test]
fn files_template_passes_check_test_and_complete() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = scaffold(tmp.path(), "csv-view", Template::Files).unwrap();
    assert!(check(&dir).is_empty(), "{:?}", check(&dir));

    let py = working_python();
    if py != "python3" {
        let toml = fs::read_to_string(dir.join("plugin.toml"))
            .unwrap()
            .replace("\"python3\"", &format!("\"{py}\""));
        fs::write(dir.join("plugin.toml"), toml).unwrap();
    }

    let cancel = Cancel::default();
    let report = test_plugin(&dir, &TestOptions::default(), &cancel).unwrap();
    let files = report.files.expect("files report");
    assert_eq!(files.handlers, 1);
    assert_eq!(files.cases.len(), 1);
    let case = &files.cases[0];
    assert_eq!(case.path, "examples/people.csv");
    assert_eq!((case.marks, case.colors, case.problems), (1, 1, 0));
    let ran = case.ran.as_ref().expect("ran first mark");
    assert_eq!(ran.mark, "Show as a table");
    assert_eq!(ran.state, RunState::Good);
    assert_eq!(ran.parts, 2);
    assert_eq!(ran.title, "3 rows");

    let env_cfg = test_env(&Manifest::default(), &[]).unwrap();
    let path_var = env_cfg
        .vars
        .iter()
        .find(|(k, _)| k == "PATH")
        .map(|(_, v)| v.as_os_str())
        .unwrap_or_default();
    let spec = proc::Spec {
        program: program(&dir, py, path_var).unwrap(),
        args: vec![dir.join("files.py").into_os_string()],
        cwd: dir.clone(),
        env: env_cfg.vars,
        temporary_dir: None,
    };
    let daemon = Daemon::spawn(&spec, String::new(), Vec::new()).unwrap();
    let timeout = Duration::from_secs(10);

    // Uneven row reports a problem on that line.
    let bad_csv = "name,role,city\nAda,Engineer,London\nGrace,Scientist\n";
    let read_val = daemon
        .call_with(
            RpcCall::new(
                "files/read",
                json!({ "path": "people.csv", "text": bad_csv }),
                timeout,
                &cancel,
            ),
            None,
        )
        .unwrap();
    let read = validate_read_result(&read_val, bad_csv).unwrap();
    assert_eq!(read.problems.len(), 1);
    assert_eq!(read.problems[0].line, 3);

    // Complete suggests values seen in the column so far.
    let comp_text = "name,role,city\nAda,Engineer,London\nGrace,Scientist,New York\nLinus,En";
    let comp_val = daemon
        .call_with(
            RpcCall::new(
                "files/complete",
                json!({ "path": "people.csv", "text": comp_text, "line": 4, "column": 8 }),
                timeout,
                &cancel,
            ),
            None,
        )
        .unwrap();
    let comp = plugin_files::parse_complete_result(&comp_val).unwrap();
    assert_eq!(comp.items.len(), 1);
    assert_eq!(comp.items[0].label, "Engineer");
    assert_eq!(comp.items[0].insert, "Engineer");
    assert_eq!(comp.items[0].about.as_deref(), Some("role"));
    let _ = daemon.finish();
}

#[test]
fn files_test_checks_examples_host_calls_and_contract_failures() {
    let tmp = tempfile::tempdir().unwrap();
    let bin = fake_files_bin(tmp.path());
    let path_env = path_with(&bin);
    let cancel = Cancel::default();
    let opts = || TestOptions {
        env: vec![("PATH".into(), path_env.clone())],
        ..Default::default()
    };

    // Matching example is read, run, and read again; non-matching files in examples/ are skipped.
    let ok_dir = tmp.path().join("ok-files");
    put(
        &ok_dir.join("plugin.toml"),
        "detached = 3\nid = \"ok-files\"\nname = \"Ok\"\n\
         [[files]]\nextensions = [\"demo\"]\nrun = [\"fake-files\"]\n",
    );
    put(&ok_dir.join("examples/sample.demo"), "run clean\n");
    put(&ok_dir.join("examples/readme.txt"), "ignored\n");
    let report = test_plugin(&ok_dir, &opts(), &cancel).unwrap();
    let files = report.files.expect("files report");
    assert_eq!(files.handlers, 1);
    assert_eq!(files.cases.len(), 1);
    assert_eq!(files.cases[0].path, "examples/sample.demo");
    assert_eq!(files.cases[0].completions, 1);
    let ran = files.cases[0].ran.as_ref().expect("ran");
    assert_eq!(ran.mark, "clean");
    assert_eq!(ran.state, RunState::Good);
    assert_eq!(ran.parts, 2);

    // Host calls during a test: test env with HOST + TOKEN, send refused, temp private dir removed.
    let host_dir = tmp.path().join("host-files");
    let host_out = tmp.path().join("host-out.json");
    put(
        &host_dir.join("plugin.toml"),
        "detached = 3\nid = \"host-files\"\nname = \"Host\"\n\
         [[files]]\nextensions = [\"demo\"]\nrun = [\"fake-files\"]\nprivate = \"Demos\"\n",
    );
    put(&host_dir.join("examples/check.demo"), "run test-host\n");
    test_plugin(
        &host_dir,
        &TestOptions {
            env: vec![
                ("PATH".into(), path_env.clone()),
                ("FAKE_FILES_HOST_OUT".into(), host_out.display().to_string()),
            ],
            ..Default::default()
        },
        &cancel,
    )
    .unwrap();
    let observed: Value = serde_json::from_str(&fs::read_to_string(&host_out).unwrap()).unwrap();
    assert_eq!(
        observed["envs"]["result"],
        json!({
            "environments": [{
                "name": "test",
                "values": { "HOST": "https://example.test" },
                "secrets": ["TOKEN"],
                "places": { "HOST": "http-client.env.json", "TOKEN": "Kept in Detached" },
            }]
        })
    );
    let send_err = observed["sent"]["error"]["message"]
        .as_str()
        .unwrap()
        .to_ascii_lowercase();
    assert!(
        send_err.contains("test") && send_err.contains("sends nothing"),
        "{send_err}"
    );
    let written = PathBuf::from(observed["wrote"]["result"]["path"].as_str().unwrap());
    assert_eq!(
        observed["listed"]["result"]["files"],
        json!([{ "name": "saved.demo", "path": written }])
    );
    assert!(
        !written.exists(),
        "private test folder should be removed after test: {}",
        written.display()
    );

    // Line past the end fails with words naming the line.
    let past_dir = tmp.path().join("past-files");
    put(
        &past_dir.join("plugin.toml"),
        "detached = 3\nid = \"past-files\"\nname = \"Past\"\n\
         [[files]]\nextensions = [\"demo\"]\nrun = [\"fake-files\"]\n",
    );
    put(&past_dir.join("examples/bad.demo"), "pastline\n");
    let past_err = test_plugin(&past_dir, &opts(), &cancel)
        .unwrap_err()
        .to_string();
    assert!(past_err.contains("99"), "{past_err}");

    // Table with an uneven row fails.
    let uneven_dir = tmp.path().join("uneven-files");
    put(
        &uneven_dir.join("plugin.toml"),
        "detached = 3\nid = \"uneven-files\"\nname = \"Uneven\"\n\
         [[files]]\nextensions = [\"demo\"]\nrun = [\"fake-files\"]\n",
    );
    put(&uneven_dir.join("examples/bad.demo"), "run uneven\n");
    let uneven_err = test_plugin(&uneven_dir, &opts(), &cancel)
        .unwrap_err()
        .to_string();
    assert!(
        uneven_err.contains("3") && uneven_err.contains("2"),
        "{uneven_err}"
    );

    // A plugin that dies after files/run fails the second files/read.
    let once_dir = tmp.path().join("once-files");
    put(
        &once_dir.join("plugin.toml"),
        "detached = 3\nid = \"once-files\"\nname = \"Once\"\n\
         [[files]]\nextensions = [\"demo\"]\nrun = [\"fake-files\"]\n",
    );
    put(&once_dir.join("examples/once.demo"), "run once\n");
    assert!(test_plugin(&once_dir, &opts(), &cancel).is_err());

    // A plugin returning a bad files/complete answer fails plugin test.
    let bad_comp_dir = tmp.path().join("bad-complete-files");
    put(
        &bad_comp_dir.join("plugin.toml"),
        "detached = 3\nid = \"bad-complete-files\"\nname = \"Bad Complete\"\n\
         [[files]]\nextensions = [\"demo\"]\nrun = [\"fake-files\"]\n",
    );
    put(&bad_comp_dir.join("examples/bad.demo"), "badcomplete\n");
    let comp_err = test_plugin(&bad_comp_dir, &opts(), &cancel)
        .unwrap_err()
        .to_string();
    assert!(comp_err.contains("items[0].label"), "{comp_err}");

    // Strict validator rejects start >= end, past line end, unknown kinds and states.
    for bad in [
        json!({"colors": [{"line": 1, "start": 2, "end": 2, "kind": "keyword"}]}),
        json!({"colors": [{"line": 1, "start": 0, "end": 9, "kind": "keyword"}]}),
        json!({"colors": [{"line": 1, "start": 0, "end": 2, "kind": "rainbow"}]}),
        json!({"problems": [{"line": 1, "level": "info", "message": "hi"}]}),
    ] {
        assert!(validate_read_result(&bad, "hello").is_err(), "{bad}");
    }
    for bad in [
        json!({"title": "t", "state": "ok", "parts": []}),
        json!({
            "title": "t",
            "state": "good",
            "parts": [{"title": "x", "kind": "chart", "text": "no"}],
        }),
    ] {
        assert!(validate_run_result(&bad).is_err(), "{bad}");
    }
    for bad in [
        json!([]),
        json!({"items": 1}),
        json!({"items": [1]}),
        json!({"items": [{"label": " ", "insert": "x"}]}),
        json!({"items": [{"label": "x", "insert": 1}]}),
        json!({"items": [{"label": "x", "insert": "x", "about": 1}]}),
    ] {
        assert!(validate_complete_result(&bad).is_err(), "{bad}");
    }
}

#[test]
fn readme_files_section_is_short_and_every_json_block_parses() {
    let readme_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/plugins/README.md");
    let full = fs::read_to_string(&readme_path).unwrap();
    let after = full
        .split_once("\n## Files\n")
        .expect("README.md has a ## Files section")
        .1;
    let body = after.split("\n---\n").next().unwrap();
    let section = format!("## Files\n{body}");
    let lines = section.lines().count();
    assert!(lines <= 130, "## Files section is {lines} lines (max 130)");

    // Every TOML block in ## Files is a valid Manifest passing `check`.
    let mut toml_blocks = 0;
    for block in section
        .split("```toml\n")
        .skip(1)
        .map(|b| b.split("```").next().unwrap())
    {
        toml_blocks += 1;
        let parsed: Manifest = toml::from_str(block).unwrap_or_else(|e| panic!("{block}{e}"));
        assert_eq!(parsed.detached, 3);
        assert!(!parsed.files.is_empty());
        let tmp = tempfile::tempdir().unwrap();
        put(&tmp.path().join("plugin.toml"), block);
        put(&tmp.path().join("files.py"), "");
        let problems = check(tmp.path());
        assert!(problems.is_empty(), "{block}{problems:?}");
    }
    assert_eq!(toml_blocks, 1);

    // Every JSON block in ## Files parses into core::plugins types and fits the wire contract.
    let mut pending: BTreeMap<String, (String, Value)> = BTreeMap::new();
    let mut seen_methods: BTreeSet<String> = BTreeSet::new();
    let mut total_blocks = 0;
    for block in section
        .split("```json\n")
        .skip(1)
        .map(|b| b.split("```").next().unwrap())
    {
        total_blocks += 1;
        let frame: Value = serde_json::from_str(block).unwrap_or_else(|e| panic!("{block}{e}"));
        assert_eq!(frame["jsonrpc"], "2.0", "{block}");
        let id = frame["id"].to_string();
        if let Some(method) = frame.get("method").and_then(Value::as_str) {
            let params = frame["params"].clone();
            assert!(params.is_object(), "{method}: params must be an object");
            match method {
                "files/read" => {
                    assert!(params["path"].is_string() && params["text"].is_string());
                }
                "files/run" => {
                    assert!(params["path"].is_string() && params["text"].is_string());
                    assert!(params["mark"].as_u64().is_some_and(|n| n >= 1));
                    if let Some(env) = params.get("environment") {
                        assert!(env.is_string());
                    }
                }
                "files/complete" => {
                    assert!(params["path"].is_string() && params["text"].is_string());
                    assert!(params["line"].as_u64().is_some_and(|n| n >= 1));
                    assert!(params["column"].as_u64().is_some());
                }
                "host/environments" => {
                    if let Some(path) = params.get("path") {
                        assert!(path.is_string());
                    }
                }
                "host/send" => {
                    let allowed = [
                        "environment",
                        "method",
                        "url",
                        "headers",
                        "body",
                        "timeout_ms",
                        "redirects",
                    ];
                    for key in params.as_object().unwrap().keys() {
                        assert!(allowed.contains(&key.as_str()), "unknown send key {key}");
                    }
                    let _: SendParams = serde_json::from_value(params.clone())
                        .unwrap_or_else(|e| panic!("host/send params: {e}"));
                }
                "host/private/list" => {
                    assert!(params.as_object().unwrap().is_empty());
                }
                "host/private/write" => {
                    let name = params["name"].as_str().expect("name");
                    assert!(valid_file_name(name), "{name}");
                    assert!(params["text"].is_string());
                }
                other => panic!("unexpected method {other} in ## Files"),
            }
            pending.insert(id, (method.to_owned(), params));
        } else {
            let (method, req) = pending
                .remove(&id)
                .unwrap_or_else(|| panic!("answer without request for id {id}: {block}"));
            let result = frame.get("result").expect("result").clone();
            match method.as_str() {
                "files/read" => {
                    let text = req["text"].as_str().unwrap();
                    let strict = validate_read_result(&result, text).unwrap();
                    let typed: ReadResult = serde_json::from_value(result).unwrap();
                    assert_eq!(strict, typed);
                    assert!(!typed.marks.is_empty() && !typed.colors.is_empty());
                }
                "files/run" => {
                    let strict = validate_run_result(&result).unwrap();
                    let typed: RunResult = serde_json::from_value(result).unwrap();
                    assert_eq!(strict, typed);
                    assert!(!typed.parts.is_empty());
                }
                "files/complete" => {
                    let strict = validate_complete_result(&result).unwrap();
                    let typed: CompleteResult = serde_json::from_value(result).unwrap();
                    assert_eq!(strict, typed);
                    assert!(!typed.items.is_empty());
                }
                "host/environments" => {
                    let envs = result["environments"].as_array().expect("environments");
                    assert!(!envs.is_empty());
                    for env in envs {
                        assert!(env["name"].is_string());
                        assert!(env["values"].is_object());
                        assert!(env["secrets"].is_array());
                    }
                }
                "host/send" => {
                    assert!(result["status"].as_u64().is_some());
                    assert!(result["reason"].is_string());
                    assert!(result["url"].is_string());
                    assert!(result["ms"].as_u64().is_some());
                    assert!(result["headers"].is_array());
                    assert!(result["body"].is_string());
                    assert!(result["base64"].is_boolean());
                    assert!(result["cut"].is_boolean());
                }
                "host/private/list" => {
                    let files = result["files"].as_array().expect("files");
                    assert!(!files.is_empty());
                    for file in files {
                        assert!(file["name"].is_string() && file["path"].is_string());
                    }
                }
                "host/private/write" => {
                    assert!(result["path"].is_string());
                }
                other => panic!("unexpected answer method {other}"),
            }
            seen_methods.insert(method);
        }
    }
    assert!(pending.is_empty(), "unanswered requests: {pending:?}");
    assert_eq!(total_blocks, 14);
    for method in [
        "files/read",
        "files/run",
        "files/complete",
        "host/environments",
        "host/send",
        "host/private/list",
        "host/private/write",
    ] {
        assert!(seen_methods.contains(method), "missing {method} in guide");
    }
}

fn full_schema_toml(sha: &str) -> String {
    format!(
        r#"detached = 3
id = "all-fields"
name = "All Fields"
description = "Every field"
version = "1.0.0"
themes = ["theme.json"]
[[tabs]]
id = "rows"
title = "Rows"
icon = "database"
source = ["python3", "{{plugin_dir}}/run.py"]
columns = [["name", "Name"]]
detail = "info"
url = "link"
poll_secs = 15
[[tabs.actions]]
id = "act"
title = "Act"
run = ["python3", "{{plugin_dir}}/run.py"]
confirm = "Run?"
[[tabs]]
id = "term"
title = "Term"
icon = "square-terminal"
tui = ["python3", "{{plugin_dir}}/run.py"]
[[actions]]
id = "global"
title = "Global"
run = ["python3", "{{plugin_dir}}/run.py"]
confirm = "Go?"
output = "notice"
[[schedules]]
id = "sched"
every_secs = 60
run = ["python3", "{{plugin_dir}}/run.py"]
[worktree]
install = ["python3", "{{plugin_dir}}/run.py"]
teardown = ["python3", "{{plugin_dir}}/run.py"]
profile = "dev"
base = "main"
copies = [".env"]
removes = "tmp"
[tracker]
run = ["python3", "{{plugin_dir}}/run.py"]
[mcp]
run = ["python3", "{{plugin_dir}}/run.py"]
prefix = "af"
tools = ["ping"]
always_confirm = ["ping"]
exposure = "direct"
[docs]
run = ["python3", "{{plugin_dir}}/run.py"]
[[files]]
extensions = ["csv"]
names = ["Makefile"]
run = ["python3", "{{plugin_dir}}/run.py"]
private = "Data"
[[secrets]]
name = "API_KEY"
title = "Key"
description = "Desc"
required = true
default = "x"
[[hooks]]
id = "hk"
on = ["pipeline.failed"]
branches = ["main"]
run = ["python3", "{{plugin_dir}}/run.py"]
[[settings]]
key = "mode"
title = "Mode"
kind = "enum"
options = ["a", "b"]
default = "a"
[binary.linux-x86_64]
url = "https://example.test/bin"
sha256 = "{sha}"
size = 12
"#
    )
}

#[test]
fn check_accepts_every_schema_field_and_validates_tab_icons() {
    use crate::plugins::{
        Action, Binary, DaemonDef, Docs, FileHandler, GlobalAction, Hook, Mcp, Schedule, Secret,
        SettingDef, Tab, Worktree,
    };

    let sha = "a".repeat(64);
    let full = full_schema_toml(&sha);

    // compile-time coverage for every manifest and section field
    let m: Manifest = toml::from_str(&full).unwrap();
    let Manifest {
        detached,
        id,
        name,
        description,
        version,
        themes,
        tabs,
        actions,
        schedules,
        worktree,
        tracker,
        mcp,
        docs,
        files,
        secrets,
        hooks,
        settings,
        binary,
    } = &m;
    assert_eq!(*detached, 3);
    assert!(
        !id.is_empty()
            && !name.is_empty()
            && !description.is_empty()
            && !version.is_empty()
            && !themes.is_empty()
    );
    let Tab {
        id: _,
        title: _,
        source,
        columns,
        actions: tacts,
        tui,
        detail,
        url,
        poll_secs,
        icon,
    } = &tabs[0];
    assert!(
        source.is_some()
            && tui.is_none()
            && !columns.is_empty()
            && detail.is_some()
            && url.is_some()
            && poll_secs.is_some()
    );
    assert_eq!(icon.as_deref(), Some("database"));
    assert!(tabs[1].tui.is_some() && tabs[1].icon.as_deref() == Some("square-terminal"));
    let Action {
        id: _,
        title: _,
        run,
        confirm,
    } = &tacts[0];
    assert!(!run.is_empty() && confirm.is_some());
    let GlobalAction {
        id: _,
        title: _,
        run,
        confirm,
        output: _,
    } = &actions[0];
    assert!(!run.is_empty() && confirm.is_some());
    let Schedule {
        id: _,
        every_secs,
        run,
    } = &schedules[0];
    assert!(*every_secs >= 60 && !run.is_empty());
    let Worktree {
        install,
        teardown,
        profile,
        base,
        copies,
        removes,
    } = worktree.as_ref().unwrap();
    assert!(
        !install.is_empty()
            && !teardown.is_empty()
            && profile.is_some()
            && base.is_some()
            && !copies.is_empty()
            && removes.is_some()
    );
    let DaemonDef { run } = tracker.as_ref().unwrap();
    assert!(run.is_some());
    let Mcp {
        run,
        prefix,
        tools,
        always_confirm,
        exposure: _,
        binary: _,
    } = mcp.as_ref().unwrap();
    assert!(!run.is_empty() && prefix.is_some() && tools.is_some() && !always_confirm.is_empty());
    let Docs { run } = docs.as_ref().unwrap();
    assert!(run.is_some());
    let FileHandler {
        extensions,
        names,
        run,
        private,
    } = &files[0];
    assert!(!extensions.is_empty() && !names.is_empty() && run.is_some() && private.is_some());
    let Secret {
        name: _,
        title: _,
        description: _,
        required,
        default,
    } = &secrets[0];
    assert!(*required && default.is_some());
    let Hook {
        id: _,
        on,
        branches,
        run,
    } = &hooks[0];
    assert!(!on.is_empty() && !branches.is_empty() && !run.is_empty());
    let SettingDef {
        key: _,
        title: _,
        kind: _,
        options,
        default,
    } = &settings[0];
    assert!(!options.is_empty() && default.is_some());
    let Binary { url, sha256, size } = binary.values().next().unwrap();
    assert!(!url.is_empty() && sha256.len() == 64 && *size > 0);

    let dir = tempfile::tempdir().unwrap();
    put(&dir.path().join("plugin.toml"), &full);
    put(&dir.path().join("run.py"), "");
    put(&dir.path().join("theme.json"), "{}");
    assert!(check(dir.path()).is_empty(), "{:?}", check(dir.path()));

    let mcp_bin = tempfile::tempdir().unwrap();
    put(
        &mcp_bin.path().join("plugin.toml"),
        &format!(
            "detached = 2\nid = \"mb\"\nname = \"MB\"\n[mcp]\nrun = [\"{{binary}}\"]\n\
             [mcp.binary.linux-x86_64]\nurl = \"https://example.test/m\"\nsha256 = \"{sha}\"\nsize = 8\n"
        ),
    );
    assert!(
        check(mcp_bin.path()).is_empty(),
        "{:?}",
        check(mcp_bin.path())
    );

    let bad_icon = tempfile::tempdir().unwrap();
    put(
        &bad_icon.path().join("plugin.toml"),
        "detached = 2\nid = \"bad-icon\"\nname = \"Bad Icon\"\n\
         [[tabs]]\nid = \"t\"\ntitle = \"T\"\nicon = \"bogus\"\nsource = [\"python3\"]\n",
    );
    let problems = check(bad_icon.path());
    assert!(
        problems
            .iter()
            .any(|p| p.key == "tabs[0].icon" && p.message.contains("no icon bogus")),
        "{problems:?}"
    );
    assert!(
        !problems.iter().any(|p| p.message.contains("unknown key")),
        "{problems:?}"
    );
}
