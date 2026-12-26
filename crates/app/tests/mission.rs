//! The panel's tools over a mission: its next step, changed files, tasks, checks and its end.

#[path = "mission/agents.rs"]
mod agents;
#[path = "mission/menu.rs"]
mod menu;
#[path = "mission/notes.rs"]
mod notes;

use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use crate::archive;
use crate::common::mission::{Topic, topic};
use crate::common::*;
use detached_app::shell::Shell;
use detached_app::{chat, dock, panel};
use detached_core::adapters::CLAUDE;
use detached_core::chat_index::{self, Home};
use detached_core::chat_settings::Preset;
use detached_core::council::marks;
use detached_core::council::run::Over;
use detached_core::inbox::{Message, Saved, Store, WorkerOutcome, WorkerReport};
use detached_core::processes::{self, Agents, Definition, gate};
use detached_core::sessions::tasks::{self, State as Step};
use detached_core::sessions::{self, Stage, finish};
use detached_core::settings::WorkLimit;
use detached_core::settings::repo_defaults::{
    DefaultEdit, ExceptionEdit, TrustSetting, edit_default, edit_exception,
};
use detached_core::state::AppState;
use detached_core::store::{Kind as StoreKind, RepoStore, Scope};
use detached_core::testutil::claude::fake;
use detached_forge_fake::{Kind, Status};
use gpui_kit::base::Root;
use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    ElementId, Modifiers, SharedString, TestAppContext, VisualTestContext, point, px, size,
};
use kernel::council::live;
use kernel::doc::Doc;
use kernel::remote::{LinkState, Remote};
use kernel::session::Item;
use kernel::{inbox, ui_state, workset, workspace::Workspace};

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

/// The branches that the requests opened here go into.
fn asked_into(topic: &Topic) -> Vec<String> {
    let writes = topic.forge.writes().into_iter();
    (writes.filter(|w| w.path.ends_with("/merge_requests")))
        .map(|w| w.body["target_branch"].as_str().unwrap().to_owned())
        .collect()
}

/// The panel offers no merge, not even in the menu of its step.
#[track_caller]
fn never_merges(app: &mut VisualTestContext) {
    app.click("mission.else");
    wait_until(app, |app| app.find("refresh").is_some());
    let offers = app.update(|w, cx| {
        w.render_frame(cx);
        let texts = texts(w);
        let offers = texts.iter().filter(|t| t.text().starts_with("Merge"));
        offers.map(|t| t.text().to_string()).collect::<Vec<_>>()
    });
    assert_eq!(offers, Vec::<String>::new());
    app.press("escape");
}

/// Merges the request whose page is open, and goes back to the mission's tools.
#[track_caller]
fn merge_here(app: &mut VisualTestContext) {
    press(app, "merge.open");
    press(app, "merge.submit");
    wait_until(app, |app| app.find("merge.sheet").is_none());
    app.update(|w, cx| panel::open_tool("mission", w, cx));
    settle(app);
}

/// Merges the branch `name` of `repo` from its menu on the page of the repository.
#[track_caller]
fn merge_branch(app: &mut VisualTestContext, repo: &Path, name: &str) {
    let repo = repo.display().to_string();
    app.update(|w, cx| detached_app::repos::open_tab(&repo, "branches", w, cx));
    let row = SharedString::from(format!("branches.local:{name}"));
    wait_until(app, |app| {
        let there = app.find(row.clone()).is_some();
        if there {
            app.update(|w, cx| w.right_click(row.clone(), cx));
            settle(app);
        }
        let can = there && app.find("branches.act.merge").is_some();
        if there && !can {
            app.press("escape");
        }
        can
    });
    assert_eq!(
        label(app, "branches.act.merge").as_deref(),
        Some("Merge into main")
    );
    app.click("branches.act.merge");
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

    never_merges(app);
    app.click("mission.mr");
    merge_here(app);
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
fn two_repositories_open_together_and_merge_one_by_one(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| of = Some(topic(sb, &["api", "web"])));
    let topic = of.unwrap();
    open(app, &topic.set.id, "mission");
    stands(app, "2 files in api, web");
    press(app, "mission.open");
    press(app, "mr.submit");
    stands(app, "Ready to merge");
    assert!(app.find("mission.mr").is_none(), "there are two");
    choose(app, "mission.else", "mr-0");
    merge_here(app);
    stands(app, "Merged in api, web waits");
    assert_eq!(merges(&topic), 1);
}

#[gpui_kit::test]
fn the_form_of_one_repository_sends_its_commits_into_a_chosen_branch(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        let topic = topic(sb, &["api", "web"]);
        let next = ["update-ref", "refs/remotes/origin/next", "HEAD"];
        sb.git(&topic.repos[1], &next);
        of = Some(topic);
    });
    let topic = of.unwrap();
    open(app, &topic.set.id, "mission");
    stands(app, "2 files in api, web");
    let web = topic.trees[1].display().to_string();
    app.update(|w, cx| detached_app::forge::create_mr_for(web, w, cx));
    // The others of the mission are there and wait for a tick.
    wait_until(app, |app| ready(app, "mr.submit"));
    let ticked = [0usize, 1].map(|at| {
        let repo = app.find(("mr.repo", at)).unwrap();
        (repo.label().unwrap().to_owned(), repo.checked())
    });
    assert_eq!(
        ticked,
        [("web".into(), Some(true)), ("api".into(), Some(false))]
    );
    app.click(("mr.target", 0usize));
    pick_branch(app, "next");
    press(app, "mr.submit");
    wait_until(app, |app| app.find("mr.form").is_none());
    assert_eq!(asked_into(&topic), ["next"]);
    let head = app.sb.git(&topic.trees[1], &["rev-parse", "HEAD"]);
    assert_eq!(
        app.sb.git(&app.sb.path("web.git"), &["rev-parse", "retry"]),
        head
    );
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
    press(app, "mr.description");
    app.input("Waits twice as long");
    press(app, "mr.submit");
    wait_until(app, |app| {
        shown(app, "Could not open a merge request for web")
    });
    app.update(|_, cx| ui_state::flush(cx));
    let stored = fs::read_to_string(app.sb.state.config_dir.join("ui.json")).unwrap();
    assert!(stored.contains("Waits twice as long"), "kept for a restart");

    wait_until(app, |app| app.find(("mr.error", 1usize)).is_some());
    bare.iter().for_each(|b| fs::rename(away(b), b).unwrap());
    app.press("escape");
    wait_until(app, |app| app.find("mr.form").is_none());
    press(app, "mission.open");
    wait_until(app, |app| {
        let text = find_in(app, "mr.description", "input-state");
        text.is_some_and(|t| t.value() == Some("Waits twice as long"))
    });
    press(app, "mr.submit");
    stands(app, "Ready to merge");

    choose(app, "mission.else", "mr-0");
    merge_here(app);
    stands(app, "Merged in api, web waits");
    choose(app, "mission.else", "mr-0");
    merge_here(app);
    stands(app, "Merged");
    let tree = &topic.trees[0];
    fs::write(tree.join("more.txt"), "more\n").unwrap();
    app.sb.git(tree, &["add", "more.txt"]);
    app.sb.git(tree, &["commit", "-qm", "More"]);
    let read = tree.to_str().unwrap();
    app.update(|_, cx| kernel::invalidate::status(cx, read).detach());
    // Opens at once: the words are used up.
    wait_until(app, |app| {
        press(app, "mission.open");
        let asks = app.find("mr.submit").is_some();
        if asks {
            app.press("escape");
        }
        !asks
    });
    stands(app, "Merged in web, api waits");
}

