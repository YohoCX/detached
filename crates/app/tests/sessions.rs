use crate::archive;
use crate::common::*;
use detached_app::{actions, panel};
use detached_core::git::worktree::RECIPE;
use detached_core::sessions;
#[cfg(unix)]
use detached_core::store::{Kind, RepoStore};
use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{ElementId, SharedString, TestAppContext, VisualTestContext};
use kernel::calls::ScopeId;
use kernel::doc::{Doc, Location};
use kernel::ui_state;
use serde_json::json;
use std::path::{Path, PathBuf};

pub fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id).and_then(|e| e.label().map(String::from))
}

pub fn workspace(sb: &Sandbox) -> String {
    sb.state.get_settings().workspaces[0].id.clone()
}

pub fn checkout(sb: &Sandbox, name: &str) -> PathBuf {
    let main = repo(sb, name);
    let linked = sb.path(&format!("{name}-topic"));
    sb.git(
        &main,
        &[
            "worktree",
            "add",
            "-b",
            "topic",
            &linked.display().to_string(),
        ],
    );
    sb.commit_files(
        &main,
        "main file",
        [(format!("{name}-main.txt"), "Main scope marker\n")],
    );
    sb.commit_files(
        &linked,
        "session file",
        [(format!("{name}-topic.txt"), "Session scope marker")],
    );
    linked
}

pub fn in_list(cx: &mut VisualTestContext, id: &str) -> bool {
    cx.find(SharedString::from(format!("sessions.row.{id}")))
        .is_some_and(|e| e.selected() == Some(true))
}

/// Picks `act` in the menu of the mission's head.
pub fn session_menu(cx: &mut VisualTestContext, act: &'static str) {
    cx.click("mission.more");
    wait_until(cx, |cx| cx.find(act).is_some());
    cx.click(act);
}

pub fn open_archive_menu(cx: &mut VisualTestContext) {
    session_menu(cx, "archive");
}

/// Whether the tree of files has a line `name`.
fn in_tree(cx: &mut VisualTestContext, name: &str) -> bool {
    cx.update(|w, cx| {
        w.render_frame(cx);
        w.try_find("tree.files").is_some()
            && (0usize..200)
                .map_while(|i| w.within("tree.files").try_find(("line", i)))
                .any(|line| line.label() == Some(name))
    })
}

#[gpui_kit::test]
fn the_mission_names_others_that_conflict_with_it_and_the_order_to_merge(cx: &mut TestAppContext) {
    let lines = |line: usize, value: &str| {
        let mut rows: Vec<String> = (1..=20).map(|n| format!("line {n}")).collect();
        rows[line - 1] = value.into();
        format!("{}\n", rows.join("\n"))
    };
    let mut sets = vec![];
    let app = &mut open_app_with(cx, |sb| {
        let repo = repo(sb, "api");
        sb.commit(&repo, "shared.txt", &lines(1, "line 1"), "base");
        for (branch, name, line) in [
            ("alpha", "Alpha", 2),
            ("same-file", "SameFile", 19),
            ("conflict", "Conflict", 2),
        ] {
            let path = sb.path(&format!("api-{branch}"));
            let checkout = path.display().to_string();
            sb.git(&repo, &["worktree", "add", "-qb", branch, &checkout]);
            sb.commit(&path, "shared.txt", &lines(line, name), name);
            sets.push(
                sessions::adopt(&sb.state, &workspace(sb), name, &[checkout])
                    .unwrap()
                    .id,
            );
        }
    });
    let mission = |app: &mut VisualTestContext, id: &str| {
        app.workspace(|w, cx| w.switch_session(id, cx));
        app.update(|w, cx| panel::open_tool("mission", w, cx));
    };
    mission(app, &sets[0]);
    let first = ("mission.overlap", 0usize);
    wait_until(app, |app| {
        label(app, first).is_some_and(|row| row.contains("Conflict"))
    });
    let row = app.find(first).unwrap();
    let words = format!("{:?} {:?}", row.label(), row.description());
    assert!(words.contains("SameFile, Alpha, Conflict"), "{words}");
    assert!(words.contains("shared.txt:2"), "{words}");
    assert!(app.find(("mission.overlap", 1usize)).is_none());

    app.click(first);
    wait_until(app, |app| {
        app.workspace(|w, cx| w.view(cx).session_id() == sets[2])
    });

    mission(app, &sets[1]);
    wait_until(app, |app| {
        app.update(|_, cx| {
            let all = kernel::workset::overlaps(cx, &sets[1]);
            !all.read(cx).loading() && all.read(cx).value.is_some()
        })
    });
    assert!(
        app.find(first).is_none(),
        "other lines of a file are no conflict"
    );
}

#[gpui_kit::test]
fn changes_follow_the_missions_own_worktrees(cx: &mut TestAppContext) {
    let mut session = None;
    let app = &mut open_app_with(cx, |sb| {
        let paths = ["api", "web"].map(|name| checkout(sb, name).display().to_string());
        session = Some(sessions::adopt(&sb.state, &workspace(sb), "Maintenance", &paths).unwrap());
    });
    let session = session.unwrap();
    let member = |name: &str| {
        let mut all = session.members.iter();
        all.find(|m| m.path.ends_with(name)).unwrap()
    };
    let (api, web) = (member("api-topic"), member("web-topic"));
    app.workspace(|w, cx| w.switch_session(&session.id, cx));
    app.update(|w, cx| panel::open_tool("changes", w, cx));
    app.update(|w, cx| w.within("changes.from").click(("option", 1usize), cx));
    let row = |app: &mut VisualTestContext, name: &str| {
        let ids = (0..2).flat_map(|at| (0..5).map(move |i| format!("changes.file.{at}.{i}")));
        ids.map(SharedString::from)
            .find(|id| label(app, id.clone()).is_some_and(|row| row.contains(name)))
    };
    let diff = |app: &mut VisualTestContext, wanted: &str| {
        label(app, "changes.diff").is_some_and(|diff| diff == wanted)
    };
    let refresh = |app: &mut VisualTestContext, worktree: &str| {
        app.update(|_, cx| kernel::invalidate::status(cx, worktree).detach());
    };
    std::fs::write(
        Path::new(&api.repo).join("api-main.txt"),
        "Other checkout\n",
    )
    .unwrap();
    refresh(app, &api.repo);
    let topic = Path::new(&api.path).join("api-topic.txt");
    std::fs::write(&topic, "Updated content\n").unwrap();
    refresh(app, &api.path);
    wait_until(app, |app| row(app, "api-topic.txt").is_some());
    assert!(row(app, "api-main.txt").is_none());
    let file = row(app, "api-topic.txt").unwrap();
    app.click(file);
    wait_until(app, |app| diff(app, "api-topic.txt, 1 added, 1 removed"));
    std::fs::write(&topic, "Updated again\nand again\n").unwrap();
    refresh(app, &api.path);
    wait_until(app, |app| diff(app, "api-topic.txt, 2 added, 1 removed"));

    let tree = Path::new(&web.path);
    std::fs::write(tree.join("badge.bin"), b"\0binary").unwrap();
    std::fs::write(tree.join("added.txt"), "Fresh file\nWith two lines\n").unwrap();
    std::fs::remove_file(tree.join("web-topic.txt")).unwrap();
    refresh(app, &web.path);
    wait_until(app, |app| {
        ["badge.bin", "added.txt", "web-topic.txt"]
            .iter()
            .all(|name| row(app, name).is_some())
    });
    for (name, line) in [
        ("added.txt", "added.txt, 2 added, 0 removed"),
        ("web-topic.txt", "web-topic.txt, 0 added, 1 removed"),
    ] {
        let file = row(app, name).unwrap();
        app.click(file);
        wait_until(app, |app| diff(app, line));
    }
    let file = row(app, "badge.bin").unwrap();
    app.click(file);
    wait_until(app, |app| app.find("changes.open").is_some());
}

