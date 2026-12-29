//! Several windows of one app, a workspace in each.

use std::path::Path;

use detached_app::{files, pages, remote};
use detached_core::adapters::Version;
use detached_core::git::testutil::Sandbox;
use detached_core::jira;
use detached_core::sessions::MAIN;
use detached_core::update::{Install, Release};
use detached_forge_fake::Forge;
use detached_remote::{EndpointAddr, SecretKey};
use gpui_kit::{
    App, Bounds, DisplayId, Point, SystemNotificationResponse, VisualTestContext, point, px, size,
};
use kernel::activity::{self, Level, Notice, ToastAction, ToastSignal};
use kernel::calls::{EditSession, Machine, ScopeId};
use kernel::doc::Doc;
use kernel::remote::Remote;
use kernel::ui_state;
use kernel::update::{State, Update};
use kernel::workspace::Workspace;

use crate::common::mission::topic;
use crate::hand::{Look, Person, Place, goes_on, own};
use crate::terminals::says_42;
use crate::{common, issues};

const ASK: &str = r#"Clean up
fake: ask Bash {"command":"rm -rf build"}"#;

/// Workspaces Default and `extra`, a repository in each.
fn workspaces(sb: &Sandbox, extra: &[(&str, &str)]) {
    let api = common::pushed(sb, "api");
    let plans = |repo: &Path| {
        let text = format!("The plan of {}", repo.display());
        sb.commit(repo, "plan.txt", &text, "Plan");
        sb.git(repo, &["push", "-q"]);
    };
    plans(&api);
    for &(name, repo) in extra {
        let id = sb.state.save_workspace(name.into(), None).unwrap();
        let repo = sb.clone_pair(repo);
        plans(&repo);
        let folder = repo.display().to_string();
        sb.state.add_folder(Some(id), folder).unwrap();
    }
    common::step_by_step(sb);
}

/// Workspaces Default, Other and Third, a repository in each.
pub(crate) fn three(sb: &Sandbox) {
    workspaces(sb, &[("Other", "web"), ("Third", "docs")]);
}

/// A person with a window over Default and one over Other, at the second.
fn two() -> Person {
    let mut me = Person::at(Place::Here, three);
    me.key("secondary-shift-n");
    me.is_taken_to("Other");
    me
}

/// Begins a mission in the repository `web` with `words`.
fn begins(me: &mut Person, words: &str) {
    me.key("secondary-n");
    me.press_by("New branch", "web");
    me.key("secondary-n");
    me.types(words);
    me.key("enter");
}

#[test]
fn each_window_has_a_workspace_of_its_own() {
    let me = &mut two();
    me.press("Repositories");
    me.sees("web");
    me.goes_to_the_window_of("Default");
    me.sees("Nothing needs you");
    me.key("secondary-shift-n");
    me.is_taken_to("Third");
    me.key("secondary-shift-n");
    me.sees("Every workspace here has its window already");
    me.goes_to_the_window_of("Default");
    me.sees_no("Every workspace here has its window already");
    me.key("secondary-o");
    me.goes_to_the_window_of("Third");
    me.key("secondary-,");
    me.sees("Appearance");
    me.goes_to_the_window_of("Default");
    assert_eq!(me.stands_still().times("in another window"), 2);
    me.press_line("Other");
    me.is_taken_to("Other");
    me.closes_the_window();
    me.goes_to_the_window_of("Default");
    me.key("secondary-o");
    me.menu_of("Other");
    me.tries("Open in a new window");
    me.is_taken_to("Other");
    me.sees_no("Find a workspace or a machine");
    // A file one opens in the Finder comes to the window that has its repository.
    me.goes_to_the_window_of("Default");
    let file = me.sb.path("web/plan.txt");
    me.cx.update(|_, cx| files::open_paths(cx, vec![file]));
    me.is_taken_to("Other");
    me.finds_written(&own("/web"));
}

#[test]
fn each_window_hides_its_own_menu() {
    let me = &mut two();
    me.sees("History");
    me.key("secondary-2");
    me.sees_no("History");
    me.goes_to_the_window_of("Default");
    me.sees("History");
}

#[test]
fn dismiss_all_leaves_what_another_window_tells() {
    let me = &mut two();
    let fails = |me: &mut Person, words: &str| {
        me.cx.update(|_, cx| activity::say(words, true, cx));
    };
    fails(me, "The draft was kept");
    me.goes_to_the_window_of("Default");
    for n in 1..5 {
        fails(me, &format!("Fetch {n} failed"));
    }
    me.press("Dismiss all");
    me.sees_no("Fetch 4 failed");
    me.goes_to_the_window_of("Other");
    me.sees("The draft was kept");
}

#[test]
fn a_notice_goes_by_itself_after_another_window_closed_under_its_letters() {
    let me = &mut two();
    me.press("Repositories");
    me.key("f");
    me.closes_the_window();
    me.goes_to_the_window_of("Default");
    me.cx.update(|_, cx| activity::say("Copied", false, cx));
    me.sees("Copied");
    me.waits(11);
    me.sees_no("Copied");
}

