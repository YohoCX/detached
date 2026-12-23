//! The panel's tools over a mission: its next step, changed files, tasks, checks and its end.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::archive;
use crate::common::mission::{Topic, topic};
use crate::common::*;
use detached_app::panel;
use detached_core::sessions::tasks::{self, State as Step};
use detached_core::sessions::{self, finish};
use detached_core::state::AppState;
use detached_core::testutil::claude::fake;
use detached_forge_fake::{Kind, Status};
use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    ElementId, Modifiers, SharedString, TestAppContext, VisualTestContext, point, px, size,
};
use kernel::doc::Doc;
use kernel::remote::{LinkState, Remote};

fn label(app: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    let id = id.into();
    app.find(id)?.label().map(String::from)
}

fn shown(app: &mut VisualTestContext, words: &str) -> bool {
    app.update(|w, cx| {
        w.render_frame(cx);
        texts(w).iter().any(|text| text.text().contains(words))
    })
}

fn open(app: &mut VisualTestContext, set: &str, tool: &'static str) {
    let id = set.to_owned();
    app.workspace(|w, cx| w.switch_session(&id, cx));
    app.simulate_resize(size(px(1600.), px(1000.)));
    app.update(|w, cx| panel::open_tool(tool, w, cx));
    settle(app);
}

#[track_caller]
fn stands(app: &mut VisualTestContext, words: &str) {
    wait_until_or(
        app,
        |app| label(app, "mission.next").as_deref() == Some(words),
        |app| {
            let said = app.activity(|a, _| a.message().as_ref().map(|m| m.text.clone()));
            let next = label(app, "mission.next");
            format!("{next:?}, said {said:?}")
        },
    );
}

#[track_caller]
fn choose(app: &mut VisualTestContext, button: impl Into<ElementId>, act: &'static str) {
    let button = button.into();
    // A menu opened before git is read lacks what depends on it.
    wait_until(app, |app| {
        app.click(button.clone());
        let there = app.find(act).is_some();
        if !there {
            app.press("escape");
        }
        there
    });
    app.click(act);
}

#[track_caller]
fn press(app: &mut VisualTestContext, button: &'static str) {
    wait_until(app, |app| ready(app, button));
    app.click(button);
}

/// A repository, the number of its merge request and its checks.
type Asked<'a> = (&'a str, u64, &'a [(&'a str, Status)]);

/// The mission over them, each merge request open.
fn asked(sb: &Sandbox, of: &[Asked]) -> Topic {
    let names: Vec<_> = of.iter().map(|(name, ..)| *name).collect();
    let mut topic = topic(sb, &names);
    for (at, (_, number, jobs)) in of.iter().enumerate() {
        topic.open_mr(sb, at, *number, jobs);
    }
    topic
}

fn merges(topic: &Topic) -> usize {
    let writes = topic.forge.writes();
    writes.iter().filter(|w| w.path.ends_with("/merge")).count()
}

fn core(app: &mut VisualTestContext) -> Arc<AppState> {
    app.update(|_, cx| kernel::core(cx).clone())
}

fn archived(core: &AppState, topic: &Topic) -> bool {
    let set = sessions::get(core, &topic.ws, &topic.set.id).unwrap();
    set.archived.is_some()
}

#[gpui_kit::test]
fn a_mission_goes_from_changed_files_to_merged_and_ends_without_a_word(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| of = Some(topic(sb, &["api"])));
    let topic = of.unwrap();
    let core = core(app);
    open(app, &topic.set.id, "mission");
    stands(app, "1 file changed");
    press(app, "mission.open");
    stands(app, "Ready to merge");
    let bare = app.sb.path("api.git");
    let head = app.sb.git(&topic.trees[0], &["rev-parse", "HEAD"]);
    assert_eq!(app.sb.git(&bare, &["rev-parse", "retry"]), head);

    press(app, "mission.merge");
    stands(app, "Merged");
    assert_eq!(merges(&topic), 1);
    app.click("mission.finish");
    wait_until_or(
        app,
        |_| archived(&core, &topic),
        |app| format!("asked: {:?}", label(app, "work.finish.sheet")),
    );
    assert!(app.find("work.finish.sheet").is_none());
    wait_until(app, |_| !topic.trees[0].exists());
}

