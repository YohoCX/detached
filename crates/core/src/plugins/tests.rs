use std::env::consts::EXE_SUFFIX;
use std::ffi::OsString;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::json;

use super::run::{CMD_TIMEOUT, WORKTREE_CMD_TIMEOUT, cmd_timeout, execute_timed};
use super::*;
use crate::git::testutil::Sandbox;
use crate::state::Cancel;

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/plugins");
const HEAD: &str = "detached = 1\nid = \"p\"\nname = \"P\"\n";

/// A sandbox whose PATH is `bin`, with `fake_pg` there as `pg-dev`.
fn sandbox() -> Sandbox {
    let sb = Sandbox::new();
    let bin = sb.path("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::copy(
        crate::testutil::fake_pg(),
        bin.join(format!("pg-dev{EXE_SUFFIX}")),
    )
    .unwrap();
    sb.state.env.write().unwrap().path = bin.display().to_string();
    sb
}

/// `src/<name>`, a copy of the fixture's folder `name`.
fn fixture(sb: &Sandbox, name: &str) -> PathBuf {
    let from = Path::new(FIXTURE).join(name).canonicalize().unwrap();
    let (files, links) = store::read(&from, false).unwrap();
    fs::create_dir_all(sb.path("src")).unwrap();
    let to = sb.path("src").canonicalize().unwrap().join(name);
    store::copy(&from, &to, &files, &links).unwrap();
    to
}

/// `src/<id>` holding `plugin.toml` with `HEAD` under that id and `rest`.
fn folder(sb: &Sandbox, id: &str, rest: &str) -> PathBuf {
    let dir = sb.path("src").join(id);
    let head = HEAD.replace("\"p\"", &format!("{id:?}"));
    put(&dir.join("plugin.toml"), &format!("{head}{rest}"));
    dir
}

