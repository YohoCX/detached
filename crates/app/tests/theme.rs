use crate::common::*;
use detached_app::settings;
use detached_core::settings::Settings;
use gpui_kit::component::Theme as Kit;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{Hsla, TestAppContext, VisualTestContext, WindowAppearance, px, rgb};
use kernel::ground::{Choice, Kind, ground, set_ground};
use ui::{text, theme};

const MINE: &str = "themes/mine.json";

fn mine(accent: &str) -> String {
    format!(
        r#"{{"name": "Mine", "light": {{"accent": "{accent}"}}, "dark": {{"accent": "{accent}"}}}}"#
    )
}

fn accent(cx: &mut VisualTestContext) -> Hsla {
    cx.update(|_, cx| theme::theme(cx).accent)
}

fn red() -> Hsla {
    rgb(0xff0000).into()
}

#[gpui_kit::test]
fn an_edited_theme_shows_and_a_broken_one_keeps_the_last(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let config = &sb.state.config_dir;
        std::fs::create_dir_all(config.join("themes")).unwrap();
        std::fs::write(config.join(MINE), mine("#ff0000")).unwrap();
        let ui = r#"{"theme.name": "Mine", "ground.kind": "none"}"#;
        std::fs::write(config.join("ui.json"), ui).unwrap();
    });
    assert_eq!(accent(cx), red(), "only the accent is its own");
    let default = detached_app::appearance::previews(&cx.sb.state)
        .into_iter()
        .find(|(name, _, _)| name == theme::DEFAULT)
        .unwrap();
    cx.update(|_, cx| {
        let base = if theme::is_dark(cx) {
            &default.2
        } else {
            &default.1
        };
        assert_eq!(theme::theme(cx).muted, base.muted);
    });
    let before = cx.update(|_, cx| std::sync::Arc::downgrade(&theme::theme(cx)));
    cx.update(|_, cx| kernel::invalidate::watch(cx));
    wait_until(cx, |cx| cx.update(|_, cx| kernel::invalidate::watching(cx)));
    let file = cx.sb.state.config_dir.join(MINE);
    std::fs::write(&file, mine("#00ff00")).unwrap();
    let green: Hsla = rgb(0x00ff00).into();
    wait_watched(cx, |cx| accent(cx) == green);
    assert!(
        before.upgrade().is_none(),
        "reloaded theme drops old tokens"
    );

    std::fs::write(&file, "{ not json").unwrap();
    wait_watched(cx, |cx| {
        cx.activity(|s, _| {
            s.message()
                .as_ref()
                .is_some_and(|m| m.text.contains("Theme Mine not loaded"))
        })
    });
    assert_eq!(accent(cx), green);
    let error = cx.update(|_, cx| theme::error(cx)).unwrap();
    assert!(error.contains("themes/mine.json"), "{error}");
}

#[gpui_kit::test]
fn another_theme_is_chosen_and_kept_across_a_restart(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let (names, chosen) = cx.update(|_, cx| theme::names(cx));
    assert_eq!(names, ["Graphite", "Fleet", "Dracula", "Catppuccin"]);
    assert_eq!(chosen, "Graphite");
    let default = accent(cx);
    let fonts = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let k = Kit::global(cx);
            (k.font_family.to_string(), k.mono_font_family.to_string())
        })
    };
    assert_eq!(fonts(cx), ("Inter".into(), "JetBrains Mono".into()));
    cx.update(|_, cx| theme::choose("Catppuccin", cx));
    wait_until(cx, |cx| accent(cx) != default);
    cx.update(|_, cx| kernel::ui_state::flush(cx));
    let ui = std::fs::read_to_string(cx.sb.state.config_dir.join("ui.json")).unwrap();
    assert!(ui.contains(r#""theme.name": "Catppuccin""#), "{ui}");
}

#[gpui_kit::test]
fn the_mode_forces_light_or_dark_and_system_follows_the_window(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let dark = |cx: &mut VisualTestContext| cx.update(|_, cx| theme::is_dark(cx));
    let window = cx.update(|w, _| w.appearance());
    let system = matches!(
        window,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    );
    assert_eq!(dark(cx), system);
    cx.update(|_, cx| settings::open(cx, "appearance"));
    settle(cx);
    for (option, mode) in [(2usize, Some(true)), (1, Some(false)), (0, None)] {
        cx.update(|w, cx| w.within("settings.mode").click(("option", option), cx));
        settle(cx);
        // What the shell runs when the window's appearance changes.
        cx.update(theme::sync);
        let expected = mode.unwrap_or(system);
        assert_eq!(dark(cx), expected, "option {option}");
        let (ours, kit) = cx.update(|_, cx| {
            let (t, k) = (theme::theme(cx), Kit::global(cx));
            (
                [t.window_bg, t.popover_bg, t.active_bg],
                [k.background, k.popover, k.list_active],
            )
        });
        assert_eq!(ours, kit, "the kit's widgets follow");
    }
    cx.update(|_, cx| kernel::ui_state::flush(cx));
    let ui = std::fs::read_to_string(cx.sb.state.config_dir.join("ui.json")).unwrap();
    assert!(ui.contains(r#""theme.mode": "system""#), "{ui}");
}

#[gpui_kit::test]
fn a_chosen_mode_holds_from_the_first_frame(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let ui = sb.state.config_dir.join("ui.json");
        std::fs::write(ui, r#"{"theme.mode": "dark"}"#).unwrap();
    });
    assert!(cx.update(|_, cx| theme::is_dark(cx)));
    assert_eq!(cx.update(|_, cx| theme::mode(cx)), theme::Mode::Dark);
}

#[gpui_kit::test]
fn text_size_persists_and_shortcuts_work_in_an_input(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 140).unwrap();
    });
    assert_eq!(cx.update(|_, _| text::body()), px(13.) * 1.4);
    cx.update(|_, cx| settings::open(cx, "appearance"));
    settle(cx);
    cx.click("text.increase");
    wait_until(cx, |cx| cx.settings(|s| s.text_size()) == 150);
    assert_eq!(cx.find("settings.textSize").unwrap().label(), Some("150%"));
    assert_eq!(Settings::load(&cx.sb.state.config_dir).text_size(), 150);
    cx.update(|w, cx| {
        let kit = Kit::global(cx);
        assert_eq!(text::body(), px(19.5));
        assert_eq!(theme::doc::h1(), px(39.));
        assert_eq!(kit.font_size, px(19.5));
        assert_eq!(kit.mono_font_size, px(19.5));
        assert_eq!(w.rem_size(), px(19.5));
    });
    cx.click("settings.close");
    cx.press("secondary-p");
    cx.press("x");
    for (key, size) in [
        ("secondary-=", 160),
        ("secondary-shift-=", 170),
        ("secondary-+", 180),
        ("secondary-=", 190),
        ("secondary-=", 200),
        ("secondary-=", 200),
        ("secondary-0", 100),
        ("secondary--", 90),
        ("secondary--", 80),
        ("secondary--", 80),
    ] {
        let revision = cx.update(|_, cx| kernel::core(cx).revision());
        cx.press(key);
        wait_until(cx, |cx| {
            cx.update(|_, cx| {
                let snapshot = kernel::settings::Settings::global(cx);
                let snapshot = snapshot.read(cx);
                snapshot.revision() > Some(revision) && snapshot.text_size() == size
            })
        });
    }
    assert_eq!(text_in(cx, "palette.query").unwrap().value(), Some("x"));
}

