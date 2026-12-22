//! The Settings layer: App, Workspace, and Projects scopes and pages.

use std::time::Duration;

use crate::common::*;
use detached_app::settings::{self, Group};
use detached_core::os::KeepAwake;
use gpui_kit::base::TestSupportExt;
use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AppContext, Context, InteractiveElement, IntoElement, ParentElement, Render, TestAppContext,
    VisualTestContext, Window, div, point, px,
};

struct Stub;

impl Render for Stub {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().id("stub").test_support().child("Stub")
    }
}

#[gpui_kit::test]
fn keep_awake_defaults_to_auto_and_saves_each_mode(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.update(|_, cx| settings::open(cx, "agents"));
    let keep_awake = gpui_kit::ElementId::from("agents.keepAwake");
    let picked = |app: &mut VisualTestContext, index: usize| {
        app.update(|w, cx| {
            w.render_frame(cx);
            w.find_all(index)
                .into_iter()
                .any(|e| e.path().contains(&keep_awake) && e.checked() == Some(true))
        })
    };
    assert!(picked(app, 0));
    let dir = app.sb.state.config_dir.clone();
    for (index, mode) in [
        (1usize, KeepAwake::On),
        (2, KeepAwake::Off),
        (0, KeepAwake::Auto),
    ] {
        app.update(|w, cx| w.within("agents.keepAwake").click(index, cx));
        wait_until(app, |app| picked(app, index));
        assert_eq!(
            KeepAwake::read(&detached_core::settings::Settings::load(&dir)),
            mode
        );
    }
}

#[gpui_kit::test]
fn background_needs_you_alerts_can_be_turned_off(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.update(|_, cx| settings::open(cx, "appearance"));
    app.click("settings.waitingAlerts");
    app.update(|_, cx| kernel::ui_state::flush(cx));
    let (saved, problem) = kernel::ui_state::load(&app.sb.state.config_dir);
    assert!(problem.is_none());
    app.update(|_, cx| {
        kernel::ui_state::install(saved, cx);
        assert_eq!(
            kernel::ui_state::get::<bool>("waiting.desktopAlerts", cx),
            Some(false)
        );
    });
}

fn nav(cx: &mut TestApp) -> Vec<String> {
    cx.update(|w, _| {
        let all = w.within("settings.nav").elements();
        all.iter()
            .filter_map(|e| e.label().map(String::from))
            .collect()
    })
}

#[gpui_kit::test]
fn dragging_settings_navigation_keeps_its_width_when_reopened(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    cx.update(|_, cx| settings::open(cx, "appearance"));
    let body = cx.find("settings.body").unwrap().bounds();
    let row = cx.find("settings.nav.appearance").unwrap().bounds();
    let grip = cx.find("grip.settings.nav").unwrap().bounds().center();
    cx.update(|w, cx| w.drag(grip, grip + point(px(80.), px(0.)), cx));
    settle(cx);
    let resized = cx.find("settings.body").unwrap().bounds();
    let resized_row = cx.find("settings.nav.appearance").unwrap().bounds();
    assert_eq!(resized.left(), body.left() + px(80.));
    assert_eq!(resized_row.size.width, row.size.width + px(80.));
    cx.press("escape");
    assert!(cx.find("settings.body").is_none());
    cx.update(|_, cx| kernel::ui_state::flush(cx));
    let (saved, problem) = kernel::ui_state::load(&cx.sb.state.config_dir);
    assert!(problem.is_none());
    cx.update(|_, cx| {
        kernel::ui_state::install(saved, cx);
        settings::open(cx, "appearance");
    });
    assert_eq!(cx.find("settings.body").unwrap().bounds(), resized);
    assert_eq!(
        cx.find("settings.nav.appearance").unwrap().bounds(),
        resized_row
    );
}

#[gpui_kit::test]
fn each_page_opens_by_its_id(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let pages = [
        ("accounts", "settings.accounts"),
        ("git", "settings.git"),
        ("appearance", "settings.appearance"),
        ("keymap", "settings.keymap"),
        ("updates", "settings.updates"),
        ("chat", "settings.chat"),
        ("remote", "settings.remote"),
        ("cli", "settings.cli"),
        ("workspace", "settings.workspace"),
        ("files", "settings.files"),
        ("plugins", "settings.plugins"),
    ];
    for (id, page) in pages {
        cx.update(|_, cx| settings::open(cx, id));
        settle(cx);
        let tab = cx.find(format!("settings.nav.{id}")).unwrap();
        assert_eq!(tab.selected(), Some(true), "{id}");
        assert!(cx.find(page).unwrap().visible(), "{id}");
    }
}

#[gpui_kit::test]
fn host_update_and_restart_each_require_confirmation(cx: &mut TestAppContext) {
    use std::sync::{Arc, Mutex};

    use detached_core::error::{Error, Result};
    use detached_core::state::Cancel;
    use detached_core::update::Install;
    use detached_core::update::testutil::{Server, keys};
    use kernel::update::{HostInstaller, Update, serve_host};

    struct Installer(Arc<Mutex<Vec<String>>>);

    impl HostInstaller for Installer {
        fn install(&self, version: &str, _: &Cancel) -> Result<()> {
            self.0.lock().unwrap().push(version.into());
            Err(Error::Other(
                "Fake package manager refused the update".into(),
            ))
        }

        fn restart(&self) -> Result<()> {
            self.0.lock().unwrap().push("restart".into());
            Ok(())
        }
    }

    let (key, sign) = keys();
    let server = Server::start(&sign, "9.9.9", b"deb", &sign(b"deb"));
    let calls = Arc::new(Mutex::new(Vec::new()));
    let app = &mut open_app(cx);
    app.update(|_, cx| {
        Update::global(cx).update(cx, |update, _| {
            update.install = Some(Install::Deb);
            update.feed.base = server.base.clone();
            update.feed.key = key;
        });
        serve_host(Installer(calls.clone()), cx);
        settings::open(cx, "updates");
    });
    wait_until(app, |cx| cx.find("settings.hostUpdate.install").is_some());
    app.click("settings.hostUpdate.install");
    assert!(app.find("settings.hostUpdate.accept").is_some());
    app.click("settings.hostUpdate.cancel");
    assert!(calls.lock().unwrap().is_empty());
    assert!(app.find("settings.hostUpdate.accept").is_none());

    app.click("settings.hostUpdate.install");
    app.click("settings.hostUpdate.accept");
    wait_until(app, |cx| {
        cx.find("settings.hostUpdate.state")
            .is_some_and(|state| state.label() == Some("Fake package manager refused the update"))
    });
    assert_eq!(*calls.lock().unwrap(), ["9.9.9"]);

    app.click("settings.hostUpdate.restart");
    app.click("settings.hostUpdate.cancel");
    assert_eq!(*calls.lock().unwrap(), ["9.9.9"]);
    app.click("settings.hostUpdate.restart");
    app.click("settings.hostUpdate.accept");
    wait_until(app, |_| calls.lock().unwrap().len() == 2);
    assert_eq!(*calls.lock().unwrap(), ["9.9.9", "restart"]);
}

