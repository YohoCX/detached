//! Guided tour and What's new guides over the real UI.

mod overlay;
mod page;

use gpui_kit::{App, Global, Window};
use kernel::ui_state;

use crate::actions::{self, Group, Registration};
use crate::{keymap, settings, shell};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const SEEN_VERSION_KEY: &str = "tour.seenVersion";
pub const COMPLETED_KEY: &str = "tour.completed";
pub const WELCOME_ID: &str = "welcome";

const MAC: bool = cfg!(target_os = "macos");

pub type Prepare = fn(&mut Window, &mut App);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chord {
    /// Looked up from the active keymap for an action id.
    Action(&'static str),
    /// Key chord (`Cmd+Shift+Space`) or range (`Mod+1..9`), formatted for the OS.
    Keys(&'static str),
}

impl Chord {
    pub(crate) fn caps(self, cx: &App) -> Vec<String> {
        let formatted = match self {
            Self::Action(id) => keymap::chord_for(id, cx),
            Self::Keys(spec) => keymap::parse(spec, MAC)
                .map(|c| keymap::format(&c, MAC))
                .unwrap_or_else(|| spec.replace("Mod+", if MAC { "⌘" } else { "Ctrl+" })),
        };
        formatted
            .split_whitespace()
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect()
    }
}

#[derive(Clone)]
pub struct Step {
    pub target: &'static str,
    pub title: &'static str,
    pub body: &'static str,
    pub chord: Option<Chord>,
    pub prepare: Option<Prepare>,
}

#[derive(Clone)]
pub struct Guide {
    pub id: &'static str,
    pub since: &'static str,
    pub welcome: bool,
    pub order: u32,
    pub title: &'static str,
    pub steps: Vec<Step>,
}

#[derive(Default)]
struct Registry {
    guides: Vec<Guide>,
}

impl Global for Registry {}

pub(super) struct ActiveTarget(pub(super) Option<&'static str>);

impl Global for ActiveTarget {}

pub(crate) fn active_target(cx: &App) -> Option<&'static str> {
    cx.try_global::<ActiveTarget>().and_then(|t| t.0)
}

/// Registers a feature's guide; called by each feature from its own `register(cx)`.
pub fn register_guide(cx: &mut App, guide: Guide) {
    let guides = &mut cx.default_global::<Registry>().guides;
    guides.retain(|g| g.id != guide.id);
    guides.push(guide);
}

pub fn guides(cx: &App) -> Vec<Guide> {
    cx.try_global::<Registry>()
        .map_or_else(Vec::new, |r| r.guides.clone())
}

pub fn register(cx: &mut App) -> Vec<Registration> {
    overlay::init(cx);
    shell::overlay(cx, overlay::layer);
    settings::register_page(cx, "help", "Help", settings::Group::General, page::page);
    vec![
        actions::register(
            cx,
            "tour.welcome",
            "Show welcome tour",
            Group::View,
            start_welcome,
        ),
        actions::register(
            cx,
            "tour.whatsNew",
            "What's new",
            Group::View,
            start_whats_new,
        ),
    ]
}

pub fn seen_version(cx: &App) -> Option<String> {
    ui_state::get(SEEN_VERSION_KEY, cx)
}

pub fn completed(cx: &App) -> Vec<String> {
    ui_state::get(COMPLETED_KEY, cx).unwrap_or_default()
}

/// Closes modals and returns to Overview so shell chrome targets are visible.
pub fn prepare_overview(window: &mut Window, cx: &mut App) {
    settings::close(cx);
    shell::close_overlay(window, cx);
    shell::show_overview(window, cx);
}

/// Closes modals and enters Session view.
pub fn prepare_session(window: &mut Window, cx: &mut App) {
    settings::close(cx);
    shell::close_overlay(window, cx);
    shell::enter_session(window, cx);
}

pub(crate) fn prepare_screen(
    id: &'static str,
    action: &'static str,
    window: &mut Window,
    cx: &mut App,
) {
    settings::close(cx);
    if shell::overlay_active(window, cx).as_deref() != Some(id) {
        actions::dispatch(window, cx, action);
    }
}

pub(crate) fn prepare_settings(page: &'static str, window: &mut Window, cx: &mut App) {
    shell::close_overlay(window, cx);
    settings::open(cx, page);
}

pub(crate) fn parse_version(s: &str) -> (u32, u32, u32) {
    let core = s.split(['-', '+']).next().unwrap_or("");
    let mut parts = core.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

pub(crate) fn version_newer(candidate: &str, than: &str) -> bool {
    parse_version(candidate) > parse_version(than)
}

fn max_version<'a>(a: &'a str, b: &'a str) -> &'a str {
    if version_newer(b, a) { b } else { a }
}

pub(crate) fn record_finished(
    guide_ids: &[&'static str],
    store_version: Option<&str>,
    cx: &mut App,
) {
    let mut done = completed(cx);
    let mut changed = false;
    for &id in guide_ids {
        if !done.iter().any(|existing| existing == id) {
            done.push(id.into());
            changed = true;
        }
    }
    if changed {
        ui_state::set(COMPLETED_KEY, done, cx);
    }
    if let Some(version) = store_version {
        let should_store = seen_version(cx)
            .as_deref()
            .is_none_or(|prev| version_newer(version, prev));
        if should_store {
            ui_state::set(SEEN_VERSION_KEY, version, cx);
        }
    }
}

fn welcome_steps(cx: &App) -> (Vec<&'static str>, Vec<Step>) {
    let mut list: Vec<_> = guides(cx).into_iter().filter(|g| g.welcome).collect();
    list.sort_by_key(|g| g.order);
    let mut ids = vec![WELCOME_ID];
    let mut steps = Vec::new();
    for g in list {
        ids.push(g.id);
        steps.extend(g.steps);
    }
    (ids, steps)
}

pub fn whats_new_guides(cx: &App, newer_than: Option<&str>) -> Vec<Guide> {
    let mut list: Vec<_> = guides(cx)
        .into_iter()
        .filter(|g| !g.welcome && !g.steps.is_empty())
        .collect();
    if let Some(prev) = newer_than {
        list.retain(|g| version_newer(g.since, prev));
    } else if let Some(latest) = list.iter().map(|g| parse_version(g.since)).max() {
        list.retain(|g| parse_version(g.since) == latest);
    }
    list.sort_by_key(|g| (parse_version(g.since), g.order));
    list
}

fn target_version(guides: &[Guide]) -> String {
    guides
        .iter()
        .fold(CURRENT_VERSION, |best, g| max_version(best, g.since))
        .to_owned()
}

pub fn latest_version(cx: &App) -> String {
    target_version(&guides(cx))
}

pub fn start_welcome(window: &mut Window, cx: &mut App) {
    let (ids, steps) = welcome_steps(cx);
    if steps.is_empty() {
        return;
    }
    start_steps(ids, steps, Some(latest_version(cx)), window, cx);
}

pub fn start_whats_new(window: &mut Window, cx: &mut App) {
    let prev = seen_version(cx);
    let mut list = match prev.as_deref() {
        Some(v) => whats_new_guides(cx, Some(v)),
        None => whats_new_guides(cx, None),
    };
    if list.is_empty() && prev.is_some() {
        list = whats_new_guides(cx, None);
    }
    if list.is_empty() {
        kernel::activity::say("No What's new guides for this version.", false, cx);
        return;
    }
    let version = target_version(&list);
    let ids: Vec<_> = list.iter().map(|g| g.id).collect();
    let steps: Vec<_> = list.into_iter().flat_map(|g| g.steps).collect();
    start_steps(ids, steps, Some(version), window, cx);
}

/// Starts a custom sequence of steps in `window`; used by commands and tests.
pub fn start_steps(
    guide_ids: Vec<&'static str>,
    steps: Vec<Step>,
    store_version: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    overlay::start(guide_ids, steps, store_version, window, cx);
}

/// Auto-starts the welcome tour on a fresh config or What's new after an update.
/// Called only from `main.rs` on interactive launches (never in tests, `--smoke`, or `make drive`).
pub fn auto_start(cx: &mut App) {
    let Some(window) = shell::main_window(cx) else {
        return;
    };
    let _ = window.update(cx, |_, window, cx| auto_start_in(window, cx));
}

pub fn auto_start_in(window: &mut Window, cx: &mut App) {
    let seen = seen_version(cx);
    let done = completed(cx);
    if seen.is_none() && !done.iter().any(|id| id == WELCOME_ID) {
        start_welcome(window, cx);
        return;
    }
    if let Some(prev) = seen {
        let list = whats_new_guides(cx, Some(&prev));
        if !list.is_empty() {
            let version = target_version(&list);
            let ids: Vec<_> = list.iter().map(|g| g.id).collect();
            let steps: Vec<_> = list.into_iter().flat_map(|g| g.steps).collect();
            start_steps(ids, steps, Some(version), window, cx);
        } else if version_newer(CURRENT_VERSION, &prev) {
            ui_state::set(SEEN_VERSION_KEY, CURRENT_VERSION, cx);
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
