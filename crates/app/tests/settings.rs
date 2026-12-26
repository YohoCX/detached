//! The Settings layer: App, Workspace, and Projects scopes and pages.

use crate::common::*;
use detached_app::pages;
use detached_app::settings::{self, Group};
use detached_core::api;
use detached_core::os::KeepAwake;
use gpui_kit::base::TestSupportExt;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AppContext, Context, ElementId, InteractiveElement, IntoElement, ParentElement, Render,
    TestAppContext, VisualTestContext, Window, div, px, size,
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
    app.update(|_, cx| settings::open(cx, "usage"));
    let picked = |app: &mut VisualTestContext, n: usize| {
        app.update(|w, cx| {
            w.render_frame(cx);
            w.within("agents.keepAwake").find(("option", n)).checked() == Some(true)
        })
    };
    assert!(picked(app, 0));
    let dir = app.sb.state.config_dir.clone();
    for (n, mode) in [
        (1usize, KeepAwake::On),
        (2, KeepAwake::Off),
        (0, KeepAwake::Auto),
    ] {
        app.update(|w, cx| w.within("agents.keepAwake").click(("option", n), cx));
        wait_until(app, |app| picked(app, n));
        assert_eq!(
            KeepAwake::read(&detached_core::settings::Settings::load(&dir)),
            mode
        );
    }
}

#[gpui_kit::test]
fn one_limit_holds_for_workers_and_councils(cx: &mut TestAppContext) {
    use detached_core::settings::WorkLimit;

    let app = &mut open_app(cx);
    app.update(|_, cx| settings::open(cx, "usage"));
    let saved = |app: &mut TestApp, want: WorkLimit| {
        wait_until(app, |app| app.settings(WorkLimit::read) == want);
    };
    saved(app, WorkLimit::NoLimit);
    assert!(app.find("limits.most").is_none());
    app.update(|w, cx| w.within("limits.workers").click(("option", 1usize), cx));
    saved(app, WorkLimit::Most(4));
    app.click("limits.less");
    saved(app, WorkLimit::Most(3));
    assert_eq!(app.find("limits.most").unwrap().label(), Some("3"));
    app.update(|w, cx| w.within("limits.workers").click(("option", 2usize), cx));
    saved(app, WorkLimit::None);
}

#[gpui_kit::test]
fn alerts_keep_what_0_10_told_until_another_answer_is_picked(cx: &mut TestAppContext) {
    use settings::{Tell, tell};

    let app = &mut open_app(cx);
    let now = |app: &mut TestApp| app.update(|_, cx| tell(cx));
    assert_eq!(now(app), Tell::Done);
    app.update(|_, cx| kernel::ui_state::set("waiting.desktopAlerts", false, cx));
    assert_eq!(now(app), Tell::Never);
    app.update(|_, cx| settings::open(cx, "alerts"));
    app.update(|w, cx| w.within("settings.tell").click(("option", 0usize), cx));
    assert_eq!(now(app), Tell::Needed);
}

fn nav(cx: &mut TestApp) -> Vec<String> {
    cx.update(|w, _| {
        let all = w.within("settings.nav").elements();
        all.iter()
            .filter_map(|e| e.label().map(String::from))
            .collect()
    })
}

fn asks_a_choice(cx: &mut TestApp, id: &'static str) -> bool {
    cx.update(|w, _| w.within(id).try_find(("option", 0usize)).is_some())
}

#[gpui_kit::test]
fn an_act_that_asks_is_let_through_and_an_always_is_taken_back(cx: &mut TestAppContext) {
    use detached_core::asks::{self, Allowed, Row, Rule, Rules};

    let always = Allowed {
        row: Row::Main,
        act: "merge into main".into(),
        repo: Some("repos/api".into()),
    };
    let app = &mut open_app_with(cx, |sb| {
        asks::allow(&sb.state, always.clone()).unwrap();
    });
    let rules = |cx: &mut VisualTestContext| cx.settings(Rules::read);
    app.update(|_, cx| settings::open(cx, "asks"));
    wait_until(app, |cx| cx.find("asks.main.row").is_some());
    let says = row_texts(app, "settings.body").concat();
    assert!(says.contains("unless its mission works step by step"));
    assert!(asks_a_choice(app, "asks.main.row") && !asks_a_choice(app, "asks.access.row"));
    app.update(|w, cx| w.within("asks.lost").click(("option", 1usize), cx));
    wait_until(app, |cx| rules(cx).row(Row::Lost) == Rule::Do);
    assert_eq!(rules(app).row(Row::Main), Rule::Ask);
    app.update(|w, cx| w.within(("asks.always", 0usize)).click("forget", cx));
    wait_until(app, |cx| rules(cx).always.is_empty());
    wait_until(app, |cx| cx.find(("asks.always", 0usize)).is_none());
}

#[gpui_kit::test]
fn the_ground_is_picked_among_its_pictures(cx: &mut TestAppContext) {
    use kernel::ground::{Kind, ground};

    let app = &mut open_app(cx);
    app.update(|_, cx| settings::open(cx, "appearance"));
    wait_until(app, |cx| cx.find(("ground", 4usize)).is_some());
    reveal_setting(app, "settings.ground.motion.row");
    app.click(("ground", 4usize));
    assert_eq!(app.update(|_, cx| ground(cx).kind), Kind::Snow);
    let picked = app.find(("ground", 4usize)).unwrap();
    assert_eq!(
        (picked.label(), picked.checked()),
        (Some("Snow"), Some(true))
    );
}

#[gpui_kit::test]
fn first_start_opens_with_nothing_here_and_starts_with_a_repository(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let id = api::get_settings(&sb.state).workspaces[0].id.clone();
        api::remove_workspace(&sb.state, id).unwrap();
    });
    app.cx.cx.update(detached_app::today::welcome);
    wait_until(app, |cx| cx.find("first.agents.state").is_some());
    let disabled = |app: &mut TestApp| app.find("first.start").unwrap().disabled();
    assert_eq!(disabled(app), Some(true));
    let menu = |app: &mut TestApp| app.find("menu.hide").is_some();
    assert!(!menu(app), "the first start has the window to itself");
    app.click("first.accounts");
    wait_until(app, |cx| cx.find("settings.accounts").is_some());
    app.update(|_, cx| settings::close(cx));

    let api = repo(&app.sb, "api");
    app.click("first.repositories");
    wait_until(app, |cx| cx.find("add.choose").is_some());
    app.click("add.choose");
    app.simulate_path_prompt_response(|_| Some(vec![api]));
    wait_until(app, |cx| {
        cx.find("add.go")
            .is_some_and(|b| b.disabled() != Some(true))
    });
    app.click("add.go");
    wait_until(app, |cx| cx.find("first.start").is_some());
    assert!(app.find("first.need").is_none());
    app.click("first.start");
    wait_until(app, |cx| {
        cx.update(|w, cx| pages::is_open(pages::TODAY, w, cx)) && cx.find("tour.card").is_some()
    });
    assert!(menu(app));
}

