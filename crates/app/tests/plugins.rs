use std::fs;

use crate::common::*;
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt;
use serde_json::json;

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
    let first = "staging-eu-migration-rehearsal-with-shared-prefix-keep";
    let second = "staging-eu-migration-rehearsal-with-shared-prefix-drop";
    let rows = json!([
        {"name": first, "owner": "operator"},
        {"name": second, "owner": "operator"}
    ]);
    let dbs = app.sb.path("bin/dbs.json");
    fs::write(&dbs, rows.to_string()).unwrap();
    let actual_rows =
        || serde_json::from_str::<serde_json::Value>(&fs::read_to_string(&dbs).unwrap()).unwrap();
    wait_until(app, |cx| {
        cx.find("rail.plugin.local-postgres.databases").is_some()
    });
    assert!(app.find("rail.plugins").is_some_and(|e| e.visible()));
    assert!(app.find("rail.plugins.manage").is_some_and(|e| e.visible()));
    app.click("rail.plugin.local-postgres.databases");
    let cwd = app.sb.path("repos/api").display().to_string();
    assert!(
        app.find(gpui_kit::SharedString::from(format!(
            "doc.plugin.local-postgres.databases.{cwd}"
        )))
        .is_some()
    );
    let second_label = format!("Database {second} · Owner operator");
    wait_until(app, |app| {
        app.find("plugin.row.1")
            .is_some_and(|row| row.label() == Some(second_label.as_str()))
    });
    assert_eq!(app.find("plugin.row.copy").unwrap().disabled(), Some(true));
    let rows_before = app.find("plugin.rows").unwrap().bounds();
    app.click("plugin.row.1");
    assert_eq!(app.find("plugin.row.1").unwrap().selected(), Some(true));
    assert_eq!(app.find("plugin.row.copy").unwrap().disabled(), None);
    let rows_after = app.find("plugin.rows").unwrap().bounds();
    assert!(
        (rows_before.origin.y - rows_after.origin.y).abs() <= gpui_kit::px(0.5),
        "selecting a row must not jump the table: {rows_before:?} vs {rows_after:?}"
    );
    app.click("plugin.row.copy");
    assert_eq!(
        app.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some(second_label.as_str())
    );
    app.click("plugin.action.drop");
    wait_until(app, |_| cx.has_pending_prompt());
    let (title, detail) = cx.pending_prompt().unwrap();
    assert_eq!(title, "Drop");
    assert!(
        detail.contains(&format!("Selected row: {second_label}")),
        "{detail}"
    );
    assert!(
        detail.contains(second) && !detail.contains(first),
        "{detail}"
    );
    app.simulate_prompt_answer("Cancel");
    wait_until(app, |cx| {
        cx.find("plugin.action.drop")
            .is_some_and(|e| e.disabled().is_none())
    });
    assert_eq!(actual_rows(), rows);
    assert_eq!(app.find("plugin.row.1").unwrap().selected(), Some(true));
    app.click("plugin.action.drop");
    wait_until(app, |_| cx.has_pending_prompt());
    app.simulate_prompt_answer("Drop");
    let first_label = format!("Database {first} · Owner operator");
    wait_until(app, |cx| {
        cx.find("plugin.row.0").is_some_and(|row| {
            row.label() == Some(first_label.as_str()) && row.selected() == Some(false)
        }) && cx.find("plugin.row.1").is_none()
            && cx
                .find("plugin.action.drop")
                .is_some_and(|e| e.disabled() == Some(true))
    });
    assert_eq!(actual_rows(), json!([{"name": first, "owner": "operator"}]));
    app.click("sessions.fold");
    app.click("rail.plugins.manage");
    wait_until(app, |app| {
        app.find("plugins.disable.local-postgres").is_some()
    });
    app.click("plugins.disable.local-postgres");
    wait_until(app, |app| {
        cx.has_pending_prompt() || app.find("plugins.enable.local-postgres").is_some()
    });
    assert!(!cx.has_pending_prompt());
    app.update(|_, cx| detached_app::settings::close(cx));
    wait_until(app, |app| app.find("rail.plugins").is_none());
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
    let (title, detail) = cx.pending_prompt().unwrap();
    assert_eq!(title, "Turn off Local Postgres?");
    assert!(
        detail.contains("Console · session Main checkouts ·")
            && detail.contains(app.sb.path("repos/api").to_str().unwrap()),
        "{detail}"
    );
    app.simulate_prompt_answer("Cancel");
    wait_until(app, |app| {
        app.find("plugins.disable.local-postgres")
            .is_some_and(|button| button.disabled().is_none())
    });
    app.update(|_, cx| detached_app::settings::close(cx));
    app.click("terminal");
    app.input("after cancel");
    app.press("enter");
    wait_until(app, |app| terminal_has(app, "received after cancel"));
    app.update(|_, cx| detached_app::settings::open(cx, "plugins"));
    wait_until(app, |app| {
        app.find("plugins.disable.local-postgres").is_some()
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
                && matches!(w.shown(), Some(Doc::Chat { repo, .. }) if std::path::Path::new(repo).ends_with("feature/database-checkout"))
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
    assert!(app.find("rail.plugins").is_some_and(|e| e.visible()));
    assert!(app.find("rail.plugins.manage").is_some_and(|e| e.visible()));
    app.click("rail.plugin.local-postgres.databases");
    wait_until(app, |cx| {
        cx.find("plugin.row.0")
            .is_some_and(|row| row.label() == Some("Database host-db · Owner host"))
    });
    app.click("plugin.row.0");
    app.click("plugin.action.drop");
    wait_until(app, |_| cx.has_pending_prompt());
    let (_, detail) = cx.pending_prompt().unwrap();
    assert!(
        detail.contains("Selected row: Database host-db · Owner host"),
        "{detail}"
    );
    app.simulate_prompt_answer("Drop");
    wait_until(app, |app| {
        fs::read_to_string(&dbs).is_ok_and(|s| s == "[]") && app.find("plugin.row.0").is_none()
    });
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

#[gpui_kit::test]
fn plugin_actions_wrap_in_subrow_within_page_at_130_percent(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        fixture(sb);
        sb.state.change_text_size(|_| 130).unwrap();
        let plugin = sb.path("local-postgres");
        let manifest = fs::read_to_string(plugin.join("plugin.toml")).unwrap();
        fs::write(
            plugin.join("plugin.toml"),
            manifest.replace(
                "name = \"Local Postgres\"",
                "name = \"Local Postgres With A Very Long Plugin Name For Layout Testing\"",
            ),
        )
        .unwrap();
    });
    app.simulate_resize(gpui_kit::size(gpui_kit::px(900.), gpui_kit::px(768.)));
    let plugin = app.sb.path("local-postgres");
    app.update(|_, cx| detached_app::settings::open(cx, "plugins"));
    wait_until(&mut app, |cx| cx.find("plugins.add.global").is_some());
    app.click("plugins.add.global");
    wait_until(&mut app, |_| cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(move |_| Some(vec![plugin]));
    wait_until(&mut app, |_| cx.has_pending_prompt());
    app.simulate_prompt_answer("Allow");
    wait_until(&mut app, |cx| {
        cx.find("plugins.folder.local-postgres").is_some()
    });

    let page = app.find("settings.plugins").unwrap().bounds();
    for id in [
        "plugins.disable.local-postgres",
        "plugins.update.local-postgres",
        "plugins.remove.local-postgres",
        "plugins.logs.local-postgres",
        "plugins.folder.local-postgres",
    ] {
        let b = app.find(id).unwrap().bounds();
        assert!(
            b.right() <= page.right() + gpui_kit::px(1.),
            "{id} overflows plugins page: {b:?} vs {page:?}"
        );
    }
}

#[cfg(unix)]
#[gpui_kit::test]
fn plugin_tab_targets_active_repo_switches_repo_in_place_and_disambiguates_tabs(
    cx: &mut TestAppContext,
) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        repo(sb, "web");
        let plugin = sb.path("cwd-probe");
        fs::create_dir(&plugin).unwrap();
        fs::write(
            plugin.join("plugin.toml"),
            r#"detached = 1
id = "cwd-probe"
name = "Cwd Probe"

[[tabs]]
id = "rows"
title = "Rows"
source = ["sh", "-c", "printf '[{\"name\":\"%s\",\"owner\":\"ok\"}]' \"$(basename \"$PWD\")\""]
columns = [["name", "Repo"], ["owner", "Status"]]

[[tabs]]
id = "broken"
title = "Broken"
tui = ["definitely-missing-tui-bin"]
"#,
        )
        .unwrap();
    });
    let api = app.sb.path("repos/api").display().to_string();
    let web = app.sb.path("repos/web").display().to_string();
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));

    let plugin = app.sb.path("cwd-probe");
    app.update(|_, cx| detached_app::settings::open(cx, "plugins"));
    wait_until(app, |cx| cx.find("plugins.add.global").is_some());
    app.click("plugins.add.global");
    wait_until(app, |_| cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(move |_| Some(vec![plugin]));
    wait_until(app, |_| cx.has_pending_prompt());
    app.simulate_prompt_answer("Allow");
    wait_until(app, |cx| {
        cx.find("plugins.disable.cwd-probe").is_some()
            && cx.find("plugins.review.cwd-probe").is_none()
    });
    app.update(|_, cx| detached_app::settings::close(cx));

    // Focus a `web`-picked view while `current` remains `api`, then launch the plugin tab.
    open_tab(app, "bottom.Log");
    app.click("sessions.fold");
    wait_until(app, |cx| cx.find("log.repo").is_some());
    app.click("log.repo");
    let web_item = (0usize..4)
        .find(|&i| {
            app.find(("menu.item", i))
                .is_some_and(|e| e.label() == Some("web"))
        })
        .expect("web menu item");
    app.click(("menu.item", web_item));
    wait_until(app, |cx| {
        cx.find("log.repo")
            .is_some_and(|e| e.label() == Some("web"))
            && cx.find("rail.plugin.cwd-probe.rows").is_some()
    });
    app.click("rail.plugin.cwd-probe.rows");

    let web_tab = gpui_kit::SharedString::from(format!("doc.plugin.cwd-probe.rows.{web}"));
    wait_until(app, |cx| {
        cx.find(web_tab.clone())
            .is_some_and(|e| e.label() == Some("Rows · web"))
            && cx
                .find("plugin.row.0")
                .is_some_and(|e| e.label() == Some("Repo web · Status ok"))
    });
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );

    // Switch the plugin tab's RepoPicker in place to `api`: rows and title update, current stays `api`.
    app.click("plugin.repo");
    let api_item = (0usize..4)
        .find(|&i| {
            app.find(("menu.item", i))
                .is_some_and(|e| e.label() == Some("api"))
        })
        .expect("api menu item");
    app.click(("menu.item", api_item));
    wait_until(app, |cx| {
        cx.find(web_tab.clone())
            .is_some_and(|e| e.label() == Some("Rows · api"))
            && cx
                .find("plugin.row.0")
                .is_some_and(|e| e.label() == Some("Repo api · Status ok"))
    });

    // Launch a second plugin tab while `api` is active: distinct DOM IDs let both coexist.
    app.click("rail.plugin.cwd-probe.rows");
    let api_tab = gpui_kit::SharedString::from(format!("doc.plugin.cwd-probe.rows.{api}"));
    wait_until(app, |cx| {
        cx.find(web_tab.clone()).is_some() && cx.find(api_tab.clone()).is_some()
    });

    // A TUI plugin tab that fails to start still renders `plugin.repo` so the user can switch repos.
    app.click("rail.plugin.cwd-probe.broken");
    let broken_tab = gpui_kit::SharedString::from(format!("doc.plugin.cwd-probe.broken.{api}"));
    wait_until(app, |cx| {
        cx.find(broken_tab.clone()).is_some()
            && cx
                .find("plugin.repo")
                .is_some_and(|e| e.label() == Some("api"))
            && cx.find("terminal").is_none()
    });
    app.click("plugin.repo");
    let web_item = (0usize..4)
        .find(|&i| {
            app.find(("menu.item", i))
                .is_some_and(|e| e.label() == Some("web"))
        })
        .expect("web menu item");
    app.click(("menu.item", web_item));
    wait_until(app, |cx| {
        cx.find("plugin.repo")
            .is_some_and(|e| e.label() == Some("web"))
    });
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api)
    );
}