#[test]
fn a_window_leaves_a_workspace_that_its_machine_no_longer_has() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "web"));
    let home = Sandbox::new();
    let [office, _] = ["Office", "Lab"].map(|name| {
        let folder = home.clone_pair(name).display().to_string();
        let id = home.state.save_workspace(name.into(), None).unwrap();
        home.state.add_folder(Some(id.clone()), folder).unwrap();
        id
    });
    let mut host = common::boot_app(&mut me.cx.new_app(), &home);
    host.update(|_, cx| goes_on(&home, cx));
    let line = common::Line::to(&mut host);
    let addr = EndpointAddr::from(SecretKey::generate().public());
    let dial = line.dial();
    me.cx.update(|_, cx| {
        let open = move || std::future::ready(dial());
        let remote = Remote::connect(addr.id.to_string(), office, open, cx);
        remote::remember_host("Home".into(), addr, remote, cx);
    });
    let delete = |me: &mut Person, name: &str| {
        me.goes_to_the_window_of("Default");
        me.key("secondary-o");
        me.types(name);
        me.menu_of(name);
        me.tries("Delete…");
        me.press("Delete");
    };
    me.goes_to_the_window_of("Default");
    me.key("secondary-o");
    me.types("Office");
    me.menu_of("Office");
    me.tries("Open in a new window");
    me.is_taken_to("Office");
    delete(me, "Office");
    me.goes_to_the_window_of("Lab");
    me.sees("Lab");
    delete(me, "Lab");
    let windows = me.cx.clone();
    me.comes_to("a window stays over Lab", |_| windows.windows().len() == 1);
    me.sees("Nothing needs you");
    host.quit();
}

/// What the system still shows.
fn told(me: &Person) -> Vec<String> {
    let all = me.cx.delivered_system_notifications().into_iter();
    all.map(|n| n.title.to_string()).collect()
}

#[test]
fn an_ask_left_behind_is_told_once_and_not_between_two_windows() {
    let me = &mut two();
    common::start_alerts(&mut me.cx, false);
    begins(me, ASK);
    me.sees("Allow once");
    me.goes_to_the_window_of("Default");
    me.waits(1);
    assert!(told(me).is_empty());
    me.looks_away();
    me.waits(1);
    assert_eq!(told(me), ["Claude Agent is waiting for you"]);
    me.goes_to_the_window_of("Default");
    assert!(told(me).is_empty(), "one is back");
    me.looks_away();
    me.waits(1);
    assert!(told(me).is_empty(), "it is told once");
}

#[test]
fn a_failure_told_by_the_system_leads_to_its_window() {
    let me = &mut two();
    common::start_alerts(&mut me.cx, false);
    let mut other = me.cx.clone();
    me.goes_to_the_window_of("Default");
    me.looks_away();
    let mut fails = |title: &str| {
        let notice = Notice {
            level: Level::Error,
            signal: Some(ToastSignal::Fail),
            title: title.into(),
            ..Notice::default()
        };
        other.update(|_, cx| activity::notify(notice, cx));
        common::settle(&other);
    };
    fails("The hook failed");
    assert_eq!(told(me), ["The hook failed"]);
    let answer = SystemNotificationResponse {
        tag: me.cx.delivered_system_notifications().remove(0).tag,
        action_id: None,
    };
    me.cx.simulate_system_notification_response(answer);
    me.is_taken_to("Other");
    assert!(told(me).is_empty(), "one has come");
    me.opens_settings("General", "Alerts");
    me.press("Never");
    me.looks_away();
    fails("The next hook failed");
    assert!(told(me).is_empty());
}

#[test]
fn one_is_away_when_no_window_is_in_front() {
    let me = &mut two();
    let left = |me: &mut Person| {
        me.waits(1);
        let since = |cx: &App| ui_state::get::<i64>("today.left", cx);
        me.cx.update(|_, cx| since(cx)).is_some()
    };
    assert!(!left(me));
    me.goes_to_the_window_of("Default");
    me.press("Repositories");
    me.looks_away();
    assert!(left(me));
    me.goes_to_the_window_of("Other");
    me.press("Repositories");
    assert!(!left(me));
    me.goes_to_the_window_of("Default");
    assert!(!left(me));
}

#[test]
fn a_chat_in_a_second_window_does_not_sleep() {
    let me = &mut two();
    begins(me, "Retry payments\nfake: say Payments wait");
    me.hears("Payments wait");
    me.goes_to_the_window_of("Default");
    me.waits(31 * 60);
    me.goes_to_the_window_of("Other");
    me.says("Look\nfake: session; say Same one");
    me.hears("Same one");
    assert_eq!(me.stands_still().times("resumed "), 0);
}

#[test]
fn no_window_stays_enlarged_when_a_pinch_changes_the_text() {
    let me = &mut two();
    let mut other = me.cx.clone();
    other.update(|w, _| w.magnify(2., Point::default()));
    me.goes_to_the_window_of("Default");
    me.opens_settings("General", "Appearance");
    me.press("Change the text size");
    assert_eq!(other.update(|w, _| w.magnification().0), 1.);
}

