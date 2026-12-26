use std::fs;
use std::path::{Path, PathBuf};

use crate::common::mission::{Topic, topic};
use crate::common::*;
use crate::sessions::session_menu;
use detached_core::api;
use detached_core::git::worktree::RECIPE;
use detached_core::sessions::{self, Stage};
use detached_core::store::{Files, Kind, RepoStore};
use gpui_kit::{ElementId, SharedString, TestAppContext, VisualTestContext};
use kernel::workset;
use kernel::workspace::Workspace;

fn listed_worktree(cx: &mut VisualTestContext) -> Option<PathBuf> {
    cx.find("worktrees.path.0")?.label().map(PathBuf::from)
}

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id.into())?.label().map(String::from)
}

fn real(p: impl AsRef<Path>) -> PathBuf {
    p.as_ref().canonicalize().unwrap()
}

#[gpui_kit::test]
fn the_worktrees_page_creates_a_worktree_with_its_recipe_and_removes_it(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "main");
        sb.commit(&r, ".gitignore", ".env\n*.log\n", "ignore");
        fs::write(r.join(".env"), "KEY=1\n").unwrap();
        let recipe = "copies = [\".env\"]\ninstall = \"echo installed> install.log\"\n";
        let files: Files = [(PathBuf::new(), recipe.as_bytes().to_vec())].into();
        let store = RepoStore::open(&sb.state, &r).unwrap();
        store
            .write(&sb.state, Kind::Recipes, RECIPE, &files)
            .unwrap();
    });
    let main = cx.sb.path("repos/main").display().to_string();
    let tree = cx.sb.path("repos/worktrees/main/feat");
    open_repo_tab(cx, &main, "worktrees");
    wait_until(cx, |cx| {
        cx.find("worktrees.recipe")
            .is_some_and(|e| e.label().is_some_and(|l| l.starts_with("Recipe:")))
    });
    cx.click("worktrees.branch");
    cx.input("feat");
    cx.click("worktrees.create");
    wait_until(cx, |cx| cx.find("worktrees.tree.0").is_some());
    assert!(cx.find("worktrees.error").is_none());
    wait_until(cx, |cx| {
        text_in(cx, "worktrees.branch").is_some_and(|f| f.value() == Some(""))
    });
    assert_eq!(fs::read_to_string(tree.join(".env")).unwrap(), "KEY=1\n");
    assert!(tree.join("install.log").exists());
    let listed = cx.update(|_, cx| Workspace::get(cx).repos().to_vec());
    let wt = listed
        .iter()
        .find(|r| real(&r.path) == real(&tree))
        .unwrap();
    assert_eq!(wt.worktree_of.as_deref(), Some(main.as_str()));
    assert_eq!(wt.name, "feat");
    assert_eq!(
        cx.workspace(|w, cx| w
            .view(cx)
            .session_repos()
            .iter()
            .map(|r| r.path.clone())
            .collect::<Vec<_>>()),
        std::slice::from_ref(&main)
    );
    assert_eq!(real(listed_worktree(cx).unwrap()), real(&tree));
    assert!(cx.find("worktrees.path.1").is_none());
    wait_until(cx, |cx| cx.find("worktrees.remove.0").is_some());
    let ask = |cx: &mut VisualTestContext| {
        cx.click("worktrees.remove.0");
        wait_until(cx, |cx| cx.find(("trees.row", 0usize)).is_some());
    };
    let tree_arg = tree.to_str().unwrap();
    cx.sb.git(Path::new(&main), &["worktree", "lock", tree_arg]);
    ask(cx);
    let why = label(cx, ("trees.blocked", 0usize)).unwrap();
    assert!(why.starts_with("Locked."), "{why}");
    assert!(cx.find("trees.go").is_none() && cx.find(("trees.force", 0usize)).is_none());
    cx.click("trees.cancel");
    cx.sb
        .git(Path::new(&main), &["worktree", "unlock", tree_arg]);

    fs::write(tree.join("draft.txt"), "wip").unwrap();
    ask(cx);
    let says = label(cx, ("trees.row", 0usize)).unwrap();
    assert!(
        says.starts_with("main · feat, by hand: 1 untracked file"),
        "{says}"
    );
    assert!(
        cx.find("trees.go").is_none(),
        "it does not go without a loss"
    );
    cx.click(("trees.force", 0usize));
    let question = label(cx, "trees.sure.says").unwrap();
    assert!(question.contains("1 untracked file"), "{question}");
    assert!(
        question.ends_with("(by hand). This cannot be undone."),
        "{question}"
    );
    cx.click("trees.sure.cancel");
    assert!(cx.find("trees.sure").is_none() && cx.find(("trees.row", 0usize)).is_some());
    assert_eq!(fs::read_to_string(tree.join("draft.txt")).unwrap(), "wip");
    cx.click(("trees.force", 0usize));
    cx.click("trees.sure.go");
    wait_until(cx, |cx| cx.find("worktrees.tree.0").is_none());
    wait_until(cx, |cx| cx.find("trees.sheet").is_none());
    assert!(!tree.exists());
    let branches = cx.sb.git(Path::new(&main), &["branch", "--list", "feat"]);
    assert_eq!(branches, "feat");
}

