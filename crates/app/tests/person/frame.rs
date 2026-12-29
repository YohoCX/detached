//! The parts of the window: the menu, the page, and the chat and the panel of a mission.

use std::sync::{Arc, mpsc};
use std::time::Duration;

use detached_app::{actions, keymap, shell};
use detached_core::env::Env;
use detached_core::git::testutil::Sandbox;
use detached_core::settings::Settings;
use detached_core::state::AppState;
use detached_core::{api, sessions};
use gpui_kit::{Pixels, Point, TestAppContext, VisualTestContext, point, px};
use kernel::ui_state;
use kit::frame::{Chrome, set_chrome};

use crate::common::{self, mission::workspace};
use crate::files::{BACK, FORWARD};
use crate::hand::{Look, Person, Place, everywhere};
use crate::past;

everywhere!(a_small_window_shows_the_chat_or_the_panel, |place| {
    let me = &mut Person::at(place, |sb| _ = past::mission(sb, "api"));
    me.sizes(700., 640.);
    me.press("api work");
    // On another machine the chat is still to come.
    me.tries("Show the panel");
    me.sees("notes.txt");
    assert_eq!(me.stands_still().buttons("Hide the panel"), 1);
    me.press("Back to the chat");
    me.sees_no("notes.txt");
    for (name, end) in [("Invoices", "enter"), ("Another", "escape")] {
        me.press_words(["api work", "Invoices"][usize::from(end == "escape")]);
        me.key("secondary-a");
        me.types(name);
        me.key(end);
        me.sees("Invoices");
    }
    me.press("Show the panel");
    me.key("secondary-1");
    me.key("escape");
    me.press_field("Message");
});

everywhere!(the_panel_comes_by_itself_once, |place| {
    let mut tree = None;
    let me = &mut Person::at(place, |sb| {
        let (_, gone) = past::mission(sb, "web");
        std::fs::remove_dir_all(gone).unwrap();
        let api = common::pushed(sb, "api");
        let at = sb.path("trees/api");
        let at_text = at.display().to_string();
        sb.git(&api, &["worktree", "add", "-qb", "retry", &at_text]);
        sessions::adopt(&sb.state, &workspace(sb), "Retry", &[at_text]).unwrap();
        tree = Some(at);
    });
    let tree = tree.unwrap();
    me.goes_to("web work");
    me.sees("Make it again");
    me.goes_to("Retry");
    me.press_field("Message");
    me.types("half a thought");
    assert_eq!(me.stands_still().buttons("Show the panel"), 1);
    me.press_by("api · retry", "More");
    let writes = |file: &str| std::fs::write(tree.join(file), "new").unwrap();
    writes("one.txt");
    me.sees("one.txt");
    me.sees("Archive");
    me.key("escape");
    me.types(", and the rest");
    me.finds_written("half a thought, and the rest");
    me.press("Hide the panel");
    writes("two.txt");
    me.goes_to("web work");
    me.goes_to("Retry");
    me.restarts();
    me.goes_to("Retry");
    me.finds_written("half a thought, and the rest");
    assert_eq!(me.stands_still().buttons("Show the panel"), 1);
    me.press("Show the panel");
    me.sees("two.txt");
});

#[test]
fn a_look_into_the_chat_does_not_keep_the_first_changes_away() {
    let mut tree = None;
    let me = &mut Person::at(Place::Here, |sb| {
        let api = common::pushed(sb, "api");
        let at = sb.path("trees/api");
        let at_text = at.display().to_string();
        sb.git(&api, &["worktree", "add", "-qb", "retry", &at_text]);
        sessions::adopt(&sb.state, &workspace(sb), "Retry", &[at_text]).unwrap();
        tree = Some(at);
    });
    me.goes_to("Retry");
    me.press_field("Message");
    me.press_by("api · retry", "More");
    me.press("Find in the chat");
    me.key("escape");
    std::fs::write(tree.unwrap().join("one.txt"), "new").unwrap();
    me.sees("one.txt");
}

#[test]
fn the_chat_alone_brings_back_only_what_was_there() {
    let me = &mut Person::at(Place::Here, |sb| _ = past::mission(sb, "api"));
    me.goes_to("api work");
    me.shows_the_panel();
    me.press_field("Message");
    me.key("secondary-2");
    me.sees("Show the menu");
    for _ in 0..2 {
        me.orders("Only the chat, and back");
        me.sees("Show the menu");
    }
    me.sizes(860., 640.);
    me.press("Show the menu");
    me.sees("Machines");
    me.orders("Only the chat, and back");
    me.sees_no("Machines");
}