#[gpui_kit::test]
fn the_pages_list_by_group_and_a_registered_one_shows_in_its_own(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    cx.update(|_, cx| {
        settings::register_page(cx, "stub", "Stub", Group::Tools, |_, cx| {
            cx.new(|_| Stub).into()
        })
    });
    cx.press("secondary-,");
    let groups = [
        "General",
        "Appearance",
        "Keymap",
        "Updates",
        "Files",
        "Help",
        "Agents & chat",
        "Agents",
        "Chat",
        "Usage",
        "Git & accounts",
        "Accounts",
        "Git",
        "Devices & tools",
        "Remote",
        "Command line",
        "Env profiles",
        "Plugins",
        "Stub",
        "Workspace & projects",
        "Workspace settings",
    ];
    assert_eq!(nav(cx), groups);
    assert!(cx.find("stub").is_none());
    cx.click("settings.nav.stub");
    assert!(cx.find("stub").unwrap().visible());
}

#[gpui_kit::test]
fn hidden_names_round_trip_through_the_files_page(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    cx.update(|_, cx| settings::open(cx, "files"));
    settle(cx);
    cx.click("files.hidden.input");
    cx.input(".claude");
    cx.click("files.hidden.add");
    wait_until(cx, |cx| cx.find("files.hidden.remove.0").is_some());
    let dir = cx.sb.state.config_dir.clone();
    let hidden = || {
        detached_core::settings::Settings::load(&dir)
            .block::<detached_core::git::files::TreeSettings>("files")
            .unwrap()
            .hidden
    };
    assert_eq!(hidden(), [".claude"]);
    cx.click("files.hidden.input");
    cx.input("[z-a]");
    cx.click("files.hidden.add");
    let error = cx
        .find("files.hidden.error")
        .and_then(|e| e.label().map(String::from));
    assert!(error.is_some_and(|e| e.contains("[z-a]")));
    settle(cx);
    assert_eq!(hidden(), [".claude"]);
    cx.click("files.hidden.input");
    cx.press("secondary-a");
    cx.input(".claude");
    cx.click("files.hidden.add");
    assert!(cx.find("files.hidden.error").is_none());
    cx.press("escape");
    cx.update(|_, cx| settings::open(cx, "files"));
    wait_until(cx, |cx| cx.find("files.hidden.remove.0").is_some());
    cx.click("files.hidden.remove.0");
    wait_until(cx, |cx| cx.find("files.hidden.remove.0").is_none());
    assert!(hidden().is_empty());
}

#[gpui_kit::test]
fn file_nesting_rules_can_be_added_edited_and_removed(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    cx.update(|_, cx| settings::open(cx, "files"));
    cx.click("files.nesting.pattern");
    cx.input(".bundle");
    cx.click("files.nesting.children");
    cx.input(".bundle.map, .min.bundle");
    cx.click("files.nesting.save");
    wait_until(cx, |cx| {
        cx.settings(|s| {
            s.file_nesting
                .get(".bundle")
                .is_some_and(|kids| kids == &[".bundle.map", ".min.bundle"])
        })
    });
    // The write's end clears the form; an Edit before it would be cleared too.
    let idle = |cx: &mut VisualTestContext| {
        cx.find("files.nesting.save")
            .is_some_and(|e| e.disabled() != Some(true))
    };
    wait_until(cx, idle);
    cx.click(("files.nesting.edit", 0usize));
    cx.click("files.nesting.children");
    cx.press("secondary-a");
    cx.input(".map");
    cx.click("files.nesting.save");
    wait_until(cx, |cx| {
        cx.settings(|s| {
            s.file_nesting
                .get(".bundle")
                .is_some_and(|kids| kids == &[".map"])
        })
    });
    wait_until(cx, idle);
    cx.click(("files.nesting.remove", 0usize));
    wait_until(cx, |cx| cx.settings(|s| s.file_nesting.is_empty()));
}