#[gpui_kit::test]
fn a_request_closed_before_it_opens_keeps_its_words(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| of = Some(topic(sb, &["api", "web"])));
    let topic = of.unwrap();
    open(app, &topic.set.id, "mission");
    stands(app, "2 files in api, web");
    let written = |app: &mut VisualTestContext| {
        find_in(app, "mr.description", "input-state").and_then(|t| t.value().map(String::from))
    };
    press(app, "mission.open");
    press(app, "mr.description");
    app.input("Waits twice as long");
    app.update(|_, cx| ui_state::flush(cx));
    let stored = fs::read_to_string(app.sb.state.config_dir.join("ui.json")).unwrap();
    assert!(stored.contains("Waits twice as long"), "kept for a restart");
    app.press("escape");
    wait_until(app, |app| app.find("mr.submit").is_none());
    press(app, "mission.open");
    wait_until(app, |app| {
        written(app).as_deref() == Some("Waits twice as long")
    });

    app.workspace(|w, cx| w.switch_session(sessions::MAIN, cx));
    settle(app);
    open(app, &topic.set.id, "mission");
    press(app, "mission.open");
    wait_until(app, |app| {
        written(app).as_deref() == Some("Waits twice as long")
    });
}

#[gpui_kit::test]
fn a_check_that_cannot_run_says_why(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        let topic = topic(sb, &["api"]);
        let store = RepoStore::open(&sb.state, &topic.trees[0]).unwrap();
        let file = store.path(&sb.state, StoreKind::Processes, Scope::Local, "check.toml");
        let file = file.unwrap();
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "command = [1]\n").unwrap();
        for item in store.list(&sb.state, StoreKind::Processes).unwrap() {
            store.accept(&sb.state, &item).unwrap();
        }
        of = Some(topic);
    });
    let topic = of.unwrap();
    let why = |app: &mut VisualTestContext, id: &'static str| {
        let said = app.find(id)?.description().map(String::from);
        said.filter(|said| said.starts_with("check.toml, line 1: "))
    };
    open(app, &topic.set.id, "mission");
    wait_until(app, |app| why(app, "mission.check.own.0").is_some());
    app.update(|w, cx| panel::open_tool("checks", w, cx));
    wait_until(app, |app| why(app, "checks.own.0").is_some());
    app.click("checks.own.0");
    wait_until(app, |app| app.find("bottom.Processes").is_some());
}

#[gpui_kit::test]
fn a_checkout_on_no_branch_waits_only_for_work_that_is_nowhere_else(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        let topic = topic(sb, &["api", "web"]);
        for tree in &topic.trees {
            sb.git(tree, &["checkout", "-q", "--detach"]);
            sb.commit(tree, "mine", "one", "mine");
        }
        of = Some(topic);
    });
    let topic = of.unwrap();
    open(app, &topic.set.id, "mission");
    let banner = ("mission.stopped", 0usize);
    let words = "api, web: the work is on no branch";
    wait_until(app, |app| shown(app, words));
    assert!(app.find(banner).is_some() && app.find(("mission.stopped", 1usize)).is_none());

    for (tree, name) in topic.trees.iter().zip(["api", "web"]) {
        let repo = app.sb.path(&format!("repos/{name}"));
        app.sb.git(tree, &["push", "-q", "origin", "HEAD:main"]);
        let head = app.sb.git(tree, &["rev-parse", "HEAD"]);
        let server = "refs/remotes/origin/main";
        app.sb.git(&repo, &["update-ref", server, &head]);
        let path = tree.display().to_string();
        let read = app.update(|_, cx| kernel::invalidate::status(cx, &path));
        app.foreground_executor().block_test(read);
    }
    wait_until(app, |app| app.find(banner).is_none());
    stands(app, "Merged");
    assert_eq!(label(app, "mission.finish").as_deref(), Some("Finish"));
}

#[gpui_kit::test]
fn a_new_check_leads_to_sharing_and_back(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        let topic = topic(sb, &["api"]);
        let file = topic.trees[0].join(".detached/processes/check.toml");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "command = \"true\"\n").unwrap();
        of = Some(topic);
    });
    open(app, &of.unwrap().set.id, "mission");
    wait_until(app, |app| app.find("mission.check.own.0").is_some());
    app.click("mission.check.own.0");
    wait_until(app, |app| app.find("sharing.check").is_some());
    app.click("page.over.close");
    wait_until(app, |app| app.find("sharing.check").is_none());
    assert!(app.find("mission.check.own.0").is_some());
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
fn while_an_agent_works_only_what_needs_a_person_is_told(cx: &mut TestAppContext) {
    let (mut of, mut config) = (None, PathBuf::new());
    let app = &mut open_app_with(cx, |sb| {
        config = claude(sb, &fake());
        of = Some(asked(sb, &[("api", 142, &[("lint", Status::Failed)])]));
    });
    let mut topic = of.unwrap();
    open(app, &topic.set.id, "mission");
    app.click(SharedString::from(format!("sessions.row.{}", topic.set.id)));
    press(app, "chat.input");
    app.input("wait release");
    app.press("enter");
    wait_until(app, |app| app.find("chat.stop").is_some());
    stands(app, "lint failed");

    topic.open_mr(&app.sb, 0, 142, &[("lint", Status::Success)]);
    choose(app, (ElementId::from("mission.fix"), "more"), "refresh");
    wait_until(app, |app| app.find("mission.next").is_none());
    assert!(app.find("chat.stop").is_some(), "it still works");
    fs::write(config.join("release"), "").unwrap();
    stands(app, "Checks passed, ready to merge");
}

#[gpui_kit::test]
fn councils_have_a_section_of_their_own_with_a_plus(cx: &mut TestAppContext) {
    let (mut app, topic) = crate::today::working_fixture(cx);
    let app = &mut app;
    open(app, &topic.set.id, "mission");
    let first = || ElementId::from(("mission.council", 0usize));
    let says = |app: &mut VisualTestContext, words: &[&str]| {
        wait_until_or(
            app,
            |app| label(app, first()).is_some_and(|l| words.iter().all(|w| l.contains(w))),
            |app| format!("{:?} without {words:?}", label(app, first())),
        );
    };
    says(app, &["Review retry", "1 major"]);
    app.click("mission.councils.add");
    wait_until(app, |app| ready(app, "council.form.start"));
    let names = ["council.form.branch", "council.form.base"].map(|id| label(app, id).unwrap());
    assert_eq!(names, ["retry", "main"]);
    app.click("council.form.start");
    wait_until(app, |app| app.find("council.live").is_some());
    app.update(|w, cx| panel::open_tool("mission", w, cx));
    says(app, &["Review retry", "0 of 2 done"]);
    assert!(app.find(("mission.council", 1usize)).is_none());
    assert!(app.find("mission.team").is_none());
    let release = app.sb.path("claude/cgo");
    fs::write(&release, "").unwrap();
    says(app, &["Review retry", "nothing found"]);

    fs::remove_file(&release).unwrap();
    let start = |app: &mut VisualTestContext, over: Over, provider: &str| {
        app.update(|_, cx| {
            let mut s = live::all(cx)[0].read(cx).start.clone();
            (s.over, s.who.all.provider) = (over, Some(provider.into()));
            live::start(s, cx);
        });
    };
    let list = |app: &mut VisualTestContext, all: [&[&str]; 2]| {
        let row = |n: usize| ElementId::from(("mission.council", n));
        let mut said = |n| label(app, row(n)).unwrap_or_default();
        let said = [said(0), said(1), said(2)];
        let mut fits = all.iter().zip(&said);
        fits.all(|(words, l)| words.iter().all(|w| l.contains(w))) && said[2].is_empty()
    };
    start(app, Over::Question("Why retry?".into()), "claude");
    start(app, Over::Branch, "codex");
    wait_until(app, |app| {
        list(
            app,
            [&["Why retry?", "0 of 2 done"], &["Review retry", "failed"]],
        )
    });
    start(app, Over::Branch, "claude");
    start(app, Over::Branch, "claude");
    let third = ElementId::from(("mission.council", 2usize));
    wait_until(app, |app| {
        label(app, third.clone()).is_some_and(|l| l.contains("0 of 2 done"))
    });
    fs::write(&release, "").unwrap();
    wait_until(app, |app| {
        let end = "nothing found";
        list(app, [&["Review retry", end], &["Why retry?", end]])
    });
}