#[gpui_kit::test]
fn checkouts_that_are_not_current_are_watched_in_main_and_in_missions(cx: &mut TestAppContext) {
    let mut session = None;
    let app = &mut open_app_with(cx, |sb| {
        let api = checkout(sb, "api");
        let web = checkout(sb, "web");
        let web_member = sb.path("repos/web-topic");
        sb.git(
            &sb.path("repos/web"),
            &[
                "worktree",
                "move",
                web.to_str().unwrap(),
                web_member.to_str().unwrap(),
            ],
        );
        session = Some(
            sessions::adopt(
                &sb.state,
                &workspace(sb),
                "Maintenance",
                &[api.display().to_string(), web_member.display().to_string()],
            )
            .unwrap(),
        );
    });
    let session = session.unwrap();
    let web = session
        .members
        .iter()
        .find(|m| m.path.ends_with("web-topic"))
        .unwrap();
    let watching =
        |app: &mut VisualTestContext| app.update(|_, cx| kernel::invalidate::watching(cx));
    let current_is_other = |app: &mut VisualTestContext, path: &str| {
        app.update(|_, cx| {
            kernel::workspace::Workspace::get(cx)
                .current()
                .is_some_and(|p| p != path)
        })
    };
    let changed = |app: &mut VisualTestContext, path: &str| {
        app.update(|_, cx| {
            kernel::repo::Repo::get(cx, path)
                .and_then(kernel::repo::Repo::status)
                .is_some_and(|status| !status.changes.is_empty())
        })
    };
    app.update(|_, cx| kernel::invalidate::watch(cx));
    wait_watched(app, watching);
    assert!(current_is_other(app, &web.repo));
    let main_file = std::path::Path::new(&web.repo).join("web-main.txt");
    std::fs::write(&main_file, "Changed in Main\n").unwrap();
    wait_watched(app, |app| changed(app, &web.repo));
    std::fs::write(main_file, "Main scope marker\n").unwrap();
    wait_watched(app, |app| !changed(app, &web.repo));

    app.workspace(|w, cx| w.switch_session(&session.id, cx));
    app.update(|w, cx| panel::open_tool("changes", w, cx));
    wait_watched(app, watching);
    assert!(current_is_other(app, &web.path));
    let member_file = std::path::Path::new(&web.path).join("new.txt");
    std::fs::write(&member_file, "Saved in the session\n").unwrap();
    wait_watched(app, |app| changed(app, &web.path));
    std::fs::remove_file(member_file).unwrap();
    wait_watched(app, |app| !changed(app, &web.path));
}

#[gpui_kit::test]
fn the_list_switches_the_tree_go_to_file_and_find_to_the_session_members(cx: &mut TestAppContext) {
    let mut id = String::new();
    let mut app = open_app_with(cx, |sb| {
        let linked = checkout(sb, "api");
        checkout(sb, "web");
        id = sessions::adopt(
            &sb.state,
            &workspace(sb),
            "Renewal",
            &[linked.display().to_string()],
        )
        .unwrap()
        .id;
    });
    let ws = workspace(&app.sb);
    let cx = &mut app;
    let named = cx
        .find(SharedString::from(format!("sessions.row.{id}")))
        .unwrap();
    assert!(named.label().is_some_and(|l| l.starts_with("Renewal")));
    open_all(cx);
    let title = label(cx, "title.session");
    assert_eq!(title.as_deref(), Some("All repositories"));
    cx.update(|w, cx| panel::open_tool("project", w, cx));
    wait_until(cx, |cx| in_tree(cx, "api") && in_tree(cx, "web"));

    cx.click(SharedString::from(format!("sessions.row.{id}")));
    cx.update(|w, cx| panel::open_tool("project", w, cx));
    wait_until(cx, |cx| in_list(cx, &id) && in_tree(cx, "api-topic.txt"));
    assert!(!in_tree(cx, "web"));
    assert_eq!(
        cx.update(|_, cx| ui_state::get::<String>(&format!("session.current.{ws}"), cx))
            .as_deref(),
        Some(id.as_str())
    );
    cx.press("secondary-p");
    cx.input("topic.txt");
    wait_until(cx, |cx| {
        label(cx, ("palette.row", 0usize)).as_deref() == Some("api-topic.txt")
    });
    assert!(cx.find(("palette.row", 1usize)).is_none());
    cx.press("enter");
    let is_linked = cx.workspace(
        |w, cx| matches!(w.view(cx).shown(), Some(Doc::File(loc)) if loc.repo.ends_with("api-topic")),
    );
    assert!(is_linked);
    wait_until(cx, |cx| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.find_all("input-state").into_iter().any(|e| {
                e.path().contains(&ElementId::from("viewer.code")) && e.focused() == Some(true)
            })
        })
    });
    cx.press("secondary-shift-f");
    assert!(cx.find("find").is_some());
    cx.input("scope marker");
    wait_until(cx, |cx| {
        label(cx, "find.status").as_deref() == Some("1 match in 1 file")
    });
    assert_eq!(
        label(cx, ("find.match", 1usize)).as_deref(),
        Some("Session scope marker")
    );
    cx.press("escape");
    open_all(cx);
    cx.press("secondary-p");
    cx.input("main.txt");
    wait_until(cx, |cx| cx.find(("palette.row", 1usize)).is_some());
    assert!(cx.find(("palette.row", 2usize)).is_none());
}

#[gpui_kit::test]
fn adopts_one_worktree_per_repo_and_keeps_the_name_editable(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        checkout(sb, "api");
        let second = sb.path("api-other");
        sb.git(
            &sb.path("repos/api"),
            &[
                "worktree",
                "add",
                "-b",
                "other",
                &second.display().to_string(),
            ],
        );
        std::fs::write(second.join("draft"), "").unwrap();
    });
    open_all(cx);
    let asked = |cx: &mut VisualTestContext| {
        wait_until(cx, |cx| cx.find(("sessions.candidate", 1usize)).is_some());
    };
    cx.click("page.repositories");
    cx.click("repositories.more");
    cx.click("session.adopt");
    asked(cx);
    cx.press("escape");
    cx.update(|_, cx| detached_app::settings::open(cx, "workspace"));
    wait_until(cx, |cx| cx.find("settings.workspace.adopt.go").is_some());
    reveal_setting(cx, "settings.workspace.adopt.go");
    cx.click("settings.workspace.adopt.go");
    asked(cx);
    cx.press("escape");
    open_all(cx);
    cx.click("mission.more");
    cx.click("session.adopt");
    asked(cx);
    let says = |cx: &mut VisualTestContext, words: &str| {
        cx.update(|w, _| texts(w).iter().any(|t| t.text() == words))
    };
    assert!(says(cx, "1 file not committed") && says(cx, "No changes"));
    let mut candidate = |name: &str| {
        (0usize..2)
            .map(|i| ("sessions.candidate", i))
            .find(|&id| label(cx, id).as_deref() == Some(name))
            .unwrap_or_else(|| panic!("missing worktree candidate {name}"))
    };
    let topic = candidate("api · topic");
    let other = candidate("api · other");
    cx.input("Release");
    cx.click(topic);
    cx.click(other);
    assert_eq!(cx.find(topic).unwrap().checked(), Some(false));
    assert_eq!(cx.find(other).unwrap().checked(), Some(true));
    cx.click("sessions.submit");
    wait_until(cx, |cx| {
        cx.workspace(|w, cx| w.view(cx).session_name() == "Release")
    });
    assert!(cx.find("sessions.provision").is_none());
    assert!(cx.find("sessions.sheet").is_none());
    let ws = workspace(&cx.sb);
    let list = sessions::list(&cx.sb.state, &ws).unwrap().sets;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].members.len(), 1);
    assert_eq!(
        Path::new(&list[0].members[0].path).canonicalize().unwrap(),
        cx.sb.path("api-other").canonicalize().unwrap()
    );
    session_menu(cx, "rename");
    let head = cx.find("mission.head").unwrap().bounds().size.width;
    let field = cx.find("mission.name").unwrap().bounds().size.width;
    assert!(field > head / 2., "{field:?} of {head:?}");
    cx.press("secondary-a");
    cx.input("Next release");
    cx.press("enter");
    wait_until(cx, |cx| {
        cx.workspace(|w, cx| w.view(cx).session_name() == "Next release")
    });
    let renamed = sessions::list(&cx.sb.state, &ws).unwrap().sets;
    assert_eq!(renamed.len(), 1);
    assert_eq!(renamed[0].name, "Next release");
    assert_eq!(renamed[0].id, list[0].id);
    assert_eq!(renamed[0].members[0].path, list[0].members[0].path);
}