#[gpui_kit::test]
fn each_page_opens_by_its_id(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let pages = [
        ("accounts", "settings.accounts"),
        ("agents", "settings.agents"),
        ("asks", "settings.asks"),
        ("usage", "settings.usage"),
        ("env", "settings.env"),
        ("catalog", "settings.catalog"),
        ("appearance", "settings.appearance"),
        ("keymap", "settings.keymap"),
        ("updates", "settings.updates"),
        ("chat", "settings.chat"),
        ("remote", "settings.remote"),
        ("alerts", "settings.alerts"),
        ("workspace", "settings.workspace"),
        ("repositories", "settings.repositories"),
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
    });
    app.update(|w, cx| pages::open(pages::MACHINES, w, cx));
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
        settings::register_page(cx, "stub", "Stub", Group::Connections, |_, cx| {
            cx.new(|_| Stub).into()
        })
    });
    cx.press("secondary-,");
    let groups: [(&str, &[&str]); 5] = [
        ("general", &["Appearance", "Alerts", "Keys", "Updates"]),
        (
            "agents",
            &[
                "Installed agents",
                "New missions",
                "Asks you first",
                "Limits and prices",
            ],
        ),
        (
            "repositories",
            &["Repositories", "Workspaces", "Hidden files"],
        ),
        ("plugins", &["Installed", "Catalog"]),
        (
            "connections",
            &["Accounts", "Network", "Environments", "Stub"],
        ),
    ];
    for (group, pages) in groups {
        cx.click(ElementId::from(format!("settings.group.{group}")));
        assert_eq!(nav(cx), pages);
    }
    assert!(cx.find("stub").is_none());
    cx.click("settings.nav.stub");
    assert!(cx.find("stub").unwrap().visible());
}

#[gpui_kit::test]
fn hidden_names_round_trip_through_the_files_page(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let written = |cx: &mut VisualTestContext| {
        cx.find("files.hidden.remove.0")
            .is_some_and(|e| e.disabled() != Some(true))
    };
    cx.update(|_, cx| settings::open(cx, "files"));
    settle(cx);
    cx.click("files.hidden.input");
    cx.input(".claude");
    cx.click("files.hidden.add");
    wait_until(cx, written);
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
    wait_until(cx, written);
    cx.click("files.hidden.remove.0");
    wait_until(cx, |cx| cx.find("files.hidden.remove.0").is_none());
    assert!(hidden().is_empty());
}