/// A person who looks away from the window over Default when a chat in Other begins to wait.
fn away(window: bool) -> Person {
    let mut me = two();
    common::start_alerts(&mut me.cx, window);
    begins(&mut me, &ASK.replace("ask", "wait gate; ask"));
    me.sees("Clean up");
    me.goes_to_the_window_of("Default");
    me.looks_away();
    std::fs::write(me.sb.path("claude/gate"), "").unwrap();
    me
}

#[test]
fn what_waits_in_another_window_leads_to_it() {
    let me = &mut away(true);
    common::wait_until(&mut me.cx, |cx| cx.windows().len() == 3);
    let main = me.cx.clone();
    me.cx = VisualTestContext::from_window(main.windows()[2], &main);
    me.press("Open");
    me.is_taken_to("Other");
    me.sees("Allow once");
    me.press("Home");
    me.goes_to_the_window_of("Default");
    me.press("Other › Clean up");
    me.is_taken_to("Other");
    me.sees("Allow once");
    me.goes_to_the_window_of("Default");
    me.press("Allow once");
    me.sees("Nothing needs you");
    me.goes_to_the_window_of("Other");
    me.sees("picked allow");
    me.sees_no("Allow once");
}

#[test]
fn a_notification_leads_to_the_window_of_its_chat() {
    let me = &mut away(false);
    common::wait_until(&mut me.cx, |cx| !cx.shown_system_notifications().is_empty());
    let told = me.cx.shown_system_notifications().remove(0);
    let answer = SystemNotificationResponse {
        tag: told.tag,
        action_id: None,
    };
    me.cx.simulate_system_notification_response(answer);
    me.is_taken_to("Other");
    me.sees("Allow once");
}

#[test]
fn a_closed_window_ends_nothing_that_it_showed() {
    let me = &mut two();
    begins(me, ASK);
    me.sees("Allow once");
    me.key("secondary-p");
    me.types("plan");
    me.press_line("plan.txt");
    me.finds_written("The plan");
    me.press("Terminal");
    me.types(&says_42("mine"));
    me.key("enter");
    me.sees("mine-42");
    me.press_field("Message");
    me.types("half a thought");
    me.goes_to("Repositories");
    let page = me
        .cx
        .update(|w, cx| pages::view(w, cx).unwrap().downgrade());
    me.closes_the_window();
    me.goes_to_the_window_of("Default");
    assert!(page.upgrade().is_none(), "what the window showed is kept");
    me.key("secondary-o");
    me.press_line("Other");
    me.goes_to("Clean up");
    me.sees("Allow once");
    me.finds_written("half a thought");
    me.finds_written("The plan");
    me.sees("mine-42");
}

#[test]
fn a_change_of_a_waiting_message_outlives_its_window() {
    let me = &mut two();
    begins(me, "Clean up\nfake: say Payments wait; wait gate");
    me.sees("Payments wait");
    me.types("Refunds too");
    me.key("enter");
    me.press("Refunds too");
    me.types(" and fees");
    me.finds_written("Refunds too and fees");
    me.closes_the_window();
    me.goes_to_the_window_of("Default");
    me.key("secondary-o");
    me.press_line("Other");
    me.goes_to("Clean up");
    me.sees("Refunds too and fees");
}

#[test]
fn a_file_not_saved_holds_back_only_its_own_window() {
    let me = &mut two();
    let edits = |me: &mut Person| {
        me.key("secondary-p");
        me.types("plan");
        me.press_line("plan.txt");
        me.press("Edit");
        me.key("secondary-up");
        me.types("X");
    };
    edits(me);
    me.goes_to_the_window_of("Default");
    edits(me);
    me.key("secondary-s");
    let file = me.sb.path("repos/api/plan.txt");
    common::wait_until(&mut me.cx, |_| {
        std::fs::read_to_string(&file).unwrap().starts_with('X')
    });
    me.stands_still();
    me.closes_the_window();
    me.goes_to_the_window_of("Other");
    assert!(!me.cx.simulate_close());
    me.press("Cancel");
    assert_eq!(me.cx.windows().len(), 1);
}

#[test]
fn windows_come_back_where_they_were() {
    let me = &mut two();
    let kept = |me: &mut Person| {
        me.cx
            .update(|_, cx| ui_state::value("window.place", cx).cloned())
    };
    let restarts = |me: &mut Person, full: bool| {
        me.waits(3);
        me.restarts();
        me.is_taken_to("Default");
        assert_eq!(me.cx.update(|w, _| w.is_fullscreen()), full);
        // Each new app has a display of its own, so the windows stand in the middle of it.
        for (name, width, height) in [("Other", 900., 650.), ("Default", 1100., 700.)] {
            me.goes_to_the_window_of(name);
            let at = Bounds::centered_at(point(px(960.), px(540.)), size(px(width), px(height)));
            assert_eq!(me.cx.update(|w, _| w.bounds()), at);
        }
    };
    me.sizes(900., 650.);
    me.goes_to_the_window_of("Default");
    me.sizes(1100., 700.);
    me.waits(3);
    let place = kept(me);
    restarts(me, false);
    assert_eq!(kept(me), place, "nobody has moved it");
    me.cx.update(|w, _| w.toggle_fullscreen());
    me.sizes(1920., 1080.);
    restarts(me, true);
    me.cx.update(|w, _| w.toggle_fullscreen());
    me.waits(3);
    let place = kept(me);
    me.cx.simulate_display_added(DisplayId::new(2), None);
    me.cx.simulate_display_removed(DisplayId::new(1));
    me.closes_the_window();
    me.goes_to_the_window_of("Other");
    me.key("secondary-shift-n");
    me.is_taken_to("Default");
    me.waits(3);
    assert_eq!(kept(me), place, "nobody has moved it");
    me.sizes(1000., 700.);
    me.waits(3);
    assert_ne!(kept(me), place);
}