#[gpui_kit::test]
fn plugin_settings_edits_a_secret_and_tests_the_mcp_server(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        repo(sb, "api");
        let bin = sb.path("bin");
        fs::create_dir(&bin).unwrap();
        fs::copy(
            detached_core::testutil::fake_mcp(),
            bin.join(format!("fake-mcp{}", std::env::consts::EXE_SUFFIX)),
        )
        .unwrap();
        let old = sb.state.env().path.clone();
        sb.state.env.write().unwrap().path =
            std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&old)))
                .unwrap()
                .into_string()
                .unwrap();
        let plugin = sb.path("mcp-demo");
        fs::create_dir(&plugin).unwrap();
        fs::write(
            plugin.join("plugin.toml"),
            r#"detached = 2
id = "mcp-demo"
name = "MCP Demo"

[mcp]
run = ["fake-mcp", "--with-destructive"]

[[secrets]]
name = "DEMO_TOKEN"
title = "Demo token"
description = "Token for the demo MCP server."
required = true

[[secrets]]
name = "DEMO_URL"
title = "Demo URL"
required = false
default = "https://default.example/api"
"#,
        )
        .unwrap();
        let long_plugin = sb.path("long-tool-demo");
        fs::create_dir(&long_plugin).unwrap();
        fs::write(
            long_plugin.join("plugin.toml"),
            r#"detached = 2
id = "long-tool-demo"
name = "Long Tool Demo"

[mcp]
run = ["fake-mcp", "--long-tool"]
"#,
        )
        .unwrap();
    });

    let plugin = app.sb.path("mcp-demo");
    app.update(|_, cx| detached_app::settings::open(cx, "plugins"));
    wait_until(&mut app, |cx| cx.find("plugins.add.global").is_some());
    app.click("plugins.add.global");
    wait_until(&mut app, |_| cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(move |_| Some(vec![plugin]));
    wait_until(&mut app, |_| cx.has_pending_prompt());
    app.simulate_prompt_answer("Allow");
    wait_until(&mut app, |cx| {
        cx.find("plugins.secrets.mcp-demo").is_some() && cx.find("plugins.test.mcp-demo").is_some()
    });

    // Before saving the required secret, Test reports the missing secret.
    app.click("plugins.test.mcp-demo");
    wait_until(&mut app, |cx| cx.find("plugins.error").is_some());

    // Edit and save the required and optional secrets.
    app.click("plugins.secrets.mcp-demo");
    wait_until(&mut app, |cx| {
        cx.find("plugins.secret.mcp-demo.DEMO_TOKEN").is_some()
            && cx.find("plugins.secret.mcp-demo.DEMO_URL").is_some()
    });
    assert!(app.find("plugins.secret.clear.mcp-demo.DEMO_URL").is_none());
    app.click("plugins.secret.mcp-demo.DEMO_TOKEN");
    app.input("super-secret-token");
    app.click("plugins.secret.mcp-demo.DEMO_URL");
    app.input("https://custom.example/api");
    app.click("plugins.secrets.save");
    wait_until(&mut app, |cx| {
        cx.find("plugins.secret.mcp-demo.DEMO_TOKEN").is_none()
            && cx.find("plugins.test.mcp-demo").is_some()
    });
    assert_eq!(
        detached_core::secrets::plugin_names(
            &app.sb.state,
            &detached_core::plugins::Scope::Global,
            "mcp-demo",
        )
        .unwrap(),
        ["DEMO_TOKEN", "DEMO_URL"]
    );

    // Clear the optional secret back to its default while keeping the required one.
    app.click("plugins.secrets.mcp-demo");
    wait_until(&mut app, |cx| {
        cx.find("plugins.secret.clear.mcp-demo.DEMO_URL").is_some()
    });
    assert!(
        app.find("plugins.secret.clear.mcp-demo.DEMO_TOKEN")
            .is_none()
    );
    app.click("plugins.secret.clear.mcp-demo.DEMO_URL");
    app.click("plugins.secrets.save");
    wait_until(&mut app, |cx| {
        cx.find("plugins.secret.mcp-demo.DEMO_TOKEN").is_none()
    });
    assert_eq!(
        detached_core::secrets::plugin_names(
            &app.sb.state,
            &detached_core::plugins::Scope::Global,
            "mcp-demo",
        )
        .unwrap(),
        ["DEMO_TOKEN"]
    );

    // Test starts the MCP server and lists its tools including Always confirms for destructiveHint.
    app.click("plugins.test.mcp-demo");
    wait_until(&mut app, |cx| {
        cx.find("plugins.tool.mcp-demo.read_item").is_some()
            && cx.find("plugins.tool.mcp-demo.write_item").is_some()
            && cx.find("plugins.tool.mcp-demo.delete_item").is_some()
    });
    assert_eq!(
        app.find("plugins.tool.mode.mcp-demo.read_item")
            .unwrap()
            .label(),
        Some("Read-only")
    );
    assert_eq!(
        app.find("plugins.tool.mode.mcp-demo.write_item")
            .unwrap()
            .label(),
        Some("Confirms")
    );
    assert_eq!(
        app.find("plugins.tool.mode.mcp-demo.delete_item")
            .unwrap()
            .label(),
        Some("Always confirms")
    );
    assert!(app.find("plugins.error").is_none());

    // Disabling clears the tested tools card; removing deletes its secrets and closes the form.
    app.click("plugins.disable.mcp-demo");
    wait_until(&mut app, |cx| {
        cx.find("plugins.enable.mcp-demo").is_some()
            && cx.find("plugins.tool.mcp-demo.read_item").is_none()
    });
    app.click("plugins.secrets.mcp-demo");
    wait_until(&mut app, |cx| {
        cx.find("plugins.secret.mcp-demo.DEMO_TOKEN").is_some()
    });
    app.click("plugins.remove.mcp-demo");
    wait_until(&mut app, |_| cx.has_pending_prompt());
    app.simulate_prompt_answer("Remove");
    wait_until(&mut app, |cx| {
        cx.find("plugins.remove.mcp-demo").is_none()
            && cx.find("plugins.secret.mcp-demo.DEMO_TOKEN").is_none()
    });
    assert!(
        detached_core::secrets::plugin_names(
            &app.sb.state,
            &detached_core::plugins::Scope::Global,
            "mcp-demo",
        )
        .unwrap()
        .is_empty()
    );

    // A plugin exposing a tool name over 36 characters is refused with a clear error on Test.
    let long_plugin = app.sb.path("long-tool-demo");
    app.click("plugins.add.global");
    wait_until(&mut app, |_| cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(move |_| Some(vec![long_plugin]));
    wait_until(&mut app, |_| cx.has_pending_prompt());
    app.simulate_prompt_answer("Allow");
    wait_until(&mut app, |cx| {
        cx.find("plugins.test.long-tool-demo").is_some()
    });
    app.click("plugins.test.long-tool-demo");
    wait_until(&mut app, |cx| {
        cx.find("plugins.error")
            .and_then(|e| e.label().map(str::to_owned))
            .is_some_and(|text| text.contains("max 36") && text.contains("prefix"))
    });
}

#[gpui_kit::test]
fn global_plugin_actions_run_from_palette_route_output_confirm_and_respect_repo_and_workspace(
    cx: &mut TestAppContext,
) {
    use detached_core::plugins::{self, Scope};
    use kernel::activity::{Activity, Level};
    use std::collections::BTreeMap;

    let app = &mut open_app_with(cx, |sb| {
        fixture(sb);
        fs::write(
            sb.path("bin/dbs.json"),
            r#"{"notice":{"level":"warn","title":"Heads up","body":"From stdout json"}}"#,
        )
        .unwrap();
        let toolkit = sb.path("toolkit");
        fs::create_dir(&toolkit).unwrap();
        fs::write(
            toolkit.join("plugin.toml"),
            r#"detached = 2
id = "toolkit"
name = "Toolkit"

[[actions]]
id = "copy-ref"
title = "Copy Ref"
run = ["pg-dev", "args", "{branch}@{head}"]
output = "clipboard"

[[actions]]
id = "announce"
title = "Announce"
run = ["pg-dev", "list", "--json"]
output = "status"

[[actions]]
id = "guarded"
title = "Guarded"
confirm = "Run on {branch}?"
run = ["pg-dev", "args", "{branch}", "{plugin_dir}"]
output = "notice"
"#,
        )
        .unwrap();
        let p = plugins::install(&sb.state, &toolkit, &Scope::Global).unwrap();
        plugins::accept(&sb.state, &p).unwrap();
        plugins::set_on(&sb.state, &p, true).unwrap();

        let ws_only = sb.path("ws-only");
        fs::create_dir(&ws_only).unwrap();
        fs::write(
            ws_only.join("plugin.toml"),
            r#"detached = 2
id = "ws-only"
name = "Workspace Only"

[[actions]]
id = "ping"
title = "Ping"
run = ["pg-dev", "args", "pong"]
"#,
        )
        .unwrap();
        let other = sb.state.save_workspace("Other".into(), None).unwrap();
        let wp = plugins::install(&sb.state, &ws_only, &Scope::Workspace(other)).unwrap();
        plugins::accept(&sb.state, &wp).unwrap();
        plugins::set_on(&sb.state, &wp, true).unwrap();
    });

    let mut overrides = BTreeMap::new();
    overrides.insert("plugin.toolkit.copy-ref".into(), "Ctrl+Alt+K".into());
    assert!(
        detached_app::keymap::bindings_for(&BTreeMap::new(), detached_app::keymap::Platform::Linux)
            .iter()
            .all(|(id, _)| *id != "plugin.toolkit.copy-ref")
    );
    assert!(
        detached_app::keymap::bindings_for(&overrides, detached_app::keymap::Platform::Linux)
            .iter()
            .any(|(id, _)| *id == "plugin.toolkit.copy-ref")
    );

    let api = app.sb.path("repos/api");
    let head = detached_core::plugins::resolve_context(&app.sb.state, Some(&api))
        .head
        .unwrap();

    wait_until(app, |cx| {
        cx.update(|_, cx| {
            detached_app::actions::all(cx)
                .iter()
                .any(|(a, on)| a.id == "plugin.toolkit.copy-ref" && *on)
        })
    });
    assert!(app.update(|_, cx| {
        detached_app::actions::all(cx)
            .iter()
            .all(|(a, _)| a.id != "plugin.ws-only.ping")
    }));

    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "action.find"));
    wait_until(app, |cx| cx.find("palette.query").is_some());
    assert!((0usize..8).any(|i| {
        app.find(("palette.section", i))
            .and_then(|e| e.label().map(String::from))
            .as_deref()
            == Some("Plugins")
    }));
    app.input("Copy Ref");
    wait_until(app, |cx| {
        cx.find(("palette.row", 0usize))
            .and_then(|e| e.label().map(String::from))
            .as_deref()
            == Some("Toolkit · Copy Ref")
    });
    app.press("enter");
    let expected_clip = json!([format!("main@{head}")]).to_string();
    wait_until(app, |cx| {
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref()
            == Some(expected_clip.as_str())
    });

    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "action.find"));
    wait_until(app, |cx| cx.find("palette.query").is_some());
    app.input("Toolkit · Announce");
    wait_until(app, |cx| {
        cx.find(("palette.row", 0usize))
            .and_then(|e| e.label().map(String::from))
            .as_deref()
            == Some("Toolkit · Announce")
    });
    app.press("enter");
    wait_until(app, |cx| {
        cx.update(|_, cx| {
            Activity::global(cx).read(cx).notices.iter().any(|n| {
                n.level == Level::Warn
                    && n.title == "Heads up"
                    && n.body.as_deref() == Some("From stdout json")
            })
        })
    });

    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "action.find"));
    wait_until(app, |cx| cx.find("palette.query").is_some());
    app.input("Toolkit · Guarded");
    wait_until(app, |cx| {
        cx.find(("palette.row", 0usize))
            .and_then(|e| e.label().map(String::from))
            .as_deref()
            == Some("Toolkit · Guarded")
    });
    app.press("enter");
    wait_until(app, |_| cx.has_pending_prompt());
    let (title, detail) = cx.pending_prompt().unwrap();
    assert_eq!(title, "Guarded");
    assert!(detail.contains("Run on main?"), "{detail}");
    app.simulate_prompt_answer("Cancel");
    settle(app);
    assert!(app.update(|_, cx| {
        Activity::global(cx)
            .read(cx)
            .notices
            .iter()
            .all(|n| n.title != "Guarded")
    }));

    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "action.find"));
    wait_until(app, |cx| cx.find("palette.query").is_some());
    app.input("Toolkit · Guarded");
    wait_until(app, |cx| {
        cx.find(("palette.row", 0usize))
            .and_then(|e| e.label().map(String::from))
            .as_deref()
            == Some("Toolkit · Guarded")
    });
    app.press("enter");
    wait_until(app, |_| cx.has_pending_prompt());
    app.simulate_prompt_answer("Guarded");
    wait_until(app, |cx| {
        cx.update(|_, cx| {
            Activity::global(cx).read(cx).notices.iter().any(|n| {
                n.title == "Guarded"
                    && n.body
                        .as_deref()
                        .is_some_and(|b| b.contains("main") && b.contains("toolkit"))
            })
        })
    });

    let other_id = app
        .sb
        .state
        .get_settings()
        .workspaces
        .into_iter()
        .find(|w| w.name == "Other")
        .unwrap()
        .id;
    app.workspace(|w, cx| w.switch_scope(&kernel::calls::ScopeId::local(other_id), cx));
    wait_until(app, |cx| {
        cx.update(|_, cx| {
            detached_app::actions::all(cx)
                .iter()
                .any(|(a, on)| a.id == "plugin.ws-only.ping" && *on)
        })
    });
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "action.find"));
    wait_until(app, |cx| cx.find("palette.query").is_some());
    app.input("Copy Ref");
    wait_until(app, |cx| {
        cx.find(("palette.row", 0usize))
            .is_some_and(|e| e.label() == Some("Toolkit · Copy Ref") && e.disabled() == Some(true))
    });
    assert_eq!(
        app.find("palette.hint")
            .and_then(|e| e.label().map(String::from))
            .as_deref(),
        Some("Select a repository first")
    );
    app.press("escape");
}