#[gpui_kit::test]
fn two_repo_folder_workspaces_with_one_basename_each_show_their_own_worktrees(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, |sb| {
        for ws in ["a", "b"] {
            let repo = sb.path(ws).join("app");
            fs::create_dir_all(&repo).unwrap();
            sb.git(&repo, &["init", "-q"]);
            sb.commit(&repo, "README.md", "hello\n", "initial");
            let path = repo.display().to_string();
            let id = api::save_workspace(&sb.state, ws.into(), None).unwrap();
            api::add_folder(&sb.state, Some(id), path.clone()).unwrap();
            let id = sb.state.ops.id();
            api::create_worktree(&sb.state, &path, &path, &path, "feat", id, &|_| {}).unwrap();
        }
    });
    let mut trees = vec![];
    for ws in ["a", "b"] {
        let main = cx.sb.path(ws).join("app").display().to_string();
        let all = cx.settings(|s| s.workspaces.clone());
        let id = all.into_iter().find(|w| w.name == ws).unwrap().id;
        cx.workspace(|w, cx| w.switch(id.clone(), cx));
        wait_until(cx, |cx| {
            cx.workspace(|w, cx| w.view(cx).id() == Some(id.as_str()))
        });
        assert_eq!(cx.workspace(|w, cx| w.view(cx).session_repos().len()), 1);
        assert_eq!(
            cx.workspace(|w, cx| w.view(cx).current().map(String::from))
                .as_deref(),
            Some(main.as_str())
        );
        open_repo_tab(cx, &main, "worktrees");
        wait_until(cx, |cx| listed_worktree(cx).is_some());
        let tree = real(listed_worktree(cx).unwrap());
        assert!(cx.find("worktrees.path.1").is_none());
        assert!(tree.starts_with(real(cx.sb.path("data/worktrees"))));
        assert!(tree.ends_with("feat"));
        let common = cx.sb.git(&tree, &["rev-parse", "--git-common-dir"]);
        assert_eq!(
            real(tree.join(common)),
            real(cx.sb.path(ws).join("app/.git"))
        );
        trees.push(tree);
    }
    assert_ne!(trees[0], trees[1]);
}