#[gpui_kit::test]
fn the_worktree_picker_leaves_the_mission_or_opens_the_one_it_made(cx: &mut TestAppContext) {
    let mut original = String::new();
    let app = &mut open_app_with(cx, |sb| {
        checkout(sb, "api");
        let linked = checkout(sb, "root");
        original = sessions::adopt(
            &sb.state,
            &workspace(sb),
            "Previous",
            &[linked.display().to_string()],
        )
        .unwrap()
        .id;
        for n in 2..=10 {
            repo(sb, &format!("repo-{n:02}"));
        }
    });
    app.click(SharedString::from(format!("sessions.row.{original}")));
    let value = |cx: &mut VisualTestContext, id: ElementId| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.within(id).find("input-state").value().map(String::from)
        })
    };

    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "session.adopt"));
    wait_until(app, |cx| cx.find(("sessions.candidate", 0usize)).is_some());
    assert_eq!(value(app, "sessions.name".into()).as_deref(), Some(""));
    app.press("escape");
    assert!(app.find("sessions.sheet").is_none());
    assert!(app.find("sessions.provision").is_none());
    assert!(app.workspace(|w, cx| w.view(cx).session_id() == original));

    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "session.adopt"));
    wait_until(app, |cx| cx.find(("sessions.candidate", 0usize)).is_some());
    let api = (0usize..2)
        .map(|index| ("sessions.candidate", index))
        .find(|id| label(app, *id).is_some_and(|name| name.starts_with("api ·")))
        .unwrap();
    app.input("Imported");
    app.click(api);
    app.click("sessions.submit");
    wait_until(app, |cx| {
        cx.workspace(|w, cx| w.view(cx).session_name() == "Imported")
    });
    assert!(app.find("sessions.sheet").is_none());
    assert!(app.find("sessions.provision").is_none());
}

#[gpui_kit::test]
fn a_branch_git_refuses_adds_no_repository(cx: &mut TestAppContext) {
    let (app, id) = &mut mission_of_api(cx, |sb| {
        repo(sb, "web");
    });
    add_form(app);
    assert_eq!(app.find("sessions.create.submit").unwrap().disabled(), None);
    app.click(("sessions.customize", 0usize));
    app.update(|w, cx| {
        w.within(("sessions.override", 0usize))
            .click("input-state", cx)
    });
    app.input("bad branch");
    wait_until(app, |cx| cx.find(("sessions.refusal", 0usize)).is_some());
    assert_eq!(
        app.find("sessions.create.submit").unwrap().disabled(),
        Some(true)
    );
    app.press("escape");
    assert!(app.find("sessions.provision").is_none());
    let set = sessions::get(&app.sb.state, &workspace(&app.sb), id).unwrap();
    assert_eq!(set.members.len(), 1);
}

/// The app at a mission of a worktree of `api`.
fn mission_of_api(cx: &mut TestAppContext, more: impl FnOnce(&Sandbox)) -> (TestApp, String) {
    let mut id = String::new();
    let mut app = open_app_with(cx, |sb| {
        let api = checkout(sb, "api").display().to_string();
        more(sb);
        let set = sessions::adopt(&sb.state, &workspace(sb), "Banner copy", &[api]);
        id = set.unwrap().id;
    });
    enter_room(&mut app, &id);
    (app, id)
}

fn add_web(app: &mut VisualTestContext) {
    session_menu(app, "add");
    wait_until(app, |cx| cx.find(("sessions.repository", 0usize)).is_some());
    let web = (0usize..9)
        .map(|i| ("sessions.repository", i))
        .find(|id| label(app, *id).as_deref() == Some("web"));
    app.click(web.unwrap());
}

/// The sheet that adds a repository, with `web` picked.
fn add_form(app: &mut VisualTestContext) {
    add_web(app);
    wait_until(app, |cx| ready(cx, "sessions.create.submit"));
}

#[gpui_kit::test]
fn the_base_picker_keeps_the_remote_ref_when_a_tag_has_the_same_name(cx: &mut TestAppContext) {
    let mut release = String::new();
    let (app, id) = &mut mission_of_api(cx, |sb| {
        let repo = sb.clone_pair("repos/web");
        release = sb.git(&repo, &["rev-parse", "HEAD"]);
        sb.git(&repo, &["push", "-q", "origin", "HEAD:refs/heads/release"]);
        sb.commit(&repo, "main", "main\n", "main moves");
        sb.git(&repo, &["tag", "origin/release"]);
    });
    add_form(app);
    app.click(("sessions.customize", 0usize));
    app.click(("sessions.base", 0usize));
    pick_branch(app, "origin/release");
    wait_until(app, |cx| {
        label(cx, ("sessions.base", 0usize)).as_deref() == Some("origin/release")
            && ready(cx, "sessions.create.submit")
    });
    app.click("sessions.create.submit");
    wait_until(app, |cx| {
        cx.workspace(|w, cx| w.view(cx).session_repos().len() == 2)
    });
    let set = sessions::get(&app.sb.state, &workspace(&app.sb), id).unwrap();
    let member = &set.members[1];
    assert_eq!(member.base.as_deref(), Some("refs/remotes/origin/release"));
    assert_eq!(member.base_sha, release);
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_worktree_whose_install_failed_says_so_and_has_a_terminal(cx: &mut TestAppContext) {
    let (app, _) = &mut mission_of_api(cx, |sb| {
        let web = repo(sb, "web");
        let recipe = "install = \"exit 3\"\n";
        let files = [(PathBuf::new(), recipe.as_bytes().to_vec())].into();
        let store = RepoStore::open(&sb.state, &web).unwrap();
        (store.write(&sb.state, Kind::Recipes, RECIPE, &files)).unwrap();
    });
    add_form(app);
    app.click("sessions.create.submit");
    wait_until(app, |cx| cx.find(("sessions.term", 1usize)).is_some());
    assert!(app.find(("sessions.retry", 1usize)).is_some());
    app.click(("sessions.term", 1usize));
    wait_until(app, |cx| cx.find("terminal").is_some());
    assert!(app.find("sessions.provision").is_none());
}

fn code_open(cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| {
        window.render_frame(cx);
        window
            .find_all("input-state")
            .into_iter()
            .any(|e| e.path().contains(&ElementId::from("viewer.code")) && e.visible())
    })
}