fn put(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn find(sb: &Sandbox, ws: Option<&str>, scope: &Scope, id: &str) -> Plugin {
    let all = list(&sb.state, ws).unwrap();
    (all.into_iter()
        .find(|p| p.scope == *scope && p.manifest.id == id))
    .unwrap()
}

/// Installed globally from `from`, on and accepted.
fn ready(sb: &Sandbox, from: &Path) -> Plugin {
    let p = install(&sb.state, from, &Scope::Global).unwrap();
    set_on(&sb.state, &p, true).unwrap();
    accept(&sb.state, &p).unwrap();
    find(sb, None, &Scope::Global, &p.manifest.id)
}

fn block(sb: &Sandbox) -> Value {
    sb.state
        .get_settings()
        .other
        .get(BLOCK)
        .cloned()
        .unwrap_or_default()
}

fn row(v: Value) -> Row {
    v.as_object().unwrap().clone()
}

fn go(sb: &Sandbox, p: &Plugin, cmd: Cmd) -> Result<Output> {
    run(&spec(&sb.state, p, cmd, sb.dir.path())?, &Cancel::default())
}

fn err<T>(r: Result<T>) -> String {
    r.err().expect("refused").to_string()
}

fn parse(toml: &str, files: &[&str]) -> Result<Manifest> {
    let mut all: Files = files.iter().map(|f| (PathBuf::from(f), vec![])).collect();
    all.insert("plugin.toml".into(), toml.into());
    manifest(&all, &Links::new())
}

#[test]
fn update_keeps_the_install_on_and_requests_consent_to_the_new_copy() {
    let sb = sandbox();
    let src = fixture(&sb, "local-postgres");
    let installed = ready(&sb, &src);
    put(&src.join("themes/dusk.json"), r#"{"name":"Changed"}"#);
    update(&sb.state, &installed, &src).unwrap();
    let p = find(&sb, None, &Scope::Global, "local-postgres");
    assert_eq!(p.state, State::Consent);
    assert!(accept(&sb.state, &installed).is_err());
    assert!(go(&sb, &p, Cmd::Source("databases")).is_err());
    accept(&sb.state, &p).unwrap();
    assert_eq!(
        find(&sb, None, &Scope::Global, "local-postgres").state,
        State::On
    );
}

#[test]
fn a_manifest_parses_whole_and_a_bad_one_is_refused_with_why() {
    let dir = Path::new(FIXTURE)
        .join("local-postgres")
        .canonicalize()
        .unwrap();
    let (files, links) = store::read(&dir, false).unwrap();
    let drop = Action {
        id: "drop".into(),
        title: "Drop".into(),
        run: ["pg-dev", "drop", "--", "{name}"].map(String::from).into(),
        confirm: Some("Drop {name}? Its data is gone.".into()),
    };
    let column = |k: &str, t: &str| (k.to_string(), t.to_string());
    let want = Manifest {
        detached: 1,
        id: "local-postgres".into(),
        name: "Local Postgres".into(),
        description: "Databases of pg-dev.".into(),
        version: "0.1.0".into(),
        worktree: None,
        tracker: None,
        mcp: None,
        docs: None,
        files: vec![],
        secrets: vec![],
        hooks: vec![],
        settings: vec![],
        binary: BTreeMap::new(),
        themes: vec!["themes/dusk.json".into()],
        actions: vec![],
        schedules: vec![],
        tabs: vec![
            Tab {
                id: "databases".into(),
                title: "Databases".into(),
                source: Some(["pg-dev", "list", "--json"].map(String::from).into()),
                columns: vec![
                    column("name", "Database"),
                    column("owner", "User"),
                    column("size", "Size"),
                ],
                actions: vec![drop],
                tui: None,
                detail: None,
                url: None,
                poll_secs: None,
                icon: Some("database".into()),
            },
            Tab {
                id: "psql".into(),
                title: "psql".into(),
                source: None,
                columns: vec![],
                actions: vec![],
                tui: Some(vec!["psql".into()]),
                detail: None,
                url: None,
                poll_secs: None,
                icon: None,
            },
        ],
    };
    assert_eq!(manifest(&files, &links).unwrap(), want);

    let tab = |id: &str, body: &str| format!("[[tabs]]\nid = \"{id}\"\ntitle = \"T\"\n{body}\n");
    let up = if cfg!(windows) {
        "bin/up.exe"
    } else {
        "bin/up"
    };
    let refused = [
        (format!("{HEAD}colour = 1"), "unknown field `colour`"),
        (HEAD.replace("= 1", "= 4"), "needs a newer Detached"),
        (HEAD.replace("detached = 1\n", ""), "needs detached = 1"),
        (
            HEAD.replace("\"p\"", "\"Bad_Id\""),
            "\"Bad_Id\" is not an id",
        ),
        (
            HEAD.replace("\"p\"", &format!("{:?}", "a".repeat(41))),
            "is not an id",
        ),
        (
            format!(
                "{HEAD}{}{}",
                tab("t", "tui = [\"a\"]"),
                tab("t", "tui = [\"b\"]")
            ),
            "Two tabs are t",
        ),
        (
            format!("{HEAD}{}", tab("t", "source = [\"a\"]\ntui = [\"b\"]")),
            "needs one of source and tui",
        ),
        (
            format!("{HEAD}{}", tab("t", "")),
            "needs one of source and tui",
        ),
        (
            format!("{HEAD}{}", tab("T", "tui = [\"a\"]")),
            "\"T\" is not an id",
        ),
        (
            format!(
                "{HEAD}{}[[tabs.actions]]\nid = \"a\"\ntitle = \"A\"\nrun = [\"{{name}}\"]\n",
                tab("t", "source = [\"a\"]")
            ),
            "a program cannot be a placeholder",
        ),
        (
            format!("{HEAD}{}", tab("t", "source = [\"/bin/sh\"]")),
            "leaves the plugin's folder",
        ),
        (
            format!("{HEAD}{}", tab("t", "source = [\"../up\"]")),
            "leaves the plugin's folder",
        ),
        (
            format!("{HEAD}{}", tab("t", &format!("source = [\"{up}\"]"))),
            "is not in the plugin's folder",
        ),
        (
            format!("{HEAD}themes = [\"dusk.json\"]"),
            "dusk.json is not in the plugin's folder",
        ),
    ];
    for (toml, why) in refused {
        let got = err(parse(&toml, &[]));
        assert!(got.contains(why), "{toml}\n{got}");
    }
    let program = format!("{HEAD}{}", tab("t", &format!("source = [\"{up}\"]")));
    assert!(parse(&program, &[up]).is_ok());
}

#[test]
fn v2_tab_fields_and_schedules_parse_validate_and_require_consent() {
    let toml = r#"
detached = 2
id = "ops"
name = "Ops"

[[tabs]]
id = "alerts"
title = "Alerts"
source = ["pg-dev", "list", "--json"]
columns = [["name", "Alert"]]
detail = "notes"
url = "link"
poll_secs = 15

[[schedules]]
id = "check"
every_secs = 60
run = ["pg-dev", "args", "ok"]
"#;
    let m = parse(toml, &[]).unwrap();
    assert_eq!(m.detached, 2);
    assert_eq!(m.tabs[0].detail.as_deref(), Some("notes"));
    assert_eq!(m.tabs[0].url.as_deref(), Some("link"));
    assert_eq!(m.tabs[0].poll_secs, Some(15));
    assert_eq!(
        m.schedules,
        vec![Schedule {
            id: "check".into(),
            every_secs: 60,
            run: ["pg-dev", "args", "ok"].map(String::from).into(),
        }]
    );
    assert_eq!(m.commands().count(), 2);

    let v2 = "detached = 2\nid = \"p\"\nname = \"P\"\n";
    let tab = |body: &str| format!("{v2}[[tabs]]\nid = \"t\"\ntitle = \"T\"\n{body}\n");
    let sched = |id: &str, every: u64, run: &str| {
        format!("[[schedules]]\nid = \"{id}\"\nevery_secs = {every}\nrun = {run}\n")
    };
    let refused = [
        (
            tab("source = [\"a\"]\npoll_secs = 9"),
            "poll_secs must be at least 10",
        ),
        (tab("source = [\"a\"]\ndetail = \" \""), "detail field"),
        (tab("source = [\"a\"]\nurl = \"\""), "url field"),
        (
            tab("tui = [\"a\"]\ndetail = \"body\""),
            "a TUI has no columns",
        ),
        (tab("tui = [\"a\"]\nurl = \"link\""), "a TUI has no columns"),
        (
            tab("tui = [\"a\"]\nicon = \"sparkle\""),
            "Tab t: there is no icon sparkle, take one of activity, archive, bell",
        ),
        (tab("tui = [\"a\"]\npoll_secs = 10"), "a TUI has no columns"),
        (
            format!("{v2}{}", sched("s", 59, "[\"a\"]")),
            "every_secs must be at least 60",
        ),
        (
            format!(
                "{v2}{}{}",
                sched("s", 60, "[\"a\"]"),
                sched("s", 60, "[\"b\"]")
            ),
            "Two schedules are s",
        ),
        (
            format!("{v2}{}", sched("Bad", 60, "[\"a\"]")),
            "\"Bad\" is not an id",
        ),
        (
            format!("{v2}{}", sched("s", 60, "[]")),
            "A command is empty",
        ),
    ];
    for (input, why) in refused {
        let got = err(parse(&input, &[]));
        assert!(got.contains(why), "{input}\n{got}");
    }

    let sb = sandbox();
    assert!(!any_enabled(&sb.state.get_settings()));
    let dir = folder(
        &sb,
        "sched-only",
        "[[schedules]]\nid = \"ping\"\nevery_secs = 60\nrun = [\"pg-dev\", \"args\", \"hi\"]\n",
    );
    let p = install(&sb.state, &dir, &Scope::Global).unwrap();
    assert!(!any_enabled(&sb.state.get_settings()));
    set_on(&sb.state, &p, true).unwrap();
    assert!(any_enabled(&sb.state.get_settings()));
    let pending = find(&sb, None, &Scope::Global, "sched-only");
    assert_eq!(pending.state, State::Consent);
    assert!(go(&sb, &pending, Cmd::Schedule("ping")).is_err());
    accept(&sb.state, &pending).unwrap();
    let active = find(&sb, None, &Scope::Global, "sched-only");
    assert_eq!(active.state, State::On);
    let out = go(&sb, &active, Cmd::Schedule("ping")).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap(),
        json!(["hi"])
    );
    set_on(&sb.state, &active, false).unwrap();
    assert!(!any_enabled(&sb.state.get_settings()));
}

#[cfg(windows)]
#[test]
fn on_windows_a_cmd_is_refused_as_a_path_and_found_on_path_after_exe() {
    let toml = format!("{HEAD}[[tabs]]\nid = \"t\"\ntitle = \"T\"\nsource = [\"bin/up.cmd\"]\n");
    assert!(err(parse(&toml, &["bin/up.cmd"])).contains("is an .exe"));
    let sb = sandbox();
    put(&sb.path("bin/tool.cmd"), "@echo hi\r\n");
    let dir = folder(
        &sb,
        "p",
        "[[tabs]]\nid = \"t\"\ntitle = \"T\"\nsource = [\"tool\"]\n",
    );
    let p = ready(&sb, &dir);
    let got = spec(&sb.state, &p, Cmd::Source("t"), sb.dir.path()).unwrap();
    assert_eq!(got.program, sb.path("bin/tool.cmd"));
    put(&sb.path("bin/tool.exe"), "");
    let got = spec(&sb.state, &p, Cmd::Source("t"), sb.dir.path()).unwrap();
    assert_eq!(got.program, sb.path("bin/tool.exe"));
}

#[test]
fn install_copies_the_folder_without_its_git_off_and_records_its_source() {
    let sb = sandbox();
    let src = fixture(&sb, "local-postgres");
    put(&src.join(".git/HEAD"), "ref: refs/heads/main\n");
    put(&src.join("bin/up"), "#!/bin/sh\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(src.join("bin/up"), fs::Permissions::from_mode(0o755)).unwrap();
    }
    let p = install(&sb.state, &src, &Scope::Global).unwrap();
    assert_eq!((p.state.clone(), p.shadowed), (State::Off, false));
    assert_eq!(
        p.dir,
        store::real_root(&sb.path("config/plugins/local-postgres")).unwrap()
    );
    assert!(!p.dir.join(".git").exists());
    assert_eq!(fs::read(p.dir.join("bin/up")).unwrap(), b"#!/bin/sh\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(p.dir.join("bin/up"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111);
    }
    let source = crate::os::canonical(&src).unwrap().display().to_string();
    assert!(!source.starts_with(r"\\?\"), "{source}");
    assert_eq!(
        block(&sb),
        json!({"global": {"local-postgres": {"on": false, "source": source}}, "workspaces": {}})
    );
    let (files, links) = store::read_capped(&crate::os::canonical(&src).unwrap(), MAX).unwrap();
    assert_eq!(p.hash, store::hash(&files, &links));
    update(&sb.state, &p, &src).unwrap();
    assert_eq!(
        block(&sb)["global"]["local-postgres"]["source"],
        json!(source)
    );
}

#[test]
fn a_second_install_of_an_id_and_a_folder_over_8_mb_are_refused_and_leave_nothing() {
    let sb = sandbox();
    let src = fixture(&sb, "local-postgres");
    let first = install(&sb.state, &src, &Scope::Global).unwrap();
    let again = err(install(&sb.state, &src, &Scope::Global));
    assert!(
        again.contains("local-postgres is already installed"),
        "{again}"
    );
    assert_eq!(
        fs::read_dir(first.dir.parent().unwrap()).unwrap().count(),
        1
    );

    let big = folder(&sb, "big", "");
    fs::write(big.join("blob"), vec![0; MAX as usize]).unwrap();
    assert!(err(install(&sb.state, &big, &Scope::Global)).contains("more than 8 MB"));
    assert!(!sb.path("config/plugins/big").exists());
    assert!(block(&sb)["global"].get("big").is_none());

    sb.state.set_block(BLOCK, 5).unwrap();
    let late = folder(&sb, "late", "");
    assert!(err(install(&sb.state, &late, &Scope::Global)).contains("is not valid"));
    assert!(!sb.path("config/plugins/late").exists());
}

#[test]
fn keys_of_a_newer_build_in_the_block_survive_a_save() {
    let sb = sandbox();
    let p = install(&sb.state, &fixture(&sb, "local-postgres"), &Scope::Global).unwrap();
    let mut newer = block(&sb);
    newer["later"] = json!(2);
    newer["global"]["local-postgres"]["later"] = json!(1);
    sb.state.set_block(BLOCK, &newer).unwrap();
    set_on(&sb.state, &p, true).unwrap();
    newer["global"]["local-postgres"]["on"] = json!(true);
    assert_eq!(block(&sb), newer);
}

#[test]
fn a_link_out_of_the_folder_and_a_special_file_are_refused_and_leave_nothing() {
    let sb = sandbox();
    let out = folder(&sb, "out", "");
    put(&sb.path("secret"), "s");
    crate::testutil::symlink_file(sb.path("secret"), out.join("leak")).unwrap();
    assert!(err(install(&sb.state, &out, &Scope::Global)).contains("must lead inside"));
    #[cfg(unix)]
    {
        let special = folder(&sb, "special", "");
        let fifo = std::ffi::CString::new(special.join("s").to_str().unwrap()).unwrap();
        // SAFETY: a NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert!(err(install(&sb.state, &special, &Scope::Global)).contains("special files"));
    }
    assert!(!sb.path("config/plugins").exists());
    assert_eq!(block(&sb), Value::Null);
}

#[test]
fn a_workspace_sees_its_own_plugins_over_the_global_ones_and_no_other_s() {
    let sb = sandbox();
    let (a, b) = (
        sb.state.save_workspace("A".into(), None).unwrap(),
        sb.state.save_workspace("B".into(), None).unwrap(),
    );
    let src = fixture(&sb, "local-postgres");
    install(&sb.state, &src, &Scope::Global).unwrap();
    let own = install(&sb.state, &src, &Scope::Workspace(a.clone())).unwrap();
    assert_eq!(
        own.dir,
        store::real_root(&sb.path(&format!("data/workspaces/{a}/plugins/local-postgres"))).unwrap()
    );
    let seen = |ws: Option<&str>| -> Vec<_> {
        let all = list(&sb.state, ws).unwrap();
        all.into_iter().map(|p| (p.scope, p.shadowed)).collect()
    };
    assert_eq!(
        seen(Some(&a)),
        [(Scope::Global, true), (Scope::Workspace(a.clone()), false)]
    );
    assert_eq!(seen(Some(&b)), [(Scope::Global, false)]);
    assert_eq!(seen(None), [(Scope::Global, false)]);

    set_on(&sb.state, &own, true).unwrap();
    sb.state.remove_workspace(a.clone()).unwrap();
    assert_eq!(seen(Some(&a)), [(Scope::Global, false)]);
    assert!(
        err(spec(
            &sb.state,
            &own,
            Cmd::Source("databases"),
            sb.dir.path()
        ))
        .contains("No workspace")
    );
    assert!(block(&sb)["workspaces"].get(&a).is_some());
    set_on(
        &sb.state,
        &find(&sb, None, &Scope::Global, "local-postgres"),
        true,
    )
    .unwrap();
    assert_eq!(block(&sb)["workspaces"], json!({}));
}

#[test]
fn a_command_runs_only_while_its_files_are_the_accepted_ones() {
    let sb = sandbox();
    let themes = folder(&sb, "themes", "themes = [\"t.json\"]\n");
    put(&themes.join("t.json"), "{}");
    let p = install(&sb.state, &themes, &Scope::Global).unwrap();
    set_on(&sb.state, &p, true).unwrap();
    assert_eq!(find(&sb, None, &Scope::Global, "themes").state, State::On);

    let src = fixture(&sb, "local-postgres");
    let p = install(&sb.state, &src, &Scope::Global).unwrap();
    let source = Cmd::Source("databases");
    let refused = |p: &Plugin, why: &str| {
        let got = err(spec(&sb.state, p, source, sb.dir.path()));
        assert!(got.contains(why), "{got}");
    };
    refused(&p, "Local Postgres is off");
    set_on(&sb.state, &p, true).unwrap();
    let p = find(&sb, None, &Scope::Global, "local-postgres");
    assert_eq!(p.state, State::Consent);
    refused(&p, "Local Postgres changed");
    accept(&sb.state, &p).unwrap();
    let seen = find(&sb, None, &Scope::Global, "local-postgres");
    assert_eq!(seen.state, State::On);
    assert!(spec(&sb.state, &seen, source, sb.dir.path()).is_ok());

    put(&p.dir.join("themes/dusk.json"), "{\"name\": \"Changed\"}");
    let changed = find(&sb, None, &Scope::Global, "local-postgres");
    assert_eq!(changed.state, State::Consent);
    refused(&seen, "Local Postgres changed");
    assert!(err(accept(&sb.state, &p)).contains("changed: review it again"));
    accept(&sb.state, &changed).unwrap();
    assert!(spec(&sb.state, &changed, source, sb.dir.path()).is_ok());

    set_on(&sb.state, &changed, false).unwrap();
    assert_eq!(
        find(&sb, None, &Scope::Global, "local-postgres").state,
        State::Off
    );
    refused(&changed, "Local Postgres is off");
    set_on(&sb.state, &changed, true).unwrap();
    assert_eq!(
        find(&sb, None, &Scope::Global, "local-postgres").state,
        State::On
    );
}

#[test]
fn a_row_s_value_stays_one_argument_and_never_an_option_or_a_placeholder() {
    let sb = sandbox();
    let action = |id: &str, run: &str| {
        format!(
            "[[tabs.actions]]\nid = \"{id}\"\ntitle = \"A\"\nrun = [\"pg-dev\", \"args\", {run}]\n"
        )
    };
    let toml = [
        "[[tabs]]\nid = \"t\"\ntitle = \"T\"\nsource = [\"pg-dev\", \"args\", \"{name}\"]\n"
            .to_string(),
        action("one", "\"{name}\""),
        action("bare", "\"{v}\""),
        action("dashed", "\"--\", \"{v}\""),
        action("inside", "\"--name={v}\""),
        action("two", "\"{v}\", \"{other}\""),
    ];
    let p = ready(&sb, &folder(&sb, "args", &toml.concat()));
    let args = |action: &str, row: Value| -> Result<Value> {
        let out = go(
            &sb,
            &p,
            Cmd::Action("t", action, Some(&super::tests::row(row))),
        )?;
        Ok(serde_json::from_slice(&out.stdout).unwrap())
    };
    assert_eq!(
        args("one", json!({"name": "a b; rm -rf /"})).unwrap(),
        json!(["a b; rm -rf /"])
    );
    assert_eq!(args("one", json!({"name": 7})).unwrap(), json!(["7"]));
    assert_eq!(args("one", json!({"name": true})).unwrap(), json!(["true"]));
    let option = err(args("bare", json!({"v": "--all"})));
    assert!(option.contains("--all would be an option"), "{option}");
    let slash = args("bare", json!({"v": "/all"}));
    match cfg!(windows) {
        true => assert!(err(slash).contains("/all would be an option")),
        false => assert_eq!(slash.unwrap(), json!(["/all"])),
    }
    assert_eq!(
        args("dashed", json!({"v": "--all"})).unwrap(),
        json!(["--", "--all"])
    );
    assert_eq!(
        args("inside", json!({"v": "--all"})).unwrap(),
        json!(["--name=--all"])
    );
    let nested = json!({"v": "{other}", "other": "x"});
    assert_eq!(args("two", nested).unwrap(), json!(["{other}", "x"]));
    for v in [
        json!({}),
        json!({"v": null}),
        json!({"v": [1]}),
        json!({"v": {"a": 1}}),
    ] {
        let got = err(args("bare", v));
        assert!(got.contains("The row's v is not"), "{got}");
    }
    assert!(err(go(&sb, &p, Cmd::Action("t", "one", None))).contains("needs a row"));
    let literal = go(&sb, &p, Cmd::Source("t")).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&literal.stdout).unwrap(),
        json!(["{name}"])
    );
}

#[test]
fn a_bare_name_is_found_on_path_s_absolute_entries_alone() {
    let sb = sandbox();
    let p = ready(&sb, &fixture(&sb, "local-postgres"));
    let work = sb.path("work");
    fs::create_dir_all(&work).unwrap();
    fs::copy(
        crate::testutil::fake_pg(),
        work.join(format!("pg-dev{EXE_SUFFIX}")),
    )
    .unwrap();
    let pg = sb.path("bin").join(format!("pg-dev{EXE_SUFFIX}"));
    let program = || spec(&sb.state, &p, Cmd::Source("databases"), &work).map(|s| s.program);
    assert_eq!(program().unwrap(), pg);
    let path = |dirs: &[&Path]| std::env::join_paths(dirs).unwrap().into_string().unwrap();
    sb.state.env.write().unwrap().path = path(&[Path::new("."), &sb.path("bin")]);
    assert_eq!(program().unwrap(), pg);
    let spec = spec(&sb.state, &p, Cmd::Source("databases"), &work).unwrap();
    let child = spec.env.iter().find(|(k, _)| k == "PATH").unwrap();
    assert_eq!(
        child.1,
        sb.path("bin"),
        "the command's own PATH has no relative entry"
    );
    sb.state.env.write().unwrap().path = path(&[Path::new(".")]);
    assert!(err(program()).contains("pg-dev is not on PATH"));
}

#[test]
fn a_command_gets_the_login_env_without_any_detached_name() {
    const CHILD: &str = "PLUGINS_ENV_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let name = "plugins::tests::a_command_gets_the_login_env_without_any_detached_name";
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name])
            .env(CHILD, "1")
            .env("DETACHED_SOCKET", "/tmp/owner.sock")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success() && text.contains("1 passed"),
            "{text}{stderr}"
        );
        return;
    }
    let sb = sandbox();
    {
        let mut env = sb.state.env.write().unwrap();
        let socket = ("DETACHED_SOCKET".to_string(), "/tmp/owner.sock".to_string());
        env.login = Arc::new(vec![("LOGIN_ONLY_TEST".into(), "1".into()), socket.clone()]);
        env.vars.push(socket);
    }
    let tabs = "[[tabs]]\nid = \"t\"\ntitle = \"T\"\nsource = [\"pg-dev\", \"env\"]\n\
        [[tabs]]\nid = \"tui\"\ntitle = \"TUI\"\ntui = [\"pg-dev\", \"env\"]\n";
    let p = ready(&sb, &folder(&sb, "env", tabs));
    let names: Vec<String> =
        serde_json::from_slice(&go(&sb, &p, Cmd::Source("t")).unwrap().stdout).unwrap();
    assert!(names.iter().any(|n| n == "LOGIN_ONLY_TEST"), "{names:?}");
    assert!(names.iter().any(|n| n == CHILD), "{names:?}");
    assert!(
        names.iter().any(|n| n.eq_ignore_ascii_case("PATH")),
        "{names:?}"
    );
    assert!(
        !names
            .iter()
            .any(|n| n.to_ascii_uppercase().starts_with("DETACHED_")),
        "{names:?}"
    );
    let tui = spec(&sb.state, &p, Cmd::Tui("tui"), sb.dir.path()).unwrap();
    let get = |k: &str| tui.env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    assert_eq!(
        (get("TERM").unwrap(), get("COLORTERM").unwrap()),
        ("xterm-256color".into(), "truecolor".into())
    );
}

