use std::path::Path;

use crate::common::*;
use detached_app::settings;
use detached_core::processes::{self, Agents, Definition};
use detached_core::secrets;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{TestAppContext, VisualTestContext, px, size};
use kernel::doc::Doc;

fn label(cx: &mut VisualTestContext, id: &str) -> String {
    let e = cx.find(id.to_string());
    e.and_then(|e| e.label().map(String::from))
        .unwrap_or_default()
}

fn wait_label(cx: &mut VisualTestContext, id: &str, want: &str) {
    wait_until(cx, |cx| label(cx, id) == want);
}

fn row_has(cx: &mut VisualTestContext, id: &str, needle: &str) -> bool {
    row_texts(cx, id.to_owned())
        .iter()
        .any(|t| t.contains(needle))
}

fn wait_row(cx: &mut VisualTestContext, name: &str, state: &str) {
    let id = format!("processes.row.{name}");
    wait_until(cx, |cx| label(cx, &id) == name && row_has(cx, &id, state));
}

/// The app on repo `main`, current, with the Processes app shown.
fn open(cx: &mut TestAppContext, seed: impl FnOnce(&Sandbox, &Path)) -> TestApp {
    let mut app = open_app_with(cx, |sb| {
        let main = repo(sb, "main");
        seed(sb, &main);
    });
    let main = app.sb.path("repos/main").display().to_string();
    app.workspace(|w, cx| w.set_current(Some(main), cx));
    open_tab(&mut app, "bottom.Processes");
    app
}

fn core(cx: &mut VisualTestContext) -> std::sync::Arc<detached_core::state::AppState> {
    cx.update(|_, cx| kernel::core(cx).clone())
}

fn open_form(cx: &mut VisualTestContext) {
    wait_until(cx, |cx| cx.find("processes.new").is_some());
    cx.click("processes.new");
}

fn more(cx: &mut VisualTestContext) {
    cx.click("processes.more");
    wait_until(cx, |cx| cx.find("processes.ready").is_some());
}

fn type_in(cx: &mut VisualTestContext, id: &str, text: &str) {
    cx.click(id.to_string());
    cx.input(text);
}

#[gpui_kit::test]
fn a_saved_process_stands_on_the_sharing_tab_that_was_open_before(cx: &mut TestAppContext) {
    let cx = &mut open(cx, |_, _| {});
    let repo = cx.sb.path("repos/main").display().to_string();
    open_repo_tab(cx, &repo, "sharing");
    wait_until(cx, |cx| cx.find("sharing.local").is_some());
    cx.click("repository.tab.processes");
    open_form(cx);
    type_in(cx, "processes.name", "dev");
    type_in(cx, "processes.command", "make watch");
    cx.click("processes.save");
    wait_until(cx, |cx| cx.find("processes.row.dev").is_some());
    cx.click("repository.tab.sharing");
    wait_until(cx, |cx| {
        cx.find("sharing.processes.dev.toml.Local").is_some()
    });
}

