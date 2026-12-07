mod common;

use std::fs;

use common::*;
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt;

fn fixture(sb: &Sandbox) {
    repo(sb, "api");
    let bin = sb.path("bin");
    fs::create_dir(&bin).unwrap();
    fs::copy(
        detached_core::testutil::fake_pg(),
        bin.join(format!("pg-dev{}", std::env::consts::EXE_SUFFIX)),
    )
    .unwrap();
    fs::write(
        bin.join("dbs.json"),
        r#"[{"name":"first","owner":"first","size":"1 MB"},{"name":"second","owner":"second"}]"#,
    )
    .unwrap();
    let old = sb.state.env().path.clone();
    let mut env = sb.state.env.write().unwrap();
    env.path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&old)))
        .unwrap()
        .into_string()
        .unwrap();
    env.vars
        .push(("DETACHED_SOCKET".into(), "test-owner-socket".into()));
    drop(env);
    let plugin = sb.path("local-postgres");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"detached = 1
id = "local-postgres"
name = "Local Postgres"

[worktree]
profile = "dev"
install = ["pg-dev", "create-checkout"]
teardown = ["pg-dev", "drop-checkout"]

[[tabs]]
id = "databases"
title = "Databases"
source = ["pg-dev", "list", "--json"]
columns = [["name", "Database"], ["owner", "Owner"]]

[[tabs.actions]]
id = "drop"
title = "Drop"
confirm = "Drop {name}?"
run = ["pg-dev", "drop", "--", "{name}"]

[[tabs]]
id = "console"
title = "Console"
tui = ["pg-dev", "tui"]
"#,
    )
    .unwrap();
}

