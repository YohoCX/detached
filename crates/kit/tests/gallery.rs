//! The gallery laid out with real fonts: nothing leaves its place or stands on something else. With
//! SHOTS=<dir> it draws every theme there instead, WIDTH by HEIGHT px: the whole screen over the GROUND,
//! or the components from the section FROM. Runs on the main thread, as macOS asks of its text system.

use std::path::Path;
use std::sync::Arc;

use gpui_kit::base::test_support::texts;
use gpui_kit::platform::{current_headless_renderer, current_platform};
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{Bounds, ElementId, HeadlessAppContext, Pixels, Window, px, size};
use kit::frame::Ground;
use kit::gallery::{TEXTS, cell_id, open, sections};
use kit::theme::names;

fn main() {
    match std::env::var_os("SHOTS") {
        Some(dir) => shots(Path::new(&dir)),
        None => nothing_leaves_its_place_at_any_width_text_size_and_theme(),
    }
}

fn nothing_leaves_its_place_at_any_width_text_size_and_theme() {
    let mut cx = HeadlessAppContext::new(current_platform(true).text_system());
    cx.update(gpui_kit::init);
    cx.update(kit::init);
    for width in [800., 1200., 1600.] {
        let (window, gallery) = cx
            .update(|cx| open(size(px(width), px(30_000.)), cx))
            .unwrap();
        let all = names().flat_map(|n| [(n, true), (n, false)]);
        let themes = all.take(if width == 1200. { usize::MAX } else { 1 });
        for ((theme, dark), text) in themes.flat_map(|t| TEXTS.map(|text| (t, text))) {
            cx.update(|cx| {
                gallery.update(cx, |g, _| {
                    (g.theme, g.dark, g.text, g.screen) = (theme, dark, text, false);
                });
                gallery.read(cx).clone().install(cx);
            });
            cx.run_until_parked();
            let faults = cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                faults(w)
            });
            let faults = faults.unwrap();
            assert!(
                faults.is_empty(),
                "{width} px, {theme}, dark {dark}, text {text}:\n{}",
                faults.join("\n")
            );
        }
    }
    println!("the gallery: {} components, no faults", sections().count());
}

fn within(inner: Bounds<Pixels>, outer: Bounds<Pixels>) -> bool {
    let slack = px(1.);
    inner.left() >= outer.left() - slack
        && inner.right() <= outer.right() + slack
        && inner.top() >= outer.top() - slack
        && inner.bottom() <= outer.bottom() + slack
}

/// What stands out of its place or on something else, in words.
fn faults(window: &Window) -> Vec<String> {
    let mut faults = Vec::new();
    let page = window.find("gallery").bounds();
    let mut drawn = Vec::new();
    for (section, cell) in sections().flat_map(|s| s.cells.iter().map(move |c| (s, c))) {
        let id: ElementId = cell_id(section, cell);
        let place = window.find(id.clone()).bounds();
        if !within(place, page) {
            faults.push(format!("{id} leaves the page: {place:?}"));
        }
        for (other, taken) in &drawn {
            if place.intersects(taken) {
                faults.push(format!("{id} stands on {other}"));
            }
        }
        // What scrolls is longer than its place.
        let room = match (section.name, cell.state) {
            ("Scroll" | "Long lists" | "Code" | "Diff", _)
            | ("Menu", "Long")
            | ("Markdown", "A table wider than its place") => place.dilate(px(2_000.)),
            _ => place,
        };
        let inside = |path: &[ElementId]| path.contains(&id);
        let words: Vec<_> = texts(window)
            .into_iter()
            .filter(|t| inside(t.path()))
            .collect();
        for (n, word) in words.iter().enumerate() {
            if !within(word.bounds(), room) {
                faults.push(format!("{id}: `{}` leaves its place", word.text()));
            }
            if words[..n]
                .iter()
                .any(|w| w.bounds().intersects(&word.bounds()))
            {
                faults.push(format!("{id}: `{}` stands on other words", word.text()));
            }
        }
        for part in window.elements().iter().filter(|e| inside(e.path())) {
            if !within(part.bounds(), room) {
                faults.push(format!("{id}: {:?} leaves its place", part.path().last()));
            }
        }
        drawn.push((id, place));
    }
    faults
}

fn shots(dir: &Path) {
    let text = current_platform(true).text_system();
    let assets = Arc::new(gpui_kit::assets::Assets);
    let mut cx = HeadlessAppContext::with_platform(text, assets, current_headless_renderer);
    cx.update(gpui_kit::init);
    cx.update(kit::init);
    let height = std::env::var("HEIGHT").map_or(1600., |h| h.parse().expect("HEIGHT is a number"));
    let width = std::env::var("WIDTH").map_or(1200., |w| w.parse().expect("WIDTH is a number"));
    let (window, gallery) = cx
        .update(|cx| open(size(px(width), px(height)), cx))
        .unwrap();
    cx.update(|cx| gallery.update(cx, |g, _| g.bar = false));
    if let Ok(behind) = std::env::var("GROUND") {
        let grounds = [
            Ground::None,
            Ground::Depth,
            Ground::Aurora,
            Ground::Sunset,
            Ground::Snow,
            Ground::Night,
        ];
        let ground = grounds.into_iter().find(|g| g.name() == behind);
        let ground = ground.expect("GROUND is a ground");
        cx.update(|cx| gallery.update(cx, |g, _| g.ground.ground = ground));
    }
    if let Ok(from) = std::env::var("FROM") {
        let first = sections().position(|s| s.name == from);
        let first = first.expect("FROM is a section");
        cx.update(|cx| gallery.update(cx, |g, _| (g.first, g.screen) = (first, false)));
    }
    for (name, dark) in names().flat_map(|n| [(n, true), (n, false)]) {
        cx.update(|cx| {
            gallery.update(cx, |g, _| (g.theme, g.dark) = (name, dark));
            gallery.read(cx).clone().install(cx);
        });
        // A diagram is drawn again once a frame has asked for it in the new colors.
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| w.render_frame(cx))
                .unwrap();
        }
        let mode = if dark { "dark" } else { "light" };
        let file = dir.join(format!("{}-{mode}.png", name.to_lowercase()));
        cx.capture_screenshot(window).unwrap().save(&file).unwrap();
        println!("{}", file.display());
    }
}