#[test]
fn the_menu_gives_way_and_comes_back() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    let shows = |me: &mut Person, names: [&str; 2], not: [&str; 2]| {
        me.comes_to(&format!("not {names:?} without {not:?}"), |look| {
            let shown = |name: &&str| !look.called(name).is_empty();
            names.iter().all(shown) && !not.iter().any(shown)
        });
    };
    me.press("More");
    me.goes_to("Ports");
    me.press("Less");
    shows(me, ["Ports", "History"], ["Pipelines", "Issues"]);
    me.goes_to("History");
    shows(me, ["History", "Usage"], ["Pipelines", "Ports"]);
    me.press_by("Usage", "More");
    me.menu_of("Ports");
    me.press("Keep in the menu");
    me.press("Less");
    shows(me, ["History", "Ports"], ["Pipelines", "Issues"]);
    me.key(BACK);
    me.sees("Ports");
    me.key("secondary-2");
    me.restarts();
    shows(me, ["Show the menu", "Default"], ["Machines", "Ports"]);
    me.press("Show the menu");
    me.goes_to("History");
    me.sizes(860., 640.);
    shows(me, ["Show the menu", "Default"], ["Machines", "Ports"]);
    me.press("Show the menu");
    me.press("Machines");
    shows(
        me,
        ["Show the menu", "Connect a machine"],
        ["History", "Usage"],
    );
}

#[test]
fn the_chat_and_the_panel_share_the_page_as_one_says() {
    let me = &mut Person::at(Place::Here, |sb| _ = past::mission(sb, "api"));
    let shows = |me: &mut Person, what: [bool; 3]| {
        let words = ["History", "What should we work on in api work?", "Tasks"];
        me.comes_to(&format!("not {what:?} of {words:?}"), |look| {
            words.map(|w| look.times(w) > 0) == what
        });
    };
    me.goes_to("api work");
    me.shows_the_panel();
    shows(me, [true, true, true]);
    me.press("Wide");
    shows(me, [true, false, true]);
    me.press("Back to the chat");
    shows(me, [true, true, true]);
    for (order, what) in [
        ("Panel over the whole window", [false, false, true]),
        ("Only the chat, and back", [false, true, false]),
        ("Show or hide the panel", [true, true, false]),
    ] {
        me.orders(order);
        shows(me, what);
        me.orders(order);
        shows(me, [true, true, true]);
    }
    me.press_tab("Files");
    me.press("notes.txt");
    me.finds_written("As it was");
    // Beside a file the panel is wider, and each keeps the width one gave it.
    let line = |me: &mut Person| me.line("frame").at.center();
    let drags = |me: &mut Person, by: f32| {
        let from = line(me);
        me.drags(from, from + point(px(by), px(0.)));
    };
    let near = |a: Point<Pixels>, b: Point<Pixels>| (a.x - b.x).abs() < px(3.);
    drags(me, 60.);
    let file = line(me);
    me.press("Close notes.txt");
    let list = line(me);
    assert!(list.x > file.x + px(100.), "{list:?} {file:?}");
    drags(me, -50.);
    let list = line(me);
    me.press("notes.txt");
    assert!(near(line(me), file));
    me.restarts();
    me.goes_to("api work");
    assert!(near(line(me), file));
    me.orders("Wider panel");
    assert!(line(me).x < file.x - px(20.));
    me.orders("Narrower panel");
    assert!(near(line(me), file));
    me.press("Close notes.txt");
    assert!(near(line(me), list));
}

#[test]
fn nothing_moves_up_or_down_as_the_parts_come_and_go() {
    let me = &mut Person::at(Place::Here, |sb| _ = past::mission(sb, "api"));
    me.goes_to("api work");
    me.shows_the_panel();
    me.sees("Ready to merge into main");
    let parts = [
        "Default",
        "What should we work on in api work?",
        "Mission",
        "Tasks",
    ];
    let heights = |me: &mut Person| {
        let look = me.stands_still();
        parts.map(|words| {
            let mut all = look.texts.iter();
            let part = all.find(|t| t.visible() && t.text() == words)?;
            Some(part.bounds().center().y)
        })
    };
    for system in [Chrome::Mac, Chrome::Controls, Chrome::None] {
        me.cx.update(|_, cx| set_chrome(Some(system), cx));
        let all = heights(me);
        assert!(all.iter().all(Option::is_some), "{all:?}");
        let stays = |me: &mut Person, what: &str| {
            for ((part, now), was) in parts.iter().zip(heights(me)).zip(all) {
                let same = now.is_none() || now == was;
                assert!(same, "{system:?}, {what}: {part} from {was:?} to {now:?}");
            }
        };
        for order in [
            "Show or hide the menu",
            "Only the chat, and back",
            "Panel over the whole window",
        ] {
            me.orders(order);
            stays(me, order);
            me.orders(order);
        }
        me.cx.update(|w, _| w.toggle_fullscreen());
        stays(me, "full screen");
        me.cx.update(|w, _| w.toggle_fullscreen());
    }
    me.cx.update(|_, cx| set_chrome(None, cx));
}