#[gpui_kit::test]
fn a_mission_takes_a_repository_and_comes_back_from_history_with_its_file(cx: &mut TestAppContext) {
    let (mut app, _) = mission_of_api(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        sb.commit_files(&sb.path("api-topic"), "notes", [("notes.txt", "A note\n")]);
        repo(sb, "web");
    });
    let ws = workspace(&app.sb);
    add_form(&mut app);
    app.click("sessions.create.submit");
    wait_until(&mut app, |cx| {
        cx.workspace(|w, cx| w.view(cx).session_repos().len() == 2)
    });
    let set = sessions::list(&app.sb.state, &ws).unwrap().sets.remove(0);
    assert_eq!(set.members.len(), 2);
    let api = &set.members[0].path;
    assert!(PathBuf::from(api).join("notes.txt").exists());
    app.update(|_, cx| detached_app::chat::ask(api.clone(), "say Archived reply".into(), cx));
    wait_until(&mut app, |app| {
        app.update(|_, cx| {
            detached_app::chat::find(api, 0, cx)
                .is_some_and(|c| c.read(cx).state(cx) == kernel::chat::State::Done)
        })
    });
    let id = app.update(|_, cx| {
        detached_app::chat::find(api, 0, cx)
            .unwrap()
            .read(cx)
            .conversation(cx)
            .unwrap()
            .to_owned()
    });
    let loc = Location {
        repo: api.clone(),
        path: "notes.txt".into(),
        rev: None,
        line: None,
        doc: None,
    };
    app.workspace(|w, cx| w.show_tab(Doc::File(loc), true, cx));
    wait_until(&mut app, code_open);
    std::fs::write(PathBuf::from(api).join("draft.txt"), "keep me").unwrap();

    let gone = |cx: &mut VisualTestContext, id: &str| {
        cx.find(SharedString::from(format!("sessions.row.{id}")))
            .is_none()
    };
    open_archive_menu(&mut app);
    wait_until(&mut app, |cx| gone(cx, &set.id));
    assert!(app.find("sessions.provision").is_none(), "nothing is asked");
    wait_until(&mut app, |cx| {
        cx.find("page.today").unwrap().selected() == Some(true) && cx.find("notice.act").is_some()
    });
    app.click("notice.act");
    wait_until(&mut app, |cx| in_list(cx, &set.id) && code_open(cx));

    open_archive_menu(&mut app);
    wait_until(&mut app, |cx| gone(cx, &set.id));
    archive::history(&mut app);
    wait_until(&mut app, |cx| archive::row(cx, "Banner copy").is_some());
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "session.switch"));
    app.input("Banner copy");
    wait_until(&mut app, |cx| {
        cx.find(("palette.row", 0usize))
            .is_some_and(|e| e.label() == Some("Banner copy"))
    });
    app.press("enter");
    wait_until(&mut app, |cx| in_list(cx, &set.id) && code_open(cx));
    let restored = app.update(|_, cx| detached_app::chat::find(api, 0, cx).unwrap());
    wait_until(&mut app, |app| {
        app.update(|_, cx| {
            restored.read(cx).feed(cx).any(
                |(_, item)| matches!(item, kernel::session::Item::Text(t) if t == "Archived reply"),
            )
        })
    });
    assert!(app.update(|_, cx| restored.read(cx).shows(&id, cx)));
    assert_eq!(app.find("page.history").unwrap().selected(), Some(false));
    assert_eq!(
        std::fs::read_to_string(PathBuf::from(api).join("draft.txt")).unwrap(),
        "keep me"
    );

    open_archive_menu(&mut app);
    wait_until(&mut app, |cx| gone(cx, &set.id));
    archive::history(&mut app);
    wait_until(&mut app, |cx| {
        archive::row(cx, "Banner copy · Archived").is_some()
    });
    let remove = |app: &mut VisualTestContext| {
        archive::act(app, "Banner copy", "history.removeTrees");
        wait_until(app, |cx| {
            cx.find("trees.go").is_some_and(|e| e.disabled().is_none())
        });
    };
    remove(&mut app);
    app.press("escape");
    assert!(app.find("trees.sheet").is_none());
    remove(&mut app);
    app.click("trees.go");
    let web = PathBuf::from(&set.members[1].path);
    let gone = |cx: &mut VisualTestContext| {
        let row = cx.find(("trees.row", 1usize));
        row.is_some_and(|row| row.label().unwrap().ends_with(": Removed"))
    };
    wait_until(&mut app, gone);
    assert!(!web.exists());
    // The one with a draft waits for its own answer.
    assert!(app.find(("trees.force", 0usize)).is_some());
    assert!(PathBuf::from(api).join("draft.txt").exists());
    app.click("trees.cancel");
    wait_until(&mut app, |cx| cx.find("trees.sheet").is_none());
    wait_until(&mut app, |cx| {
        cx.workspace(|w, cx| {
            w.view(cx)
                .sessions()
                .iter()
                .any(|s| s.id == set.id && !s.members[1].state.usable())
        })
    });
    archive::act(&mut app, "Banner copy", "history.bringBack");
    wait_until(&mut app, |cx| cx.find("sessions.resume.confirm").is_some());
    app.click("sessions.resume.confirm");
    wait_until(&mut app, |cx| in_list(cx, &set.id) && code_open(cx));
    assert!(web.exists());
    assert!(PathBuf::from(api).join("draft.txt").exists());
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_terminal_moves_live_and_restarts_in_its_pane_and_worktree(cx: &mut TestAppContext) {
    use detached_app::{actions, shell, terminal::Terminals};
    use kernel::workspace::Workspace;

    // SAFETY: the other tests in this executable do not start a shell.
    unsafe { std::env::set_var("SHELL", "/bin/sh") };
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
    });
    let cwd = app.workspace(|w, cx| w.view(cx).session_repos()[0].path.clone());
    app.update(|_, cx| {
        Workspace::global(cx).update(cx, |w, cx| {
            w.show_tab(
                Doc::Terminal {
                    id: 0,
                    cwd: cwd.clone(),
                    title: None,
                    hosted: None,
                },
                true,
                cx,
            );
        });
    });

    fn terminal(cx: &mut VisualTestContext) -> Option<u64> {
        cx.update(|_, cx| {
            Terminals::global(cx)
                .read(cx)
                .docked
                .last()
                .map(|s| s.entity_id().as_u64())
        })
    }
    fn output(cx: &mut VisualTestContext, line: &str) -> bool {
        cx.update(|w, cx| {
            w.render_frame(cx);
            (0usize..)
                .map_while(|i| w.try_find(("terminal.row", i)))
                .any(|e| e.label().is_some_and(|l| l.trim() == line))
        })
    }
    wait_until(app, |cx| terminal(cx).is_some());
    enter_posix_shell(app);
    let id = terminal(app).unwrap();
    app.input("export DETACHED_PANES_TEST=kept");
    app.press("enter");
    app.update(|w, cx| actions::dispatch(w, cx, "pane.splitDown"));
    settle(app);
    assert_eq!(terminal(app), Some(id));
    assert!(app.find("terminal.strip").is_some());

    app.click("terminal");
    app.input("printf 'session-%s\\n' \"$DETACHED_PANES_TEST\"");
    app.press("enter");
    wait_until(app, |cx| output(cx, "session-kept"));

    app.input("pwd -P");
    app.press("enter");
    let expected = std::fs::canonicalize(&cwd).unwrap().display().to_string();
    wait_until(app, |cx| output(cx, &expected));

    let config = app.sb.state.config_dir.clone();
    app.update(|w, _| w.remove_window());
    settle(app);
    let again = app.cx.cx.update(|cx| {
        ui_state::flush(cx);
        ui_state::init(&config, cx);
        fn legacy_terminal(value: &mut serde_json::Value, id: u64) -> bool {
            match value {
                serde_json::Value::Object(fields) => {
                    if let Some(terminal) = fields.get_mut("Terminal") {
                        terminal["id"] = json!(id);
                        true
                    } else {
                        fields.values_mut().any(|child| legacy_terminal(child, id))
                    }
                }
                serde_json::Value::Array(items) => {
                    items.iter_mut().any(|child| legacy_terminal(child, id))
                }
                _ => false,
            }
        }
        let ws = Workspace::get(cx).id().unwrap();
        let key = format!("session.{ws}.{}.layout", Workspace::get(cx).session_id());
        let mut saved: serde_json::Value = ui_state::get(&key, cx).unwrap();
        assert!(legacy_terminal(&mut saved, id));
        ui_state::set(&key, saved, cx);
        shell::open(cx).unwrap()
    });
    let mut again = VisualTestContext::from_window(again, &app.cx.cx);
    open_all(&mut again);
    wait_until(&mut again, |cx| terminal(cx).is_some_and(|new| new != id));
    assert!(again.find("terminal.strip").is_some());
    let new = terminal(&mut again).unwrap();
    again.click("terminal");
    enter_posix_shell(&mut again);
    again.input("printf 'session-%s\\n' \"$DETACHED_PANES_TEST\"");
    again.press("enter");
    wait_until(&mut again, |cx| output(cx, "session-"));
    again.input("pwd -P");
    again.press("enter");
    wait_until(&mut again, |cx| output(cx, &expected));

    let pid_file = app.sb.path("background-pid");
    again.input(&format!("sleep 60 & echo $! > '{}'", pid_file.display()));
    again.press("enter");
    wait_until(&mut again, |_| pid_file.is_file());
    let pid = std::fs::read_to_string(pid_file).unwrap();
    let exists = || {
        std::process::Command::new("/bin/kill")
            .args(["-0", pid.trim()])
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    };
    assert!(exists());
    again.input("sleep 61");
    again.press("enter");
    wait_until(&mut again, |cx| {
        cx.update(|_, cx| {
            Terminals::global(cx)
                .read(cx)
                .docked
                .last()
                .is_some_and(|s| s.read(cx).running())
        })
    });
    again.update(|w, cx| actions::dispatch(w, cx, "tab.close"));
    assert!(again.find("closing").is_some());
    again.click("closing.cancel");
    settle(&again);
    assert_eq!(terminal(&mut again), Some(new));
    again.update(|w, cx| actions::dispatch(w, cx, "tab.close"));
    again.click("closing.go");
    wait_until(&mut again, |cx| terminal(cx) == Some(id) && !exists());
    again.update(|_, cx| Terminals::global(cx).update(cx, |t, _| t.docked.clear()));
}