#[gpui_kit::test]
fn add_from_git_form_installs_and_updates_from_a_local_repo(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        let root = sb.dir.path();
        let bare = root.join("git-demo.git");
        let work = root.join("git-demo-work");
        sb.git(root, &["init", "-q", "--bare", bare.to_str().unwrap()]);
        sb.git(
            root,
            &[
                "clone",
                "-q",
                bare.to_str().unwrap(),
                work.to_str().unwrap(),
            ],
        );
        fs::write(
            work.join("plugin.toml"),
            r#"detached = 1
id = "git-demo"
name = "Git Demo"
version = "0.1.0"

[[tabs]]
id = "rows"
title = "Rows"
source = ["echo", "[]"]
"#,
        )
        .unwrap();
        sb.git(&work, &["add", "-A"]);
        sb.git(&work, &["commit", "-qm", "v0.1.0"]);
        sb.git(&work, &["push", "-q", "origin", "HEAD:main"]);
        sb.git(&work, &["tag", "-a", "v0.1.0", "-m", "v0.1.0"]);
        sb.git(&work, &["push", "-q", "origin", "v0.1.0"]);
    });

    let bare = app.sb.dir.path().join("git-demo.git");
    let work = app.sb.dir.path().join("git-demo-work");
    let c1 = app.sb.git(&work, &["rev-parse", "HEAD"]);
    let url = bare.display().to_string();

    app.update(|_, cx| detached_app::settings::open(cx, "plugins"));
    wait_until(app, |cx| cx.find("plugins.addGit.global").is_some());
    app.click("plugins.addGit.global");
    wait_until(app, |cx| {
        cx.find("plugins.git.url").is_some()
            && cx.find("plugins.git.rev").is_some()
            && cx.find("plugins.git.subdir").is_some()
    });

    app.click("plugins.git.url");
    app.input(&url);
    app.click("plugins.git.rev");
    app.input("v0.1.0");
    app.click("plugins.git.submit");

    wait_until(app, |_| cx.has_pending_prompt());
    app.simulate_prompt_answer("Allow");
    wait_until(app, |cx| {
        cx.find("plugins.disable.git-demo").is_some()
            && cx.find("plugins.review.git-demo").is_none()
            && cx.find("plugins.check.git-demo").is_some()
    });
    let git_label = app
        .find("plugins.git.git-demo")
        .and_then(|e| e.label().map(str::to_owned))
        .unwrap_or_default();
    assert!(
        git_label.contains(&url) && git_label.contains("v0.1.0") && git_label.contains(&c1[..7]),
        "{git_label}"
    );

    // Check before a newer tag exists reports up to date.
    app.click("plugins.check.git-demo");
    wait_until(app, |cx| cx.find("plugins.upToDate.git-demo").is_some());

    // Push v0.2.0 with a new command and version, then check and apply update.
    fs::write(
        work.join("plugin.toml"),
        r#"detached = 1
id = "git-demo"
name = "Git Demo"
version = "0.2.0"

[[tabs]]
id = "rows"
title = "Rows"
source = ["echo", "[1]"]
"#,
    )
    .unwrap();
    app.sb.git(&work, &["add", "-A"]);
    app.sb.git(&work, &["commit", "-qm", "v0.2.0"]);
    app.sb.git(&work, &["push", "-q", "origin", "HEAD:main"]);
    app.sb.git(&work, &["tag", "-a", "v0.2.0", "-m", "v0.2.0"]);
    app.sb.git(&work, &["push", "-q", "origin", "v0.2.0"]);
    let c2 = app.sb.git(&work, &["rev-parse", "HEAD"]);

    app.click("plugins.check.git-demo");
    wait_until(app, |cx| {
        cx.find("plugins.updateSummary.git-demo").is_some()
            && cx.find("plugins.git.applyUpdate").is_some()
    });
    let summary = app
        .find("plugins.updateSummary.git-demo")
        .and_then(|e| e.label().map(str::to_owned))
        .unwrap_or_default();
    assert!(
        summary.contains("v0.1.0")
            && summary.contains("v0.2.0")
            && summary.contains("0.1.0")
            && summary.contains("0.2.0"),
        "{summary}"
    );

    app.click("plugins.git.applyUpdate");
    wait_until(app, |_| cx.has_pending_prompt());
    // Cancel consent first to verify the updated plugin waits for consent.
    app.simulate_prompt_answer("Cancel");
    wait_until(app, |cx| {
        cx.find("plugins.review.git-demo")
            .is_some_and(|b| b.disabled().is_none())
    });

    app.click("plugins.review.git-demo");
    wait_until(app, |_| cx.has_pending_prompt());
    app.simulate_prompt_answer("Allow");
    wait_until(app, |cx| {
        cx.find("plugins.disable.git-demo").is_some()
            && cx.find("plugins.review.git-demo").is_none()
    });
    let updated_label = app
        .find("plugins.git.git-demo")
        .and_then(|e| e.label().map(str::to_owned))
        .unwrap_or_default();
    assert!(
        updated_label.contains("v0.2.0") && updated_label.contains(&c2[..7]),
        "{updated_label}"
    );
    app.click("plugins.check.git-demo");
    wait_until(app, |cx| cx.find("plugins.upToDate.git-demo").is_some());
}