#[gpui_kit::test]
fn a_request_that_cannot_be_merged_says_why_in_the_words_of_its_page(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        let mut topic = asked(sb, &[("api", 142, &[("lint", Status::Success)])]);
        topic.seed.projects[0].mrs[0].draft = true;
        topic.forge.reset(topic.seed.clone());
        of = Some(topic);
    });
    let topic = of.unwrap();
    open(app, &topic.set.id, "mission");
    stands(app, "It is a draft");
    never_merges(app);
    app.click("mission.mr");
    wait_until(app, |app| {
        label(app, "merge.status").as_deref() == Some("Cannot merge: it is a draft")
    });
    assert!(!ready(app, "merge.open"));
}

#[gpui_kit::test]
fn running_checks_are_said_and_nothing_is_offered(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        let jobs = [("test", Status::Success), ("e2e", Status::Running)];
        of = Some(asked(sb, &[("api", 142, &jobs)]));
    });
    let topic = of.unwrap();
    open(app, &topic.set.id, "mission");
    stands(app, "Checks are running, 1 of 2");
    never_merges(app);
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
    wait_until(app, |app| shown(app, "Ready to merge into main"));
    let write = |app: &mut TestApp, text: &str| {
        std::fs::write(repo.join("readme"), text).unwrap();
        app.update(|_, cx| kernel::invalidate::status(cx, repo.to_str().unwrap()).detach());
    };
    write(app, "mine\n");
    wait_until(app, |app| shown(app, "Waits for main"));
    assert!(shown(app, "main has changes that are not committed"));
    write(app, "base");
    wait_until(app, |app| shown(app, "Ready to merge into main"));
    never_merges(app);
    merge_branch(app, &repo, "topic");
    wait_until(app, |app| {
        app.activity(|a, _| {
            let mut said = a.notices.iter();
            said.any(|n| n.title == "Merged topic into main")
        })
    });
    open(app, &set, "mission");
    stands(app, "In main, 1 commit not pushed");
    let head = app.sb.git(&tree, &["rev-parse", "HEAD"]);
    assert_eq!(app.sb.git(&repo, &["rev-parse", "main"]), head);
    press(app, "mission.push");
    stands(app, "Merged");
    let bare = app.sb.path("api.git");
    assert_eq!(app.sb.git(&bare, &["rev-parse", "main"]), head);
}

#[gpui_kit::test]
fn the_branch_at_the_foot_of_a_mission_offers_its_merge(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        member(sb, "api", false);
        claude(sb, &fake());
    });
    act(app, "mission.new");
    wait_until(app, |app| app.find("today.agent").is_some());
    app.input("say Ready to work");
    app.press("enter");
    wait_until(app, |app| shown(app, "Ready to work"));
    let core = core(app);
    let ws = core.get_settings().workspaces[0].id.clone();
    let made = || sessions::list(&core, &ws).unwrap().sets.remove(0);
    wait_until(app, |_| {
        made().members.iter().any(|m| m.stage == Stage::Ready)
    });
    let set = made();
    let tree = PathBuf::from(&set.members[0].path);
    app.update(|w, cx| panel::open_tool("mission", w, cx));
    settle(app);
    let look = |app: &mut VisualTestContext, at: &str| {
        app.update(|_, cx| kernel::invalidate::status(cx, at).detach());
    };
    app.sb.commit(&tree, "work", "topic", "work");
    look(app, &set.members[0].path);
    stands(app, "1 file changed");

    app.click("branches");
    wait_until(app, |app| {
        app.find(("branches.picker.row", 0usize)).is_some()
    });
    app.click(("branches.picker.row", 0usize));
    let merge = |app: &mut VisualTestContext| {
        let rows = (0..6usize).map(|n| ElementId::from(("branches.picker.row", n)));
        rows.into_iter()
            .find(|id| label(app, id.clone()).as_deref() == Some("Merge into main"))
    };
    let ready = |app: &mut VisualTestContext| merge(app).is_some_and(|row| ready(app, row));
    wait_until(app, |app| ready(app));

    let repo = set.members[0].repo.clone();
    let left = Path::new(&repo).join("left.txt");
    fs::write(&left, "mine").unwrap();
    look(app, &repo);
    wait_until(app, |app| merge(app).is_some() && !ready(app));
    let next = label(app, "mission.next").unwrap();
    assert!(next.contains("main has changes"), "{next}");
    fs::remove_file(&left).unwrap();
    look(app, &repo);
    wait_until(app, |app| ready(app));
    let row = merge(app).unwrap();
    app.click(row);
    stands(app, "In main, 1 commit not pushed");
    let main = app.sb.git(&tree, &["rev-parse", "main"]);
    assert_eq!(main, app.sb.git(&tree, &["rev-parse", "HEAD"]));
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
        app.workspace(|w, cx| w.view(cx).sessions().iter().any(|set| set.id == id))
    };
    wait_until(app, |app| known(app, &topic) && known(app, &next));
    open(app, &topic, "mission");
    stands(app, "1 file changed");
    merge_branch(app, &repo, "topic");
    open(app, &topic, "mission");
    stands(app, "In main, 1 commit not pushed");
    assert_eq!(app.sb.git(&repo, &["rev-parse", "main"]), head);

    open(app, &next, "mission");
    stands(app, "1 file changed");
    merge_branch(app, &repo, "second");
    open(app, &next, "mission");
    stands(app, "In main, 2 commits not pushed");
    assert_eq!(
        app.sb.git(&repo, &["rev-parse", "main"]),
        app.sb.git(&second, &["rev-parse", "HEAD"])
    );
    assert_eq!(app.sb.git(&repo, &["rev-parse", "main^"]), head);
}