#[test]
fn the_tour_and_an_update_come_to_the_window_in_front_only() {
    let me = &mut two();
    let one = |me: &mut Person, words: &str| {
        me.sees(words);
        let mut behind = VisualTestContext::from_window(me.cx.windows()[0], &me.cx);
        assert_eq!(Look::of(&mut behind).buttons(words), 0);
    };
    me.cx.cx.update(detached_app::tour::auto_start);
    one(me, "Skip tour");
    me.press("Skip tour");
    me.cx.update(|_, cx| {
        Update::global(cx).update(cx, |update, cx| {
            update.install = Some(Install::Windows);
            update.release = Some(Release {
                version: Version::new(9, 9, 9),
                url: String::new(),
                signature: String::new(),
            });
            update.state = State::Offered;
            cx.notify();
        });
    });
    one(me, "Update to 9.9.9");
}

#[test]
fn a_branch_names_its_issue_in_each_window() {
    let tracker = Forge::start().unwrap();
    let me = &mut Person::at(Place::Here, |sb| {
        three(sb);
        jira::save_account(&sb.state, issues::account(&tracker)).unwrap();
    });
    for (repo, at) in [("api", "repos/api"), ("web", "web")] {
        if repo == "web" {
            me.key("secondary-shift-n");
            me.is_taken_to("Other");
        }
        me.key("secondary-n");
        me.press_by("New branch", repo);
        me.key("secondary-n");
        me.types("Mend it\nfake: say Done");
        me.key("enter");
        me.sees("Done");
        assert_eq!(me.stands_still().times("DET-101"), 0);
        let trees = me
            .sb
            .git(&me.sb.path(at), &["worktree", "list", "--porcelain"]);
        let tree = trees.rsplit("worktree ").next().unwrap();
        let tree = Path::new(tree.lines().next().unwrap());
        me.sb.commit(tree, "f", "two", "DET-101 rewrite");
        me.sees("DET-101");
    }
}

#[test]
fn a_window_on_another_machine_comes_back_there() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "web"));
    let home = Sandbox::new();
    let folder = home.clone_pair("api").display().to_string();
    let office = home.state.save_workspace("Office".into(), None).unwrap();
    home.state.add_folder(Some(office.clone()), folder).unwrap();
    let mut host = common::boot_app(&mut me.cx.new_app(), &home);
    host.update(|_, cx| goes_on(&home, cx));
    let line = common::Line::to(&mut host);
    let addr = EndpointAddr::from(SecretKey::generate().public());
    let link = |cx: &mut App| {
        let dial = line.dial();
        let open = move || std::future::ready(dial());
        Remote::connect(addr.id.to_string(), office.clone(), open, cx)
    };
    me.cx.update(|_, cx| {
        let remote = link(cx);
        remote::remember_host("Home".into(), addr.clone(), remote, cx);
    });
    me.key("secondary-o");
    me.types("Office");
    me.menu_of("Office");
    me.tries("Open in a new window");
    me.is_taken_to("Office");
    me.goes_to_the_window_of("Default");
    me.goes_to("Machines");
    me.press_by("Home", "Open");
    me.is_taken_to("Office");
    for front in ["Office", "Default"] {
        me.goes_to_the_window_of(front);
        let mut next = me.closes();
        me.cx = common::launch(&mut next, &me.sb, |cx| {
            goes_on(&me.sb, cx);
            let _link = link(cx);
            remote::restore_hosts(cx);
        });
        me.is_taken_to(front);
        me.goes_to_the_window_of("Default");
        me.goes_to_the_window_of("Office");
    }
    host.quit();
}

#[test]
fn a_window_resized_right_after_opening_keeps_its_size() {
    let me = &mut two();
    me.sizes(900., 650.);
    me.closes_the_window();
    me.goes_to_the_window_of("Default");
    me.key("secondary-shift-n");
    me.is_taken_to("Other");
    assert_eq!(
        me.cx.update(|w, _| w.bounds().size),
        size(px(900.), px(650.))
    );
    me.sizes(1050., 680.);
    me.restarts();
    me.goes_to_the_window_of("Other");
    assert_eq!(
        me.cx.update(|w, _| w.bounds().size),
        size(px(1050.), px(680.))
    );
}

#[test]
fn settings_tell_a_workspace_of_another_window() {
    let me = &mut two();
    me.goes_to_the_window_of("Default");
    me.opens_settings("Repositories", "Workspaces");
    me.sees("In another window");
    me.press_by("Other", "Go to window");
    me.is_taken_to("Other");
    me.closes_the_window();
    me.goes_to_the_window_of("Default");
    me.sees_no("In another window");
}

