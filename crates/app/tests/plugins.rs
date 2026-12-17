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
    app.update(|_, cx| detached_app::settings::open(cx, "plugins"));
    wait_until(app, |app| {
        app.find("plugins.disable.local-postgres").is_some()
    });
    app.click("plugins.disable.local-postgres");
    wait_until(app, |app| {
        cx.has_pending_prompt() || app.find("plugins.enable.local-postgres").is_some()
    });
    assert!(!cx.has_pending_prompt());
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
        fs::read_to_string(&dbs).unwrap() == "[]" && app.find("plugin.row.0").is_none()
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
}