#[cfg(unix)]
#[gpui_kit::test]
fn host_worktrees_use_the_host_recipe_and_the_sheet_stops_teardown(cx: &mut TestAppContext) {
    use std::sync::Arc;

    use kernel::activity::Activity;
    use kernel::remote::{LinkState, Remote};

    let host = cx.new_app();
    let sandbox = Sandbox::new();
    let main = repo(&sandbox, "main");
    let folder = sandbox.path("repos").display().to_string();
    api::add_folder(&sandbox.state, None, folder).unwrap();
    let home = sandbox.state.get_settings().workspaces[0].id.clone();
    sandbox.commit(&main, ".gitignore", "installed.log\n", "ignore");
    let fifo = sandbox.path("teardown");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    let recipe = format!(
        "install = 'echo installed > installed.log'\nteardown = \"if test -p '{0}'; then echo waiting-in-teardown; cat '{0}'; fi\"\n",
        fifo.display()
    );
    let store = RepoStore::open(&sandbox.state, &main).unwrap();
    store
        .write(
            &sandbox.state,
            Kind::Recipes,
            RECIPE,
            &[(PathBuf::new(), recipe.into_bytes())].into(),
        )
        .unwrap();
    let tree = sandbox.path("repos/worktrees/main/feat");
    let Sandbox { dir: _host, state } = sandbox;
    let core = Arc::new(state);
    host.update(|cx| kernel::init(core.clone(), cx));

    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "main");
    });
    let remote =
        host.read(|server| cx.update(|_, cx| Remote::loopback("host".into(), home, server, cx)));
    wait_until(cx, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let scope = cx.update(|_, cx| remote.read(cx).scope().id().clone());
    cx.workspace(|w, cx| w.switch_scope(&scope, cx));
    open_repo_tab(cx, &main.display().to_string(), "worktrees");
    wait_until(cx, |cx| {
        cx.find("worktrees.recipe")
            .is_some_and(|e| e.label().is_some_and(|l| l.starts_with("Recipe:")))
    });
    cx.click("worktrees.branch");
    cx.input("feat");
    cx.click("worktrees.create");
    wait_until(cx, |cx| {
        listed_worktree(cx).is_some_and(|p| real(p) == real(&tree))
    });
    wait_until(cx, |cx| {
        cx.activity(|a, _| {
            a.message()
                .as_ref()
                .is_some_and(|m| m.text.starts_with("Created "))
        })
    });
    assert_eq!(
        fs::read_to_string(tree.join("installed.log")).unwrap(),
        "installed\n"
    );
    fs::write(tree.join("draft"), "keep me").unwrap();

    let force_remove = |cx: &mut VisualTestContext| {
        cx.click("worktrees.remove.0");
        wait_until(cx, |cx| cx.find(("trees.force", 0usize)).is_some());
        cx.click(("trees.force", 0usize));
        cx.click("trees.sure.go");
    };
    force_remove(cx);
    let waiting = |cx: &mut VisualTestContext| {
        cx.activity(|a, _| {
            assert!(a.ops.is_empty());
            a.ops_in(&scope)
                .find(|op| op.line == "waiting-in-teardown")
                .map(|op| op.id as usize)
        })
    };
    wait_until(cx, |cx| waiting(cx).is_some());
    assert_eq!(label(cx, "trees.cancel").as_deref(), Some("Stop"));
    cx.click("trees.cancel");
    wait_until(cx, |cx| {
        label(cx, "trees.cancel").as_deref() == Some("Cancel")
    });
    wait_until(cx, |cx| waiting(cx).is_none());
    cx.click("trees.cancel");
    assert_eq!(fs::read_to_string(tree.join("draft")).unwrap(), "keep me");
    host.read(|cx| assert!(Activity::global(cx).read(cx).ops.is_empty()));

    fs::remove_file(fifo).unwrap();
    wait_until(cx, |cx| listed_worktree(cx).is_some());
    force_remove(cx);
    wait_until(cx, |cx| listed_worktree(cx).is_none());
    assert!(!tree.exists());
    assert!(
        cx.sb
            .git(&cx.sb.path("repos/main"), &["branch", "--list", "feat"])
            .is_empty()
    );
}

/// The mission "Retry payments" over worktrees of `names`, on screen.
fn on_mission(cx: &mut TestAppContext, names: &[&str]) -> (TestApp, Topic) {
    let mut of = None;
    let mut app = open_app_with(cx, |sb| of = Some(topic(sb, names)));
    let topic = of.unwrap();
    let id = topic.set.id.clone();
    app.workspace(|w, cx| w.switch_session(&id, cx));
    settle(&app);
    (app, topic)
}

