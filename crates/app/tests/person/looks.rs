//! How the app looks: its theme, the size of its text and what lies behind it.

use gpui_kit::{PinchEvent, TouchPhase, rgb};
use kit::theme::Colors;

use crate::common;
use crate::hand::{Person, Place};

fn colors(me: &mut Person) -> Colors {
    me.cx.update(|_, cx| kit::colors(cx))
}

fn repository() -> Person {
    Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"))
}

#[test]
fn a_theme_and_a_mode_hold_from_the_first_look_after_a_restart() {
    let me = &mut repository();
    me.key("secondary-,");
    let first = colors(me);
    me.press("Light");
    me.has_set("Mode", "Light");
    assert!(!colors(me).dark());
    me.press("Dark");
    me.has_set("Mode", "Dark");
    let plain = colors(me);
    me.press("Dracula");
    me.comes_to("the theme is not picked", |l| {
        l.called("Dracula")[0].checked() == Some(true)
    });
    let chosen = colors(me);
    assert!(chosen.dark() && chosen.pri != plain.pri);
    let next = me.closes();
    me.opens_and(next, |cx| {
        assert!(cx.update(|_, cx| kit::colors(cx) == chosen));
    });
    me.key("secondary-,");
    me.press("System");
    me.has_set("Mode", "System");
    assert_eq!(colors(me).dark(), first.dark());
}

#[test]
fn an_edited_theme_shows_at_once_and_a_broken_one_keeps_the_last() {
    let mine = |color: &str| {
        format!(
            r#"{{"name": "Mine", "light": {{"primary": "{color}"}}, "dark": {{"primary": "{color}"}}}}"#
        )
    };
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        std::fs::create_dir_all(sb.state.config_dir.join("themes")).unwrap();
        std::fs::write(
            sb.state.config_dir.join("themes/mine.json"),
            mine("#ff0000"),
        )
        .unwrap();
    });
    let file = me.sb.state.config_dir.join("themes/mine.json");
    me.key("secondary-,");
    let first = colors(me);
    me.press("Mine");
    let shown = |me: &mut Person, color: u32| {
        let cx = me.cx.clone();
        let is = move || cx.read(|cx| kit::colors(cx).pri) == rgb(color).into();
        me.comes_to("the theme does not show", |_| is());
    };
    shown(me, 0xff0000);
    assert_eq!(colors(me).t2, first.t2);
    std::fs::write(&file, mine("#00ff00")).unwrap();
    shown(me, 0x00ff00);
    std::fs::write(&file, "{ not json").unwrap();
    me.sees("Theme Mine not loaded, keeping the last one");
    me.sees("themes/mine.json");
    shown(me, 0x00ff00);
    me.press("Open themes folder");
    me.finder_shows("themes");
}

#[test]
fn a_broken_theme_still_lets_one_switch_to_another() {
    let mine =
        r##"{"name": "Mine", "light": {"primary": "#ff0000"}, "dark": {"primary": "#ff0000"}}"##;
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        std::fs::create_dir_all(sb.state.config_dir.join("themes")).unwrap();
        std::fs::write(sb.state.config_dir.join("themes/mine.json"), mine).unwrap();
    });
    let file = me.sb.state.config_dir.join("themes/mine.json");
    me.key("secondary-,");
    me.press("Mine");
    let cx = me.cx.clone();
    me.comes_to("Mine did not show", |_| {
        cx.read(|cx| kit::colors(cx).pri) == rgb(0xff0000).into()
    });
    std::fs::write(&file, "{ not json").unwrap();
    me.sees("Theme Mine not loaded, keeping the last one");
    me.press("Graphite");
    me.comes_to("Graphite did not show", |l| {
        l.called("Graphite").first().and_then(|e| e.checked()) == Some(true)
            && cx.read(|cx| kit::colors(cx).pri) != rgb(0xff0000).into()
    });
}

#[test]
fn the_text_grows_and_shrinks_by_keys_where_one_writes() {
    let me = &mut repository();
    me.press("Search or run a command");
    me.types("pay");
    let whole = me.cx.update(|w, _| w.rem_size());
    let size = |me: &mut Person, percent: f32| {
        let cx = me.cx.clone();
        let is = move || cx.clone().update(|w, _| w.rem_size()) == whole * (percent / 100.);
        me.comes_to(&format!("the text is not {percent}%"), |_| is());
    };
    for (key, percent) in [
        ("secondary-=", 110.),
        ("secondary-shift-=", 120.),
        ("secondary-+", 130.),
        ("secondary--", 120.),
    ] {
        me.key(key);
        size(me, percent);
    }
    me.finds_written("pay");
    me.restarts();
    size(me, 120.);
    me.key("secondary-,");
    me.has_set("Text size", "120%");
    me.press("Reset");
    me.has_set("Text size", "100%");
    size(me, 100.);
}

