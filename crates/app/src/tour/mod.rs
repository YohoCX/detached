//! The tour of the window, over the real controls.

mod guides;
mod overlay;

use detached_core::update::RELEASES;
use gpui_kit::{App, Window};
use kernel::ui_state;

use guides::WELCOME;

use crate::actions::{self, Group, Registration};
use crate::util::open_link;
use crate::{settings, shell};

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
    let release = |_: &mut Window, cx: &mut App| {
        let notes = format!("{RELEASES}/tag/v{}", env!("CARGO_PKG_VERSION"));
        open_link(&notes, cx);
    };
    vec![
        actions::register(cx, welcome, "Show welcome tour", Group::View, start_welcome),
        actions::register(cx, news, "What is new", Group::View, release),
    ]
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

fn record_finished(id: &'static str, cx: &mut App) {
    let mut done = completed(cx);
    if !done.iter().any(|existing| existing == id) {
        done.push(id.into());
        ui_state::set(COMPLETED_KEY, done, cx);
    }
}

pub fn start_welcome(window: &mut Window, cx: &mut App) {
    start_steps(WELCOME_ID, WELCOME.to_vec(), window, cx);
}

/// Shows `steps` in `window`; the end of them is remembered under `id`.
pub fn start_steps(id: &'static str, steps: Vec<Step>, window: &mut Window, cx: &mut App) {
    overlay::start(id, steps, window, cx);
}

/// Starts the tour on a fresh config.
/// Called only from `main.rs` on interactive launches (never in tests, `--smoke`, or `make drive`).
pub fn auto_start(cx: &mut App) {
    let Some(window) = shell::main_window(cx) else {
        return;
    };
    let _ = window.update(cx, |_, window, cx| auto_start_in(window, cx));
}

pub fn auto_start_in(window: &mut Window, cx: &mut App) {
    if !completed(cx).iter().any(|id| id == WELCOME_ID) {
        start_welcome(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Bounds, point, px, size};

    use super::*;

    #[test]
    fn every_step_shows_the_keys_of_an_action() {
        let known = |id| actions::ACTIONS.iter().any(|a| a.id == id);
        for step in WELCOME {
            assert!(step.key.is_some_and(known), "{}", step.title);
        }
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
