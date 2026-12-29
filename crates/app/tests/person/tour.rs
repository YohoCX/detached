//! The welcome tour over the real window.

use detached_core::adapters::{BLOCK, CLAUDE, Config, PROVIDERS};
use detached_core::api;
use gpui_kit::{Bounds, px, size};

use crate::common::{self, Drive as _};
use crate::hand::{Person, Place};

/// The clear part holds the button `name`, and the card stands beside it in the window.
fn points_at(me: &mut Person, name: &str) {
    let look = me.stands_still();
    let [card, clear] = ["tour.card", "tour.highlight"].map(|id| me.cx.find(id).unwrap().bounds());
    let button = look.called(name)[0].bounds();
    let window = me.cx.update(|w, _| w.viewport_size());
    let window = Bounds::new(Default::default(), window);
    assert!(button.is_contained_within(&clear), "{name}: {clear:?}");
    assert!(card.is_contained_within(&window), "{name}: {card:?}");
    assert!(!card.intersects(&clear), "{name}: {card:?} {clear:?}");
}

#[test]
fn the_tour_points_at_what_it_speaks_of_in_any_window() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    me.goes_to("Machines");
    me.press("Hide the menu");
    me.opens_settings("General", "Updates");
    me.press("What is new");
    let notes = concat!("/releases/tag/v", env!("CARGO_PKG_VERSION"));
    assert!(me.cx.opened_url().unwrap().ends_with(notes));
    me.press("Show the tour");
    let steps = [
        ("Start a mission", "New"),
        ("Home", "Home"),
        ("One search", "Search or run a command"),
        ("Workspaces", "Default"),
        ("Settings", "Settings"),
    ];
    for (step, (title, button)) in steps.into_iter().enumerate() {
        me.sees(&format!("{} of 5", step + 1));
        me.sees(title);
        for (width, height) in [(1280., 800.), (800., 600.), (1280., 800.)] {
            me.sizes(width, height);
            points_at(me, button);
        }
        me.key(["right", "enter"][step % 2]);
    }
    me.sees_no("5 of 5");
    me.sees("Connect a machine");
    me.sees("Show the menu");
}

#[test]
fn the_first_start_ends_with_a_tour_that_does_not_come_again() {
    let me = &mut Person::at(Place::Here, |sb| {
        let id = api::get_settings(&sb.state).workspaces[0].id.clone();
        api::remove_workspace(&sb.state, id).unwrap();
    });
    let begins = |me: &mut Person| me.cx.cx.update(detached_app::today::welcome);
    begins(me);
    me.sees("It starts with one repository, or a machine that has some");
    me.cannot("Start");
    // It has the window to itself.
    assert_eq!(me.stands_still().buttons("Hide the menu"), 0);
    me.press_by("An agent", "Add");
    me.press("Choose…");
    let api = common::repo(&me.sb, "api");
    me.cx.simulate_path_prompt_response(|_| Some(vec![api]));
    me.press("Add 1");
    me.press("Start");
    me.press("Next");
    me.sees("2 of 5");
    me.key("left");
    me.sees("1 of 5");
    me.press("Skip tour");
    me.sees("Nothing needs you");
    me.restarts();
    begins(me);
    me.sees("Nothing needs you");
    assert_eq!(me.stands_still().times("Start a mission"), 0);
}

#[test]
fn empty_folder_unusable_agent_and_read_only_repos_tell_the_truth() {
    let me = &mut Person::at(Place::Here, |sb| {
        let broken = sb.path("broken-cli");
        std::fs::write(&broken, "").unwrap();
        let mut config = Config {
            cli: PROVIDERS
                .map(|p| (p.id.into(), "/nowhere/agent".into()))
                .into(),
            ..Config::default()
        };
        config
            .cli
            .insert(CLAUDE.id.into(), broken.display().to_string());
        sb.state.set_block(BLOCK, config).unwrap();
    });
    me.cx.cx.update(detached_app::today::welcome);
    me.sees("It starts with one repository, or a machine that has some");
    me.sees("None here yet");
    me.cannot("Start");
    let look = me.stands_still();
    assert_eq!(look.times("1 repository here"), 0, "{}", look.describe());
    assert_eq!(look.times("can work here"), 0, "{}", look.describe());

    let extra = me.sb.path("extra/api");
    std::fs::create_dir_all(&extra).unwrap();
    me.sb.git(&extra, &["init", "-q"]);
    me.sb.commit(&extra, "README.md", "hi\n", "Initial");

    me.press_by("An agent", "Add");
    me.press("Choose…");
    me.cx.simulate_path_prompt_response(|_| Some(vec![extra]));
    me.press("Read only");
    me.press("Add 1");
    me.sees("1 repository here");
    me.press("Start");
    me.press("Skip tour");
    me.sees("All repositories are read only");
    me.sees("No agent here yet");
    let look = me.stands_still();
    assert_eq!(look.buttons("Add a repository"), 0, "{}", look.describe());
}