#[gpui_kit::test]
fn the_ground_shows_through_the_sheets_unless_none_or_kept_from_the_chat(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let sheet = |cx: &mut VisualTestContext| {
        settle(cx);
        cx.update(|_, cx| theme::theme(cx).panel_bg.a)
    };
    assert_eq!(sheet(cx), 0., "Depth is there from the start");
    for (kind, behind_chat, solid) in [
        (Kind::Snow, false, 1.),
        (Kind::Snow, true, 0.),
        (Kind::None, true, 1.),
    ] {
        cx.update(|_, cx| {
            let was = ground(cx);
            set_ground(
                Choice {
                    kind,
                    behind_chat,
                    ..was
                },
                cx,
            )
        });
        assert_eq!(sheet(cx), solid, "{kind:?}, behind the chat {behind_chat}");
    }
}

#[gpui_kit::test]
fn opening_the_themes_folder_seeds_a_copy_to_edit(_cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    detached_app::appearance::seed(dir.path()).unwrap();
    let text = std::fs::read_to_string(dir.path().join("my-theme.json")).unwrap();
    let seeded: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(seeded["name"], "My theme");
    assert_eq!(seeded["extends"], "Graphite");
    std::fs::write(dir.path().join("my-theme.json"), "{}").unwrap();
    detached_app::appearance::seed(dir.path()).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("my-theme.json")).unwrap(),
        "{}"
    );
}

#[gpui_kit::test]
fn scaled_layout_tokens_and_settings_controls_hold_at_130_percent(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
    });
    cx.update(|_, _| {
        assert_eq!(theme::rail::time(), px(34.) * 1.3);
        assert_eq!(theme::chat::inline(), px(420.) * 1.3);
        assert_eq!(theme::chat::week(), px(500.) * 1.3);
        assert_eq!(theme::chat::five_hour(), px(600.) * 1.3);
        assert_eq!(theme::chat::menu(), px(280.) * 1.3);
        assert_eq!(theme::control::signal_pill_max(), px(220.) * 1.3);
        assert_eq!(theme::control::machine_pill_max(), px(160.) * 1.3);
        assert_eq!(theme::control::menu_hint_max(), px(160.) * 1.3);
        assert_eq!(theme::control::tag_max(), px(160.) * 1.3);
        assert_eq!(theme::quota::inline_metric(), px(72.) * 1.3);
    });
    cx.simulate_resize(gpui_kit::size(px(900.), px(640.)));
    cx.update(|_, cx| settings::open(cx, "appearance"));
    settle(cx);
    let page = cx.find("settings.appearance").unwrap().bounds();
    let opts = |cx: &mut VisualTestContext| {
        cx.update(|w, _| {
            [0usize, 1, 2].map(|i| w.within("settings.mode").find(("option", i)).bounds())
        })
    };
    let [opt0, opt1, opt2] = opts(cx);
    assert_eq!(
        opt0.top(),
        opt1.top(),
        "segmented options stay on one row at 130%"
    );
    assert_eq!(
        opt0.top(),
        opt2.top(),
        "segmented options stay on one row at 130%"
    );
    assert_eq!(
        opt0.size.height, opt2.size.height,
        "uniform segment height at 130%"
    );
    assert!(
        opt2.right() <= page.right() + px(1.),
        "segmented options fit inside settings page at 130%: {opt2:?} vs {page:?}"
    );
    cx.update(|w, cx| w.within("settings.mode").click(("option", 2usize), cx));
    settle(cx);
    let [after0, _, after2] = opts(cx);
    assert_eq!(
        after0.top(),
        opt0.top(),
        "switching mode does not shift row"
    );
    assert_eq!(
        after2.size.height, opt2.size.height,
        "switching segmented option does not change height"
    );
}