#[gpui_kit::test]
fn sharing_can_pick_a_workspaces_own_remote_and_include_forks(cx: &mut TestAppContext) {
    use detached_core::council::marks::{self, Mark};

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
    open_repo_tab(cx, &repo, "sharing");
    wait_until(cx, |cx| cx.find("sharing.local").is_some());
    reveal_setting(cx, "sharing.marks.workspace.Default.remote");
    choose(cx, "sharing.marks.workspace.Default.remote", "upstream");
    wait_until(cx, |cx| {
        cx.settings(|s| {
            let ws = &s.workspaces[0].id;
            let trust = detached_core::settings::repo_defaults::defaults_of(s, ws).trust;
            trust.trusted && trust.remote.as_deref() == Some("upstream")
        })
    });
    cx.update(|_, cx| settings::open(cx, "repositories"));
    wait_until(cx, |cx| cx.find("repos.default.forks").is_some());
    reveal_setting(cx, "repos.default.forks");
    cx.click("repos.default.forks");
    wait_until(cx, |cx| {
        cx.settings(|s| {
            let ws = &s.workspaces[0].id;
            let trust = detached_core::settings::repo_defaults::defaults_of(s, ws).trust;
            trust.trusted && trust.forks && trust.remote.as_deref() == Some("upstream")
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
    let saved = Settings::load(&dir);
    assert_eq!(
        saved.block::<TreeSettings>("files").unwrap().hidden,
        ["*.host"]
    );
    let local = Settings::load(&cx.sb.state.config_dir);
    assert!(local.block::<TreeSettings>("files").is_none());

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
fn how_new_missions_work_is_one_answer_for_every_agent(cx: &mut TestAppContext) {
    use detached_core::chat_settings::{Preset, Works};

    let cx = &mut open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
    });
    cx.update(|_, cx| settings::open(cx, "chat"));
    let works = |cx: &mut TestApp, want: Works| {
        wait_until(cx, |cx| {
            cx.settings(|s| {
                let preset = Preset::read(s);
                detached_core::adapters::PROVIDERS
                    .iter()
                    .all(|p| preset.works(p.id) == want)
            })
        });
    };
    works(cx, Works::OnItsOwn);
    let height = cx
        .find("chat.defaults.works.row")
        .unwrap()
        .bounds()
        .size
        .height;
    cx.update(|w, cx| {
        w.within("chat.defaults.works")
            .click(("option", 1usize), cx)
    });
    works(cx, Works::StepByStep);
    let after = cx
        .find("chat.defaults.works.row")
        .unwrap()
        .bounds()
        .size
        .height;
    assert_eq!(after, height, "another answer moves no row");
}

#[gpui_kit::test]
fn a_second_opinion_is_chosen_for_new_missions(cx: &mut TestAppContext) {
    use detached_core::chat_settings::SecondOpinion::{self, Always, BigChanges, Off};
    use detached_core::settings::WorkLimit;

    let cx = &mut open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
    });
    cx.update(|_, cx| settings::open(cx, "chat"));
    let row = |cx: &mut TestApp| cx.find("chat.defaults.opinion.row").unwrap().bounds();
    let height = row(cx).size.height;
    assert_eq!(cx.settings(SecondOpinion::read), BigChanges);
    for (at, want) in [(1usize, Always), (2, Off), (0, BigChanges)] {
        cx.update(|w, cx| w.within("chat.defaults.opinion").click(("option", at), cx));
        wait_until(cx, |cx| cx.settings(SecondOpinion::read) == want);
        assert_eq!(row(cx).size.height, height, "another answer moves no row");
    }
    WorkLimit::None.save(&cx.sb.state).unwrap();
    cx.update(|w, cx| {
        w.within("chat.defaults.opinion")
            .click(("option", 1usize), cx)
    });
    wait_until(cx, |cx| cx.settings(SecondOpinion::read) == Off);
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
            r#"{"name":"Very Long Custom Theme Name That Must Truncate","extends":"Graphite"}"#,
        )
        .unwrap();
    });
    cx.simulate_resize(size(px(900.), px(768.)));

    cx.update(|_, cx| settings::open(cx, "accounts"));
    wait_until(cx, |cx| cx.find(("accounts.row", 0usize)).is_some());
    let acc_page = cx.find("settings.accounts").unwrap().bounds();
    let (name, edit, remove) = cx.update(|w, _| {
        let row = w.within(("accounts.row", 0usize));
        (
            row.find("state").bounds(),
            row.find("edit").bounds(),
            row.find("remove").bounds(),
        )
    });
    assert!(edit.left() >= name.right(), "{edit:?} vs {name:?}");
    assert!(remove.right() <= acc_page.right() + px(1.));
    cx.update(|w, cx| w.within(("accounts.row", 0usize)).click("remove", cx));
    settle(cx);
    assert_reachable(cx, "accounts.sure.go");
    cx.click("accounts.sure.cancel");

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
    cx.update(|w, cx| w.within("env.scope").click(("option", 1usize), cx));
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
    assert!(
        swatch.right() <= app_page.right() + px(1.),
        "long theme swatch stays inside page: {swatch:?} vs {app_page:?}"
    );
    assert_eq!(cx.find(swatch_id).unwrap().checked(), Some(true));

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
        metric_100.size.width >= px(36.),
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
    let (api, web) = app.workspace(|w, cx| {
        let by = |name| {
            w.view(cx)
                .repos()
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

    // Opening a repository's Settings tab shows its accounts and saves to that repo only.
    app.update(|_, cx| settings::open(cx, "repository"));
    wait_until(app, |cx| {
        cx.find("project.overview.path")
            .is_some_and(|e| e.label() == Some(api.as_str()))
            && cx
                .find(("settings.account", 0usize))
                .is_some_and(|e| e.value() == Some("API Account"))
    });
    app.update(|_, cx| settings::open_project(cx, web.clone()));
    wait_until(app, |cx| {
        cx.find("project.overview.path")
            .is_some_and(|e| e.label() == Some(web.as_str()))
            && cx
                .find(("settings.account", 0usize))
                .is_some_and(|e| e.value() == Some("Web Account"))
    });
    app.click(("settings.account", 0usize));
    app.update(|w, cx| {
        w.render_frame(cx);
        let menu = w.within(("menu", 0usize));
        let named = |n: &usize| {
            let shown = menu.try_find(("option", *n));
            shown.is_some_and(|e| e.label() == Some("Web Account"))
        };
        let n = (0usize..4).find(named).unwrap();
        w.within(("menu", 0usize)).click(("option", n), cx);
    });
    let core = app.update(|_, cx| kernel::core(cx).clone());
    wait_until(app, |_| {
        api::get_settings(&core).repo_accounts.contains_key(&web)
    });
    assert!(!api::get_settings(&core).repo_accounts.contains_key(&api));
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    app.update(|_, cx| settings::open_repo(cx, "env", web.clone()));
    wait_until(app, |cx| cx.find("env.new").is_some());
    app.update(|w, cx| w.within("env.scope").click(("option", 1usize), cx));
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

    // The page goes to another repository while the sheet asks; what it asked about is removed.
    secrets::save(&core, "web-env", &[("PORT".into(), "1".into())]).unwrap();
    app.workspace(|w, cx| w.set_current(Some(web.clone()), cx));
    app.update(|_, cx| settings::open(cx, "env"));
    settle(app);
    app.update(|w, cx| w.within("env.scope").click(("option", 1usize), cx));
    app.click("env.remove.web-env");
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    settle(app);
    app.click("env.sure.go");
    wait_until(app, |_| {
        secrets::overrides(&core, std::path::Path::new(&web)).unwrap()[0].is_empty()
    });
    assert!(secrets::values(&core, "web-env").is_ok());
    assert_eq!(
        app.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(api.clone())
    );
    app.update(|_, cx| settings::close(cx));
    wait_until(app, |cx| cx.find("settings").is_none());

    // Reopening Repository on `api` shows `api`, not `web`.
    app.update(|_, cx| settings::open(cx, "repository"));
    wait_until(app, |cx| {
        cx.find("project.overview.path")
            .is_some_and(|e| e.label() == Some(api.as_str()))
            && cx
                .find(("settings.account", 0usize))
                .is_some_and(|e| e.value() == Some("API Account"))
    });

    // Opening Repository settings while a `web`-picked view is focused opens `web`.
    open_tab(app, "bottom.Log");
    wait_until(app, |cx| cx.find("log.repo").is_some());
    app.click("log.repo");
    let item = (1usize..4)
        .find(|&i| {
            app.find(("repo", i))
                .is_some_and(|e| e.label() == Some("web"))
        })
        .expect("web menu item");
    app.click(("repo", item));
    wait_until(app, |cx| {
        cx.find("log.repo")
            .is_some_and(|e| e.label() == Some("web"))
    });
    app.update(|_, cx| settings::open(cx, "repository"));
    wait_until(app, |cx| {
        cx.find("project.overview.path")
            .is_some_and(|e| e.label() == Some(web.as_str()))
    });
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
    cx.workspace(|w, cx| w.set_current(Some(main.clone()), cx));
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

    // Worktrees: one with changes, in the sheet that removes it.
    open_repo_tab(cx, &main, "worktrees");
    wait_until(cx, |cx| cx.find("worktrees.branch").is_some());
    cx.click("worktrees.branch");
    cx.input("feature/dirty-tree");
    cx.click("worktrees.create");
    wait_until(cx, |cx| cx.find("worktrees.path.0").is_some());
    let wt = std::path::PathBuf::from(cx.find("worktrees.path.0").unwrap().label().unwrap());
    std::fs::write(wt.join("dirty"), "uncommitted").unwrap();
    reveal_setting(cx, "worktrees.remove.0");
    // It is off until the new worktree is done.
    wait_until(cx, |cx| {
        let remove = cx.find("worktrees.remove.0");
        remove.is_some_and(|b| b.disabled().is_none())
    });
    // What says that it was made may stand over the button.
    cx.activity(|a, cx| {
        a.notices.clear();
        cx.notify();
    });
    cx.click("worktrees.remove.0");
    wait_until(cx, |cx| cx.find(("trees.force", 0usize)).is_some());
    assert_reachable(cx, ("trees.force", 0usize));
    assert_reachable(cx, "trees.cancel");
    cx.click("trees.cancel");

    cx.update(|_, cx| settings::open(cx, "agents"));
    wait_until(cx, |cx| cx.find("agents.claude.more").is_some());
    reveal_setting(cx, "agents.claude.more");
    assert_reachable(cx, "agents.claude.more");
    cx.click("agents.claude.more");
    for id in ["agents.claude.rescan", "agents.claude.path"] {
        reveal_setting(cx, id);
        assert_reachable(cx, id);
    }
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
    assert!(on(cx, "alerts"));
    cx.press("ctrl-n");
    assert!(on(cx, "keymap"));
    cx.press("k");
    assert!(on(cx, "alerts"));
    cx.press("ctrl-p");
    assert!(on(cx, "appearance"));

    // `/` focuses the page filter; typing narrows page titles and switches to the first match.
    cx.press("/");
    cx.input("shortcuts");
    assert!(cx.find("settings.nav.keymap").is_some());
    assert!(cx.find("settings.nav.accounts").is_none());
    assert_eq!(
        cx.find("settings.nav.keymap").unwrap().selected(),
        Some(true)
    );

    // A page is found by a setting it holds, too.
    cx.press("secondary-a");
    cx.input("read-only");
    assert!(on(cx, "workspace"));
    assert!(cx.find("settings.nav.keymap").is_none());
    for setting in ["text size", "pinch"] {
        cx.press("secondary-a");
        cx.input(setting);
        assert!(on(cx, "appearance"), "{setting}");
    }
    cx.press("secondary-a");
    cx.input("read-only");

    // Clearing the filter and pressing Backspace returns to nav; Tab stays trapped in Settings.
    cx.press("secondary-a");
    cx.press("backspace");
    cx.press("backspace");
    assert!(on(cx, "workspace"));
    assert!(cx.find("settings.nav.repositories").is_some());
    for _ in 0..8 {
        cx.press("tab");
        let focused = cx.update(|w, cx| w.focused(cx));
        assert!(focused.is_some());
        assert_ne!(focused, outside, "Tab must stay inside Settings");
    }
    cx.press("escape");
    assert!(cx.find("settings").is_none());
}

#[gpui_kit::test]
fn the_search_of_settings_leads_only_to_what_is_there_and_finds_every_page(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
    });
    // So tall that no page scrolls.
    cx.simulate_resize(size(px(1200.), px(6000.)));
    cx.update(|_, cx| settings::open(cx, "appearance"));
    wait_until(cx, |cx| cx.find("settings").is_some());
    cx.press("/");
    let pages = [
        "appearance",
        "alerts",
        "keymap",
        "updates",
        "agents",
        "chat",
        "asks",
        "usage",
        "accounts",
        "remote",
        "env",
        "repositories",
        "workspace",
        "files",
        "plugins",
        "catalog",
    ];
    for page in pages {
        let row = format!("settings.nav.{page}");
        let [there, called] = settings::found_by(page);
        assert!(!there.is_empty() || !called.is_empty(), "{page}");
        for word in there.iter().chain(&called) {
            cx.press("secondary-a");
            cx.input(word);
            assert!(
                cx.find(row.clone()).is_some(),
                "{word} does not find {page}"
            );
        }
        cx.update(|_, cx| settings::open(cx, page));
        for word in there {
            let stands = |cx: &mut VisualTestContext| {
                let texts = row_texts(cx, "settings.body");
                texts.iter().any(|t| t.contains(word))
            };
            wait_until_or(cx, stands, |cx| {
                format!("{word}: {:?}", row_texts(cx, "settings.body"))
            });
        }
    }

    // What a repository has on its own page is found by its name.
    cx.press("secondary-a");
    cx.input("sharing");
    let found = row_texts(cx, "settings.nav");
    assert_eq!(found, ["api", "Sharing"]);
    cx.press("enter");
    wait_until(cx, |cx| {
        cx.find("settings").is_none() && cx.find("sharing.local").is_some()
    });
}

