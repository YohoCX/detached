use std::fs;
use std::path::{Path, PathBuf};

use crate::common::*;
use detached_app::settings;
use detached_core::api;
use detached_core::git::worktree::RECIPE;
use detached_core::store::{Files, Kind, RepoStore};
use gpui_kit::{TestAppContext, VisualTestContext};
use kernel::workspace::Workspace;

fn listed_worktree(cx: &mut VisualTestContext) -> Option<PathBuf> {
    cx.find("worktrees.path.0")?.label().map(PathBuf::from)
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
    cx.workspace(|w, cx| w.set_current(Some(main.clone()), cx));
    cx.update(|_, cx| settings::open(cx, "worktrees"));
    wait_until(cx, |cx| {
        cx.find("worktrees.recipe")
            .is_some_and(|e| e.label().is_some_and(|l| l.starts_with("Recipe:")))
    });
    cx.click("worktrees.branch");
    cx.input("feat");
    cx.click("worktrees.create");
    wait_until(cx, |cx| cx.find("worktrees.tree.0").is_some());
    assert!(cx.find("worktrees.error").is_none());
    assert_eq!(fs::read_to_string(tree.join(".env")).unwrap(), "KEY=1\n");
    assert!(tree.join("install.log").exists());
    let listed = cx.update(|_, cx| Workspace::get(cx).repos().to_vec());
    let wt = listed
        .iter()
        .find(|r| real(&r.path) == real(&tree))
        .unwrap();
    assert_eq!(wt.worktree_of.as_deref(), Some(main.as_str()));
    assert_eq!(wt.name, "feat");
    cx.press("escape");
    assert_eq!(
        cx.workspace(|w, _| w
            .session_repos()
            .iter()
            .map(|r| r.path.clone())
            .collect::<Vec<_>>()),
        std::slice::from_ref(&main)
    );
    cx.update(|_, cx| settings::open(cx, "worktrees"));
    assert_eq!(real(listed_worktree(cx).unwrap()), real(&tree));
    assert!(cx.find("worktrees.path.1").is_none());
    wait_until(cx, |cx| cx.find("worktrees.remove.0").is_some());
    assert!(cx.find("worktrees.force.0").is_none());
    let tree_arg = tree.to_str().unwrap();
    cx.sb.git(Path::new(&main), &["worktree", "lock", tree_arg]);
    cx.click("worktrees.remove.0");
    wait_until(cx, |cx| {
        cx.find("worktrees.remove.0")
            .is_some_and(|button| button.label() == Some("Retry"))
    });
    assert!(
        cx.find("worktrees.error")
            .unwrap()
            .label()
            .unwrap()
            .contains("is locked")
    );
    assert!(cx.find("worktrees.force.0").is_none());
    cx.sb
        .git(Path::new(&main), &["worktree", "unlock", tree_arg]);

    fs::write(tree.join("draft.txt"), "wip").unwrap();
    cx.click("worktrees.remove.0");
    wait_until(cx, |cx| cx.find("worktrees.force.0").is_some());
    assert!(
        cx.find("worktrees.error")
            .unwrap()
            .label()
            .unwrap()
            .contains("has changes")
    );
    assert_eq!(fs::read_to_string(tree.join("draft.txt")).unwrap(), "wip");
    cx.click("worktrees.force.0");
    wait_until(cx, |cx| cx.find("worktrees.confirm.0").is_some());
    cx.click("worktrees.cancel.0");
    assert!(cx.find("worktrees.confirm.0").is_none());
    assert_eq!(fs::read_to_string(tree.join("draft.txt")).unwrap(), "wip");
    cx.click("worktrees.force.0");
    wait_until(cx, |cx| cx.find("worktrees.confirm.0").is_some());
    assert!(tree.join("draft.txt").exists());
    cx.click("worktrees.confirm.0");
    wait_until(cx, |cx| cx.find("worktrees.tree.0").is_none());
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
        wait_until(cx, |cx| cx.workspace(|w, _| w.id() == Some(id.as_str())));
        assert_eq!(cx.workspace(|w, _| w.session_repos().len()), 1);
        assert_eq!(
            cx.workspace(|w, _| w.current().map(String::from))
                .as_deref(),
            Some(main.as_str())
        );
        cx.update(|_, cx| settings::open(cx, "worktrees"));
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
fn host_worktrees_use_the_host_recipe_and_the_menu_stops_teardown(cx: &mut TestAppContext) {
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
    cx.workspace(|w, cx| {
        w.switch_scope(&scope, cx);
        w.set_current(Some(main.display().to_string()), cx);
    });
    cx.update(|_, cx| settings::open(cx, "worktrees"));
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
        wait_until(cx, |cx| cx.find("worktrees.force.0").is_some());
        cx.click("worktrees.force.0");
        cx.click("worktrees.confirm.0");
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
    let id = waiting(cx).unwrap();
    let cancel = core.ops.start(id as u64);
    cx.click("settings.close");
    wait_until(cx, |cx| {
        cx.find("settings").is_none() && cx.find(("op.cancel", id)).is_some()
    });
    cx.click(("op.cancel", id));
    wait_until(cx, |cx| {
        cx.activity(|a, _| a.ops_in(&scope).all(|op| op.id != id as u64))
    });
    assert!(cancel.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(fs::read_to_string(tree.join("draft")).unwrap(), "keep me");
    host.read(|cx| assert!(Activity::global(cx).read(cx).ops.is_empty()));

    fs::remove_file(fifo).unwrap();
    cx.update(|_, cx| settings::open(cx, "worktrees"));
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

#[gpui_kit::test]
fn worktree_confirm_row_and_long_branch_stay_within_page_at_130_percent(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "main");
        sb.state.change_text_size(|_| 130).unwrap();
    });
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(900.), gpui_kit::px(768.)));
    let main = cx.sb.path("repos/main").display().to_string();
    cx.workspace(|w, cx| w.set_current(Some(main), cx));
    cx.update(|_, cx| settings::open(cx, "worktrees"));
    wait_until(cx, |cx| cx.find("worktrees.branch").is_some());

    cx.click("worktrees.branch");
    cx.input("feature/very-long-worktree-branch-name-for-layout-stability");
    cx.click("worktrees.create");
    wait_until(cx, |cx| listed_worktree(cx).is_some());
    let tree = listed_worktree(cx).unwrap();
    fs::write(tree.join("dirty"), "change").unwrap();

    cx.click("worktrees.remove.0");
    wait_until(cx, |cx| cx.find("worktrees.force.0").is_some());
    cx.click("worktrees.force.0");
    wait_until(cx, |cx| cx.find("worktrees.confirm.0").is_some());

    let page = cx.find("settings.worktrees").unwrap().bounds();
    let path_b = cx.find("worktrees.path.0").unwrap().bounds();
    let cancel_b = cx.find("worktrees.cancel.0").unwrap().bounds();
    let confirm_b = cx.find("worktrees.confirm.0").unwrap().bounds();
    assert!(
        cancel_b.left() >= path_b.right() - gpui_kit::px(1.),
        "confirm sits beside the worktree: {cancel_b:?} vs {path_b:?}"
    );
    assert!(
        confirm_b.right() <= page.right() + gpui_kit::px(1.),
        "confirm stays inside page: {confirm_b:?} vs {page:?}"
    );
    assert!(
        path_b.right() <= page.right() + gpui_kit::px(1.),
        "path stays inside page: {path_b:?} vs {page:?}"
    );
}

#[gpui_kit::test]
fn worktrees_repo_picker_switches_to_other_repo_and_creates_worktree(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        repo(sb, "web");
    });
    let api = cx.sb.path("repos/api").display().to_string();
    let web = cx.sb.path("repos/web");
    let web_path = web.display().to_string();
    cx.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    cx.update(|_, cx| settings::open(cx, "worktrees"));
    wait_until(cx, |cx| cx.find("worktrees.branch").is_some());

    cx.update(|_, cx| settings::open_repo(cx, "worktrees", web_path));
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
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(api)
    );
}

#[gpui_kit::test]
fn absent_worktree_recipe_folds_into_caption_under_branch_input(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "main");
    });
    let main = cx.sb.path("repos/main").display().to_string();
    cx.workspace(|w, cx| w.set_current(Some(main), cx));
    cx.update(|_, cx| settings::open(cx, "worktrees"));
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
        cx.workspace(|w, _| w.repos().iter().all(|r| r.path != web))
    });
    assert!(cx.find("repositories.page").is_some());
}