fn open(cx: &mut TestAppContext) -> TestApp {
    let mut app = open_app_with(cx, fixture);
    app.update(|_, cx| detached_app::settings::open(cx, "plugins"));
    wait_until(&mut app, |cx| cx.find("plugins.add.global").is_some());
    let plugin = app.sb.path("local-postgres");
    app.click("plugins.add.global");
    wait_until(&mut app, |_| cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(move |_| Some(vec![plugin]));
    wait_until(&mut app, |_| cx.has_pending_prompt());
    app.simulate_prompt_answer("Allow");
    wait_until(&mut app, |cx| {
        cx.find("plugins.disable.local-postgres").is_some()
            && cx.find("plugins.review.local-postgres").is_none()
    });
    app.update(|_, cx| detached_app::settings::close(cx));
    app
}

#[gpui_kit::test]
fn a_folder_table_confirms_before_dropping_and_reloads_rows(cx: &mut TestAppContext) {
    let app = &mut open(cx);
    wait_until(app, |cx| {
        cx.find("rail.plugin.local-postgres.databases").is_some()
    });
    app.click("rail.plugin.local-postgres.databases");
    assert!(app.find("doc.plugin.local-postgres.databases").is_some());
    wait_until(app, |cx| cx.find("plugin.row.1").is_some());
    app.click("plugin.row.0");
    app.click("plugin.action.drop");
    wait_until(app, |_| cx.has_pending_prompt());
    app.simulate_prompt_answer("Cancel");
    wait_until(app, |cx| cx.find("plugin.row.1").is_some());
    let dbs = app.sb.path("bin/dbs.json");
    assert!(fs::read_to_string(&dbs).unwrap().contains("first"));

    wait_until(app, |cx| {
        cx.find("plugin.action.drop")
            .is_some_and(|e| e.disabled().is_none())
    });
    app.click("plugin.action.drop");
    wait_until(app, |_| cx.has_pending_prompt());
    app.simulate_prompt_answer("Drop");
    wait_until(app, |cx| {
        cx.find("plugin.row.0")
            .and_then(|row| row.label().map(str::to_owned))
            .as_deref()
            == Some("second · second")
            && cx.find("plugin.row.1").is_none()
    });
    assert!(!fs::read_to_string(dbs).unwrap().contains("first"));
}

#[gpui_kit::test]
fn a_plugin_tui_takes_keys_and_ends_on_disable(cx: &mut TestAppContext) {
    let app = &mut open(cx);
    wait_until(app, |cx| {
        cx.find("rail.plugin.local-postgres.console").is_some()
    });
    app.click("rail.plugin.local-postgres.console");
    wait_until(app, |cx| {
        terminal_has(cx, "Database console ready") && terminal_has(cx, "Owner socket absent")
    });
    app.input("hello");
    app.press("enter");
    wait_until(app, |cx| terminal_has(cx, "received hello"));
    app.update(|_, cx| detached_app::settings::open(cx, "plugins"));
    wait_until(app, |cx| {
        cx.find("plugins.disable.local-postgres").is_some()
    });
    app.click("plugins.disable.local-postgres");
    wait_until(app, |_| cx.has_pending_prompt());
    app.simulate_prompt_answer("Turn off");
    wait_until(app, |cx| cx.find("plugins.enable.local-postgres").is_some());
    app.update(|_, cx| detached_app::settings::close(cx));
    wait_until(app, |cx| {
        cx.find("plugin.manage").is_some() && cx.find("terminal").is_none()
    });
}

fn terminal_has(cx: &mut gpui_kit::VisualTestContext, text: &str) -> bool {
    cx.update(|w, cx| {
        w.render_frame(cx);
        (0usize..)
            .map_while(|i| w.try_find(("terminal.row", i)))
            .any(|e| e.label().unwrap_or_default().trim() == text)
    })
}

#[gpui_kit::test]
fn a_new_worktree_chat_opens_after_its_database_is_provisioned(cx: &mut TestAppContext) {
    use detached_core::plugins::{self, Scope};
    use kernel::doc::Doc;

    let app = &mut open_app_with(cx, |sb| {
        fixture(sb);
        claude(sb, &detached_core::testutil::claude::fake());
        let folder = sb.path("local-postgres");
        let p = plugins::install(&sb.state, &folder, &Scope::Global).unwrap();
        plugins::accept(&sb.state, &p).unwrap();
        plugins::set_on(&sb.state, &p, true).unwrap();
    });
    wait_until(app, |cx| {
        cx.find("rail.plugin.local-postgres.databases").is_some()
    });
    if app.find("pane.new").is_none() {
        app.click("sessions.row.main");
    }
    app.click("pane.new");
    let i = (0..32usize)
        .find(|&i| {
            app.find(("menu.item", i))
                .is_some_and(|e| e.label() == Some("New chat in a worktree…"))
        })
        .expect("worktree chat menu item");
    app.click(("menu.item", i));
    app.update(|w, cx| w.within("sessions.new.name").click("input-state", cx));
    app.input("Database checkout");
    wait_until(app, |cx| {
        cx.find("sessions.create.submit")
            .is_some_and(|e| e.disabled().is_none())
    });
    app.click("sessions.create.submit");
    let ready = |cx: &mut gpui_kit::VisualTestContext| {
        cx.workspace(|w, _| {
            w.session_name() == "Database checkout"
                && matches!(w.shown(), Some(Doc::Chat { repo, .. }) if repo.ends_with("/feature/database-checkout"))
        })
    };
    wait_until(app, ready);
    assert!(
        fs::read_to_string(app.sb.path("bin/dbs.json"))
            .unwrap()
            .contains("database-checkout")
    );
}

#[gpui_kit::test]
fn host_plugins_install_read_act_and_open_a_tui_on_the_host(cx: &mut TestAppContext) {
    use std::sync::Arc;

    use detached_core::{api, plugins};
    use kernel::remote::{LinkState, Remote};

    let host = cx.new_app();
    let sb = Sandbox::new();
    fixture(&sb);
    let cwd = sb.path("repos/api");
    let (workspace, _) = api::add_folder_in(&sb.state, None, cwd.display().to_string()).unwrap();
    let source = sb.path("local-postgres");
    let dbs = sb.path("bin/dbs.json");
    fs::write(&dbs, r#"[{"name":"host-db","owner":"host"}]"#).unwrap();
    let Sandbox { dir: _dir, state } = sb;
    host.update(|cx| {
        kernel::init(Arc::new(state), cx);
        detached_app::register(cx);
    });

    let app = &mut open_app_with(cx, fixture);
    let local_db = app.sb.path("bin/dbs.json");
    let remote =
        host.read(|host| app.update(|_, cx| Remote::loopback("home".into(), workspace, host, cx)));
    wait_until(app, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let scope = app.update(|_, cx| remote.read(cx).scope().id().clone());
    app.workspace(|w, cx| {
        w.switch_scope(&scope, cx);
        w.set_current(Some(cwd.display().to_string()), cx);
    });

    app.update(|_, cx| detached_app::settings::open(cx, "plugins"));
    wait_until(app, |cx| cx.find("plugins.add.global").is_some());
    app.click("plugins.add.global");
    wait_until(app, |cx| cx.find("plugins.hostPath").is_some());
    app.click("plugins.hostPath");
    app.input(source.to_str().unwrap());
    app.click("plugins.useHostPath");
    wait_until(app, |_| cx.has_pending_prompt());
    app.simulate_prompt_answer("Allow");
    wait_until(app, |cx| {
        cx.find("plugins.disable.local-postgres").is_some()
            && cx.find("plugins.review.local-postgres").is_none()
    });
    assert!(app.find("plugins.folder.local-postgres").is_none());
    app.update(|_, cx| detached_app::settings::close(cx));
    assert!(plugins::list(&app.sb.state, None).unwrap().is_empty());
    host.read(|cx| assert_eq!(plugins::list(kernel::core(cx), None).unwrap().len(), 1));

    wait_until(app, |cx| {
        cx.find("rail.plugin.local-postgres.databases").is_some()
    });
    app.click("rail.plugin.local-postgres.databases");
    wait_until(app, |cx| {
        cx.find("plugin.row.0")
            .is_some_and(|row| row.label() == Some("host-db · host"))
    });
    app.click("plugin.row.0");
    app.click("plugin.action.drop");
    wait_until(app, |_| cx.has_pending_prompt());
    app.simulate_prompt_answer("Drop");
    wait_until(app, |_| fs::read_to_string(&dbs).unwrap() == "[]");
    assert!(fs::read_to_string(local_db).unwrap().contains("first"));

    app.click("rail.overview");
    app.click("rail.plugin.local-postgres.console");
    wait_until(app, |cx| terminal_has(cx, "Database console ready"));
    wait_until(app, |cx| {
        terminal_has(cx, "Owner socket absent") && cx.find("terminal.host-status").is_none()
    });
    app.input("host input");
    app.press("enter");
    wait_until(app, |cx| terminal_has(cx, "received host input"));
    app.update(|_, cx| detached_app::settings::open(cx, "plugins"));
    wait_until(app, |cx| {
        cx.find("plugins.disable.local-postgres").is_some()
    });
    app.click("plugins.disable.local-postgres");
    wait_until(app, |_| cx.has_pending_prompt());
    app.simulate_prompt_answer("Turn off");
    wait_until(app, |cx| cx.find("plugins.enable.local-postgres").is_some());
    app.update(|_, cx| detached_app::settings::close(cx));
    wait_until(app, |cx| {
        cx.find("plugin.manage").is_some() && cx.find("terminal").is_none()
    });
}