#[gpui_kit::test]
fn the_form_opens_the_request_of_a_mission_on_a_host_and_shows_it(cx: &mut TestAppContext) {
    let host = cx.new_app();
    let sb = Sandbox::new();
    let folder = sb.path("repos");
    fs::create_dir_all(&folder).unwrap();
    let folder = folder.display().to_string();
    sb.state.add_folder(None, folder).unwrap();
    let topic = topic(&sb, &["api"]);
    let next = ["update-ref", "refs/remotes/origin/next", "HEAD"];
    sb.git(&topic.repos[0], &next);
    let home = topic.ws.clone();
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
    let id = topic.set.id.clone();
    wait_until(app, |app| {
        app.workspace(|w, cx| w.view(cx).sessions().iter().any(|set| set.id == id))
    });
    open(app, &id, "mission");
    stands(app, "1 file changed");
    let api = topic.trees[0].display().to_string();
    app.update(|w, cx| detached_app::forge::create_mr_for(api, w, cx));
    wait_until(app, |app| ready(app, "mr.submit"));
    app.click(("mr.target", 0usize));
    pick_branch(app, "next");
    press(app, "mr.submit");
    wait_until(app, |app| app.find("mr.form").is_none());
    assert_eq!(asked_into(&topic), ["next"]);
    wait_until(app, |app| app.find("mr.header").is_some());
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
    choose(app, "mission.else", "message");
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
fn a_mission_without_tasks_takes_its_first(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| of = Some(topic(sb, &["api"])));
    let topic = of.unwrap();
    open(app, &topic.set.id, "mission");
    stands(app, "1 file changed");
    app.click("mission.tasks.add");
    app.input("Test it");
    app.press("enter");
    wait_until(app, |app| app.find(("mission.task", 1usize)).is_some());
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
fn the_first_chat_of_a_mission_comes_under_the_list_over_it(cx: &mut TestAppContext) {
    let mut of = None;
    // Without an agent a mission starts no chat by itself.
    let app = &mut open_app_with(cx, |sb| of = Some(topic(sb, &["api"])));
    let topic = of.unwrap();
    open(app, &topic.set.id, "mission");
    assert!(app.find("chat.composer").is_none());
    let repo = topic.set.members[0].path.clone();
    let show = |app: &mut VisualTestContext, n| {
        let repo = repo.clone();
        app.workspace(|w, cx| w.show(Doc::Chat { repo, n }, cx));
        settle(app);
    };
    act(app, "panel.docs");
    wait_until(app, |app| app.find("page.over").is_some());
    show(app, 0);
    assert!(app.find("page.over").is_some());
    app.press("escape");
    wait_until(app, |app| app.find("page.over").is_none());
    assert!(app.find("chat.composer").is_some());

    act(app, "panel.docs");
    wait_until(app, |app| app.find("page.over").is_some());
    show(app, 1);
    assert!(
        app.find("page.over").is_none(),
        "a chat asked for is in sight"
    );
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
    stands(app, "Checks passed, ready to merge");
    app.click(SharedString::from(format!("sessions.row.{}", topic.set.id)));
    press(app, "chat.input");
    app.input("say It waits longer");
    app.press("enter");
    wait_until(app, |app| {
        app.find(("chat.item", 1usize)).is_some() && app.find("chat.send").is_some()
    });
    wait_until(app, |app| app.find("mission.mr").is_some());
    app.click("mission.mr");
    merge_here(app);
    stands(app, "Merged");
    press(app, "mission.finish");
    wait_until(app, |_| archived(&core, &topic) && !topic.trees[0].exists());

    app.click("page.history");
    wait_until(app, |app| {
        let gone = app.workspace(|w, cx| {
            let mut sets = w.view(cx).sessions().iter();
            let set = sets.find(|s| s.id == topic.set.id);
            set.is_some_and(|s| s.members.iter().all(|m| m.stage == Stage::Removed))
        });
        gone && archive::row(app, "Retry payments · Archived").is_some()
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
fn the_panel_says_how_far_the_branches_are_behind_and_the_agent_brings_it_in(
    cx: &mut TestAppContext,
) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        claude(sb, &fake());
        let trees = ["api", "web"].map(|name| member(sb, name, true).1.display().to_string());
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        of = Some(sessions::adopt(&sb.state, &ws, "Topic", &trees).unwrap());
    });
    open(app, &of.unwrap().id, "mission");
    wait_until(app, |app| shown(app, "2 repositories, 2 files"));
    assert!(app.find("mission.catch-up").is_none());

    let seed = app.sb.path("web-seed");
    for n in ["one", "two"] {
        app.sb.commit(&seed, n, n, n);
    }
    app.sb.git(&seed, &["push", "-q", "origin", "main"]);
    app.click("sync.fetch");
    wait_until(app, |app| {
        shown(app, "2 repositories, 2 files, up to 2 behind")
    });
    app.click("mission.catch-up");
    wait_until(app, |app| shown(app, "web: "));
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
    wait_until(app, |app| app.find(("mission.repo", 0usize)).is_some());
    assert!(!shown(app, "new_00.rs"));
    app.update(|w, cx| w.within(("mission.repo", 0usize)).click("branch-fold", cx));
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
    notes::write(app, "0.0", "Cap it at a minute");
    assert!(label(app, "changes.diff").is_some_and(|diff| diff.contains("1 added, 1 removed")));
    wait_until(app, |app| shown(app, "Send 1 note"));

    app.update(|w, cx| w.hover(file("0.0"), cx));
    app.update(|w, cx| w.within(file("0.0")).click("seen", cx));
    app.click("changes.edit");
    wait_until(app, |app| {
        app.workspace(
            |w, cx| matches!(w.view(cx).shown(), Some(Doc::File(at)) if at.path == "src/retry.rs"),
        )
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
fn finishing_names_commits_merged_nowhere_without_a_server(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        let main = repo(sb, "api");
        let tree = sb.path("api-topic");
        let at = tree.to_str().unwrap();
        sb.git(&main, &["worktree", "add", "-qb", "topic", at]);
        sb.commit(&tree, "work", "topic", "work");
        of = Some((adopt(sb, "Topic", &tree), main, tree));
    });
    let (set, main, tree) = of.unwrap();
    open(app, &set, "mission");
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "work.finish"));
    wait_until(app, |app| ready(app, "work.finish.start"));
    let left = label(app, ("work.finish.left", 0usize)).unwrap();
    assert!(left.contains("1 commit not merged"), "{left}");
    app.click("work.finish.back");

    merge_branch(app, &main, "topic");
    let head = app.sb.git(&tree, &["rev-parse", "HEAD"]);
    open(app, &set, "mission");
    stands(app, "Merged");
    assert_eq!(app.sb.git(&main, &["rev-parse", "main"]), head);
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "work.finish"));
    let (core, ws) = (
        core(app),
        app.workspace(|w, cx| w.view(cx).id().unwrap().to_owned()),
    );
    wait_until(app, |app| {
        // Where reading takes long the sheet shows meanwhile.
        if ready(app, "work.finish.start") {
            assert_eq!(label(app, ("work.finish.left", 0usize)), None);
            app.click("work.finish.start");
        }
        let set = sessions::get(&core, &ws, &set).unwrap();
        set.archived.is_some()
    });
}