#[gpui_kit::test]
fn previewing_and_cancelling_a_check_leaves_its_definition_for_explicit_save_and_sharing(
    cx: &mut TestAppContext,
) {
    use detached_core::store::{Kind, RepoStore, Scope};
    use std::fs;

    let cx = &mut open(cx, |sb, main| {
        let web = main.join("web");
        fs::create_dir(&web).unwrap();
        fs::write(
            web.join("package.json"),
            r#"{"scripts":{"lint":"touch ran","test":"node --test"}}"#,
        )
        .unwrap();
        fs::write(main.join("pnpm-lock.yaml"), "").unwrap();
        RepoStore::open(&sb.state, main)
            .unwrap()
            .set_default(&sb.state, Kind::Processes, Scope::Shared)
            .unwrap();
    });
    let repo = cx.sb.path("repos/main");
    let path = repo.join(".detached/processes/check.toml");
    wait_until(cx, |cx| {
        cx.find(("processes.check.preview", 1usize)).is_some()
    });
    assert!(cx.find("processes.empty").is_some());
    cx.click("processes.check.add");
    assert_eq!(field_value(cx, "processes.name").as_deref(), Some("check"));
    cx.click("processes.cancel");
    wait_until(cx, |cx| {
        cx.find(("processes.check.preview", 1usize)).is_some()
    });
    cx.click(("processes.check.preview", 0usize));
    wait_label(cx, "processes.check.command", "pnpm run lint");
    assert_eq!(
        label(cx, "processes.check.folder"),
        format!("Working directory · {}", repo.join("web").display())
    );
    assert_eq!(
        label(cx, "processes.check.script"),
        "Package script · touch ran"
    );
    cx.click("processes.check.cancel");
    wait_until(cx, |cx| cx.find("processes.check.save").is_none());
    assert!(!path.exists() && processes::list(&core(cx), &repo).unwrap().is_empty());
    cx.click(("processes.check.preview", 0usize));
    wait_label(cx, "processes.check.command", "pnpm run lint");
    cx.click("processes.check.save");
    wait_until(cx, |cx| cx.find("processes.untrusted").is_some());
    assert!(label(cx, "processes.untrusted").contains("Sharing"));
    assert!(cx.find("processes.check.missing").is_none());
    let written = fs::read(&path).unwrap();
    assert!(processes::get(&core(cx), &repo, "check").is_err());
    cx.click("processes.sharing");
    wait_until(cx, |cx| {
        cx.find("sharing.processes.check.toml.Shared.accept")
            .is_some()
    });
    assert!(row_texts(cx, "sharing.body").contains(&"Sharing of main".into()));
    cx.click("sharing.processes.check.toml.Shared.accept");
    reveal_setting(cx, "sharing.processes.check.toml.Shared.confirm");
    assert_sharing_preview(cx, "pnpm run lint");
    cx.click("sharing.processes.check.toml.Shared.confirm");
    wait_until(cx, |cx| processes::get(&core(cx), &repo, "check").is_ok());
    assert_eq!(fs::read(&path).unwrap(), written);
    let def = processes::get(&core(cx), &repo, "check").unwrap();
    assert_eq!(
        (def.command.as_str(), def.folder.as_str(), def.agents),
        ("pnpm run lint", "web", Agents::Start)
    );
    assert!(!repo.join("web/ran").exists());

    // The check runs only where agents may work, and its row lets them.
    cx.press("escape");
    let main = repo.display().to_string();
    assert!(!detached_core::council::marks::covers(&core(cx), &main));
    wait_until(cx, |cx| cx.find("processes.start.check").is_some());
    if cx.find("processes.allow").is_none() {
        cx.click("processes.row.check");
    }
    cx.click("processes.allow");
    wait_until(cx, |cx| {
        detached_core::council::marks::covers(&core(cx), &main)
            && cx.find("processes.allow").is_none()
    });
}

#[gpui_kit::test]
fn a_failed_process_refresh_replaces_cached_empty_hints_and_retry_recovers(
    cx: &mut TestAppContext,
) {
    let cx = &mut open(cx, |_, main| {
        std::fs::write(
            main.join("package.json"),
            r#"{"scripts":{"test":"node --test"}}"#,
        )
        .unwrap();
    });
    wait_until(cx, |cx| {
        cx.find(("processes.check.preview", 0usize)).is_some()
    });
    let repo = cx.sb.path("repos/main");
    let store = detached_core::store::RepoStore::open(&core(cx), &repo).unwrap();
    let local = store.local.join("local");
    std::fs::create_dir_all(&local).unwrap();
    let invalid = local.join("processes");
    std::fs::write(&invalid, "not a directory").unwrap();
    cx.update(|_, cx| {
        kernel::proc::definitions(cx, repo.to_str().unwrap()).update(cx, |d, cx| d.refresh(cx));
    });
    wait_until(cx, |cx| cx.find("processes.load.error").is_some());
    assert!(cx.find("processes.empty").is_none() && cx.find("processes.check.missing").is_none());
    assert!(cx.find(("processes.check.preview", 0usize)).is_none());
    std::fs::remove_file(&invalid).unwrap();
    cx.click("processes.retry");
    wait_until(cx, |cx| {
        cx.find(("processes.check.preview", 0usize)).is_some()
    });
    assert!(cx.find("processes.load.error").is_none());
}