#[gpui_kit::test]
fn two_repositories_open_and_merge_together_or_one_by_one(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| of = Some(topic(sb, &["api", "web"])));
    let topic = of.unwrap();
    open(app, &topic.set.id, "mission");
    stands(app, "2 files in api, web");
    press(app, "mission.open");
    press(app, "request.open");
    stands(app, "Ready to merge");
    press(app, "mission.merge");
    wait_until(app, |app| app.find("merge.go").is_some());
    app.click(("merge.repo", 1usize));
    app.click("merge.go");
    stands(app, "Merged in api, web waits");
    assert_eq!(merges(&topic), 1);
}

#[gpui_kit::test]
fn requests_that_could_not_open_keep_their_words(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| of = Some(topic(sb, &["api", "web"])));
    let topic = of.unwrap();
    let bare = ["api", "web"].map(|name| app.sb.path(&format!("{name}.git")));
    let away = |of: &Path| of.with_extension("away");
    bare.iter().for_each(|b| fs::rename(b, away(b)).unwrap());
    open(app, &topic.set.id, "mission");
    stands(app, "2 files in api, web");
    press(app, "mission.open");
    press(app, "request.text");
    app.input("Waits twice as long");
    press(app, "request.open");
    wait_until(app, |app| {
        shown(app, "Could not open a merge request for web")
    });

    bare.iter().for_each(|b| fs::rename(away(b), b).unwrap());
    press(app, "mission.open");
    wait_until(app, |app| {
        let text = find_in(app, "request.text", "input-state");
        text.is_some_and(|t| t.value() == Some("Waits twice as long"))
    });
    press(app, "request.open");
    stands(app, "Ready to merge");
}

#[gpui_kit::test]
fn a_failed_check_and_a_conflict_go_to_the_agent(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        claude(sb, &fake());
        let jobs = [("test", Status::Success), ("lint", Status::Failed)];
        of = Some(asked(sb, &[("api", 142, &jobs)]));
    });
    let topic = of.unwrap();
    open(app, &topic.set.id, "mission");
    stands(app, "lint failed");
    app.click("mission.fix");
    wait_until(app, |app| shown(app, "Find out why, repair it and push"));

    let conflicts = |on| {
        let forge = &topic.forge;
        forge.set_mr_meta(Kind::Gitlab, "group/api", 142, vec![], on, None);
    };
    conflicts(true);
    choose(app, (ElementId::from("mission.fix"), "more"), "refresh");
    stands(app, "Conflict in api");
    press(app, "mission.resolve");
    wait_until(app, |app| shown(app, "resolve the conflicts"));
}

#[gpui_kit::test]
fn running_checks_offer_the_merge_for_later(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        let jobs = [("test", Status::Success), ("e2e", Status::Running)];
        of = Some(asked(sb, &[("api", 142, &jobs)]));
    });
    let topic = of.unwrap();
    open(app, &topic.set.id, "mission");
    stands(app, "Checks are running, 1 of 2");
    choose(app, "mission.else", "later");
    wait_until(app, |_| merges(&topic) == 1);
    app.update(|w, cx| panel::open_tool("checks", w, cx));
    wait_until(app, |app| shown(app, "e2e"));
}

fn member(sb: &Sandbox, name: &str, commit: bool) -> (PathBuf, PathBuf) {
    let bare = sb.path(&format!("{name}.git"));
    let repo = sb.path(&format!("repos/{name}"));
    let tree = sb.path(&format!("{name}-worktree"));
    let seed = sb.path(&format!("{name}-seed"));
    let root = sb.dir.path();
    sb.git(root, &["init", "-q", "--bare", bare.to_str().unwrap()]);
    sb.git(
        root,
        &[
            "clone",
            "-q",
            bare.to_str().unwrap(),
            seed.to_str().unwrap(),
        ],
    );
    sb.commit(&seed, "readme", "base", "base");
    sb.git(&seed, &["push", "-q", "origin", "main"]);
    sb.git(
        root,
        &[
            "clone",
            "-q",
            bare.to_str().unwrap(),
            repo.to_str().unwrap(),
        ],
    );
    sb.git(
        &repo,
        &["worktree", "add", "-qb", "topic", tree.to_str().unwrap()],
    );
    if commit {
        sb.commit(&tree, "work", "topic", "work");
    }
    (repo, tree)
}