#[gpui_kit::test]
fn forks_and_the_trusted_remote_wait_until_agents_may_work(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
    });
    cx.update(|_, cx| settings::open_repositories(cx, None));
    let off = |cx: &mut VisualTestContext| {
        let forks = cx.find("repos.default.forks").unwrap();
        forks.disabled() == Some(true)
    };
    wait_until(cx, |cx| cx.find("repos.default.forks").is_some());
    assert!(off(cx));
    reveal_setting(cx, "repos.default.trust");
    cx.click("repos.default.trust");
    wait_until(cx, |cx| !off(cx));
}

#[gpui_kit::test]
fn the_groups_of_settings_are_at_the_top_and_open_their_pages(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    cx.simulate_resize(size(px(1200.), px(800.)));
    cx.press("secondary-,");
    wait_until(cx, |cx| cx.find("settings").is_some());
    let picked = |cx: &mut TestApp, group: &str| {
        let tab = cx.find(format!("settings.group.{group}")).unwrap();
        tab.selected() == Some(true)
    };
    assert!(picked(cx, "general"));
    assert!(cx.find("settings.nav.accounts").is_none());
    for (group, page) in [
        ("agents", "settings.nav.agents"),
        ("connections", "settings.nav.accounts"),
        ("repositories", "settings.nav.repositories"),
        ("plugins", "settings.nav.plugins"),
    ] {
        cx.click(ElementId::from(format!("settings.group.{group}")));
        settle(cx);
        assert!(picked(cx, group), "{group}");
        assert_eq!(cx.find(page).unwrap().selected(), Some(true), "{group}");
    }

    // The keys go through the pages of all groups, and a search looks in all of them.
    cx.click("settings.group.general");
    for _ in 0..4 {
        cx.press("j");
    }
    assert!(picked(cx, "agents"));
    cx.press("/");
    cx.input("agents");
    for page in ["settings.nav.agents", "settings.nav.repositories"] {
        assert!(cx.find(page).is_some(), "{page}");
    }
    // Escape clears the words first, and closes Settings only then.
    cx.press("escape");
    assert!(cx.find("settings.nav.repositories").is_none());
    cx.click("settings.group.general");
    assert!(cx.find("settings.nav.usage").is_none());

    // In a narrow window every group can be reached.
    cx.simulate_resize(size(px(420.), px(700.)));
    cx.update(|_, cx| settings::open(cx, "plugins"));
    settle(cx);
    let tab = cx.find("settings.group.plugins").unwrap();
    assert!(tab.visible() && tab.bounds().right() <= px(420.));
}