#[gpui_kit::test]
fn a_table_tab_renders_markdown_detail_opens_url_and_polls_while_visible(cx: &mut TestAppContext) {
    use detached_core::plugins::{self, Scope};
    use std::time::Duration;

    let app = &mut open_app_with(cx, |sb| {
        fixture(sb);
        let dbs = sb.path("bin/dbs.json");
        fs::write(
            &dbs,
            json!([
                {
                    "name": "alpha",
                    "owner": "alice",
                    "notes": "# Alpha Heading\n\nDetailed **alpha** note.",
                    "link": "https://example.com/alpha"
                },
                {
                    "name": "beta",
                    "owner": "bob",
                    "notes": "Beta **markdown** body.",
                    "link": "https://example.com/beta"
                }
            ])
            .to_string(),
        )
        .unwrap();
        let plugin = sb.path("ops-plugin");
        fs::create_dir(&plugin).unwrap();
        fs::write(
            plugin.join("plugin.toml"),
            r#"detached = 2
id = "ops"
name = "Ops"

[[tabs]]
id = "alerts"
title = "Alerts"
source = ["pg-dev", "list", "--json"]
columns = [["name", "Alert"], ["owner", "Owner"]]
detail = "notes"
url = "link"
poll_secs = 10
"#,
        )
        .unwrap();
        let p = plugins::install(&sb.state, &plugin, &Scope::Global).unwrap();
        plugins::accept(&sb.state, &p).unwrap();
        plugins::set_on(&sb.state, &p, true).unwrap();
    });

    wait_until(app, |cx| cx.find("rail.plugin.ops.alerts").is_some());
    app.click("rail.plugin.ops.alerts");
    wait_until(app, |cx| {
        cx.find("plugin.row.1").is_some() && cx.find("plugin.detail").is_some()
    });

    // Detail pane sits to the right of the table; Open in browser is disabled until a row is chosen.
    let rows_bounds = app.find("plugin.rows").unwrap().bounds();
    let detail_bounds = app.find("plugin.detail").unwrap().bounds();
    assert!(
        detail_bounds.origin.x > rows_bounds.origin.x,
        "detail pane should be docked right of table: {rows_bounds:?} vs {detail_bounds:?}"
    );
    assert_eq!(app.find("plugin.row.open").unwrap().disabled(), Some(true));

    // Selecting row 0 renders its markdown detail and enables Open in browser.
    app.click("plugin.row.0");
    wait_until(app, |cx| {
        detail_has(cx, "Alpha Heading")
            && cx
                .find("plugin.row.open")
                .is_some_and(|b| b.disabled().is_none())
    });
    app.click("plugin.row.open");
    assert_eq!(
        app.opened_url().as_deref(),
        Some("https://example.com/alpha")
    );

    // Selecting row 1 updates the markdown detail, and pressing Enter opens its URL.
    app.click("plugin.row.1");
    wait_until(app, |cx| detail_has(cx, "Beta markdown body."));
    app.press("enter");
    assert_eq!(
        app.opened_url().as_deref(),
        Some("https://example.com/beta")
    );

    // Polling refreshes the table while visible when the test clock advances by poll_secs.
    let dbs = app.sb.path("bin/dbs.json");
    fs::write(
        &dbs,
        json!([
            {
                "name": "gamma",
                "owner": "carol",
                "notes": "Gamma details.",
                "link": "https://example.com/gamma"
            }
        ])
        .to_string(),
    )
    .unwrap();
    cx.executor().advance_clock(Duration::from_secs(10));
    wait_until(app, |cx| {
        cx.find("plugin.row.0")
            .is_some_and(|r| r.label() == Some("Alert gamma · Owner carol"))
    });

    let cwd = app.sb.path("repos/api").display().to_string();
    let res = app.update(|_, cx| {
        let scope = kernel::workspace::Workspace::get(cx).scope().clone();
        let plugin = kernel::plugins::loaded(cx, scope.id())
            .unwrap()
            .iter()
            .find(|p| p.manifest.id == "ops")
            .unwrap()
            .clone();
        kernel::plugins::rows(
            cx,
            scope,
            kernel::plugins::TabRef {
                install: (&plugin).into(),
                tab: "alerts".into(),
                cwd: cwd.clone(),
            },
            Some(Duration::from_secs(10)),
        )
    });
    let at_gamma = app.read(|cx| {
        let r = res.read(cx);
        assert!(!r.loading());
        assert_eq!(r.value.as_ref().unwrap()[0]["name"], "gamma");
        r.at
    });

    // While hidden on Overview, polling pauses and tab actions do not treat the tab as shown.
    app.click("rail.overview");
    wait_until(app, |cx| cx.find("plugin.rows").is_none());
    fs::write(
        &dbs,
        json!([{"name": "hidden-overview", "owner": "bug", "notes": "", "link": ""}]).to_string(),
    )
    .unwrap();
    cx.executor().advance_clock(Duration::from_secs(30));
    cx.run_until_parked();
    app.read(|cx| {
        let r = res.read(cx);
        assert!(!r.loading(), "poll must not start while on Overview");
        assert_eq!(
            r.at, at_gamma,
            "cached rows must not reload while on Overview"
        );
        assert_eq!(r.value.as_ref().unwrap()[0]["name"], "gamma");
    });

    // Returning from Overview reloads the latest rows and resumes periodic polling.
    fs::write(
        &dbs,
        json!([{
            "name": "delta",
            "owner": "dave",
            "notes": "Delta details.",
            "link": "https://example.com/delta"
        }])
        .to_string(),
    )
    .unwrap();
    app.click("rail.plugin.ops.alerts");
    wait_until(app, |cx| {
        cx.find("plugin.row.0")
            .is_some_and(|r| r.label() == Some("Alert delta · Owner dave"))
    });
    fs::write(
        &dbs,
        json!([{
            "name": "epsilon",
            "owner": "eve",
            "notes": "Epsilon details.",
            "link": "https://example.com/epsilon"
        }])
        .to_string(),
    )
    .unwrap();
    cx.executor().advance_clock(Duration::from_secs(10));
    wait_until(app, |cx| {
        cx.find("plugin.row.0")
            .is_some_and(|r| r.label() == Some("Alert epsilon · Owner eve"))
    });

    // Switching to another dock tab in the same pane also pauses polling.
    let at_epsilon = app.read(|cx| {
        let r = res.read(cx);
        assert!(!r.loading());
        r.at
    });
    app.click("doc.session-overview");
    wait_until(app, |cx| cx.find("plugin.rows").is_none());
    fs::write(
        &dbs,
        json!([{"name": "hidden-tab", "owner": "bug", "notes": "", "link": ""}]).to_string(),
    )
    .unwrap();
    cx.executor().advance_clock(Duration::from_secs(30));
    cx.run_until_parked();
    app.read(|cx| {
        let r = res.read(cx);
        assert!(
            !r.loading(),
            "poll must not start while another dock tab is active"
        );
        assert_eq!(
            r.at, at_epsilon,
            "cached rows must not reload while another dock tab is active"
        );
        assert_eq!(r.value.as_ref().unwrap()[0]["name"], "epsilon");
    });

    // Switching back to the plugin tab reloads and resumes polling.
    let plugin_tab = gpui_kit::SharedString::from(format!("doc.plugin.ops.alerts.{cwd}"));
    app.click(plugin_tab);
    wait_until(app, |cx| {
        cx.find("plugin.row.0")
            .is_some_and(|r| r.label() == Some("Alert hidden-tab · Owner bug"))
    });
    fs::write(
        &dbs,
        json!([{
            "name": "zeta",
            "owner": "zoe",
            "notes": "Zeta details.",
            "link": "https://example.com/zeta"
        }])
        .to_string(),
    )
    .unwrap();
    cx.executor().advance_clock(Duration::from_secs(10));
    wait_until(app, |cx| {
        cx.find("plugin.row.0")
            .is_some_and(|r| r.label() == Some("Alert zeta · Owner zoe"))
    });
}

fn detail_has(cx: &mut gpui_kit::VisualTestContext, text: &str) -> bool {
    cx.update(|w, cx| {
        w.render_frame(cx);
        gpui_kit::base::test_support::texts(w)
            .into_iter()
            .any(|t| t.text() == text && t.visible())
    })
}

#[gpui_kit::test]
fn a_plugin_with_hooks_lists_them_and_shows_its_log_on_settings_plugins(cx: &mut TestAppContext) {
    use detached_core::plugins::{self, Scope};

    let mut app = open_app_with(cx, |sb| {
        fixture(sb);
        let dir = sb.path("ci-hook");
        fs::create_dir(&dir).unwrap();
        fs::write(
            dir.join("plugin.toml"),
            r#"detached = 2
id = "ci-hook"
name = "CI Hook"

[[hooks]]
id = "red-ci"
on = ["pipeline.failed", "mr.merged"]
branches = ["main", "release/*"]
run = ["pg-dev", "hook"]
"#,
        )
        .unwrap();
        let installed = plugins::install(&sb.state, &dir, &Scope::Global).unwrap();
        plugins::set_on(&sb.state, &installed, true).unwrap();
        plugins::accept(&sb.state, &installed).unwrap();
        plugins::log_hook_run(
            &sb.state,
            &Scope::Global,
            "ci-hook",
            plugins::HookRun {
                event: "pipeline.failed",
                hook: "red-ci",
                exit: Some(0),
                duration_ms: 42,
                detail: None,
            },
        )
        .unwrap();
    });
    app.update(|_, cx| detached_app::settings::open(cx, "plugins"));
    wait_until(&mut app, |cx| {
        cx.find("plugins.hook.ci-hook.red-ci").is_some()
    });
    assert_eq!(
        app.find("plugins.hook.ci-hook.red-ci").unwrap().label(),
        Some("red-ci · pipeline.failed, mr.merged (main, release/*)")
    );
    app.click("plugins.logs.ci-hook");
    wait_until(&mut app, |cx| {
        cx.find(("plugin.log.line", 0usize)).is_some()
    });
    let line = app
        .find(("plugin.log.line", 0usize))
        .unwrap()
        .label()
        .unwrap()
        .to_string();
    assert!(
        line.contains("pipeline.failed")
            && line.contains("red-ci")
            && line.contains("exit 0")
            && line.contains("42ms"),
        "{line}"
    );
}

#[gpui_kit::test]
fn plugin_logs_button_opens_following_log_tab_and_dev_mode_shows_badge(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        repo(sb, "api");
        let bin = sb.path("bin");
        fs::create_dir(&bin).unwrap();
        fs::copy(
            detached_core::testutil::fake_mcp(),
            bin.join(format!("fake-mcp{}", std::env::consts::EXE_SUFFIX)),
        )
        .unwrap();
        let old = sb.state.env().path.clone();
        sb.state.env.write().unwrap().path =
            std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&old)))
                .unwrap()
                .into_string()
                .unwrap();
        let dev = sb.path("my-dev-plugin");
        fs::create_dir(&dev).unwrap();
        fs::write(
            dev.join("plugin.toml"),
            r#"detached = 2
id = "dev-demo"
name = "Dev Demo"

[mcp]
run = ["fake-mcp"]

[[secrets]]
name = "DEV_SECRET"
title = "Dev secret"
required = false
"#,
        )
        .unwrap();
    });

    let secret = "dev-secret-998877";
    detached_core::secrets::save_plugin(
        &app.sb.state,
        &detached_core::plugins::Scope::Global,
        "dev-demo",
        &[("DEV_SECRET".into(), Some(secret.into()))],
    )
    .unwrap();

    let dev_dir = app.sb.path("my-dev-plugin");
    app.update(|_, cx| detached_app::settings::open(cx, "plugins"));
    wait_until(&mut app, |cx| cx.find("plugins.add_dev.global").is_some());
    app.click("plugins.add_dev.global");
    wait_until(&mut app, |_| cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(move |_| Some(vec![dev_dir]));

    // Dev mode links immediately without a consent prompt, shows DEV badge, hides Update.
    wait_until(&mut app, |cx| {
        cx.find("plugins.dev.dev-demo").is_some()
            && cx.find("plugins.logs.dev-demo").is_some()
            && cx.find("plugins.test.dev-demo").is_some()
    });
    assert!(!cx.has_pending_prompt());
    assert!(app.find("plugins.update.dev-demo").is_none());

    // Start the MCP server via Test so log entries exist, then open the Logs tab.
    app.click("plugins.test.dev-demo");
    wait_until(&mut app, |cx| {
        cx.find("plugins.tool.dev-demo.read_item").is_some()
    });
    app.click("plugins.logs.dev-demo");
    wait_until(&mut app, |cx| {
        cx.find("plugin.log").is_some()
            && cx.find("plugin.log.dev").is_some()
            && cx.find("plugin.log.following").is_some()
            && log_has(cx, "fake_mcp ready")
    });

    // Trigger a redacted stderr line while the tab is open and verify it follows automatically.
    app.update(|_, cx| kernel::invalidate::watch(cx));
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| kernel::invalidate::watching(cx))
    });
    let core = app.update(|_, cx| kernel::core(cx).clone());
    let plugin = detached_core::plugins::list(&core, None)
        .unwrap()
        .into_iter()
        .find(|p| p.manifest.id == "dev-demo")
        .unwrap();
    detached_core::plugins::mcp::call_tool(
        &core,
        &plugin,
        "read_item",
        json!({"key": "stderr_env:DEV_SECRET"}),
        &detached_core::state::Cancel::default(),
    )
    .unwrap();
    wait_until(&mut app, |cx| log_has(cx, "leaked: [redacted]"));
    assert!(!log_has(&mut app, secret));
}