#[gpui_kit::test]
fn sharing_can_pick_a_workspaces_own_remote_and_include_forks(cx: &mut TestAppContext) {
    use detached_core::council::marks::{self, Council, Mark};
    use gpui_kit::{ScrollDelta, point, px};

    let cx = &mut open_app_with(cx, |sb| {
        let repo = sb.path("repos/r");
        std::fs::create_dir(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        sb.git(&repo, &["remote", "add", "origin", "../origin"]);
        sb.git(&repo, &["remote", "add", "upstream", "../upstream"]);
        marks::change(&sb.state, |p| {
            p.workspaces.push(Mark {
                name: "Default".into(),
                ..Mark::default()
            });
        })
        .unwrap();
    });
    let repo = cx.sb.path("repos/r").display().to_string();
    cx.workspace(|w, cx| w.set_current(Some(repo), cx));
    cx.update(|_, cx| settings::open(cx, "sharing"));
    wait_until(cx, |cx| cx.find("sharing.local").is_some());
    cx.update(|w, cx| {
        w.scroll(
            "settings.body",
            ScrollDelta::Pixels(point(px(0.), px(-200.))),
            cx,
        )
    });
    cx.click("sharing.marks.workspace.Default.remote");
    let upstream = (0usize..4)
        .find(|&n| {
            cx.find(("menu.item", n))
                .is_some_and(|e| e.label() == Some("upstream"))
        })
        .unwrap();
    cx.click(("menu.item", upstream));
    wait_until(cx, |cx| {
        cx.settings(|s| {
            s.block::<Council>(marks::BLOCK)
                .and_then(|c| c.workspaces.into_iter().next())
                .is_some_and(|w| w.remote.as_deref() == Some("upstream"))
        })
    });
    // The snapshot shows the remote before the page's write ends, and a busy page drops the click.
    wait_until(cx, |cx| {
        cx.find("sharing.marks.workspace.Default.forks")
            .is_some_and(|e| e.disabled() != Some(true))
    });
    cx.click("sharing.marks.workspace.Default.forks");
    wait_until(cx, |cx| {
        cx.settings(|s| {
            s.block::<Council>(marks::BLOCK)
                .is_some_and(|c| c.workspaces.first().is_some_and(|w| w.forks))
        })
    });
}

#[gpui_kit::test]
fn bad_config_files_have_notices_and_bad_keymaps_stay_in_place(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let dir = &sb.state.config_dir;
        std::fs::write(dir.join("settings.json"), "{bad settings").unwrap();
        std::fs::write(dir.join("ui.json"), "{bad ui").unwrap();
        std::fs::write(dir.join("keymap.json"), r#"{"panel.panels": 7}"#).unwrap();
    });
    let dir = cx.sb.state.config_dir.clone();
    let files = ["settings.json.bad", "ui.json.bad", "keymap.json"];
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            let activity = kernel::activity::Activity::global(cx);
            files.iter().all(|file| {
                activity
                    .read(cx)
                    .notices
                    .iter()
                    .any(|n| n.reveal.as_deref() == Some(dir.join(file).as_path()))
            })
        })
    });
    for (file, contents) in
        files
            .into_iter()
            .zip(["{bad settings", "{bad ui", r#"{"panel.panels": 7}"#])
    {
        assert_eq!(std::fs::read_to_string(dir.join(file)).unwrap(), contents);
    }
}

#[gpui_kit::test]
fn removing_a_council_identity_asks_first(cx: &mut TestAppContext) {
    use detached_core::council::marks::{self, Council};

    let cx = &mut open_app_with(cx, |sb| {
        marks::change(&sb.state, |p| p.identities.push("me@example.com".into())).unwrap();
    });
    cx.update(|_, cx| settings::open(cx, "sharing"));
    settle(cx);
    cx.click(("sharing.identities.remove", 0usize));
    cx.click(("sharing.identities.cancel", 0usize));
    assert!(cx.find(("sharing.identities.confirm", 0usize)).is_none());
    cx.click(("sharing.identities.remove", 0usize));
    cx.click(("sharing.identities.confirm", 0usize));
    wait_until(cx, |cx| {
        cx.settings(|s| {
            s.block::<Council>(marks::BLOCK)
                .is_some_and(|c| c.identities.is_empty())
        })
    });
}

#[gpui_kit::test]
fn the_files_page_edits_the_selected_hosts_rules(cx: &mut TestAppContext) {
    use detached_core::api;
    use detached_core::git::files::TreeSettings;
    use detached_core::settings::Settings;
    use kernel::remote::{LinkState, Remote};
    use std::sync::Arc;

    let host = cx.new_app();
    let sb = Sandbox::new();
    let dir = sb.state.config_dir.clone();
    let repo = repo(&sb, "host");
    let (workspace, _) = api::add_folder_in(&sb.state, None, repo.display().to_string()).unwrap();
    let Sandbox {
        dir: _host_dir,
        state,
    } = sb;
    host.update(|cx| kernel::init(Arc::new(state), cx));

    let cx = &mut open_app(cx);
    let remote = host
        .read(|server| cx.update(|_, cx| Remote::loopback("home".into(), workspace, server, cx)));
    wait_until(cx, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let scope = cx.update(|_, cx| remote.read(cx).scope().id().clone());
    cx.workspace(|w, cx| w.switch_scope(&scope, cx));
    cx.update(|_, cx| settings::open(cx, "files"));

    cx.click("files.hidden.input");
    cx.input("*.host");
    cx.click("files.hidden.add");
    wait_until(cx, |cx| cx.find("files.hidden.remove.0").is_some());
    settle(cx);
    cx.click("files.nesting.pattern");
    cx.input(".js");
    cx.click("files.nesting.children");
    cx.input(".js.map");
    cx.click("files.nesting.save");
    wait_until(cx, |cx| cx.find(("files.nesting.remove", 0usize)).is_some());

    let saved = Settings::load(&dir);
    assert_eq!(
        saved.block::<TreeSettings>("files").unwrap().hidden,
        ["*.host"]
    );
    assert_eq!(saved.file_nesting[".js"], [".js.map"]);
    let local = Settings::load(&cx.sb.state.config_dir);
    assert!(local.block::<TreeSettings>("files").is_none());
    assert!(local.file_nesting.is_empty());

    cx.click("files.hidden.remove.0");
    wait_until(cx, |cx| cx.find("files.hidden.remove.0").is_none());
    assert!(
        Settings::load(&dir)
            .block::<TreeSettings>("files")
            .unwrap()
            .hidden
            .is_empty()
    );
}

#[gpui_kit::test]
fn env_profiles_follow_the_selected_machine(cx: &mut TestAppContext) {
    use detached_core::{api, secrets};
    use kernel::remote::{LinkState, Remote};
    use std::sync::Arc;

    let host = cx.new_app();
    let sb = Sandbox::new();
    let repo = repo(&sb, "host");
    let (workspace, _) = api::add_folder_in(&sb.state, None, repo.display().to_string()).unwrap();
    secrets::save(
        &sb.state,
        "host-dev",
        &[("TOKEN".into(), "host-secret".into())],
    )
    .unwrap();
    let Sandbox {
        dir: _host_dir,
        state,
    } = sb;
    let core = Arc::new(state);
    host.update(|cx| kernel::init(core.clone(), cx));

    let cx = &mut open_app(cx);
    let remote = host
        .read(|server| cx.update(|_, cx| Remote::loopback("home".into(), workspace, server, cx)));
    wait_until(cx, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let scope = cx.update(|_, cx| remote.read(cx).scope().id().clone());
    cx.update(|_, cx| settings::open(cx, "env"));
    assert!(cx.find("env.profile.host-dev").is_none());
    cx.workspace(|w, cx| w.switch_scope(&scope, cx));
    wait_until(cx, |cx| cx.find("env.profile.host-dev").is_some());

    cx.click("env.new");
    cx.click("env.name");
    cx.input("remote-dev");
    cx.click("env.var.0.name");
    cx.input("PORT");
    cx.click("env.var.0.value");
    cx.input("9100");
    cx.click("env.save");
    wait_until(cx, |cx| cx.find("env.profile.remote-dev").is_some());
    assert_eq!(
        secrets::values(&core, "remote-dev").unwrap(),
        [("PORT".into(), "9100".into())]
    );
    let local = cx.update(|_, cx| kernel::workspace::Workspace::get(cx).local_id().clone());
    cx.workspace(|w, cx| w.switch_scope(&local, cx));
    wait_until(cx, |cx| cx.find("env.profile.remote-dev").is_none());
    assert!(cx.find("env.profile.host-dev").is_none());
}

#[gpui_kit::test]
fn chat_settings_keeps_mode_row_height_and_puts_save_error_below_header(cx: &mut TestAppContext) {
    use gpui_kit::size;

    let cx = &mut open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        sb.state.change_text_size(|_| 130).unwrap();
    });
    cx.simulate_resize(size(px(900.), px(860.)));
    cx.update(|_, cx| settings::open(cx, "chat"));
    wait_until(cx, |cx| cx.find("chat.defaults.claude.mode.row").is_some());

    let default_row = cx.find("chat.defaults.claude.mode.row").unwrap();
    assert!(
        default_row.description().is_some_and(|d| !d.is_empty()),
        "Provider default supplies a 1-line fallback description"
    );
    let default_h = default_row.bounds().size.height;
    let save_before = cx.find("chat.defaults.save").unwrap().bounds();

    cx.click("chat.defaults.claude.mode");
    cx.click("option:Plan");
    let plan_h = cx
        .find("chat.defaults.claude.mode.row")
        .unwrap()
        .bounds()
        .size
        .height;
    assert_eq!(
        plan_h, default_h,
        "switching from Provider default to Plan does not jump row height"
    );

    let settings_file = cx.sb.state.config_dir.join("settings.json");
    let _ = std::fs::remove_file(&settings_file);
    std::fs::create_dir(&settings_file).unwrap();
    cx.click("chat.defaults.save");
    wait_until(cx, |cx| cx.find("chat.defaults.error").is_some());
    let page = cx.find("settings.chat").unwrap().bounds();
    let save_after = cx.find("chat.defaults.save").unwrap().bounds();
    let err = cx.find("chat.defaults.error").unwrap().bounds();
    assert_eq!(
        save_after.left(),
        save_before.left(),
        "Save button stays in place when error renders"
    );
    assert!(
        save_after.right() <= page.right() + px(1.),
        "Save button stays inside page: {save_after:?} vs {page:?}"
    );
    assert!(
        err.top() >= save_after.bottom() - px(1.),
        "error renders below the header: {err:?} vs {save_after:?}"
    );
    assert!(
        err.right() <= page.right() + px(1.),
        "error stays within page width: {err:?} vs {page:?}"
    );
}

#[gpui_kit::test]
fn chat_settings_compacts_provider_strip_and_moves_mode_details_to_tooltips(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
    });
    cx.update(|_, cx| settings::open(cx, "chat"));
    wait_until(cx, |cx| cx.find("chat.defaults.claude.mode.row").is_some());

    let provider_row = cx.find("chat.defaults.provider.row").unwrap().bounds();
    let provider_select = cx.find("chat.defaults.provider").unwrap().bounds();
    assert!(
        provider_row.size.height <= provider_select.size.height + px(2.),
        "Default provider sits in a compact strip without card padding: {provider_row:?} vs {provider_select:?}"
    );

    let effort_h = cx
        .find("chat.defaults.claude.effort.row")
        .unwrap()
        .bounds()
        .size
        .height;
    let mode_h = cx
        .find("chat.defaults.claude.mode.row")
        .unwrap()
        .bounds()
        .size
        .height;
    assert_eq!(
        mode_h, effort_h,
        "Permission mode row stays one line without inline subtitle"
    );

    let assert_tip = |cx: &mut VisualTestContext, id: &'static str, want: &str| {
        cx.update(|w, cx| w.hover(id, cx));
        settle(cx);
        cx.executor().advance_clock(Duration::from_millis(500));
        settle(cx);
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(
                texts(w).iter().any(|t| t.visible() && t.text() == want),
                "missing tooltip {want:?}"
            );
        });
    };
    assert_tip(
        cx,
        "chat.defaults.claude.mode.row",
        "Uses the provider's default permission mode",
    );

    cx.click("chat.defaults.claude.mode");
    let plan = cx.find("option:Plan").unwrap();
    assert_eq!(
        plan.description(),
        Some("Explores and plans without changing files")
    );
    assert_tip(
        cx,
        "option:Plan",
        "Explores and plans without changing files",
    );
    cx.click("option:Plan");
    assert_eq!(
        cx.find("chat.defaults.claude.mode.row")
            .and_then(|e| e.description().map(str::to_owned))
            .as_deref(),
        Some("Explores and plans without changing files")
    );
    assert_tip(
        cx,
        "chat.defaults.claude.mode.row",
        "Explores and plans without changing files",
    );
}