#[gpui_kit::test]
fn project_list_filters_in_settings_nav(cx: &mut TestAppContext) {
    use detached_core::settings::repo_defaults::{self, ExceptionEdit};

    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        repo(sb, "web");
        repo(sb, "docs");
    });
    wait_until(cx, |cx| cx.workspace(|w, cx| w.view(cx).repos().len() == 3));
    let (ws, web) = cx.workspace(|w, cx| {
        let ws = w.view(cx).scope().id().workspace.clone();
        let web = w
            .view(cx)
            .repos()
            .iter()
            .find(|r| r.name == "web")
            .unwrap()
            .path
            .clone();
        (ws, web)
    });
    // The menu has Repositories once; individual repositories leave the menu.
    cx.press("secondary-,");
    wait_until(cx, |cx| cx.find("settings").is_some());
    cx.click("settings.group.repositories");
    let items = nav(cx);
    assert_eq!(
        items
            .iter()
            .filter(|i| i.as_str() == "Repositories")
            .count(),
        1
    );
    assert!(!items.contains(&"api".to_string()));
    assert!(!items.contains(&"web".to_string()));
    assert!(!items.contains(&"docs".to_string()));

    // Search finds shared settings by their names.
    cx.press("/");
    cx.input("Finished work");
    wait_until(cx, |cx| {
        cx.find("settings.nav.repositories")
            .is_some_and(|e| e.selected() == Some(true))
            && cx.find("settings.repositories").is_some()
    });

    // Adding an exception for `web` makes search find `web` by its name and unfold it.
    cx.update(|_, cx| {
        let edit = kernel::calls::SettingsEdit::RepoException {
            workspace: ws.clone(),
            repo: web.clone(),
            edit: ExceptionEdit::Fetch(Some(false)),
        };
        kernel::workspace::Workspace::get(cx)
            .scope()
            .edit_settings(cx, edit)
            .detach();
    });
    wait_until(cx, |cx| {
        cx.settings(|s| repo_defaults::effective(s, &ws, &web).has_own())
    });
    cx.press("secondary-a");
    cx.input("web");
    wait_until(cx, |cx| {
        cx.find(("settings.nav.exception", 0usize))
            .is_some_and(|e| e.label() == Some("web"))
            && cx.find(("repos.exception.body", 0usize)).is_some()
    });
    let filtered = nav(cx);
    assert!(!filtered.contains(&"api".to_string()));
    assert!(!filtered.contains(&"docs".to_string()));
}

#[gpui_kit::test]
fn project_page_shows_its_sections_for_the_selected_repo(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        repo(sb, "web");
    });
    let (api, web) = cx.workspace(|w, cx| {
        let find = |n| {
            w.view(cx)
                .repos()
                .iter()
                .find(|r| r.name == n)
                .unwrap()
                .path
                .clone()
        };
        (find("api"), find("web"))
    });

    cx.update(|_, cx| settings::open_project(cx, api.clone()));
    wait_until(cx, |cx| {
        cx.find("repository.settings").is_some()
            && cx.find("repository.tab.worktrees").is_some()
            && cx.find("repository.tab.sharing").is_some()
            && cx.find("settings.repo.none").is_some()
            && cx
                .find("project.overview.path")
                .is_some_and(|e| e.label() == Some(api.as_str()))
    });
    for sec in [
        "repository.settings.shared",
        "project.overview.place",
        "settings.repo.none",
        "project.remove.row",
    ] {
        assert!(cx.find(sec).is_some(), "missing {sec}");
    }
    assert_eq!(
        cx.find("repository.settings.shared.state")
            .and_then(|e| e.label().map(String::from))
            .as_deref(),
        Some("As in every repository")
    );
    // The link opens the settings of this repository, and a change there is its own.
    cx.click("repository.settings.shared.open");
    wait_until(cx, |cx| cx.find("settings.repositories").is_some());
    let fetch = ("repos.exception.fetch", 0usize);
    reveal_setting(cx, fetch);
    cx.click(fetch);
    let own = |s: &detached_core::settings::Settings, repo: &str| {
        detached_core::settings::repo_defaults::effective(s, &s.workspaces[0].id, repo).fetch
    };
    wait_until(cx, |cx| cx.settings(|s| own(s, &api).is_own()));
    assert!(cx.settings(|s| !own(s, &web).is_own()));
    // Changed back it is as in every repository, and its row stays under the pointer.
    cx.click(fetch);
    wait_until(cx, |cx| cx.settings(|s| !own(s, &api).is_own()));
    settle(cx);
    assert!(cx.find(fetch).is_some());

    cx.update(|_, cx| settings::open_project(cx, web.clone()));
    wait_until(cx, |cx| {
        cx.find("settings").is_none()
            && cx
                .find("project.overview.path")
                .is_some_and(|e| e.label() == Some(web.as_str()))
    });
}