fn log_has(cx: &mut gpui_kit::VisualTestContext, needle: &str) -> bool {
    cx.update(|w, cx| {
        w.render_frame(cx);
        (0usize..64)
            .map_while(|i| w.try_find(("plugin.log.line", i)))
            .any(|e| e.label().is_some_and(|l| l.contains(needle)))
    })
}

#[gpui_kit::test]
fn plugin_catalog_browses_installs_and_updates_with_consent(cx: &mut TestAppContext) {
    use detached_core::plugins::catalog::testutil::{Fixture, other_signer};
    use detached_core::plugins::{self, State};
    use kernel::plugins::CatalogSource;

    let mut app = open_app_with(cx, |sb| {
        repo(sb, "api");
    });
    let f = Fixture::new();
    let (url, key) = (f.url(), f.key.clone());
    app.update(|_, cx| {
        cx.set_global(CatalogSource { url, key });
    });

    let v1_toml = "detached = 2\nid = \"demo\"\nname = \"Demo\"\nversion = \"0.1.0\"\n\n[mcp]\nrun = [\"fake-mcp\"]\n";
    let v1 = f.entry(
        "demo",
        "Demo",
        "Demo catalog plugin",
        "0.1.0",
        &[("plugin.toml", v1_toml.as_bytes())],
    );

    // An untrusted signature shows an error and never lists unverified entries.
    f.publish_signed_by(&other_signer(), 1, std::slice::from_ref(&v1));
    app.update(|_, cx| detached_app::settings::open(cx, "plugins"));
    wait_until(&mut app, |cx| cx.find("plugins.catalog.browse").is_some());
    app.click("plugins.catalog.browse");
    wait_until(&mut app, |cx| cx.find("plugins.catalog.error").is_some());
    assert!(app.find("plugins.catalog.item.demo").is_none());

    // A properly signed catalog lists Demo and installs it with consent.
    f.publish(1, &[v1]);
    app.click("plugins.catalog.browse");
    wait_until(&mut app, |cx| {
        cx.find("plugins.catalog.item.demo")
            .is_some_and(|e| e.label() == Some("Demo"))
            && cx.find("plugins.catalog.install.demo").is_some()
    });
    app.click("plugins.catalog.install.demo");
    wait_until(&mut app, |_| cx.has_pending_prompt());
    app.simulate_prompt_answer("Allow");
    wait_until(&mut app, |cx| {
        cx.find("plugins.disable.demo").is_some()
            && cx.find("plugins.review.demo").is_none()
            && cx
                .find("plugins.catalog.status.demo")
                .is_some_and(|e| e.label() == Some("Installed"))
    });
    let installed = app.update(|_, cx| plugins::list(kernel::core(cx), None).unwrap());
    assert_eq!(installed.len(), 1);
    assert!(installed[0].from_catalog);
    assert_eq!(installed[0].manifest.version, "0.1.0");
    assert_eq!(installed[0].state, State::On);

    // A newer version in the catalog shows "Update available" and one-click Update re-enters consent.
    let v2_toml = "detached = 2\nid = \"demo\"\nname = \"Demo\"\nversion = \"0.2.0\"\n\n[mcp]\nrun = [\"fake-mcp\"]\n";
    let v2 = f.entry(
        "demo",
        "Demo",
        "Demo catalog plugin",
        "0.2.0",
        &[("plugin.toml", v2_toml.as_bytes())],
    );
    f.publish(2, std::slice::from_ref(&v2));
    app.click("plugins.catalog.browse");
    wait_until(&mut app, |cx| {
        cx.find("plugins.update_available.demo")
            .is_some_and(|e| e.label() == Some("Update available"))
            && cx.find("plugins.catalog_update.demo").is_some()
    });
    // A failed refresh keeps the previously verified catalog's Update available badge.
    f.publish_signed_by(&other_signer(), 3, &[v2]);
    app.click("plugins.catalog.browse");
    wait_until(&mut app, |cx| cx.find("plugins.catalog.error").is_some());
    app.click("plugins.catalog.close");
    wait_until(&mut app, |cx| cx.find("plugins.catalog.close").is_none());
    assert_eq!(
        app.find("plugins.update_available.demo")
            .and_then(|e| e.label().map(str::to_owned))
            .as_deref(),
        Some("Update available")
    );
    app.click("plugins.catalog_update.demo");
    wait_until(&mut app, |_| cx.has_pending_prompt());
    app.simulate_prompt_answer("Allow");
    wait_until(&mut app, |cx| {
        cx.find("plugins.update_available.demo").is_none()
            && cx.find("plugins.disable.demo").is_some()
            && cx.find("plugins.review.demo").is_none()
    });
    let updated = app.update(|_, cx| plugins::list(kernel::core(cx), None).unwrap());
    assert_eq!(updated.len(), 1);
    assert!(updated[0].from_catalog);
    assert_eq!(updated[0].manifest.version, "0.2.0");
    assert_eq!(updated[0].state, State::On);
}

#[gpui_kit::test]
fn remote_review_lists_all_mcp_binary_targets(cx: &mut TestAppContext) {
    use std::sync::Arc;

    use detached_core::api;
    use kernel::remote::{LinkState, Remote};

    let host = cx.new_app();
    let sb = Sandbox::new();
    repo(&sb, "api");
    let cwd = sb.path("repos/api");
    let (workspace, _) = api::add_folder_in(&sb.state, None, cwd.display().to_string()).unwrap();
    let source = sb.path("bin-mcp");
    fs::create_dir(&source).unwrap();
    let sha = "a".repeat(64);
    fs::write(
        source.join("plugin.toml"),
        format!(
            r#"detached = 2
id = "bin-mcp"
name = "Bin MCP"

[mcp]
run = ["{{binary}}"]

[mcp.binary.linux-x86_64]
url = "https://example.test/linux-bin"
sha256 = "{sha}"
size = 12

[mcp.binary.macos-aarch64]
url = "https://example.test/macos-bin"
sha256 = "{sha}"
size = 12
"#
        ),
    )
    .unwrap();
    let hook_source = sb.path("bin-hook");
    fs::create_dir(&hook_source).unwrap();
    fs::write(
        hook_source.join("plugin.toml"),
        format!(
            r#"detached = 2
id = "bin-hook"
name = "Bin Hook"

[[hooks]]
id = "ci"
on = ["pipeline.failed"]
run = ["{{binary}}"]

[binary.linux-x86_64]
url = "https://example.test/linux-hook"
sha256 = "{sha}"
size = 12

[binary.macos-aarch64]
url = "https://example.test/macos-hook"
sha256 = "{sha}"
size = 12
"#
        ),
    )
    .unwrap();
    let Sandbox { dir: _dir, state } = sb;
    host.update(|cx| {
        kernel::init(Arc::new(state), cx);
        detached_app::register(cx);
    });

    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
    });
    let remote =
        host.read(|host| app.update(|_, cx| Remote::loopback("home".into(), workspace, host, cx)));
    wait_until(app, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let scope = app.update(|_, cx| remote.read(cx).scope().id().clone());
    app.workspace(|w, cx| w.switch_scope(&scope, cx));

    app.update(|_, cx| detached_app::settings::open(cx, "plugins"));
    wait_until(app, |cx| cx.find("plugins.add.global").is_some());
    app.click("plugins.add.global");
    wait_until(app, |cx| cx.find("plugins.hostPath").is_some());
    app.click("plugins.hostPath");
    app.input(source.to_str().unwrap());
    app.click("plugins.useHostPath");
    wait_until(app, |_| cx.has_pending_prompt());
    let (_, detail) = cx.pending_prompt().unwrap();
    assert!(
        detail.contains("Binary (linux-x86_64): https://example.test/linux-bin")
            && detail.contains("Binary (macos-aarch64): https://example.test/macos-bin"),
        "{detail}"
    );
    app.simulate_prompt_answer("Cancel");
    wait_until(app, |cx| {
        cx.find("plugins.add.global")
            .is_some_and(|b| b.disabled().is_none())
    });

    app.click("plugins.add.global");
    wait_until(app, |cx| cx.find("plugins.hostPath").is_some());
    app.click("plugins.hostPath");
    app.press("secondary-a");
    app.press("backspace");
    app.input(hook_source.to_str().unwrap());
    app.click("plugins.useHostPath");
    wait_until(app, |_| cx.has_pending_prompt());
    let (_, hook_detail) = cx.pending_prompt().unwrap();
    assert!(
        hook_detail.contains("Binary (linux-x86_64): https://example.test/linux-hook")
            && hook_detail.contains("Binary (macos-aarch64): https://example.test/macos-hook"),
        "{hook_detail}"
    );
    app.simulate_prompt_answer("Cancel");
}

