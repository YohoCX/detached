use super::*;

#[gpui::test]
fn has_sources_sees_dev_tracker_plugins(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let ws_id = sb.state.save_workspace("Work".into(), None).unwrap();
    let dir = sb.dir.path().join("dev-tracker");
    fs::create_dir_all(&dir).unwrap();
    let bin = format!("fake_tracker{EXE_SUFFIX}");
    fs::copy(detached_core::testutil::fake_tracker(), dir.join(&bin)).unwrap();
    fs::write(
        dir.join("plugin.toml"),
        format!(
            "detached = 2\nid = \"dev-tracker\"\nname = \"Dev Tracker\"\nversion = \"0.1.0\"\n\n[tracker]\nrun = [\"./{bin}\"]\n"
        ),
    )
    .unwrap();

    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, crate::settings::loaded);

    let scope = Scope::local(ws_id);
    assert!(!cx.read(|cx| super::super::has_sources(cx, scope.id())));
    let added = cx.read(|cx| {
        scope.edit_plugin(
            cx,
            crate::plugins::Edit::AddDev(plugins::Scope::Global, dir),
        )
    });
    cx.foreground_executor().block_test(added).unwrap();
    assert!(cx.read(|cx| super::super::has_sources(cx, scope.id())));
}

#[gpui::test]
fn has_sources_ignores_non_tracker_plugins_once_listed(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let ws_id = sb.state.save_workspace("Work".into(), None).unwrap();
    let dir = sb.dir.path().join("plain");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("plugin.toml"),
        "detached = 3\nid = \"plain\"\nname = \"Plain\"\n\n[[files]]\nextensions = [\"demo\"]\nrun = [\"true\"]\n",
    )
    .unwrap();
    let p = plugins::install(&sb.state, &dir, &plugins::Scope::Global).unwrap();
    plugins::accept(&sb.state, &p).unwrap();
    plugins::set_on(&sb.state, &p, true).unwrap();

    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, crate::settings::loaded);

    let scope = Scope::local(ws_id);
    let _list = cx.update(|cx| Interest::new(crate::plugins::list(cx, scope.clone()), cx));
    wait_until(cx, |cx| crate::plugins::loaded(cx, scope.id()).is_some());
    assert!(!cx.read(|cx| super::super::has_sources(cx, scope.id())));
}

#[test]
fn plugin_transition_falls_back_to_name_when_to_status_is_empty() {
    let sb = Sandbox::new();
    let dir = sb.path("plugin-empty-status");
    fs::create_dir_all(&dir).unwrap();
    let script = r#"import json, sys
status = "In Progress"
for line in sys.stdin:
    req = json.loads(line)
    rid, m, p = req.get("id"), req.get("method"), req.get("params", {})
    if m == "tracker/projects":
        out = {"result": {"projects": [{"key": "ENG", "name": "Eng", "issueTypes": ["Task"]}]}}
    elif m == "tracker/issue":
        out = {"result": {"issue": {"key": "ENG-1", "summary": "Fix leak", "status": status, "statusCategory": "inProgress", "issueType": "Task", "project": "ENG", "description": "", "comments": [], "webUrl": "", "updated": 0}, "transitions": [{"id": "st_ship", "name": "Ship", "toStatus": "", "toCategory": "done"}]}}
    elif m == "tracker/transition":
        to = p.get("to", "")
        if to == "Ship":
            status = to
            out = {"result": {"key": "ENG-1", "status": status, "statusCategory": "done"}}
        else:
            out = {"error": {"code": -32000, "message": f"bad target {to!r}"}}
    else:
        out = {"result": {"ok": True, "user": "Alice"}}
    print(json.dumps({"jsonrpc": "2.0", "id": rid, **out}), flush=True)
"#;
    fs::write(dir.join("tracker.py"), script).unwrap();
    fs::write(
        dir.join("plugin.toml"),
        "detached = 2\nid = \"strict\"\nname = \"Strict\"\nversion = \"0.1.0\"\n\n[tracker]\nrun = [\"python3\", \"{plugin_dir}/tracker.py\"]\n",
    )
    .unwrap();
    let installed = plugins::install(&sb.state, &dir, &plugins::Scope::Global).unwrap();
    plugins::set_on(&sb.state, &installed, true).unwrap();
    plugins::accept(&sb.state, &installed).unwrap();

    let prepared = prepare_act(
        &sb.state,
        None,
        &TrackerAct::Transition {
            key: "ENG-1".into(),
            to: "Ship".into(),
        },
    )
    .unwrap();
    let PreparedOp::Transition { to, .. } = &prepared.op else {
        panic!("expected transition op");
    };
    assert_eq!(to, "Ship");
    let (key, status) = apply_act(&sb.state, None, prepared).unwrap();
    assert_eq!((key.as_str(), status.as_str()), ("ENG-1", "Ship"));
}