#[test]
fn a_window_opened_on_another_machine_still_knows_this_computer() {
    let me = &mut Person::at(Place::OtherWorkspace, |sb| _ = common::pushed(sb, "web"));
    let home = Sandbox::new();
    let folder = home.clone_pair("api").display().to_string();
    let office = home.state.save_workspace("Office".into(), None).unwrap();
    home.state.add_folder(Some(office.clone()), folder).unwrap();
    let mut host = common::boot_app(&mut me.cx.new_app(), &home);
    host.update(|_, cx| goes_on(&home, cx));
    let line = common::Line::to(&mut host);
    let addr = EndpointAddr::from(SecretKey::generate().public());
    me.cx.update(|_, cx| {
        let dial = line.dial();
        let open = move || std::future::ready(dial());
        let remote = Remote::connect(addr.id.to_string(), office.clone(), open, cx);
        remote::remember_host("Home".into(), addr.clone(), remote, cx);
    });
    me.key("secondary-o");
    me.types("Office");
    me.menu_of("Office");
    me.tries("Open in a new window");
    me.is_taken_to("Office");
    me.goes_to("Machines");
    me.comes_to("this computer does not list its repository", |look| {
        look.times("1 repository") == 2
    });
    host.quit();
}

#[test]
fn a_notice_opens_in_the_workspace_where_its_work_began() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        let topic = topic(sb, &["api"]);
        sb.commit(&topic.trees[0], "notes.txt", "As it was", "Notes");
        let id = sb.state.save_workspace("Third".into(), None).unwrap();
        let docs = sb.clone_pair("docs").display().to_string();
        sb.state.add_folder(Some(id), docs).unwrap();
        of = Some(topic);
    });
    let topic = of.unwrap();
    me.cx.update(|w, _| w.activate_window());
    me.press("Retry payments");
    me.sees("2 files");
    me.press("What to do with the changes");
    me.press("Open merge request…");
    me.sees("New merge request");
    me.types("Payments wait longer");
    topic.forge.holds(Some("/merge_requests"));
    me.press("Create");
    me.press("Hide");
    me.key("secondary-o");
    me.press_line("Third");
    me.is_taken_to("Third");
    topic.forge.holds(None);
    me.sees("Open !1");
    me.press("Open !1");
    me.is_taken_to("Default");
    me.sees("Payments wait longer");

    me.press("Retry payments");
    me.press_tab("Files");
    me.press("notes.txt");
    me.finds_written("As it was");
    me.press("Edit");
    me.types("Wait longer. ");
    me.finds_written("Wait longer. ");
    let held = me.saves_nothing();
    let ends = EditSession::Archive(topic.set.id.clone());
    let ended = me
        .cx
        .update(|_, cx| Workspace::get(cx).scope().edit_session(cx, ends));
    me.cx.foreground_executor().block_test(ended).unwrap();
    me.sees_no("Retry payments");
    me.key("secondary-o");
    me.press_line("Third");
    me.is_taken_to("Third");
    drop(held);
    me.sees("notes.txt is kept as a draft");
    me.press("Open");
    me.is_taken_to("Default");
    me.finds_written("Wait longer. ");

    let missing = Notice {
        title: "Remote file kept".into(),
        action: Some((
            "Open".into(),
            ToastAction::Doc {
                scope: ScopeId {
                    machine: Machine::Host("gone".into()),
                    workspace: "ws".into(),
                },
                session: MAIN.into(),
                doc: Doc::NewTab,
            },
        )),
        duration_ms: Some(0),
        ..Notice::default()
    };
    me.cx.update(|_, cx| activity::notify(missing, cx));
    me.sees("Remote file kept");
    me.press("Open");
    me.sees("Host workspace is unavailable");
}

#[test]
fn a_local_terminal_in_a_remote_window_keeps_its_workspace() {
    let me = &mut Person::at(Place::Here, three);
    let home = Sandbox::new();
    let folder = home.clone_pair("api").display().to_string();
    let office = home.state.save_workspace("Office".into(), None).unwrap();
    home.state.add_folder(Some(office.clone()), folder).unwrap();
    let mut host = common::boot_app(&mut me.cx.new_app(), &home);
    host.update(|_, cx| goes_on(&home, cx));
    let line = common::Line::to(&mut host);
    let addr = EndpointAddr::from(SecretKey::generate().public());
    let link = |cx: &mut App| {
        let dial = line.dial();
        let open = move || std::future::ready(dial());
        Remote::connect(addr.id.to_string(), office.clone(), open, cx)
    };
    me.cx.update(|_, cx| {
        let remote = link(cx);
        remote::remember_host("Home".into(), addr.clone(), remote, cx);
    });
    me.key("secondary-o");
    me.types("Third");
    me.menu_of("Third");
    me.tries("Open in a new window");
    me.is_taken_to("Third");
    me.key("secondary-o");
    me.types("Office");
    me.press_line("Office");
    me.is_taken_to("Office");
    me.press("Terminal");
    me.press("New terminal");
    me.press("Local terminal");
    me.types(&says_42("mine"));
    me.key("enter");
    me.sees("mine-42");
    me.closes_the_window();
    me.goes_to_the_window_of("Default");
    me.key("secondary-o");
    me.types("Office");
    me.menu_of("Office");
    me.tries("Open in a new window");
    me.is_taken_to("Office");
    me.press("Terminal");
    me.sees("mine-42");
    me.sees_no("The shell of this tab has ended.");
    let pwd = if cfg!(windows) {
        r#"echo "in-$(Split-Path -Leaf $pwd)""#
    } else {
        r#"printf 'in-%s\n' "$(basename "$PWD")""#
    };
    for front in ["Office", "Default"] {
        me.goes_to_the_window_of(front);
        let mut next = me.closes();
        me.cx = common::launch(&mut next, &me.sb, |cx| {
            goes_on(&me.sb, cx);
            let _link = link(cx);
            remote::restore_hosts(cx);
        });
        me.is_taken_to(front);
        me.goes_to_the_window_of("Office");
        me.press("Terminal");
        me.press("New terminal");
        me.press("Local terminal");
        me.types(pwd);
        me.key("enter");
        me.sees("in-docs");
    }
    host.quit();
}