/// What the mission has, each with whether its worktree was removed.
fn members(app: &TestApp, topic: &Topic) -> Vec<(String, bool)> {
    let set = sessions::get(&app.sb.state, &topic.ws, &topic.set.id).unwrap();
    let members = set.members.iter();
    members
        .map(|m| (base_name(&m.repo), m.stage == Stage::Removed))
        .collect()
}

fn base_name(path: &str) -> String {
    let name = Path::new(path).file_name().unwrap();
    name.to_str().unwrap().to_owned()
}

#[gpui_kit::test]
fn a_worktree_of_a_mission_goes_from_the_page_of_its_repository_and_its_mission_knows(
    cx: &mut TestAppContext,
) {
    let (mut app, topic) = on_mission(cx, &["api", "web"]);
    let app = &mut app;
    let api = topic.repos[0].display().to_string();
    open_repo_tab(app, &api, "worktrees");
    wait_until(app, |cx| cx.find("worktrees.remove.0").is_some());
    app.click("worktrees.remove.0");
    wait_until(app, |cx| ready(cx, "trees.go"));
    let says = label(app, ("trees.row", 0usize)).unwrap();
    assert_eq!(says, "api, the mission Retry payments: clean");

    app.update(|_, cx| workset::register_shell_blocker(cx, |_, _| Some("make".into())));
    app.click("trees.go");
    wait_until(app, |cx| cx.find(("trees.error", 0usize)).is_some());
    let why = label(app, ("trees.error", 0usize)).unwrap();
    assert_eq!(why, "Still at work: make is running in the terminal.");
    assert!(topic.trees[0].exists());

    app.update(|_, cx| workset::register_shell_blocker(cx, |_, _| None));
    app.click("trees.go");
    wait_until(app, |cx| cx.find("trees.sheet").is_none());
    assert!(!topic.trees[0].exists() && topic.trees[1].exists());
    let left = [("api".into(), true), ("web".into(), false)];
    assert_eq!(members(app, &topic), left);
    let branch = app.sb.git(&topic.repos[0], &["branch", "--list", "retry"]);
    assert_eq!(branch, "retry");
}

#[gpui_kit::test]
fn a_worktree_of_a_mission_in_another_workspace_says_whose_it_is_and_stays(
    cx: &mut TestAppContext,
) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        let topic = topic(sb, &["api"]);
        let other = api::save_workspace(&sb.state, "Other".into(), None).unwrap();
        let repo = topic.repos[0].display().to_string();
        api::add_folder(&sb.state, Some(other.clone()), repo).unwrap();
        of = Some((topic, other));
    });
    let (topic, other) = of.unwrap();
    app.workspace(|w, cx| w.switch(other.clone(), cx));
    wait_until(app, |cx| {
        cx.workspace(|w, cx| w.view(cx).id() == Some(other.as_str()))
    });
    open_repo_tab(app, &topic.repos[0].display().to_string(), "worktrees");
    wait_until(app, |cx| cx.find("worktrees.remove.0").is_some());
    app.click("worktrees.remove.0");
    wait_until(app, |cx| cx.find(("trees.unknown", 0usize)).is_some());
    let why = label(app, ("trees.unknown", 0usize)).unwrap();
    assert!(
        why.ends_with("belongs to the mission Retry payments."),
        "{why}"
    );
    assert!(app.find(("trees.owner", 0usize)).is_none(), "not by hand");
    assert!(app.find("trees.go").is_none() && app.find(("trees.force", 0usize)).is_none());
    assert!(topic.trees[0].exists());
}

