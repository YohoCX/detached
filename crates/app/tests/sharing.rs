use crate::common::*;
use detached_app::settings;
use detached_core::council::marks::{self, Council};
use detached_core::store::{Files, Kind, RepoStore, Scope};
use gpui_kit::TestAppContext;
use std::path::PathBuf;

fn files(text: &str) -> Files {
    [(PathBuf::new(), text.as_bytes().to_vec())].into()
}

#[gpui_kit::test]
fn the_sharing_page_handles_no_repository(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    cx.update(|_, cx| settings::open(cx, "sharing"));
    settle(cx);
    assert!(cx.find("sharing.empty").unwrap().visible());
}

#[gpui_kit::test]
fn sharing_defaults_and_item_moves_follow_the_repo_and_its_linked_worktree(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "main");
        let store = RepoStore::open(&sb.state, &r).unwrap();
        store
            .write(&sb.state, Kind::Roles, "reviewer.md", &files("review"))
            .unwrap();
        sb.git(
            &r,
            &[
                "worktree",
                "add",
                "-qb",
                "side",
                sb.path("repos/linked").to_str().unwrap(),
            ],
        );
    });
    let main = cx.sb.path("repos/main").display().to_string();
    let linked = cx.sb.path("repos/linked").display().to_string();
    cx.workspace(|w, cx| w.set_current(Some(main.clone()), cx));
    cx.update(|_, cx| settings::open(cx, "sharing"));
    wait_until(cx, |cx| {
        cx.find("sharing.roles.reviewer.md.Local.move").is_some()
    });
    cx.click("sharing.default.roles");
    let store = RepoStore::open(&cx.sb.state, main.as_ref()).unwrap();
    wait_until(cx, |cx| {
        cx.find("sharing.default.roles")
            .is_some_and(|e| e.checked() == Some(true))
    });
    assert_eq!(
        store.defaults().unwrap().get(&Kind::Roles),
        Some(&Scope::Shared)
    );
    cx.click("sharing.roles.reviewer.md.Local.move");
    wait_until(cx, |cx| {
        cx.find("sharing.roles.reviewer.md.Shared.move").is_some()
    });
    assert!(
        cx.sb
            .git(
                &store.repo,
                &["status", "--porcelain", "--untracked-files=all"]
            )
            .contains(".detached/roles/reviewer.md")
    );
    wait_until(cx, |cx| {
        cx.repo(&main, |r, _| {
            r.status().is_some_and(|s| {
                s.changes
                    .iter()
                    .any(|c| c.path == ".detached/roles/reviewer.md" && c.worktree == '?')
            })
        })
    });
    cx.sb.git(&store.repo, &["add", ".detached"]);
    cx.sb.git(&store.repo, &["commit", "-qm", "share role"]);
    cx.click("sharing.roles.reviewer.md.Shared.move");
    wait_until(cx, |cx| {
        cx.find("sharing.roles.reviewer.md.Local.move").is_some()
    });
    assert!(
        cx.sb
            .git(&store.repo, &["status", "--porcelain"])
            .contains("D .detached/roles/reviewer.md")
    );
    wait_until(cx, |cx| {
        cx.repo(&main, |r, _| {
            r.status().is_some_and(|s| {
                s.changes
                    .iter()
                    .any(|c| c.path == ".detached/roles/reviewer.md" && c.worktree == 'D')
            })
        })
    });
    let local = cx
        .find("sharing.local")
        .unwrap()
        .label()
        .unwrap()
        .to_string();
    cx.workspace(|w, cx| w.set_current(Some(linked.clone()), cx));
    wait_until(cx, |cx| {
        cx.find("sharing.roles.reviewer.md.Local.move").is_some()
    });
    assert_eq!(
        cx.find("sharing.local").unwrap().label(),
        Some(local.as_str())
    );
    cx.click("sharing.default.roles");
    wait_until(cx, |_| {
        store
            .defaults()
            .is_ok_and(|d| d.get(&Kind::Roles) == Some(&Scope::Local))
    });
}