#[gpui_kit::test]
fn the_process_list_fits_a_wide_page_and_a_narrow_split(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let main = repo(sb, "main");
        for name in ["web", "worker"] {
            let def = Definition {
                name: name.into(),
                command: "echo up".into(),
                ..Default::default()
            };
            processes::save(&sb.state, &main, &def).unwrap();
        }
    });
    let repo = cx.sb.path("repos/main").display().to_string();
    cx.workspace(|w, cx| w.show(Doc::Process { repo }, cx));
    wait_until(cx, |cx| cx.find("processes.row.worker").is_some());

    cx.simulate_resize(size(px(1400.), px(900.)));
    settle(cx);
    let web = cx.find("processes.row.web").unwrap().bounds();
    assert!(
        web.size.width <= px(741.),
        "wide column exceeded 740px: {web:?}"
    );
    assert!(cx.find("processes.detail").is_none());
    cx.click("processes.row.web");
    wait_until(cx, |cx| cx.find("processes.detail").is_some());
    let web = cx.find("processes.row.web").unwrap().bounds();
    let detail = cx.find("processes.detail").unwrap().bounds();
    let worker = cx.find("processes.row.worker").unwrap().bounds();
    assert!(web.bottom() <= detail.top() + px(1.));
    assert!(detail.bottom() <= worker.top() + px(1.));

    cx.simulate_resize(size(px(800.), px(900.)));
    settle(cx);
    let pane = cx.find("processes").unwrap().bounds();
    for button in ["processes.start.web", "processes.delete"] {
        let button = cx.find(button).unwrap();
        assert!(button.visible() && button.bounds().right() <= pane.right() + px(1.));
    }
}

#[gpui_kit::test]
fn two_process_splits_keep_independent_row_selection(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        define(sb, "main", "web");
        define(sb, "other", "worker");
    });
    cx.simulate_resize(size(px(1800.), px(900.)));
    let main = cx.sb.path("repos/main").display().to_string();
    let other = cx.sb.path("repos/other").display().to_string();
    cx.workspace(|w, cx| w.show(Doc::Process { repo: main }, cx));
    wait_until(cx, |cx| cx.find("processes.row.web").is_some());
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "pane.splitDown"));
    cx.workspace(|w, cx| w.show(Doc::Process { repo: other }, cx));
    wait_until(cx, |cx| cx.find("processes.row.worker").is_some());

    cx.click("processes.row.worker");
    wait_until(cx, |cx| cx.find("processes.detail").is_some());
    assert_eq!(label(cx, "processes.detail"), "worker");
    assert_eq!(
        cx.find("processes.row.web").unwrap().selected(),
        Some(false)
    );
    assert_eq!(
        cx.find("processes.row.worker").unwrap().selected(),
        Some(true)
    );
}

fn define(sb: &Sandbox, checkout: &str, name: &str) {
    let def = Definition {
        name: name.into(),
        command: "echo up".into(),
        ..Default::default()
    };
    processes::save(&sb.state, &repo(sb, checkout), &def).unwrap();
}

fn dev_process() -> Definition {
    Definition {
        name: "dev".into(),
        command: "make serve".into(),
        folder: "server".into(),
        profile: Some("development".into()),
        ready: Some("listening".into()),
        agents: Agents::Read,
    }
}

