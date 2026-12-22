use crate::common::*;
use detached_app::{actions, dock};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{TestAppContext, VisualTestContext};

#[gpui_kit::test]
fn repo_picker_follows_current_until_pinned_and_reports_active_repo(cx: &mut TestAppContext) {
    use detached_app::panel::{self, Shelf, ToolSpec};
    use detached_app::repos::{self, RepoScope};
    use gpui_kit::base::TestSupportExt;
    use gpui_kit::{
        AppContext, Context, InteractiveElement, IntoElement, ParentElement, Render,
        StatefulInteractiveElement, Window, div,
    };
    use kernel::doc::Doc;
    use kernel::workspace::Workspace;

    struct Probe {
        scope: RepoScope,
    }

    impl Render for Probe {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let w = Workspace::get(cx);
            let shown = match &self.scope {
                RepoScope::All => "All".to_string(),
                _ => self
                    .scope
                    .resolve(w)
                    .map(|p| w.name_of(p).to_string())
                    .unwrap_or_default(),
            };
            let chips: Vec<_> = if self.scope.is_all() {
                self.scope
                    .repos(w)
                    .into_iter()
                    .map(|p| ui::repo_chip(w.name_of(p).to_string(), cx))
                    .collect()
            } else {
                Vec::new()
            };
            let entity = cx.entity();
            let picker = repos::repo_picker(
                "probe.repo",
                &self.scope,
                true,
                move |next, _, cx| {
                    entity.update(cx, |this, cx| {
                        this.scope = next;
                        cx.notify();
                    });
                },
                window,
                cx,
            );
            div()
                .children(picker)
                .child(div().id("probe.shown").test_support().aria_label(shown))
                .child(div().id("probe.chips").test_support().children(chips))
        }
    }

    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        repo(sb, "web");
    });
    let (api, web) = app.workspace(|w, _| {
        let find = |name| {
            w.repos()
                .iter()
                .find(|r| r.name == name)
                .unwrap()
                .path
                .clone()
        };
        (find("api"), find("web"))
    });
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    settle(app);

    app.update(|w, cx| {
        panel::register_tool(
            cx,
            ToolSpec {
                name: "repo-probe",
                id: "tab.repoProbe",
                title: "Repo Probe",
                icon: kit::basis::Icon::Repo,
                shelf: Shelf::Hidden,
                action: None,
                badge: None,
                view: |_, cx| {
                    cx.new(|_| Probe {
                        scope: RepoScope::Follow,
                    })
                    .into()
                },
                shown: None,
                repo: Some(|view, cx| {
                    let probe = view.clone().downcast::<Probe>().ok()?;
                    probe
                        .read(cx)
                        .scope
                        .resolve(Workspace::get(cx))
                        .map(String::from)
                }),
            },
        );
        dock::open("repo-probe", w, cx);
    });
    settle(app);

    assert_eq!(app.find("probe.repo").unwrap().label(), Some("api"));
    assert_eq!(app.find("probe.shown").unwrap().label(), Some("api"));
    assert_eq!(app.update(|_, cx| dock::active_repo(cx)), Some(api.clone()));

    // Follow tracks Workspace::session_current().
    app.workspace(|w, cx| w.set_current(Some(web.clone()), cx));
    settle(app);
    assert_eq!(app.find("probe.repo").unwrap().label(), Some("web"));
    assert_eq!(app.find("probe.shown").unwrap().label(), Some("web"));

    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    settle(app);
    assert_eq!(app.find("probe.repo").unwrap().label(), Some("api"));

    // Picking `web` pins the view, leaves Workspace::current() at `api`, and reports `web` to active_repo.
    let pick_item = |app: &mut VisualTestContext, label: &str| {
        app.click("probe.repo");
        let item = (0usize..6)
            .find(|&i| {
                app.find(("menu.item", i))
                    .is_some_and(|e| e.label() == Some(label))
            })
            .expect("repo menu item");
        app.click(("menu.item", item));
    };
    pick_item(app, "web");
    assert_eq!(app.find("probe.repo").unwrap().label(), Some("web"));
    assert_eq!(app.find("probe.shown").unwrap().label(), Some("web"));
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );
    assert_eq!(app.update(|_, cx| dock::active_repo(cx)), Some(web.clone()));

    // Once pinned, changing Workspace::current() does not move the view off `web`.
    app.workspace(|w, cx| w.set_current(Some(web.clone()), cx));
    settle(app);
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    settle(app);
    assert_eq!(app.find("probe.repo").unwrap().label(), Some("web"));
    assert_eq!(app.find("probe.shown").unwrap().label(), Some("web"));
    assert_eq!(app.update(|_, cx| dock::active_repo(cx)), Some(web.clone()));

    // Leaving the session for Overview hides the pinned dock tab from dock::active_repo.
    app.update(|w, cx| actions::dispatch(w, cx, "waiting.show"));
    settle(app);
    assert_eq!(app.update(|_, cx| dock::active_repo(cx)), Some(api.clone()));
    app.update(|w, cx| dock::open("repo-probe", w, cx));
    settle(app);
    assert_eq!(app.update(|_, cx| dock::active_repo(cx)), Some(web.clone()));

    // Doc::Plugin beats a mismatched pinned dock tab.
    pick_item(app, "api");
    assert_eq!(app.find("probe.repo").unwrap().label(), Some("api"));
    assert_eq!(app.update(|_, cx| dock::active_repo(cx)), Some(api.clone()));
    let probe_doc = app.workspace(|w, _| w.shown().cloned());
    app.workspace(|w, cx| {
        w.set_shown(
            Some(Doc::Plugin {
                workspace: w.id().unwrap_or_default().into(),
                plugin: "p".into(),
                tab: "t".into(),
                cwd: web.clone(),
            }),
            cx,
        );
    });
    assert_eq!(app.update(|_, cx| dock::active_repo(cx)), Some(web.clone()));
    app.workspace(|w, cx| w.set_shown(probe_doc, cx));

    // Picking "All repos" renders chips for every session repo and keeps Workspace::current() at `api`.
    pick_item(app, "All repos");
    assert_eq!(app.find("probe.repo").unwrap().label(), Some("All repos"));
    assert_eq!(app.find("probe.shown").unwrap().label(), Some("All"));
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );
    let chip_texts: Vec<String> = app.update(|w, cx| {
        w.render_frame(cx);
        gpui_kit::base::test_support::texts(w)
            .into_iter()
            .filter(|t| t.visible() && t.path().contains(&"probe.chips".into()))
            .map(|t| t.text().to_string())
            .collect()
    });
    assert!(chip_texts.iter().any(|t| t == "api"), "{chip_texts:?}");
    assert!(chip_texts.iter().any(|t| t == "web"), "{chip_texts:?}");
}

