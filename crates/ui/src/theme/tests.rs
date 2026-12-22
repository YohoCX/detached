use std::sync::Arc;

use gpui_kit::component::Theme as Kit;
use gpui_kit::{Hsla, px, rgba};
use serde_json::Value;

use super::*;

#[test]
fn the_bundled_themes_are_complete_on_their_own() {
    for (name, v) in bundled() {
        for mode in ["light", "dark"] {
            let m = v[mode].as_object().unwrap();
            parse(m).unwrap_or_else(|e| panic!("{name} {mode}: {e}"));
        }
    }
    assert_eq!(bundled().len(), BUNDLED.len());
}

#[test]
fn a_bad_token_says_which_and_why() {
    let v: Value = serde_json::from_str(r##"{"dark": {"fg": "red"}}"##).unwrap();
    let e = pair(&v, bundled()).err().unwrap();
    assert_eq!(e, r#"dark.fg: "red" is not #rrggbb or #rrggbbaa"#);
    let v: Value = serde_json::from_str(r#"{"extends": "Nope"}"#).unwrap();
    assert!(pair(&v, bundled()).is_err());
}

#[test]
fn a_theme_extends_any_bundled_one() {
    for name in bundled().keys() {
        let v = serde_json::json!({"extends": name, "dark": {"accent": "#ff0000"}});
        let (light, dark) = pair(&v, bundled()).unwrap();
        let (base, _) = pair(&bundled()[name.as_str()], bundled()).unwrap();
        assert_eq!(light.accent, base.accent, "{name}");
        assert_eq!(dark.accent, hex("#ff0000").unwrap(), "{name}");
    }
}

#[test]
fn a_theme_extends_a_single_syntax_token() {
    let v = serde_json::json!({
        "extends": "Stillness",
        "dark": {"syntax": {"keyword": "#ff0000"}}
    });
    let (light, dark) = pair(&v, bundled()).unwrap();
    let (base_l, base_d) = pair(&bundled()["Stillness"], bundled()).unwrap();
    assert_eq!(light.syntax, base_l.syntax);
    assert_eq!(dark.syntax.keyword, hex("#ff0000").unwrap());
    assert_eq!(dark.syntax.string, base_d.syntax.string);
}

#[test]
fn a_theme_no_longer_bundled_falls_back_to_the_default() {
    let default = pair(&bundled()[DEFAULT], bundled()).unwrap().0.accent;
    let (_, found) = find(&[], "Classic", None);
    assert_eq!(found.ok().unwrap().light.accent, default);
    for v in [
        serde_json::json!({"extends": "Fleet"}),
        serde_json::json!({}),
    ] {
        assert_eq!(pair(&v, bundled()).unwrap().0.accent, default);
    }
    let own = ThemeSource {
        path: "themes/classic.json".into(),
        own: true,
        text: Ok(r##"{"name": "Classic", "light": {"accent": "#ff0000"}}"##.into()),
    };
    let (_, found) = find(&[own], "Classic", None);
    assert_eq!(found.ok().unwrap().light.accent, hex("#ff0000").unwrap());
}

/// WCAG's contrast ratio of two opaque colors.
fn contrast(a: Hsla, b: Hsla) -> f32 {
    let lum = |c: Hsla| {
        let c = gpui_kit::Rgba::from(c);
        let f = |v: f32| match v <= 0.04045 {
            true => v / 12.92,
            false => ((v + 0.055) / 1.055).powf(2.4),
        };
        0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b)
    };
    let (a, b) = (lum(a), lum(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn hex_of(c: Hsla) -> String {
    let c = gpui_kit::Rgba::from(c);
    let b = |v: f32| (v * 255.).round() as u8;
    format!("#{:02x}{:02x}{:02x}", b(c.r), b(c.g), b(c.b))
}

#[test]
fn the_surfaces_step_apart_from_the_authored_colors() {
    let (light, dark) = pair(&bundled()["Catppuccin"], bundled()).unwrap();
    let surfaces = |t: &Theme| {
        [
            t.window_bg,
            t.panel_bg,
            t.header_bg,
            t.popover_bg,
            t.popover_selected,
            t.panel_edge,
            t.active_bg,
            t.user_bg,
            t.code_block_bg,
        ]
        .map(hex_of)
    };
    assert_eq!(
        surfaces(&light),
        [
            "#d8dce4", "#eff1f5", "#dfe2e9", "#f7f8fa", "#ebe3f9", "#999dad", "#e4ddf4", "#e5dff4",
            "#dfe2ea",
        ]
    );
    assert_eq!(
        surfaces(&dark),
        [
            "#030305", "#1e1e2e", "#2f3042", "#323344", "#3c3b51", "#4d5063", "#3d3752", "#38324c",
            "#0d0d14",
        ]
    );
    let (sl, sd) = pair(&bundled()[DEFAULT], bundled()).unwrap();
    for t in [&sl, &sd] {
        assert_ne!(t.card, t.panel_bg);
        assert_ne!(t.card_hover, t.card);
        assert_ne!(t.card_inset, t.card);
    }
}

#[test]
fn the_focused_tab_outline_contrasts_with_the_tab_and_strip() {
    let (light, dark) = pair(&bundled()[DEFAULT], bundled()).unwrap();
    for (mode, t) in [("light", light), ("dark", dark)] {
        for bg in [t.tab_active, t.panel_bg] {
            let ratio = contrast(t.selected_ring, bg);
            assert!(ratio >= 3., "{mode} focused tab outline is {ratio:.2}:1");
        }
    }
}

#[test]
fn text_keeps_4_5_to_1_on_every_ground_it_sits_on() {
    let black: Hsla = rgba(0x000000ff).into();
    for (name, v) in bundled() {
        let (light, dark) = pair(v, bundled()).unwrap();
        for (mode, t) in [("light", light), ("dark", dark)] {
            let ground = black.blend(t.ground);
            let pb = t.panel_bg;
            let text_grounds = [
                ("window_bg", t.window_bg),
                ("ground", ground),
                ("segment track", t.header_bg.blend(t.hover)),
                ("user_bg", t.user_bg),
                ("code_block_bg", t.code_block_bg),
            ];
            let ink_grounds = [
                ("popup", ground.blend(t.popup)),
                ("popover_bg", t.popover_bg),
                ("popover_selected", t.popover_selected),
                ("menu hover", t.popover_bg.blend(t.hover)),
                ("panel_bg", pb),
                ("header_bg", t.header_bg),
                ("code", pb.blend(t.code)),
                ("card", pb.blend(t.card)),
                ("card_hover", pb.blend(t.card_hover)),
                ("card_inset", pb.blend(t.card_inset)),
                ("input", pb.blend(t.input)),
                ("active_bg", t.active_bg),
                ("selected_inactive", pb.blend(t.selected_inactive)),
            ];
            let mut pairs = vec![
                ("primary_fg", t.primary_fg, "primary", t.primary),
                ("accent_fg", t.accent_fg, "accent", t.accent),
                ("fg", t.fg, "active tab", t.tab_active),
                ("fg", t.fg, "unfocused or hovered tab", t.tab_unfocused),
                (
                    "fg",
                    t.fg,
                    "segment",
                    t.header_bg.blend(t.hover).blend(t.segment_bg),
                ),
            ];
            for (g, bg) in text_grounds.into_iter().chain(ink_grounds) {
                pairs.push(("fg", t.fg, g, bg));
                pairs.push(("muted", t.muted, g, bg));
            }
            let colored = [
                ("accent", t.accent),
                ("hit", t.hit),
                ("error", t.error),
                ("warning", t.warning),
                ("success", t.success),
                ("wait", t.wait),
                ("ready", t.ready),
                ("fail", t.fail),
                ("added", t.added),
                ("modified", t.modified),
                ("deleted", t.deleted),
                ("conflict", t.conflict),
                ("untracked", t.untracked),
            ];
            for (k, c) in colored {
                for (g, bg) in ink_grounds {
                    pairs.push((k, c, g, bg));
                }
            }
            for (k, c, g, bg) in pairs {
                let r = contrast(c, bg);
                assert!(r >= 4.5, "{name} {mode}: {k} on {g} is {r:.2}:1");
            }
        }
    }
}

#[gpui_kit::test]
fn preview_and_reload_drop_previous_tokens_and_sync_syntax(cx: &mut gpui_kit::TestAppContext) {
    cx.update(gpui_kit::init);
    let bases = bundled();
    let make = |kw: &str| {
        let v = serde_json::json!({
            "extends": "Stillness",
            "light": {"syntax": {"keyword": kw}},
            "dark": {"syntax": {"keyword": kw}},
        });
        pair(&v, bases).unwrap()
    };
    let (l1, d1) = make("#112233");
    let (l2, d2) = make("#445566");
    let (l3, d3) = make("#778899");
    let (l4, d4) = make("#aabbcc");

    let w1 = cx.update(|cx| {
        preview(l1, d1, cx);
        let cur = theme(cx);
        let kw = Kit::global(cx)
            .highlight_theme
            .style
            .syntax
            .style("keyword")
            .and_then(|s| s.color)
            .unwrap();
        assert_eq!(hex_of(kw), "#112233");
        Arc::downgrade(&cur)
    });
    assert!(w1.upgrade().is_some());

    let w2 = cx.update(|cx| {
        preview(l2, d2, cx);
        let cur = theme(cx);
        let kw = Kit::global(cx)
            .highlight_theme
            .style
            .syntax
            .style("keyword")
            .and_then(|s| s.color)
            .unwrap();
        assert_eq!(hex_of(kw), "#445566");
        Arc::downgrade(&cur)
    });
    assert!(w1.upgrade().is_none(), "replaced preview must not leak");
    assert!(w2.upgrade().is_some());

    cx.update(clear_preview);
    assert!(w2.upgrade().is_none(), "cleared preview must not leak");

    let w3 = cx.update(|cx| {
        let loaded = Loaded {
            light: l3,
            dark: d3,
            font: None,
            mono: None,
            file: None,
        };
        apply("One".into(), Ok(loaded), cx);
        Arc::downgrade(&theme(cx))
    });
    assert!(w3.upgrade().is_some());

    cx.update(|cx| {
        let loaded = Loaded {
            light: l4,
            dark: d4,
            font: None,
            mono: None,
            file: None,
        };
        apply("Two".into(), Ok(loaded), cx);
    });
    assert!(w3.upgrade().is_none(), "reloaded theme must not leak");
}

#[test]
fn repos_dense_metrics_fit_within_toolbar() {
    assert_eq!(repos::row(), px(24.));
    assert_eq!(repos::toolbar(), px(34.));
    assert!(repos::row() < repos::toolbar());
}

#[gpui_kit::test]
fn the_kit_follows_the_theme_the_mode_and_the_text_size(cx: &mut gpui_kit::TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        init_active(None, cx);
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            Kit::change(mode, None, cx);
            sync_kit(cx);
            let (ours, its) = (theme(cx), ::kit::colors(cx));
            assert_eq!((its.ink, its.sheet), (ours.fg, ours.panel));
        }
        set_text_size(150, cx);
        assert_eq!(px(::kit::theme(cx).text), text::body());
        set_text_size(DEFAULT_TEXT_SIZE, cx);
    });
}