#[test]
fn run_returns_the_output_and_exit_and_ends_a_cancelled_or_flooding_command() {
    let sb = sandbox();
    let dbs = json!([{"name": "shop", "owner": "me", "size": 8192}, {"name": "blog", "owner": "me", "size": 0}]);
    fs::write(sb.path("bin/dbs.json"), dbs.to_string()).unwrap();
    let p = ready(&sb, &fixture(&sb, "local-postgres"));
    let listed = go(&sb, &p, Cmd::Source("databases")).unwrap();
    assert_eq!(
        (
            listed.code,
            serde_json::from_slice::<Value>(&listed.stdout).unwrap()
        ),
        (Some(0), dbs)
    );

    let drop = |name: &str| {
        go(
            &sb,
            &p,
            Cmd::Action("databases", "drop", Some(&row(json!({"name": name})))),
        )
        .unwrap()
    };
    let failed = drop("nosuch");
    assert_eq!(failed.code, Some(1));
    assert!(
        failed.stderr.contains("no database nosuch"),
        "{}",
        failed.stderr
    );
    assert_eq!(drop("shop").code, Some(0));
    let left: Value = serde_json::from_slice(&fs::read(sb.path("bin/dbs.json")).unwrap()).unwrap();
    assert_eq!(left, json!([{"name": "blog", "owner": "me", "size": 0}]));

    let sleep = ready(
        &sb,
        &folder(
            &sb,
            "sleep",
            "[[tabs]]\nid = \"t\"\ntitle = \"T\"\nsource = [\"pg-dev\", \"sleep\"]\n",
        ),
    );
    let spec = spec(&sb.state, &sleep, Cmd::Source("t"), sb.dir.path()).unwrap();
    let cancel = Cancel::default();
    let pid = sb.path("bin/sleep.pid");
    let running = std::thread::scope(|s| {
        let r = s.spawn(|| run(&spec, &cancel));
        crate::testutil::eventually("fake_pg sleeps", || pid.exists());
        cancel.store(true, Ordering::SeqCst);
        r.join().unwrap()
    });
    assert!(matches!(running, Err(Error::Cancelled)), "{running:?}");
    let pid = fs::read_to_string(pid).unwrap().parse().unwrap();
    crate::testutil::eventually("fake_pg sleep ends", || !crate::testutil::alive(pid));

    fs::write(
        sb.path("bin/dbs.json"),
        json!([{"name": "x".repeat(MAX as usize)}]).to_string(),
    )
    .unwrap();
    assert!(err(go(&sb, &p, Cmd::Source("databases"))).contains("printed more than 8 MB"));
}

#[test]
fn remove_deletes_the_copy_and_its_entry_and_keeps_the_source() {
    let sb = sandbox();
    let src = fixture(&sb, "local-postgres");
    let p = ready(&sb, &src);
    remove(&sb.state, &p).unwrap();
    assert!(!p.dir.exists());
    assert_eq!(fs::read_dir(p.dir.parent().unwrap()).unwrap().count(), 0);
    assert_eq!(block(&sb)["global"], json!({}));
    assert!(src.join("plugin.toml").is_file());
    assert!(list(&sb.state, None).unwrap().is_empty());
}