#[gpui_kit::test]
fn settings_pages_hold_layout_at_130_percent_for_git_accounts_env_and_appearance(
    cx: &mut TestAppContext,
) {
    use detached_core::secrets;
    use detached_core::types::{AccountInput, Provider};
    use gpui_kit::size;

    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "main");
        sb.state.change_text_size(|_| 130).unwrap();
        detached_core::api::save_account(
            &sb.state,
            AccountInput {
                id: None,
                provider: Provider::Gitlab,
                label: "Very Long Corporate GitLab Enterprise Account Label For Layout".into(),
                base_url: "https://gitlab.internal.example.com".into(),
                username: "developer".into(),
                token: Some("test-token-123".into()),
            },
        )
        .unwrap();
        let vars: Vec<_> = (0..8)
            .map(|i| (format!("LONG_ENV_VAR_NAME_{i}"), "val".into()))
            .collect();
        secrets::save(&sb.state, "very-long-profile-name-for-layout", &vars).unwrap();
        let themes = sb.state.config_dir.join("themes");
        std::fs::create_dir_all(&themes).unwrap();
        std::fs::write(
            themes.join("long.json"),
            r#"{"name":"Very Long Custom Theme Name That Must Truncate","extends":"Stillness"}"#,
        )
        .unwrap();
    });
    cx.simulate_resize(size(px(900.), px(768.)));

    cx.update(|_, cx| settings::open(cx, "git"));
    // The page's load sets the field and would replace typed text.
    wait_until(cx, |cx| {
        cx.find("settings.autoFetchSeconds")
            .is_some_and(|e| e.value() == Some("300"))
    });
    let git_page = cx.find("settings.git").unwrap().bounds();
    let git_input_b = cx.find("settings.gitPath").unwrap().bounds();
    let git_apply_b = cx.find("settings.apply").unwrap().bounds();
    assert!(
        git_input_b.size.width > px(300.),
        "gitPath input scales with text size: {git_input_b:?}"
    );
    assert!(
        git_apply_b.right() <= git_page.right() + px(1.),
        "git Apply stays inside page: {git_apply_b:?} vs {git_page:?}"
    );
    assert!(
        (git_apply_b.center().y - git_input_b.center().y).abs() <= px(2.),
        "Apply stays aligned with gitPath: {git_apply_b:?} vs {git_input_b:?}"
    );

    cx.click("settings.autoFetchSeconds");
    cx.press("secondary-a");
    cx.input("abc");
    cx.click("settings.applyAutoFetch");
    wait_until(cx, |cx| cx.find("settings.autoFetch.error").is_some());
    let input_b = cx.find("settings.autoFetchSeconds").unwrap().bounds();
    let err_b = cx.find("settings.autoFetch.error").unwrap().bounds();
    assert!(
        err_b.size.width > px(300.),
        "autoFetch error gets full card width: {err_b:?}"
    );
    assert!(
        err_b.top() >= input_b.bottom() - px(1.),
        "autoFetch error sits below input: {err_b:?} vs {input_b:?}"
    );
    assert!(err_b.right() <= git_page.right() + px(1.));

    cx.update(|_, cx| settings::open(cx, "accounts"));
    wait_until(cx, |cx| cx.find(("accounts.row", 0usize)).is_some());
    cx.update(|w, cx| w.within(("accounts.row", 0usize)).click("remove", cx));
    settle(cx);
    let acc_page = cx.find("settings.accounts").unwrap().bounds();
    let (edit_b, cancel_b, confirm_b) = cx.update(|w, _| {
        let row = w.within(("accounts.row", 0usize));
        (
            row.find("edit").bounds(),
            row.find("cancel").bounds(),
            row.find("confirm").bounds(),
        )
    });
    assert!(
        cancel_b.top() >= edit_b.bottom() - px(1.),
        "remove confirm sits on a sub-row below Edit: {cancel_b:?} vs {edit_b:?}"
    );
    assert!(confirm_b.right() <= acc_page.right() + px(1.));

    let main = cx.sb.path("repos/main").display().to_string();
    cx.workspace(|w, cx| w.set_current(Some(main), cx));
    cx.update(|_, cx| settings::open(cx, "env"));
    wait_until(cx, |cx| {
        cx.find("env.profile.very-long-profile-name-for-layout")
            .is_some()
    });
    let env_page = cx.find("settings.env").unwrap().bounds();
    let edit_env = cx
        .find("env.edit.very-long-profile-name-for-layout")
        .unwrap()
        .bounds();
    let remove_env = cx
        .find("env.remove.very-long-profile-name-for-layout")
        .unwrap()
        .bounds();
    assert!(edit_env.right() <= env_page.right() + px(1.));
    assert!(remove_env.right() <= env_page.right() + px(1.));

    cx.click("env.new");
    cx.click("env.name");
    cx.input("draft");
    cx.click("env.scope.repository");
    wait_until(cx, |cx| cx.find("env.saveBeforeSwitch").is_some());
    let save_switch = cx.find("env.saveBeforeSwitch").unwrap().bounds();
    let stay = cx.find("env.stay").unwrap().bounds();
    assert!(stay.right() <= env_page.right() + px(1.));
    assert!(save_switch.right() <= env_page.right() + px(1.));

    cx.update(|_, cx| settings::open(cx, "appearance"));
    wait_until(cx, |cx| cx.find("settings.textSize").is_some());
    let swatch_id = "settings.theme.Very Long Custom Theme Name That Must Truncate";
    wait_until(cx, |cx| cx.find(swatch_id).is_some());
    cx.click(swatch_id);
    settle(cx);
    let app_page = cx.find("settings.appearance").unwrap().bounds();
    let swatch = cx.find(swatch_id).unwrap().bounds();
    let check = cx.find("settings.theme.selected").unwrap().bounds();
    assert!(
        swatch.right() <= app_page.right() + px(1.),
        "long theme swatch stays inside page: {swatch:?} vs {app_page:?}"
    );
    assert!(
        check.right() <= swatch.right() + px(1.),
        "selected check icon stays inside swatch: {check:?} vs {swatch:?}"
    );

    reveal_setting(cx, "text.reset");
    cx.click("text.reset");
    wait_until(cx, |cx| {
        cx.find("settings.textSize")
            .and_then(|e| e.label().map(str::to_owned))
            .as_deref()
            == Some("100%")
    });
    let metric_100 = cx.find("settings.textSize").unwrap().bounds();
    assert!(
        metric_100.size.width >= px(43.),
        "textSize reserves mono metric slot: {metric_100:?}"
    );
}

