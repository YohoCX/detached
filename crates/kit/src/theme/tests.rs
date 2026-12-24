use gpui_kit::Rgba;

use super::*;

fn contrast(a: Hsla, b: Hsla) -> f32 {
    let light = |c: Hsla| {
        let c = Rgba::from(c);
        let part = |v: f32| match v {
            v if v <= 0.03928 => v / 12.92,
            v => ((v + 0.055) / 1.055).powf(2.4),
        };
        0.2126 * part(c.r) + 0.7152 * part(c.g) + 0.0722 * part(c.b) + 0.05
    };
    let (a, b) = (light(a), light(b));
    a.max(b) / a.min(b)
}

/// `inks` on `under`, which stands on `place` when it lets it through.
fn readable(what: &str, inks: &[Hsla], under: &[Hsla], place: Hsla) {
    for (ink, under) in inks.iter().flat_map(|i| under.iter().map(move |u| (i, u))) {
        let is = contrast(*ink, place.blend(*under));
        assert!(is >= 4.5, "{what}: {ink:?} on {under:?} is {is}");
    }
}

/// Of code, but its comments.
fn inks(c: &Colors) -> [Hsla; 7] {
    [c.t2, c.plain(), c.kw, c.ty, c.func, c.string, c.number]
}

fn each(check: impl Fn(&str, Colors)) {
    for (name, dark) in names().flat_map(|n| [(n, true), (n, false)]) {
        let c = colors_of(name, dark).unwrap();
        check(&format!("{name}, dark {dark}"), c);
        assert_eq!(c.dark(), dark);
    }
}

#[test]
fn words_are_readable_on_every_surface_they_stand_on() {
    each(|name, c| {
        let places = [c.bg, c.pane, c.card, c.code];
        for place in [c.bg, c.pane, c.input] {
            let over = [c.lift, c.lift2, c.hov, c.sel, c.at, c.bub, c.popover];
            readable(name, &[c.t1, c.t2], &over, place);
        }
        let words = [c.t1, c.t2, c.t3, c.good, c.bad, c.wait_word, c.run_word];
        readable(name, &words, &places, c.pane);
        readable(name, &[c.bad], &[c.lift, c.popover], c.pane);
        readable(name, &[c.onpri], &[c.pri, c.pri2], c.pane);
        for place in [c.code, c.pane] {
            readable(name, &inks(&c), &[place, c.added(), c.removed()], place);
        }
        readable(name, &c.data, &places, c.pane);
    });
}

#[test]
fn words_are_readable_over_a_ground() {
    each(|name, c| {
        let c = c.over_ground();
        let mist = pick(c.dark(), (0x121419, 100.), (WHITE, 100.));
        let words = [c.t1, c.t2, c.t3, c.good, c.bad, c.wait_word, c.run_word];
        readable(name, &words, &[c.card, c.input, c.popover], mist);
        readable(name, &words[..3], &[c.hov, c.at, c.bub, c.lift], mist);
        readable(name, &inks(&c), &[c.code], mist);
        readable(name, &c.data, &[c.card, c.popover], mist);
        let menu = c.menu();
        readable(name, &[menu.t1, menu.t2, menu.t3], &[c.popover], mist);
    });
}

#[test]
fn an_older_file_keeps_its_accent_on_the_main_button() {
    let read = |light: serde_json::Value| {
        let json = serde_json::json!({"name": "Mine", "extends": "Stillness", "light": light});
        file::read(&json).unwrap()
    };
    let usual = file::bundled("Graphite").unwrap();
    let old = read(serde_json::json!({"accent": "#3574f0"}));
    let named = read(serde_json::json!({"primary": "#3574f0"}));
    assert_eq!(old, named);
    assert_ne!(old.light, usual.light);
    assert_eq!(old.dark, usual.dark);
    let both = read(serde_json::json!({"accent": "#ff0000", "primary": "#3574f0"}));
    assert_eq!(both, named);
}