#[gpui_kit::test]
fn the_main_checkouts_say_what_comes_next_in_each_repository(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let api = pushed(sb, "api");
        fs::write(api.join("new.txt"), "one\n").unwrap();
        fs::write(pushed(sb, "docs").join("page.txt"), "one\n").unwrap();
        behind(sb, "web");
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

fn work_act(repo: &str, brief: &str) -> String {
    format!(
        "act {}",
        serde_json::json!({
            "action": "work",
            "args": { "repo": repo, "brief": brief }
        })
    )
}

fn send_lead(app: &mut VisualTestContext, ws: &str, session: &str, prompt: String) {
    let (ws, session) = (ws.to_owned(), session.to_owned());
    app.update(|_, cx| {
        let lead = chat::open(cx)
            .into_iter()
            .find_map(|(_, _, c)| c.read(cx).owned_by(&ws, &session).then_some(c))
            .expect("mission lead chat");
        lead.update(cx, |c, cx| assert!(c.send(prompt, cx)));
    });
}

fn seed_done_workers(sb: &Sandbox, topic: &Topic, count: usize) {
    let cwd = topic.set.members[0].path.clone();
    chat_index::place(
        &sb.state,
        "lead-1",
        &cwd,
        Home {
            workspace: topic.ws.clone(),
            session: topic.set.id.clone(),
            provider: Some("claude".into()),
            tab: None,
            title: Some("Lead".into()),
            ..Home::default()
        },
    )
    .unwrap();
    let mut saved = Saved::default();
    let messages = &mut Arc::make_mut(saved.inboxes.entry("lead-1".into()).or_default()).messages;
    for i in 0..count {
        messages.push(Message {
            id: format!("report:done-{i}"),
            from: format!("done-{i}"),
            text: format!("Finished work {i}"),
            reply_to: None,
            read: true,
            read_bytes: 0,
            report: true,
            worker: Some(WorkerReport {
                brief: format!("Checkout: {cwd}\nMission: Retry payments\n\nFinished work {i}"),
                outcome: WorkerOutcome::Completed,
                wake_suppressed: false,
            }),
        });
    }
    // A Council's result comes the same way and is nobody's report.
    messages.push(Message {
        id: "council:run".into(),
        from: kernel::inbox::DETACHED.into(),
        worker: None,
        ..messages[0].clone()
    });
    Store::open(&sb.state).unwrap().save(&saved).unwrap();
}

#[gpui_kit::test]
fn one_repository_with_three_files_shows_the_files(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        let topic = topic(sb, &["api"]);
        fs::write(topic.trees[0].join("a.rs"), "pub fn a() {}\n").unwrap();
        fs::write(topic.trees[0].join("b.rs"), "pub fn b() {}\n").unwrap();
        of = Some(topic);
    });
    let topic = of.unwrap();
    open(app, &topic.set.id, "mission");
    wait_until(app, |app| {
        ["mission.file.0.0", "mission.file.0.1", "mission.file.0.2"]
            .iter()
            .all(|id| app.find(*id).is_some())
    });
    assert!(app.find(("mission.repo", 0usize)).is_none());
    assert!(app.find("mission.changes.all").is_none());
    assert!(shown(app, "3 files"));
    assert!(shown(app, "a.rs"));
    assert!(shown(app, "b.rs"));
    assert!(shown(app, "retry.rs"));
    app.click("mission.file.0.0");
    wait_until(app, |app| shown(app, "Against main"));
}

#[gpui_kit::test]
fn find_stands_in_the_menu_of_a_changed_file(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| of = Some(topic(sb, &["api"])));
    open(app, &of.unwrap().set.id, "changes");
    let file = "changes.file.0.0";
    wait_until(app, |app| app.find(file).is_some());
    app.click(file);
    wait_until(app, |app| diff_focused(app).is_some());
    app.update(|w, cx| w.right_click(file, cx));
    settle(app);
    app.click("find.here");
    find_opens(app);
}

fn let_agents_work(sb: &Sandbox) {
    let trust = DefaultEdit::Trust(TrustSetting {
        trusted: true,
        ..TrustSetting::default()
    });
    edit_default(&sb.state, &crate::sessions::workspace(sb), trust).unwrap();
}

#[gpui_kit::test]
fn a_stuck_task_has_the_button_that_lets_agents_work_and_starts_it(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        claude(sb, &fake());
        let topic = topic(sb, &["api"]);
        topic.add_task(sb, "Write the parser", Step::Stuck);
        of = Some(topic);
    });
    let topic = of.unwrap();
    let core = core(app);
    let repo = topic.set.members[0].repo.clone();
    assert!(!marks::covers(&core, &repo));
    open(app, &topic.set.id, "mission");
    let allow = ("mission.task.allow", 1usize);
    wait_until(app, |app| app.find(allow).is_some());
    assert_eq!(
        app.find(allow).unwrap().label(),
        Some("Let agents work here")
    );
    app.click(allow);
    wait_until(app, |app| {
        let list = tasks::list(&core, &topic.ws, &topic.set.id).unwrap();
        marks::covers(&core, &repo)
            && list.tasks[0].state != Step::Stuck
            && app.find(allow).is_none()
    });
}

fn give_checks(sb: &Sandbox, topic: &Topic) {
    let def = Definition {
        name: gate::NAME.into(),
        command: "true".into(),
        agents: Agents::Start,
        ..Definition::default()
    };
    for tree in &topic.trees {
        processes::save(&sb.state, tree, &def).unwrap();
    }
}

#[gpui_kit::test]
fn the_check_of_a_repository_offers_to_let_agents_work_there(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        let topic = topic(sb, &["api"]);
        give_checks(sb, &topic);
        of = Some(topic);
    });
    let topic = of.unwrap();
    let core = core(app);
    let repo = topic.set.members[0].repo.clone();
    let runs = |app: &mut TestApp| {
        open(app, &topic.set.id, "mission");
        let more = (ElementId::from("mission.open"), "more");
        wait_until(app, |app| app.find(more.clone()).is_some());
        app.click(more);
        wait_until(app, |app| app.find("refresh").is_some());
        let runs = app.find("check").is_some();
        app.press("escape");
        runs
    };
    open(app, &topic.set.id, "checks");
    let allow = SharedString::from(format!("checks.allow.{repo}"));
    wait_until(app, |app| app.find(allow.clone()).is_some());
    assert!(shown(app, "Agents may not work here yet"));
    assert!(!runs(app));
    open(app, &topic.set.id, "checks");
    app.click(allow.clone());
    wait_until(app, |app| {
        marks::covers(&core, &repo) && app.find(allow.clone()).is_none()
    });
    assert!(runs(app));
}

#[gpui_kit::test]
fn run_all_passes_over_a_repository_where_agents_may_not_work(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        let topic = topic(sb, &["api", "web"]);
        give_checks(sb, &topic);
        let trust = ExceptionEdit::Trust(Some(TrustSetting {
            trusted: true,
            ..TrustSetting::default()
        }));
        let ws = crate::sessions::workspace(sb);
        edit_exception(&sb.state, &ws, &topic.set.members[0].repo, trust).unwrap();
        of = Some(topic);
    });
    open(app, &of.unwrap().set.id, "mission");
    let all = "mission.checks.runAll";
    wait_until(app, |app| app.find(all).is_some());
    app.click(all);
    wait_until(app, |app| app.find(all).is_none());
    settle(app);
    let said = app.activity(|a, _| a.message().as_ref().map(|m| m.text.clone()));
    assert_eq!(said, None);
}