#[gpui_kit::test]
fn project_settings_from_repo_context_menu_and_palette_opens_that_repo(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        repo(sb, "web");
    });
    let (api, web) = cx.workspace(|w, cx| {
        let find = |n| {
            w.view(cx)
                .repos()
                .iter()
                .find(|r| r.name == n)
                .unwrap()
                .path
                .clone()
        };
        (find("api"), find("web"))
    });
    cx.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    open_repositories(cx);
    pick_for_repo(cx, &web, "settings");
    wait_until(cx, |cx| {
        cx.find("repository.settings").is_some()
            && cx
                .find("project.overview.path")
                .is_some_and(|e| e.label() == Some(web.as_str()))
    });

    cx.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "settings.project"));
    wait_until(cx, |cx| {
        cx.find("project.overview.path")
            .is_some_and(|e| e.label() == Some(api.as_str()))
    });
}

#[gpui_kit::test]
fn a_section_with_its_own_environments_says_so(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
    });
    cx.update(|_, cx| settings::open(cx, "repositories"));
    wait_until(cx, |cx| cx.find("repos.exceptions.empty").is_some());
    reveal_setting(cx, "repos.exceptions.add");
    cx.click("repos.exceptions.add");
    wait_until(cx, |cx| {
        cx.find(("repos.exceptions.pick", 0usize)).is_some()
    });
    cx.click(("repos.exceptions.pick", 0usize));
    wait_until(cx, |cx| {
        cx.find(("repos.exception.env.toggle", 0usize)).is_some()
    });
    reveal(cx, "settings.body", ("repos.exception.env.toggle", 0usize));
    cx.click(("repos.exception.env.toggle", 0usize));
    wait_until(cx, |cx| cx.find("ex.0.env.new").is_some());
    reveal_setting(cx, "ex.0.env.new");
    cx.click("ex.0.env.new");
    for (field, text) in [
        ("ex.0.env.name", "dev"),
        ("ex.0.env.var.0.name", "PORT"),
        ("ex.0.env.var.0.value", "4001"),
    ] {
        reveal_setting(cx, field);
        cx.click(field);
        cx.input(text);
    }
    reveal_setting(cx, "ex.0.env.save");
    cx.click("ex.0.env.save");
    wait_until(cx, |cx| {
        cx.find(("repos.exception.diff", 0usize))
            .and_then(|e| e.label().map(String::from))
            .as_deref()
            == Some("Environments: dev")
    });
    assert!(cx.find("repos.exception.0.env.reset").is_some());

    // Values that go for good are asked about first.
    reveal(cx, "settings.body", ("repos.exception.toggle", 0usize));
    cx.click(("repos.exception.toggle", 0usize));
    let has_values = |cx: &mut gpui_kit::VisualTestContext| {
        let repo = cx.workspace(|w, cx| w.view(cx).repos()[0].path.clone());
        let core = cx.update(|_, cx| kernel::core(cx).clone());
        detached_core::secrets::values_for(&core, "dev", repo.as_ref()).is_ok()
    };
    for (answer, kept) in [("env.clear.cancel", true), ("env.clear.go", false)] {
        reveal_setting(cx, "repos.exception.0.all.reset");
        cx.click("repos.exception.0.all.reset");
        wait_until(cx, |cx| cx.find(answer).is_some());
        let asks = cx
            .find("env.clear")
            .and_then(|e| e.label().map(String::from));
        assert_eq!(asks.as_deref(), Some("Remove the environments of api?"));
        assert!(has_values(cx));
        cx.click(answer);
        settle(cx);
        wait_until(cx, |cx| {
            has_values(cx) == kept && cx.find("repos.exceptions.empty").is_none() == kept
        });
    }
}

#[gpui_kit::test]
fn an_agent_that_is_off_is_one_line(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    cx.update(|_, cx| settings::open(cx, "agents"));
    wait_until(cx, |cx| cx.find("agents.claude.more").is_some());
    assert_eq!(
        cx.find("agents.codex.state")
            .and_then(|e| e.label().map(String::from)),
        Some("Off".into())
    );
    assert!(cx.find("agents.codex.more").is_none());
    let row = cx.find("agents.codex.row").unwrap().bounds().size.height;
    assert!(row <= px(64.), "an agent that is off is one row: {row:?}");

    cx.click("agents.codex.enabled");
    wait_until(cx, |cx| cx.find("agents.codex.more").is_some());
    cx.click("agents.codex.more");
    wait_until(cx, |cx| cx.find("agents.codex.through").is_some());
    assert!(cx.find("agents.codex.path").is_some());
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
    wait_until(cx, |cx| cx.workspace(|w, cx| w.view(cx).repos().len() == 2));
    let (main, wt) = cx.workspace(|w, cx| {
        let main = w
            .view(cx)
            .repos()
            .iter()
            .find(|r| r.worktree_of.is_none())
            .unwrap()
            .path
            .clone();
        let wt = w
            .view(cx)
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
    open_repositories(cx);
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "settings.project"));
    wait_until(cx, |cx| {
        cx.find("repository.settings").is_some()
            && cx
                .find("project.overview.path")
                .is_some_and(|e| e.label() == Some(main.as_str()))
    });

    cx.update(|w, cx| pages::open(pages::REPOSITORIES, w, cx));
    cx.update(|_, cx| settings::open_project(cx, wt));
    wait_until(cx, |cx| {
        cx.find("project.overview.path")
            .is_some_and(|e| e.label() == Some(main.as_str()))
    });
}

#[gpui_kit::test]
fn a_workspace_with_nothing_removed_says_nothing_of_it_and_hidden_rows_are_one_line(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app(cx);
    cx.update(|_, cx| settings::open(cx, "workspace"));
    wait_until(cx, |cx| cx.find("settings.workspace.empty").is_some());
    assert!(cx.find(("settings.excluded", 0usize)).is_none());

    cx.update(|_, cx| settings::open(cx, "files"));
    wait_until(cx, |cx| cx.find("files.hidden.input").is_some());
    for (i, pat) in [".claude", "*.log"].into_iter().enumerate() {
        cx.click("files.hidden.input");
        cx.input(pat);
        cx.click("files.hidden.add");
        let id = format!("files.hidden.remove.{i}");
        wait_until(cx, |cx| {
            cx.find(id.clone())
                .is_some_and(|b| b.disabled() != Some(true))
        });
    }
    let row = cx.find("files.hidden.row.0").unwrap().bounds();
    assert!(
        row.size.height <= px(52.),
        "hidden entry row stays single-line without repeated subtitle: {row:?}"
    );
}