#[gpui_kit::test]
fn the_tab_switcher_goes_between_the_tabs_of_the_panel(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
    });
    let repo = app.workspace(|w, cx| w.view(cx).session_repos()[0].path.clone());
    app.update(|w, cx| panel::open_tool("mission", w, cx));
    app.workspace(|w, cx| {
        w.show_tab(
            Doc::File(Location {
                repo,
                rev: None,
                path: "README.md".into(),
                line: None,
                doc: None,
            }),
            true,
            cx,
        );
    });
    wait_until(app, |cx| cx.find("doc.file.README.md").is_some());
    app.update(|w, cx| actions::dispatch(w, cx, "tabs.switcher"));
    settle(app);
    assert_eq!(label(app, "palette").as_deref(), Some("Switch tab"));
    let rows: Vec<_> = (0usize..12)
        .map_while(|i| label(app, ("palette.row", i)))
        .collect();
    assert!(rows.iter().any(|row| row == "Checkouts"), "{rows:?}");
    app.press("enter");
    wait_until(app, |app| {
        app.find("doc.session-overview")
            .is_some_and(|tab| tab.checked() == Some(true))
    });
}

#[gpui_kit::test]
fn a_live_layout_keeps_an_unavailable_document_as_a_closable_tab(cx: &mut TestAppContext) {
    let mut key = String::new();
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "app");
        key = format!("session.{}.main.layout", workspace(sb));
        let mut dock: serde_json::Value =
            serde_json::from_str(include_str!("fixtures/dock-0.5.0.json")).unwrap();
        dock["center"]["children"][0]["children"] = json!([
            {"panel_name": "doc", "children": [], "info": {"panel": {
                "doc": {"RemovedKind": {"path": "memento.txt", "annotation": 19}},
                "keep": true, "workspace": workspace(sb), "session": "main"
            }}},
            {"panel_name": "doc", "children": [], "info": {"panel": {
                "doc": {"OlderKind": {"path": "other.txt"}},
                "keep": true, "workspace": workspace(sb), "session": "main"
            }}}
        ]);
        dock["center"]["children"][0]["info"]["tabs"]["active_index"] = json!(0);
        write(
            &sb.state.config_dir,
            [(
                "ui.json",
                json!({&key: {"dock": dock, "focus": 0}}).to_string(),
            )],
        );
    });
    let missing = |app: &mut VisualTestContext, name: &str| {
        (0usize..9)
            .map(|i| SharedString::from(format!("tab.missing.{i}")))
            .find(|id| label(app, id.clone()).is_some_and(|tab| tab.contains(name)))
    };
    open_all(app);
    wait_until(app, |cx| missing(cx, "memento.txt").is_some());
    let first = missing(app, "memento.txt").unwrap();
    app.click(first);
    wait_until(app, |cx| {
        label(cx, "dock.missing").is_some_and(|label| label.contains("memento.txt"))
    });
    let saved: serde_json::Value = app.update(|_, cx| ui_state::get(&key, cx).unwrap());
    assert!(saved.to_string().contains("\"annotation\":19"));
    let other = missing(app, "other.txt").unwrap();
    app.click(other);
    wait_until(app, |cx| {
        label(cx, "dock.missing").is_some_and(|label| label.contains("other.txt"))
    });
    app.click("dock.missing.close");
    wait_until(app, |cx| missing(cx, "other.txt").is_none());
    let saved: serde_json::Value = app.update(|_, cx| ui_state::get(&key, cx).unwrap());
    assert!(saved.to_string().contains(r#""annotation":19"#));
    assert!(!saved.to_string().contains("OlderKind"));
    let first = missing(app, "memento.txt").unwrap();
    app.click(first);
    app.click("dock.missing.close");
    wait_until(app, |cx| missing(cx, "memento.txt").is_none());
    let saved: serde_json::Value = app.update(|_, cx| ui_state::get(&key, cx).unwrap());
    assert!(!saved.to_string().contains("RemovedKind"));
}

#[gpui_kit::test]
fn a_file_view_saves_its_cursor_and_scroll_in_its_session_layout(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let path = repo(sb, "api");
        let text: String = (1..=180)
            .map(|line| format!("editor line {line}\n"))
            .collect();
        sb.commit_files(&path, "long file", [("long.txt", text)]);
    });
    let repo = app.workspace(|w, cx| w.view(cx).session_repos()[0].path.clone());
    app.workspace(|w, cx| {
        w.show_tab(
            Doc::File(Location {
                repo,
                rev: None,
                path: "long.txt".into(),
                line: None,
                doc: None,
            }),
            true,
            cx,
        );
    });
    wait_until(app, |cx| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.find_all("input-state").iter().any(|e| {
                e.value()
                    .is_some_and(|text| text.contains("editor line 180"))
            })
        })
    });
    app.press("secondary-l");
    app.input("130:5");
    app.press("enter");
    let key = format!("session.{}.main.layout", workspace(&app.sb));
    let raw = app.update(|w, cx| {
        w.render_frame(cx);
        detached_app::dock::save_current(cx);
        ui_state::get::<serde_json::Value>(&key, cx)
            .unwrap()
            .to_string()
    });
    assert!(
        raw.contains(r#""line":129"#) && raw.contains(r#""column":4"#) && raw.contains(r#""y":-"#),
        "{raw}"
    );
}