#[gpui_kit::test]
fn settings_repo_picker_switches_repository_env_and_follows_focused_view(cx: &mut TestAppContext) {
    use detached_core::types::{AccountInput, Provider};
    use detached_core::{api, secrets};

    let app = &mut open_app_with(cx, |sb| {
        let a = repo(sb, "api");
        let w = repo(sb, "web");
        sb.git(
            &a,
            &["remote", "add", "origin", "https://api.example/org/api.git"],
        );
        sb.git(
            &w,
            &["remote", "add", "origin", "https://web.example/org/web.git"],
        );
        for (label, base_url) in [
            ("API Account", "https://api.example"),
            ("Web Account", "https://web.example"),
        ] {
            api::save_account(
                &sb.state,
                AccountInput {
                    id: None,
                    provider: Provider::GitlabSelfHosted,
                    label: label.into(),
                    base_url: base_url.into(),
                    username: "dev".into(),
                    token: Some("tok".into()),
                },
            )
            .unwrap();
        }
    });
    let (api, web) = app.workspace(|w, _| {
        let by = |name| {
            w.repos()
                .iter()
                .find(|r| r.name == name)
                .unwrap()
                .path
                .clone()
        };
        (by("api"), by("web"))
    });
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    settle(app);

    let pick_project = |app: &mut VisualTestContext, name: &str| {
        let item = (0usize..8)
            .find(|&i| {
                app.find(("settings.nav.project", i))
                    .and_then(|e| e.label().map(str::to_owned))
                    .as_deref()
                    == Some(name)
            })
            .expect("project nav item");
        app.click(("settings.nav.project", item));
    };

    // Switch Projects nav to `web`: Project page reloads in place and saves to `web`.
    app.update(|_, cx| settings::open(cx, "repository"));
    wait_until(app, |cx| {
        cx.find("settings.project")
            .is_some_and(|e| e.label() == Some("Project · api"))
            && cx
                .find(("settings.account", 0usize))
                .is_some_and(|e| e.value() == Some("API Account"))
    });
    pick_project(app, "web");
    wait_until(app, |cx| {
        cx.find("settings.project")
            .is_some_and(|e| e.label() == Some("Project · web"))
            && cx
                .find(("settings.account", 0usize))
                .is_some_and(|e| e.value() == Some("Web Account"))
    });
    reveal_setting(app, "settings.repo");
    let option = gpui_kit::ElementId::Name("option:Web Account".into());
    wait_until(app, |cx| {
        cx.find(("settings.account", 0usize)).is_some() && {
            cx.click(("settings.account", 0usize));
            cx.find(option.clone()).is_some()
        }
    });
    app.click(option);
    let core = app.update(|_, cx| kernel::core(cx).clone());
    wait_until(app, |_| {
        api::get_settings(&core).repo_accounts.contains_key(&web)
    });
    assert!(!api::get_settings(&core).repo_accounts.contains_key(&api));
    app.click("settings.nav.env");
    wait_until(app, |cx| cx.find("env.scope.repository").is_some());
    app.click("env.scope.repository");
    wait_until(app, |cx| cx.find("env.new").is_some());
    app.click("env.new");
    app.click("env.name");
    app.input("web-env");
    app.click("env.var.0.name");
    app.input("PORT");
    app.click("env.var.0.value");
    app.input("4001");
    app.click("env.save");
    wait_until(app, |cx| cx.find("env.profile.web-env").is_some());
    assert_eq!(
        secrets::overrides(&app.sb.state, std::path::Path::new(&web)).unwrap()[0]
            .get("web-env")
            .cloned(),
        Some(vec!["PORT".to_string()])
    );
    assert!(
        !secrets::overrides(&app.sb.state, std::path::Path::new(&api)).unwrap()[0]
            .contains_key("web-env")
    );
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );
    app.update(|_, cx| settings::close(cx));
    wait_until(app, |cx| cx.find("settings").is_none());

    // Reopening Repository on `api` must not reuse the cached model mutated to `web`.
    app.update(|_, cx| settings::open(cx, "repository"));
    wait_until(app, |cx| {
        cx.find("settings.project")
            .is_some_and(|e| e.label() == Some("Project · api"))
            && cx
                .find(("settings.account", 0usize))
                .is_some_and(|e| e.value() == Some("API Account"))
    });
    app.update(|_, cx| settings::close(cx));
    wait_until(app, |cx| cx.find("settings").is_none());

    // Opening Settings while a `web`-picked view is focused defaults Settings to `web`.
    open_tab(app, "bottom.Log");
    wait_until(app, |cx| cx.find("log.repo").is_some());
    app.click("log.repo");
    let item = (0usize..4)
        .find(|&i| {
            app.find(("menu.item", i))
                .is_some_and(|e| e.label() == Some("web"))
        })
        .expect("web menu item");
    app.click(("menu.item", item));
    wait_until(app, |cx| {
        cx.find("log.repo")
            .is_some_and(|e| e.label() == Some("web"))
    });
    app.update(|_, cx| settings::open(cx, "repository"));
    wait_until(app, |cx| {
        cx.find("settings.project")
            .is_some_and(|e| e.label() == Some("Project · web"))
    });
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api)
    );
}