#[gpui_kit::test]
fn settings_open_repo_targets_other_repo_without_changing_current(cx: &mut TestAppContext) {
    use detached_app::settings;
    use detached_core::secrets;
    use detached_core::store::RepoStore;

    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        let w = repo(sb, "web");
        std::fs::create_dir_all(w.join(".detached/recipes")).unwrap();
        sb.commit(
            &w,
            ".detached/recipes/worktree.toml",
            "copies = [\".env\"]\n",
            "recipe",
        );
    });
    let (api, web) = app.workspace(|w, _| {
        let find = |name| {
            w.repos()
                .iter()
                .find(|r| r.name == name)
                .unwrap()
                .path
                .clone()
        };
        (find("api"), find("web"))
    });
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    settle(app);

    let web_local = RepoStore::open(&app.sb.state, std::path::Path::new(&web))
        .unwrap()
        .local
        .display()
        .to_string();

    // Open Worktrees on `web`, follow the internal link to Sharing, and accept `web`'s recipe.
    app.update(|_, cx| settings::open_repo(cx, "worktrees", web.clone()));
    wait_until(app, |cx| cx.find("worktrees.sharing").is_some());
    app.click("worktrees.sharing");
    wait_until(app, |cx| {
        cx.find("sharing.local")
            .and_then(|e| e.label().map(String::from))
            .is_some_and(|l| l == web_local)
            && cx
                .find("sharing.recipes.worktree.toml.Shared.accept")
                .is_some()
    });
    app.click("sharing.recipes.worktree.toml.Shared.accept");
    reveal_setting(app, "sharing.recipes.worktree.toml.Shared.confirm");
    app.click("sharing.recipes.worktree.toml.Shared.confirm");
    wait_until(app, |cx| {
        cx.find("sharing.recipes.worktree.toml.Shared.accept")
            .is_none()
    });
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );

    // Unsaved Env draft on `web` survives close, opening `api`, and swapping back to `web`.
    app.update(|_, cx| settings::open_repo(cx, "env", web.clone()));
    wait_until(app, |cx| cx.find("env.scope").is_some());
    app.update(|w, cx| w.within("env.scope").click(("option", 1usize), cx));
    wait_until(app, |cx| cx.find("env.new").is_some());
    app.click("env.new");
    app.click("env.name");
    app.input("web-dev");
    app.click("env.var.0.name");
    app.input("WEB_PORT");
    app.click("env.var.0.value");
    app.input("4000");

    app.update(|_, cx| settings::close(cx));
    wait_until(app, |cx| cx.find("settings").is_none());

    app.update(|_, cx| settings::open(cx, "env"));
    wait_until(app, |cx| cx.find("env.new").is_some());
    assert!(app.find("env.name").is_none());
    assert!(app.find("env.saveBeforeSwitch").is_none());

    app.update(|_, cx| settings::open_repo(cx, "env", web.clone()));
    wait_until(app, |cx| cx.find("env.save").is_some());
    assert!(app.find("env.saveBeforeSwitch").is_none());
    app.click("env.save");
    wait_until(app, |cx| cx.find("env.profile.web-dev").is_some());
    assert_eq!(
        secrets::overrides(&app.sb.state, std::path::Path::new(&web)).unwrap()[0]
            .get("web-dev")
            .cloned(),
        Some(vec!["WEB_PORT".to_string()])
    );
    assert!(
        !secrets::overrides(&app.sb.state, std::path::Path::new(&api)).unwrap()[0]
            .contains_key("web-dev")
    );
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api)
    );
}

#[gpui_kit::test]
fn events_show_a_ci_failure_of_a_repo_that_is_not_current(cx: &mut TestAppContext) {
    use detached_forge_fake::Status;

    let (mut app, _forge, _seed) = open_forge_setup(cx, |_, _, seed| {
        seed.projects[0].pipelines[0].status = Status::Failed;
    });
    // `github` is current on boot; `gitlab` (project 0) is non-current.
    let (github, gitlab) = app.workspace(|w, _| {
        let find = |name| {
            w.repos()
                .iter()
                .find(|r| r.name == name)
                .unwrap()
                .path
                .clone()
        };
        (find("github"), find("gitlab"))
    });
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(github.clone())
    );

    act(&mut app, "panel.events");
    wait_until(&mut app, |cx| {
        (0..8usize).any(|i| {
            cx.find(("right.event", i))
                .and_then(|e| e.label().map(String::from))
                .is_some_and(|l| l.contains("CI failed"))
        })
    });
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(github)
    );
    assert!(app.update(|_, cx| kernel::forge::loaded_pipelines(cx, &gitlab).is_some()));
}