#[gpui_kit::test]
fn a_foreign_local_item_asks_once_and_shared_edits_ask_again(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "main");
        let store = RepoStore::open(&sb.state, &r).unwrap();
        let path = store
            .path(&sb.state, Kind::Modes, Scope::Local, "review.md")
            .unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "foreign").unwrap();
    });
    let store = RepoStore::open(&cx.sb.state, &cx.sb.path("repos/main")).unwrap();
    let local = store.list(&cx.sb.state, Kind::Modes).unwrap().remove(0);
    assert!(!local.trusted);
    cx.update(|_, cx| settings::open(cx, "sharing"));
    wait_until(cx, |cx| {
        cx.find("sharing.modes.review.md.Local.accept").is_some()
    });
    cx.click("sharing.modes.review.md.Local.move");
    assert!(cx.find("sharing.modes.review.md.Local.accept").is_some());
    cx.click("sharing.modes.review.md.Local.accept");
    reveal_setting(cx, "sharing.modes.review.md.Local.confirm");
    assert_sharing_preview(cx, "foreign");
    cx.click("sharing.modes.review.md.Local.confirm");
    wait_until(cx, |cx| {
        cx.settings(|s| {
            detached_core::store::accepted_items(s).get(&local.path.display().to_string())
                == Some(&local.hash)
        }) && cx.find("sharing.modes.review.md.Local.move").is_some()
            && cx.find("sharing.modes.review.md.Local.accept").is_none()
    });
    reveal_setting(cx, "sharing.refresh");
    cx.click("sharing.refresh");
    wait_until(cx, |cx| cx.find("sharing.loading").is_none());
    assert!(cx.find("sharing.modes.review.md.Local.accept").is_none());
    reveal_setting(cx, "sharing.modes.review.md.Local.move");
    cx.click("sharing.modes.review.md.Local.move");
    wait_until(cx, |cx| {
        cx.find("sharing.modes.review.md.Shared.move").is_some()
    });
    let path = cx.sb.path("repos/main/.detached/modes/review.md");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "foreign");
    std::fs::write(&path, "changed").unwrap();
    reveal_setting(cx, "sharing.refresh");
    cx.click("sharing.refresh");
    wait_until(cx, |cx| {
        cx.find("sharing.modes.review.md.Shared.accept").is_some()
    });
    reveal_setting(cx, "sharing.modes.review.md.Shared.accept");
    cx.click("sharing.modes.review.md.Shared.accept");
    reveal_setting(cx, "sharing.modes.review.md.Shared.confirm");
    assert_sharing_preview(cx, "changed");
    cx.click("sharing.modes.review.md.Shared.confirm");
    let core = cx.update(|_, cx| kernel::core(cx).clone());
    wait_until(cx, |cx| {
        cx.find("sharing.modes.review.md.Shared.move").is_some()
            && cx.find("sharing.modes.review.md.Shared.accept").is_none()
    });
    let shared = store.list(&core, Kind::Modes).unwrap().remove(0);
    assert_eq!(shared.path, path);
    assert_ne!(shared.hash, local.hash);
    assert!(shared.trusted);
}

#[gpui_kit::test]
fn sharing_an_item_moves_it_in_the_host_checkout(cx: &mut TestAppContext) {
    use detached_core::api;
    use kernel::remote::{LinkState, Remote};
    use std::sync::Arc;

    let host = cx.new_app();
    let sb = Sandbox::new();
    let repo = repo(&sb, "host");
    let path = repo.display().to_string();
    let (workspace, _) = api::add_folder_in(&sb.state, None, path.clone()).unwrap();
    let store = RepoStore::open(&sb.state, &repo).unwrap();
    store
        .write(&sb.state, Kind::Roles, "host.md", &files("host"))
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
    cx.workspace(|w, cx| {
        w.switch_scope(&scope, cx);
        w.set_current(Some(path.clone()), cx);
    });
    cx.update(|_, cx| settings::open(cx, "sharing"));
    let share = "sharing.roles.host.md.Local.move";
    wait_until(cx, |cx| cx.find(share).is_some());
    cx.click(share);
    wait_until(cx, |cx| {
        cx.find("sharing.roles.host.md.Shared.move").is_some()
    });
    assert!(repo.join(".detached/roles/host.md").is_file());
    assert!(detached_core::store::accepted_items(&cx.sb.state.get_settings()).is_empty());
    assert_eq!(
        store.list(&core, Kind::Roles).unwrap()[0].scope,
        Scope::Shared
    );
}