#[gpui_kit::test]
fn settings_layout_and_multi_button_rows_stay_reachable_at_720x480_with_large_text(
    cx: &mut TestAppContext,
) {
    use detached_core::secrets;
    use detached_core::types::{AccountInput, Provider};

    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "main");
        detached_core::api::save_account(
            &sb.state,
            AccountInput {
                id: None,
                provider: Provider::Gitlab,
                label: "Very Long Corporate GitLab Enterprise Account Label".into(),
                base_url: "https://gitlab.internal.example.com".into(),
                username: "developer".into(),
                token: Some("test-token-123".into()),
            },
        )
        .unwrap();
        let vars: Vec<_> = (0..6)
            .map(|i| (format!("LONG_ENV_VAR_NAME_{i}"), "val".into()))
            .collect();
        secrets::save(&sb.state, "very-long-profile-name", &vars).unwrap();
    });
    let main = cx.sb.path("repos/main").display().to_string();
    cx.workspace(|w, cx| w.set_current(Some(main), cx));
    compact_large_text(cx);

    // Accounts: header Add button and multi-button row (Check token / Edit / Remove).
    cx.update(|_, cx| settings::open(cx, "accounts"));
    wait_until(cx, |cx| cx.find(("accounts.row", 0usize)).is_some());
    assert_reachable(cx, "accounts.add");
    let row = cx.update(|w, _| w.within(("accounts.row", 0usize)).find("remove").bounds());
    let page = cx.find("settings.accounts").unwrap().bounds();
    assert!(row.right() <= page.right() + gpui_kit::px(1.));
    assert!(row.right() <= gpui_kit::px(721.));

    // Env: header New button, profile multi-button row, and editor Add/Cancel/Save.
    cx.update(|_, cx| settings::open(cx, "env"));
    wait_until(cx, |cx| {
        cx.find("env.edit.very-long-profile-name").is_some()
    });
    assert_reachable(cx, "env.new");
    reveal_setting(cx, "env.remove.very-long-profile-name");
    assert_reachable(cx, "env.edit.very-long-profile-name");
    assert_reachable(cx, "env.remove.very-long-profile-name");
    cx.click("env.edit.very-long-profile-name");
    wait_until(cx, |cx| cx.find("env.save").is_some());
    reveal_setting(cx, "env.save");
    assert_reachable(cx, "env.add");
    assert_reachable(cx, "env.cancel");
    assert_reachable(cx, "env.save");

    // Worktrees: dirty worktree row with Remove anyway + Remove.
    cx.update(|_, cx| settings::open(cx, "worktrees"));
    wait_until(cx, |cx| cx.find("worktrees.branch").is_some());
    cx.click("worktrees.branch");
    cx.input("feature/dirty-tree");
    cx.click("worktrees.create");
    wait_until(cx, |cx| cx.find("worktrees.path.0").is_some());
    let wt = std::path::PathBuf::from(cx.find("worktrees.path.0").unwrap().label().unwrap());
    std::fs::write(wt.join("dirty"), "uncommitted").unwrap();
    reveal_setting(cx, "worktrees.remove.0");
    cx.click("worktrees.remove.0");
    wait_until(cx, |cx| cx.find("worktrees.force.0").is_some());
    reveal_setting(cx, "worktrees.force.0");
    assert_reachable(cx, "worktrees.force.0");
    assert_reachable(cx, "worktrees.remove.0");

    // Agents: CLI row + custom path disclosure and save row.
    cx.update(|_, cx| settings::open(cx, "agents"));
    wait_until(cx, |cx| cx.find("agents.claude.rescan").is_some());
    reveal_setting(cx, "agents.claude.rescan");
    assert_reachable(cx, "agents.claude.rescan");
    reveal_setting(cx, "agents.claude.customPath");
    assert_reachable(cx, "agents.claude.customPath");
    cx.click("agents.claude.customPath");
    wait_until(cx, |cx| cx.find("agents.claude.save").is_some());
    reveal_setting(cx, "agents.claude.save");
    assert_reachable(cx, "agents.claude.save");
}

