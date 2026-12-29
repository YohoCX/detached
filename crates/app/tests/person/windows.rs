//! Several windows of one app, a workspace in each.

use std::path::Path;

use detached_app::{files, pages, remote};
use detached_core::adapters::Version;
use detached_core::git::testutil::Sandbox;
use detached_core::jira;
use detached_core::update::{Install, Release};
use detached_forge_fake::Forge;
use detached_remote::{EndpointAddr, SecretKey};
use gpui_kit::{
    App, Bounds, DisplayId, SystemNotificationResponse, VisualTestContext, point, px, size,
};
use kernel::remote::Remote;
use kernel::ui_state;
use kernel::update::{State, Update};

use crate::hand::{Look, Person, Place, goes_on, own};
use crate::terminals::says_42;
use crate::{common, issues};

const ASK: &str = r#"Clean up
fake: ask Bash {"command":"rm -rf build"}"#;

/// Workspaces Default, Other and Third, a repository in each.
pub(crate) fn three(sb: &Sandbox) {
    let api = common::pushed(sb, "api");
    let plans = |repo: &Path| {
        let text = format!("The plan of {}", repo.display());
        sb.commit(repo, "plan.txt", &text, "Plan");
        sb.git(repo, &["push", "-q"]);
    };
    plans(&api);
    for (name, repo) in [("Other", "web"), ("Third", "docs")] {
        let id = sb.state.save_workspace(name.into(), None).unwrap();
        let repo = sb.clone_pair(repo);
        plans(&repo);
        let folder = repo.display().to_string();
        sb.state.add_folder(Some(id), folder).unwrap();
    }
    common::step_by_step(sb);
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
    me.press("web");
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
        me.press(repo);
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
fn settings_workspaces_shows_workspaces_open_in_another_window() {
    let me = &mut two();
    me.goes_to_the_window_of("Default");
    me.opens_settings("Repositories", "Workspaces");
    me.sees("In use");
    let look = me.stands_still();
    assert_eq!(look.times("In another window"), 1, "{}", look.describe());
    assert_eq!(look.buttons("Go to window"), 1, "{}", look.describe());
    assert_eq!(look.buttons("Use"), 1, "{}", look.describe());
    me.press_by("Other", "Go to window");
    me.is_taken_to("Other");
    me.closes_the_window();
    me.goes_to_the_window_of("Default");
    me.sees_no("In another window");
    let look = me.stands_still();
    assert_eq!(look.buttons("Go to window"), 0, "{}", look.describe());
    assert_eq!(look.buttons("Use"), 2, "{}", look.describe());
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