#[gpui_kit::test]
fn eight_repositories_thirty_agents_and_a_thousand_files_fit_900_px_without_a_scroll(
    cx: &mut TestAppContext,
) {
    let mut of = None;
    let mut config = PathBuf::new();
    let app = &mut open_app_with(cx, |sb| {
        config = claude(sb, &fake());
        WorkLimit::NoLimit.save(&sb.state).unwrap();
        let_agents_work(sb);
        let names = ["r1", "r2", "r3", "r4", "r5", "r6", "r7", "r8"];
        let topic = topic(sb, &names);
        for tree in &topic.trees {
            let def = Definition {
                name: gate::NAME.into(),
                command: "true".into(),
                agents: Agents::Start,
                ..Definition::default()
            };
            processes::save(&sb.state, tree, &def).unwrap();
            for i in 0..125 {
                fs::write(
                    tree.join(format!("f_{i:03}.rs")),
                    "pub fn f() -> u32 { 1 }\n",
                )
                .unwrap();
            }
            sb.git(tree, &["add", "-A"]);
            sb.git(tree, &["commit", "-qm", "bulk"]);
        }
        topic.add_task(sb, "Search finds words", Step::Later);
        topic.add_task(sb, "Tests of the old format", Step::Later);
        marks::mark_repo(&sb.state, &topic.set.members[0].path).unwrap();
        seed_done_workers(sb, &topic, 24);
        of = Some(topic);
    });
    let topic = of.unwrap();
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{}", topic.set.id)));
    wait_until(app, |app| app.find("chat.composer").is_some());
    let repo = topic.set.members[0].path.clone();
    let prompt = (0..6)
        .map(|i| {
            let brief = format!(
                "Checkout: {repo}\nMission: Retry payments\n\nAgent work {i}\nfake: wait release"
            );
            work_act(&repo, &brief)
        })
        .collect::<Vec<_>>()
        .join("; ");
    send_lead(app, &topic.ws, &topic.set.id, prompt);

    wait_until_or(
        app,
        |app| {
            shown(app, "6 at work, 24 done")
                && shown(app, "8 checks not run")
                && app.find("mission.checks.runAll").is_some()
                && app.find(("mission.repo", 4usize)).is_some()
                && app.find("mission.tasks").is_some()
        },
        |app| {
            let workers =
                app.update(|_, cx| inbox::workers(Workspace::get(cx).scope().id(), cx).count());
            let said: Vec<_> = app.update(|w, cx| {
                w.render_frame(cx);
                texts(w).into_iter().map(|t| t.text().to_owned()).collect()
            });
            format!(
                "workers={workers} runAll={} repo4={} tasks={} texts={said:?}",
                app.find("mission.checks.runAll").is_some(),
                app.find(("mission.repo", 4usize)).is_some(),
                app.find("mission.tasks").is_some(),
            )
        },
    );
    assert!(
        app.find("mission.next").is_none(),
        "nothing waits for a person"
    );
    assert!(app.find("mission.team.more").is_some());
    assert!(app.find("mission.changes.all").is_some());
    assert!(app.find(("mission.repo", 5usize)).is_none());

    let agents = app.find("mission.team").unwrap().bounds();
    let tasks = app.find("mission.tasks").unwrap().bounds();
    let changes = app.find("mission.changes").unwrap().bounds();
    let checks = app.find("mission.checks").unwrap().bounds();
    assert!(
        agents.top() < tasks.top() && tasks.top() < changes.top() && changes.top() < checks.top(),
        "order: agents={agents:?} tasks={tasks:?} changes={changes:?} checks={checks:?}"
    );
    let viewport = app.find("mission.facts").unwrap().bounds();
    let body = app.find("mission.facts.body").unwrap().bounds();
    assert!(
        body.bottom() <= viewport.bottom() + px(1.),
        "body {body:?} overflows 900 px viewport {viewport:?}"
    );

    fs::write(config.join("release"), "").unwrap();
    stands(app, "8 repositories, 1,008 files");
    assert!(app.find("mission.open").is_some());
}

#[gpui_kit::test]
fn sections_fold_remember_across_missions_and_fold_when_all_done(cx: &mut TestAppContext) {
    let mut of = None;
    let mut second = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let topic = asked(sb, &[("api", 142, &[("lint", Status::Success)])]);
        topic.add_task(sb, "Write the parser", Step::Done);
        let (_, tree2) = member(sb, "web", true);
        second = adopt(sb, "Second", &tree2);
        tasks::edit(
            &sb.state,
            &topic.ws,
            &second,
            &tasks::Edit::add("Ship web".into(), Step::Done),
        )
        .unwrap();
        of = Some(topic);
    });
    let topic = of.unwrap();
    open(app, &topic.set.id, "mission");
    wait_until(app, |app| {
        app.find("mission.tasks").is_some()
            && app.find("mission.changes").is_some()
            && app.find("mission.checks").is_some()
            && app.find("mission.file.0.0").is_some()
    });
    assert_eq!(
        find_in(app, "mission.tasks", "fold").unwrap().expanded(),
        Some(false)
    );
    assert_eq!(
        find_in(app, "mission.checks", "fold").unwrap().expanded(),
        Some(false)
    );
    assert!(app.find(("mission.task", 1usize)).is_none());
    assert!(shown(app, "1 of 1"));
    assert!(shown(app, "1 passed"));

    // Opening a self-folded section keeps it open for this mission without storing `false`.
    app.update(|w, cx| w.within("mission.tasks").click("fold", cx));
    wait_until(app, |app| app.find(("mission.task", 1usize)).is_some());
    assert_eq!(
        find_in(app, "mission.tasks", "fold").unwrap().expanded(),
        Some(true)
    );
    assert_eq!(
        app.update(|_, cx| ui_state::get::<bool>("mission.fold.tasks", cx)),
        None
    );

    // Folding by hand stores `true` across missions.
    app.update(|w, cx| w.within("mission.changes").click("fold", cx));
    wait_until(app, |app| app.find("mission.file.0.0").is_none());
    assert_eq!(
        find_in(app, "mission.changes", "fold").unwrap().expanded(),
        Some(false)
    );
    assert!(shown(app, "1 file"));
    assert_eq!(
        app.update(|_, cx| ui_state::get::<bool>("mission.fold.changes", cx)),
        Some(true)
    );

    open(app, &second, "mission");
    wait_until(app, |app| {
        app.find("mission.changes").is_some() && app.find("mission.tasks").is_some()
    });
    assert_eq!(
        find_in(app, "mission.changes", "fold").unwrap().expanded(),
        Some(false)
    );
    assert!(app.find("mission.file.0.0").is_none());
    assert_eq!(
        find_in(app, "mission.tasks", "fold").unwrap().expanded(),
        Some(false),
        "all-done tasks still fold by themselves on another mission"
    );
    app.click("mission.tasks.add");
    wait_until(app, |app| app.find("mission.tasks.field").is_some());
    app.press("enter");
    wait_until(app, |app| app.find("mission.tasks.field").is_none());

    // Opening a user-folded section forgets the stored fold.
    app.update(|w, cx| w.within("mission.changes").click("fold", cx));
    wait_until(app, |app| app.find("mission.file.0.0").is_some());
    assert_eq!(
        app.update(|_, cx| ui_state::get::<bool>("mission.fold.changes", cx)),
        None
    );

    // Returning to the first mission keeps its opened self-folded section open while running.
    open(app, &topic.set.id, "mission");
    wait_until(app, |app| {
        app.find(("mission.task", 1usize)).is_some()
            && app.find("mission.changes").is_some()
            && app.find("mission.file.0.0").is_some()
    });
    assert_eq!(
        find_in(app, "mission.tasks", "fold").unwrap().expanded(),
        Some(true)
    );
    assert_eq!(
        find_in(app, "mission.changes", "fold").unwrap().expanded(),
        Some(true)
    );
}

