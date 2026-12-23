//! The tour of the window and what is new in it, over the real controls.

mod guides;
mod overlay;

use gpui_kit::{App, Window};
use kernel::ui_state;

pub use guides::News;
use guides::{NEWS, WELCOME};

use crate::actions::{self, Group, Registration};
use crate::{settings, shell};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const SEEN_VERSION_KEY: &str = "tour.seenVersion";
pub const COMPLETED_KEY: &str = "tour.completed";
pub const WELCOME_ID: &str = "welcome";

#[derive(Clone, Copy)]
pub struct Step {
    /// The `kit::basis::anchor` it points at; a step without one on the screen is left out.
    pub target: &'static str,
    pub title: &'static str,
    pub body: &'static str,
    /// The action whose keys it shows.
    pub key: Option<&'static str>,
    pub prepare: fn(&mut Window, &mut App),
}

pub fn register(cx: &mut App) -> Vec<Registration> {
    overlay::init(cx);
    shell::overlay(cx, overlay::layer);
    let welcome = "tour.welcome";
    let news = "tour.whatsNew";
    vec![
        actions::register(cx, welcome, "Show welcome tour", Group::View, start_welcome),
        actions::register(cx, news, "What's new", Group::View, start_whats_new),
    ]
}

pub fn seen_version(cx: &App) -> Option<String> {
    ui_state::get(SEEN_VERSION_KEY, cx)
}

pub fn completed(cx: &App) -> Vec<String> {
    ui_state::get(COMPLETED_KEY, cx).unwrap_or_default()
}

/// Takes away what covers the page and shows the menu.
pub fn over_the_page(window: &mut Window, cx: &mut App) {
    settings::close(cx);
    crate::window::sink(window, cx);
    shell::set_menu(true, window, cx);
}

pub fn in_mission(window: &mut Window, cx: &mut App) {
    settings::close(cx);
    crate::window::sink(window, cx);
    shell::enter_session(window, cx);
}