#[gpui_kit::test]
fn local_review_lists_top_level_binary_url(cx: &mut TestAppContext) {
    let sha = "a".repeat(64);
    let target = detached_core::adapters::target();
    let mut app = open_app_with(cx, |sb| {
        repo(sb, "api");
        let local_hook = sb.path("local-bin-hook");
        fs::create_dir(&local_hook).unwrap();
        fs::write(
            local_hook.join("plugin.toml"),
            format!(
                r#"detached = 2
id = "local-bin-hook"
name = "Local Bin Hook"

[[hooks]]
id = "ci"
on = ["pipeline.failed"]
run = ["{{binary}}"]

[binary.{target}]
url = "https://example.test/local-hook"
sha256 = "{sha}"
size = 12
"#
            ),
        )
        .unwrap();
    });

    app.update(|_, cx| detached_app::settings::open(cx, "plugins"));
    wait_until(&mut app, |cx| cx.find("plugins.add.global").is_some());
    let local_hook = app.sb.path("local-bin-hook");
    app.click("plugins.add.global");
    wait_until(&mut app, |_| cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(move |_| Some(vec![local_hook]));
    wait_until(&mut app, |_| cx.has_pending_prompt());
    let (_, detail) = cx.pending_prompt().unwrap();
    assert!(
        detail.contains("Binary: https://example.test/local-hook"),
        "{detail}"
    );
    app.simulate_prompt_answer("Cancel");
}

#[gpui_kit::test]
fn palette_shows_external_doc_hits_opens_markdown_tab_and_attaches_chat_chip(
    cx: &mut TestAppContext,
) {
    use detached_app::actions;
    use detached_core::plugins::{self, Scope};

    let mut app = open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
        let bin = sb.path("bin");
        fs::create_dir(&bin).unwrap();
        fs::copy(
            detached_core::testutil::fake_mcp(),
            bin.join(format!("fake-mcp{}", std::env::consts::EXE_SUFFIX)),
        )
        .unwrap();
        let old = sb.state.env().path.clone();
        sb.state.env.write().unwrap().path =
            std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&old)))
                .unwrap()
                .into_string()
                .unwrap();
        let plugin = sb.path("wiki");
        fs::create_dir(&plugin).unwrap();
        fs::write(
            plugin.join("plugin.toml"),
            r#"detached = 2
id = "wiki"
name = "Team Wiki"

[docs]
run = ["fake-mcp", "--reject-init"]
"#,
        )
        .unwrap();
        let p = plugins::install(&sb.state, &plugin, &Scope::Global).unwrap();
        plugins::set_on(&sb.state, &p, true).unwrap();
        plugins::accept(&sb.state, &p).unwrap();
    });

    app.update(|w, cx| actions::dispatch(w, cx, "search.everywhere"));
    wait_until(&mut app, |cx| cx.find("palette.query").is_some());
    app.input("rate limit");
    // External docs wait for the 150ms debounce timer before querying the provider.
    assert!(app.find(("palette.group", 0usize)).is_none());
    app.executor()
        .advance_clock(std::time::Duration::from_millis(150));
    wait_until(&mut app, |cx| {
        (0..16usize).any(|i| {
            cx.find(("palette.group", i))
                .is_some_and(|e| e.label() == Some("Team Wiki"))
        }) && (0..16usize).any(|i| {
            cx.find(("palette.row", i))
                .is_some_and(|e| e.label() == Some("API Rate Limits"))
        })
    });
    // Pressing Enter opens the hit as a read-only markdown tab.
    app.press("enter");
    wait_until(&mut app, |cx| {
        cx.find("ext_doc.title")
            .is_some_and(|e| e.label() == Some("API Rate Limits"))
            && cx.find("ext_doc.body").is_some()
            && cx.find("ext_doc.attach").is_some()
    });
    assert!(app.find("doc.ext_doc.wiki.doc_rate_limit").is_some());
    let attach_available = |app: &mut TestApp| {
        app.update(|_, cx| {
            actions::all(cx)
                .into_iter()
                .find(|(a, _)| a.id == "extDoc.attach")
                .is_some_and(|(_, on)| on)
        })
    };
    assert!(attach_available(&mut app));

    // Re-opening the same external doc with a changed title reuses its tab.
    let ws = app.update(|_, cx| {
        kernel::workspace::Workspace::get(cx)
            .scope()
            .id()
            .workspace
            .clone()
    });
    app.workspace(|w, cx| {
        w.show(
            kernel::doc::Doc::ExternalDoc {
                workspace: ws.clone(),
                provider: "wiki".into(),
                id: "doc_rate_limit".into(),
                title: "API Rate Limits (Renamed)".into(),
            },
            cx,
        );
    });
    wait_until(&mut app, |cx| cx.find("ext_doc.attach").is_some());
    let ext_tabs = app.update(|_, cx| {
        detached_app::dock::tabs_of(&ws, cx)
            .into_iter()
            .filter(|t| t.read(cx).doc.kind() == "external-doc")
            .count()
    });
    assert_eq!(ext_tabs, 1);

    // Attaching from the opened doc tab adds a context chip and switches away, disabling the action.
    app.click("ext_doc.attach");
    wait_until(&mut app, |cx| {
        cx.find("chat.attached.0")
            .and_then(|e| e.label().map(str::to_owned))
            .is_some_and(|l| l.contains("API Rate Limits.md"))
    });
    assert!(!attach_available(&mut app));

    // Attaching directly from a palette hit adds another context chip to the chat composer.
    app.update(|w, cx| actions::dispatch(w, cx, "search.everywhere"));
    wait_until(&mut app, |cx| cx.find("palette.query").is_some());
    app.input("auth token");
    app.executor()
        .advance_clock(std::time::Duration::from_millis(150));
    let mut hit_idx = None;
    wait_until(&mut app, |cx| {
        hit_idx = (0..16usize).find(|&i| {
            cx.find(("palette.row", i))
                .is_some_and(|e| e.label() == Some("Auth Token Rotation"))
        });
        hit_idx.is_some()
    });
    let idx = hit_idx.unwrap();
    app.click(("palette.doc.attach", idx));
    wait_until(&mut app, |cx| {
        cx.find("chat.attached.1")
            .and_then(|e| e.label().map(str::to_owned))
            .is_some_and(|l| l.contains("Auth Token Rotation.md"))
    });
}

#[gpui_kit::test]
fn palette_shows_failing_docs_provider_error_row_and_warns_once_per_session(
    cx: &mut TestAppContext,
) {
    use detached_app::actions;
    use detached_core::plugins::{self, Scope};
    use kernel::activity::{Activity, Level};

    let mut app = open_app_with(cx, |sb| {
        repo(sb, "api");
        let bin = sb.path("bin");
        fs::create_dir(&bin).unwrap();
        fs::copy(
            detached_core::testutil::fake_mcp(),
            bin.join(format!("fake-mcp{}", std::env::consts::EXE_SUFFIX)),
        )
        .unwrap();
        let old = sb.state.env().path.clone();
        sb.state.env.write().unwrap().path =
            std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&old)))
                .unwrap()
                .into_string()
                .unwrap();
        for (id, toml) in [
            (
                "outline",
                r#"detached = 2
id = "outline"
name = "Outline"

[docs]
run = ["fake-mcp", "--reject-init"]

[[secrets]]
name = "OUTLINE_API_KEY"
required = true
"#,
            ),
            (
                "wiki",
                r#"detached = 2
id = "wiki"
name = "Team Wiki"

[docs]
run = ["fake-mcp", "--reject-init"]
"#,
            ),
        ] {
            let dir = sb.path(id);
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("plugin.toml"), toml).unwrap();
            let p = plugins::install(&sb.state, &dir, &Scope::Global).unwrap();
            plugins::set_on(&sb.state, &p, true).unwrap();
            plugins::accept(&sb.state, &p).unwrap();
        }
    });

    let warn_count = |app: &mut TestApp| {
        app.update(|_, cx| {
            Activity::global(cx)
                .read(cx)
                .notices
                .iter()
                .filter(|n| {
                    n.level == Level::Warn
                        && n.title.contains("Outline")
                        && n.body
                            .as_deref()
                            .is_some_and(|b| b.contains("OUTLINE_API_KEY"))
                })
                .count()
        })
    };

    // Failing provider replaces "Nothing found" with its section header and error row.
    app.update(|w, cx| actions::dispatch(w, cx, "search.everywhere"));
    wait_until(&mut app, |cx| cx.find("palette.query").is_some());
    app.input("rate limit zzz");
    app.executor()
        .advance_clock(std::time::Duration::from_millis(150));
    wait_until(&mut app, |cx| {
        cx.find(("palette.group", 0usize))
            .is_some_and(|e| e.label() == Some("Outline"))
            && cx.find(("palette.row", 1usize)).is_some_and(|e| {
                e.label()
                    .is_some_and(|l| l.starts_with("Outline: ") && l.contains("OUTLINE_API_KEY"))
            })
    });
    assert!(app.find("palette.empty").is_none());
    assert_eq!(warn_count(&mut app), 1);

    // The error row is non-selectable, so Enter keeps the palette open.
    app.press("enter");
    assert!(app.find("palette.query").is_some());

    // A second query in the same palette session shows healthy hits alongside the error row,
    // without posting a duplicate Activity warning.
    for _ in 0..4 {
        app.press("backspace");
    }
    app.executor()
        .advance_clock(std::time::Duration::from_millis(150));
    wait_until(&mut app, |cx| {
        (0..16usize).any(|i| {
            cx.find(("palette.row", i))
                .is_some_and(|e| e.label() == Some("API Rate Limits"))
        }) && (0..16usize).any(|i| {
            cx.find(("palette.row", i))
                .is_some_and(|e| e.label().is_some_and(|l| l.starts_with("Outline: ")))
        })
    });
    assert_eq!(warn_count(&mut app), 1);

    // Closing and reopening in Find Action starts a new palette session and warns once again.
    app.press("escape");
    wait_until(&mut app, |cx| cx.find("palette.query").is_none());
    app.update(|w, cx| actions::dispatch(w, cx, "action.find"));
    wait_until(&mut app, |cx| cx.find("palette.query").is_some());
    app.input("zzzznohit");
    app.executor()
        .advance_clock(std::time::Duration::from_millis(150));
    wait_until(&mut app, |cx| {
        (0..16usize).any(|i| {
            cx.find(("palette.group", i))
                .is_some_and(|e| e.label() == Some("Outline"))
        }) && (0..16usize).any(|i| {
            cx.find(("palette.row", i)).is_some_and(|e| {
                e.label()
                    .is_some_and(|l| l.starts_with("Outline: ") && l.contains("OUTLINE_API_KEY"))
            })
        })
    });
    assert!(app.find("palette.empty").is_none());
    assert_eq!(warn_count(&mut app), 2);
}

