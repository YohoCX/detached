//! Several windows of one app, a workspace in each.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use crate::chat::try_composer;
use crate::common::*;
use crate::jira::issues_account;
use crate::open_files::editor_text;
use detached_app::terminal::Terminals;
use detached_app::{chat, files, pages, remote};
use detached_core::adapters::Version;
use detached_core::testutil::claude::fake;
use detached_core::update::{Install, Release};
use detached_forge_fake::Forge;
use detached_remote::{EndpointAddr, SecretKey};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AnyWindowHandle, App, AppContext, BorrowAppContext, Bounds, ElementId, Global,
    SystemNotificationResponse, TestAppContext, VisualContext, VisualTestContext, WindowId, point,
    px, size,
};
use kernel::doc::{Doc, Location};
use kernel::remote::Remote;
use kernel::update::{State, Update};
use kernel::waiting::Waiting;
use kernel::workspace::Workspace;

struct Told;

impl Global for Told {}

#[gpui_kit::test]
fn what_a_window_begins_runs_as_its_work(cx: &mut TestAppContext) {
    let [first, second] = [(), ()].map(|()| cx.add_empty_window().window_handle());
    type Seen = Vec<(&'static str, Option<WindowId>)>;
    let seen: Rc<RefCell<Seen>> = Rc::default();
    let note = |what: &'static str| {
        let seen = seen.clone();
        move |cx: &App| seen.borrow_mut().push((what, cx.window_at_hand()))
    };
    let subject = cx.update(|cx| {
        cx.set_global(Told);
        assert_eq!(cx.window_at_hand(), None);
        cx.new(|_| ())
    });
    cx.update_window(first, |_, _, cx| {
        assert_eq!(cx.window_at_hand(), Some(first.window_id()));
        let [observed, told, deferred, task] = ["observe", "global", "defer", "task"].map(note);
        cx.observe(&subject, move |_, cx| observed(cx)).detach();
        cx.observe_global::<Told>(move |cx| told(cx)).detach();
        cx.defer(move |cx| deferred(cx));
        cx.spawn(async move |cx| cx.update(|cx| cx.defer(move |cx| task(cx))))
            .detach();
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(second, |_, _, cx| {
        subject.update(cx, |_, cx| cx.notify());
        cx.update_global::<Told, _>(|_, _| ());
        assert_eq!(cx.window_at_hand(), Some(second.window_id()));
    })
    .unwrap();
    let first = Some(first.window_id());
    let all = ["defer", "task", "observe", "global"].map(|what| (what, first));
    assert_eq!(*seen.borrow(), all);
}

const ASK: &str = r#"ask Bash {"command":"rm -rf build"}"#;

/// Workspaces Default, Other and Third, each with one repository of its name in small letters and a
/// file f in it.
fn seed(sb: &Sandbox) {
    std::fs::write(repo(sb, "default").join("f"), "one\n").unwrap();
    for name in ["Other", "Third"] {
        let id = sb.state.save_workspace(name.into(), None).unwrap();
        let folder = sb.clone_pair(&name.to_lowercase()).display().to_string();
        sb.state.add_folder(Some(id), folder).unwrap();
    }
    claude(sb, &fake());
    step_by_step(sb);
}

fn all(app: &mut VisualTestContext) -> Vec<AnyWindowHandle> {
    app.update(|_, cx| cx.windows())
}

/// The app with one window over Default and a new one over Other.
fn two(cx: &mut TestAppContext) -> (TestApp, VisualTestContext) {
    let mut app = open_app_with(cx, seed);
    let other = beside(&mut app);
    (app, other)
}

/// The window that the keys for a new one open.
fn beside(app: &mut VisualTestContext) -> VisualTestContext {
    let before = all(app);
    app.press("secondary-shift-n");
    let new = all(app).into_iter().find(|w| !before.contains(w));
    let mut new = VisualTestContext::from_window(new.expect("a new window"), app);
    wait_until(&mut new, |w| w.workspace(|w, cx| w.view(cx).id().is_some()));
    new
}

/// The workspace of a window, as its menu names it.
fn place(window: &mut VisualTestContext) -> String {
    label(window, "workspaces").unwrap_or_default()
}

fn say(window: &mut VisualTestContext, words: &str) {
    window.update(|_, cx| {
        let repo = Workspace::get(cx).repos()[0].path.clone();
        chat::ask(repo, words.into(), cx);
    });
}

/// Whether the chat on screen shows the ask that waits.
fn asked(window: &mut VisualTestContext) -> bool {
    window.find(("chat.allow", 2usize)).is_some()
}

/// Closes the window as its button does.
fn close(mut window: VisualTestContext) {
    assert!(window.simulate_close(), "nothing to warn of");
    window.update(|w, _| w.remove_window());
    window.run_until_parked();
}

fn is_active(window: &mut VisualTestContext) -> bool {
    settle(window);
    window.update(|w, _| w.is_window_active())
}

fn waits(app: &mut VisualTestContext) -> usize {
    app.update(|_, cx| Waiting::get(cx).entries().count())
}

/// Whether the window shows the notice that says `words`.
fn told(window: &mut VisualTestContext, words: &str) -> bool {
    let id = notice(window, words);
    id.is_some_and(|id| window.find(id).is_some())
}

#[gpui_kit::test]
fn a_new_window_takes_a_free_workspace_and_a_click_or_key_acts_in_its_own(cx: &mut TestAppContext) {
    let (mut app, mut other) = two(cx);
    assert_eq!([place(&mut app), place(&mut other)], ["Default", "Other"]);
    assert!(is_active(&mut other));

    other.click("page.repositories");
    assert!(on_page(&mut other, "repositories") && on_page(&mut app, "today"));
    let listed = |w: &mut VisualTestContext| w.update(|_, cx| Workspace::get(cx).repos().len());
    assert_eq!([listed(&mut app), listed(&mut other)], [1, 1]);

    app.press("secondary-o");
    assert!(app.find("places").is_some() && other.find("places").is_none());
    app.press("escape");
    app.press("secondary-2");
    assert!(app.find("page.today").is_none() && other.find("page.today").is_some());
    let can = |w: &mut VisualTestContext| w.update(|_, cx| detached_app::actions::all(cx));
    assert_eq!(can(&mut app), can(&mut other));
    app.press("secondary-2");

    let mut third = beside(&mut other);
    assert_eq!(place(&mut third), "Third");
    other.press("secondary-shift-n");
    assert_eq!(all(&mut app).len(), 3);
    let words = "Every workspace here has its window already";
    assert!(
        told(&mut other, words),
        "it is said where the key was pressed"
    );
    assert!(!told(&mut app, words) && !told(&mut third, words));
}

/// The file f of the window's repository.
fn file(window: &mut VisualTestContext) -> PathBuf {
    window.update(|_, cx| PathBuf::from(&Workspace::get(cx).repos()[0].path).join("f"))
}

#[gpui_kit::test]
fn a_file_opened_from_the_system_shows_in_the_window_that_has_its_repository(
    cx: &mut TestAppContext,
) {
    let (mut app, mut other) = two(cx);
    let file = file(&mut other);
    app.update(|w, _| w.activate_window());
    assert!(is_active(&mut app));
    app.update(|_, cx| files::open_paths(cx, vec![file]));
    wait_until(&mut other, |w| w.find("viewer.code").is_some());
    assert!(is_active(&mut other));
    assert!(app.find("viewer.code").is_none());
}

/// Types X at the start of the window's file, which waits to be saved.
fn edit(window: &mut VisualTestContext) -> PathBuf {
    let file = file(window);
    let path = file.clone();
    window.update(|_, cx| files::open_paths(cx, vec![path]));
    wait_until(window, |w| editor_text(w).is_some());
    act(window, "file.edit");
    window.input("X");
    wait_until(window, |w| {
        editor_text(w).is_some_and(|text| text.starts_with('X'))
    });
    file
}

#[gpui_kit::test]
fn a_key_saves_the_file_of_its_window_and_an_edit_holds_back_only_its_own(cx: &mut TestAppContext) {
    let (mut app, mut other) = two(cx);
    let files = [edit(&mut app), edit(&mut other)];
    let saved = || {
        let text = |file| std::fs::read_to_string(file).unwrap();
        files.each_ref().map(|file| text(file).starts_with('X'))
    };
    assert_eq!(saved(), [false, false]);
    app.press("secondary-s");
    wait_until(&mut app, |_| saved() == [true, false]);

    assert!(!other.simulate_close());
    settle(&other);
    assert!(other.find("closing").is_some() && app.find("closing").is_none());
    other.click("closing.cancel");
    close(app.cx);
    assert_eq!(all(&mut other).len(), 1);
    assert_eq!(saved(), [true, false]);
}

#[gpui_kit::test]
fn an_ask_of_another_window_waits_on_home_opens_there_and_goes_when_answered_here(
    cx: &mut TestAppContext,
) {
    let (mut app, mut other) = two(cx);
    say(&mut other, ASK);
    app.update(|w, _| w.activate_window());
    app.click("page.today");
    wait_until(&mut app, |app| app.find("today.mission.0").is_some());
    let name = label(&mut app, "today.mission.0").unwrap();
    assert!(name.contains("Other"), "{name}");
    app.click("today.mission.0");
    assert!(is_active(&mut other));
    wait_until(&mut other, asked);
    assert!(app.find("today.allow.0").is_some());
    app.click("today.allow.0");
    wait_until(&mut other, |w| !asked(w));
    assert_eq!(waits(&mut app), 0);
}

/// The small window over other apps.
fn over(app: &mut VisualTestContext, mains: usize) -> Option<VisualTestContext> {
    let all = all(app);
    assert!(all.len() <= mains + 1, "it is one for all windows");
    let window = *all.get(mains)?;
    Some(VisualTestContext::from_window(window, app))
}

#[gpui_kit::test]
fn an_ask_comes_over_other_apps_once_and_opens_in_the_window_of_its_mission(
    cx: &mut TestAppContext,
) {
    let (mut app, mut other) = two(cx);
    start_alerts(&mut app, true);
    app.update(|w, _| w.activate_window());
    assert!(is_active(&mut app));
    say(&mut other, ASK);
    wait_until(&mut app, |app| waits(app) == 1);
    settle(&app);
    assert!(
        over(&mut app, 2).is_none(),
        "one of the windows is in front"
    );

    app.deactivate_window();
    say(&mut app, "question");
    wait_until(&mut app, |app| over(app, 2).is_some());
    let mut asks = over(&mut app, 2).unwrap();
    assert!(app.shown_system_notifications().is_empty());
    asks.click("ask.window.next");
    asks.click("ask.window.open");
    wait_until(&mut app, |app| over(app, 2).is_none());
    assert!(is_active(&mut other));
    wait_until(&mut other, asked);
}

#[gpui_kit::test]
fn a_notification_leads_to_the_window_of_its_chat(cx: &mut TestAppContext) {
    let (mut app, mut other) = two(cx);
    start_alerts(&mut app, false);
    app.update(|w, _| w.activate_window());
    settle(&app);
    app.deactivate_window();
    say(&mut other, ASK);
    wait_until(&mut app, |app| !app.shown_system_notifications().is_empty());
    let told = app.shown_system_notifications();
    assert_eq!(told.len(), 1);
    app.simulate_system_notification_response(SystemNotificationResponse {
        tag: told[0].tag.clone(),
        action_id: None,
    });
    assert!(is_active(&mut other));
    wait_until(&mut other, asked);
    assert_eq!(place(&mut app), "Default");
}

/// The row of the workspace `name` in the list of workspaces, which opens.
fn row(window: &mut VisualTestContext, name: &str) -> ElementId {
    if window.find("places").is_none() {
        window.press("secondary-o");
    }
    wait_until(window, |w| row_of(w, "places.row", name).is_some());
    row_of(window, "places.row", name).unwrap()
}

#[gpui_kit::test]
fn the_list_of_workspaces_opens_one_in_a_new_window_and_says_which_has_its_own(
    cx: &mut TestAppContext,
) {
    let (mut app, mut other) = two(cx);
    let says = |window: &mut VisualTestContext, name: &str| {
        let row = row(window, name);
        let row = window.find(row).unwrap();
        row.description()
            .is_some_and(|d| d.contains("in another window"))
    };
    let names = ["Default", "Other", "Third"];
    assert_eq!(names.map(|n| says(&mut app, n)), [false, true, false]);
    assert_eq!(names.map(|n| says(&mut other, n)), [true, false, false]);
    other.press("escape");

    pick_place(&mut app, "Other");
    assert!(is_active(&mut other));
    assert_eq!([place(&mut app), place(&mut other)], ["Default", "Other"]);
    let titles = [&mut app, &mut other].map(|w| w.window_title().unwrap());
    assert_eq!(titles, ["Default · Detached", "Other · Detached"]);
    assert!(app.find("places").is_none());

    let before = all(&mut app);
    in_place(&mut app, "Third", "Open in a new window");
    let third = *all(&mut app).last().unwrap();
    assert!(!before.contains(&third) && app.find("places").is_none());
    let mut third = VisualTestContext::from_window(third, &app);
    assert_eq!(place(&mut third), "Third");
    assert!(says(&mut app, "Third"));

    close(third);
    let row = row(&mut app, "Third");
    app.update(|w, cx| w.hover(row, cx));
    let button = ElementId::from(("places.window", 3usize));
    app.click(button);
    assert_eq!(all(&mut app).len(), 3);
}

#[gpui_kit::test]
fn a_mission_moves_to_another_window_with_its_tabs_and_its_draft(cx: &mut TestAppContext) {
    let (mut app, mut other) = two(cx);
    say(&mut other, "hello");
    wait_until(&mut other, |w| try_composer(w).is_some());
    other.click("chat.composer");
    other.input("half a thought");
    other.workspace(|w, cx| {
        let file = Doc::File(Location {
            repo: w.view(cx).repos()[0].path.clone(),
            path: "f".into(),
            rev: None,
            line: None,
            doc: None,
        });
        w.show(file, cx);
    });
    wait_until(&mut other, |w| w.find("doc.file.f").is_some());

    pick_place(&mut other, "Third");
    wait_until(&mut other, |w| place(w) == "Third");
    pick_place(&mut app, "Other");
    wait_until(&mut app, |w| place(w) == "Other");
    app.update(enter_all);
    wait_until(&mut app, |w| w.find("doc.file.f").is_some());
    let draft = try_composer(&mut app).unwrap();
    assert_eq!(draft.value(), Some("half a thought"));
}

#[gpui_kit::test]
fn a_window_that_closes_stops_no_agent_and_its_workspace_opens_in_the_other(
    cx: &mut TestAppContext,
) {
    let (mut app, mut other) = two(cx);
    say(&mut other, ASK);
    wait_until(&mut app, |app| waits(app) == 1);
    close(other);
    assert_eq!((all(&mut app).len(), waits(&mut app)), (1, 1));
    app.click("page.today");
    app.click("today.mission.0");
    wait_until(&mut app, |app| place(app) == "Other" && asked(app));
}

#[gpui_kit::test]
fn a_shell_outlives_the_window_it_began_in_and_its_tab_goes_when_it_ends(cx: &mut TestAppContext) {
    let (mut app, mut other) = two(cx);
    let shells =
        |w: &mut VisualTestContext| w.update(|_, cx| Terminals::global(cx).read(cx).docked.len());
    other.update(enter_all);
    act(&mut other, "panel.terminal");
    wait_until(&mut other, |w| {
        shells(w) == 1 && w.find("terminal").is_some()
    });
    close(other);
    assert_eq!(shells(&mut app), 1);

    pick_place(&mut app, "Other");
    app.update(enter_all);
    wait_until(&mut app, |w| w.find("terminal").is_some());
    assert_eq!(shells(&mut app), 1, "the same one");

    pick_place(&mut app, "Default");
    let mut other = beside(&mut app);
    assert_eq!(place(&mut other), "Other");
    other.update(enter_all);
    wait_until(&mut other, |w| w.find("terminal").is_some());
    assert_eq!(shells(&mut other), 1, "the same one");
    other.click("terminal");
    other.input("exit");
    other.press("enter");
    wait_until(&mut other, |w| {
        shells(w) == 0 && w.find("terminal").is_none()
    });
}

#[gpui_kit::test]
fn a_closed_window_lets_go_of_its_pages(cx: &mut TestAppContext) {
    let (mut app, mut other) = two(cx);
    other.click("page.repositories");
    let page = other.update(|w, cx| pages::view(w, cx).unwrap().downgrade());
    close(other);
    settle(&app);
    assert!(app.update(|_, _| page.upgrade().is_none()));
}

#[gpui_kit::test]
fn settings_of_one_window_leave_what_is_over_the_other(cx: &mut TestAppContext) {
    let (mut app, mut other) = two(cx);
    app.press("secondary-o");
    other.press("secondary-,");
    assert!(other.find("settings").is_some());
    assert!(app.find("places").is_some() && app.find("settings").is_none());
}

#[gpui_kit::test]
fn the_issue_of_a_branch_follows_its_commits_in_each_window(cx: &mut TestAppContext) {
    let forge = Forge::start().unwrap();
    let url = forge.jira_cloud();
    let TestApp { cx: mut app, sb } = open_app_with(cx, |sb| {
        seed(sb);
        issues_account(sb, &url);
    });
    let mut other = beside(&mut app);
    let names_issue = |w: &mut VisualTestContext| w.find("branch.jira").is_some();
    for window in [&mut app, &mut other] {
        window.update(enter_all);
        let repo = file(window).parent().unwrap().to_owned();
        let git = |args: &[&str]| sb.git(&repo, args);
        git(&["switch", "-qc", "login"]);
        sb.commit(&repo, "f", "two\n", "DET-101 rewrite login");
        let read = |w: &mut VisualTestContext| {
            let repo = repo.display().to_string();
            w.update(|_, cx| kernel::invalidate::status(cx, &repo).detach());
        };
        read(window);
        wait_until(window, names_issue);
        // No longer the branch's own commit.
        git(&["branch", "-qf", "main", "login"]);
        read(window);
        wait_until(window, |w| !names_issue(w));
    }
}

#[gpui_kit::test]
fn both_windows_come_back_after_a_restart_each_with_its_place(cx: &mut TestAppContext) {
    let (mut app, mut other) = two(cx);
    let sizes = [size(px(1100.), px(700.)), size(px(900.), px(650.))];
    // By then a window that opens in full screen has got there.
    let pass = |app: &TestAppContext| {
        app.executor().advance_clock(Duration::from_secs(3));
        app.run_until_parked();
    };
    pass(&app);
    app.simulate_resize(sizes[0]);
    other.simulate_resize(sizes[1]);
    pass(&app);
    let bounds = |w: &mut VisualTestContext| w.update(|w, _| w.bounds());
    let places = [bounds(&mut app), bounds(&mut other)];
    assert_ne!(places[0].origin, places[1].origin);
    app.update(|w, _| w.activate_window());
    pass(&app);
    // Each app of a test has a display of its own.
    let display =
        |cx: &mut TestAppContext| cx.update(|cx| cx.displays()[0].uuid().unwrap().to_string());
    let old = display(&mut app.cx.cx);
    let sb = app.sb;
    app.cx.cx.quit();

    let restart = |same_display: bool| {
        let mut cx = cx.new_app();
        if same_display {
            let ui = sb.state.config_dir.join("ui.json");
            let kept = std::fs::read_to_string(&ui).unwrap();
            std::fs::write(ui, kept.replace(&old, &display(&mut cx))).unwrap();
        }
        let mut app = boot_app(&mut cx, &sb);
        let windows = all(&mut app);
        assert_eq!(windows.len(), 2);
        let mut other = VisualTestContext::from_window(windows[1], &app);
        wait_until(&mut other, |w| place(w) == "Other");
        assert_eq!(place(&mut app), "Default");
        assert!(is_active(&mut app), "the one that was in front");
        let bounds = [bounds(&mut app), bounds(&mut other)];
        app.cx.quit();
        bounds
    };
    assert_eq!(restart(true), places);
    let centered = sizes.map(|size| Bounds::centered_at(point(px(960.), px(540.)), size));
    assert_eq!(restart(false), centered, "the display is gone");
}

#[gpui_kit::test]
fn a_window_on_another_machine_comes_back_there_and_the_page_of_machines_leads_to_it(
    cx: &mut TestAppContext,
) {
    let mut host = cx.new_app();
    let mut home = open_app_with(&mut host, |sb| {
        let id = sb.state.save_workspace("Office".into(), None).unwrap();
        let folder = sb.clone_pair("office").display().to_string();
        sb.state.add_folder(Some(id), folder).unwrap();
    });
    let office = home.settings(|s| s.workspaces[1].id.clone());
    let line = Line::to(&mut host);
    let addr = EndpointAddr::from(SecretKey::generate().public());
    let link = |cx: &mut App| {
        let dial = line.dial();
        let open = move || std::future::ready(dial());
        Remote::connect(addr.id.to_string(), office.clone(), open, cx)
    };

    let mut first = cx.new_app();
    let TestApp { cx: mut app, sb } = open_app_with(&mut first, seed);
    app.update(|_, cx| {
        let remote = link(cx);
        remote::remember_host("Home".into(), addr.clone(), remote, cx);
    });
    in_place(&mut app, "Office", "Open in a new window");
    let window = *all(&mut app).last().unwrap();
    let mut away = VisualTestContext::from_window(window, &app);
    wait_until(&mut away, |w| place(w) == "Office");

    app.click("page.machines");
    app.update(|w, cx| {
        let machine = ElementId::from(("machines.machine", 1usize));
        w.within(machine).click("machine.open", cx);
    });
    assert!(is_active(&mut away));
    assert!(on_page(&mut away, "today") && on_page(&mut app, "machines"));

    let mut windows = [app, away];
    for places in [["Office", "Default"], ["Default", "Office"]] {
        windows[1].update(|w, _| w.activate_window());
        settle(&windows[1]);
        windows[1].cx.quit();
        let mut app = launch(&mut cx.new_app(), &sb, |cx| {
            let _link = link(cx);
            remote::restore_hosts(cx);
        });
        let ids: [_; 2] = all(&mut app).try_into().unwrap();
        windows = ids.map(|id| VisualTestContext::from_window(id, &app));
        for (window, name) in windows.iter_mut().zip(places) {
            wait_until(window, |w| place(w) == name);
        }
    }
}

#[gpui_kit::test]
fn the_tour_and_the_offer_of_an_update_come_in_one_window(cx: &mut TestAppContext) {
    let (mut app, mut other) = two(cx);
    app.cx.cx.update(|cx| {
        detached_app::tour::auto_start(cx);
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
    settle(&app);
    let has = |w: &mut VisualTestContext, id: &'static str| w.find(id).is_some();
    let both = |app: &mut _, other: &mut _, id| [has(app, id), has(other, id)];
    assert_eq!(both(&mut app, &mut other, "tour.card"), [false, true]);
    other.press("escape");
    assert_eq!(both(&mut app, &mut other, "update"), [false, true]);
    app.update(|w, _| w.activate_window());
    settle(&app);
    assert_eq!(both(&mut app, &mut other, "update"), [true, false]);
}