#[test]
fn deleting_a_workspace_or_machine_asks_about_unsaved_files_and_live_work() {
    let mut me = Person::at(Place::Here, |sb| workspaces(sb, &[("Other", "web")]));
    me.key("secondary-shift-n");
    me.is_taken_to("Other");
    me.key("secondary-p");
    me.types("plan");
    me.press_line("plan.txt");
    me.press("Edit");
    me.key("secondary-up");
    me.types("MINE ");
    me.finds_written("MINE The plan");
    begins(&mut me, "Work in web\nfake: wait gate; say Web done");
    me.sees("Working 1");
    let plan = me.sb.path("web/plan.txt");
    let original = std::fs::read_to_string(&plan).unwrap();

    me.goes_to_the_window_of("Default");
    let ask_delete = |me: &mut Person| {
        me.key("secondary-o");
        me.types("Other");
        me.menu_of("Other");
        me.tries("Delete…");
        me.press("Delete");
    };
    ask_delete(&mut me);
    me.sees("Save changes before closing?");
    me.sees("plan.txt");
    me.press("Cancel");
    assert_eq!(me.cx.windows().len(), 2);
    assert_eq!(std::fs::read_to_string(&plan).unwrap(), original);

    ask_delete(&mut me);
    me.sees("Save changes before closing?");
    me.press_by("Cancel", "Save");
    me.comes_to("plan.txt is not saved", |_| {
        std::fs::read_to_string(&plan).unwrap().starts_with("MINE ")
    });
    me.sees("Work in web");
    me.press("Cancel");
    assert_eq!(me.cx.windows().len(), 2);

    ask_delete(&mut me);
    me.sees("Work in web");
    me.press_by("Cancel", "Delete");
    let windows = me.cx.clone();
    me.comes_to("Other's window did not close", |_| {
        windows.windows().len() == 1
    });
    drop(me);

    let me = &mut Person::at(Place::OtherMachine, |sb| {
        let api = common::pushed(sb, "api");
        sb.commit(&api, "plan.txt", "Remote plan\n", "Plan");
    });
    me.goes_to("Repositories");
    me.press("api");
    me.press("plan.txt");
    me.press("Edit");
    me.types("MINE ");
    me.finds_written("MINE Remote");
    let remote_plan = me.sb.path("repos/api/plan.txt");
    me.goes_to("Machines");
    me.press("Disconnect…");
    me.press_by("Cancel", "Disconnect");
    me.sees("Save changes before closing?");
    me.sees("plan.txt");
    me.press("Cancel");
    me.sees("Disconnect…");
    assert_eq!(
        std::fs::read_to_string(&remote_plan).unwrap(),
        "Remote plan\n"
    );
    me.press("Disconnect…");
    me.press_by("Cancel", "Disconnect");
    me.sees("Save changes before closing?");
    me.press_by("Cancel", "Save");
    me.sees_no("Disconnect…");
    assert_eq!(
        std::fs::read_to_string(&remote_plan).unwrap(),
        "MINE Remote plan\n"
    );
}