#[test]
fn global_shortcuts_do_not_open_overlays_behind_the_tour() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    me.cx.update(detached_app::tour::start_welcome);
    me.sees("1 of 5");
    for key in [
        "secondary-k",
        "secondary-,",
        "secondary-p",
        "secondary-/",
        "?",
        "secondary-2",
    ] {
        me.key(key);
    }
    me.taps_shift_twice();
    me.sees("1 of 5");
    me.sees("Start a mission");

    me.key("escape");
    me.sees_no("1 of 5");
    let look = me.stands_still();
    for trapped in [
        "Appearance",
        "Keyboard shortcuts",
        "No recent files",
        "Find a mission",
    ] {
        assert_eq!(
            look.times(trapped),
            0,
            "{trapped} opened behind the tour{}",
            look.describe()
        );
    }
    assert_eq!(look.buttons("Hide the menu"), 1, "{}", look.describe());
}

#[test]
fn narrowing_during_a_tour_keeps_the_saved_menu_state_and_background_tour_keeps_settings() {
    let me = &mut Person::at(Place::Here, crate::windows::three);
    me.press("Hide the menu");
    me.sees("Show the menu");
    me.cx.update(detached_app::tour::start_welcome);
    me.sees("1 of 5");
    me.sizes(800., 600.);
    me.press("Skip tour");
    me.sees_no("1 of 5");
    me.sizes(1280., 800.);
    me.sees("Show the menu");

    me.press("Show the menu");
    me.sees("Hide the menu");
    me.sizes(800., 600.);
    me.cx.update(detached_app::tour::start_welcome);
    me.sees("1 of 5");
    me.sizes(1280., 800.);
    me.press("Skip tour");
    me.sees_no("1 of 5");
    me.sees("Hide the menu");

    me.key("secondary-shift-n");
    me.is_taken_to("Other");
    me.cx.update(detached_app::tour::start_welcome);
    me.sees("1 of 5");
    let mut other = me.cx.clone();

    me.goes_to_the_window_of("Default");
    me.key("secondary-,");
    me.sees("Appearance");

    other.simulate_resize(size(px(800.), px(600.)));
    other.update(|window, cx| {
        cx.at_window(None, |cx| detached_app::tour::over_the_page(window, cx));
    });
    common::settle(&me.cx);
    me.sees("Appearance");
}

#[test]
fn cancelling_add_on_first_start_or_home_does_not_yank_back_later() {
    let me = &mut Person::at(Place::Here, |sb| {
        let id = api::get_settings(&sb.state).workspaces[0].id.clone();
        api::remove_workspace(&sb.state, id).unwrap();
    });
    me.cx.cx.update(detached_app::today::welcome);
    me.sees("What Detached works with");
    me.press_by("An agent", "Add");
    me.sees("Add repositories");
    me.key("escape");
    me.sees_no("Add repositories");

    // Adding a repository later must stay on Repositories, not jump back to First start.
    let api_repo = common::repo(&me.sb, "api");
    me.press("Add");
    me.press("Choose…");
    me.picks_file(api_repo);
    me.press("Add 1");
    me.sees("api");
    let look = me.stands_still();
    assert_eq!(
        look.times("What Detached works with"),
        0,
        "{}",
        look.describe()
    );

    // Same from Home's Add a repository in an empty workspace.
    me.key("secondary-o");
    me.press_line("New workspace");
    me.types("Empty");
    me.key("enter");
    me.sees("Add a repository");
    me.press("Add a repository");
    me.sees("Add repositories");
    me.key("escape");
    me.sees_no("Add repositories");

    let web_repo = common::repo(&me.sb, "web");
    me.press("Add");
    me.press("Choose…");
    me.picks_file(web_repo);
    me.press("Add 1");
    me.sees("web");
    let look = me.stands_still();
    assert_eq!(look.times("Nothing needs you"), 0, "{}", look.describe());
}