/// Two fingers part or meet over the window; `more` tells whether they go on.
fn pinches(me: &mut Person, delta: f32, more: bool) {
    let phase = if more {
        TouchPhase::Moved
    } else {
        TouchPhase::Ended
    };
    me.cx.simulate_event(PinchEvent {
        delta,
        phase,
        ..Default::default()
    });
}

#[test]
fn a_pinch_enlarges_the_picture_or_the_text() {
    let me = &mut repository();
    let by = |me: &mut Person| me.cx.update(|w, _| w.magnification().0);
    pinches(me, 1., true);
    assert!(by(me) > 1.9);
    me.press("Hide the menu");
    me.key("secondary-0");
    me.sees("Show the menu");
    assert_eq!(by(me), 1.);
    me.key("secondary-,");
    pinches(me, 1., true);
    me.press("Change the text size");
    assert_eq!(by(me), 1.);
    for _ in 0..20 {
        pinches(me, 0.01, true);
    }
    me.has_set("Text size", "120%");
    pinches(me, 0., false);
    for _ in 0..9 {
        pinches(me, 0.5, true);
    }
    me.has_set("Text size", "200%");
    // The fingers go without a word of it.
    me.waits(1);
    me.restarts();
    me.key("secondary-,");
    me.has_set("Text size", "200%");
    me.has_set("Pinch", "Change the text size");
}

#[test]
fn what_lies_behind_is_chosen_at_the_foot_of_the_menu() {
    let me = &mut repository();
    me.press("Background");
    me.press("Snow");
    me.key("escape");
    me.restarts();
    me.key("secondary-,");
    me.comes_to("the snow is gone", |l| {
        l.called("Snow").iter().any(|e| e.checked() == Some(true))
    });
}

#[test]
fn an_own_or_plugin_theme_holds_from_the_first_look_after_a_restart() {
    let theme = |name: &str, color: &str| {
        format!(
            r#"{{"name": "{name}", "light": {{"primary": "{color}"}}, "dark": {{"primary": "{color}"}}}}"#
        )
    };
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        let themes = sb.state.config_dir.join("themes");
        std::fs::create_dir_all(&themes).unwrap();
        std::fs::write(themes.join("mine.json"), theme("Mine", "#ff0000")).unwrap();
        let dir = sb.path("meadow");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("plugin.toml"),
            "detached = 2\nid = \"meadow\"\nname = \"Meadow\"\nthemes = [\"meadow.json\"]\n",
        )
        .unwrap();
        std::fs::write(dir.join("meadow.json"), theme("Meadow", "#00aa00")).unwrap();
        let p = detached_core::plugins::install(
            &sb.state,
            &dir,
            &detached_core::plugins::Scope::Global,
        )
        .unwrap();
        detached_core::plugins::accept(&sb.state, &p).unwrap();
        detached_core::plugins::set_on(&sb.state, &p, true).unwrap();
    });
    for (name, color) in [("Mine", 0xff0000), ("Meadow", 0x00aa00)] {
        me.key("secondary-,");
        me.press(name);
        let cx = me.cx.clone();
        me.comes_to(&format!("{name} did not show"), |_| {
            cx.read(|cx| kit::colors(cx).pri) == rgb(color).into()
        });
        let chosen = colors(me);
        let next = me.closes();
        me.opens_and(next, |cx| {
            assert_eq!(cx.update(|_, cx| kit::colors(cx)), chosen, "{name}");
        });
    }
}

#[test]
fn reset_beside_text_size_and_zero_in_a_terminal_act_on_the_right_zoom() {
    let me = &mut repository();
    let by = |me: &mut Person| me.cx.update(|w, _| w.magnification().0);
    me.key("secondary-=");
    me.key("secondary-,");
    me.has_set("Text size", "110%");
    pinches(me, 1., true);
    assert!(by(me) > 1.9);
    me.press("Reset");
    assert!(by(me) > 1.9);
    me.has_set("Text size", "100%");
    me.key("secondary-0");
    assert_eq!(by(me), 1.);
    me.key("escape");
    me.press("Terminal");
    me.sees("Close api");
    pinches(me, 1., true);
    assert!(by(me) > 1.9);
    me.key("secondary-0");
    assert_eq!(by(me), 1.);
}