fn parse_version(s: &str) -> (u32, u32, u32) {
    let core = s.split(['-', '+']).next().unwrap_or("");
    let mut parts = core.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

fn version_newer(candidate: &str, than: &str) -> bool {
    parse_version(candidate) > parse_version(than)
}

fn max_version<'a>(a: &'a str, b: &'a str) -> &'a str {
    if version_newer(b, a) { b } else { a }
}

fn record_finished(id: &'static str, store_version: Option<&str>, cx: &mut App) {
    let mut done = completed(cx);
    if !done.iter().any(|existing| existing == id) {
        done.push(id.into());
        ui_state::set(COMPLETED_KEY, done, cx);
    }
    if let Some(version) = store_version
        && seen_version(cx).is_none_or(|seen| version_newer(version, &seen))
    {
        ui_state::set(SEEN_VERSION_KEY, version, cx);
    }
}

/// What came after `newer_than`, the oldest first; without it what came last.
pub fn whats_new(all: &'static [News], newer_than: Option<&str>) -> Vec<&'static News> {
    let latest = all.iter().map(|n| parse_version(n.since)).max();
    all.iter()
        .filter(|n| match newer_than {
            Some(seen) => version_newer(n.since, seen),
            None => Some(parse_version(n.since)) == latest,
        })
        .collect()
}

pub fn latest_version() -> String {
    let news = NEWS.iter().map(|n| n.since);
    news.fold(CURRENT_VERSION, max_version).to_owned()
}

pub fn start_welcome(window: &mut Window, cx: &mut App) {
    let steps = WELCOME.to_vec();
    start_steps(WELCOME_ID, steps, Some(latest_version()), window, cx);
}

pub fn start_whats_new(window: &mut Window, cx: &mut App) {
    let mut news = whats_new(NEWS, seen_version(cx).as_deref());
    if news.is_empty() {
        news = whats_new(NEWS, None);
    }
    show_news(&news, window, cx);
}

fn show_news(news: &[&'static News], window: &mut Window, cx: &mut App) {
    let steps = news.iter().flat_map(|n| n.steps).copied().collect();
    start_steps("news", steps, Some(latest_version()), window, cx);
}

/// Shows `steps` in `window`; the end of them is remembered under `id`.
pub fn start_steps(
    id: &'static str,
    steps: Vec<Step>,
    store_version: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    overlay::start(id, steps, store_version, window, cx);
}

/// Starts the tour on a fresh config or What's new after an update.
/// Called only from `main.rs` on interactive launches (never in tests, `--smoke`, or `make drive`).
pub fn auto_start(cx: &mut App) {
    let Some(window) = shell::main_window(cx) else {
        return;
    };
    let _ = window.update(cx, |_, window, cx| auto_start_in(window, cx));
}

pub fn auto_start_in(window: &mut Window, cx: &mut App) {
    match seen_version(cx) {
        None if !completed(cx).iter().any(|id| id == WELCOME_ID) => start_welcome(window, cx),
        None => {}
        Some(seen) => {
            let news = whats_new(NEWS, Some(&seen));
            if !news.is_empty() {
                show_news(&news, window, cx);
            } else if version_newer(CURRENT_VERSION, &seen) {
                ui_state::set(SEEN_VERSION_KEY, CURRENT_VERSION, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Bounds, point, px, size};

    use super::*;

    #[test]
    fn compares_semantic_versions() {
        assert!(version_newer("0.9.1", "0.9.0"));
        assert!(version_newer("0.10.0", "0.9.9"));
        assert!(version_newer("1.0.0", "0.9.3"));
        assert!(!version_newer("0.9.1", "0.9.1"));
        assert!(!version_newer("0.8.9", "0.9.0"));
        assert_eq!(parse_version("0.9.3-rc.1"), (0, 9, 3));
    }

    #[test]
    fn news_are_those_after_the_version_that_was_seen() {
        const ALL: &[News] = &[
            News {
                since: "0.10.0",
                steps: &[],
            },
            News {
                since: "0.11.0",
                steps: &[],
            },
        ];
        let since = |seen| {
            let news = whats_new(ALL, seen).into_iter();
            news.map(|n| n.since).collect::<Vec<_>>()
        };
        assert_eq!(since(Some("0.9.4")), ["0.10.0", "0.11.0"]);
        assert_eq!(since(Some("0.10.0")), ["0.11.0"]);
        assert!(since(Some("0.11.0")).is_empty());
        assert_eq!(since(None), ["0.11.0"]);
    }

    #[test]
    fn card_placement_flips_to_stay_inside_window() {
        let card = size(px(320.), px(160.));
        let gap = px(8.);
        let margin = px(8.);

        // Left rail target at 1280x800 places card to its right.
        let vp = size(px(1280.), px(800.));
        let left = Bounds::new(point(px(16.), px(120.)), size(px(200.), px(30.)));
        let at = overlay::place_card(left, card, vp, gap, margin);
        assert_eq!(at.x, left.right() + gap);
        assert!(at.x + card.width <= vp.width - margin);
        assert!(at.y + card.height <= vp.height - margin);

        // Right-edge target flips to the left.
        let right = Bounds::new(point(px(1100.), px(300.)), size(px(160.), px(30.)));
        let at = overlay::place_card(right, card, vp, gap, margin);
        assert_eq!(at.x + card.width + gap, right.left());
        assert!(at.x >= margin);

        // Bottom wide target at 720x480 flips above.
        let small = size(px(720.), px(480.));
        let composer = Bounds::new(point(px(64.), px(350.)), size(px(640.), px(90.)));
        let at = overlay::place_card(composer, card, small, gap, margin);
        assert_eq!(at.y + card.height + gap, composer.top());
        assert!(at.y >= margin);
        assert!(at.x >= margin && at.x + card.width <= small.width - margin);

        // Top-right button at 720x480 drops below and clamps left into viewport.
        let top_right = Bounds::new(point(px(580.), px(8.)), size(px(128.), px(24.)));
        let at = overlay::place_card(top_right, card, small, gap, margin);
        assert_eq!(at.y, top_right.bottom() + gap);
        assert!(at.x >= margin && at.x + card.width <= small.width - margin);
    }
}