#[gpui_kit::test]
fn a_repository_leaves_its_mission_with_its_worktree_or_without(cx: &mut TestAppContext) {
    let (mut app, topic) = on_mission(cx, &["api", "web", "ui"]);
    let app = &mut app;
    let ask = |app: &mut TestApp, repo: &Path| {
        let without = SharedString::from(format!("without-{}", repo.display()));
        session_menu(app, "without");
        app.click(without);
        wait_until(app, |cx| ready(cx, "trees.go"));
        assert!(
            app.find(("trees.row", 1usize)).is_none(),
            "only what leaves"
        );
    };
    ask(app, &topic.repos[0]);
    app.click("trees.keep");
    wait_until(app, |cx| cx.find("trees.sheet").is_none());
    assert_eq!(members(app, &topic).len(), 2);
    assert!(topic.trees[0].exists());

    ask(app, &topic.repos[1]);
    app.click("trees.go");
    wait_until(app, |cx| cx.find("trees.sheet").is_none());
    assert_eq!(members(app, &topic), [("ui".into(), false)]);
    assert!(!topic.trees[1].exists() && topic.trees[2].exists());
}

#[gpui_kit::test]
fn a_long_branch_stays_within_its_page_and_the_sheet_at_130_percent(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "main");
        sb.state.change_text_size(|_| 130).unwrap();
    });
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(900.), gpui_kit::px(768.)));
    let main = cx.sb.path("repos/main").display().to_string();
    open_repo_tab(cx, &main, "worktrees");
    wait_until(cx, |cx| cx.find("worktrees.branch").is_some());

    cx.click("worktrees.branch");
    cx.input("feature/very-long-worktree-branch-name-for-layout-stability");
    cx.click("worktrees.create");
    wait_until(cx, |cx| listed_worktree(cx).is_some());
    let tree = listed_worktree(cx).unwrap();
    fs::write(tree.join("dirty"), "change").unwrap();

    cx.click("worktrees.remove.0");
    wait_until(cx, |cx| cx.find(("trees.force", 0usize)).is_some());
    let bounds = |cx: &mut VisualTestContext, id: ElementId| cx.find(id).unwrap().bounds();
    let page = bounds(cx, "settings.worktrees".into());
    let path = bounds(cx, "worktrees.path.0".into());
    assert!(path.right() <= page.right() + gpui_kit::px(1.));
    let sheet = bounds(cx, "trees.sheet".into());
    let force = bounds(cx, ("trees.force", 0usize).into());
    assert!(force.right() <= sheet.right(), "{force:?} in {sheet:?}");
    cx.click(("trees.force", 0usize));
    let sheet = bounds(cx, "trees.sure".into());
    let discard = bounds(cx, "trees.sure.go".into());
    assert!(discard.right() <= sheet.right() && discard.bottom() <= sheet.bottom());
}

#[gpui_kit::test]
fn a_worktree_is_made_in_the_repository_whose_page_is_open(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        repo(sb, "web");
    });
    let api = cx.sb.path("repos/api").display().to_string();
    let web = cx.sb.path("repos/web");
    let web_path = web.display().to_string();
    open_repo_tab(cx, &api, "worktrees");
    wait_until(cx, |cx| cx.find("worktrees.branch").is_some());

    open_repo_tab(cx, &web_path, "worktrees");
    wait_until(cx, |cx| cx.find("worktrees.branch").is_some());

    reveal_setting(cx, "worktrees.branch");
    cx.click("worktrees.branch");
    cx.input("web-wt");
    reveal_setting(cx, "worktrees.create");
    cx.click("worktrees.create");
    wait_until(cx, |cx| listed_worktree(cx).is_some());
    assert!(
        !cx.sb.git(&web, &["branch", "--list", "web-wt"]).is_empty(),
        "worktree branch created in web"
    );
    assert!(
        cx.sb
            .git(&cx.sb.path("repos/api"), &["branch", "--list", "web-wt"])
            .is_empty(),
        "api must not get web's worktree"
    );
}