fn adopt(sb: &Sandbox, name: &str, tree: &Path) -> String {
    let ws = sb.state.get_settings().workspaces[0].id.clone();
    let tree = tree.display().to_string();
    sessions::adopt(&sb.state, &ws, name, &[tree]).unwrap().id
}

#[gpui_kit::test]
fn without_a_server_the_work_joins_main_here_and_is_sent(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        let (repo, tree) = member(sb, "api", true);
        of = Some((adopt(sb, "Topic", &tree), repo, tree));
    });
    let (set, repo, tree) = of.unwrap();
    open(app, &set, "mission");
    stands(app, "1 file changed");
    press(app, "mission.merge");
    stands(app, "In main, 1 commit not pushed");
    let head = app.sb.git(&tree, &["rev-parse", "HEAD"]);
    assert_eq!(app.sb.git(&repo, &["rev-parse", "main"]), head);
    press(app, "mission.push");
    stands(app, "Merged");
    let bare = app.sb.path("api.git");
    assert_eq!(app.sb.git(&bare, &["rev-parse", "main"]), head);
}

#[gpui_kit::test]
fn a_host_joins_one_mission_and_puts_the_next_on_top_of_it(cx: &mut TestAppContext) {
    let host = cx.new_app();
    let sb = Sandbox::new();
    let (repo, tree) = member(&sb, "api", true);
    sb.state
        .add_folder(None, repo.display().to_string())
        .unwrap();
    let second = sb.path("second");
    let at = second.display().to_string();
    sb.git(&repo, &["worktree", "add", "-qb", "second", &at]);
    sb.commit(&second, "extra", "second mission", "second");
    let (topic, next) = (adopt(&sb, "Topic", &tree), adopt(&sb, "Second", &second));
    let head = sb.git(&tree, &["rev-parse", "HEAD"]);
    let home = sb.state.get_settings().workspaces[0].id.clone();
    let Sandbox { dir: _host, state } = sb;
    host.update(|cx| kernel::init(Arc::new(state), cx));

    let app = &mut open_app(cx);
    let remote =
        host.read(|server| app.update(|_, cx| Remote::loopback("home".into(), home, server, cx)));
    wait_until(app, |app| {
        app.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let scope = app.update(|_, cx| remote.read(cx).scope().id().clone());
    app.workspace(|w, cx| w.switch_scope(&scope, cx));
    let known = |app: &mut VisualTestContext, id: &str| {
        app.workspace(|w, _| w.sessions().iter().any(|set| set.id == id))
    };
    wait_until(app, |app| known(app, &topic) && known(app, &next));
    open(app, &topic, "mission");
    stands(app, "1 file changed");
    press(app, "mission.merge");
    stands(app, "In main, 1 commit not pushed");
    assert_eq!(app.sb.git(&repo, &["rev-parse", "main"]), head);

    open(app, &next, "mission");
    stands(app, "1 file changed");
    press(app, "mission.merge");
    stands(app, "In main, 2 commits not pushed");
    assert_eq!(
        app.sb.git(&repo, &["rev-parse", "main"]),
        app.sb.git(&second, &["rev-parse", "HEAD"])
    );
    assert_eq!(app.sb.git(&repo, &["rev-parse", "main^"]), head);
}

#[gpui_kit::test]
fn a_message_for_the_staged_files_can_be_copied(cx: &mut TestAppContext) {
    let mut set = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let (_, tree) = member(sb, "api", false);
        set = adopt(sb, "Topic", &tree);
        let config = claude(sb, &fake());
        let script = r#"{"prompt_script":"say Describe staged edits"}"#;
        fs::write(config.join("fake.json"), script).unwrap();
        fs::write(tree.join("readme"), "staged").unwrap();
        sb.git(&tree, &["add", "readme"]);
    });
    open(app, &set, "mission");
    stands(app, "1 file changed");
    let more = (ElementId::from("mission.merge"), "more");
    choose(app, more, "message");
    let said = |app: &mut VisualTestContext| app.activity(|s, _| s.message().map(|m| m.text));
    let written = |app: &mut VisualTestContext| app.find("message.copy").is_some();
    wait_until_or(app, written, |app| format!("{:?}", said(app)));
    app.click("message.copy");
    assert_eq!(
        app.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("Describe staged edits")
    );
}