#[gpui_kit::test]
fn a_repository_says_where_finished_work_goes_and_what_it_passes(cx: &mut TestAppContext) {
    use std::path::Path;

    use detached_core::git::pull::auto_fetches;
    use detached_core::processes::{self, Agents, gate};
    use detached_core::sessions::tasks::Goes;

    let cx = &mut open_app_with(cx, |sb| {
        let api = repo(sb, "api");
        let web = repo(sb, "web");
        let scripts = r#"{"scripts":{"test":"node test.js"}}"#;
        sb.commit(&api, "package.json", scripts, "scripts");
        sb.commit(&web, "README.md", "web\n", "web");
    });
    wait_until(cx, |cx| cx.workspace(|w, cx| w.view(cx).repos().len() == 2));
    let (api, web) = cx.workspace(|w, cx| {
        let find = |n| {
            w.view(cx)
                .repos()
                .iter()
                .find(|r| r.name == n)
                .unwrap()
                .path
                .clone()
        };
        (find("api"), find("web"))
    });
    let check = |cx: &mut TestApp, path: &str| {
        let core = cx.update(|_, cx| kernel::core(cx).clone());
        let entry = processes::entry(&core, Path::new(path), gate::NAME).unwrap();
        entry.map(|e| e.def.unwrap()).map(|d| (d.command, d.agents))
    };
    let state = |cx: &mut VisualTestContext| {
        cx.find("repos.default.check.state")
            .and_then(|e| e.label().map(String::from))
    };

    // Changing the shared defaults at the top changes both repositories at once.
    cx.update(|_, cx| settings::open(cx, "repositories"));
    wait_until(cx, |cx| cx.find("repos.default.goes.row").is_some());
    assert_eq!(
        cx.find("repos.exceptions.empty")
            .and_then(|e| e.label().map(String::from))
            .as_deref(),
        Some("Every repository uses these settings.")
    );
    reveal_setting(cx, "repos.default.goes.row");
    cx.update(|w, cx| w.within("repos.default.goes").click(("option", 1usize), cx));
    wait_until(cx, |cx| {
        cx.settings(|s| Goes::of(s, &api) == Goes::Main && Goes::of(s, &web) == Goes::Main)
    });
    cx.click("repos.default.fetch");
    wait_until(cx, |cx| {
        cx.settings(|s| !auto_fetches(s, &api) && !auto_fetches(s, &web))
    });

    reveal_setting(cx, "repos.default.check.change");
    cx.click("repos.default.check.change");
    wait_until(cx, |cx| cx.find("repos.default.check.command").is_some());
    cx.click("repos.default.check.command");
    cx.input("make check");
    cx.press("enter");
    wait_until(cx, |cx| state(cx).as_deref() == Some("make check"));
    assert_eq!(check(cx, &api), Some(("make check".into(), Agents::Start)));
    assert_eq!(check(cx, &web), Some(("make check".into(), Agents::Start)));

    // Add an exception for `web`: it keeps its own value when defaults change, then goes back.
    reveal_setting(cx, "repos.exceptions.add");
    cx.click("repos.exceptions.add");
    wait_until(cx, |cx| {
        cx.find(("repos.exceptions.pick", 0usize)).is_some()
    });
    let web_item = (0usize..4)
        .find(|&i| {
            cx.find(("repos.exceptions.pick", i))
                .and_then(|e| e.label().map(str::to_owned))
                .as_deref()
                == Some("web")
        })
        .unwrap();
    cx.click(("repos.exceptions.pick", web_item));
    wait_until(cx, |cx| cx.find(("repos.exception.body", 0usize)).is_some());

    reveal(cx, "settings.body", ("repos.exception.fetch", 0usize));
    cx.click(("repos.exception.fetch", 0usize));
    wait_until(cx, |cx| cx.settings(|s| auto_fetches(s, &web)));
    reveal_setting(cx, "repos.exception.0.check.change");
    cx.click("repos.exception.0.check.change");
    wait_until(cx, |cx| {
        cx.find("repos.exception.0.check.command").is_some()
    });
    reveal_setting(cx, "repos.exception.0.check.command");
    cx.click("repos.exception.0.check.command");
    cx.press("secondary-a");
    cx.input("make test");
    cx.press("enter");
    wait_until(cx, |cx| {
        cx.find(("repos.exception.diff", 0usize))
            .and_then(|e| e.label().map(String::from))
            .as_deref()
            == Some("Check: make test, fetch on")
    });

    // Changing the top default again moves `api`, while `web` keeps its exception.
    reveal_setting(cx, "repos.default.fetch");
    cx.click("repos.default.fetch");
    wait_until(cx, |cx| cx.settings(|s| auto_fetches(s, &api)));
    cx.click("repos.default.fetch");
    wait_until(cx, |cx| cx.settings(|s| !auto_fetches(s, &api)));
    assert!(cx.settings(|s| auto_fetches(s, &web)));
    assert_eq!(check(cx, &web), Some(("make test".into(), Agents::Start)));
    assert_eq!(check(cx, &api), Some(("make check".into(), Agents::Start)));

    // The repository's own Settings tab shows what it has of its own.
    cx.update(|_, cx| settings::open_project(cx, web.clone()));
    wait_until(cx, |cx| {
        cx.find("repository.settings.shared.state")
            .and_then(|e| e.label().map(String::from))
            .as_deref()
            == Some("Check: make test, fetch on")
    });
    cx.click("repository.settings.shared.open");
    wait_until(cx, |cx| cx.find(("repos.exception.body", 0usize)).is_some());

    // Going back to the default restores shared values and empties Exceptions.
    reveal_setting(cx, "repos.exception.0.fetch.reset");
    cx.click("repos.exception.0.fetch.reset");
    wait_until(cx, |cx| cx.settings(|s| !auto_fetches(s, &web)));
    reveal_setting(cx, "repos.exception.0.check.reset");
    cx.click("repos.exception.0.check.reset");
    wait_until(cx, |cx| cx.find("repos.exceptions.empty").is_some());
    assert_eq!(check(cx, &web), Some(("make check".into(), Agents::Start)));

    // Clearing the default check removes it from both repositories.
    reveal_setting(cx, "repos.default.check.change");
    cx.click("repos.default.check.change");
    wait_until(cx, |cx| cx.find("repos.default.check.remove").is_some());
    cx.click("repos.default.check.remove");
    wait_until(cx, |cx| state(cx).is_some_and(|s| s.starts_with("None.")));
    assert_eq!(check(cx, &api), None);
    assert_eq!(check(cx, &web), None);
}