#[gpui_kit::test]
fn a_duplicate_process_keeps_the_draft_for_a_different_name(cx: &mut TestAppContext) {
    let original = dev_process();
    let cx = &mut open(cx, |sb, main| {
        processes::save(&sb.state, main, &original).unwrap();
        secrets::save(&sb.state, "preview", &[("PORT".into(), "3001".into())]).unwrap();
    });
    let state = core(cx);
    let main = cx.sb.path("repos/main");
    wait_row(cx, "dev", "Stopped");
    open_form(cx);
    type_in(cx, "processes.name", "dev");
    type_in(cx, "processes.command", "make watch");
    type_in(cx, "processes.folder", "client");
    more(cx);
    type_in(cx, "processes.ready", "watching");
    cx.click("processes.profile");
    settle(cx);
    let preview_opt = (0usize..4)
        .find(|&i| {
            cx.find(("option", i))
                .is_some_and(|e| e.label() == Some("preview"))
        })
        .expect("preview option");
    cx.click(("option", preview_opt));
    cx.click("processes.save");
    wait_until(cx, |cx| cx.find("processes.edit-existing").is_some());
    assert!(label(cx, "processes.name-conflict").contains("\"dev\" already exists"));
    for (id, value) in [
        ("processes.name", "dev"),
        ("processes.command", "make watch"),
        ("processes.folder", "client"),
        ("processes.ready", "watching"),
    ] {
        assert_eq!(field_value(cx, id).as_deref(), Some(value));
    }
    assert_eq!(processes::get(&state, &main, "dev").unwrap(), original);

    cx.click("processes.name");
    cx.press("secondary-a");
    cx.input("preview-dev");
    assert!(cx.find("processes.name-conflict").is_none());
    cx.click("processes.save");
    wait_row(cx, "preview-dev", "Stopped");
    assert_eq!(processes::get(&state, &main, "dev").unwrap(), original);
    assert_eq!(
        processes::get(&state, &main, "preview-dev").unwrap(),
        Definition {
            name: "preview-dev".into(),
            command: "make watch".into(),
            folder: "client".into(),
            profile: Some("preview".into()),
            ready: Some("watching".into()),
            agents: Agents::Off,
        }
    );
}

#[gpui_kit::test]
fn edit_existing_opens_the_process_created_while_new_was_open(cx: &mut TestAppContext) {
    let cx = &mut open(cx, |_, _| {});
    let state = core(cx);
    let main = cx.sb.path("repos/main");
    open_form(cx);
    type_in(cx, "processes.name", "dev");
    type_in(cx, "processes.command", "make watch");
    let original = dev_process();
    processes::create(&state, &main, &original).unwrap();
    cx.click("processes.save");
    wait_until(cx, |cx| cx.find("processes.edit-existing").is_some());
    assert_eq!(
        field_value(cx, "processes.command").as_deref(),
        Some("make watch")
    );
    assert_eq!(processes::get(&state, &main, "dev").unwrap(), original);
    cx.click("processes.edit-existing");
    wait_label(cx, "processes.editing", "dev");
    assert_eq!(
        field_value(cx, "processes.command").as_deref(),
        Some("make serve")
    );
    cx.click("processes.command");
    cx.press("secondary-a");
    cx.input("make test");
    cx.click("processes.save");
    wait_until(cx, |cx| cx.find("processes.save").is_none());
    assert_eq!(
        processes::get(&state, &main, "dev").unwrap(),
        Definition {
            command: "make test".into(),
            ..original
        }
    );
}

#[gpui_kit::test]
fn a_defined_process_runs_to_ready_stops_and_another_shows_its_exit_and_error(
    cx: &mut TestAppContext,
) {
    let cx = &mut open(cx, |_, _| {});
    let serve = if cfg!(windows) {
        "echo listening on 3000 && ping -n 60 127.0.0.1 >NUL"
    } else {
        "echo listening on 3000 && sleep 60"
    };
    open_form(cx);
    type_in(cx, "processes.name", "web");
    type_in(cx, "processes.command", serve);
    more(cx);
    type_in(cx, "processes.ready", "listening on \\d+");
    cx.click("processes.save");
    wait_row(cx, "web", "Stopped");
    assert!(cx.find("processes.dot.web").is_none());
    cx.click("processes.start.web");
    wait_label(cx, "processes.state.web", "Running · ready");
    assert_eq!(label(cx, "processes.dot.web"), "Running · ready");
    assert_eq!(label(cx, "processes.log").trim(), "listening on 3000");
    cx.click("processes.stop.web");
    wait_until(cx, |cx| !row_has(cx, "processes.row.web", "Running"));
    open_form(cx);
    settle(cx);
    type_in(cx, "processes.name", "fail");
    type_in(
        cx,
        "processes.command",
        "echo Error: port 3000 in use && exit 3",
    );
    cx.click("processes.save");
    wait_row(cx, "fail", "Stopped");
    cx.click("processes.start.fail");
    wait_label(cx, "processes.state.fail", "Failed with code 3");
    assert_eq!(label(cx, "processes.dot.fail"), "Failed with code 3");
    assert_eq!(label(cx, "processes.log").trim(), "Error: port 3000 in use");
    let def = processes::get(&core(cx), &cx.sb.path("repos/main"), "fail").unwrap();
    assert_eq!((def.agents, def.profile), (Agents::Off, None));
}