#[gpui_kit::test]
fn tasks_are_added_started_and_ticked_off_in_the_mission(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        let topic = topic(sb, &["api"]);
        topic.add_task(sb, "Write the parser", Step::Later);
        of = Some(topic);
    });
    let topic = of.unwrap();
    let core = core(app);
    let list = || tasks::list(&core, &topic.ws, &topic.set.id).unwrap();
    open(app, &topic.set.id, "mission");
    wait_until(app, |app| app.find(("mission.task", 1usize)).is_some());
    app.click("mission.tasks.add");
    app.input("Test it");
    app.press("enter");
    wait_until(app, |app| app.find(("mission.task", 2usize)).is_some());
    assert_eq!(list().tasks[1].title, "Test it");

    let menu = |app: &mut TestApp, id: usize, act: &'static str| {
        app.update(|w, cx| w.right_click(("mission.task", id), cx));
        wait_until(app, |app| app.find(act).is_some());
        app.click(act);
    };
    menu(app, 1, "done");
    wait_until(app, |_| list().tasks[0].done());
    menu(app, 2, "drop");
    wait_until(app, |_| list().tasks.len() == 1);
}

#[gpui_kit::test]
fn tasks_are_dragged_to_their_place_or_moved_from_the_menu(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        let topic = topic(sb, &["api"]);
        for title in ["Parse", "Test", "Docs"] {
            topic.add_task(sb, title, Step::Later);
        }
        of = Some(topic);
    });
    let topic = of.unwrap();
    let core = core(app);
    let order = || -> Vec<u32> {
        let list = tasks::list(&core, &topic.ws, &topic.set.id).unwrap();
        list.tasks.iter().map(|t| t.id).collect()
    };
    open(app, &topic.set.id, "mission");
    wait_until(app, |app| app.find(("mission.task", 3usize)).is_some());
    let drag = |app: &mut TestApp, id: usize, onto: usize| {
        let [from, to] =
            [id, onto].map(|id| app.find(("mission.task", id)).unwrap().bounds().center());
        app.update(|w, cx| w.drag(from, to, cx));
        settle(app);
    };
    drag(app, 1, 3);
    wait_until(app, |_| order() == [2, 3, 1]);
    let on_top = |app: &mut VisualTestContext, id: usize| {
        let tops = [1usize, 2, 3].map(|id| app.find(("mission.task", id)).unwrap().bounds().top());
        tops.iter().all(|top| *top >= tops[id - 1])
    };
    wait_until(app, |app| on_top(app, 2));
    drag(app, 1, 2);
    wait_until(app, |_| order() == [1, 2, 3]);
    wait_until(app, |app| on_top(app, 1));

    app.update(|w, cx| w.right_click(("mission.task", 1usize), cx));
    wait_until(app, |app| app.find("down").is_some());
    assert!(app.find("up").is_none(), "the first has nowhere up to go");
    app.click("down");
    wait_until(app, |_| order() == [2, 1, 3]);
}