#[gpui_kit::test]
fn repositories_settings_groups_exceptions_holds_trust_whole_and_resets_with_back_to_default(
    cx: &mut TestAppContext,
) {
    use detached_core::api;
    use detached_core::settings::repo_defaults;
    use gpui_kit::base::test_support::texts;

    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "acme/api");
        repo(sb, "acme/web");
        repo(sb, "beta/api");
        repo(sb, "beta/web");
        let notes = sb.path("notes");
        std::fs::create_dir_all(&notes).unwrap();
        sb.git(&notes, &["init", "-q", "-b", "main"]);
        sb.commit(&notes, "README.md", "notes\n", "init");
        api::add_folder(&sb.state, None, notes.display().to_string()).unwrap();
    });
    let acme_api = cx.sb.path("repos/acme/api").display().to_string();

    cx.update(|_, cx| settings::open(cx, "repositories"));
    wait_until(cx, |cx| cx.find("settings.repositories").is_some());

    // Trust default holds forks and remote branch.
    reveal_setting(cx, "repos.default.trust");
    cx.click("repos.default.trust");
    wait_until(cx, |cx| {
        cx.find("repos.default.forks").unwrap().disabled() != Some(true)
    });
    reveal_setting(cx, "repos.default.remote");
    cx.click("repos.default.remote");
    cx.input("upstream");
    cx.click("repos.default.remote.save");
    wait_until(cx, |cx| {
        cx.settings(|s| {
            let ws = &s.workspaces[0].id;
            repo_defaults::defaults_of(s, ws).trust.remote.as_deref() == Some("upstream")
        })
    });

    // Add an exception menu groups by product folder; exceptions list groups the same way.
    reveal_setting(cx, "repos.exceptions.add");
    cx.click("repos.exceptions.add");
    wait_until(cx, |cx| {
        cx.find(("repos.exceptions.pick", 0usize)).is_some()
    });
    let menu_groups = cx.update(|w, cx| {
        w.render_frame(cx);
        let words = texts(w);
        ["acme", "beta", "Other folders"]
            .into_iter()
            .all(|g| words.iter().any(|t| t.visible() && t.text() == g))
    });
    assert!(menu_groups, "Add an exception menu groups by folder");
    cx.click(("repos.exceptions.pick", 0usize));
    wait_until(cx, |cx| cx.find(("repos.exception.body", 0usize)).is_some());

    reveal(cx, "settings.body", ("repos.exception.remote", 0usize));
    cx.click(("repos.exception.remote", 0usize));
    cx.press("secondary-a");
    cx.input("company");
    cx.click(("repos.exception.remote.save", 0usize));
    let differs = |cx: &mut VisualTestContext, what: &str| {
        let says = cx.find(("repos.exception.diff", 0usize));
        says.is_some_and(|e| e.label() == Some(what))
    };
    wait_until(cx, |cx| differs(cx, "Agents may work here (company)"));
    reveal(cx, "settings.body", ("repos.exception.forks", 0usize));
    cx.click(("repos.exception.forks", 0usize));
    wait_until(cx, |cx| {
        differs(cx, "Agents may work here (company, with forks)")
    });
    assert!(cx.settings(|s| {
        let ws = &s.workspaces[0].id;
        let t = repo_defaults::effective(s, ws, &acme_api).trust.value;
        t.trusted && t.forks && t.remote.as_deref() == Some("company")
    }));

    // Add beta/api too: exceptions list shows acme and beta headings.
    reveal_setting(cx, "repos.exceptions.add");
    cx.click("repos.exceptions.add");
    wait_until(cx, |cx| {
        cx.find(("repos.exceptions.pick", 1usize)).is_some()
    });
    cx.click(("repos.exceptions.pick", 1usize));
    wait_until(cx, |cx| {
        cx.find(("repos.exceptions.group", 1usize)).is_some()
    });
    assert_eq!(
        cx.find(("repos.exceptions.group", 0usize))
            .and_then(|e| e.label().map(String::from))
            .as_deref(),
        Some("acme")
    );
    assert_eq!(
        cx.find(("repos.exceptions.group", 1usize))
            .and_then(|e| e.label().map(String::from))
            .as_deref(),
        Some("beta")
    );

    // A folded exception goes back to the default whole.
    reveal(cx, "settings.body", ("repos.exception.toggle", 0usize));
    assert!(cx.find("repos.exception.0.all.reset").is_none());
    cx.click(("repos.exception.toggle", 0usize));
    reveal_setting(cx, "repos.exception.0.all.reset");
    assert_eq!(
        cx.find("repos.exception.0.all.reset")
            .and_then(|e| e.label().map(String::from))
            .as_deref(),
        Some("Back to the default")
    );
    cx.click("repos.exception.0.all.reset");
    wait_until(cx, |cx| {
        cx.settings(|s| {
            let ws = &s.workspaces[0].id;
            !repo_defaults::effective(s, ws, &acme_api).has_own()
        })
    });
}

#[gpui_kit::test]
fn a_repository_is_only_read_from_the_page_of_workspaces(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        repo(sb, "app");
    });
    let app = cx.sb.path("repos/app").display().to_string();
    cx.update(|_, cx| settings::open(cx, "workspace"));
    wait_until(cx, |cx| cx.find("settings.workspace.base.add").is_some());
    cx.click("settings.workspace.base.add");
    cx.click(("settings.workspace.base.pick", 1usize));
    wait_until(cx, |cx| cx.workspace(|w, cx| w.view(cx).is_read_only(&app)));
    let base = ("settings.workspace.base", 0usize);
    wait_until(cx, |cx| {
        cx.find(base).is_some_and(|row| row.label() == Some("app"))
    });
    cx.update(|w, cx| w.within(base).click("remove", cx));
    wait_until(cx, |cx| {
        cx.workspace(|w, cx| !w.view(cx).is_read_only(&app))
    });
}