#[cfg(unix)]
#[gpui_kit::test]
fn the_process_panel_uses_the_selected_host_for_edits_controls_and_logs(cx: &mut TestAppContext) {
    use std::sync::Arc;

    use detached_core::api;
    use kernel::remote::{LinkState, Remote};

    let host = cx.new_app();
    let sb = Sandbox::new();
    let checkout = repo(&sb, "host");
    let path = checkout.display().to_string();
    let (workspace, _) = api::add_folder_in(&sb.state, None, path.clone()).unwrap();
    host.update(|cx| kernel::init(Arc::new(sb.state), cx));

    let cx = &mut open(cx, |sb, main| {
        let def = Definition {
            name: "local".into(),
            command: "echo local".into(),
            ..Default::default()
        };
        processes::save(&sb.state, main, &def).unwrap();
    });
    wait_row(cx, "local", "Stopped");
    let remote = host
        .read(|server| cx.update(|_, cx| Remote::loopback("home".into(), workspace, server, cx)));
    wait_until(cx, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let scope = cx.update(|_, cx| remote.read(cx).scope().id().clone());
    cx.workspace(|w, cx| {
        w.switch_scope(&scope, cx);
        w.set_current(Some(path.clone()), cx);
    });
    open_tab(cx, "bottom.Processes");
    assert!(cx.find("processes.row.local").is_none());
    open_form(cx);
    type_in(cx, "processes.name", "web");
    type_in(cx, "processes.command", "echo from-host; exec sleep 60");
    more(cx);
    type_in(cx, "processes.ready", "from-host");
    cx.click("processes.save");
    wait_row(cx, "web", "Stopped");
    cx.click("processes.start.web");
    wait_label(cx, "processes.state.web", "Running · ready");
    wait_label(cx, "processes.log", "from-host");
    host.read(|cx| {
        assert!(
            kernel::proc::get(cx, &path, "web")
                .unwrap()
                .read(cx)
                .running()
        )
    });

    cx.click("processes.stop.web");
    wait_until(cx, |cx| !row_has(cx, "processes.row.web", "Running"));
    host.read(|cx| {
        let host = kernel::core(cx);
        let definition = processes::get(host, &checkout, "web").unwrap();
        assert_eq!(definition.ready.as_deref(), Some("from-host"));
    });
    let local = cx.sb.path("repos/main");
    assert!(processes::get(&core(cx), &local, "local").is_ok());
    assert!(processes::get(&core(cx), &local, "web").is_err());
}

#[gpui_kit::test]
fn letting_agents_start_a_process_says_it_runs_code_as_the_owner_with_the_profile_s_names(
    cx: &mut TestAppContext,
) {
    let cx = &mut open(cx, |sb, main| {
        let vars = [("API_TOKEN".into(), "not-a-real-secret".into())];
        secrets::save(&sb.state, "dev", &vars).unwrap();
        let def = Definition {
            name: "web".into(),
            command: "npm run dev".into(),
            profile: Some("dev".into()),
            ..Default::default()
        };
        processes::save(&sb.state, main, &def).unwrap();
    });
    wait_until(cx, |cx| cx.find("processes.row.web").is_some());
    cx.click("processes.row.web");
    let before = label(cx, "processes.warning");
    assert!(
        before.contains("Start access") && before.contains("outside their sandbox"),
        "{before}"
    );
    let main = cx.sb.path("repos/main");
    let state = core(cx);
    assert_eq!(
        processes::get(&state, &main, "web").unwrap().agents,
        Agents::Off
    );
    cx.update(|w, cx| w.within("processes.agents").click(("option", 2usize), cx));
    // A read during the page's write sees a half-written file and errs; the next poll reads it.
    wait_until(cx, |_| {
        processes::get(&state, &main, "web").is_ok_and(|d| d.agents == Agents::Start)
    });
    let said = label(cx, "processes.warning");
    assert!(
        said.contains("outside their sandbox")
            && said.contains("dev: API_TOKEN")
            && !said.contains("not-a-real-secret"),
        "{said}"
    );
}

#[gpui_kit::test]
fn a_process_form_saves_with_enter_and_keeps_its_words_through_escape(cx: &mut TestAppContext) {
    let cx = &mut open(cx, |_, _| {});
    open_form(cx);
    cx.input("web");
    type_in(cx, "processes.command", "npm run dev");
    cx.press("escape");
    wait_until(cx, |cx| cx.find("processes.form").is_none());
    open_form(cx);
    assert_eq!(field_value(cx, "processes.name").as_deref(), Some("web"));
    assert_eq!(
        field_value(cx, "processes.command").as_deref(),
        Some("npm run dev")
    );
    cx.press("enter");
    wait_row(cx, "web", "Stopped");
    open_form(cx);
    assert_eq!(field_value(cx, "processes.name").as_deref(), Some(""));
}

#[gpui_kit::test]
fn deleting_a_process_asks_in_the_window(cx: &mut TestAppContext) {
    let cx = &mut open(cx, |sb, main| {
        processes::save(&sb.state, main, &dev_process()).unwrap();
    });
    wait_row(cx, "dev", "Stopped");
    cx.click("processes.row.dev");
    cx.click("processes.delete");
    wait_until(cx, |cx| cx.find("processes.confirm").is_some());
    cx.click("processes.confirm.cancel");
    wait_until(cx, |cx| cx.find("processes.confirm").is_none());
    assert!(cx.find("processes.row.dev").is_some());
    cx.click("processes.delete");
    cx.click("processes.confirm.go");
    wait_until(cx, |cx| cx.find("processes.row.dev").is_none());
    assert!(processes::get(&core(cx), &cx.sb.path("repos/main"), "dev").is_err());
}

#[gpui_kit::test]
fn the_env_profiles_page_keeps_values_in_the_store_and_names_in_settings(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    cx.update(|_, cx| settings::open(cx, "env"));
    settle(cx);
    cx.click("env.new");
    type_in(cx, "env.name", "dev");
    type_in(cx, "env.var.0.name", "API_TOKEN");
    type_in(cx, "env.var.0.value", "not-a-real-secret-11");
    cx.click("env.add");
    type_in(cx, "env.var.1.name", "PORT");
    type_in(cx, "env.var.1.value", "3000");
    cx.click("env.save");
    wait_label(cx, "env.vars.dev", "API_TOKEN, PORT");
    wait_until(cx, |cx| cx.find("env.save").is_none());
    cx.click("env.edit.dev");
    type_in(cx, "env.var.1.value", "4000");
    cx.click("env.save");
    wait_until(cx, |cx| cx.find("env.save").is_none());
    let values = secrets::values(&core(cx), "dev").unwrap();
    let want = [("API_TOKEN", "not-a-real-secret-11"), ("PORT", "4000")];
    assert_eq!(values, want.map(|(k, v)| (k.to_string(), v.to_string())));
    let settings = std::fs::read_to_string(cx.sb.state.config_dir.join("settings.json")).unwrap();
    assert!(!settings.contains("not-a-real-secret"), "{settings}");
    cx.click("env.remove.dev");
    cx.click("env.sure.go");
    wait_until(cx, |cx| cx.find("env.profile.dev").is_none());
}

#[gpui_kit::test]
fn a_run_keeps_its_stop_when_its_definition_changes_or_goes(cx: &mut TestAppContext) {
    let serve = if cfg!(windows) {
        "echo up && ping -n 60 127.0.0.1 >NUL"
    } else {
        "echo up && sleep 60"
    };
    let cx = &mut open(cx, |sb, main| {
        for name in ["web", "api"] {
            let def = Definition {
                name: name.into(),
                command: serve.into(),
                ..Default::default()
            };
            processes::save(&sb.state, main, &def).unwrap();
        }
    });
    let main = cx.sb.path("repos/main");
    let path = main.display().to_string();
    let store = detached_core::store::RepoStore::open(&core(cx), &main).unwrap();
    let file = |name: &str| store.local.join(format!("local/processes/{name}.toml"));
    for (name, change) in [("web", true), ("api", false)] {
        let row = format!("processes.row.{name}");
        let start = format!("processes.start.{name}");
        // It is off while the stop before it goes on.
        wait_until(cx, |cx| {
            cx.find(start.clone())
                .is_some_and(|b| b.disabled().is_none())
        });
        cx.click(start);
        wait_label(cx, &format!("processes.state.{name}"), "Running");
        match change {
            true => std::fs::write(file(name), "command = \"echo changed\"\n").unwrap(),
            false => std::fs::remove_file(file(name)).unwrap(),
        }
        cx.update(|_, cx| {
            let defs = kernel::proc::definitions(cx, &path);
            defs.update(cx, |d, cx| d.refresh(cx));
        });
        wait_until(cx, |cx| cx.find("processes.untrusted").is_some());
        cx.click(format!("processes.stop.{name}"));
        let p = cx.update(|_, cx| kernel::proc::get(cx, &path, name).unwrap());
        wait_until(cx, |cx| {
            cx.update(|_, cx| !p.read(cx).running()) && !row_has(cx, &row, "Running")
        });
    }
}

#[gpui_kit::test]
fn long_process_names_and_errors_stay_bounded_at_narrow_130_percent(cx: &mut TestAppContext) {
    let long_name = "very-long-process-definition-name-that-must-truncate-cleanly";
    let cx = &mut open(cx, |sb, main| {
        sb.state.change_text_size(|_| 130).unwrap();
        let def = Definition {
            name: long_name.into(),
            command: "echo very-long-command-argument-that-must-truncate-cleanly-in-narrow-pane"
                .into(),
            folder: "nonexistent-working-directory-that-triggers-a-long-process-error-banner"
                .into(),
            ..Default::default()
        };
        processes::save(&sb.state, main, &def).unwrap();
    });
    cx.simulate_resize(size(px(720.), px(600.)));
    let row_id = format!("processes.row.{long_name}");
    wait_until(cx, |cx| cx.find(row_id.clone()).is_some());
    cx.click(row_id);
    wait_until(cx, |cx| cx.find("processes.detail").is_some());

    let panel = cx.find("processes").unwrap().bounds();
    let bar_before = cx.find("processes.bar").unwrap().bounds();
    let new_btn = cx.find("processes.new").unwrap().bounds();
    let start_b = cx
        .find(format!("processes.start.{long_name}"))
        .unwrap()
        .bounds();
    let state_b = cx
        .find(format!("processes.state.{long_name}"))
        .unwrap()
        .bounds();
    let del_b = cx.find("processes.delete").unwrap().bounds();
    assert!(cx.find("processes.restart").is_none(), "nothing runs");

    assert!(
        new_btn.right() <= bar_before.right() + px(0.5),
        "New button clipped in bar: {new_btn:?} in {bar_before:?}"
    );
    assert!(
        (start_b.center().y - state_b.center().y).abs() <= px(2.),
        "the state left the button's line: {start_b:?} vs {state_b:?}"
    );
    assert!(
        state_b.right() <= panel.right() + px(0.5),
        "state overflows panel: {state_b:?} in {panel:?}"
    );
    assert!(
        del_b.right() <= panel.right() + px(0.5),
        "delete button overflows panel: {del_b:?} in {panel:?}"
    );

    // Triggering processes.error keeps processes.bar single-line with New unclipped.
    cx.click(format!("processes.start.{long_name}"));
    wait_until(cx, |cx| cx.find("processes.error").is_some());
    let bar_after = cx.find("processes.bar").unwrap().bounds();
    let new_after = cx.find("processes.new").unwrap().bounds();
    assert!(
        (bar_before.size.height - bar_after.size.height).abs() <= px(0.5),
        "processes.bar grew on error: {bar_before:?} vs {bar_after:?}"
    );
    assert!(
        new_after.right() <= bar_after.right() + px(0.5),
        "New button clipped on error: {new_after:?} in {bar_after:?}"
    );
}

#[gpui_kit::test]
fn processes_repo_picker_doc_ids_and_sharing_link_keep_current_repo(cx: &mut TestAppContext) {
    use detached_core::store::{Kind, RepoStore, Scope};
    use gpui_kit::SharedString;
    use std::fs;

    let mut app = open_app_with(cx, |sb| {
        let api = repo(sb, "api");
        let web = repo(sb, "web");
        processes::save(
            &sb.state,
            &api,
            &Definition {
                name: "api-srv".into(),
                command: "echo api".into(),
                ..Default::default()
            },
        )
        .unwrap();
        processes::save(
            &sb.state,
            &web,
            &Definition {
                name: "web-srv".into(),
                command: "echo web".into(),
                ..Default::default()
            },
        )
        .unwrap();
        RepoStore::open(&sb.state, &web)
            .unwrap()
            .set_default(&sb.state, Kind::Processes, Scope::Shared)
            .unwrap();
        let untrusted = web.join(".detached/processes/shared-web.toml");
        fs::create_dir_all(untrusted.parent().unwrap()).unwrap();
        fs::write(
            untrusted,
            "name = \"shared-web\"\ncommand = \"echo untrusted\"\n",
        )
        .unwrap();
    });
    let api = app.sb.path("repos/api").display().to_string();
    let web = app.sb.path("repos/web").display().to_string();
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    open_tab(&mut app, "bottom.Processes");

    wait_until(&mut app, |cx| {
        cx.find("processes.row.api-srv").is_some() && label(cx, "processes.repo") == "api"
    });
    app.click("processes.repo");
    let item = (1usize..6)
        .find(|&i| {
            app.find(("repo", i))
                .and_then(|e| e.label().map(String::from))
                .as_deref()
                == Some("web")
        })
        .expect("web menu item");
    app.click(("repo", item));
    wait_until(&mut app, |cx| cx.find("processes.row.web-srv").is_some());
    assert!(app.find("processes.row.api-srv").is_none());
    assert_eq!(
        app.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(api.clone())
    );
    assert_eq!(
        app.update(|_, cx| detached_app::dock::active_repo(cx)),
        Some(web.clone())
    );

    // Distinct ProcessDoc tabs for api and web keep separate element ids.
    app.workspace(|w, cx| {
        w.show(Doc::Process { repo: api.clone() }, cx);
        w.show(Doc::Process { repo: web.clone() }, cx);
    });
    let api_tab = SharedString::from(format!("doc.process.{api}"));
    let web_tab = SharedString::from(format!("doc.process.{web}"));
    wait_until(&mut app, |cx| {
        cx.find(api_tab.clone()).is_some() && cx.find(web_tab.clone()).is_some()
    });

    // Open Sharing targets web without changing Workspace::current().
    wait_until(&mut app, |cx| cx.find("processes.row.shared-web").is_some());
    app.click("processes.row.shared-web");
    wait_until(&mut app, |cx| cx.find("processes.sharing").is_some());
    app.click("processes.sharing");
    wait_until(&mut app, |cx| {
        cx.find("sharing.processes.shared-web.toml.Shared.accept")
            .is_some()
    });
    assert_eq!(
        app.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(api)
    );
}

#[gpui_kit::test]
fn processes_form_and_check_setup_pin_actions_at_720x480_with_large_text(cx: &mut TestAppContext) {
    use std::fs;

    let cx = &mut open(cx, |_, main| {
        fs::write(
            main.join("package.json"),
            r#"{"scripts":{"lint":"echo lint","test":"echo test"}}"#,
        )
        .unwrap();
        fs::write(main.join("pnpm-lock.yaml"), "").unwrap();
    });
    compact_large_text(cx);
    wait_until(cx, |cx| {
        cx.find(("processes.check.preview", 0usize)).is_some()
    });
    let missing = label(cx, "processes.check.missing");
    assert_eq!(missing, "No check. Finished work goes on unchecked.");
    let preview = ("processes.check.preview", 0usize);
    reveal(cx, "processes.body", preview);
    cx.click(preview);
    wait_until(cx, |cx| cx.find("processes.check.save").is_some());
    assert_reachable(cx, "processes.check.save");
    assert_reachable(cx, "processes.check.cancel");

    reveal(cx, "processes.body", "processes.new");
    open_form(cx);
    wait_until(cx, |cx| cx.find("processes.save").is_some());
    assert_reachable(cx, "processes.save");
    assert_reachable(cx, "processes.cancel");
}