#[gpui_kit::test]
fn a_finished_mission_brought_back_has_its_worktree_and_its_chat(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        claude(sb, &fake());
        of = Some(asked(sb, &[("api", 142, &[("lint", Status::Success)])]));
    });
    let topic = of.unwrap();
    let core = core(app);
    open(app, &topic.set.id, "mission");
    stands(app, "Checks passed");
    app.click(SharedString::from(format!("sessions.row.{}", topic.set.id)));
    press(app, "chat.input");
    app.input("say It waits longer");
    app.press("enter");
    wait_until(app, |app| {
        app.find(("chat.item", 1usize)).is_some() && app.find("chat.send").is_some()
    });
    press(app, "mission.merge");
    stands(app, "Merged");
    press(app, "mission.finish");
    wait_until(app, |_| archived(&core, &topic) && !topic.trees[0].exists());

    app.click("page.history");
    wait_until(app, |app| {
        archive::row(app, "Retry payments · Archived").is_some()
    });
    app.click(("history.more", 0usize));
    let trees = app.find("history.removeTrees").unwrap();
    assert_eq!(trees.disabled(), Some(true));
    app.click("history.bringBack");
    press(app, "sessions.resume.confirm");
    wait_until(app, |app| {
        label(app, ("chat.item", 0usize)).is_some_and(|said| said.contains("It waits longer"))
    });
    assert!(topic.trees[0].exists());
}

#[gpui_kit::test]
fn many_changed_files_are_a_few_rows_and_the_rest_in_changes(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| of = Some(topic(sb, &["api"])));
    let topic = of.unwrap();
    for i in 0..12 {
        fs::write(topic.trees[0].join(format!("new_{i:02}.rs")), "one\n").unwrap();
    }
    open(app, &topic.set.id, "mission");
    wait_until(app, |app| app.find(("mission.more", 0usize)).is_some());
    assert!(shown(app, "new_00.rs"));
    assert!(!shown(app, "new_11.rs"));
    app.click(("mission.more", 0usize));
    wait_until(app, |app| shown(app, "new_11.rs"));
    wait_until(app, |app| shown(app, "Against main"));
}

#[gpui_kit::test]
fn a_worktree_that_is_gone_is_made_again_from_the_mission(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        let topic = topic(sb, &["api", "web"]);
        fs::remove_dir_all(&topic.trees[1]).unwrap();
        of = Some(topic);
    });
    let topic = of.unwrap();
    open(app, &topic.set.id, "mission");
    press(app, "mission.recover");
    wait_until(app, |app| shown(app, "1 of 2 repositories have worktrees."));
    assert!(app.find(("sessions.retry", 0usize)).is_none());
    app.click(("sessions.retry", 1usize));
    wait_until(app, |app| app.find("sessions.provision").is_none());
    assert!(topic.trees[1].join("src/retry.rs").exists());
}

#[gpui_kit::test]
fn changes_keep_what_was_seen_and_send_notes_to_the_agent(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        claude(sb, &fake());
        let topic = topic(sb, &["api", "web"]);
        fs::write(topic.trees[1].join("notes.md"), "Two services retry.\n").unwrap();
        of = Some(topic);
    });
    let topic = of.unwrap();
    open(app, &topic.set.id, "changes");
    let file = |at: &str| SharedString::from(format!("changes.file.{at}"));
    wait_until(app, |app| {
        ["0.0", "1.0", "1.1"]
            .iter()
            .all(|at| app.find(file(at)).is_some())
    });
    app.click(file("0.0"));
    wait_until(app, |app| {
        label(app, "changes.diff").is_some_and(|diff| diff.contains("1 added, 1 removed"))
    });
    let diff = app.find("changes.diff").unwrap().bounds();
    let plus =
        |app: &mut VisualTestContext| (1usize..9).find(|&line| app.find(("note", line)).is_some());
    let line = (0..20).find_map(|n| {
        let at = point(diff.left() + px(80.), diff.top() + px(12. * n as f32));
        app.simulate_mouse_move(at, None, Modifiers::none());
        plus(app)
    });
    app.click(("note", line.expect("a line takes a note")));
    app.input("Cap it at a minute");
    app.click("changes.note.keep");
    wait_until(app, |app| shown(app, "Send 1 note"));

    app.update(|w, cx| w.hover(file("0.0"), cx));
    app.update(|w, cx| w.within(file("0.0")).click("seen", cx));
    app.click("changes.edit");
    wait_until(app, |app| {
        app.workspace(|w, _| matches!(w.shown(), Some(Doc::File(at)) if at.path == "src/retry.rs"))
    });
    app.update(|w, cx| panel::open_tool("changes", w, cx));
    app.click("changes.send");
    wait_until(app, |app| shown(app, "Cap it at a minute"));
}