#[test]
fn machines_actions_for_this_computer_act_locally_from_a_remote_window() {
    let me = &mut Person::at(Place::Here, three);
    let home = Sandbox::new();
    let folder = home.clone_pair("api").display().to_string();
    let office = home.state.save_workspace("Office".into(), None).unwrap();
    home.state.add_folder(Some(office.clone()), folder).unwrap();
    let mut host = common::boot_app(&mut me.cx.new_app(), &home);
    host.update(|_, cx| goes_on(&home, cx));
    let line = common::Line::to(&mut host);
    let addr = EndpointAddr::from(SecretKey::generate().public());
    me.cx.update(|_, cx| {
        let dial = line.dial();
        let open = move || std::future::ready(dial());
        let remote = Remote::connect(addr.id.to_string(), office.clone(), open, cx);
        remote::remember_host("Home".into(), addr.clone(), remote, cx);
    });
    me.key("secondary-o");
    me.types("Office");
    me.menu_of("Office");
    me.tries("Open in a new window");
    me.is_taken_to("Office");
    me.goes_to_the_window_of("Default");
    me.closes_the_window();
    me.goes_to_the_window_of("Office");

    let list = me
        .cx
        .update(|_, cx| kernel::remote::devices::local(cx, kernel::remote::devices::Command::List));
    me.cx.foreground_executor().block_test(list).unwrap();

    me.goes_to("Machines");
    me.sees("Other devices cannot connect to it");
    me.press_by(detached_app::util::LOCAL_NAME, "Turn on…");
    me.sees("Let other computers in");
    me.sees_no("Network of Home");
    assert!(me.cx.read(|cx| Workspace::get(cx).scope().id().is_local()));

    me.key("escape");
    me.key("secondary-o");
    me.types("Office");
    me.press_line("Office");
    me.is_taken_to("Office");
    me.goes_to("Machines");
    me.press_by(detached_app::util::LOCAL_NAME, "Terminal");
    me.types(&says_42("here"));
    me.key("enter");
    me.sees("here-42");
    assert!(me.cx.read(|cx| Workspace::get(cx).scope().id().is_local()));
    host.quit();
}

#[test]
fn closing_a_window_while_a_chat_opens_does_not_hijack_another_window() {
    let me = &mut two();
    me.key("secondary-n");
    me.press_by("New branch", "web");
    me.key("secondary-n");
    me.types("Late mission\nfake: say Late");
    let busy = me.has_no_free_thread();
    me.press("Start");
    me.closes_the_window();
    me.goes_to_the_window_of("Default");
    me.key("secondary-o");
    me.press_line("Other");
    me.is_taken_to("Other");
    drop(busy);
    common::wait_until(&mut me.cx, |cx| cx.read(kernel::blocking::idle));
    me.sees("Late mission");
    me.sees("Nothing needs you");
    let edge = me.line("menu.edge").at.left();
    let look = me.stands_still();
    let on_home = me.cx.update(|w, cx| pages::is_open(pages::TODAY, w, cx));
    let in_main = look
        .texts
        .iter()
        .any(|t| t.visible() && t.bounds().right() > edge && t.text() == "Late");
    assert!(
        on_home && !in_main && look.said("Late mission") == 0 && look.says("Nothing needs you"),
        "{}",
        look.describe()
    );
}

#[test]
fn local_chat_names_survive_when_active_window_is_on_another_machine() {
    let mut api = std::path::PathBuf::new();
    let me = &mut Person::at(Place::Here, |sb| {
        let t = topic(sb, &["api"]);
        api = t.repos[0].clone();
        common::step_by_step(sb);
    });
    let home = Sandbox::new();
    let folder = home.clone_pair("web").display().to_string();
    let office = home.state.save_workspace("Office".into(), None).unwrap();
    home.state.add_folder(Some(office.clone()), folder).unwrap();
    let mut host = common::boot_app(&mut me.cx.new_app(), &home);
    host.update(|_, cx| goes_on(&home, cx));
    let line = common::Line::to(&mut host);
    let addr = EndpointAddr::from(SecretKey::generate().public());
    me.cx.update(|_, cx| {
        let dial = line.dial();
        let open = move || std::future::ready(dial());
        let remote = Remote::connect(addr.id.to_string(), office.clone(), open, cx);
        remote::remember_host("Home".into(), addr.clone(), remote, cx);
    });

    me.press("Retry payments");
    me.sees("What should we work on");
    me.press_field("Message");
    me.says("Check it\nfake: wait gate; ask Bash {\"command\":\"echo hi\"}");
    me.sees("Thinking");
    me.goes_to("Home");
    let api_str = api.display().to_string();
    me.cx.update(|_, cx| {
        Workspace::global(cx).update(cx, |w, cx| w.switch_session(MAIN, cx));
        detached_app::chat::ask(api_str, "Api task\nfake: wait gate2; say Done".into(), cx);
    });
    me.sees("Thinking");

    me.key("secondary-o");
    me.types("Office");
    me.menu_of("Office");
    me.tries("Open in a new window");
    me.is_taken_to("Office");

    let live = me.cx.read(detached_app::chat::live);
    assert!(
        live.iter()
            .any(|line| line.starts_with("Retry payments · ")),
        "{live:?}"
    );
    assert!(
        live.iter().any(|line| line.starts_with("api · ")),
        "{live:?}"
    );
    assert!(
        live.iter()
            .all(|line| !line.starts_with("Mission · ") && !line.starts_with("api/ · ")),
        "{live:?}"
    );

    common::start_alerts(&mut me.cx, false);
    me.looks_away();
    std::fs::write(me.sb.path("claude/gate"), "").unwrap();
    common::wait_until(&mut me.cx, |cx| {
        !cx.delivered_system_notifications().is_empty()
    });
    let told = me.cx.delivered_system_notifications();
    assert!(
        told.iter().any(|n| n.body.contains("Retry payments")),
        "{told:?}"
    );
    assert!(
        told.iter().all(|n| !n.body.starts_with("Mission · ")),
        "{told:?}"
    );
    me.goes_to_the_window_of("Office");
    me.goes_to("Home");
    me.sees("Default › Retry payments");
    host.quit();
}