#[test]
fn plugin_dir_expands_in_tracker_source_and_action_args() {
    let sb = sandbox();
    let body = "\
[tracker]
run = [\"pg-dev\", \"{plugin_dir}/tracker.py\"]
[[tabs]]
id = \"t\"
title = \"T\"
source = [\"pg-dev\", \"{plugin_dir}/list.py\"]
[[tabs.actions]]
id = \"ping\"
title = \"Ping\"
run = [\"pg-dev\", \"{plugin_dir}/ping.py\"]
[[tabs.actions]]
id = \"run\"
title = \"Run\"
run = [\"pg-dev\", \"{plugin_dir}/run.py\", \"{name}\"]
";
    let p = ready(&sb, &folder(&sb, "pdir", body));
    let dir = p.dir.to_string_lossy().into_owned();

    let tracker = spec(&sb.state, &p, Cmd::Tracker, sb.dir.path()).unwrap();
    assert_eq!(
        tracker.args,
        vec![p.dir.join("tracker.py").into_os_string()]
    );

    let source = spec(&sb.state, &p, Cmd::Source("t"), sb.dir.path()).unwrap();
    assert_eq!(source.args, vec![OsString::from(format!("{dir}/list.py"))]);

    assert!(!p.manifest.tabs[0].actions[0].needs_row());
    let ping = spec(&sb.state, &p, Cmd::Action("t", "ping", None), sb.dir.path()).unwrap();
    assert_eq!(ping.args, vec![OsString::from(format!("{dir}/ping.py"))]);

    assert!(p.manifest.tabs[0].actions[1].needs_row());
    // Row values containing {plugin_dir} must stay literal rather than expanding again.
    let r = row(json!({"name": "{plugin_dir}"}));
    let act = spec(
        &sb.state,
        &p,
        Cmd::Action("t", "run", Some(&r)),
        sb.dir.path(),
    )
    .unwrap();
    assert_eq!(
        act.args,
        vec![
            OsString::from(format!("{dir}/run.py")),
            OsString::from("{plugin_dir}"),
        ]
    );
}

#[test]
fn mcp_and_secrets_manifest_rules_and_outline_example_parse() {
    const HEAD2: &str = "detached = 2\nid = \"p\"\nname = \"P\"\n";
    let outline_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/plugins/outline")
        .canonicalize()
        .unwrap();
    let (files, links) = store::read(&outline_dir, false).unwrap();
    let m = manifest(&files, &links).unwrap();
    assert_eq!(m.detached, 2);
    assert_eq!(m.id, "outline");
    let mcp = m.mcp.as_ref().unwrap();
    assert!(
        mcp.tools
            .as_ref()
            .unwrap()
            .contains(&"search_documents".into())
    );
    assert!(
        mcp.tools
            .as_ref()
            .unwrap()
            .contains(&"read_document".into())
    );
    assert!(
        !mcp.tools
            .as_ref()
            .unwrap()
            .iter()
            .any(|t| t.contains("delete") || t.contains("create"))
    );
    assert_eq!(m.commands().count(), 1);
    assert_eq!(mcp.run, ["detached-outline"]);
    assert!(m.docs.is_some());
    assert!(m.docs_shares_mcp());
    assert_eq!(m.secrets.len(), 2);
    assert_eq!(m.secrets[0].name, "OUTLINE_API_KEY");
    assert!(m.secrets[0].required);
    assert_eq!(m.secrets[1].name, "OUTLINE_API_URL");
    assert_eq!(
        m.secrets[1].default.as_deref(),
        Some("https://app.getoutline.com/api")
    );

    let refused = [
        (
            format!("{HEAD}[mcp]\nrun = [\"fake-mcp\"]\n"),
            "require detached = 2",
        ),
        (
            format!("{HEAD}[[secrets]]\nname = \"A\"\ntitle = \"A\"\n"),
            "require detached = 2",
        ),
        (
            format!("{HEAD2}[[secrets]]\nname = \"1BAD\"\ntitle = \"Bad\"\n"),
            "is not a variable name",
        ),
        (
            format!("{HEAD2}[[secrets]]\nname = \"DETACHED_X\"\ntitle = \"Bad\"\n"),
            "cannot start with DETACHED_",
        ),
        (
            format!(
                "{HEAD2}[[secrets]]\nname = \"A\"\ntitle = \"A\"\n[[secrets]]\nname = \"A\"\ntitle = \"B\"\n"
            ),
            "Two secrets are A",
        ),
        (format!("{HEAD2}[mcp]\nrun = []\n"), "A command is empty"),
        (
            format!(
                "{HEAD2}[mcp]\nrun = [\"fake-mcp\"]\nprefix = \"{}\"\n",
                "a".repeat(17)
            ),
            "is not an MCP prefix",
        ),
        (
            format!("{HEAD2}[mcp]\nrun = [\"fake-mcp\"]\nprefix = \"Bad_Prefix\"\n"),
            "is not an MCP prefix",
        ),
        (
            "detached = 2\nid = \"very-long-plugin-identifier\"\nname = \"Long\"\n[mcp]\nrun = [\"fake-mcp\"]\ntools = [\"a_very_long_tool_name\"]\n"
                .to_string(),
            "max 36",
        ),
        (
            format!("{HEAD2}[mcp]\nrun = [\"uvx\", \"mcp-outline\"]\n"),
            "Pin the uvx package version",
        ),
        (
            format!("{HEAD2}[mcp]\nrun = [\"uvx\", \"--from\", \"mcp-outline\", \"cmd\"]\n"),
            "Pin the uvx package version",
        ),
        (
            format!("{HEAD2}[mcp]\nrun = [\"uvx\", \"mcp-outline==1.*\"]\n"),
            "e.g. mcp-outline==<version>",
        ),
        (
            format!("{HEAD2}[mcp]\nrun = [\"npx\", \"my-mcp\"]\n"),
            "e.g. my-mcp@<version>",
        ),
        (
            format!("{HEAD2}[mcp]\nrun = [\"npx\", \"-y\", \"@scope/pkg\"]\n"),
            "e.g. @scope/pkg@<version>",
        ),
        (
            format!("{HEAD2}[mcp]\nrun = [\"npx\", \"-y\", \"@scope/pkg@latest\"]\n"),
            "e.g. @scope/pkg@<version>",
        ),
        (
            format!("{HEAD2}[mcp]\nrun = [\"npx\", \"my-mcp@latest\"]\n"),
            "e.g. my-mcp@<version>",
        ),
        (
            format!("{HEAD2}[mcp]\nrun = [\"npx\", \"my-mcp@1.*\"]\n"),
            "e.g. my-mcp@<version>",
        ),
        (
            format!("{HEAD2}[mcp]\nrun = [\"npx\", \"my-mcp@1.x\"]\n"),
            "e.g. my-mcp@<version>",
        ),
        (
            format!("{HEAD2}[mcp]\nrun = [\"npx\", \"my-mcp@1.2.X\"]\n"),
            "e.g. my-mcp@<version>",
        ),
        (
            format!("{HEAD2}[mcp]\nrun = [\"npx\", \"my-mcp@1.2\"]\n"),
            "e.g. my-mcp@<version>",
        ),
        (
            format!("{HEAD2}[mcp]\nrun = [\"npx\", \"-p\", \"my-mcp\", \"cmd\"]\n"),
            "e.g. my-mcp@<version>",
        ),
    ];
    for (toml, why) in refused {
        let got = err(parse(&toml, &[]));
        assert!(got.contains(why), "{toml}\n{got}");
    }

    let accepted = [
        format!("{HEAD2}[mcp]\nrun = [\"uvx\", \"mcp-outline==1.11.0\"]\n"),
        format!("{HEAD2}[mcp]\nrun = [\"uvx\", \"--from\", \"mcp-outline==1.11.0\", \"cmd\"]\n"),
        format!("{HEAD2}[mcp]\nrun = [\"npx\", \"-y\", \"@scope/pkg@1.2.3\"]\n"),
        format!("{HEAD2}[mcp]\nrun = [\"npx\", \"my-mcp@1.0.0\"]\n"),
        format!("{HEAD2}[mcp]\nrun = [\"npx\", \"my-mcp@1.2.3-next.1\"]\n"),
        format!("{HEAD2}[mcp]\nrun = [\"npx\", \"-p\", \"my-mcp@1.0.0\", \"cmd\"]\n"),
        "detached = 2\nid = \"very-long-plugin-identifier\"\nname = \"Long\"\n[mcp]\nrun = [\"fake-mcp\"]\nprefix = \"short\"\ntools = [\"a_very_long_tool_name\"]\nalways_confirm = [\"a_very_long_tool_name\"]\n"
            .to_string(),
    ];
    for toml in accepted {
        assert!(parse(&toml, &[]).is_ok(), "{toml}");
    }
}

#[test]
fn mcp_spec_expands_plugin_dir_uses_plugin_cwd_and_remove_clears_secrets() {
    let sb = sandbox();
    let dir = sb.path("src/dir-demo");
    put(
        &dir.join("plugin.toml"),
        "detached = 2\nid = \"dir-demo\"\nname = \"Dir Demo\"\n[mcp]\nrun = [\"pg-dev\", \"{plugin_dir}/server.py\", \"--root={plugin_dir}\"]\n[[secrets]]\nname = \"TOK\"\ntitle = \"Tok\"\n",
    );
    let p = ready(&sb, &dir);
    crate::secrets::save_plugin(
        &sb.state,
        &Scope::Global,
        "dir-demo",
        &[("TOK".into(), Some("secret-val".into()))],
    )
    .unwrap();
    let s = spec(&sb.state, &p, Cmd::Mcp, sb.dir.path()).unwrap();
    assert_eq!(s.cwd, p.dir);
    assert_eq!(s.args[0], p.dir.join("server.py").into_os_string());
    assert_eq!(
        s.args[1],
        OsString::from(format!("--root={}", p.dir.display()))
    );

    remove(&sb.state, &p).unwrap();
    assert!(
        crate::secrets::plugin_names(&sb.state, &Scope::Global, "dir-demo")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn remove_stops_when_secrets_cannot_be_deleted() {
    use crate::accounts::store::TokenStore;

    struct Locked;
    impl TokenStore for Locked {
        fn get(&self, _: &str) -> Result<Option<String>> {
            Err(other("locked"))
        }
        fn set(&self, _: &str, _: &str) -> Result<()> {
            Err(other("locked"))
        }
        fn delete(&self, _: &str) -> Result<()> {
            Err(other("locked"))
        }
    }

    let mut sb = sandbox();
    let dir = sb.path("src/sec-demo");
    put(
        &dir.join("plugin.toml"),
        "detached = 2\nid = \"sec-demo\"\nname = \"Sec Demo\"\n[[secrets]]\nname = \"TOK\"\ntitle = \"Tok\"\n",
    );
    let p = ready(&sb, &dir);
    crate::secrets::save_plugin(
        &sb.state,
        &Scope::Global,
        "sec-demo",
        &[("TOK".into(), Some("secret-val".into()))],
    )
    .unwrap();

    let keys = sb.state.tokens.clone();
    sb.state.tokens = Arc::new(Locked);
    let failed = err(remove(&sb.state, &p));
    assert!(failed.contains("credential store"), "{failed}");
    assert!(p.dir.exists());
    assert_eq!(list(&sb.state, None).unwrap().len(), 1);
    assert!(block(&sb)["global"].get("sec-demo").is_some());

    sb.state.tokens = keys;
    assert_eq!(
        crate::secrets::plugin_names(&sb.state, &Scope::Global, "sec-demo").unwrap(),
        ["TOK"]
    );
    remove(&sb.state, &p).unwrap();
    assert!(!p.dir.exists());
    assert!(
        crate::secrets::plugin_names(&sb.state, &Scope::Global, "sec-demo")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_skill_only_plugin_requires_consent_and_fixture_has_local_postgres_skill() {
    let sb = sandbox();
    let dir = folder(&sb, "docs-only", "");
    put(
        &dir.join("skills/find-docs/SKILL.md"),
        "---\ndescription: Find docs\n---\nSearch first.",
    );
    let p = install(&sb.state, &dir, &Scope::Global).unwrap();
    set_on(&sb.state, &p, true).unwrap();
    let listed = find(&sb, None, &Scope::Global, "docs-only");
    assert_eq!(listed.state, State::Consent);
    accept(&sb.state, &listed).unwrap();
    let accepted = find(&sb, None, &Scope::Global, "docs-only");
    assert_eq!(accepted.state, State::On);

    put(&accepted.dir.join("skills/find-docs/SKILL.md"), "Changed.");
    assert_eq!(
        find(&sb, None, &Scope::Global, "docs-only").state,
        State::Consent
    );

    for (id, rel) in [
        ("playbooks-only", "playbooks/ship.md"),
        ("caps-skills", "Skills/find-docs/SKILL.md"),
        ("caps-playbooks", "Playbooks/ship.md"),
    ] {
        let dir = folder(&sb, id, "");
        put(&dir.join(rel), "Content.");
        let p = install(&sb.state, &dir, &Scope::Global).unwrap();
        set_on(&sb.state, &p, true).unwrap();
        assert_eq!(find(&sb, None, &Scope::Global, id).state, State::Consent);
    }

    let fixture_src = fixture(&sb, "local-postgres");
    assert!(fixture_src.join("skills/local-postgres/SKILL.md").is_file());
}

#[test]
fn global_actions_parse_validate_require_consent_and_substitute_with_injection_guard() {
    let v2 = r#"
detached = 2
id = "kit"
name = "Kit"

[[actions]]
id = "copy-ref"
title = "Copy Ref"
run = ["pg-dev", "args", "--", "{repo}", "{branch}", "{head}", "{plugin_dir}"]
output = "clipboard"

[[actions]]
id = "bare"
title = "Bare"
run = ["pg-dev", "args", "{branch}"]
confirm = "Run on {branch} at {head}?"
output = "notice"

[[actions]]
id = "inside"
title = "Inside"
run = ["pg-dev", "args", "--branch={branch}"]

[[actions]]
id = "dir-only"
title = "Dir Only"
run = ["pg-dev", "args", "{plugin_dir}/tool"]

[[actions]]
id = "unknown"
title = "Unknown"
run = ["pg-dev", "args", "{nope}"]
"#;
    let parsed = parse(v2, &[]).unwrap();
    assert_eq!(parsed.detached, 2);
    assert_eq!(parsed.actions.len(), 5);
    assert_eq!(parsed.actions[0].output, ActionOutput::Clipboard);
    assert_eq!(parsed.actions[1].output, ActionOutput::Notice);
    assert_eq!(parsed.actions[2].output, ActionOutput::Status);
    assert!(parsed.actions[0].needs_repo());
    assert!(parsed.actions[1].needs_repo());
    assert!(!parsed.actions[3].needs_repo());
    assert_eq!(parsed.commands().count(), 5);

    let refused = [
        (
            format!(
                "{HEAD}[[actions]]\nid = \"a\"\ntitle = \"A\"\nrun = [\"pg-dev\"]\n\
                 [[actions]]\nid = \"a\"\ntitle = \"B\"\nrun = [\"pg-dev\"]\n"
            ),
            "Two actions are a",
        ),
        (
            format!(
                "{HEAD}[[tabs]]\nid = \"dup\"\ntitle = \"T\"\ntui = [\"pg-dev\"]\n\
                 [[actions]]\nid = \"dup\"\ntitle = \"A\"\nrun = [\"pg-dev\"]\n"
            ),
            "Action dup has the same id as a tab",
        ),
        (
            format!(
                "{HEAD}[[actions]]\nid = \"a\"\ntitle = \"A\"\nrun = [\"pg-dev\"]\noutput = \"file\"\n"
            ),
            "unknown variant `file`",
        ),
        (
            format!("{HEAD}[[actions]]\nid = \"a\"\ntitle = \"A\"\nrun = [\"{{plugin_dir}}/x\"]\n"),
            "a program cannot be a placeholder",
        ),
    ];
    for (toml, why) in refused {
        let got = err(parse(&toml, &[]));
        assert!(got.contains(why), "{toml}\n{got}");
    }

    let sb = sandbox();
    // Keep system PATH so Windows git finds sh while pg-dev still resolves from bin.
    let old = std::env::var("PATH").unwrap();
    sb.state.env.write().unwrap().path =
        std::env::join_paths(std::iter::once(sb.path("bin")).chain(std::env::split_paths(&old)))
            .unwrap()
            .into_string()
            .unwrap();
    let dir = sb.path("src/kit");
    put(&dir.join("plugin.toml"), v2);
    let installed = install(&sb.state, &dir, &Scope::Global).unwrap();
    set_on(&sb.state, &installed, true).unwrap();
    let pending = find(&sb, None, &Scope::Global, "kit");
    assert_eq!(pending.state, State::Consent);
    accept(&sb.state, &pending).unwrap();
    let p = find(&sb, None, &Scope::Global, "kit");
    assert_eq!(p.state, State::On);

    let repo = sb.clone_pair("app");
    let ctx = resolve_context(&sb.state, Some(&repo));
    assert_eq!(ctx.repo.as_deref(), Some(repo.as_path()));
    assert_eq!(ctx.branch.as_deref(), Some("main"));
    assert!(ctx.head.as_deref().is_some_and(|h| h.len() == 40));

    let out = go(&sb, &p, Cmd::GlobalAction("copy-ref", &ctx)).unwrap();
    let got: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        got,
        json!([
            "--",
            repo.display().to_string(),
            "main",
            ctx.head.as_deref().unwrap(),
            p.dir.display().to_string(),
        ])
    );
    assert_eq!(
        p.manifest.actions[1]
            .confirmation(&ctx, &p.dir)
            .unwrap()
            .as_deref(),
        Some(format!("Run on main at {}?", ctx.head.as_deref().unwrap()).as_str())
    );

    let evil = ActionContext {
        repo: Some(repo.clone()),
        branch: Some("--upload-pack=sh".into()),
        head: ctx.head.clone(),
    };
    assert!(
        err(spec(&sb.state, &p, Cmd::GlobalAction("bare", &evil), &repo))
            .contains("--upload-pack=sh would be an option")
    );
    let ok_dashed = go(&sb, &p, Cmd::GlobalAction("copy-ref", &evil)).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&ok_dashed.stdout).unwrap()[2],
        json!("--upload-pack=sh")
    );
    let ok_inside = go(&sb, &p, Cmd::GlobalAction("inside", &evil)).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&ok_inside.stdout).unwrap(),
        json!(["--branch=--upload-pack=sh"])
    );
    let slash = ActionContext {
        repo: Some(repo.clone()),
        branch: Some("/all".into()),
        head: ctx.head.clone(),
    };
    let slash_res = go(&sb, &p, Cmd::GlobalAction("bare", &slash));
    match cfg!(windows) {
        true => assert!(err(slash_res).contains("/all would be an option")),
        false => assert_eq!(
            serde_json::from_slice::<Value>(&slash_res.unwrap().stdout).unwrap(),
            json!(["/all"])
        ),
    }

    let nested = ActionContext {
        repo: Some(repo.clone()),
        branch: Some("{head}".into()),
        head: Some("abc123".into()),
    };
    let nested_out = go(&sb, &p, Cmd::GlobalAction("bare", &nested)).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&nested_out.stdout).unwrap(),
        json!(["{head}"])
    );

    let empty = ActionContext::default();
    assert!(err(go(&sb, &p, Cmd::GlobalAction("bare", &empty))).contains("needs a repository"));
    assert!(err(go(&sb, &p, Cmd::GlobalAction("unknown", &ctx))).contains("Unknown placeholder"));
    let detached = ActionContext {
        repo: Some(repo.clone()),
        branch: None,
        head: ctx.head.clone(),
    };
    assert!(err(go(&sb, &p, Cmd::GlobalAction("bare", &detached))).contains("no current branch"));
    let dir_only = go(&sb, &p, Cmd::GlobalAction("dir-only", &empty)).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&dir_only.stdout).unwrap(),
        json!([format!("{}/tool", p.dir.display())])
    );

    assert_eq!(
        parse_output(
            br#"{"notice":{"level":"warn","title":"Heads up","body":"2 items","url":"https://example.com"},"extra":1}"#
        ).notice,
        Some(PluginNotice {
            level: NoticeLevel::Warn,
            title: "Heads up".into(),
            body: Some("2 items".into()),
            url: Some("https://example.com".into()),
        })
    );
    assert_eq!(
        parse_output(br#"{"notice":{"title":"Done"}}"#).notice,
        Some(PluginNotice {
            level: NoticeLevel::Info,
            title: "Done".into(),
            body: None,
            url: None,
        })
    );
    assert_eq!(
        parse_output(br#"{"notice":{"body":"Done"}}"#).notice,
        Some(PluginNotice {
            level: NoticeLevel::Info,
            title: String::new(),
            body: Some("Done".into()),
            url: None,
        })
    );
    assert_eq!(parse_output(b"plain text").notice, None);
    assert_eq!(parse_output(br#"{"other":1}"#).notice, None);
}

#[test]
fn hooks_manifest_validation_consent_globs_stdin_timeout_and_log() {
    const V2: &str = "detached = 2\nid = \"p\"\nname = \"P\"\n";
    let valid_toml = format!(
        "{V2}[[hooks]]\nid = \"red-ci\"\non = [\"pipeline.failed\", \"mr.merged\"]\nbranches = [\"main\", \"release/*\"]\nrun = [\"pg-dev\", \"hook\", \"{{plugin_dir}}/events.jsonl\"]\n"
    );
    let m = parse(&valid_toml, &[]).unwrap();
    assert_eq!(m.detached, 2);
    assert_eq!(m.hooks.len(), 1);
    let h = &m.hooks[0];
    assert!(h.matches("pipeline.failed", Some("main")));
    assert!(h.matches("pipeline.failed", Some("release/1.0")));
    assert!(!h.matches("pipeline.failed", Some("feat/x")));
    assert!(!h.matches("pipeline.failed", None));
    assert!(!h.matches("mr.opened", Some("main")));
    assert!(m.commands().count() == 1);

    let refused = [
        (
            format!("{HEAD}[[hooks]]\nid = \"h\"\non = [\"mr.opened\"]\nrun = [\"pg-dev\"]\n"),
            "Hooks need detached = 2",
        ),
        (
            format!("{V2}[[hooks]]\nid = \"h\"\non = []\nrun = [\"pg-dev\"]\n"),
            "needs at least one event",
        ),
        (
            format!("{V2}[[hooks]]\nid = \"h\"\non = [\"bogus.event\"]\nrun = [\"pg-dev\"]\n"),
            "unknown event bogus.event",
        ),
        (
            format!(
                "{V2}[[hooks]]\nid = \"h\"\non = [\"mr.opened\"]\nrun = [\"pg-dev\"]\n[[hooks]]\nid = \"h\"\non = [\"mr.merged\"]\nrun = [\"pg-dev\"]\n"
            ),
            "Two hooks are h",
        ),
        (
            format!("{V2}[[hooks]]\nid = \"h\"\non = [\"mr.opened\"]\nrun = []\n"),
            "A command is empty",
        ),
    ];
    for (toml, why) in refused {
        let got = err(parse(&toml, &[]));
        assert!(got.contains(why), "{toml}\n{got}");
    }

    let sb = Sandbox::new();
    let bin = sb.path("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::copy(
        crate::testutil::fake_hook(),
        bin.join(format!("fake-hook{EXE_SUFFIX}")),
    )
    .unwrap();
    sb.state.env.write().unwrap().path = bin.display().to_string();
    let src = sb.path("src/hooker");
    let events = sb.path("events.jsonl");
    put(&src.join("reply.json"), r#"{"notice":{"title":"ok"}}"#);
    put(
        &src.join("plugin.toml"),
        &format!(
            r#"detached = 2
id = "hooker"
name = "Hooker"
[[hooks]]
id = "ci"
on = ["pipeline.failed"]
run = ["fake-hook", "record", {:?}, "{{plugin_dir}}/reply.json"]
[[hooks]]
id = "slow"
on = ["mr.opened"]
run = ["fake-hook", "sleep"]
"#,
            events.display().to_string()
        ),
    );
    let installed = install(&sb.state, &src, &Scope::Global).unwrap();
    set_on(&sb.state, &installed, true).unwrap();
    let pending = find(&sb, None, &Scope::Global, "hooker");
    assert_eq!(pending.state, State::Consent);
    assert!(
        execute_hook(
            &sb.state,
            &pending,
            "ci",
            sb.dir.path(),
            b"{}".to_vec(),
            Duration::from_secs(5),
            &Cancel::default(),
        )
        .is_err()
    );
    accept(&sb.state, &pending).unwrap();
    let on = find(&sb, None, &Scope::Global, "hooker");
    assert_eq!(on.state, State::On);

    let out = execute_hook(
        &sb.state,
        &on,
        "ci",
        sb.dir.path(),
        b"{\"event\":\"pipeline.failed\"}".to_vec(),
        Duration::from_secs(5),
        &Cancel::default(),
    )
    .unwrap();
    assert_eq!(out.code, Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"{"notice":{"title":"ok"}}"#
    );
    let recorded = fs::read_to_string(&events).unwrap();
    assert_eq!(recorded.trim(), r#"{"event":"pipeline.failed"}"#);

    let timed = execute_hook(
        &sb.state,
        &on,
        "slow",
        sb.dir.path(),
        b"{}".to_vec(),
        Duration::from_millis(150),
        &Cancel::default(),
    );
    assert!(err(timed).contains("timed out"));

    append_log(&sb.state, &Scope::Global, "hooker", "line 1").unwrap();
    append_log(&sb.state, &Scope::Global, "hooker", "line 2").unwrap();
    assert_eq!(
        read_log(&sb.state, &Scope::Global, "hooker").unwrap(),
        vec!["line 1", "line 2"]
    );

    let said = crate::testutil::logged();
    for duration_ms in [41, 42] {
        let run = HookRun {
            event: "pipeline.failed",
            hook: "slow",
            exit: Some(2),
            duration_ms,
            detail: Some("no such\nwebhook"),
        };
        log_hook_run(&sb.state, &Scope::Global, "hooker", run).unwrap();
    }
    let own = read_log(&sb.state, &Scope::Global, "hooker").unwrap();
    assert!(
        own.len() == 4 && own[3].ends_with("  42ms  no such webhook"),
        "{own:?}"
    );
    let told = "plugin  hooker: pipeline.failed slow exit 2: no such | webhook\n";
    assert_eq!(said().matches(told).count(), 1, "{}", said());

    let example = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/plugins/slack-ci")
        .canonicalize()
        .unwrap();
    let (files, links) = store::read(&example, false).unwrap();
    let m = manifest(&files, &links).unwrap();
    assert_eq!(m.detached, 2);
    assert_eq!(m.id, "slack-ci");
    assert_eq!(m.hooks.len(), 1);
    assert_eq!(m.hooks[0].id, "red-ci");
    assert!(m.hooks[0].matches("pipeline.failed", Some("release/0.9")));
    assert!(!m.hooks[0].matches("pipeline.failed", Some("feat/x")));
}

#[test]
fn dev_plugin_links_in_memory_without_persisting_and_logs_command_runs() {
    let sb = sandbox();
    // Folder name intentionally differs from manifest id.
    let dir = sb.path("workspace/custom-folder-name");
    put(
        &dir.join("plugin.toml"),
        r#"detached = 2
id = "dev-pg"
name = "Dev V1"

[[secrets]]
name = "API_KEY"
title = "Key"

[[tabs]]
id = "rows"
title = "Rows"
source = ["pg-dev", "args", "hello"]
"#,
    );
    crate::secrets::save_plugin(
        &sb.state,
        &Scope::Global,
        "dev-pg",
        &[("API_KEY".into(), Some("top-secret-token".into()))],
    )
    .unwrap();

    let p = add_dev(&sb.state, &dir, &Scope::Global).unwrap();
    assert!(p.dev);
    assert_eq!(p.state, State::On);
    assert!(!sb.path("config/plugins/dev-pg").exists());
    assert_eq!(block(&sb), Value::Null);

    let out = execute(
        &sb.state,
        &p,
        Cmd::Source("rows"),
        sb.dir.path(),
        None,
        &Cancel::default(),
    )
    .unwrap();
    assert_eq!(out.code, Some(0));
    let logged = log::read(&sb.state, &Scope::Global, "dev-pg").unwrap();
    assert!(logged.contains("run "), "{logged}");
    assert!(logged.contains("exit 0"), "{logged}");
    assert!(logged.contains("ms)"), "{logged}");

    // Editing plugin.toml reloads in place without requiring consent.
    put(
        &dir.join("plugin.toml"),
        r#"detached = 2
id = "dev-pg"
name = "Dev V2"

[[tabs]]
id = "rows"
title = "Rows"
source = ["pg-dev", "args", "updated"]
"#,
    );
    let dirs = dev_dirs(&sb.state);
    assert!(reload_dev(&sb.state, &dirs));
    let reloaded = find(&sb, None, &Scope::Global, "dev-pg");
    assert!(reloaded.dev);
    assert_eq!(reloaded.state, State::On);
    assert_eq!(reloaded.manifest.name, "Dev V2");
    assert!(
        execute(
            &sb.state,
            &reloaded,
            Cmd::Source("rows"),
            sb.dir.path(),
            None,
            &Cancel::default()
        )
        .is_ok()
    );

    // Removing a dev plugin unlinks it without deleting the folder.
    remove(&sb.state, &reloaded).unwrap();
    assert!(list(&sb.state, None).unwrap().is_empty());
    assert!(dir.join("plugin.toml").exists());
}

#[test]
fn binary_manifest_validation_and_mcp_binary_compat() {
    let base = "detached = 2\nid = \"bin-demo\"\nname = \"Bin\"\n";
    let sha = "a".repeat(64);
    let top_bin =
        format!("[binary.linux-x86_64]\nurl = \"https://x/b\"\nsha256 = \"{sha}\"\nsize = 42\n");
    let mcp_bin = format!(
        "[mcp.binary.linux-x86_64]\nurl = \"https://x/b\"\nsha256 = \"{sha}\"\nsize = 42\n"
    );

    assert!(
        err(parse(
            &format!("{base}[mcp]\nrun = [\"{{binary}}\"]\n"),
            &[]
        ))
        .contains("[binary.<target>]")
    );
    assert!(
        err(parse(
            &format!("{base}[tracker]\nrun = [\"{{binary}}\"]\n"),
            &[]
        ))
        .contains("[binary.<target>]")
    );
    assert!(
        err(parse(
            &format!(
                "{base}[tracker]\nrun = [\"{{binary}}\"]\n[binary.linux-x86_64]\nurl = \"https://x/b\"\nsha256 = \"short\"\nsize = 10\n"
            ),
            &[],
        ))
        .contains("64-char hex sha256")
    );
    assert!(
        err(parse(
            &format!(
                "{base}[tracker]\nrun = [\"{{binary}}\"]\n[binary.linux-x86_64]\nurl = \"https://x/b\"\nsha256 = \"{sha}\"\nsize = 0\n"
            ),
            &[],
        ))
        .contains("non-zero size")
    );
    assert!(
        err(parse(
            &format!(
                "{base}[[tabs]]\nid = \"t\"\ntitle = \"T\"\nsource = [\"{{other}}\"]\n{top_bin}"
            ),
            &[],
        ))
        .contains("cannot be a placeholder")
    );

    // Top-level [binary.<target>] works across commands.
    let all = parse(
        &format!(
            "{base}\
             [mcp]\nrun = [\"{{binary}}\", \"--mcp\"]\n\
             [docs]\nrun = [\"{{binary}}\", \"--docs\"]\n\
             [tracker]\nrun = [\"{{binary}}\"]\n\
             [[hooks]]\nid = \"h\"\non = [\"pipeline.failed\"]\nrun = [\"{{binary}}\"]\n\
             [[tabs]]\nid = \"t\"\ntitle = \"T\"\nsource = [\"{{binary}}\"]\n\
             [[actions]]\nid = \"a\"\ntitle = \"A\"\nrun = [\"{{binary}}\"]\n\
             [[schedules]]\nid = \"s\"\nevery_secs = 60\nrun = [\"{{binary}}\"]\n\
             {top_bin}"
        ),
        &[],
    )
    .unwrap();
    assert_eq!(all.binaries().len(), 1);

    // Legacy [mcp.binary.<target>] is still accepted.
    let legacy = parse(
        &format!("{base}[mcp]\nrun = [\"{{binary}}\", \"--flag\"]\n{mcp_bin}"),
        &[],
    )
    .unwrap();
    assert_eq!(legacy.binaries().len(), 1);

    // Setting both [binary.<target>] and [mcp.binary.<target>] is rejected.
    let both = err(parse(
        &format!("{base}[mcp]\nrun = [\"{{binary}}\"]\n{mcp_bin}{top_bin}"),
        &[],
    ));
    assert!(both.contains("not both"), "{both}");
}

#[test]
fn top_level_binary_runs_tracker_and_hook_commands_and_survives_prune() {
    let sb = sandbox();
    let f = catalog::testutil::Fixture::new();
    let platform = crate::update::platform();

    let tracker_bytes = fs::read(crate::testutil::fake_tracker()).unwrap();
    let tracker_bin = f.serve_binary("/bin/tracker", &tracker_bytes);
    let tracker_dir = folder(
        &sb,
        "bin-tracker",
        &format!(
            "[tracker]\nrun = [\"{{binary}}\"]\n\n\
             [binary.{platform}]\nurl = {:?}\nsha256 = {:?}\nsize = {}\n",
            tracker_bin.url, tracker_bin.sha256, tracker_bin.size
        ),
    );
    let tracker_plugin = ready(&sb, &tracker_dir);
    let verified = sb
        .state
        .plugin_rpc
        .call(
            &sb.state,
            &tracker_plugin,
            Cmd::Tracker,
            "tracker/verify",
            json!({}),
        )
        .unwrap();
    assert_eq!(verified["ok"], json!(true));

    let hook_bytes = fs::read(crate::testutil::fake_hook()).unwrap();
    let hook_bin = f.serve_binary("/bin/hook", &hook_bytes);
    let out_file = sb.path("hook-event.json");
    let hook_dir = sb.path("src").join("bin-hook");
    put(
        &hook_dir.join("plugin.toml"),
        &format!(
            "detached = 2\nid = \"bin-hook\"\nname = \"Bin Hook\"\n\
             [[hooks]]\nid = \"red-ci\"\non = [\"pipeline.failed\"]\n\
             run = [\"{{binary}}\", \"record\", {:?}]\n\n\
             [binary.{platform}]\nurl = {:?}\nsha256 = {:?}\nsize = {}\n",
            out_file.display().to_string(),
            hook_bin.url,
            hook_bin.sha256,
            hook_bin.size
        ),
    );
    assert!(check::check(&hook_dir).is_empty());
    let hook_plugin = ready(&sb, &hook_dir);
    let out = execute_hook(
        &sb.state,
        &hook_plugin,
        "red-ci",
        sb.dir.path(),
        br#"{"event":"pipeline.failed"}"#.to_vec(),
        Duration::from_secs(10),
        &Cancel::default(),
    )
    .unwrap();
    assert_eq!(out.code, Some(0));
    assert!(out_file.is_file());

    // prune_binaries retains binaries referenced by top-level [binary.<target>].
    catalog::prune_binaries(&sb.state).unwrap();
    assert!(
        catalog::binary_path(&sb.state.data_dir, &tracker_bin.sha256)
            .unwrap()
            .is_file()
    );
    assert!(
        catalog::binary_path(&sb.state.data_dir, &hook_bin.sha256)
            .unwrap()
            .is_file()
    );
}

#[test]
fn mcp_exposure_defaults_to_direct_and_accepts_search() {
    let default = parse(
        "detached = 2\nid = \"p\"\nname = \"P\"\n[mcp]\nrun = [\"fake-mcp\"]\n",
        &[],
    )
    .unwrap();
    assert_eq!(default.mcp.unwrap().exposure, Exposure::Direct);
    let search = parse(
        "detached = 2\nid = \"p\"\nname = \"P\"\n[mcp]\nrun = [\"fake-mcp\"]\nexposure = \"search\"\n",
        &[],
    )
    .unwrap();
    assert_eq!(search.mcp.unwrap().exposure, Exposure::Search);
    let bad = err(parse(
        "detached = 2\nid = \"p\"\nname = \"P\"\n[mcp]\nrun = [\"fake-mcp\"]\nexposure = \"lazy\"\n",
        &[],
    ));
    assert!(bad.contains("direct") && bad.contains("search"), "{bad}");
}

#[test]
fn declarative_settings_validate_persist_and_reach_command_env() {
    let head2 = "detached = 2\nid = \"cfg\"\nname = \"Cfg\"\n";
    for (bad, why) in [
        (
            format!("{head2}[[settings]]\nkey = \"Bad-Key\"\ntitle = \"T\"\nkind = \"string\"\n"),
            "not a setting key",
        ),
        (
            format!(
                "{head2}[[settings]]\nkey = \"k\"\ntitle = \"A\"\nkind = \"string\"\n\
                 [[settings]]\nkey = \"k\"\ntitle = \"B\"\nkind = \"bool\"\n"
            ),
            "Two settings are k",
        ),
        (
            format!("{head2}[[settings]]\nkey = \"k\"\ntitle = \" \"\nkind = \"string\"\n"),
            "needs a title",
        ),
        (
            format!(
                "{head2}[[settings]]\nkey = \"k\"\ntitle = \"T\"\nkind = \"string\"\noptions = [\"a\"]\n"
            ),
            "cannot have options",
        ),
        (
            format!(
                "{head2}[[settings]]\nkey = \"k\"\ntitle = \"T\"\nkind = \"string\"\ndefault = true\n"
            ),
            "must be a string",
        ),
        (
            format!(
                "{head2}[[settings]]\nkey = \"k\"\ntitle = \"T\"\nkind = \"bool\"\ndefault = \"yes\"\n"
            ),
            "must be a boolean",
        ),
        (
            format!("{head2}[[settings]]\nkey = \"k\"\ntitle = \"T\"\nkind = \"enum\"\n"),
            "needs options",
        ),
        (
            format!(
                "{head2}[[settings]]\nkey = \"k\"\ntitle = \"T\"\nkind = \"enum\"\noptions = [\"a\", \"a\"]\n"
            ),
            "repeats option a",
        ),
        (
            format!(
                "{head2}[[settings]]\nkey = \"k\"\ntitle = \"T\"\nkind = \"enum\"\noptions = [\"a\"]\ndefault = \"b\"\n"
            ),
            "one of its options",
        ),
    ] {
        let got = err(parse(&bad, &[]));
        assert!(got.contains(why), "{bad}\n{got}");
    }

    let sb = sandbox();
    let src = sb.path("src/cfg");
    put(
        &src.join("plugin.toml"),
        r#"detached = 2
id = "cfg"
name = "Cfg"

[[settings]]
key = "default_query"
title = "Default filter"
kind = "string"
default = "assignee:me"

[[settings]]
key = "strict"
title = "Strict mode"
kind = "bool"
default = false

[[settings]]
key = "format"
title = "Format"
kind = "enum"
options = ["compact", "json"]
default = "compact"

[[tabs]]
id = "env"
title = "Env"
source = ["pg-dev", "env", "--values"]
"#,
    );
    let p = ready(&sb, &src);
    let read_env = |p: &Plugin| -> BTreeMap<String, String> {
        let out = go(&sb, p, Cmd::Source("env")).unwrap().success().unwrap();
        serde_json::from_slice(&out).unwrap()
    };
    let envs = read_env(&p);
    assert_eq!(
        envs.get("PLUGIN_OPT_DEFAULT_QUERY").map(String::as_str),
        Some("assignee:me")
    );
    assert_eq!(
        envs.get("PLUGIN_OPT_STRICT").map(String::as_str),
        Some("false")
    );
    assert_eq!(
        envs.get("PLUGIN_OPT_FORMAT").map(String::as_str),
        Some("compact")
    );

    assert!(set_setting(&sb.state, &p, "missing", SettingValue::Bool(true)).is_err());
    assert!(set_setting(&sb.state, &p, "strict", SettingValue::String("true".into())).is_err());
    assert!(set_setting(&sb.state, &p, "format", SettingValue::String("xml".into())).is_err());

    set_setting(
        &sb.state,
        &p,
        "default_query",
        SettingValue::String("state:open".into()),
    )
    .unwrap();
    set_setting(&sb.state, &p, "strict", SettingValue::Bool(true)).unwrap();
    set_setting(&sb.state, &p, "format", SettingValue::String("json".into())).unwrap();

    assert_eq!(
        block(&sb)["global"]["cfg"]["settings"],
        json!({
            "default_query": "state:open",
            "format": "json",
            "strict": true
        })
    );
    let reloaded = find(&sb, None, &Scope::Global, "cfg");
    let envs = read_env(&reloaded);
    assert_eq!(
        envs.get("PLUGIN_OPT_DEFAULT_QUERY").map(String::as_str),
        Some("state:open")
    );
    assert_eq!(
        envs.get("PLUGIN_OPT_STRICT").map(String::as_str),
        Some("true")
    );
    assert_eq!(
        envs.get("PLUGIN_OPT_FORMAT").map(String::as_str),
        Some("json")
    );

    // Stale or invalid persisted setting falls back to default.
    let mut raw = block(&sb);
    raw["global"]["cfg"]["settings"]["format"] = json!("removed-option");
    sb.state.set_block(BLOCK, &raw).unwrap();
    let fallback = find(&sb, None, &Scope::Global, "cfg");
    assert_eq!(
        read_env(&fallback)
            .get("PLUGIN_OPT_FORMAT")
            .map(String::as_str),
        Some("compact")
    );

    // Unknown JSON value types from newer builds survive saves untouched and don't break loading.
    let mut raw = block(&sb);
    raw["global"]["cfg"]["settings"]["future_count"] = json!(42);
    raw["global"]["cfg"]["settings"]["future_list"] = json!(["a", "b"]);
    sb.state.set_block(BLOCK, &raw).unwrap();
    let with_unknown = find(&sb, None, &Scope::Global, "cfg");
    assert_eq!(with_unknown.state, State::On);
    set_setting(
        &sb.state,
        &with_unknown,
        "strict",
        SettingValue::Bool(false),
    )
    .unwrap();
    let after = block(&sb);
    assert_eq!(after["global"]["cfg"]["settings"]["strict"], json!(false));
    assert_eq!(
        after["global"]["cfg"]["settings"]["future_count"],
        json!(42)
    );
    assert_eq!(
        after["global"]["cfg"]["settings"]["future_list"],
        json!(["a", "b"])
    );
}

#[test]
fn a_stray_folder_without_plugin_toml_is_skipped_and_logged_once() {
    let sb = sandbox();
    let plugins_root = sb.path("config/plugins");
    fs::create_dir_all(plugins_root.join("claude")).unwrap();
    fs::write(
        plugins_root.join("claude/blob"),
        vec![0u8; MAX as usize + 1],
    )
    .unwrap();
    put(&plugins_root.join("broken/plugin.toml"), "not valid toml =");

    let first = list(&sb.state, None).unwrap();
    let second = list(&sb.state, None).unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(second.len(), 1);
    assert_eq!(first[0].manifest.id, "broken");
    assert!(matches!(first[0].state, State::Broken(_)));

    let logged = fs::read_to_string(log::scan_path(&sb.state)).unwrap();
    let lines: Vec<_> = logged.lines().collect();
    assert_eq!(lines.len(), 1, "{logged}");
    assert!(
        lines[0].contains("claude") && lines[0].contains("no plugin.toml"),
        "{logged}"
    );
}

#[test]
fn gitignored_files_over_8_mb_do_not_block_install_update_or_dev_link() {
    let sb = sandbox();
    let src = folder(&sb, "slim", "");
    put(&src.join(".gitignore"), "node_modules/\n");
    fs::create_dir_all(src.join("node_modules/pkg")).unwrap();
    fs::write(
        src.join("node_modules/pkg/bundle.js"),
        vec![b'x'; MAX as usize + 1024],
    )
    .unwrap();

    let p = install(&sb.state, &src, &Scope::Global).unwrap();
    assert!(!p.dir.join("node_modules").exists());
    update(&sb.state, &p, &src).unwrap();
    assert!(!p.dir.join("node_modules").exists());

    let dev = folder(&sb, "slim-dev", "");
    put(&dev.join(".gitignore"), "node_modules/\n");
    put(&dev.join("sub/.gitignore"), "build/\n");
    fs::create_dir_all(dev.join("node_modules")).unwrap();
    fs::write(
        dev.join("node_modules/big.bin"),
        vec![0u8; MAX as usize + 1],
    )
    .unwrap();
    fs::create_dir_all(dev.join("sub/build")).unwrap();
    fs::write(dev.join("sub/build/out.bin"), vec![0u8; MAX as usize + 1]).unwrap();
    let linked = add_dev(&sb.state, &dev, &Scope::Global).unwrap();
    assert_eq!(linked.state, State::On);
    assert_eq!(find(&sb, None, &Scope::Global, "slim-dev").state, State::On);
}

#[test]
fn an_installed_plugin_hashes_its_ignored_files_too() {
    let sb = sandbox();
    let tab = "[[tabs]]\nid = \"t\"\ntitle = \"T\"\nsource = [\"pg-dev\", \"env\"]\n";
    let src = folder(&sb, "kept", tab);
    put(&src.join(".gitignore"), "dist/\n");
    let p = ready(&sb, &src);
    assert_eq!(p.state, State::On);
    put(&p.dir.join("dist/run.js"), "changed");
    assert_eq!(
        find(&sb, None, &Scope::Global, "kept").state,
        State::Consent
    );
}

#[test]
fn over_cap_error_names_the_three_biggest_subfolders() {
    let sb = sandbox();
    let heavy = folder(&sb, "heavy", "");
    // Any order of the walk sees assets, vendor and dist before the total passes 8 MB.
    for (rel, len) in [
        ("assets/a.bin", 4 << 20),
        ("vendor/v.bin", 3 << 20),
        ("dist/d.bin", 1 << 20),
        ("tiny/t.bin", 128 << 10),
    ] {
        let p = heavy.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, vec![0u8; len]).unwrap();
    }
    let msg = err(install(&sb.state, &heavy, &Scope::Global));
    assert!(msg.contains("more than 8 MB"), "{msg}");
    assert!(msg.contains("assets: 4.0 MB"), "{msg}");
    assert!(msg.contains("vendor: 3.0 MB"), "{msg}");
    assert!(msg.contains("dist: 1.0 MB"), "{msg}");
    assert!(!msg.contains("tiny"), "{msg}");
}

#[test]
fn the_size_cap_stops_the_walk() {
    let sb = sandbox();
    let heavy = folder(&sb, "huge", "");
    for dir in ["a", "b"] {
        fs::create_dir_all(heavy.join(dir)).unwrap();
        fs::write(heavy.join(dir).join("big.bin"), vec![0u8; MAX as usize + 1]).unwrap();
    }
    let msg = err(install(&sb.state, &heavy, &Scope::Global));
    assert!(msg.contains("more than 8 MB"), "{msg}");
    assert!(
        msg.contains("a: 8.0 MB") != msg.contains("b: 8.0 MB"),
        "{msg}"
    );
}

#[test]
fn execute_kills_command_past_timeout() {
    let sb = sandbox();
    let src = folder(
        &sb,
        "hang",
        "[[tabs]]\nid = \"slow\"\ntitle = \"Slow\"\nsource = [\"pg-dev\", \"sleep\"]\n",
    );
    let p = ready(&sb, &src);
    let pid_file = sb.path("bin/sleep.pid");
    let _ = fs::remove_file(&pid_file);
    let err = execute_timed(
        &sb.state,
        &p,
        Cmd::Source("slow"),
        sb.dir.path(),
        None,
        crate::testutil::scaled(Duration::from_secs(2)),
        &Cancel::default(),
    )
    .unwrap_err();
    assert!(err.to_string().contains("timed out"), "{err}");
    let pid: u32 = fs::read_to_string(&pid_file)
        .expect("sleep.pid written before timeout")
        .trim()
        .parse()
        .unwrap();
    crate::testutil::eventually("timed-out plugin command killed", || {
        !crate::testutil::alive(pid)
    });
    assert_eq!(cmd_timeout(Cmd::Source("slow")), CMD_TIMEOUT);
    assert_eq!(cmd_timeout(Cmd::Install), WORKTREE_CMD_TIMEOUT);
    assert_eq!(cmd_timeout(Cmd::Teardown), WORKTREE_CMD_TIMEOUT);
}

#[test]
fn secrets_reach_every_plugin_command_and_enforce_required() {
    let sb = sandbox();
    let src = sb.path("src/all-cmds");
    put(
        &src.join("plugin.toml"),
        "detached = 2\n\
         id = \"all-cmds\"\n\
         name = \"All Cmds\"\n\
         \n\
         [tracker]\n\
         run = [\"pg-dev\", \"env\"]\n\
         \n\
         [[hooks]]\n\
         id = \"on-branch\"\n\
         on = [\"branch.created\"]\n\
         run = [\"pg-dev\", \"env\"]\n\
         \n\
         [[tabs]]\n\
         id = \"items\"\n\
         title = \"Items\"\n\
         source = [\"pg-dev\", \"env\"]\n\
         \n\
         [[tabs.actions]]\n\
         id = \"act\"\n\
         title = \"Act\"\n\
         run = [\"pg-dev\", \"env\"]\n\
         \n\
         [[tabs]]\n\
         id = \"term\"\n\
         title = \"Term\"\n\
         tui = [\"pg-dev\", \"tui\"]\n\
         \n\
         [[actions]]\n\
         id = \"gact\"\n\
         title = \"Global\"\n\
         run = [\"pg-dev\", \"env\"]\n\
         \n\
         [[schedules]]\n\
         id = \"tick\"\n\
         every_secs = 60\n\
         run = [\"pg-dev\", \"env\"]\n\
         \n\
         [worktree]\n\
         install = [\"pg-dev\", \"env\"]\n\
         teardown = [\"pg-dev\", \"env\"]\n\
         \n\
         [[secrets]]\n\
         name = \"API_TOKEN\"\n\
         title = \"Token\"\n\
         required = true\n\
         \n\
         [[secrets]]\n\
         name = \"API_URL\"\n\
         title = \"URL\"\n\
         default = \"https://default.example\"\n",
    );
    let p = ready(&sb, &src);
    let ctx = ActionContext::default();
    let cmds = [
        Cmd::Tracker,
        Cmd::Hook("on-branch"),
        Cmd::Source("items"),
        Cmd::Tui("term"),
        Cmd::Action("items", "act", None),
        Cmd::GlobalAction("gact", &ctx),
        Cmd::Schedule("tick"),
        Cmd::Install,
        Cmd::Teardown,
    ];
    for cmd in cmds {
        let msg = err(spec(&sb.state, &p, cmd, sb.dir.path()));
        assert!(msg.contains("requires secret API_TOKEN"), "{cmd:?}: {msg}");
    }
    crate::secrets::save_plugin(
        &sb.state,
        &p.scope,
        &p.manifest.id,
        &[("API_TOKEN".into(), Some("secret-value-42".into()))],
    )
    .unwrap();
    for cmd in cmds {
        let s = spec(&sb.state, &p, cmd, sb.dir.path()).unwrap();
        let get = |key: &str| {
            s.env
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.to_string_lossy().into_owned())
        };
        assert_eq!(
            get("API_TOKEN").as_deref(),
            Some("secret-value-42"),
            "{cmd:?}"
        );
        assert_eq!(
            get("API_URL").as_deref(),
            Some("https://default.example"),
            "{cmd:?}"
        );
    }
}

#[test]
fn what_a_failed_command_says_has_no_secret_in_it() {
    let sb = sandbox();
    let src = sb.path("src/leaks");
    put(
        &src.join("plugin.toml"),
        r#"detached = 2
id = "leaks"
name = "Leaks"

[[hooks]]
id = "on-branch"
on = ["branch.created"]
run = ["pg-dev", "secret-value-42"]

[[tabs]]
id = "items"
title = "Items"
source = ["pg-dev", "secret-value-42"]

[[tabs]]
id = "fine"
title = "Fine"
source = ["pg-dev", "args", "secret-value-42"]

[[secrets]]
name = "API_TOKEN"
title = "Token"
"#,
    );
    let p = ready(&sb, &src);
    crate::secrets::save_plugin(
        &sb.state,
        &p.scope,
        &p.manifest.id,
        &[("API_TOKEN".into(), Some("secret-value-42".into()))],
    )
    .unwrap();
    let cancel = Cancel::default();
    let run = |cmd| execute(&sb.state, &p, cmd, sb.dir.path(), None, &cancel).unwrap();
    let time = Duration::from_secs(60);
    let hook = execute_hook(
        &sb.state,
        &p,
        "on-branch",
        sb.dir.path(),
        vec![],
        time,
        &cancel,
    );
    for out in [run(Cmd::Source("items")), hook.unwrap()] {
        let why = err(out.success());
        assert!(
            why.contains("[redacted]") && !why.contains("secret-value"),
            "{why}"
        );
    }
    let data = run(Cmd::Source("fine")).success().unwrap();
    assert!(String::from_utf8_lossy(&data).contains("secret-value-42"));
}

#[test]
fn parse_output_reads_notice_and_inbox() {
    let both = br#"{"notice":{"level":"info","title":"Done"},"inbox":{"session":"current","text":"Check logs"}}"#;
    assert_eq!(
        parse_output(both),
        PluginOutput {
            notice: Some(PluginNotice {
                level: NoticeLevel::Info,
                title: "Done".into(),
                body: None,
                url: None,
            }),
            inbox: Some(PluginInbox {
                session: "current".into(),
                text: "Check logs".into(),
            }),
        }
    );
    let inbox_only = br#"{"inbox":{"session":"sess-9","text":"Ping"}}"#;
    assert_eq!(
        parse_output(inbox_only),
        PluginOutput {
            notice: None,
            inbox: Some(PluginInbox {
                session: "sess-9".into(),
                text: "Ping".into(),
            }),
        }
    );
    assert_eq!(
        parse_output(br#"{"inbox":{"session":"sess-9","text":"   "}}"#),
        PluginOutput::default()
    );
    let untitled = br#"{"notice":{"title":"   "}}"#;
    for nothing in [&untitled[..], b"plain text", b""] {
        assert_eq!(parse_output(nothing), PluginOutput::default());
    }
}

#[test]
fn plugin_lists_skill_and_playbook_files_for_consent() {
    let sb = sandbox();
    let src = sb.path("src/with-docs");
    put(
        &src.join("plugin.toml"),
        "detached = 2\nid = \"with-docs\"\nname = \"With Docs\"\n\
         [[secrets]]\nname = \"API_KEY\"\nrequired = true\n\
         [[secrets]]\nname = \"BASE_URL\"\ndefault = \"https://api.example\"\n",
    );
    put(
        &src.join("skills/triage/SKILL.md"),
        "---\nname: triage\ndescription: \"Triage\"\n---\n",
    );
    put(&src.join("skills/triage/run.py"), "print('hi')\n");
    put(&src.join("playbooks/incident.md"), "# Incident\n");

    let p = install(&sb.state, &src, &Scope::Global).unwrap();
    assert_eq!(
        p.skills,
        vec![
            "skills/triage/SKILL.md".to_string(),
            "skills/triage/run.py".to_string(),
        ]
    );
    assert_eq!(p.playbooks, vec!["playbooks/incident.md".to_string()]);
    assert_eq!(p.manifest.secrets[0].summary(), "API_KEY (required)");
    assert_eq!(
        p.manifest.secrets[1].summary(),
        "BASE_URL (default: https://api.example)"
    );
}

#[test]
fn files_manifest_validation_consent_and_version_gate() {
    const V2: &str = "detached = 2\nid = \"p\"\nname = \"P\"\n";
    const V3: &str = "detached = 3\nid = \"p\"\nname = \"P\"\n";
    let sha = "a".repeat(64);

    // detached = 2 with [[files]] is refused with clear words.
    let v2_err = err(parse(
        &format!("{V2}[[files]]\nextensions = [\"http\"]\nrun = [\"pg-dev\"]\n"),
        &[],
    ));
    assert!(
        v2_err.contains("[[files]] requires detached = 3"),
        "{v2_err}"
    );

    // An app that does not know the section still reads this one's list of plugins.
    let plain = serde_json::to_value(parse(V2, &[]).unwrap()).unwrap();
    assert!(plain.get("files").is_none());

    // Valid v3 with {binary}, extensions, names, private, and shared [mcp].
    let m = parse(
        &format!(
            "{V3}[mcp]\nrun = [\"{{binary}}\"]\n\
             [[files]]\nextensions = [\"http\", \"rest\"]\nprivate = \"Requests\"\n\
             [[files]]\nnames = [\"Makefile\"]\nrun = [\"{{binary}}\", \"--make\"]\n\
             [binary.linux-x86_64]\nurl = \"https://x/b\"\nsha256 = \"{sha}\"\nsize = 10\n"
        ),
        &[],
    )
    .unwrap();
    assert_eq!(m.files.len(), 2);
    assert!(m.files_shares_mcp(&m.files[0]));
    assert!(!m.files_shares_mcp(&m.files[1]));
    assert!(needs_consent(&m, &Files::new(), &Links::new()));

    let too_many_exts: String = (0..33)
        .map(|i| format!("\"e{i}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let refused = [
        (
            format!("{V3}[[files]]\nrun = [\"pg-dev\"]\n"),
            "at least one extension or name",
        ),
        (
            format!("{V3}[[files]]\nextensions = [\"HTTP\"]\nrun = [\"pg-dev\"]\n"),
            "is not a file extension",
        ),
        (
            format!("{V3}[[files]]\nextensions = [\"a-b\"]\nrun = [\"pg-dev\"]\n"),
            "is not a file extension",
        ),
        (
            format!("{V3}[[files]]\nextensions = [\"abcdefghijklm\"]\nrun = [\"pg-dev\"]\n"),
            "is not a file extension",
        ),
        (
            format!("{V3}[[files]]\nextensions = [{too_many_exts}]\nrun = [\"pg-dev\"]\n"),
            "at most 32 extensions",
        ),
        (
            format!("{V3}[[files]]\nnames = [\"dir/file\"]\nrun = [\"pg-dev\"]\n"),
            "no slashes",
        ),
        (
            format!("{V3}[[files]]\nnames = [\"a\\\\b\"]\nrun = [\"pg-dev\"]\n"),
            "no slashes",
        ),
        (
            format!(
                "{V3}[[files]]\nextensions = [\"demo\"]\nprivate = \"a/b\"\nrun = [\"pg-dev\"]\n"
            ),
            "private name",
        ),
        (
            format!("{V3}[[files]]\nextensions = [\"demo\"]\n"),
            "needs run or an [mcp] server",
        ),
        (
            format!("{V3}[[files]]\nextensions = [\"demo\"]\nrun = [\"uvx\", \"unpinned\"]\n"),
            "Pin the uvx package version",
        ),
    ];
    for (toml, why) in refused {
        let got = err(parse(&toml, &[]));
        assert!(got.contains(why), "{toml}\n{got}");
    }
}

#[test]
fn a_new_tracker_pins_its_version_and_an_installed_one_works_on() {
    let sb = sandbox();
    let uvx = sb.path("bin").join(format!("uvx{EXE_SUFFIX}"));
    fs::copy(crate::testutil::fake_pg(), uvx).unwrap();
    let tracker = |runner: &str, package: &str| {
        folder(
            &sb,
            "demo",
            &format!("[tracker]\nrun = [\"{runner}\", \"{package}\"]\n"),
        )
    };
    for runner in ["uvx", "npx"] {
        let why = format!("Pin the {runner} package version");
        let src = tracker(runner, "my-tracker");
        let problems = check::check(&src);
        assert_eq!(problems[0].key, "tracker.run");
        assert!(problems[0].message.contains(&why), "{problems:?}");
        let got = err(install(&sb.state, &src, &Scope::Global));
        assert!(got.contains(&why), "{got}");
    }
    assert!(check::check(&tracker("npx", "my-tracker@1.0.0")).is_empty());

    let installed = ready(&sb, &tracker("uvx", "my-tracker==1.0.0"));
    let got = err(update(&sb.state, &installed, &tracker("uvx", "my-tracker")));
    assert!(got.contains("Pin the uvx package version"), "{got}");

    put(
        &sb.path("config/plugins/older/plugin.toml"),
        "detached = 2\nid = \"older\"\nname = \"Older\"\n[tracker]\nrun = [\"uvx\", \"my-tracker\"]\n",
    );
    let older = || find(&sb, None, &Scope::Global, "older");
    set_on(&sb.state, &older(), true).unwrap();
    accept(&sb.state, &older()).unwrap();
    assert_eq!(older().state, State::On);
    assert!(spec(&sb.state, &older(), Cmd::Tracker, sb.dir.path()).is_ok());
}

#[test]
fn a_kept_catalog_is_read_only_with_its_signature() {
    let sb = Sandbox::new();
    let f = catalog::testutil::Fixture::new();
    let toml = "detached = 2\nid = \"demo\"\nname = \"Demo\"\nversion = \"0.1.0\"\n";
    let files: &[(&str, &[u8])] = &[("plugin.toml", toml.as_bytes())];
    f.publish(2, &[f.entry("demo", "Demo", "Demo plugin", "0.1.0", files)]);
    catalog::fetch(&f.url(), &f.key, &sb.state.data_dir).unwrap();
    let kept = || catalog::stored(&sb.state.data_dir);
    assert_eq!(kept().unwrap().serial, 2);

    let json = sb.state.data_dir.join("plugins/catalog.json");
    let sig = sb.state.data_dir.join("plugins/catalog.json.minisig");
    let whole = fs::read(&json).unwrap();
    let changed = String::from_utf8_lossy(&whole).replace("Demo plugin", "Tampered");
    fs::write(&json, changed).unwrap();
    assert!(kept().is_none());

    fs::write(&json, &whole).unwrap();
    fs::write(&sig, catalog::testutil::other_signer()(&whole)).unwrap();
    assert!(kept().is_none());
    fs::remove_file(&sig).unwrap();
    assert!(kept().is_none());
}

#[test]
fn a_tracker_runs_in_the_checkout_by_the_real_path_of_its_folder() {
    let sb = sandbox();
    let body = "[tracker]\nrun = [\"pg-dev\", \"{plugin_dir}/sub//tracker.py\"]\n";
    let p = ready(&sb, &folder(&sb, "trk-dir", body));
    let checkout = sb.path("checkout");
    fs::create_dir_all(&checkout).unwrap();
    let s = spec(&sb.state, &p, Cmd::Tracker, &checkout).unwrap();
    assert_eq!(s.cwd, checkout);
    assert_eq!(s.args, [p.dir.join("sub").join("tracker.py")]);
}

#[test]
fn set_setting_clears_mcp_tool_cache_for_installed_and_dev_plugins() {
    let sb = sandbox();
    fs::copy(
        crate::testutil::fake_mcp(),
        sb.path("bin").join(format!("fake-mcp{EXE_SUFFIX}")),
    )
    .unwrap();
    let manifest_for = |id: &str| {
        format!(
            "detached = 2\nid = {id:?}\nname = {id:?}\n\
             [mcp]\nrun = [\"fake-mcp\"]\n\
             [[settings]]\nkey = \"mode\"\ntitle = \"Mode\"\nkind = \"enum\"\n\
             options = [\"a\", \"b\"]\ndefault = \"a\"\n"
        )
    };
    let cancel = Cancel::default();
    let check_env = |p: &Plugin| -> String {
        let out = mcp::call_tool(
            &sb.state,
            p,
            "read_item",
            json!({"key": "env:PLUGIN_OPT_MODE"}),
            &cancel,
        )
        .unwrap();
        out["content"][0]["text"].as_str().unwrap().to_owned()
    };

    let inst_src = sb.path("src/inst-mcp");
    put(&inst_src.join("plugin.toml"), &manifest_for("inst-mcp"));
    let inst = ready(&sb, &inst_src);

    let dev_src = sb.path("src/dev-mcp");
    put(&dev_src.join("plugin.toml"), &manifest_for("dev-mcp"));
    let dev = add_dev(&sb.state, &dev_src, &Scope::Global).unwrap();

    for p in [inst, dev] {
        let id = p.manifest.id.clone();
        assert!(!mcp::list_tools(&sb.state, &p, &cancel).unwrap().is_empty());
        assert!(mcp::cached_tools(&sb.state, &p).is_some());
        assert_eq!(check_env(&p), "a");

        set_setting(&sb.state, &p, "mode", SettingValue::String("b".into())).unwrap();
        let after = find(&sb, None, &Scope::Global, &id);
        assert!(
            mcp::cached_tools(&sb.state, &after).is_none(),
            "setting change kept stale MCP disk cache for {id}"
        );
        assert!(
            !mcp::list_tools(&sb.state, &after, &cancel)
                .unwrap()
                .is_empty()
        );
        assert_eq!(check_env(&after), "b");
    }
}

#[test]
fn a_broken_catalog_plugin_has_a_reinstall_entry_and_keeps_its_secrets() {
    let sb = Sandbox::new();
    let f = catalog::testutil::Fixture::new();
    let manifest = |version: &str| {
        format!(
            "detached = 2\nid = \"demo\"\nname = \"Demo\"\nversion = \"{version}\"\n\n\
             [[secrets]]\nname = \"API_TOKEN\"\n\n[mcp]\nrun = [\"fake-mcp\"]\n"
        )
    };
    let entry = |version: &str, min_app: Option<&str>| {
        let toml = manifest(version);
        let files = [("plugin.toml", toml.as_bytes())];
        let mut e = f.entry("demo", "Demo", "Demo", version, &files);
        if let Some(min) = min_app {
            e.min_app = min.parse().unwrap();
        }
        e
    };
    let cancel = Cancel::default();
    let v1 = entry("0.1.0", None);
    f.publish(1, std::slice::from_ref(&v1));
    catalog::fetch(&f.url(), &f.key, &sb.state.data_dir).unwrap();
    let installed = catalog::install(
        &sb.state,
        &Scope::Global,
        "demo",
        &catalog::Version::new(0, 1, 0),
        &cancel,
    )
    .unwrap();
    set_on(&sb.state, &installed, true).unwrap();
    accept(&sb.state, &find(&sb, None, &Scope::Global, "demo")).unwrap();
    crate::secrets::save_plugin(
        &sb.state,
        &Scope::Global,
        "demo",
        &[("API_TOKEN".into(), Some("keep-me".into()))],
    )
    .unwrap();

    let v2 = entry("0.2.0", None);
    let v3 = entry("0.3.0", Some("99.0.0"));
    f.publish(2, &[v1, v2, v3]);
    let cat = catalog::fetch(&f.url(), &f.key, &sb.state.data_dir).unwrap();

    fs::write(installed.dir.join("plugin.toml"), "not toml =").unwrap();
    let broken = find(&sb, None, &Scope::Global, "demo");
    assert!(matches!(broken.state, State::Broken(_)));
    assert!(broken.from_catalog);

    let app = crate::adapters::app_version();
    let pick = cat.update_for(&broken, &app).unwrap();
    assert_eq!(pick.version, catalog::Version::new(0, 2, 0));

    let mut non_catalog = broken.clone();
    non_catalog.from_catalog = false;
    assert!(cat.update_for(&non_catalog, &app).is_none());

    catalog::update(&sb.state, &broken, &pick.version, &cancel).unwrap();
    let upgraded = find(&sb, None, &Scope::Global, "demo");
    assert_eq!(upgraded.manifest.version, "0.2.0");
    assert_eq!(upgraded.state, State::Consent);
    accept(&sb.state, &upgraded).unwrap();

    fs::write(upgraded.dir.join("plugin.toml"), "not toml =").unwrap();
    let broken = find(&sb, None, &Scope::Global, "demo");
    let same = cat.update_for(&broken, &app).unwrap();
    assert_eq!(same.version, catalog::Version::new(0, 2, 0));
    catalog::update(&sb.state, &broken, &same.version, &cancel).unwrap();
    let mended = find(&sb, None, &Scope::Global, "demo");
    assert_eq!(mended.state, State::On);
    assert_eq!(mended.manifest.version, "0.2.0");

    let saved = crate::secrets::plugin_values(&sb.state, &Scope::Global, "demo").unwrap();
    let token = saved.get("API_TOKEN").map(String::as_str);
    assert_eq!(token, Some("keep-me"));
}