#[gpui_kit::test]
fn finishing_says_what_is_left_and_keeps_it(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        let topic = asked(
            sb,
            &[("api", 142, &[("test", Status::Success)]), ("web", 88, &[])],
        );
        fs::write(topic.trees[0].join("notes.md"), "Two services retry.\n").unwrap();
        sb.commit(&topic.trees[1], "more", "more", "More");
        of = Some(topic);
    });
    let topic = of.unwrap();
    open(app, &topic.set.id, "mission");
    stands(app, "Ready to merge");
    let core = core(app);
    let finish = |app: &mut VisualTestContext| {
        app.update(|w, cx| detached_app::actions::dispatch(w, cx, "work.finish"));
    };
    finish(app);
    let left = |app: &mut VisualTestContext| -> Vec<String> {
        (0..9usize)
            .map_while(|i| label(app, ("work.finish.left", i)))
            .collect()
    };
    wait_until_or(
        app,
        |app| left(app).len() == 4,
        |app| format!("{:?}", left(app)),
    );
    let left = left(app).join("\n");
    for words in [
        "1 file not committed",
        "!142 is not merged",
        "1 commit not pushed",
        "!88 is not merged",
    ] {
        assert!(left.contains(words), "{left}");
    }
    app.click("work.finish.back");
    wait_until(app, |app| app.find("work.finish.sheet").is_none());
    assert!(!archived(&core, &topic));

    finish(app);
    wait_until(app, |app| ready(app, "work.finish.start"));
    app.click("work.finish.start");
    wait_until(app, |app| {
        archived(&core, &topic) && app.find("work.finish.sheet").is_none()
    });
    let [record]: [_; 1] = finish::list(&core, &topic.ws).unwrap().try_into().unwrap();
    assert!(record.completed.is_some());
    settle(app);
    assert!(topic.trees[0].join("notes.md").exists());
}

#[gpui_kit::test]
fn the_main_checkouts_say_what_comes_next_in_each_repository(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let fork = |name: &str| {
            let at = repo(sb, name);
            sb.git(&at, &["branch", "-M", "main"]);
            let bare = sb.path(&format!("{name}.git"));
            let ends = [at.to_str().unwrap(), bare.to_str().unwrap()];
            sb.git(&sb.root(), &["clone", "-q", "--bare", ends[0], ends[1]]);
            sb.git(&at, &["remote", "add", "origin", ends[1]]);
            sb.git(&at, &["push", "-qu", "origin", "main"]);
            at
        };
        let api = fork("api");
        fs::write(api.join("new.txt"), "one\n").unwrap();
        fs::write(fork("docs").join("page.txt"), "one\n").unwrap();
        let web = fork("web");
        sb.git(&web, &["commit", "-q", "--allow-empty", "-m", "later"]);
        sb.git(&web, &["push", "-q", "origin", "main"]);
        sb.git(&web, &["reset", "-q", "--hard", "HEAD~1"]);
    });
    open(app, sessions::MAIN, "mission");
    let next = |at: usize| ("mission.checkout.next", at);
    wait_until(app, |app| label(app, next(2)).as_deref() == Some("Pull"));
    assert_eq!(label(app, next(0)).as_deref(), Some("Commit"));
    assert!(shown(app, "main, 1 file not committed"));
    app.click(next(2));
    wait_until(app, |app| app.find(next(2)).is_none());
    let web = app.sb.path("repos/web");
    let log = app.sb.git(&web, &["log", "-1", "--format=%s"]);
    assert_eq!(log, "later");

    app.click(("mission.checkout", 1usize));
    let file = |at: usize| SharedString::from(format!("changes.file.{at}.0"));
    wait_until(app, |app| app.find(file(1)).is_some());
    assert!(app.find(file(0)).is_none(), "one repository's changes");
    app.click("changes.all");
    wait_until(app, |app| app.find(file(0)).is_some());
}