#[gpui_kit::test]
fn chat_composer_toggles_mcp_plugins_for_the_session(cx: &mut TestAppContext) {
    use detached_core::plugins::{self, Scope as PluginScope};

    let mut app = open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
        let bin = sb.path("bin");
        fs::create_dir(&bin).unwrap();
        fs::copy(
            detached_core::testutil::fake_mcp(),
            bin.join(format!("fake-mcp{}", std::env::consts::EXE_SUFFIX)),
        )
        .unwrap();
        let old = sb.state.env().path.clone();
        sb.state.env.write().unwrap().path =
            std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&old)))
                .unwrap()
                .into_string()
                .unwrap();
        for (id, name) in [("notes", "Notes"), ("docs", "Docs")] {
            let src = sb.path(&format!("src-{id}"));
            fs::create_dir(&src).unwrap();
            fs::write(
                src.join("plugin.toml"),
                format!(
                    "detached = 2\nid = \"{id}\"\nname = \"{name}\"\n[mcp]\nrun = [\"fake-mcp\"]\n"
                ),
            )
            .unwrap();
            let p = plugins::install(&sb.state, &src, &PluginScope::Global).unwrap();
            plugins::set_on(&sb.state, &p, true).unwrap();
            plugins::accept(&sb.state, &p).unwrap();
            // The session lists cached plugin tools at once and starts the rest in the background.
            plugins::mcp::list_tools(&sb.state, &p, &Default::default()).unwrap();
        }
    });

    let pick = |app: &mut TestApp, trigger: &'static str, label: &str| {
        if trigger == "pane.new" && app.find("pane.new").is_none() {
            app.click("sessions.row.main");
        }
        app.click(trigger);
        let n = app
            .update(|w, cx| {
                w.render_frame(cx);
                (0usize..32).find(|&n| {
                    w.try_find(("menu.item", n))
                        .is_some_and(|e| e.label() == Some(label))
                })
            })
            .unwrap_or_else(|| panic!("{label} not in {trigger} menu"));
        app.click(("menu.item", n));
    };
    pick(&mut app, "pane.new", "New chat in a repo…");
    if app.find("palette").is_some() {
        app.input("api");
        app.press("enter");
    }
    wait_until(&mut app, |cx| {
        cx.find("chat.plugins")
            .and_then(|e| e.description().map(str::to_owned))
            .as_deref()
            == Some("2")
    });

    // Toggle Notes off in the composer menu.
    pick(&mut app, "chat.plugins", "Notes");
    wait_until(&mut app, |cx| {
        cx.find("chat.plugins")
            .and_then(|e| e.description().map(str::to_owned))
            .as_deref()
            == Some("1/2")
    });

    // Next tools/list on the session excludes Notes and keeps Docs, and saves the selection.
    app.input("mcp");
    app.press("enter");
    let repo_path = app.sb.path("repos/api").display().to_string();
    let latest_tools = |cx: &mut gpui_kit::VisualTestContext| -> Option<Vec<String>> {
        let text = cx.update(|_, cx| {
            let chat = detached_app::chat::find(&repo_path, 0, cx)?;
            let chat = chat.read(cx);
            let s = chat.current()?.read(cx);
            if s.busy() {
                return None;
            }
            s.items.iter().rev().find_map(|i| match i {
                kernel::session::Item::Text(t) => Some(t.clone()),
                _ => None,
            })
        })?;
        let val: serde_json::Value = serde_json::from_str(&text).ok()?;
        Some(
            val["result"]["tools"]
                .as_array()?
                .iter()
                .filter_map(|t| t["name"].as_str().map(str::to_owned))
                .collect(),
        )
    };
    wait_until(&mut app, |cx| latest_tools(cx).is_some());
    let tools_off = latest_tools(&mut app).unwrap();
    assert!(
        !tools_off.contains(&"notes__read_item".into()),
        "{tools_off:?}"
    );
    assert!(
        tools_off.contains(&"docs__read_item".into()),
        "{tools_off:?}"
    );

    wait_until(&mut app, |cx| {
        cx.update(|_, cx| {
            detached_core::chat_index::index(kernel::core(cx))
                .values()
                .any(|e| {
                    e.home
                        .as_ref()
                        .is_some_and(|h| h.disabled_plugins.contains("notes"))
                })
        })
    });

    // Toggle Notes back on; the next tools/list includes Notes again.
    pick(&mut app, "chat.plugins", "Notes");
    wait_until(&mut app, |cx| {
        cx.find("chat.plugins")
            .and_then(|e| e.description().map(str::to_owned))
            .as_deref()
            == Some("2")
    });
    let prev_items = app.update(|_, cx| {
        detached_app::chat::find(&repo_path, 0, cx)
            .unwrap()
            .read(cx)
            .current()
            .unwrap()
            .read(cx)
            .items
            .len()
    });
    app.input("mcp");
    app.press("enter");
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| {
            detached_app::chat::find(&repo_path, 0, cx)
                .and_then(|chat| chat.read(cx).current().cloned())
                .is_some_and(|s| {
                    let s = s.read(cx);
                    !s.busy() && s.items.len() > prev_items
                })
        })
    });
    let tools_on = latest_tools(&mut app).unwrap();
    assert!(
        tools_on.contains(&"notes__read_item".into()),
        "{tools_on:?}"
    );
    assert!(tools_on.contains(&"docs__read_item".into()), "{tools_on:?}");
    assert!(!tools_on.contains(&"detached_tool".into()), "{tools_on:?}");

    // Narrowing into the 420-481px compact bar range folds Plugins into More without clipping Permissions.
    wait_until(&mut app, |cx| {
        cx.find("chat.model").is_some()
            && cx.find("chat.effort").is_some()
            && cx.find("chat.plugins").is_some()
    });
    app.simulate_resize(gpui_kit::size(gpui_kit::px(560.), gpui_kit::px(900.)));
    wait_until(&mut app, |cx| {
        cx.find("chat.model").is_some()
            && cx.find("chat.effort").is_some()
            && cx.find("chat.plugins").is_none()
    });
    let mode = app.find("chat.mode").unwrap().bounds();
    let more = app.find("chat.more").unwrap().bounds();
    assert!(
        mode.right() <= more.left() + gpui_kit::px(1.),
        "chat.mode clipped past more: {mode:?} vs {more:?}"
    );
    pick(&mut app, "chat.more", "Notes");
    app.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(900.)));
    wait_until(&mut app, |cx| {
        cx.find("chat.plugins")
            .and_then(|e| e.description().map(str::to_owned))
            .as_deref()
            == Some("1/2")
    });
}

#[gpui_kit::test]
fn plugin_settings_edit_persist_and_reach_command_env(cx: &mut TestAppContext) {
    use detached_core::plugins::{self, Cmd, Scope, SettingValue};
    use detached_core::state::Cancel;
    use std::collections::BTreeMap;

    let mut app = open_app_with(cx, |sb| {
        fixture(sb);
        let plugin = sb.path("configurable");
        fs::create_dir(&plugin).unwrap();
        fs::write(
            plugin.join("plugin.toml"),
            r#"detached = 2
id = "configurable"
name = "Configurable"

[[settings]]
key = "query"
title = "Default query"
kind = "string"
default = "open"

[[settings]]
key = "strict"
title = "Strict mode"
kind = "bool"
default = false

[[settings]]
key = "format"
title = "Output format"
kind = "enum"
options = ["compact", "json"]
default = "compact"

[[tabs]]
id = "env"
title = "Env"
source = ["pg-dev", "env", "--values"]
"#,
        )
        .unwrap();
        let installed = plugins::install(&sb.state, &plugin, &Scope::Global).unwrap();
        plugins::set_on(&sb.state, &installed, true).unwrap();
        plugins::accept(&sb.state, &installed).unwrap();
        // Also install in the workspace scope to verify scoped control IDs and toggle state.
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let ws_installed = plugins::install(&sb.state, &plugin, &Scope::Workspace(ws)).unwrap();
        plugins::set_on(&sb.state, &ws_installed, true).unwrap();
        plugins::accept(&sb.state, &ws_installed).unwrap();
    });

    app.update(|_, cx| detached_app::settings::open(cx, "plugins"));
    wait_until(&mut app, |cx| {
        cx.find("plugins.setting.global.configurable.query")
            .is_some()
            && cx
                .find("plugins.setting.global.configurable.strict")
                .is_some()
            && cx
                .find("plugins.setting.global.configurable.format")
                .is_some()
            && cx
                .find("plugins.setting.workspace.configurable.strict")
                .is_some()
    });
    assert_eq!(
        app.find("plugins.setting.global.configurable.strict")
            .unwrap()
            .checked(),
        Some(false)
    );
    assert_eq!(
        app.find("plugins.setting.workspace.configurable.strict")
            .unwrap()
            .checked(),
        Some(false)
    );

    app.click("plugins.setting.global.configurable.strict");
    wait_until(&mut app, |cx| {
        cx.find("plugins.setting.global.configurable.strict")
            .is_some_and(|e| e.checked() == Some(true))
            && cx
                .find("plugins.setting.workspace.configurable.strict")
                .is_some_and(|e| e.checked() == Some(false))
    });

    app.click("plugins.setting.global.configurable.format");
    wait_until(&mut app, |cx| cx.find("option:json").is_some());
    app.click("option:json");

    app.click("plugins.setting.global.configurable.query");
    app.input(" status:active");
    app.press("enter");

    let persisted = |state: &detached_core::state::AppState| {
        plugins::list(state, None)
            .ok()
            .and_then(|all| {
                all.into_iter()
                    .find(|p| p.scope == Scope::Global && p.manifest.id == "configurable")
            })
            .is_some_and(|p| {
                p.settings.get("strict") == Some(&SettingValue::Bool(true))
                    && p.settings.get("format") == Some(&SettingValue::String("json".into()))
                    && p.settings
                        .get("query")
                        .is_some_and(|v| v.as_str().contains("status:active"))
            })
    };
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| persisted(kernel::core(cx)))
    });

    // Close and reopen Settings to prove all persisted values reload into the controls.
    app.update(|_, cx| detached_app::settings::close(cx));
    app.update(|_, cx| detached_app::settings::open(cx, "plugins"));
    wait_until(&mut app, |cx| {
        cx.find("plugins.setting.global.configurable.strict")
            .is_some_and(|e| e.checked() == Some(true))
            && cx
                .find("plugins.setting.workspace.configurable.strict")
                .is_some_and(|e| e.checked() == Some(false))
            && cx
                .find("plugins.setting.global.configurable.format")
                .is_some_and(|e| e.value() == Some("json"))
            && cx
                .find("plugins.setting.global.configurable.query")
                .is_some_and(|e| e.value().is_some_and(|v| v.contains("status:active")))
    });

    let core = app.update(|_, cx| kernel::core(cx).clone());
    // Also reload settings.json from disk to prove the edits persisted across restarts.
    let disk = detached_core::state::AppState::new(
        app.sb.state.config_dir.clone(),
        detached_core::settings::Settings::load(&app.sb.state.config_dir),
        app.sb.state.env(),
        app.sb.state.tokens.clone(),
    );
    assert!(persisted(&disk));

    let p = plugins::active(&core, None, "configurable").unwrap();
    let out = plugins::execute(
        &core,
        &p,
        Cmd::Source("env"),
        app.sb.dir.path(),
        None,
        &Cancel::default(),
    )
    .unwrap()
    .success()
    .unwrap();
    let envs: BTreeMap<String, String> = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        envs.get("PLUGIN_OPT_STRICT").map(String::as_str),
        Some("true")
    );
    assert_eq!(
        envs.get("PLUGIN_OPT_FORMAT").map(String::as_str),
        Some("json")
    );
    assert!(
        envs.get("PLUGIN_OPT_QUERY")
            .is_some_and(|v| v.contains("status:active")),
        "{:?}",
        envs.get("PLUGIN_OPT_QUERY")
    );
}

