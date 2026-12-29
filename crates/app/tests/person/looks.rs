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
fn themes_are_walked_with_arrows() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        std::fs::create_dir_all(sb.state.config_dir.join("themes")).unwrap();
        std::fs::write(
            sb.state.config_dir.join("themes/mine.json"),
            r##"{"name": "Mine", "dark": {"primary": "#ff0000"}}"##,
        )
        .unwrap();
    });
    me.key("secondary-,");
    me.sees("Mine");
    me.press("Graphite");
    me.key("down");
    me.comes_to("Down did not move focus to Mine", |l| {
        l.called("Mine").iter().any(|e| e.focused() == Some(true))
    });
    me.key("up");
    me.comes_to("Up did not move focus back to Graphite", |l| {
        l.called("Graphite")
            .iter()
            .any(|e| e.focused() == Some(true))
    });
    me.key("end");
    me.comes_to("End did not move focus to Mine", |l| {
        l.called("Mine").iter().any(|e| e.focused() == Some(true))
    });
    me.key("home");
    me.comes_to("Home did not move focus back to Graphite", |l| {
        l.called("Graphite")
            .iter()
            .any(|e| e.focused() == Some(true))
    });
    me.key("right");
    me.comes_to("Right did not move focus to Fleet", |l| {
        l.called("Fleet").iter().any(|e| e.focused() == Some(true))
    });
    me.key("enter");
    me.comes_to("Enter did not pick Fleet", |l| {
        l.called("Fleet").iter().any(|e| e.checked() == Some(true))
    });
    me.key("tab");
    me.comes_to("Tab stopped on another theme tile", |l| {
        let names = ["Graphite", "Fleet", "Dracula", "Catppuccin", "Mine"];
        names
            .iter()
            .all(|name| !l.called(name).iter().any(|e| e.focused() == Some(true)))
    });
}