#[test]
fn switching_between_two_windows_does_not_fire_app_activation() {
    let me = &mut two();
    let count = std::rc::Rc::new(std::cell::Cell::new(0usize));
    let hits = count.clone();
    let _sub = me.cx.update(|_, cx| {
        kernel::invalidate::on_activated_app(cx, move |_| hits.set(hits.get() + 1))
    });

    me.goes_to_the_window_of("Default");
    me.goes_to_the_window_of("Other");
    me.goes_to_the_window_of("Default");
    assert_eq!(
        count.get(),
        0,
        "switching between two Detached windows triggered app activation"
    );

    me.looks_away();
    me.goes_to_the_window_of("Other");
    assert_eq!(
        count.get(),
        1,
        "returning from another app did not trigger app activation"
    );
}

#[test]
fn quit_unsaved_prompt_names_each_window_s_repository_in_its_own_workspace() {
    let me = &mut Person::at(Place::Here, |sb| {
        let api = common::pushed(sb, "api");
        sb.commit(&api, "plan.txt", "api plan\n", "Plan");
        sb.git(&api, &["push", "-q"]);

        let other = sb.path("other");
        let web = other.join("shop/web");
        std::fs::create_dir_all(&web).unwrap();
        sb.git(&web, &["init", "-q"]);
        sb.commit(&web, "plan.txt", "web plan\n", "Plan");
        let id = sb.state.save_workspace("Other".into(), None).unwrap();
        sb.state
            .add_folder(Some(id), other.display().to_string())
            .unwrap();
    });
    let edits = |me: &mut Person| {
        me.key("secondary-p");
        me.types("plan");
        me.press_line("plan.txt");
        me.press("Edit");
        me.key("secondary-up");
        me.types("X");
    };
    me.key("secondary-shift-n");
    me.is_taken_to("Other");
    edits(me);

    me.goes_to_the_window_of("Default");
    edits(me);

    me.cx.update(|_, cx| detached_app::dock::quit(cx));
    me.sees("Save changes before closing?");
    me.sees("api · plan.txt");
    me.sees("shop/web · plan.txt");
    me.press("Cancel");
    me.sees_no("Save changes before closing?");
}

#[test]
fn a_machine_connecting_late_leaves_the_first_window_alone() {
    let me = &mut Person::at(Place::Here, three);
    let home = Sandbox::new();
    let folder = home.clone_pair("office").display().to_string();
    let office = home.state.save_workspace("Office".into(), None).unwrap();
    home.state.add_folder(Some(office.clone()), folder).unwrap();
    let mut host = common::boot_app(&mut me.cx.new_app(), &home);
    host.update(|_, cx| goes_on(&home, cx));
    let line = common::Line::to(&mut host);
    let addr = EndpointAddr::from(SecretKey::generate().public());
    let dial = line.dial();
    let office_scope = me.cx.update(|_, cx| {
        let open = move || std::future::ready(dial());
        let remote = Remote::connect(addr.id.to_string(), office.clone(), open, cx);
        let scope = remote.read(cx).scope().id().clone();
        remote::remember_host("Home".into(), addr, remote, cx);
        scope
    });
    common::wait_until(&mut me.cx, |cx| common::linked(cx, &office_scope));
    me.key("secondary-o");
    me.sees("Office");
    me.key("escape");

    // Window A asks for Office while Home is away; Window B takes Office before Home answers.
    line.cut();
    me.waits(60);
    me.goes_to("History");
    me.sees("Missions show up here");
    me.key("secondary-o");
    me.press_line("Home");
    me.press_line("Office");
    me.sees("Connecting to Home…");

    me.key("secondary-shift-n");
    me.is_taken_to("Other");
    let target = office_scope.clone();
    me.cx.update(|_, cx| {
        let remote = Remote::get(&target, cx).unwrap();
        remote::switch_to_host(remote, cx);
    });
    line.mend(&mut me.cx);
    common::wait_until(&mut me.cx, |cx| common::linked(cx, &office_scope));
    me.is_taken_to("Office");
    me.goes_to_the_window_of("Default");
    let look = me.stands_still();
    assert!(look.says("Missions show up here"), "{}", look.describe());
    assert_eq!(look.times("Nothing needs you"), 0, "{}", look.describe());

    // Moving on in the first window while Home connects notifies instead of turning its page.
    me.goes_to_the_window_of("Office");
    me.closes_the_window();
    me.goes_to_the_window_of("Default");
    line.cut();
    me.waits(60);
    me.goes_to("History");
    me.sees("Missions show up here");
    me.key("secondary-o");
    me.press_line("Home");
    me.press_line("Office");
    me.sees("Connecting to Home…");
    me.goes_to("Repositories");
    me.sees("api");

    line.mend(&mut me.cx);
    me.sees("Office on Home is ready");
    let look = me.stands_still();
    assert!(look.says("api"), "{}", look.describe());
    assert_eq!(look.times("Nothing needs you"), 0, "{}", look.describe());
    me.press_by("Office on Home is ready", "Open");
    me.sees("Nothing needs you");
    host.quit();
}