#[gpui_kit::test]
fn empty_plugin_sections_collapse_and_tab_uses_dense_rows_and_copy_icon(cx: &mut TestAppContext) {
    use gpui_kit::base::test_support::texts;
    use gpui_kit::px;
    use std::time::Duration;

    let mut app = open_app_with(cx, fixture);
    app.update(|_, cx| detached_app::settings::open(cx, "plugins"));
    wait_until(&mut app, |cx| {
        cx.find("plugins.section.global").is_some()
            && cx.find("plugins.section.workspace").is_some()
    });

    // Empty Global and Workspace sections collapse to single-line headers with inline Add buttons.
    for (section_id, add_id, git_id, dev_id) in [
        (
            "plugins.section.global",
            "plugins.add.global",
            "plugins.addGit.global",
            "plugins.add_dev.global",
        ),
        (
            "plugins.section.workspace",
            "plugins.add.workspace",
            "plugins.addGit.workspace",
            "plugins.add_dev.workspace",
        ),
    ] {
        let sec = app.find(section_id).unwrap().bounds();
        assert!(
            sec.size.height < px(44.),
            "empty {section_id} should collapse to one line: {sec:?}"
        );
        for btn_id in [add_id, git_id, dev_id] {
            let btn = app.find(btn_id).unwrap().bounds();
            assert!(
                btn.top() >= sec.top() - px(1.) && btn.bottom() <= sec.bottom() + px(1.),
                "{btn_id} should sit inside {section_id} header: {btn:?} vs {sec:?}"
            );
        }
    }
    app.update(|w, cx| w.hover("plugins.add.global", cx));
    settle(&app);
    app.executor().advance_clock(Duration::from_secs(1));
    settle(&app);
    app.update(|w, cx| {
        w.render_frame(cx);
        let visible: Vec<_> = texts(w)
            .into_iter()
            .filter(|t| t.visible())
            .map(|t| t.text().to_string())
            .collect();
        assert!(
            visible
                .iter()
                .any(|t| t.contains("Add a plugin from a folder")),
            "Add button tooltip should explain action; got {visible:?}"
        );
    });

    // Install a plugin: the Add button stays in the section header above the installed row.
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
    let add_bounds = app.find("plugins.add.global").unwrap().bounds();
    let disable_bounds = app.find("plugins.disable.local-postgres").unwrap().bounds();
    assert!(
        add_bounds.bottom() <= disable_bounds.top(),
        "Add button should stay in the section header above plugin rows: {add_bounds:?} vs {disable_bounds:?}"
    );
    app.update(|_, cx| detached_app::settings::close(cx));

    // Open the table tab: copy is a compact icon with tooltip and rows are dense.
    wait_until(&mut app, |cx| {
        cx.find("rail.plugin.local-postgres.databases").is_some()
    });
    app.click("rail.plugin.local-postgres.databases");
    wait_until(&mut app, |cx| cx.find("plugin.row.0").is_some());

    let copy = app.find("plugin.row.copy").unwrap().bounds();
    assert!(
        copy.size.width <= px(40.),
        "plugin.row.copy should be a compact icon button: {copy:?}"
    );
    let row0 = app.find("plugin.row.0").unwrap().bounds();
    assert!(
        row0.size.height <= px(30.),
        "plugin table row should be dense: {row0:?}"
    );

    // Hovering a row shows its full label in the tooltip.
    app.update(|w, cx| w.hover("plugin.row.0", cx));
    settle(&app);
    app.executor().advance_clock(Duration::from_secs(1));
    settle(&app);
    app.update(|w, cx| {
        w.render_frame(cx);
        let visible: Vec<_> = texts(w)
            .into_iter()
            .filter(|t| t.visible())
            .map(|t| t.text().to_string())
            .collect();
        assert!(
            visible
                .iter()
                .any(|t| t.contains("Database first · Owner first")),
            "row tooltip must carry full row label; got {visible:?}"
        );
    });

    // Selecting row 0 updates the copy icon tooltip to include the row text.
    app.click("plugin.row.0");
    app.update(|w, cx| w.hover("plugin.row.copy", cx));
    settle(&app);
    app.executor().advance_clock(Duration::from_secs(1));
    settle(&app);
    app.update(|w, cx| {
        w.render_frame(cx);
        let visible: Vec<_> = texts(w)
            .into_iter()
            .filter(|t| t.visible())
            .map(|t| t.text().to_string())
            .collect();
        assert!(
            visible
                .iter()
                .any(|t| t.contains("Copy selected row: Database first · Owner first")),
            "copy icon tooltip should describe selected row; got {visible:?}"
        );
    });
}

#[gpui_kit::test]
fn broken_plugin_offers_remove_and_open_only_and_keyless_catalog_is_muted(cx: &mut TestAppContext) {
    use kernel::plugins::CatalogSource;

    let mut app = open_app_with(cx, |sb| {
        repo(sb, "api");
        let plugins = sb.path("config/plugins");
        fs::create_dir_all(plugins.join("claude")).unwrap();
        fs::write(plugins.join("claude/junk.txt"), "not a plugin").unwrap();
        fs::create_dir_all(plugins.join("broken-plug")).unwrap();
        fs::write(plugins.join("broken-plug/plugin.toml"), "not valid toml =").unwrap();
    });
    app.update(|_, cx| {
        cx.set_global(CatalogSource {
            url: String::new(),
            key: String::new(),
        });
    });

    app.update(|_, cx| detached_app::settings::open(cx, "plugins"));
    wait_until(&mut app, |cx| {
        cx.find("plugins.remove.broken-plug").is_some()
    });
    assert!(app.find("plugins.remove.claude").is_none());
    assert!(app.find("plugins.folder.broken-plug").is_some());
    assert!(app.find("plugins.update.broken-plug").is_none());
    assert!(app.find("plugins.logs.broken-plug").is_none());
    assert!(app.find("plugins.enable.broken-plug").is_none());
    assert!(app.find("plugins.disable.broken-plug").is_none());

    app.click("plugins.catalog.browse");
    wait_until(&mut app, |cx| {
        cx.find("plugins.catalog.unavailable").is_some_and(|e| {
            e.label() == Some("The plugins catalog is not available in this build")
        })
    });
    assert!(app.find("plugins.catalog.error").is_none());
}

#[gpui_kit::test]
fn a_broken_plugin_with_a_source_keeps_its_update_actions(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        repo(sb, "api");
        let plugins = sb.path("config/plugins");
        for id in ["from-git", "from-folder", "by-hand"] {
            fs::create_dir_all(plugins.join(id)).unwrap();
            fs::write(plugins.join(id).join("plugin.toml"), "not valid toml =").unwrap();
        }
        let git = json!({"url": "https://example.invalid/p.git", "rev": "v1", "commit": "abc"});
        let global = json!({"from-git": {"source": git}, "from-folder": {"source": "/src/p"}});
        sb.state
            .set_block(detached_core::plugins::BLOCK, json!({ "global": global }))
            .unwrap();
    });
    app.update(|_, cx| detached_app::settings::open(cx, "plugins"));
    wait_until(&mut app, |cx| cx.find("plugins.remove.by-hand").is_some());
    assert!(app.find("plugins.check.from-git").is_some());
    assert!(app.find("plugins.update.from-folder").is_some());
    assert!(app.find("plugins.update.by-hand").is_none());
    assert!(app.find("plugins.disable.from-git").is_none());
}

#[gpui_kit::test]
fn first_consent_lists_requested_secrets_skills_and_playbooks(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        repo(sb, "api");
        let full = sb.path("full-plugin");
        fs::create_dir_all(full.join("skills/triage")).unwrap();
        fs::create_dir_all(full.join("playbooks")).unwrap();
        fs::write(
            full.join("plugin.toml"),
            r#"detached = 2
id = "full-plugin"
name = "Full Plugin"

[mcp]
run = ["python3", "{plugin_dir}/srv.py"]

[[secrets]]
name = "API_TOKEN"
title = "API token"
required = true

[[secrets]]
name = "API_URL"
title = "API URL"
default = "https://api.example"
"#,
        )
        .unwrap();
        fs::write(full.join("srv.py"), "").unwrap();
        fs::write(
            full.join("skills/triage/SKILL.md"),
            "---\nname: triage\ndescription: \"Triage\"\n---\n",
        )
        .unwrap();
        fs::write(full.join("playbooks/incident.md"), "# Incident\n").unwrap();

        let docs_only = sb.path("docs-only");
        fs::create_dir_all(docs_only.join("skills/guide")).unwrap();
        fs::create_dir_all(docs_only.join("playbooks")).unwrap();
        fs::write(
            docs_only.join("plugin.toml"),
            "detached = 2\nid = \"docs-only\"\nname = \"Docs Only\"\n",
        )
        .unwrap();
        fs::write(
            docs_only.join("skills/guide/SKILL.md"),
            "---\nname: guide\ndescription: \"Guide\"\n---\n",
        )
        .unwrap();
        fs::write(docs_only.join("playbooks/release.md"), "# Release\n").unwrap();
    });

    app.update(|_, cx| detached_app::settings::open(cx, "plugins"));
    wait_until(&mut app, |cx| cx.find("plugins.add.global").is_some());

    let full = app.sb.path("full-plugin");
    app.click("plugins.add.global");
    wait_until(&mut app, |_| cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(move |_| Some(vec![full]));
    wait_until(&mut app, |_| cx.has_pending_prompt());
    let (title, detail) = cx.pending_prompt().unwrap();
    assert_eq!(title, "Allow Full Plugin to run code?");
    assert!(
        detail.contains("Secrets:\nAPI_TOKEN (required)\nAPI_URL (default: https://api.example)"),
        "{detail}"
    );
    assert!(
        detail.contains("Skills:\nskills/triage/SKILL.md"),
        "{detail}"
    );
    assert!(
        detail.contains("Playbooks:\nplaybooks/incident.md"),
        "{detail}"
    );
    app.simulate_prompt_answer("Cancel");
    wait_until(&mut app, |cx| {
        cx.find("plugins.review.full-plugin")
            .is_some_and(|b| b.disabled().is_none())
            && cx
                .find("plugins.add.global")
                .is_some_and(|b| b.disabled().is_none())
    });

    let docs_only = app.sb.path("docs-only");
    app.click("plugins.add.global");
    wait_until(&mut app, |_| cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(move |_| Some(vec![docs_only]));
    wait_until(&mut app, |_| cx.has_pending_prompt());
    let (title, detail) = cx.pending_prompt().unwrap();
    assert_eq!(title, "Allow Docs Only's skills and playbooks?");
    assert!(
        detail.contains("Skills:\nskills/guide/SKILL.md"),
        "{detail}"
    );
    assert!(
        detail.contains("Playbooks:\nplaybooks/release.md"),
        "{detail}"
    );
    app.simulate_prompt_answer("Cancel");
    wait_until(&mut app, |cx| {
        cx.find("plugins.review.docs-only")
            .is_some_and(|b| b.disabled().is_none())
    });
}