#[gpui_kit::test]
fn archiving_refuses_a_live_chat_process_and_terminal_on_its_member(cx: &mut TestAppContext) {
    use detached_app::terminal::Terminals;
    use detached_core::adapters::CLAUDE;
    use detached_core::backend::{Kind, Spec};
    use detached_core::processes::{self, Definition};

    let mut set = None;
    let mut app = open_app_with(cx, |sb| {
        let tree = checkout(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
        processes::save(
            &sb.state,
            &tree,
            &Definition {
                name: "serve".into(),
                command: if cfg!(windows) {
                    "ping -n 60 127.0.0.1 >NUL".into()
                } else {
                    "sleep 60".into()
                },
                ..Default::default()
            },
        )
        .unwrap();
        set = Some(
            sessions::adopt(
                &sb.state,
                &workspace(sb),
                "Active",
                &[tree.to_string_lossy().into()],
            )
            .unwrap(),
        );
    });
    let set = set.unwrap();
    let path = set.members[0].path.clone();
    app.click(SharedString::from(format!("sessions.row.{}", set.id)));

    let refused = |app: &mut VisualTestContext, reason: &str| {
        open_archive_menu(app);
        assert!(
            label(app, "sessions.provision.error").is_some_and(|s| s.contains(reason)),
            "{reason}"
        );
        assert!(app.workspace(|w, cx| w.view(cx).session_name() == "Active"));
        assert!(app.find("history.page").is_none());
        app.click("sessions.provision.cancel");
    };

    let chat = app.update(|_, cx| {
        kernel::session::Session::open(Spec::new(&CLAUDE, &path, Kind::Chat), None, cx)
    });
    app.update(|_, cx| chat.update(cx, |s, cx| s.prompt("ask".into(), cx)));
    wait_until(&mut app, |cx| cx.update(|_, cx| chat.read(cx).busy()));
    refused(&mut app, "is working");
    app.update(|_, cx| chat.update(cx, |s, cx| s.cancel_and_end(cx)));
    wait_until(&mut app, |cx| cx.update(|_, cx| !chat.read(cx).busy()));

    app.update(|_, cx| kernel::proc::start(cx, &path, "serve", false).detach());
    let running = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            kernel::proc::get(cx, &path, "serve").is_some_and(|p| p.read(cx).running())
        })
    };
    wait_until(&mut app, running);
    app.update(|w, cx| panel::open_tool("mission", w, cx));
    let service = ("mission.service", 0usize);
    wait_until(&mut app, |app| {
        row_texts(app, service) == ["serve", "Running"]
    });
    refused(&mut app, "serve is running");
    app.update(|_, cx| kernel::proc::stop(cx, &path, "serve", false).detach());
    wait_until(&mut app, |cx| !running(cx));

    let shell = app.update(|_, cx| {
        Terminals::global(cx).update(cx, |t, cx| t.open_docked(PathBuf::from(&path), cx).unwrap())
    });
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| shell.read(cx).pty_id().is_some() && !shell.read(cx).running())
    });
    open_archive_menu(&mut app);
    wait_until(&mut app, |cx| {
        cx.workspace(|w, cx| w.view(cx).session_id() == sessions::MAIN)
    });
    assert!(app.find("sessions.provision").is_none());
    assert!(PathBuf::from(&path).is_dir());
    app.update(|window, cx| Terminals::global(cx).update(cx, |t, cx| t.close(&shell, window, cx)));
}

#[gpui_kit::test]
fn session_rails_restore_each_sessions_active_tab(cx: &mut TestAppContext) {
    let mut named = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let linked = checkout(sb, "api");
        named = sessions::adopt(
            &sb.state,
            &workspace(sb),
            "Review",
            &[linked.display().to_string()],
        )
        .unwrap()
        .id;
    });
    let show_file = |app: &mut TestApp, repo: &str, path: &str| {
        let doc = Doc::File(Location {
            repo: app.sb.path(repo).display().to_string(),
            path: path.into(),
            rev: None,
            line: None,
            doc: None,
        });
        app.workspace(|w, cx| w.show_tab(doc.clone(), true, cx));
        doc
    };
    let assert_active = |app: &mut TestApp, session: &str, doc: &Doc, tab| {
        wait_until(app, |app| {
            app.workspace(|w, cx| {
                w.view(cx).session_id() == session && w.view(cx).shown() == Some(doc)
            }) && app.find(tab).is_some_and(|e| e.selected() == Some(true))
        });
    };
    open_all(app);
    let main = show_file(app, "repos/api", "api-main.txt");
    assert_active(app, sessions::MAIN, &main, "doc.file.api-main.txt");

    let row = SharedString::from(format!("sessions.row.{named}"));
    app.click(row.clone());
    wait_until(app, |app| {
        app.workspace(|w, cx| {
            w.view(cx).session_id() == named && matches!(w.view(cx).shown(), Some(Doc::Chat { .. }))
        })
    });
    let topic = show_file(app, "api-topic", "api-topic.txt");
    assert_active(app, &named, &topic, "doc.file.api-topic.txt");

    open_all(app);
    assert_active(app, sessions::MAIN, &main, "doc.file.api-main.txt");
    app.click(row);
    assert_active(app, &named, &topic, "doc.file.api-topic.txt");

    open_all(app);
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "session.switch"));
    app.input("Review");
    let hit = ("palette.row", 0usize);
    wait_until(app, |app| label(app, hit).as_deref() == Some("Review"));
    app.press("enter");
    assert_active(app, &named, &topic, "doc.file.api-topic.txt");
}

#[gpui_kit::test]
fn revealing_a_background_document_restores_its_session_and_existing_tab(cx: &mut TestAppContext) {
    let mut named = String::new();
    let mut app = open_app_with(cx, |sb| {
        let linked = checkout(sb, "api");
        named = sessions::adopt(
            &sb.state,
            &workspace(sb),
            "Review",
            &[linked.display().to_string()],
        )
        .unwrap()
        .id;
    });
    let ws = workspace(&app.sb);
    app.click(SharedString::from(format!("sessions.row.{named}")));
    let doc = Doc::File(Location {
        repo: app.sb.path("api-topic").display().to_string(),
        path: "api-topic.txt".into(),
        rev: None,
        line: None,
        doc: None,
    });
    app.workspace(|w, cx| w.show_tab(doc.clone(), true, cx));
    wait_until(&mut app, |cx| cx.find("doc.file.api-topic.txt").is_some());
    open_all(&mut app);
    assert!(app.find("doc.file.api-topic.txt").is_none());
    app.workspace(|w, cx| {
        w.show_in_scope(ScopeId::local(ws), named.clone(), doc.clone(), false, cx);
    });
    wait_until(&mut app, |cx| {
        cx.find("doc.file.api-topic.txt")
            .is_some_and(|e| e.selected() == Some(true))
    });
    assert!(in_list(&mut app, &named));
    assert_eq!(
        app.workspace(|w, cx| w.view(cx).shown().cloned()),
        Some(doc)
    );
}