#[gpui_kit::test]
fn absent_worktree_recipe_folds_into_caption_under_branch_input(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "main");
    });
    let main = cx.sb.path("repos/main").display().to_string();
    open_repo_tab(cx, &main, "worktrees");
    wait_until(cx, |cx| {
        cx.find("worktrees.branch").is_some() && cx.find("worktrees.recipe").is_some()
    });

    let branch = cx.find("worktrees.branch").unwrap().bounds();
    let recipe = cx.find("worktrees.recipe").unwrap();
    assert!(
        recipe.label().is_some_and(|l| l.starts_with("No ")),
        "{:?}",
        recipe.label()
    );
    assert!(
        recipe.bounds().top() >= branch.bottom() - gpui_kit::px(1.),
        "absent recipe caption sits under branch input: {:?} vs {branch:?}",
        recipe.bounds()
    );
    assert!(
        recipe.bounds().size.height < gpui_kit::px(32.),
        "absent recipe caption stays compact: {:?}",
        recipe.bounds()
    );
}

#[gpui_kit::test]
fn repositories_page_groups_read_only_repos_and_shows_orphan_worktrees(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let kb = sb.path("kb");
        for name in ["docs", "specs"] {
            let dir = kb.join(name);
            fs::create_dir_all(&dir).unwrap();
            sb.git(&dir, &["init", "-q", "-b", "main"]);
            sb.commit(&dir, "README.md", name, "init");
        }
        api::add_folder_with_mode(&sb.state, None, kb.display().to_string(), true).unwrap();

        let ext = sb.path("outside/ext-app");
        fs::create_dir_all(&ext).unwrap();
        sb.git(&ext, &["init", "-q", "-b", "main"]);
        sb.commit(&ext, "README.md", "ext", "init");
        let orphan = sb.path("repos/orphan-wt");
        sb.git(
            &ext,
            &[
                "worktree",
                "add",
                "-qb",
                "orphan-wt",
                orphan.to_str().unwrap(),
            ],
        );
    });
    open_repositories(cx);
    let kb = cx.sb.path("kb").display().to_string();
    let docs = cx.sb.path("kb/docs").display().to_string();
    let specs = cx.sb.path("kb/specs").display().to_string();
    let ext = real(cx.sb.path("outside/ext-app")).display().to_string();
    let orphan = cx.sb.path("repos/orphan-wt").display().to_string();

    assert_eq!(
        cx.find(kb)
            .and_then(|e| e.label().map(String::from))
            .as_deref(),
        Some("kb")
    );
    assert!(cx.find("read-only").is_none());

    let listed = listed_repos(cx);
    assert!(
        listed.iter().any(|r| r.0 == docs && r.1 == "docs"),
        "{listed:?}"
    );
    assert!(
        listed.iter().any(|r| r.0 == specs && r.1 == "specs"),
        "{listed:?}"
    );
    let ext_row = listed
        .iter()
        .find(|r| r.1 == "ext-app")
        .unwrap_or_else(|| panic!("missing orphan parent ext-app in {listed:?}"));
    assert_eq!(real(&ext_row.0).display().to_string(), ext);
    assert!(
        listed.iter().any(|r| r.0 == orphan && r.1 == "orphan-wt"),
        "orphan worktree stands open under its repository's name: {listed:?}"
    );
}

#[gpui_kit::test]
fn a_folder_that_is_no_repository_any_more_says_what_can_be_done(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        repo(sb, "web");
    });
    let folder = cx.sb.path("repos").join("web");
    let web = folder.display().to_string();
    std::fs::write(folder.join(".git/HEAD"), "garbage").unwrap();
    cx.update(|w, cx| detached_app::repos::open(&web, w, cx));
    cx.update(|_, cx| kernel::invalidate::status(cx, &web))
        .detach();
    wait_until(cx, |cx| cx.find("repository.broken").is_some());
    assert!(cx.find("repository.tabs").is_none() && cx.find("repository.mission").is_none());
    cx.click("repository.remove");
    wait_until(cx, |cx| {
        cx.workspace(|w, cx| w.view(cx).repos().iter().all(|r| r.path != web))
    });
    assert!(cx.find("repositories.page").is_some());
}