/// The shell's variables may take seconds to read.
#[test]
fn the_window_stands_before_the_environment_is_read() {
    let sb = Sandbox::new();
    common::repo(&sb, "api");
    let folder = sb.path("repos").display().to_string();
    api::add_folder(&sb.state, None, folder).unwrap();
    let dir = sb.state.config_dir.clone();
    let mine = Env::from_process(None);
    let core = AppState::new(
        dir.clone(),
        Settings::load(&dir),
        mine,
        sb.state.tokens.clone(),
    );
    let core = Arc::new(core);
    let (read, reads) = mpsc::channel();
    let detected = sb.state.env();
    let cx = &mut TestAppContext::single();
    cx.executor().allow_parking();
    let keys = cx.update(|cx| {
        gpui_kit::init(cx);
        actions::init(cx);
        ui_state::install(ui_state::load(&dir).0, cx);
        kernel::init_with_env(
            core.clone(),
            move |_| {
                _ = reads.recv_timeout(Duration::from_secs(10));
                detected
            },
            cx,
        );
        let keys = keymap::load(core.clone(), cx);
        detached_app::register(cx);
        keys
    });
    cx.foreground_executor().block_test(keys);
    let window = cx.update(shell::open).unwrap();
    let cx = &mut VisualTestContext::from_window(window, cx);
    let fetches = |cx: &mut VisualTestContext| Look::of(cx).buttons("New branch from main") == 1;
    assert_eq!(Look::of(cx).buttons("New"), 1);
    assert!(!fetches(cx) && core.env_pending());
    read.send(()).unwrap();
    common::wait_until(cx, fetches);
}

#[test]
fn all_repositories_without_a_chat_hides_the_panel_toggle_and_keeps_the_panel() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    me.key("secondary-1");
    me.sees("All repositories");
    me.sees("Files");
    let look = me.stands_still();
    assert_eq!(look.buttons("Hide the panel"), 0, "{}", look.describe());
    assert_eq!(look.buttons("Show the panel"), 0, "{}", look.describe());

    me.press("Add a tool");
    me.cannot_as("Close", "no chat to show instead");
    me.key("escape");
    me.key("secondary-shift-w");

    me.press_by("All repositories", "More");
    me.press("New chat");
    me.comes_to("panel should stay visible beside the new chat", |l| {
        l.buttons("Hide the panel") == 1
    });
    me.sees("Files");
}

everywhere!(
    back_and_forward_return_between_missions_and_skip_archived,
    |place| {
        let me = &mut Person::at(place, |sb| {
            past::mission(sb, "api");
            past::mission(sb, "web");
            past::mission(sb, "docs");
        });
        me.sees("Nothing needs you");
        me.goes_to("api work");
        me.sees("What should we work on in api work?");
        me.goes_to("web work");
        me.sees("What should we work on in web work?");
        me.goes_to("docs work");
        me.sees("What should we work on in docs work?");

        me.key(BACK);
        me.sees("What should we work on in web work?");
        me.key(BACK);
        me.sees("What should we work on in api work?");
        me.key(BACK);
        me.sees("Nothing needs you");
        me.key(FORWARD);
        me.sees("What should we work on in api work?");
        me.key(FORWARD);
        me.sees("What should we work on in web work?");

        me.menu_of("api work");
        me.press("Archive");
        me.sees("api work is in History");
        me.press("Dismiss");
        me.sees_no("api work");

        me.key(BACK);
        me.sees("Nothing needs you");
    }
);

#[test]
fn choosing_the_already_open_page_hides_the_narrow_menu() {
    let me = &mut Person::at(Place::Here, |sb| {
        past::mission(sb, "api");
        let week = detached_core::backend::Limit {
            name: "Week".into(),
            used: 72.,
            resets: None,
            read_at: detached_core::os::now_ms(),
            of: vec![],
            disabled: false,
        };
        detached_core::limits::record(&sb.state, detached_core::adapters::CLAUDE.id, None, &[week])
            .unwrap();
    });
    me.goes_to("History");
    me.sizes(860., 640.);
    me.sees("Show the menu");

    me.press("Show the menu");
    me.sees("Machines");
    me.press_page("History");
    me.sees_no("Machines");

    me.press("Show the menu");
    me.sees("Machines");
    me.press("Usage");
    me.sees_no("Machines");
    me.press("Show the menu");
    me.sees("Machines");
    me.press("Claude 28% left");
    me.sees_no("Machines");

    me.press("Show the menu");
    me.sees("Machines");
    me.press_page("api work");
    me.sees("What should we work on in api work?");
    me.sees_no("Machines");
    me.press("Show the menu");
    me.sees("Machines");
    me.press_page("api work");
    me.sees_no("Machines");
}