#[gpui_kit::test]
fn agent_names_use_task_title_and_skip_brief_headers_in_mission_and_agents_tab(
    cx: &mut TestAppContext,
) {
    let mut of = None;
    let mut config = PathBuf::new();
    let app = &mut open_app_with(cx, |sb| {
        config = claude(sb, &fake());
        WorkLimit::NoLimit.save(&sb.state).unwrap();
        let topic = topic(sb, &["api"]);
        // Not `Now`, which would start an agent of its own.
        topic.add_task(sb, "Search finds words across all files", Step::Later);
        marks::mark_repo(&sb.state, &topic.set.members[0].path).unwrap();
        of = Some(topic);
    });
    let topic = of.unwrap();
    let core = core(app);
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{}", topic.set.id)));
    wait_until(app, |app| app.find("chat.composer").is_some());
    let repo = topic.set.members[0].path.clone();
    let first = work_act(
        &repo,
        &format!(
            "Checkout: {repo}\nMission: Retry payments\n\nFallback worker body\nfake: wait release"
        ),
    );
    let second = work_act(
        &repo,
        &format!(
            "Checkout: {repo}\nMission: Retry payments\n\nThe docs describe the index\nfake: wait release"
        ),
    );
    send_lead(app, &topic.ws, &topic.set.id, format!("{first}; {second}"));

    let find_workers = |app: &mut VisualTestContext| -> Option<(String, String)> {
        app.update(|_, cx| {
            let scope = Workspace::get(cx).scope().id();
            let workers: Vec<_> = inbox::workers(scope, cx)
                .filter_map(|s| s.read(cx).id.clone())
                .collect();
            if workers.len() < 2 {
                return None;
            }
            let messages = inbox::Messages::in_scope(scope, cx)?;
            let first = workers.iter().find(|id| {
                messages
                    .saved
                    .dispatches
                    .get(*id)
                    .is_some_and(|d| d.brief.contains("Fallback worker body"))
            })?;
            let second = workers.iter().find(|id| {
                messages
                    .saved
                    .dispatches
                    .get(*id)
                    .is_some_and(|d| d.brief.contains("The docs describe the index"))
            })?;
            Some((first.clone(), second.clone()))
        })
    };
    wait_until_or(
        app,
        |app| find_workers(app).is_some(),
        |app| {
            app.update(|_, cx| {
                let scope = Workspace::get(cx).scope().id();
                let workers: Vec<_> = inbox::workers(scope, cx)
                    .map(|s| s.read(cx).id.clone())
                    .collect();
                let dispatches: Vec<_> = inbox::Messages::in_scope(scope, cx)
                    .map(|m| m.saved.dispatches.keys().cloned().collect())
                    .unwrap_or_default();
                format!("workers={workers:?} dispatches={dispatches:?}")
            })
        },
    );
    let (worker1, worker2) = find_workers(app).unwrap();
    tasks::change_task(&core, (&topic.ws, &topic.set.id), 1, |t| {
        t.by = Some(worker1.clone());
    })
    .unwrap();
    app.update(|_, cx| {
        let scope = Workspace::get(cx).scope().clone();
        workset::tasks::get(cx, scope).update(cx, |r, cx| r.refresh(cx));
    });

    let m1 = SharedString::from(format!("mission.worker.{worker1}"));
    let m2 = SharedString::from(format!("mission.worker.{worker2}"));
    wait_until(app, |app| {
        label(app, m1.clone()).as_deref() == Some("Search finds words across all files")
            && label(app, m2.clone()).as_deref() == Some("The docs describe the index")
    });

    app.update(|w, cx| panel::open_tool("team", w, cx));
    let t1 = SharedString::from(format!("team.worker.{worker1}"));
    let t2 = SharedString::from(format!("team.worker.{worker2}"));
    wait_until(app, |app| {
        label(app, t1.clone()).as_deref() == Some("Search finds words across all files")
            && label(app, t2.clone()).as_deref() == Some("The docs describe the index")
    });
    assert!(shown(app, "Agents"));

    fs::write(config.join("release"), "").unwrap();
    settle(app);
}

#[gpui_kit::test]
fn panel_button_opens_mission_tab_in_a_new_mission_and_when_empty(cx: &mut TestAppContext) {
    let mut id = String::new();
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &fake());
        id = sessions::new_mission(&sb.state, None).unwrap().1.id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{id}")));
    wait_until(app, |app| app.find("chat.composer").is_some());
    assert!(app.find("mission.panel.sheet").is_none());
    app.click("mission.panel.hide");
    assert!(app.find("mission.panel.sheet").is_some());
    assert!(app.find("doc.session-overview").is_some());
    app.click("mission.panel.hide");
    assert!(app.find("mission.panel.sheet").is_none());

    app.update(|w, cx| {
        let area = dock::current_area(cx).unwrap();
        let tabs: Vec<_> = dock::docs(area.read(cx))
            .into_iter()
            .map(|(_, t)| t)
            .collect();
        area.update(cx, |a, cx| {
            for tab in tabs {
                a.remove_panel(tab, w, cx);
            }
        });
    });
    app.click("mission.panel.hide");
    wait_until(app, |app| {
        app.find("mission.panel.sheet").is_some() && app.find("doc.session-overview").is_some()
    });
}

#[gpui_kit::test]
fn mission_head_terminal_toggles_strip_and_changed_file_widens_changes(cx: &mut TestAppContext) {
    #[cfg(unix)]
    // SAFETY: only this test in mission.rs spawns a shell.
    unsafe {
        std::env::set_var("SHELL", "/bin/sh")
    };
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        claude(sb, &fake());
        of = Some(topic(sb, &["api", "storefront", "billing-service"]));
    });
    let topic = of.unwrap();
    app.simulate_resize(size(px(1400.), px(900.)));
    open(app, &topic.set.id, "mission");
    app.update(|_, cx| detached_app::chat::new_chat(topic.trees[0].display().to_string(), cx));
    wait_until(app, |app| app.find("mission.chat").is_some());

    // Head button opens and hides the terminal strip under the chat.
    app.click("mission.terminal");
    wait_until(app, |app| app.find("terminal.strip").is_some());
    assert_eq!(app.find("mission.terminal").unwrap().checked(), Some(true));
    assert!(
        app.find("mission.chat").unwrap().bounds().bottom()
            <= app.find("terminal.strip").unwrap().bounds().top() + px(2.)
    );
    app.click("mission.terminal");
    assert!(app.find("terminal.strip").is_none());
    assert_eq!(app.find("mission.terminal").unwrap().checked(), Some(false));

    // Clicking a changed file in Mission widens Changes beside the chat.
    let before = app.find("mission.panel.sheet").unwrap().bounds().size.width;
    wait_until(app, |app| app.find("mission.file.0.0").is_some());
    app.click("mission.file.0.0");
    wait_until(app, |app| app.find("changes.tabs").is_some());
    let after = app.find("mission.panel.sheet").unwrap().bounds().size.width;
    assert!(after > before + px(150.), "{before:?} -> {after:?}");

    // The head of the list keeps to the list, whose right edge is the diff's left one.
    wait_until(app, |app| {
        app.find("changes.diff").is_some() && app.find("changes.file.0.0").is_some()
    });
    let diff = app.find("changes.diff").unwrap().bounds();
    let list = app.find("changes.file.0.0").unwrap().bounds();
    for id in ["changes.from", "changes.base"] {
        let at = app.find(id).unwrap().bounds();
        assert!(
            at.left() >= list.left() && at.right() <= list.right() && at.right() < diff.left(),
            "{id}: {at:?} in {list:?} beside {diff:?}"
        );
    }

    // The repositories give way before the mission's name.
    let name = |app: &mut TestApp| app.find("title.session").unwrap().bounds().size.width;
    let repos = |app: &mut TestApp| app.find("mission.repos").unwrap().bounds().size.width;
    let (narrow, few) = (name(app), repos(app));
    app.simulate_resize(size(px(2400.), px(900.)));
    settle(app);
    assert_eq!(narrow, name(app));
    assert!(few < repos(app), "{few:?}");
}