#[gpui_kit::test]
fn the_switcher_finds_a_session_by_mr_and_prefills_an_unmatched_name(cx: &mut TestAppContext) {
    let mut fake = None;
    let mut set = None;
    let app = &mut open_app_with(cx, |sb| {
        let repo = checkout(sb, "api");
        let sha = sb.git(&repo, &["rev-parse", "HEAD"]);
        let seed = serde_json::from_value(json!({
            "user": "tester",
            "projects": [{
                "forge": "gitlab", "path": "group/app", "defaultBranch": "main",
                "mrs": [{
                    "number": 123, "title": "Fix search", "description": "", "author": "tester",
                    "state": "open", "draft": false, "sourceBranch": "topic", "targetBranch": "main",
                    "baseSha": sha, "headSha": sha
                }]
            }]
        })).unwrap();
        let server = forge(sb, seed);
        let url = format!("{}/group/app.git", server.gitlab());
        sb.git(&repo, &["remote", "add", "origin", &url]);
        sb.git(&repo, &["update-ref", "refs/remotes/origin/topic", "HEAD"]);
        sb.git(
            &repo,
            &["branch", "--set-upstream-to=origin/topic", "topic"],
        );
        set = Some(
            sessions::adopt(
                &sb.state,
                &workspace(sb),
                "Search updates",
                &[repo.display().to_string()],
            )
            .unwrap(),
        );
        fake = Some(server);
    });
    let set = set.unwrap();
    let row = ("palette.row", 0usize);
    for query in ["!123", "#123"] {
        app.update(|w, cx| detached_app::actions::dispatch(w, cx, "session.switch"));
        app.input(query);
        wait_until(app, |app| {
            label(app, row).as_deref() == Some("Search updates")
        });
        app.press("enter");
        wait_until(app, |app| {
            app.workspace(|w, cx| w.view(cx).session_id() == set.id)
                && app.find("chat.welcome").is_some_and(|e| e.visible())
        });
    }
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "session.switch"));
    app.input("Unmatched draft");
    assert_eq!(
        label(app, row).as_deref(),
        Some("New mission “Unmatched draft”")
    );
    app.press("enter");
    wait_until(app, |app| {
        text_in(app, "today.field").is_some_and(|e| e.value() == Some("Unmatched draft"))
    });
}

#[gpui_kit::test]
fn a_recipe_is_looked_at_over_the_sheet_that_waits_for_it(cx: &mut TestAppContext) {
    let mut set = None;
    let app = &mut open_app_with(cx, |sb| {
        let tree = checkout(sb, "api");
        let web = repo(sb, "web");
        let recipe = web.join(".detached/recipes");
        std::fs::create_dir_all(&recipe).unwrap();
        std::fs::write(recipe.join(RECIPE), "install = \"true\"\n").unwrap();
        let trees = [tree.display().to_string()];
        set = Some(sessions::adopt(&sb.state, &workspace(sb), "Topic", &trees).unwrap());
    });
    enter_room(app, &set.unwrap().id);
    add_web(app);
    let trust = ("sessions.trust", 0usize);
    wait_until(app, |app| app.find(trust).is_some());
    app.click(trust);
    let accept = "sharing.recipes.worktree.toml.Shared.accept";
    wait_until(app, |app| app.find(accept).is_some());
    assert!(app.find("sessions.create.submit").is_none());
    app.click(accept);
    reveal_setting(app, "sharing.recipes.worktree.toml.Shared.confirm");
    app.click("sharing.recipes.worktree.toml.Shared.confirm");
    wait_until(app, |app| app.find(accept).is_none());
    app.press("escape");
    wait_until(app, |app| {
        ready(app, "sessions.create.submit") && app.find(trust).is_none()
    });
}

#[gpui_kit::test]
fn a_mission_on_a_host_takes_a_repository_is_renamed_and_archived_there(cx: &mut TestAppContext) {
    use std::sync::Arc;

    use kernel::remote::{LinkState, Remote};
    use kernel::workspace::Workspace;

    let host = cx.new_app();
    let sb = Sandbox::new();
    let linked = checkout(&sb, "api");
    repo(&sb, "web");
    let keeper = checkout(&sb, "peer");
    sb.state
        .add_folder(None, sb.path("repos").display().to_string())
        .unwrap();
    let home = workspace(&sb);
    let keeper = sessions::adopt(
        &sb.state,
        &home,
        "Host session",
        &[keeper.display().to_string()],
    )
    .unwrap();
    let id = sessions::adopt(
        &sb.state,
        &home,
        "Remote fix",
        &[linked.display().to_string()],
    )
    .unwrap()
    .id;
    sb.state
        .env
        .write()
        .unwrap()
        .vars
        .push(("CODEX_HOME".into(), sb.path("codex").display().to_string()));
    let folder = sessions::chat_root(&sb.state, &home, &keeper.id)
        .unwrap()
        .join("first");
    std::fs::create_dir_all(&folder).unwrap();
    let past = archive::rollout(&sb, 1, &folder, "Host scratch chat");
    detached_core::chat_index::created_in(&sb.state, &past, "codex", folder.to_str()).unwrap();
    detached_core::chat_index::archive(&sb.state, &past, true).unwrap();
    let Sandbox { dir: _host, state } = sb;
    let core = Arc::new(state);
    host.update(|cx| kernel::init(core.clone(), cx));

    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
    });
    let remote = host.read(|server| {
        app.update(|_, cx| Remote::loopback("host".into(), home.clone(), server, cx))
    });
    wait_until(app, |app| {
        app.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    host.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch_session(&keeper.id, cx)));
    let scope = app.update(|_, cx| remote.read(cx).scope().id().clone());
    app.workspace(|w, cx| w.switch_scope(&scope, cx));

    enter_room(app, &id);
    add_form(app);
    app.click("sessions.create.submit");
    wait_until(app, |app| {
        app.workspace(|w, cx| w.view(cx).session_repos().len() == 2)
    });
    let set = sessions::get(&core, &home, &id).unwrap();
    let tree = PathBuf::from(&set.members[1].path);
    assert!(tree.is_dir());

    session_menu(app, "rename");
    app.press("secondary-a");
    app.input("Remote fix renamed");
    app.press("enter");
    wait_until(app, |app| {
        app.workspace(|w, cx| w.view(cx).session_name() == "Remote fix renamed")
    });
    assert_eq!(
        sessions::get(&core, &home, &id).unwrap().name,
        "Remote fix renamed"
    );

    open_archive_menu(app);
    let name = "Remote fix renamed";
    wait_until(app, |app| {
        app.workspace(|w, cx| w.view(cx).session_id() == sessions::MAIN)
    });
    archive::history(app);
    wait_until(app, |app| archive::row(app, name).is_some());
    assert!(app.find("history.machine").is_some());
    assert!(sessions::get(&core, &home, &id).unwrap().archived.is_some());
    assert!(tree.is_dir());

    archive::act(app, "Host session", "history.read");
    wait_until(app, |cx| {
        label(cx, ("archive.message", 0usize)).as_deref() == Some("Host scratch chat")
    });
    app.click("history.back");
    let row = archive::row(app, name).unwrap();
    app.click(("history.mission", row));
    app.click("history.removeTrees");
    wait_until(app, |app| {
        app.find("trees.go").is_some_and(|e| e.disabled().is_none())
    });
    app.click("trees.go");
    wait_until(app, |app| app.find("trees.sheet").is_none());
    assert!(!tree.exists());
    // The host's session list lands after the cleanup's reply; a stale row resumes without the recreate step.
    wait_until(app, |app| {
        app.workspace(|w, cx| {
            w.view(cx)
                .sessions()
                .iter()
                .any(|s| s.id == id && s.members.iter().any(|m| !m.state.usable()))
        })
    });
    app.click("history.bringBack");
    wait_until(app, |app| app.find("sessions.resume.confirm").is_some());
    app.click("sessions.resume.confirm");
    wait_until(app, |app| {
        app.workspace(|w, cx| w.view(cx).session_id() == id)
    });
    assert!(tree.is_dir());
    assert!(
        sessions::list(&app.sb.state, &workspace(&app.sb))
            .unwrap()
            .sets
            .is_empty()
    );
    host.read(|cx| assert_eq!(Workspace::get(cx).session_id(), keeper.id));
}

