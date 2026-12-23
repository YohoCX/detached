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
        "extends": "Graphite",
        "dark": {"syntax": {"keyword": "#ff0000"}}
    });
    let (light, dark) = pair(&v, bundled()).unwrap();
    let (base_l, base_d) = pair(&bundled()["Graphite"], bundled()).unwrap();
    assert_eq!(light.syntax, base_l.syntax);
    assert_eq!(dark.syntax.keyword, hex("#ff0000").unwrap());
    assert_eq!(dark.syntax.string, base_d.syntax.string);
}

#[test]
fn a_theme_no_longer_bundled_opens_as_the_default() {
    let default = pair(&bundled()[DEFAULT], bundled()).unwrap().0.accent;
    for name in ["Stillness", "Slate", "Indigo", "Classic"] {
        let (_, found) = find(&[], name, None);
        assert_eq!(found.ok().unwrap().light.accent, default, "{name}");
        let v = serde_json::json!({"extends": name});
        assert_eq!(pair(&v, bundled()).unwrap().0.accent, default, "{name}");
    }
    let (_, fleet) = find(&[], "Fleet", None);
    assert_ne!(fleet.ok().unwrap().light.accent, default);
    let own = ThemeSource {
        path: "themes/classic.json".into(),
        own: true,
        text: Ok(r##"{"name": "Classic", "light": {"accent": "#ff0000"}}"##.into()),
    };
    let (_, found) = find(&[own], "Classic", None);
    assert_eq!(found.ok().unwrap().light.accent, hex("#ff0000").unwrap());
}

#[test]
fn a_file_without_the_newer_tokens_keeps_its_own_colors_in_their_place() {
    let v = serde_json::json!({
        "light": {"muted": "#112233", "card": "#445566", "bubble": "#778899"}
    });
    let (light, dark) = pair(&v, bundled()).unwrap();
    assert_eq!(light.faint, hex("#112233").unwrap());
    assert_eq!(light.lift, hex("#445566").unwrap());
    assert_eq!(light.user_bg, hex("#778899").unwrap());
    let base = pair(&bundled()[DEFAULT], bundled()).unwrap().1;
    assert_eq!((dark.faint, dark.lift), (base.faint, base.lift));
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
fn the_default_theme_has_the_approved_colors() {
    let (light, dark) = pair(&bundled()[DEFAULT], bundled()).unwrap();
    let shown =
        |t: &Theme| [t.window_bg, t.panel_bg, t.header_bg, t.user_bg, t.primary].map(hex_of);
    assert_eq!(
        shown(&light),
        ["#f3f3f4", "#ffffff", "#f7f7f8", "#f1f1f2", "#1b1b1e"]
    );
    assert_eq!(
        shown(&dark),
        ["#0a0a0b", "#121214", "#17171a", "#1d1d20", "#ededef"]
    );
}

/// The brightest and the darkest place of each ground, under the panel's mist.
fn grounds(dark: bool) -> impl Iterator<Item = (&'static str, Hsla)> {
    let (mist, seen) = if dark {
        (
            0x121419a8,
            [0x0a1216, 0x335d7d, 0x2b6f98, 0xa0563f, 0x33506f],
        )
    } else {
        (
            0xffffffcc,
            [0xa9cde8, 0xa4e0c9, 0xffb58d, 0xaec4d8, 0xffffff],
        )
    };
    seen.into_iter().map(move |n| {
        let ground: Hsla = gpui_kit::rgb(n).into();
        ("a ground", ground.blend(rgba(mist).into()))
    })
}

#[test]
fn text_keeps_4_5_to_1_on_all_it_stands_on() {
    for (name, v) in bundled() {
        let (light, dark) = pair(v, bundled()).unwrap();
        for (dark, t) in [(false, light), (true, dark)] {
            let over = t.clone().over_ground(dark);
            let mut sheets: Vec<_> = grounds(dark).map(|g| (&over, g)).collect();
            sheets.push((&t, ("the sheet", t.panel_bg)));
            for (t, (what, sheet)) in sheets {
                readable(&format!("{name}, dark {dark}, on {what}"), t, sheet);
            }
        }
    }
}

fn readable(place: &str, t: &Theme, sheet: Hsla) {
    let on = |s: Hsla| sheet.blend(s);
    let quiet = [
        ("the sheet", sheet),
        ("popover", t.popover_bg),
        ("code", on(t.code)),
        ("card", on(t.card)),
        ("hover", on(t.hover)),
        ("lift", on(t.lift)),
        ("input", on(t.input)),
    ];
    let loud = [
        ("window", t.window_bg),
        ("selected", on(t.selected)),
        ("selected popover row", t.popover_selected),
        ("bubble", on(t.bubble)),
        ("tag", on(t.tag)),
        ("lift_hover", on(t.lift_hover)),
        ("card_hover", on(t.card_hover)),
    ];
    let colored = [
        ("accent", t.accent),
        ("hit", t.hit),
        ("error", t.error),
        ("warning", t.warning),
        ("success", t.success),
        ("wait", t.wait),
        ("run", t.run),
        ("ready", t.ready),
        ("fail", t.fail),
        ("added", t.added),
        ("modified", t.modified),
        ("deleted", t.deleted),
        ("conflict", t.conflict),
        ("untracked", t.untracked),
    ];
    let inks = [("fg", t.fg), ("muted", t.muted)];
    let code = t.syntax;
    let mut pairs = vec![
        ("primary_fg", t.primary_fg, "primary", t.primary),
        ("primary_fg", t.primary_fg, "primary_hover", t.primary_hover),
        ("accent_fg", t.accent_fg, "accent", t.accent),
        ("faint", t.faint, "the sheet", sheet),
    ];
    for (what, bg) in quiet.into_iter().chain(loud) {
        pairs.extend(inks.map(|(k, c)| (k, c, what, bg)));
    }
    // At the corners of a ground colored words stand on the sheet, not on a fill.
    let under = if t.panel_bg.a < 1. { 3 } else { quiet.len() };
    for &(what, bg) in &quiet[..under] {
        pairs.extend(colored.map(|(k, c)| (k, c, what, bg)));
    }
    for ink in [
        code.keyword,
        code.string,
        code.type_,
        code.function,
        code.number,
        code.constant,
    ] {
        pairs.push(("syntax", ink, "code", on(t.code)));
    }
    let bad: Vec<_> = pairs
        .into_iter()
        .map(|(k, c, what, bg)| (k, what, contrast(c, bg)))
        .filter(|(.., r)| *r < 4.5)
        .collect();
    assert!(bad.is_empty(), "{place}: {bad:?}");
}

#[test]
fn the_focus_ring_stands_out_on_a_sheet_and_a_picked_row() {
    for (name, v) in bundled() {
        let (light, dark) = pair(v, bundled()).unwrap();
        for t in [light, dark] {
            for bg in [t.panel_bg, t.panel_bg.blend(t.selected)] {
                let ratio = contrast(bg.blend(t.selected_ring), bg);
                assert!(ratio >= 3., "{name}: {ratio:.2}:1");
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
            "extends": "Graphite",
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
    assert_eq!(repos::row(), px(28.));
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
            assert_eq!((its.t1, its.pane), (ours.fg, ours.panel));
            let its = ::kit::theme(cx);
            assert_eq!((its.ansi, its.lanes), (ours.ansi, ours.lanes));
        }
        set_text_size(150, cx);
        assert_eq!(px(::kit::theme(cx).text), text::body());
        set_text_size(DEFAULT_TEXT_SIZE, cx);
    });
}

/// A theme file keeps a strength in 1/255, which the kit gives in percent.
#[test]
fn the_bundled_themes_are_the_kits_own() {
    let near = |a: Hsla, b: Hsla| {
        let (a, b) = (gpui_kit::Rgba::from(a), gpui_kit::Rgba::from(b));
        [(a.r, b.r), (a.g, b.g), (a.b, b.b), (a.a, b.a)]
            .iter()
            .all(|(x, y)| (x - y).abs() < 0.004)
    };
    assert_eq!(::kit::theme::names().collect::<Vec<_>>(), bundled_names());
    for name in bundled_names() {
        let own = load_bundled(name).unwrap();
        for (t, dark) in [(own.light, false), (own.dark, true)] {
            let (ours, kits) = (
                kit::colors(&t),
                ::kit::theme::colors_of(name, dark).unwrap(),
            );
            macro_rules! same {
                ($($at:ident)*) => {
                    $(assert!(near(ours.$at, kits.$at), "{name} {dark} {}", stringify!($at));)*
                };
            }
            same!(bg pane card code bub input popover t1 t2 t3 line ring lift lift2 hov sel at
                pri pri2 onpri good bad wait run wait_word run_word kw ty func string number
                tog knob off);
        }
    }
}