#[gpui_kit::test]
fn settings_nav_moves_with_j_k_filters_pages_and_traps_focus(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let outside = cx.update(|w, cx| w.focused(cx));
    cx.press("secondary-,");
    wait_until(cx, |cx| cx.find("settings").is_some());
    let on = |cx: &mut TestApp, page: &str| {
        let row = format!("settings.nav.{page}");
        cx.find(row).unwrap().selected() == Some(true)
    };
    assert!(on(cx, "appearance"));

    // j/k and Ctrl+N/P step through nav pages.
    cx.press("j");
    assert!(on(cx, "keymap"));
    cx.press("ctrl-n");
    assert!(on(cx, "updates"));
    cx.press("k");
    assert!(on(cx, "keymap"));
    cx.press("ctrl-p");
    assert!(on(cx, "appearance"));

    // Left folds the group of the open page, right opens it again.
    cx.press("left");
    assert!(cx.find("settings.nav.appearance").is_none());
    assert!(cx.find("settings.nav.accounts").is_some());
    cx.press("right");
    assert!(on(cx, "appearance"));

    // `/` focuses the page filter; typing narrows page titles and switches to the first match.
    cx.press("/");
    assert_eq!(
        cx.find("settings.nav.filter").unwrap().focused(),
        Some(true)
    );
    cx.input("keymap");
    assert!(cx.find("settings.nav.keymap").is_some());
    assert!(cx.find("settings.nav.accounts").is_none());
    assert_eq!(
        cx.find("settings.nav.keymap").unwrap().selected(),
        Some(true)
    );

    // A page is found by a setting it holds, too.
    cx.press("secondary-a");
    cx.input("knowledge");
    assert!(on(cx, "workspace"));
    assert!(cx.find("settings.nav.keymap").is_none());

    // Clearing the filter and pressing Backspace returns to nav; Tab stays trapped in Settings.
    cx.press("secondary-a");
    cx.press("backspace");
    cx.press("backspace");
    assert!(cx.find("settings.nav.accounts").is_some());
    for _ in 0..8 {
        cx.press("tab");
        let focused = cx.update(|w, cx| w.focused(cx));
        assert!(focused.is_some());
        assert_ne!(
            focused, outside,
            "Tab must stay trapped inside the Settings modal"
        );
    }
    cx.press("escape");
    assert!(cx.find("settings").is_none());
}

#[gpui_kit::test]
fn project_list_filters_in_settings_nav(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        repo(sb, "web");
        repo(sb, "docs");
    });
    wait_until(cx, |cx| cx.workspace(|w, _| w.repos().len() == 3));
    cx.press("secondary-,");
    wait_until(cx, |cx| cx.find("settings").is_some());
    let items = nav(cx);
    assert!(items.contains(&"Workspace & projects".to_string()));
    assert!(items.contains(&"api".to_string()));
    assert!(items.contains(&"web".to_string()));
    assert!(items.contains(&"docs".to_string()));

    cx.press("/");
    cx.input("web");
    wait_until(cx, |cx| {
        cx.find("settings.project")
            .is_some_and(|e| e.label() == Some("Project · web"))
    });
    let filtered = nav(cx);
    assert!(filtered.contains(&"Workspace & projects".to_string()));
    assert!(filtered.contains(&"web".to_string()));
    assert!(!filtered.contains(&"api".to_string()));
    assert!(!filtered.contains(&"docs".to_string()));
}

#[gpui_kit::test]
fn project_page_shows_its_sections_for_the_selected_repo(cx: &mut TestAppContext) {
    use detached_core::processes::{self, Definition};

    let cx = &mut open_app_with(cx, |sb| {
        let a = repo(sb, "api");
        repo(sb, "web");
        processes::create(
            &sb.state,
            &a,
            &Definition {
                name: "dev".into(),
                command: "cargo run".into(),
                ..Default::default()
            },
        )
        .unwrap();
    });
    let (api, web) = cx.workspace(|w, _| {
        let find = |n| w.repos().iter().find(|r| r.name == n).unwrap().path.clone();
        (find("api"), find("web"))
    });

    cx.update(|_, cx| settings::open_project(cx, api.clone()));
    wait_until(cx, |cx| {
        cx.find("settings.project")
            .is_some_and(|e| e.label() == Some("Project · api"))
            && cx.find(("project.proc", 0usize)).is_some()
    });
    for sec in [
        "project.section.overview",
        "project.section.repository",
        "project.section.worktrees",
        "project.section.env",
        "project.section.processes",
        "project.section.files",
        "project.section.skills",
        "project.section.sharing",
    ] {
        assert!(cx.find(sec).is_some(), "missing {sec}");
    }
    assert_eq!(
        cx.find("project.overview.path")
            .and_then(|e| e.label().map(String::from)),
        Some(api)
    );
    assert_eq!(
        cx.find(("project.proc", 0usize))
            .and_then(|e| e.label().map(String::from)),
        Some("dev".into())
    );

    let web_idx = (0usize..4)
        .find(|&i| {
            cx.find(("settings.nav.project", i))
                .and_then(|e| e.label().map(str::to_owned))
                .as_deref()
                == Some("web")
        })
        .unwrap();
    cx.click(("settings.nav.project", web_idx));
    wait_until(cx, |cx| {
        cx.find("settings.project")
            .is_some_and(|e| e.label() == Some("Project · web"))
            && cx
                .find("project.overview.path")
                .is_some_and(|e| e.label() == Some(web.as_str()))
    });
    assert!(cx.find(("project.proc", 0usize)).is_none());
}

#[gpui_kit::test]
fn project_settings_from_repo_context_menu_and_palette_opens_that_repo(cx: &mut TestAppContext) {
    use gpui_kit::{ElementId, Role};
    use ui::menu;

    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        repo(sb, "web");
    });
    let (api, web) = cx.workspace(|w, _| {
        let find = |n| w.repos().iter().find(|r| r.name == n).unwrap().path.clone();
        (find("api"), find("web"))
    });
    cx.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    open_tab(cx, "tab.repos");
    wait_until(cx, |cx| cx.find(("sidebar.row", 1usize)).is_some());

    let web_row = cx.update(|w, cx| {
        w.render_frame(cx);
        (0usize..)
            .map_while(|i| {
                let id = ElementId::from(("sidebar.row", i));
                Some((id.clone(), w.try_find(id)?))
            })
            .find_map(|(id, row)| {
                (row.role() == Some(Role::ListItem)
                    && row
                        .description()
                        .is_some_and(|d| d.lines().next() == Some(web.as_str())))
                .then_some(id)
            })
            .expect("sidebar row for web")
    });
    cx.update(|w, cx| w.right_click(web_row, cx));
    cx.update(|w, cx| assert!(menu::pick("Project settings…", w, cx)));
    wait_until(cx, |cx| {
        cx.find("settings.project")
            .is_some_and(|e| e.label() == Some("Project · web"))
    });
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );

    cx.press("escape");
    wait_until(cx, |cx| cx.find("settings").is_none());
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "settings.project"));
    wait_until(cx, |cx| {
        cx.find("settings.project")
            .is_some_and(|e| e.label() == Some("Project · api"))
    });
}