#[test]
fn themes_are_walked_with_arrows() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        let themes = sb.state.config_dir.join("themes");
        std::fs::create_dir_all(&themes).unwrap();
        let mine = r##"{"name": "Mine", "dark": {"primary": "#ff0000"}}"##;
        std::fs::write(themes.join("mine.json"), mine).unwrap();
    });
    me.key("secondary-,");
    me.sees("Mine");
    me.press("Graphite");
    for (key, name) in [("down", "Mine"), ("up", "Graphite"), ("right", "Fleet")] {
        me.key(key);
        me.stands_at(name);
    }
    me.key("enter");
    me.comes_to("Enter did not pick Fleet", |l| {
        l.called("Fleet").iter().any(|e| e.checked() == Some(true))
    });
    me.key("tab");
    me.comes_to("Tab stops at another theme", |l| {
        let mut names = ["Graphite", "Fleet", "Dracula", "Catppuccin", "Mine"].iter();
        !names.any(|name| l.has_keyboard(name))
    });
}

#[test]
fn a_broken_own_theme_tells_its_fault_after_a_restart() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        let themes = sb.state.config_dir.join("themes");
        std::fs::create_dir_all(&themes).unwrap();
        let theme = r##"{"name": "My theme", "light": {"primary": "#ff0000"}, "dark": {"primary": "#ff0000"}}"##;
        std::fs::write(themes.join("my-theme.json"), theme).unwrap();
    });
    let file = me.sb.state.config_dir.join("themes/my-theme.json");
    me.key("secondary-,");
    me.press("My theme");
    let cx = me.cx.clone();
    me.comes_to("the theme does not show", |_| {
        cx.read(|cx| kit::colors(cx).pri) == rgb(0xff0000).into()
    });
    let next = me.closes();
    std::fs::write(&file, r#"{ "name": "My theme", }"#).unwrap();
    me.opens(next);
    me.sees("Theme My theme not loaded");
    let look = me.stands_still();
    assert!(look.says("themes/my-theme.json"), "{}", look.describe());
    assert!(!look.says("there is no theme named"), "{}", look.describe());
}

#[test]
fn a_failed_background_picture_is_retried_when_chosen_again() {
    const PNG_1X1: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    let me = &mut repository();
    let pic = me.sb.path("wall.png");
    std::fs::write(&pic, "not a picture").unwrap();
    me.key("secondary-,");
    me.press("Your picture");
    me.picks_file(pic.clone());
    me.sees("Could not show wall.png");
    me.press("Dismiss");
    me.sees_no("Could not show wall.png");

    me.press("Your picture");
    me.picks_file(pic.clone());
    me.sees("Could not show wall.png");
    me.press("Dismiss");
    me.sees_no("Could not show wall.png");

    std::fs::write(&pic, PNG_1X1).unwrap();
    me.press("Your picture");
    me.picks_file(pic);
    me.stands_still();
    me.sees_no("Could not show wall.png");
}

#[test]
fn snow_is_offered_once_around_new_year_without_turning_on_by_itself() {
    let dec_25 = (-15..=15)
        .map(|h| 1_798_200_000 + h * 3600)
        .find(|&t| {
            let tm = detached_core::os::local(t);
            tm.tm_mon == 11 && tm.tm_mday == 25 && tm.tm_hour == 12
        })
        .unwrap();
    let set_day = |me: &mut Person, offset: i64| {
        let ms = (dec_25 + offset * 86_400) as u64 * 1000;
        me.cx.update(|_, cx| kernel::clock::set(cx, ms));
    };

    let me = &mut repository();
    for offset in [-1, 14] {
        set_day(me, offset);
        me.press("Background");
        me.sees("Depth");
        assert_eq!(me.stands_still().buttons("Try Snow"), 0);
        me.key("escape");
    }
    set_day(me, 0);
    me.press("Background");
    me.sees("Try Snow for the New Year?");
    me.comes_to("Snow turned on by itself", |l| {
        l.called("Depth").iter().any(|e| e.checked() == Some(true))
    });
    me.press("Not now");
    me.sees_no("Try Snow for the New Year?");
    me.key("escape");
    me.restarts();
    set_day(me, 13);
    me.press("Background");
    me.sees("Depth");
    assert_eq!(me.stands_still().buttons("Try Snow"), 0);
    me.key("escape");

    let me = &mut repository();
    set_day(me, 7);
    me.press("Background");
    me.sees("Try Snow for the New Year?");
    me.press("Try Snow");
    me.sees_no("Try Snow for the New Year?");
    me.comes_to("Snow was not turned on", |l| {
        l.called("Snow").iter().any(|e| e.checked() == Some(true))
    });
    me.key("escape");
    me.restarts();
    set_day(me, 13);
    me.press("Background");
    me.comes_to("Snow did not hold after restart", |l| {
        l.called("Snow").iter().any(|e| e.checked() == Some(true))
    });
    assert_eq!(me.stands_still().buttons("Try Snow"), 0);
    me.press("Aurora");
    assert_eq!(me.stands_still().buttons("Try Snow"), 0);
}