#[gpui_kit::test]
fn waits_for_you_section_sits_between_next_step_and_agents_and_opens_what_waits(
    cx: &mut TestAppContext,
) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        claude(sb, &fake());
        let topic = asked(sb, &[("api", 142, &[("lint", Status::Failed)])]);
        seed_done_workers(sb, &topic, 1);
        of = Some(topic);
    });
    let topic = of.unwrap();
    let core = core(app);
    open(app, &topic.set.id, "mission");
    stands(app, "lint failed");
    wait_until(app, |app| app.find("mission.team").is_some());
    assert!(
        app.find("mission.waits").is_none(),
        "next step card failures are not repeated in Waits for you"
    );

    tasks::edit(
        &core,
        &topic.ws,
        &topic.set.id,
        &tasks::Edit::add("Pick the currency".into(), Step::Waiting),
    )
    .unwrap();
    app.update(|_, cx| {
        let scope = Workspace::get(cx).scope().clone();
        workset::tasks::get(cx, scope).update(cx, |r, cx| r.refresh(cx));
    });
    wait_until(app, |app| app.find(("mission.wait", 0usize)).is_some());
    assert!(shown(app, "Waits for you"));
    assert!(
        app.find(("mission.task", 1usize)).is_none(),
        "the short list does not repeat it"
    );
    assert_eq!(
        label(app, ("mission.wait", 0usize)).as_deref(),
        Some("Pick the currency")
    );
    let next = app.find("mission.next").unwrap().bounds();
    let waits = app.find("mission.waits").unwrap().bounds();
    let agents = app.find("mission.team").unwrap().bounds();
    assert!(
        next.top() < waits.top() && waits.top() < agents.top(),
        "order: next={next:?} waits={waits:?} agents={agents:?}"
    );

    app.click(("mission.wait.open", 0usize));
    wait_until(app, |app| app.find("mission.tasks.field").is_some());
}

#[gpui_kit::test]
fn a_working_agent_shows_its_act_in_its_row_and_its_words_in_its_chat_alone(
    cx: &mut TestAppContext,
) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        claude(sb, &fake());
        WorkLimit::NoLimit.save(&sb.state).unwrap();
        let topic = topic(sb, &["api"]);
        topic.add_task(sb, "Build the search index", Step::Later);
        marks::mark_repo(&sb.state, &topic.set.members[0].path).unwrap();
        of = Some(topic);
    });
    let topic = of.unwrap();
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{}", topic.set.id)));
    wait_until(app, |app| app.find("chat.composer").is_some());
    let repo = topic.set.members[0].path.clone();
    let call = work_act(
        &repo,
        &format!("Checkout: {repo}\nMission: Retry payments\n\nIndex files\nfake: stall"),
    );
    send_lead(app, &topic.ws, &topic.set.id, call);

    let id = |app: &mut VisualTestContext| {
        app.update(|_, cx| {
            let worker = inbox::workers(Workspace::get(cx).scope().id(), cx).next()?;
            worker.read(cx).id.clone()
        })
    };
    wait_until(app, |app| id(app).is_some());
    let worker_id = id(app).unwrap();
    let row_id = SharedString::from(format!("mission.worker.{worker_id}"));
    wait_until(app, |app| {
        app.find(row_id.clone()).is_some()
            && app.find(("mission.task", 1usize)).is_some()
            && shown(app, "sleep")
    });
    let worker_bounds = app.find(row_id.clone()).unwrap().bounds();
    let task_bounds = app.find(("mission.task", 1usize)).unwrap().bounds();
    assert_eq!(worker_bounds.size.height, task_bounds.size.height);

    let worker = app.update(|_, cx| {
        let mut workers = inbox::workers(Workspace::get(cx).scope().id(), cx);
        workers.next().unwrap()
    });
    let say = |app: &mut VisualTestContext, word: &str| {
        worker.update(app, |s, cx| {
            match s.items.last_mut() {
                Some(Item::Text(was)) => was.push_str(word),
                _ => s.items.push(Item::Text(word.into())),
            }
            cx.notify();
        });
        settle(app);
    };
    say(app, "It reads");
    let redrawn = Rc::new(Cell::new(0));
    let count = redrawn.clone();
    let _watch = app.update(|w, cx| {
        let view = w.root::<Root>().flatten().unwrap().read(cx).view().clone();
        let shell = view.downcast::<Shell>().ok().unwrap();
        cx.observe(&shell, move |_, _| count.set(count.get() + 1))
    });
    // The lead's turn or a late load may redraw it beside a word.
    wait_until(app, |app| {
        redrawn.set(0);
        say(app, " on");
        redrawn.get() == 0
    });
    app.click(row_id);
    wait_until(app, |app| shown(app, "It reads on"));
    say(app, " and the code");
    assert!(shown(app, "on and the code"));

    app.update(|_, cx| inbox::stop(cx, &worker));
    settle(app);
}

#[gpui_kit::test]
fn checks_of_several_repositories_collapse_when_the_same_and_keep_failed_first(
    cx: &mut TestAppContext,
) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        of = Some(asked(
            sb,
            &[
                (
                    "r1",
                    1,
                    &[("lint", Status::Failed), ("test", Status::Success)],
                ),
                ("r2", 2, &[("e2e", Status::Running)]),
                ("r3", 3, &[("e2e", Status::Running)]),
                ("r4", 4, &[("test", Status::Success)]),
                ("r5", 5, &[("test", Status::Success)]),
                ("r6", 6, &[("test", Status::Success)]),
            ],
        ));
    });
    let topic = of.unwrap();
    open(app, &topic.set.id, "mission");
    // The first repository passed one check, but failed another.
    wait_until(app, |app| {
        app.find("mission.check.0.1").is_some()
            && label(app, "mission.check.running").as_deref() == Some("Running in 2 repositories")
            && label(app, "mission.check.passed").as_deref() == Some("Passed in 3 repositories")
    });
    let failed = app.find("mission.check.0.0").unwrap().bounds();
    let running = app.find("mission.check.running").unwrap().bounds();
    let passed = app.find("mission.check.passed").unwrap().bounds();
    assert!(
        failed.top() < running.top() && running.top() < passed.top(),
        "failed first: failed={failed:?} running={running:?} passed={passed:?}"
    );
}

#[gpui_kit::test]
fn an_ask_in_sight_in_the_chat_is_not_told_beside_it_too(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        claude(sb, &fake());
        Preset::save(&sb.state, |p| {
            p.choices(CLAUDE.id).mode = Some("ask".into());
        })
        .unwrap();
        of = Some(topic(sb, &["api"]));
    });
    let topic = of.unwrap();
    app.simulate_resize(size(px(1600.), px(1000.)));
    app.click(SharedString::from(format!("sessions.row.{}", topic.set.id)));
    wait_until(app, |app| app.find("chat.composer").is_some());
    app.update(|w, cx| panel::open_tool("mission", w, cx));
    send_lead(app, &topic.ws, &topic.set.id, "ask".into());
    let asked = |app: &mut VisualTestContext| {
        app.update(|_, cx| {
            kernel::waiting::asks_in(&topic.ws, &topic.set.id, cx)
                .next()
                .is_some()
        })
    };
    wait_until(app, asked);
    settle(app);
    assert!(app.find("mission.chat").is_some() && app.find("mission.panel.sheet").is_some());
    assert!(app.find("mission.waits").is_none());

    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "pane.maximize"));
    wait_until(app, |app| app.find("mission.waits").is_some());
    assert!(app.find("mission.chat").is_none());
}