#[gpui_kit::test]
fn project_section_is_marked_changed_after_editing_it(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
    });
    let api = cx.workspace(|w, _| w.repos()[0].path.clone());
    cx.update(|_, cx| settings::open_project(cx, api));
    wait_until(cx, |cx| cx.find("settings.repo.knowledge").is_some());
    assert!(cx.find("project.changed.overview").is_none());
    assert!(cx.find("project.changed.sharing").is_none());

    cx.click("settings.repo.knowledge");
    wait_until(cx, |cx| cx.find("project.changed.overview").is_some());
    assert_eq!(
        cx.find("project.changed.overview")
            .and_then(|e| e.label().map(String::from)),
        Some("Changed".into())
    );

    cx.click("settings.repo.knowledge");
    wait_until(cx, |cx| cx.find("project.changed.overview").is_none());

    cx.click("project.overview.trust");
    wait_until(cx, |cx| {
        cx.find("project.changed.overview").is_some()
            && cx.find("project.changed.sharing").is_some()
    });
}

#[gpui_kit::test]
fn off_agent_providers_are_folded_to_one_line(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    cx.update(|_, cx| settings::open(cx, "agents"));
    wait_until(cx, |cx| cx.find("agents.claude.cli").is_some());
    assert_eq!(
        cx.find("agents.codex.login-status")
            .and_then(|e| e.label().map(String::from)),
        Some("Off".into())
    );
    assert!(cx.find("agents.codex.cli").is_none());
    assert!(cx.find("agents.codex.path").is_none());
    assert!(cx.find("agents.codex.backend").is_none());
    assert!(cx.find("agents.antigravity.cli").is_none());
    let codex_h = cx.find("agents.codex.header").unwrap().bounds().size.height;
    assert!(
        codex_h <= px(44.),
        "folded Off provider is 1 line: {codex_h:?}"
    );

    cx.click("agents.codex.enabled");
    wait_until(cx, |cx| {
        cx.find("agents.codex.cli").is_some() && cx.find("agents.codex.backend").is_some()
    });
}

#[gpui_kit::test]
fn project_settings_action_is_disabled_in_an_empty_workspace(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    assert!(cx.update(|_, cx| {
        detached_app::actions::all(cx)
            .into_iter()
            .any(|(a, on)| a.id == "settings.project" && !on)
    }));
}

#[gpui_kit::test]
fn project_settings_normalizes_worktrees_to_their_main_repo(cx: &mut TestAppContext) {
    use detached_core::council::marks::{self, Mark};

    let cx = &mut open_app_with(cx, |sb| {
        let main = repo(sb, "api");
        let wt = sb.path("repos/api-wt");
        sb.git(
            &main,
            &["worktree", "add", "-qb", "feat", wt.to_str().unwrap()],
        );
        let main_path = main.display().to_string();
        marks::change(&sb.state, |c| {
            c.repos.push(Mark {
                name: main_path,
                ..Mark::default()
            });
        })
        .unwrap();
    });
    wait_until(cx, |cx| cx.workspace(|w, _| w.repos().len() == 2));
    let (main, wt) = cx.workspace(|w, _| {
        let main = w
            .repos()
            .iter()
            .find(|r| r.worktree_of.is_none())
            .unwrap()
            .path
            .clone();
        let wt = w
            .repos()
            .iter()
            .find(|r| r.worktree_of.is_some())
            .unwrap()
            .path
            .clone();
        (main, wt)
    });
    assert!(cx.update(|_, cx| {
        detached_app::actions::all(cx)
            .into_iter()
            .any(|(a, on)| a.id == "settings.project" && on)
    }));

    cx.workspace(|w, cx| w.set_current(Some(wt.clone()), cx));
    open_tab(cx, "tab.repos");
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "settings.project"));
    wait_until(cx, |cx| {
        cx.find("settings.project")
            .is_some_and(|e| e.label() == Some("Project · api"))
            && cx
                .find("project.overview.path")
                .is_some_and(|e| e.label() == Some(main.as_str()))
    });
    assert!(cx.find("project.changed.overview").is_some());

    cx.press("escape");
    wait_until(cx, |cx| cx.find("settings").is_none());
    cx.update(|_, cx| settings::open_project(cx, wt));
    wait_until(cx, |cx| {
        cx.find("project.overview.path")
            .is_some_and(|e| e.label() == Some(main.as_str()))
    });
    assert!(cx.find("project.changed.overview").is_some());
}

#[gpui_kit::test]
fn empty_repository_settings_collapse_and_hidden_rows_drop_repeated_subtitle(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app(cx);
    cx.update(|_, cx| settings::open(cx, "workspace"));
    wait_until(cx, |cx| cx.find("settings.removed").is_some());

    let removed = cx.find("settings.removed").unwrap();
    let knowledge = cx.find("settings.knowledge").unwrap();
    assert!(
        removed.bounds().size.height < px(44.),
        "empty Removed repositories must collapse to one muted line: {:?}",
        removed.bounds()
    );
    assert!(
        knowledge.bounds().size.height < px(44.),
        "empty Knowledge base must collapse to one muted line: {:?}",
        knowledge.bounds()
    );
    assert!(
        removed
            .description()
            .is_some_and(|d| d.contains("Restore lists one again")),
        "collapsed Removed repositories keeps explanation in tooltip"
    );
    assert!(
        knowledge
            .description()
            .is_some_and(|d| d.contains("nothing writes to them")),
        "collapsed Knowledge base keeps explanation in tooltip"
    );
    for (id, expected) in [
        ("settings.removed", "Restore lists one again"),
        ("settings.knowledge", "nothing writes to them"),
    ] {
        cx.update(|w, cx| w.hover(id, cx));
        settle(cx);
        cx.executor().advance_clock(Duration::from_secs(1));
        settle(cx);
        cx.update(|w, cx| {
            w.render_frame(cx);
            let visible: Vec<_> = texts(w)
                .into_iter()
                .filter(|t| t.visible())
                .map(|t| t.text().to_string())
                .collect();
            assert!(
                visible.iter().any(|t| t.contains(expected)),
                "hovering {id} must show {expected:?} in tooltip; got {visible:?}"
            );
        });
    }

    cx.update(|_, cx| settings::open(cx, "files"));
    wait_until(cx, |cx| cx.find("files.hidden.input").is_some());
    for pat in [".claude", "*.log"] {
        cx.click("files.hidden.input");
        cx.input(pat);
        cx.click("files.hidden.add");
    }
    wait_until(cx, |cx| cx.find("files.hidden.remove.1").is_some());
    let row = cx.find("files.hidden.row.0").unwrap().bounds();
    assert!(
        row.size.height <= px(46.),
        "hidden entry row stays single-line without repeated subtitle: {row:?}"
    );
}