#[gpui_kit::test]
fn sharing_trust_and_untrusted_item_subrows_hold_layout_at_130_percent(cx: &mut TestAppContext) {
    let long = "very-long-untrusted-shared-role-name-for-layout-stability-check.md";
    let long_remote =
        "very-long-upstream-git-remote-name-that-must-be-capped-in-sharing-settings-layout";
    let cx = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "main");
        sb.git(
            &r,
            &[
                "remote",
                "add",
                long_remote,
                "https://example.com/org/repo.git",
            ],
        );
        sb.state.change_text_size(|_| 130).unwrap();
        let path = r.join(".detached/roles").join(long);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "role body").unwrap();
    });
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(900.), gpui_kit::px(768.)));
    let main = cx.sb.path("repos/main").display().to_string();
    cx.workspace(|w, cx| w.set_current(Some(main), cx));
    cx.update(|_, cx| settings::open(cx, "sharing"));

    let accept_id = format!("sharing.roles.{long}.Shared.accept");
    wait_until(cx, |cx| {
        cx.find("sharing.marks.repo").is_some() && cx.find(accept_id.clone()).is_some()
    });

    reveal_setting(cx, "sharing.marks.repo");
    cx.click("sharing.marks.repo");
    wait_until(cx, |cx| {
        cx.find("sharing.marks.forks").is_some() && cx.find("sharing.marks.repo.remote").is_some()
    });
    cx.click("sharing.marks.repo.remote");
    let chosen = (0usize..4)
        .find(|&n| {
            cx.find(("menu.item", n))
                .is_some_and(|e| e.label() == Some(long_remote))
        })
        .unwrap();
    cx.click(("menu.item", chosen));
    wait_until(cx, |cx| {
        cx.settings(|s| {
            s.block::<Council>(marks::BLOCK).is_some_and(|c| {
                c.repos.first().and_then(|m| m.remote.as_deref()) == Some(long_remote)
            })
        })
    });
    settle(cx);

    let page = cx.find("settings.sharing").unwrap().bounds();
    let trust_b = cx.find("sharing.marks.repo").unwrap().bounds();
    let remote_b = cx.find("sharing.marks.repo.remote").unwrap().bounds();
    let forks_b = cx.find("sharing.marks.forks").unwrap().bounds();
    assert!(
        remote_b.right() <= page.right() + gpui_kit::px(1.),
        "Own remote trigger stays capped inside page: {remote_b:?} vs {page:?}"
    );
    assert!(
        remote_b.size.width <= gpui_kit::px(360.),
        "Own remote trigger caps width: {remote_b:?}"
    );
    assert!(
        forks_b.top() >= trust_b.bottom() - gpui_kit::px(1.),
        "Include forks sits on a sub-row below Trust: {forks_b:?} vs {trust_b:?}"
    );
    assert!(
        forks_b.right() <= page.right() + gpui_kit::px(1.),
        "Include forks stays inside page: {forks_b:?} vs {page:?}"
    );

    let accept_b = cx.find(accept_id).unwrap().bounds();
    let move_b = cx
        .find(format!("sharing.roles.{long}.Shared.move"))
        .unwrap()
        .bounds();
    assert!(
        accept_b.right() <= page.right() + gpui_kit::px(1.),
        "Review version stays inside page: {accept_b:?} vs {page:?}"
    );
    assert!(
        move_b.right() <= page.right() + gpui_kit::px(1.),
        "Make local stays inside page: {move_b:?} vs {page:?}"
    );
}

#[gpui_kit::test]
fn sharing_repo_picker_switches_to_other_repo_and_writes_without_changing_current(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        let w = repo(sb, "web");
        std::fs::create_dir_all(w.join(".detached/roles")).unwrap();
        std::fs::write(w.join(".detached/roles/web-role.md"), "web role").unwrap();
    });
    let api = cx.sb.path("repos/api").display().to_string();
    let web = cx.sb.path("repos/web").display().to_string();
    let web_store = RepoStore::open(&cx.sb.state, std::path::Path::new(&web)).unwrap();
    let api_store = RepoStore::open(&cx.sb.state, std::path::Path::new(&api)).unwrap();
    let web_local = web_store.local.display().to_string();

    cx.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    cx.update(|_, cx| settings::open(cx, "sharing"));
    wait_until(cx, |cx| {
        cx.find("settings.project")
            .is_some_and(|e| e.label() == Some("Project · api"))
    });
    assert!(cx.find("sharing.roles.web-role.md.Shared.accept").is_none());

    let chosen = (0usize..4)
        .find(|&n| {
            cx.find(("settings.nav.project", n))
                .is_some_and(|e| e.label() == Some("web"))
        })
        .unwrap();
    cx.click(("settings.nav.project", chosen));
    wait_until(cx, |cx| {
        cx.find("sharing.local")
            .and_then(|e| e.label().map(String::from))
            .as_deref()
            == Some(web_local.as_str())
            && cx.find("sharing.roles.web-role.md.Shared.accept").is_some()
    });
    reveal_setting(cx, "sharing.default.roles");
    cx.click("sharing.default.roles");
    wait_until(cx, |_| {
        web_store
            .defaults()
            .is_ok_and(|d| d.get(&Kind::Roles) == Some(&Scope::Shared))
    });
    assert_eq!(api_store.defaults().unwrap().get(&Kind::Roles), None);
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(api)
    );
}