fn session_palette_action(
    app: &mut VisualTestContext,
    text: &str,
) -> gpui_kit::base::test_support::ElementSnapshot {
    app.press("secondary-shift-p");
    let asked = text_in(app, "palette.query").unwrap();
    assert_eq!(asked.focused(), Some(true));
    app.input(text);
    let row = ("palette.row", 0usize);
    wait_until(app, |app| label(app, row).as_deref() == Some(text));
    app.find(row).unwrap()
}

#[gpui_kit::test]
fn archive_and_rename_are_unavailable_in_main_checkouts(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
    });
    open_all(app);
    for title in ["Archive the mission", "Rename the mission"] {
        let row = session_palette_action(app, title);
        assert_eq!(
            row.disabled(),
            Some(true),
            "{title} must show as unavailable for Main"
        );
        assert_eq!(row.description(), Some("Unavailable in this view"));
        app.press("enter");
        assert!(app.find("palette.query").is_some());
        assert!(app.find("sessions.provision").is_none() && app.find("sessions.sheet").is_none());
        app.press("escape");
        assert!(app.workspace(|w, cx| w.view(cx).session_id() == sessions::MAIN));
    }
}

#[gpui_kit::test]
fn archive_and_provision_stay_bounded_with_long_names(cx: &mut TestAppContext) {
    use gpui_kit::{px, size};

    let long_repo = "extremely-long-backend-microservices-repository-identifier-alpha";
    let long_session = "Extremely Long Archived Session Name That Should Truncate Cleanly Without Shifting Actions";
    let mut active_id = String::new();
    let app = &mut open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
        let codex_home = sb.path("codex");
        sb.state
            .env
            .write()
            .unwrap()
            .vars
            .push(("CODEX_HOME".into(), codex_home.display().to_string()));
        let ws = workspace(sb);
        let main = repo(sb, long_repo);
        archive::rollout(
            sb,
            1,
            &main,
            "Very long archived past chat title that must truncate cleanly alongside repo metadata",
        );
        sb.git(
            &main,
            &[
                "checkout",
                "-b",
                "feature/extremely-long-checkout-branch-name-for-truncation-verification",
            ],
        );
        std::fs::write(main.join("dirty.txt"), "changed\n").unwrap();
        let tree = sb.path("archived-long-tree");
        sb.git(
            &main,
            &[
                "worktree",
                "add",
                "-b",
                "feature/very-long-archived-session-branch-name",
                tree.to_str().unwrap(),
            ],
        );
        let archived =
            sessions::adopt(&sb.state, &ws, long_session, &[tree.display().to_string()]).unwrap();
        sessions::archive(&sb.state, &ws, &archived.id).unwrap();

        let other = repo(sb, "short-repo");
        let active_tree = sb.path("active-tree");
        sb.git(
            &other,
            &[
                "worktree",
                "add",
                "-b",
                "topic/active",
                active_tree.to_str().unwrap(),
            ],
        );
        active_id = sessions::adopt(
            &sb.state,
            &ws,
            "Active Session With Very Long Title For Modal Footer Button Cap",
            &[active_tree.display().to_string()],
        )
        .unwrap()
        .id;
    });
    app.simulate_resize(size(px(860.), px(640.)));

    app.update(|w, cx| actions::dispatch(w, cx, "session.archive"));
    wait_until(app, |cx| archive::row(cx, "Extremely Long").is_some());
    for (width, room) in [(860., 100.), (800., 60.)] {
        app.simulate_resize(size(px(width), px(640.)));
        settle(app);
        let page = app.find("history.page").unwrap().bounds();
        let n = archive::row(app, "Extremely Long").unwrap();
        let name = app.find(("history.mission", n)).unwrap().bounds();
        let more = app.find(("history.more", n)).unwrap().bounds();
        assert!(
            name.size.width >= px(room) && more.right() <= page.right() + px(1.),
            "the row stays in the page: name={name:?} more={more:?} page={page:?}"
        );
        let more = app.find("history.more").unwrap().bounds();
        assert!(more.right() <= page.right() + px(1.), "{more:?} {page:?}");
    }
    app.simulate_resize(size(px(860.), px(640.)));
    settle(app);

    enter_room(app, &active_id);
    app.simulate_resize(size(px(1200.), px(640.)));
    settle(app);
    session_menu(app, "add");
    wait_until(app, |cx| cx.find(("sessions.repository", 0usize)).is_some());
    app.simulate_resize(size(px(860.), px(640.)));
    settle(app);
    app.click(("sessions.repository", 0usize));
    wait_until(app, |cx| cx.find(("sessions.customize", 0usize)).is_some());

    let modal = app.find("sessions.provision").unwrap().bounds();
    let customize = app.find(("sessions.customize", 0usize)).unwrap().bounds();
    let submit = app.find("sessions.create.submit").unwrap().bounds();
    assert!(
        customize.right() <= modal.right() + px(1.) && submit.right() <= modal.right() + px(1.),
        "provision modal controls stay inside modal: customize={customize:?} submit={submit:?} modal={modal:?}"
    );
    assert!(
        submit.size.width <= px(260.) * 1.3 + px(1.),
        "provision submit button capped: submit={submit:?}"
    );
}

#[gpui_kit::test]
fn session_modals_and_archive_delete_sheet_pin_footers_at_the_smallest_size_with_large_text(
    cx: &mut TestAppContext,
) {
    let app = &mut open_app_with(cx, |sb| {
        let ws = workspace(sb);
        for i in 0..8 {
            let tree = checkout(sb, &format!("repo-{i}"));
            if i < 4 {
                let set = sessions::adopt(
                    &sb.state,
                    &ws,
                    &format!("Archived {i}"),
                    &[tree.display().to_string()],
                )
                .unwrap();
                sessions::archive(&sb.state, &ws, &set.id).unwrap();
            } else if i == 4 {
                sessions::adopt(
                    &sb.state,
                    &ws,
                    "Active session",
                    &[tree.display().to_string()],
                )
                .unwrap();
            }
        }
    });
    compact_large_text(app);
    app.simulate_resize(gpui_kit::size(gpui_kit::px(800.), gpui_kit::px(600.)));

    // 1. Adopt worktrees modal (sessions/sheet.rs) with multiple candidates pins footer.
    app.update(|w, cx| actions::dispatch(w, cx, "session.adopt"));
    wait_until(app, |cx| cx.find("sessions.submit").is_some());
    assert_reachable(app, "sessions.cancel");
    assert_reachable(app, "sessions.submit");
    app.click("sessions.cancel");
    wait_until(app, |cx| cx.find("sessions.sheet").is_none());

    // 2. Non-New provision modal (Add repository with multiple repos) pins Cancel / Add.
    let active_id = app.workspace(|w, cx| {
        w.view(cx)
            .sessions()
            .iter()
            .find(|s| s.name == "Active session")
            .unwrap()
            .id
            .clone()
    });
    enter_room(app, &active_id);
    session_menu(app, "add");
    wait_until(app, |cx| cx.find(("sessions.repository", 0usize)).is_some());
    assert_reachable(app, "sessions.provision.cancel");
    assert_reachable(app, "sessions.create.submit");
    app.click("sessions.provision.cancel");
    wait_until(app, |cx| cx.find("sessions.provision").is_none());

    // 3. Archive bulk delete overlay sheet pins Cancel / Delete above scrolling plans.
    app.update(|w, cx| actions::dispatch(w, cx, "session.archive"));
    wait_until(app, |cx| archive::row(cx, "Archived 0").is_some());
    app.click("history.more");
    app.click("history.deleteOld");
    app.click("history.deleteAll");
    wait_until(app, |cx| ready(cx, "sessions.delete.confirm"));
    assert_reachable(app, "sessions.delete.cancel");
    assert_reachable(app, "sessions.delete.confirm");
}
