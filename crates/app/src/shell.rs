//! The Stillness three-zone window: title bar, left rail (full or slim), center (Overview or
//! session dock), right rail (Working now, Events, Processes), overlay layer and notices.

mod data;
mod overview;
pub(crate) mod popups;
mod rails;
mod readiness;
mod remote_state;
mod review;

use std::collections::{HashMap, HashSet};

use detached_core::limits::Snapshot;
use detached_core::plugins::Plugin;
use detached_core::types::Pipeline;
use gpui_kit::base::{Root, TestSupportExt, TestTextExt};
use gpui_kit::component::TitleBar;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyView, AnyWindowHandle, App, AppContext, Context, Entity, EntityId, FocusHandle, FontWeight,
    Global, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Render, Role,
    SharedString, StatefulInteractiveElement, Styled, Subscription, TitlebarOptions, Window,
    WindowBounds, WindowDecorations, WindowOptions, div, point, prelude::FluentBuilder, px,
    relative, size,
};
use kernel::activity::{Activity, Level};
use kernel::calls::ScopeId;
use kernel::council::{self as kernel_council, Rounds, fixes, live};
use kernel::doc::Doc;
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::waiting::Waiting;
use kernel::workspace::{Event, Workspace};
use kernel::{forge as kernel_forge, invalidate, proc, session, ui_state};

use crate::actions::{self, Group, Registration};
use crate::notices::Notices;
use crate::status_bar::StatusBar;
use crate::{chat, dock, keymap, sessions};
use ui::grip::{Pane, Size};
use ui::key_hints::{self, HintClick, Labels};
use ui::theme::{mono, rail, segment};
use ui::{self, Icon, Signal, radius, space, text, theme};

const MAC: bool = cfg!(target_os = "macos");

struct SessionRowFocus {
    row: FocusHandle,
    rename: FocusHandle,
    chat: FocusHandle,
    _subscriptions: [Subscription; 6],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopBar {
    Workspace,
    Branch,
    /// The MR chip and the pipeline badge, after the branch widget.
    Center,
    /// Fetch and pull.
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellView {
    Overview,
    Review,
    Session,
    ChatOnly,
}

type View = fn(&mut Window, &mut App) -> AnyView;

/// The views each window builds, as the features registered them.
#[derive(Clone, Default)]
struct Slots {
    top_bar: Vec<(TopBar, i32, View)>,
    overlays: Vec<View>,
}

struct ActiveShellView(ShellView);

impl Global for ActiveShellView {}

impl Global for Slots {}

/// Registers shell navigation actions before the window opens.
pub fn register(cx: &mut App) -> Vec<Registration> {
    let open_right = |w: &mut Window, cx: &mut App| {
        crate::tour::prepare_overview(w, cx);
        preview_side(Side::Right, true, w, cx);
    };
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "rail-events",
            since: "0.9.3",
            welcome: false,
            order: 30,
            title: "Right rail events",
            steps: vec![
                crate::tour::Step {
                    target: "title.rightRail",
                    title: "Right rail events",
                    body: "Toggle the right rail to track active work and events grouped per round—one row per Council round, CI failure, or notice.",
                    chord: Some(crate::tour::Chord::Action("panel.rightRail")),
                    prepare: Some(open_right),
                },
                crate::tour::Step {
                    target: "right.events",
                    title: "Warnings and actions",
                    body: "A warning dot marks open Council findings or a failed pipeline; hover to see why it is there. Click a row to open Council or inspect the failure log, and clear read items when done.",
                    chord: None,
                    prepare: Some(open_right),
                },
            ],
        },
    );
    vec![
        actions::register(
            cx,
            "waiting.show",
            "Needs you",
            Group::View,
            popups::ask_sheet::toggle,
        ),
        actions::register(cx, "panel.overview", "Overview", Group::View, show_overview),
        actions::register(cx, "panel.review", "Review", Group::View, open_review),
        actions::register(cx, "review.merge", "Accept & Merge", Group::Vcs, |w, cx| {
            review_action(w, cx, |r, _, cx| r.merge(cx));
        }),
        actions::register(
            cx,
            "review.confirm",
            "Confirm Acceptance",
            Group::Vcs,
            |w, cx| review_action(w, cx, |r, _, cx| r.confirm(cx)),
        ),
        actions::register(
            cx,
            "review.next",
            "Next in Review",
            Group::Navigate,
            |w, cx| review_action(w, cx, |r, _, cx| r.step(1, cx)),
        ),
        actions::register(
            cx,
            "review.prev",
            "Previous in Review",
            Group::Navigate,
            |w, cx| review_action(w, cx, |r, _, cx| r.step(-1, cx)),
        ),
        actions::register(
            cx,
            "review.rework",
            "Rework via Diff Notes",
            Group::Vcs,
            |w, cx| review_action(w, cx, review::Review::rework),
        ),
        actions::register(
            cx,
            "review.skip",
            "Skip in Review",
            Group::Navigate,
            |w, cx| review_action(w, cx, |r, _, cx| r.skip(cx)),
        ),
        actions::register(
            cx,
            "panel.rightRail",
            "Show or Hide Right Rail",
            Group::View,
            |w, cx| {
                if current_view(w, cx).is_some_and(|v| right_rail_allowed(v, cx)) {
                    toggle_side(Side::Right, w, cx);
                }
            },
        ),
        actions::register(
            cx,
            "session.chatOnly",
            "Chat Only",
            Group::View,
            toggle_chat_only,
        ),
        actions::register_with_context(
            cx,
            "peek.toggle",
            "Quick Look / Peek",
            Group::View,
            |window, cx| window.is_none_or(|window| popups::can_peek(window, cx)),
            popups::peek_toggle,
        ),
        actions::register(
            cx,
            "hints.open",
            "Show Navigation Labels",
            Group::Navigate,
            |w, cx| {
                if keymap::navigating(w)
                    && !cx.has_active_drag()
                    && let Some(shell) = shell(w, cx)
                {
                    shell.update(cx, |s, cx| s.labels.open(w, cx));
                    w.refresh();
                }
            },
        ),
    ]
}

pub(crate) fn show_labels_after_palette(window: &mut Window, cx: &mut App) {
    if let Some(shell) = shell(window, cx) {
        shell.update(cx, |shell, cx| {
            window.focus(shell.default_focus(), cx);
            shell.labels_after_palette = true;
            cx.notify();
        });
    }
}

/// Adds a view to the title bar's `slot`, placed by `order` in it.
pub fn top_bar(cx: &mut App, slot: TopBar, order: i32, view: View) {
    cx.default_global::<Slots>()
        .top_bar
        .push((slot, order, view));
}

/// Adds a modal over the window and under the notices, inside the shell's key context so the
/// app's chords still reach it.
pub fn overlay(cx: &mut App, view: View) {
    cx.default_global::<Slots>().overlays.push(view);
}

pub fn window_options(cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::centered(size(px(1400.), px(900.)), cx)),
        window_min_size: Some(size(px(900.), px(600.))),
        titlebar: Some(TitlebarOptions {
            title: Some("Detached".into()),
            appears_transparent: true,
            // AppKit adds its 9 pt button inset to the top edge.
            traffic_light_position: Some(point(px(16.), px(14.))),
        }),
        // The title bar moves the window itself, as the kit's does.
        app_owns_titlebar_drag: true,
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some("com.w-devs.detached".into()),
        ..WindowOptions::default()
    }
}

/// Opens the main window; the kernel must be booted.
pub fn open(cx: &mut App) -> gpui_kit::Result<AnyWindowHandle> {
    let options = window_options(cx);
    let (window, _) = gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| Shell::new(window, cx))
    })?;
    Ok(window)
}

pub fn main_window(cx: &App) -> Option<AnyWindowHandle> {
    let windows = cx.windows();
    cx.active_window()
        .filter(|window| windows.contains(window))
        .into_iter()
        .chain(windows)
        .find(|w| w.downcast::<Root>().is_some())
}

pub(crate) fn main_active(cx: &mut App) -> bool {
    main_window(cx).is_some_and(|w| {
        w.update(cx, |_, w, _| w.is_window_active() && w.is_visible())
            .unwrap_or(false)
    })
}

pub fn start_waiting_alerts(cx: &mut App) {
    popups::waiting_hud::start(cx);
}

pub fn dismiss_waiting_hud(cx: &mut App) {
    popups::waiting_hud::dismiss(cx);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    Sessions,
    Explorer,
    Right,
}

impl Side {
    fn size_key(self) -> &'static str {
        match self {
            Self::Sessions => "session.list",
            Self::Explorer => "session.explorer",
            Self::Right => "shell.right",
        }
    }

    fn limits(self) -> (f32, f32, f32) {
        match self {
            Self::Sessions => (rail::LEFT, rail::LEFT_MIN, rail::LEFT_MAX),
            Self::Explorer => (212., 200., 520.),
            Self::Right => (rail::RIGHT, rail::RIGHT_MIN, rail::RIGHT_MAX),
        }
    }

    fn edge(self) -> ui::Edge {
        match self {
            Self::Right => ui::Edge::Left,
            Self::Sessions | Self::Explorer => ui::Edge::Right,
        }
    }

    fn load_size(self, cx: &App) -> Size {
        Size::load(self.size_key(), self.limits().0, cx)
    }

    fn open_width(self, size: &Size, room: Pixels, force_fit: bool) -> Option<Pixels> {
        let (_, min, max) = self.limits();
        let preferred = size.pixels(min, max);
        if preferred <= room {
            Some(preferred)
        } else if (size.fit_to_room || force_fit) && px(min) <= room {
            Some(room)
        } else {
            None
        }
    }

    fn pane(self, size: &Entity<Size>, width: Option<Pixels>) -> Pane {
        let (default, min, max) = self.limits();
        // A zero-width pane still receives drag events after folding.
        ui::pane(self.size_key(), self.edge(), default, min, max)
            .named(match self {
                Side::Sessions => "Sessions divider",
                Side::Explorer => "Explorer divider",
                Side::Right => "Activity divider",
            })
            .with_size(size.clone(), width.unwrap_or_default(), width.is_some())
            .h_full()
    }

    fn key_for(self, width: Pixels, view: ShellView) -> &'static str {
        let narrow = width < rail::NARROW;
        match (self, view, narrow) {
            (Self::Sessions, ShellView::Session, false) => "shell.left.session",
            (Self::Sessions, ShellView::Session, true) => "shell.left.session.narrow",
            (Self::Sessions, _, false) => "shell.left",
            (Self::Sessions, _, true) => "shell.left.narrow",
            (Self::Explorer, ShellView::ChatOnly, false) => "shell.chatOnly.explorer",
            (Self::Explorer, ShellView::ChatOnly, true) => "shell.chatOnly.explorer.narrow",
            (Self::Explorer, _, false) => "session.explorer.open",
            (Self::Explorer, _, true) => "session.explorer.open.narrow",
            (Self::Right, ShellView::Overview, false) => "shell.right.open",
            (Self::Right, ShellView::Overview, true) => "shell.right.open.narrow",
            (Self::Right, _, false) => "shell.right.session",
            (Self::Right, _, true) => "shell.right.session.narrow",
        }
    }
}

const SIDES: [Side; 3] = [Side::Sessions, Side::Explorer, Side::Right];

fn shell(window: &Window, cx: &App) -> Option<Entity<Shell>> {
    let root = window.root::<Root>()??;
    root.read(cx).view().clone().downcast().ok()
}

pub(crate) fn label_key(key: &gpui_kit::Keystroke, w: &mut Window, cx: &mut App) {
    if let Some(shell) = shell(w, cx)
        && shell.read(cx).labels.is_open()
    {
        shell.update(cx, |s, cx| s.labels.key(key, keymap::navigating(w), w, cx));
    }
}

pub(crate) fn show_overview(window: &mut Window, cx: &mut App) {
    sessions::provision::dismiss_new(cx);
    if let Some(shell) = shell(window, cx) {
        shell.update(cx, |s, cx| {
            s.set_view(ShellView::Overview, cx);
            if s.review_focus.contains_focused(window, cx) {
                window.focus(&s.focus, cx);
            }
            cx.notify();
        });
    }
    window.refresh();
}

pub(crate) fn enter_session(window: &mut Window, cx: &mut App) {
    if let Some(shell) = shell(window, cx)
        && shell.read(cx).view != ShellView::Session
    {
        shell.update(cx, |s, cx| {
            s.set_view(ShellView::Session, cx);
            if s.review_focus.contains_focused(window, cx) {
                window.focus(&s.focus, cx);
            }
            cx.notify();
        });
    }
}

pub(crate) fn is_chat_only(window: &Window, cx: &App) -> bool {
    shell(window, cx).is_some_and(|s| s.read(cx).view == ShellView::ChatOnly)
}

pub(crate) fn enter_chat_only(window: &mut Window, cx: &mut App) {
    sessions::provision::dismiss_new(cx);
    let Some((repo, n, chat)) = chat::ensure_session_chat(cx) else {
        Activity::global(cx).update(cx, |a, cx| {
            a.say("Select a repository to chat about", false, cx)
        });
        return;
    };
    let Some(shell) = shell(window, cx) else {
        return;
    };
    let view = shell.update(cx, |s, cx| {
        s.set_view(ShellView::ChatOnly, cx);
        let key = (repo.clone(), n);
        let view = match &s.chat_only {
            Some((k, v)) if *k == key && v.read(cx).shows(&chat) => v.clone(),
            _ => {
                let v = cx.new(|cx| chat::ChatView::new(chat, window, cx));
                s.chat_only = Some((key, v.clone()));
                v
            }
        };
        cx.notify();
        view
    });
    view.update(cx, |v, cx| v.focus(window, cx));
    window.refresh();
}

pub(crate) fn toggle_chat_only(window: &mut Window, cx: &mut App) {
    if !is_chat_only(window, cx) {
        enter_chat_only(window, cx);
    } else if Workspace::get(cx).session_tab_only() {
        enter_session(window, cx);
        window.refresh();
    } else {
        dock::open_doc(Doc::SessionOverview, true, window, cx);
    }
}

pub(crate) fn current_view(window: &Window, cx: &App) -> Option<ShellView> {
    shell(window, cx).map(|s| s.read(cx).view)
}

pub(crate) fn active_chat_only(window: &Window, cx: &App) -> Option<Entity<chat::ChatView>> {
    let s = shell(window, cx)?.read(cx);
    (s.view == ShellView::ChatOnly)
        .then(|| s.chat_only.as_ref().map(|(_, v)| v.clone()))
        .flatten()
}

pub(crate) fn active_view(cx: &App) -> Option<ShellView> {
    cx.try_global::<ActiveShellView>().map(|v| v.0)
}

pub(crate) fn overlay_active(window: &Window, cx: &App) -> Option<String> {
    shell(window, cx).and_then(|s| s.read(cx).overlay_layer.read(cx).active().map(String::from))
}

pub(crate) fn open_overlay(layer: ui::Layer, window: &mut Window, cx: &mut App) {
    if let Some(shell) = shell(window, cx) {
        let overlay = shell.read(cx).overlay_layer.clone();
        overlay.update(cx, |o, cx| o.open(layer, window, cx));
    }
}

pub(crate) fn replace_overlay(layer: ui::Layer, window: &mut Window, cx: &mut App) {
    if let Some(shell) = shell(window, cx) {
        let overlay = shell.read(cx).overlay_layer.clone();
        overlay.update(cx, |o, cx| o.replace(layer, window, cx));
    }
}

pub(crate) fn close_overlay(window: &mut Window, cx: &mut App) {
    if let Some(shell) = shell(window, cx) {
        let overlay = shell.read(cx).overlay_layer.clone();
        overlay.update(cx, |o, cx| o.close(window, cx));
    }
}

pub(crate) fn popover_anchor(
    id: &str,
    window: &Window,
    cx: &App,
) -> Option<(gpui_kit::Point<Pixels>, Pixels)> {
    shell(window, cx).and_then(|s| s.read(cx).overlay_layer.read(cx).popover_anchor(id))
}

pub(crate) fn reposition_overlay(
    id: &str,
    at: gpui_kit::Point<Pixels>,
    backdrop_right: Pixels,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(shell) = shell(window, cx) {
        let overlay = shell.read(cx).overlay_layer.clone();
        overlay.update(cx, |o, cx| o.reposition(id, at, backdrop_right, cx));
    }
}

pub(crate) fn mission_peek_snapshot(
    session_id: &str,
    window: &Window,
    cx: &App,
) -> Option<(usize, usize, data::MissionPeekData)> {
    shell(window, cx)?;
    let (mut ready, working) = data::mission_cards(cx);
    ready.extend(working);
    if ready.is_empty() {
        return None;
    }
    let idx = ready
        .iter()
        .position(|c| c.session_id == session_id)
        .unwrap_or(0);
    let peek = data::mission_peek_data(cx, &ready[idx]);
    Some((idx, ready.len(), peek))
}

pub(crate) fn focused_card(window: &Window, cx: &App) -> Option<String> {
    shell(window, cx).and_then(|s| s.read(cx).overview_state.read(cx).focused_card.clone())
}

pub(crate) fn set_focused_card(id: Option<String>, window: &Window, cx: &mut App) {
    if let Some(shell) = shell(window, cx) {
        let state = shell.read(cx).overview_state.clone();
        state.update(cx, |st, cx| {
            st.focused_card = id;
            cx.notify();
        });
    }
}

pub(crate) fn anchored_event(window: &Window, cx: &App) -> Option<String> {
    shell(window, cx).and_then(|s| s.read(cx).overview_state.read(cx).anchored_event.clone())
}

pub(crate) fn set_anchored_event(id: Option<String>, window: &Window, cx: &mut App) {
    if let Some(shell) = shell(window, cx) {
        let state = shell.read(cx).overview_state.clone();
        state.update(cx, |st, cx| {
            st.anchored_event = id;
            cx.notify();
        });
    }
}

pub(crate) fn toggle_all_events(window: &Window, cx: &mut App) {
    if let Some(shell) = shell(window, cx) {
        let state = shell.read(cx).overview_state.clone();
        state.update(cx, |st, cx| {
            st.show_all_events = !st.show_all_events;
            cx.notify();
        });
    }
}

fn open_review(window: &mut Window, cx: &mut App) {
    let retained =
        shell(window, cx).is_some_and(|s| s.read(cx).review.read(cx).retained_selection(cx));
    let initial = if retained {
        None
    } else {
        data::mission_cards(cx)
            .0
            .into_iter()
            .next()
            .map(|card| card.session_id)
    };
    show_review(initial, window, cx);
}

fn show_review(id: Option<String>, window: &mut Window, cx: &mut App) {
    sessions::provision::dismiss_new(cx);
    if let Some(shell) = shell(window, cx) {
        shell.update(cx, |s, cx| {
            s.set_view(ShellView::Review, cx);
            s.review.update(cx, |r, cx| r.select(id, cx));
            window.focus(s.default_focus(), cx);
            cx.notify();
        });
    }
}

fn review_action(
    window: &mut Window,
    cx: &mut App,
    action: impl FnOnce(&mut review::Review, &mut Window, &mut Context<review::Review>),
) {
    if let Some(s) = shell(window, cx).map(|s| s.read(cx))
        && s.view == ShellView::Review
        && s.overlay_layer.read(cx).active().is_none()
        && !crate::settings::is_open(window, cx)
        && !window.has_active_prompt()
    {
        s.review.clone().update(cx, |r, cx| action(r, window, cx));
    }
}

fn window_columns(window: &Window, cx: &App, minimum: Pixels) -> [Option<Pixels>; 3] {
    shell(window, cx).map_or([None; 3], |shell| {
        shell.read(cx).columns(window, cx, minimum)
    })
}

pub(crate) fn explorer_fold_gain(window: &Window, cx: &App, minimum: Pixels) -> Option<Pixels> {
    window_columns(window, cx, minimum)[Side::Explorer as usize].map(|w| w + space::MD)
}

fn right_rail_allowed(view: ShellView, cx: &App) -> bool {
    !matches!(view, ShellView::ChatOnly | ShellView::Review)
        && sessions::provision::page(cx).is_none()
}

pub(crate) fn side_open(side: Side, window: &Window, cx: &App) -> bool {
    window_columns(window, cx, dock::minimum_width(cx))[side as usize].is_some()
}

pub(crate) fn set_side(side: Side, open: bool, window: &mut Window, cx: &mut App) {
    let view = shell(window, cx).map_or(ShellView::Session, |s| s.read(cx).view);
    ui_state::set(side.key_for(window.viewport_size().width, view), open, cx);
    if let Some(shell) = shell(window, cx) {
        let size = shell.read(cx).side_sizes[side as usize].clone();
        size.update(cx, |size, _| size.fit_to_room = open);
    }
    window.refresh();
}

pub(crate) fn toggle_side(side: Side, window: &mut Window, cx: &mut App) {
    set_side(side, !side_open(side, window, cx), window, cx);
}

pub(crate) fn preview_side(side: Side, open: bool, window: &mut Window, cx: &mut App) {
    if let Some(shell) = shell(window, cx) {
        shell.update(cx, |s, cx| {
            s.side_overrides[side as usize] = Some(open);
            cx.notify();
        });
    }
    window.refresh();
}

pub(crate) fn clear_side_previews(window: &mut Window, cx: &mut App) {
    if let Some(shell) = shell(window, cx) {
        let changed = shell.update(cx, |s, cx| {
            let any = s.side_overrides.iter().any(Option::is_some);
            if any {
                s.side_overrides = [None; 3];
                cx.notify();
            }
            any
        });
        if changed {
            window.refresh();
        }
    }
}

pub struct Shell {
    labels: Labels,
    labels_after_palette: bool,
    which_pending: bool,
    view: ShellView,
    chat_only: Option<((String, u32), Entity<chat::ChatView>)>,
    workspaces: Vec<AnyView>,
    branches: Vec<AnyView>,
    explorer: AnyView,
    side_sizes: [Entity<Size>; 3],
    side_overrides: [Option<bool>; 3],
    center: Vec<AnyView>,
    right: Vec<AnyView>,
    overlays: Vec<AnyView>,
    overlay_layer: Entity<ui::Overlay>,
    overview_state: Entity<overview::OverviewState>,
    review: Entity<review::Review>,
    review_bases: HashMap<EntityId, Interest<detached_core::api::SessionBase>>,
    review_previews: HashMap<EntityId, Interest<Vec<detached_core::sessions::acceptance::Row>>>,
    plugins: (kernel::calls::ScopeId, Interest<Vec<Plugin>>),
    quota: Interest<Snapshot>,
    tasks: Interest<kernel::workset::tasks::Tasks>,
    history_places: std::collections::BTreeMap<String, Vec<String>>,
    chat_history: Vec<Interest<kernel::calls::ArchiveHistory>>,
    plugin_tabs: Vec<Registration>,
    plugin_keys: Vec<(String, String)>,
    observed: HashMap<EntityId, Subscription>,
    pipelines: HashMap<(ScopeId, String), Interest<Vec<Pipeline>>>,
    remote_rounds: HashMap<(ScopeId, String), Interest<Rounds>>,
    status: Entity<StatusBar>,
    notices: Entity<Notices>,
    focus: FocusHandle,
    review_focus: FocusHandle,
    blocked: bool,
    watchers_dirty: bool,
    watchers_right_open: bool,
    cards_dirty: bool,
    turns_dirty: bool,
    events_dirty: bool,
    cached_cards: Option<(bool, Vec<data::MissionCard>, Vec<data::MissionCard>, usize)>,
    cached_turns: Option<Vec<data::LiveTurn>>,
    cached_events: Option<((u64, u64), data::RailEvents)>,
    _subscriptions: Vec<Subscription>,
}

fn session_summary(s: &session::Session) -> (bool, bool, bool) {
    (
        s.state == session::State::Running,
        s.is_working(),
        s.tasks.is_empty(),
    )
}

impl Shell {
    fn mark_dirty(&mut self) {
        self.watchers_dirty = true;
        self.cards_dirty = true;
        self.turns_dirty = true;
        self.events_dirty = true;
    }

    fn set_view(&mut self, view: ShellView, cx: &mut Context<Self>) {
        if self.view != view {
            self.watchers_dirty = true;
        }
        self.view = view;
        cx.set_global(ActiveShellView(view));
        self.status.update(cx, |_, cx| cx.notify());
    }

    fn default_focus(&self) -> &FocusHandle {
        if self.view == ShellView::Review && !self.blocked {
            &self.review_focus
        } else {
            &self.focus
        }
    }

    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let config_dir = kernel::core(cx).config_dir.clone();
        ui::theme::init(&config_dir, cx);
        ui::theme::sync(window, cx);
        let workspace = Workspace::global(cx);
        let focus = cx.focus_handle();
        let review_focus = cx.focus_handle();
        window.focus(&focus, cx);
        dock::new_window(window, cx);
        let side_sizes = SIDES.map(|side| cx.new(|cx| side.load_size(cx)));
        let overview_state = cx.new(|_| overview::OverviewState::default());
        let overlay_layer = cx.new(ui::Overlay::new);
        ui::overlay::bind_window(window, &overlay_layer, cx);
        ui::screen::init(cx);
        let scope = Workspace::get(cx).scope().clone();
        let plugin_scope = scope.id().clone();
        let plugins_interest = Interest::observe_view(
            kernel::plugins::list(cx, scope.clone()),
            true,
            |this: &mut Self, _| this.watchers_dirty = true,
            cx,
        );
        let quota = Interest::shared_view(session::limits::get(cx, scope.clone()), cx);
        let tasks = Interest::shared_view(kernel::workset::tasks::get(cx, scope), cx);
        let hosts = crate::remote::Hosts::global(cx);
        window.on_window_should_close(cx, dock::confirm_window_close);
        let mut subscriptions = vec![
            // The app's chords need focus inside the shell's key context.
            cx.on_focus_lost(window, |this, window, cx| {
                window.focus(this.default_focus(), cx);
            }),
            cx.observe_pending_input(window, |this, window, _| {
                let pending = window.has_pending_keystrokes();
                if std::mem::replace(&mut this.which_pending, pending) || pending {
                    window.refresh();
                }
            }),
            cx.observe_self(|this, cx| {
                let visible = match this.view {
                    ShellView::Overview | ShellView::Review => dock::ChatVisibility::Hidden,
                    ShellView::Session => dock::ChatVisibility::Dock,
                    ShellView::ChatOnly => this
                        .chat_only
                        .as_ref()
                        .map_or(dock::ChatVisibility::Hidden, |(key, _)| {
                            dock::ChatVisibility::Single(key.clone())
                        }),
                };
                dock::set_chat_visibility(visible, cx);
            }),
            // Deferred: dock calls back into the shell, which is mid-update here.
            cx.observe_in(&workspace, window, |this, _, window, cx| {
                this.mark_dirty();
                window.defer(cx, dock::ensure_overview);
                cx.notify();
            }),
            cx.observe(&Activity::global(cx), |this, _, cx| {
                this.events_dirty = true;
                cx.notify();
            }),
            cx.observe(&Waiting::global(cx), |this, _, cx| {
                this.cards_dirty = true;
                this.turns_dirty = true;
                this.events_dirty = true;
                cx.notify();
            }),
            cx.observe(&hosts, |this, _, cx| {
                this.mark_dirty();
                cx.notify();
            }),
            cx.observe(&kernel::settings::Settings::global(cx), |this, _, cx| {
                this.mark_dirty();
                cx.notify();
            }),
            cx.observe(&session::resources::Resources::global(cx), |this, _, cx| {
                this.turns_dirty = true;
                cx.notify();
            }),
            cx.observe(&kernel::inbox::Messages::global(cx), |this, _, cx| {
                this.watchers_dirty = true;
                this.cards_dirty = true;
                this.turns_dirty = true;
                cx.notify();
            }),
            cx.observe(&overview_state, |_, _, cx| cx.notify()),
            cx.observe_global::<kernel::chat::Chats>(|this, cx| {
                this.watchers_dirty = true;
                this.cards_dirty = true;
                this.turns_dirty = true;
                cx.notify();
            }),
            proc::observe_runs(cx),
            live::observe_all(cx, |this, cx| {
                this.watchers_dirty = true;
                this.turns_dirty = true;
                this.events_dirty = true;
                cx.notify();
            }),
            fixes::observe_all(cx, |this, cx| {
                this.watchers_dirty = true;
                this.turns_dirty = true;
                cx.notify();
            }),
            cx.subscribe_in(&workspace, window, |this, w, e: &Event, window, cx| {
                if let Event::Shown {
                    scope,
                    session,
                    doc,
                    keep,
                } = e
                {
                    if w.read(cx).scope().id() != scope || w.read(cx).session_id() != session {
                        return;
                    }
                    if this.view == ShellView::ChatOnly
                        && let Doc::Chat { repo, n } = doc.as_ref()
                        && let Some(chat) = chat::tab_session(repo, *n, cx)
                    {
                        let key = (repo.clone(), *n);
                        if this
                            .chat_only
                            .as_ref()
                            .is_none_or(|(k, v)| *k != key || !v.read(cx).shows(&chat))
                        {
                            let v = cx.new(|cx| chat::ChatView::new(chat, window, cx));
                            this.chat_only = Some((key, v));
                            this.watchers_dirty = true;
                        }
                        cx.notify();
                    } else {
                        this.set_view(ShellView::Session, cx);
                        let (scope, session, doc, keep) =
                            (scope.clone(), session.clone(), doc.as_ref().clone(), *keep);
                        window.defer(cx, move |window, cx| {
                            let w = Workspace::get(cx);
                            if *w.scope().id() == scope && w.session_id() == session {
                                dock::open_doc(doc, keep, window, cx);
                            }
                        });
                    }
                } else if matches!(e, Event::SessionChanged) {
                    this.set_view(ShellView::Session, cx);
                    this.chat_only = None;
                    this.mark_dirty();
                    window.defer(cx, dock::restore);
                } else if matches!(e, Event::Switched) {
                    this.chat_only = None;
                    this.mark_dirty();
                    this.overview_state.update(cx, |s, _| {
                        s.focused_card = None;
                        s.anchored_event = None;
                    });
                    window.defer(cx, dock::restore);
                } else if matches!(e, Event::Changed(_) | Event::Status(_)) {
                    this.mark_dirty();
                    cx.notify();
                }
            }),
            cx.observe_window_bounds(window, |this, window, cx| {
                this.labels.clear(cx);
                window.refresh();
            }),
            cx.observe_window_appearance(window, |_, window, cx| ui::theme::sync(window, cx)),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    invalidate::activated(cx);
                    cx.defer(|cx| {
                        popups::waiting_hud::dismiss(cx);
                        dock::sync_chat_visibility(cx);
                    });
                } else {
                    if this.labels.clear(cx) {
                        window.refresh();
                    }
                    invalidate::deactivated(cx);
                }
            }),
            cx.observe_window_visibility(window, |_, v, _, cx| {
                invalidate::set_visible(cx, v.is_visible());
                dock::set_visible(v.is_visible(), cx);
            }),
        ];
        subscriptions.extend(
            side_sizes
                .iter()
                .map(|size| cx.observe(size, |_, _, cx| cx.notify())),
        );
        cx.set_global(ActiveShellView(ShellView::Overview));
        let Slots {
            mut top_bar,
            overlays,
        } = cx.try_global::<Slots>().cloned().unwrap_or_default();
        top_bar.sort_by_key(|(_, order, _)| *order);
        let mut bar = |slot| {
            let views = top_bar.iter().filter(|(s, ..)| *s == slot);
            views.map(|(.., view)| view(window, cx)).collect()
        };
        let (center, right) = (bar(TopBar::Center), bar(TopBar::Right));
        Shell {
            labels: Labels::default(),
            labels_after_palette: false,
            which_pending: false,
            view: ShellView::Overview,
            chat_only: None,
            workspaces: bar(TopBar::Workspace),
            branches: bar(TopBar::Branch),
            explorer: crate::files::explorer(window, cx),
            side_sizes,
            side_overrides: [None; 3],
            center,
            right,
            overlays: overlays.iter().map(|view| view(window, cx)).collect(),
            overlay_layer,
            overview_state,
            review: cx.new(review::Review::new),
            review_bases: HashMap::new(),
            review_previews: HashMap::new(),
            plugins: (plugin_scope, plugins_interest),
            quota,
            tasks,
            history_places: Default::default(),
            chat_history: vec![],
            plugin_tabs: vec![],
            plugin_keys: vec![],
            observed: HashMap::new(),
            pipelines: HashMap::new(),
            remote_rounds: HashMap::new(),
            status: cx.new(StatusBar::new),
            notices: cx.new(Notices::new),
            focus,
            review_focus,
            blocked: false,
            watchers_dirty: true,
            watchers_right_open: false,
            cards_dirty: true,
            turns_dirty: true,
            events_dirty: true,
            cached_cards: None,
            cached_turns: None,
            cached_events: None,
            _subscriptions: subscriptions,
        }
    }

    fn sync_watchers(&mut self, right_open: bool, cx: &mut Context<Self>) {
        let scope = Workspace::get(cx).scope().clone();
        let places = chat::history_places(scope.id(), cx);
        if self.chat_history.is_empty() || &self.plugins.0 != scope.id() {
            self.chat_history = chat::session_history(scope.clone(), cx)
                .into_iter()
                .map(|r| Interest::shared_view(r, cx))
                .collect();
        } else if self.history_places != places {
            for history in &self.chat_history {
                history.refresh(cx);
            }
        }
        self.history_places = places;
        if &self.plugins.0 != scope.id() {
            self.quota = Interest::shared_view(session::limits::get(cx, scope.clone()), cx);
            self.tasks = Interest::shared_view(kernel::workset::tasks::get(cx, scope.clone()), cx);
            self.plugins = (
                scope.id().clone(),
                Interest::observe_view(
                    kernel::plugins::list(cx, scope.clone()),
                    true,
                    |this, _| this.watchers_dirty = true,
                    cx,
                ),
            );
        }
        let plugins = self.plugins.1.read(cx).value.as_deref().unwrap_or_default();
        let keys: Vec<_> = plugins
            .iter()
            .filter(|p| p.state == detached_core::plugins::State::On && !p.shadowed)
            .map(|p| (p.manifest.id.clone(), p.hash.clone()))
            .collect();
        if keys != self.plugin_keys {
            let plugins = plugins.to_vec();
            self.plugin_keys = keys;
            self.plugin_tabs = crate::plugins::register_tabs(&plugins, cx);
        }
        let mut seen = HashSet::new();
        let members = Workspace::get(cx)
            .sessions()
            .iter()
            .filter(|set| set.listed())
            .flat_map(|set| &set.members)
            .filter(|m| m.state.usable())
            .cloned()
            .collect::<Vec<_>>();
        let mut bases = HashSet::new();
        for member in members {
            let base = kernel::workset::compare_base(cx, &member);
            let id = base.entity_id();
            bases.insert(id);
            self.review_bases.entry(id).or_insert_with(|| {
                Interest::observe_view(
                    base,
                    false,
                    |this, _| {
                        this.cards_dirty = true;
                        this.watchers_dirty = true;
                    },
                    cx,
                )
            });
        }
        self.review_bases.retain(|id, _| bases.contains(id));
        let mut previews = HashSet::new();
        if matches!(self.view, ShellView::Overview | ShellView::Review) && scope.is_connected() {
            let sets: Vec<_> = Workspace::get(cx)
                .sessions()
                .iter()
                .filter(|set| set.listed() && data::has_commits_ahead(set, cx))
                .cloned()
                .collect();
            for set in sets {
                let preview = kernel::workset::acceptance::preview(cx, scope.clone(), &set);
                let id = preview.entity_id();
                previews.insert(id);
                self.review_previews.entry(id).or_insert_with(|| {
                    Interest::observe_view(preview, false, |this, _| this.cards_dirty = true, cx)
                });
            }
        }
        self.review_previews.retain(|id, _| previews.contains(id));
        let repos = data::workspace_repos(cx);
        self.remote_rounds.retain(|(id, path), _| {
            id == scope.id() && repos.iter().any(|(repo, ..)| repo == path)
        });
        if right_open {
            let with_upstream: HashSet<&str> = repos
                .iter()
                .map(|(path, ..)| path.as_str())
                .filter(|path| {
                    Repo::get(cx, path)
                        .and_then(Repo::status)
                        .is_some_and(|st| st.upstream.is_some())
                })
                .collect();
            self.pipelines
                .retain(|(id, path), _| id == scope.id() && with_upstream.contains(path.as_str()));
            for (path, ..) in &repos {
                if with_upstream.contains(path.as_str()) {
                    self.pipelines
                        .entry((scope.id().clone(), path.clone()))
                        .or_insert_with(|| {
                            Interest::observe_view(
                                kernel_forge::pipelines(cx, scope.clone(), path, None, false),
                                false,
                                |this, _| this.events_dirty = true,
                                cx,
                            )
                        });
                } else if let Some(res) = kernel_forge::loaded_pipelines(cx, path) {
                    self.watch_on(&res, &mut seen, |this| this.events_dirty = true, cx);
                }
            }
        } else {
            self.pipelines.clear();
        }
        if !scope.id().is_local() {
            for (path, ..) in &repos {
                self.remote_rounds
                    .entry((scope.id().clone(), path.clone()))
                    .or_insert_with(|| {
                        Interest::observe_view(
                            kernel_council::rounds(cx, path),
                            true,
                            |this, _| this.events_dirty = true,
                            cx,
                        )
                    });
            }
        }

        if self.view == ShellView::ChatOnly
            && let Some((_, view)) = &self.chat_only
        {
            let id = view.entity_id();
            seen.insert(id);
            self.observed.entry(id).or_insert_with(|| {
                let mut last = view.read(cx).heading(cx);
                cx.observe(view, move |_, view, cx| {
                    let next = view.read(cx).heading(cx);
                    if next != last {
                        last = next;
                        cx.notify();
                    }
                })
            });
        }
        let chat_sessions: HashSet<EntityId> = chat::open(cx)
            .into_iter()
            .flat_map(|(.., c)| {
                c.read(cx)
                    .sessions
                    .iter()
                    .map(Entity::entity_id)
                    .collect::<Vec<_>>()
            })
            .collect();
        for s in session::all(cx).collect::<Vec<_>>() {
            let id = s.entity_id();
            if chat_sessions.contains(&id) {
                continue;
            }
            seen.insert(id);
            self.observed.entry(id).or_insert_with(|| {
                let mut last = session_summary(s.read(cx));
                cx.observe(&s, move |this, s, cx| {
                    let next = session_summary(s.read(cx));
                    if next != last {
                        last = next;
                        this.cards_dirty = true;
                        this.turns_dirty = true;
                        cx.notify();
                    }
                })
            });
        }
        for c in live::all(cx) {
            self.watch_on(
                &c,
                &mut seen,
                |this| {
                    this.turns_dirty = true;
                    this.events_dirty = true;
                },
                cx,
            );
        }
        for f in fixes::all(cx).collect::<Vec<_>>() {
            self.watch_on(&f, &mut seen, |this| this.turns_dirty = true, cx);
        }
        for r in kernel::remote::Remote::all(cx) {
            self.watch_on(&r, &mut seen, Self::mark_dirty, cx);
        }
        self.observed.retain(|id, _| seen.contains(id));
    }

    fn watch_on<T: 'static>(
        &mut self,
        entity: &Entity<T>,
        seen: &mut HashSet<EntityId>,
        mut mark: impl FnMut(&mut Self) + 'static,
        cx: &mut Context<Self>,
    ) {
        let id = entity.entity_id();
        seen.insert(id);
        self.observed.entry(id).or_insert_with(|| {
            cx.observe(entity, move |this, _, cx| {
                mark(this);
                cx.notify();
            })
        });
    }

    fn overview_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.view != ShellView::Overview || self.overlay_layer.read(cx).active().is_some() {
            return;
        }
        let m = &e.keystroke.modifiers;
        if m.control || m.alt || m.platform {
            return;
        }
        let key = e.keystroke.key.as_str();
        if !matches!(key, "up" | "down" | "space" | "enter") {
            return;
        }
        let (mut cards, working) = data::mission_cards(cx);
        cards.extend(working);
        if cards.is_empty() {
            return;
        }
        let current = self.overview_state.read(cx).focused_card.clone();
        let idx = current
            .as_deref()
            .and_then(|id| cards.iter().position(|c| c.session_id == id));
        match key {
            "up" | "down" => {
                let len = cards.len() as isize;
                let next = match (idx, key) {
                    (Some(i), "down") => (i as isize + 1).rem_euclid(len) as usize,
                    (Some(i), "up") => (i as isize - 1).rem_euclid(len) as usize,
                    (None, "up") => cards.len() - 1,
                    (None, _) => 0,
                    _ => 0,
                };
                let sid = cards[next].session_id.clone();
                self.overview_state.update(cx, |st, cx| {
                    st.focused_card = Some(sid);
                    cx.notify();
                });
                cx.stop_propagation();
            }
            "space" => {
                let sid = idx
                    .map(|i| cards[i].session_id.clone())
                    .unwrap_or_else(|| cards[0].session_id.clone());
                window.defer(cx, move |w, cx| popups::open_mission_peek(sid, w, cx));
                cx.stop_propagation();
            }
            "enter" => {
                if let Some(i) = idx {
                    let sid = cards[i].session_id.clone();
                    window.defer(cx, move |w, cx| sessions::resume(&sid, w, cx));
                    cx.stop_propagation();
                }
            }
            _ => {}
        }
    }

    fn columns(&self, window: &Window, cx: &App, minimum: Pixels) -> [Option<Pixels>; 3] {
        let [list_size, files_size, right_size] = &self.side_sizes;
        let width = window.viewport_size().width;
        let empty = Workspace::get(cx).session_tab_only();
        let provision = sessions::provision::page(cx).is_some();
        let overview = self.view == ShellView::Overview;
        let review = self.view == ShellView::Review;
        let chat_only = self.view == ShellView::ChatOnly;
        let wide = width >= rail::NARROW;

        let open_side = |side: Side, default: bool| {
            self.side_overrides[side as usize]
                .or_else(|| ui_state::get(side.key_for(width, self.view), cx))
                .unwrap_or(default)
        };
        let prefers_left =
            !chat_only && open_side(Side::Sessions, wide && self.view != ShellView::Session);
        let prefers_explorer = !overview
            && !review
            && !provision
            && !empty
            && open_side(Side::Explorer, !chat_only && wide);
        let prefers_right = right_rail_allowed(self.view, cx) && open_side(Side::Right, false);

        // Reserve outer padding, left gap and the center panel's 1px left+right border.
        let left_room = width - minimum - space::MD * 3. - px(2.);
        let fit = |side: Side| self.side_overrides[side as usize] == Some(true);
        let list = prefers_left.then_some(left_room).and_then(|room| {
            Side::Sessions.open_width(list_size.read(cx), room, fit(Side::Sessions))
        });
        let left_used = if chat_only {
            px(0.)
        } else {
            list.unwrap_or(rail::WIDTH)
        };
        let files_room = if chat_only {
            left_room
        } else {
            left_room - left_used - space::MD
        };
        let files = prefers_explorer.then_some(files_room).and_then(|room| {
            Side::Explorer.open_width(files_size.read(cx), room, fit(Side::Explorer))
        });
        let files_used = files.map_or(px(0.), |w| w + space::MD);
        let right = prefers_right
            .then_some(left_room - left_used - files_used - space::MD)
            .and_then(|room| Side::Right.open_width(right_size.read(cx), room, fit(Side::Right)));
        [list, files, right]
    }

    fn title_bar(
        &self,
        waiting_count: usize,
        [files_open, right_open]: [bool; 2],
        live_turns: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);

        let needs = if waiting_count == 0 {
            ui::titled_action(
                ui::icon_button("title.needs", Icon::Bell.size(rail::ICON), cx)
                    .h(segment::height())
                    .min_w(segment::height()),
                "Needs you",
                "waiting.show",
            )
            .test_support()
            .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "waiting.show"))
        } else {
            let jump_chord = keymap::chord_for_in("waiting.show", window, cx);
            ui::titled_action(
                ui::pressable("title.needs")
                    .h(segment::height())
                    .px(space::MD)
                    .gap(space::SM)
                    .rounded(radius::ITEM)
                    .text_size(text::small())
                    .font_weight(FontWeight::MEDIUM)
                    .whitespace_nowrap()
                    .text_color(t.fg)
                    .hover(|s| s.bg(t.hover).text_color(t.fg))
                    .child("Needs you")
                    .child(ui::signal_dot(Signal::Wait, cx))
                    .child(
                        ui::metric(waiting_count.to_string(), px(0.), cx)
                            .text_size(text::label())
                            .text_color(t.fg),
                    )
                    .when(!jump_chord.is_empty(), |b| b.child(ui::kbd(jump_chord, cx))),
                format!("Needs you · {waiting_count}"),
                "waiting.show",
            )
            .test_support()
            .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "waiting.show"))
        };

        if self.view == ShellView::ChatOnly {
            let workspace = Workspace::get(cx);
            let title = self.chat_only.as_ref().map_or_else(
                || workspace.session_name().into(),
                |((repo, n), _)| {
                    let tab = chat::tab_title(repo, *n, cx);
                    if workspace.session_tab_only() {
                        tab
                    } else {
                        format!("{} / {tab}", workspace.session_name()).into()
                    }
                },
            );
            let files_chord = keymap::chord_for_in("panel.project", window, cx);
            let view = self.chat_only.as_ref().map(|(_, v)| v.clone());
            let (heading, can_continue) = view
                .as_ref()
                .map(|v| v.read(cx).heading(cx))
                .unwrap_or_default();
            let terminal = (can_continue).then(|| {
                ui::button("title.continueInTerminal", "Continue in terminal", cx)
                    .test_support()
                    .h(segment::height())
                    .on_hint_click(move |_, w, cx| {
                        if let Some(v) = &view {
                            chat::ChatView::continue_in_terminal(v, w, cx);
                        }
                    })
            });
            let (back_id, back_label) = if workspace.session_tab_only() {
                ("title.chatTab", "← Chat tab")
            } else {
                ("title.sessionRoom", "← Session room")
            };
            let back = ui::quiet_button(back_id, back_label, cx)
                .test_support()
                .aria_label(back_label)
                .h(segment::height())
                .on_hint_click(|_, w, cx| toggle_chat_only(w, cx));
            let files_btn = ui::pressable("title.files")
                .test_support()
                .role(Role::Button)
                .aria_label("Files")
                .aria_toggled(files_open.into())
                .h(segment::height())
                .px(space::MD)
                .gap(space::SM)
                .rounded(radius::ITEM)
                .text_size(text::small())
                .font_weight(FontWeight::MEDIUM)
                .text_color(if files_open { t.fg } else { t.muted })
                .when(files_open, |b| {
                    b.bg(t.active_bg).shadow(vec![ui::marker(cx)])
                })
                .when(!files_open, |b| b.hover(|s| s.bg(t.hover).text_color(t.fg)))
                .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "panel.project"))
                .child("Files")
                .when(!files_chord.is_empty(), |b| {
                    b.child(ui::kbd(files_chord, cx))
                });
            // TitleBar's inner wrapper lacks min_w_0; inset_0 keeps the row from expanding the bar.
            return TitleBar::new()
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .h(rail::titlebar())
                .pl_0()
                .bg(t.window_bg)
                .border_b_1()
                .border_color(t.line)
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_hidden()
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .overflow_hidden()
                                .items_center()
                                .gap(space::SM)
                                .px(space::LG)
                                .when(MAC, |b| b.pl(rail::TITLEBAR_MAC_PL))
                                .child(
                                    div()
                                        .flex()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .items_center()
                                        .gap(space::SM)
                                        .child(back)
                                        .child(div().flex_none().text_color(t.muted).child("·"))
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(text::small())
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.fg)
                                                .child(title),
                                        )
                                        .child(
                                            div()
                                                .id("title.chat")
                                                .test_support()
                                                .aria_label(SharedString::from(heading.clone()))
                                                .min_w_0()
                                                .truncate()
                                                .font_family(mono(cx))
                                                .text_size(text::label())
                                                .text_color(t.muted)
                                                .child(heading),
                                        )
                                        .when(crate::remote::active_host(cx).is_some(), |d| {
                                            d.children(self.workspaces.iter().cloned())
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .gap(space::SM)
                                        .children(terminal)
                                        .child(files_btn)
                                        .child(needs),
                                ),
                        ),
                );
        }

        let chat_only_btn = (self.view == ShellView::Session).then(|| {
            ui::titled_action(
                ui::quiet_button("title.chatOnly", "Chat only", cx).h(segment::height()),
                "Chat only",
                "session.chatOnly",
            )
            .test_support()
            .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "session.chatOnly"))
        });

        let right_rail_btn = right_rail_allowed(self.view, cx).then(|| {
            let a = Activity::global(cx).read(cx);
            let unread = a.unread;
            let unread_errors =
                unread > 0 && a.log.iter().any(|e| e.unread && e.level == Level::Error);
            let tip = if right_open {
                "Hide right rail"
            } else {
                "Show right rail"
            };
            let mut aria = String::from(tip);
            if live_turns > 0 {
                aria += &format!(" · {live_turns} live");
            }
            if unread > 0 {
                aria += &format!(" · {unread} unread");
            }
            let dot = if unread_errors {
                Some(Signal::Fail)
            } else if unread > 0 {
                Some(Signal::Wait)
            } else if live_turns > 0 {
                Some(Signal::Pulse)
            } else {
                None
            };
            ui::titled_action(
                ui::icon_button("title.rightRail", Icon::PanelRight.size(rail::ICON), cx),
                aria,
                "panel.rightRail",
            )
            .test_support()
            .relative()
            .aria_toggled(right_open.into())
            .when(right_open, |b| {
                b.bg(t.active_bg)
                    .text_color(t.fg)
                    .shadow(vec![ui::marker(cx)])
            })
            .when_some(dot, |b, signal| {
                b.child(
                    div()
                        .absolute()
                        .top(space::XS)
                        .right(space::XS)
                        .child(ui::signal_dot(signal, cx)),
                )
            })
            .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "panel.rightRail"))
            .child(ui::anchor("title.rightRail"))
        });

        let crumb = (self.view == ShellView::Session).then(|| breadcrumb(cx));
        let new_chord = keymap::chord_for_in("mission.new", window, cx);
        let new_mission = ui::primary_button("title.newMission", "New mission", cx)
            .test_support()
            .role(Role::Button)
            .aria_label("New mission")
            .h(segment::height())
            .px(space::LG)
            .gap(space::SM)
            .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "mission.new"))
            .when(!new_chord.is_empty(), |b| {
                b.child(kbd_primary(new_chord, cx))
            })
            .child(ui::anchor("title.newMission"));

        // TitleBar's inner wrapper lacks min_w_0; inset_0 keeps the row from expanding the bar.
        TitleBar::new()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .h(rail::titlebar())
            .pl_0()
            .bg(t.window_bg)
            .border_b_1()
            .border_color(t.line)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .overflow_hidden()
                            .items_center()
                            .gap(space::SM)
                            .px(space::LG)
                            .when(MAC, |b| b.pl(rail::TITLEBAR_MAC_PL))
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .items_center()
                                    .gap(space::SM)
                                    .children(self.workspaces.iter().cloned())
                                    .children(self.branches.iter().cloned())
                                    .children(crumb),
                            )
                            .when(!self.center.is_empty(), |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .gap(space::SM)
                                        .children(self.center.iter().cloned()),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(space::SM)
                                    .children(chat_only_btn)
                                    .child(needs)
                                    .children(self.right.iter().cloned())
                                    .children(right_rail_btn)
                                    .child(new_mission),
                            ),
                    ),
            )
    }
}

fn breadcrumb(cx: &App) -> impl IntoElement + use<> {
    let t = theme(cx);
    let w = Workspace::get(cx);
    let (name, detail, tip) = if let Some((name, _)) = sessions::provision::new_page(cx) {
        (name, String::new(), None)
    } else {
        let tab = w
            .shown()
            .filter(|doc| **doc != Doc::SessionOverview)
            .and_then(|_| {
                let (tabs, active) = dock::focused_tabs(cx);
                tabs.into_iter().nth(active).map(|(_, title)| title)
            });
        if w.session_tab_only() {
            (
                tab.unwrap_or_else(|| w.session_name().into()),
                "No repos attached".into(),
                None,
            )
        } else {
            let set = w.sessions().iter().find(|s| s.id == w.session_id());
            let n = w.session_repos().len();
            let gone = n == 0 && set.is_some_and(detached_core::sessions::Workset::worktrees_gone);
            let detail = if gone {
                "Worktree removed".into()
            } else {
                format!("{n} {}", if n == 1 { "repo" } else { "repos" })
            };
            let base = (!gone).then(|| {
                let bases: HashSet<&str> = set
                    .iter()
                    .flat_map(|s| &s.members)
                    .map(|m| m.base_sha.as_str())
                    .collect();
                match bases.into_iter().collect::<Vec<_>>()[..] {
                    [base] => Some(base[..base.len().min(7)].to_owned()),
                    _ => None,
                }
            });
            let base = base.flatten();
            let name = w.session_name().to_owned();
            let tip = (tab.is_some() || base.is_some()).then(|| {
                let mut parts = vec![match &tab {
                    Some(tab) => format!("{name} / {tab}"),
                    None => name.clone(),
                }];
                parts.push(detail.clone());
                if let Some(sha) = base {
                    parts.push(format!("base {sha}"));
                }
                SharedString::from(parts.join(" · "))
            });
            (name, detail, tip)
        }
    };
    let label = if detail.is_empty() {
        name.clone()
    } else {
        format!("{name} {detail}")
    };
    div()
        .id("title.session")
        .test_support()
        .aria_label(SharedString::from(label))
        .when_some(tip, |d, tip| {
            d.tooltip(move |window, cx| {
                let tip = tip.clone();
                Tooltip::element(move |_, _| tip.clone().test_text(tip.clone())).build(window, cx)
            })
        })
        .flex()
        .min_w_0()
        .items_center()
        .gap(space::SM)
        .text_size(text::small())
        .child(div().text_color(t.muted).child("/"))
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.fg)
                .child(name),
        )
        .when(!detail.is_empty(), |d| {
            d.child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_family(mono(cx))
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(detail),
            )
        })
}

fn kbd_primary(chord: impl Into<SharedString>, cx: &App) -> gpui_kit::Div {
    let t = theme(cx);
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .px(space::XS)
        .rounded(radius::KBD)
        .border_1()
        .border_color(t.primary_fg.opacity(0.28))
        .bg(t.primary_fg.opacity(0.16))
        .font_family(mono(cx))
        .text_size(text::label())
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.primary_fg)
        .child(chord.into())
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let review = self.view == ShellView::Review;
        if !review && self.review.read(cx).active() {
            self.review.update(cx, |r, cx| r.release(cx));
        }
        let creating = sessions::provision::page(cx).is_some();
        let [list, files, right_col] = self.columns(window, cx, dock::minimum_width(cx));
        let right_open = right_col.is_some();
        if self.watchers_dirty || self.watchers_right_open != right_open {
            if right_open && !self.watchers_right_open {
                self.events_dirty = true;
            }
            self.watchers_dirty = false;
            self.watchers_right_open = right_open;
            self.sync_watchers(right_open, cx);
        }
        let chat_only = self.view == ShellView::ChatOnly;
        let need_cards = self.view == ShellView::Overview || list.is_some();
        if self.cards_dirty
            || self
                .cached_cards
                .as_ref()
                .is_none_or(|(detailed, ..)| need_cards && !*detailed)
        {
            self.cards_dirty = false;
            let (ready, working, ready_count) = if need_cards {
                let (r, w) = data::mission_cards(cx);
                let n = r.len();
                (r, w, n)
            } else {
                (vec![], vec![], data::ready_count(cx))
            };
            self.cached_cards = Some((need_cards, ready, working, ready_count));
        }
        let need_turns = !chat_only && !review;
        if need_turns && (self.turns_dirty || self.cached_turns.is_none()) {
            self.turns_dirty = false;
            self.cached_turns = Some(data::live_turns(cx));
        }
        let active_host = crate::remote::active_host(cx);
        let link_banner = active_host
            .as_ref()
            .and_then(|h| remote_state::link_banner(h, cx));
        let blocking = active_host
            .as_ref()
            .and_then(|h| remote_state::blocking_view(h, cx));
        let blocked = blocking.is_some();
        self.blocked = blocked;
        if !chat_only && !blocked && right_open {
            let events_rev = data::event_state_rev(cx);
            if self.events_dirty
                || self
                    .cached_events
                    .as_ref()
                    .is_none_or(|(rev, _)| *rev != events_rev)
            {
                self.events_dirty = false;
                let events = data::right_rail_events(cx);
                self.cached_events = Some((data::event_state_rev(cx), events));
            }
        }

        let [list_size, files_size, right_size] = &self.side_sizes;
        let t = theme(cx);
        let waiting = Waiting::get(cx).entries().cloned().collect::<Vec<_>>();
        let attention = sessions::attention::pending(cx);
        let waiting_count = waiting.len() + attention.len();
        let (ready_cards, working_cards, ready_count) = match &self.cached_cards {
            Some((_, ready, working, count)) => (ready.as_slice(), working.as_slice(), *count),
            None => (&[][..], &[][..], 0),
        };
        let turns: &[data::LiveTurn] = if need_turns {
            self.cached_turns.as_deref().unwrap_or(&[])
        } else {
            &[]
        };
        let live_turns_count = turns.len();
        let slim_zone = (!chat_only && list.is_none()).then(|| {
            div()
                .flex_none()
                .h_full()
                .mr(space::MD)
                .child(rails::slim_left(
                    self.view,
                    waiting_count,
                    ready_count,
                    !creating
                        && !review
                        && files.is_none()
                        && !Workspace::get(cx).session_tab_only(),
                    cx,
                ))
        });

        let left_pane = (!chat_only).then(|| {
            Side::Sessions
                .pane(list_size, list)
                .when(list.is_some(), |pane| {
                    let workspace = Workspace::get(cx);
                    let scope = workspace.scope().id();
                    let focus_keys = std::iter::once(detached_core::sessions::MAIN)
                        .chain(
                            workspace
                                .sessions()
                                .iter()
                                .filter(|s| s.visible())
                                .map(|s| s.id.as_str()),
                        )
                        .map(|id| (id.to_owned(), scope.ui_key("rail.session.focus", &[id])))
                        .collect::<Vec<_>>();
                    let row_focus = focus_keys
                        .into_iter()
                        .map(|(id, key)| {
                            let state = window.use_keyed_state(key, cx, |window, cx| {
                                let mut make = |cx: &mut Context<SessionRowFocus>| {
                                    let handle = cx.focus_handle().tab_index(0).tab_stop(true);
                                    let subs = [
                                        cx.on_focus_in(&handle, window, |_, window, cx| {
                                            window.refresh();
                                            cx.notify();
                                        }),
                                        cx.on_focus_out(&handle, window, |_, _, window, cx| {
                                            window.refresh();
                                            cx.notify();
                                        }),
                                    ];
                                    (handle, subs)
                                };
                                let (row, [r1, r2]) = make(cx);
                                let (rename, [n1, n2]) = make(cx);
                                let (chat, [c1, c2]) = make(cx);
                                SessionRowFocus {
                                    row,
                                    rename,
                                    chat,
                                    _subscriptions: [r1, r2, n1, n2, c1, c2],
                                }
                            });
                            let s = state.read(cx);
                            let focus = rails::SessionFocus {
                                row: s.row.clone(),
                                rename: s.rename.clone(),
                                chat: s.chat.clone(),
                                action_focused: s.rename.is_focused(window)
                                    || s.chat.is_focused(window),
                            };
                            (id, focus)
                        })
                        .collect::<HashMap<_, _>>();
                    let keyboard_row = window
                        .last_input_was_keyboard()
                        .then(|| {
                            row_focus
                                .iter()
                                .find(|(_, focus)| focus.row.is_focused(window))
                        })
                        .flatten()
                        .map(|(id, _)| id.as_str());
                    let plugins = self
                        .plugins
                        .1
                        .loaded(cx)
                        .and_then(|r| r.value.as_deref())
                        .unwrap_or_default();
                    pane.mr(space::MD).in_gap(space::MD).child(rails::full_left(
                        rails::LeftData {
                            view: self.view,
                            explorer_open: files.is_some(),
                            narrow: list.is_some_and(|width| width < theme::scale(px(245.))),
                            waiting_count,
                            waiting: &waiting,
                            attention: &attention,
                            overview: &self.overview_state,
                            row_focus: &row_focus,
                            keyboard_row,
                            ready_count,
                            plugins,
                            quota: self.quota.read(cx).value.as_ref(),
                        },
                        cx,
                    ))
                })
        });

        if review && !blocked && self.focus.is_focused(window) {
            let focus = self.review_focus.clone();
            window.defer(cx, move |window, cx| window.focus(&focus, cx));
        }

        let explorer =
            (!blocked && !creating && !review && self.view != ShellView::Overview).then(|| {
                Side::Explorer
                    .pane(files_size, files)
                    .when(files.is_some(), |pane| {
                        pane.mr(space::MD).child(
                            div()
                                .id("session.explorer")
                                .test_support()
                                .size_full()
                                .child(
                                    ui::panel(div(), cx)
                                        .size_full()
                                        .overflow_hidden()
                                        .child(self.explorer.clone()),
                                ),
                        )
                    })
            });

        let center_body: gpui_kit::AnyElement = match blocking {
            Some(view) => view,
            None => match self.view {
                ShellView::Review => div()
                    .key_context(keymap::REVIEW)
                    .track_focus(&self.review_focus)
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .child(self.review.clone())
                    .into_any_element(),
                ShellView::Overview => {
                    let center_w = window.viewport_size().width
                        - list.unwrap_or(rail::WIDTH)
                        - right_col.unwrap_or_default();
                    overview::render(
                        &waiting,
                        &attention,
                        (ready_cards, working_cards),
                        live_turns_count,
                        center_w >= rail::TWO_COL,
                        &self.overview_state,
                        cx,
                    )
                }
                ShellView::ChatOnly => {
                    let chat_view = self.chat_only.as_ref().map(|(_, v)| v.clone());
                    div()
                        .id("chat.only")
                        .test_support()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .children(chat_view)
                        .into_any_element()
                }
                ShellView::Session => {
                    let dock = dock::area(window, cx);
                    div()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .child(dock)
                        .into_any_element()
                }
            },
        };

        let event_popover_open =
            self.overlay_layer.read(cx).active() == Some(popups::event_popover::ID);
        let empty_events = data::RailEvents {
            recent: vec![],
            older: vec![],
        };
        let right_zone = (!chat_only && !blocked).then(|| {
            let events = if right_open {
                self.cached_events
                    .as_ref()
                    .map_or(&empty_events, |(_, e)| e)
            } else {
                &empty_events
            };
            let overview = self.overview_state.read(cx);
            let anchored = overview.anchored_event.clone();
            let show_all_events = overview.show_all_events;
            if event_popover_open
                && (!right_open
                    || anchored
                        .as_deref()
                        .is_some_and(|id| !events.contains_id(id, show_all_events)))
            {
                window.defer(cx, close_overlay);
            }
            Side::Right
                .pane(right_size, right_col)
                .when_some(right_col, |pane, w| {
                    pane.ml(space::MD).child(rails::right_rail(
                        turns,
                        events,
                        show_all_events,
                        anchored.as_deref(),
                        w,
                        window,
                        cx,
                    ))
                })
        });

        if std::mem::take(&mut self.labels_after_palette) {
            // Wait for the underlying controls to paint after the palette closes.
            window.on_next_frame(|window, cx| actions::dispatch(window, cx, "hints.open"));
        }
        let label_scroll = cx.listener(|this, _, w, cx| {
            if this.labels.clear(cx) {
                w.refresh();
            }
        });
        let labels = self.labels.render(window, cx, label_scroll);

        div()
            .key_context(keymap::CONTEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::overview_key))
            .capture_any_mouse_down(cx.listener(|this, _, w, cx| {
                keymap::DoubleShift::reset(cx);
                if this.labels.clear(cx) {
                    w.refresh();
                }
            }))
            .capture_key_down(|e, w, cx| {
                if e.keystroke.key == "escape" && cx.stop_active_drag(w) {
                    cx.stop_propagation();
                }
            })
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(t.window_bg)
            .text_color(t.fg)
            .text_size(text::body())
            .line_height(relative(1.4))
            .font_weight(FontWeight::NORMAL)
            .child(self.title_bar(
                waiting_count,
                [files.is_some(), right_open],
                live_turns_count,
                window,
                cx,
            ))
            .children(link_banner)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .p(space::MD)
                    .children(slim_zone)
                    .children(left_pane)
                    .children(explorer)
                    .child(
                        div()
                            .id("shell.center")
                            .test_support()
                            .relative()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .map(|d| ui::panel(d, cx).overflow_hidden())
                            .child(center_body)
                            .child(self.status.clone()),
                    )
                    .children(right_zone),
            )
            .children(self.overlays.iter().cloned())
            .child(self.overlay_layer.clone())
            .child(self.notices.clone())
            .children(labels)
            .children(key_hints::which_key(keymap::continuations(window, cx), cx))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use detached_core::git::testutil::Sandbox;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{ElementId, TestAppContext};
    use tempfile::TempDir;

    use super::*;
    use kernel::activity::{Activity, Level, Notice};
    use kernel::ui_state;

    /// The shell over a config with no folders.
    fn open_shell(cx: &mut TestAppContext) -> (TempDir, AnyWindowHandle) {
        let Sandbox { dir, state } = Sandbox::new();
        // The workspace's first refresh runs on core threads.
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            // The test clock stands still, so an animation would stay on its first frame.
            cx.set_reduce_motion(true);
            actions::init(cx);
            ui_state::init(dir.path(), cx);
            keymap::bind(&BTreeMap::new(), cx);
            kernel::init(Arc::new(state), cx);
            crate::register(cx);
        });
        let window = cx.update(open).unwrap();
        (dir, window)
    }

    fn act<R>(
        cx: &mut TestAppContext,
        w: AnyWindowHandle,
        f: impl FnOnce(&mut Window, &mut App) -> R,
    ) -> R {
        let r = cx.update_window(w, |_, window, cx| f(window, cx)).unwrap();
        cx.run_until_parked();
        r
    }

    fn checked(cx: &mut TestAppContext, w: AnyWindowHandle, id: &'static str) -> Option<bool> {
        act(cx, w, |window, cx| {
            window.render_frame(cx);
            window.try_find(id).and_then(|e| e.checked())
        })
    }

    fn activity<R>(
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut Activity, &mut Context<Activity>) -> R,
    ) -> R {
        cx.update(|cx| Activity::global(cx).update(cx, f))
    }

    #[gpui_kit::test]
    fn a_closed_shell_is_not_the_main_window(cx: &mut TestAppContext) {
        let (_dir, w) = open_shell(cx);
        act(cx, w, |window, cx| {
            cx.set_quit_mode(gpui_kit::QuitMode::Explicit);
            window.activate_window();
        });
        assert_eq!(cx.read(main_window), Some(w));
        act(cx, w, |window, _| window.remove_window());
        assert_eq!(cx.read(main_window), None);
    }

    #[gpui_kit::test]
    fn the_shell_takes_focus_back_so_its_chords_keep_working(cx: &mut TestAppContext) {
        let (_dir, w) = open_shell(cx);
        act(cx, w, |window, cx| {
            set_side(Side::Explorer, false, window, cx);
            window.blur(cx);
        });
        act(cx, w, |window, cx| window.render_frame(cx));
        act(cx, w, |window, cx| window.press("secondary-1", cx));
        assert_eq!(checked(cx, w, "tree.files"), Some(true));
    }

    #[gpui_kit::test]
    fn a_status_error_opens_its_full_text_and_copies_without_dismissing(cx: &mut TestAppContext) {
        let (_dir, w) = open_shell(cx);
        let full = format!(
            "Could not update the checkout: {}",
            "Git detail. ".repeat(40)
        );
        activity(cx, |a, cx| a.say(full.clone(), true, cx));
        act(cx, w, |window, cx| window.click("status.message", cx));
        let (title, detail) = cx.pending_prompt().expect("error details");
        assert_eq!(title, "Error details");
        assert_eq!(detail, full);

        activity(cx, |a, cx| a.say("A newer failure", true, cx));
        cx.simulate_prompt_answer("Copy");
        cx.run_until_parked();
        let copied = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
        assert_eq!(copied.as_deref(), Some(full.as_str()));
        assert_eq!(
            activity(cx, |a, _| a.message.as_ref().map(|m| m.text.clone())).as_deref(),
            Some("A newer failure")
        );
        act(cx, w, |window, cx| {
            window.click("status.dismiss_message", cx)
        });
        assert!(activity(cx, |a, _| a.message.is_none()));
    }

    #[gpui_kit::test]
    fn the_message_clears_on_click_and_a_notice_on_close(cx: &mut TestAppContext) {
        let (_dir, w) = open_shell(cx);
        activity(cx, |s, cx| s.say("Fetched 3 of 3 repositories", false, cx));
        act(cx, w, |window, cx| window.click("status.message", cx));
        assert_eq!(activity(cx, |s, _| s.message.clone()), None);

        let id = activity(cx, |s, cx| {
            s.notify(
                Notice {
                    level: Level::Warn,
                    title: "Fetch all: 1 not updated".into(),
                    body: Some("a: diverged".into()),
                    ..Notice::default()
                },
                cx,
            )
        });
        let notice = ElementId::from(("notice", id as usize));
        act(cx, w, |window, cx| {
            window.render_frame(cx);
            assert!(window.find(notice.clone()).visible());
            window.within(notice).click("close", cx)
        });
        assert!(activity(cx, |s, _| s.notices.is_empty()));
    }

    #[gpui_kit::test]
    fn a_running_op_shows_in_the_status_bar_until_cancelled(cx: &mut TestAppContext) {
        let (_dir, w) = open_shell(cx);
        let task = activity(cx, |s, cx| {
            s.run_op(
                "/r",
                "Fetch",
                |core, id, progress| {
                    progress("Receiving objects");
                    core.op(id, |cancel| {
                        while !cancel.load(std::sync::atomic::Ordering::Relaxed) {
                            std::hint::spin_loop();
                        }
                    })
                },
                cx,
            )
        });
        let id = activity(cx, |s, _| s.ops[0].id) as usize;
        let start = Instant::now();
        while activity(cx, |s, _| s.ops[0].line.is_empty()) {
            assert!(
                start.elapsed() < detached_core::testutil::scaled(Duration::from_secs(10)),
                "no progress"
            );
            let tick = cx.executor().timer(Duration::from_millis(10));
            cx.foreground_executor().block_test(tick);
        }
        act(cx, w, |window, cx| {
            window.render_frame(cx);
            window.click(("op.cancel", id), cx)
        });
        cx.foreground_executor().block_test(task);
        cx.run_until_parked();
        assert!(activity(cx, |s, _| s.ops.is_empty()));
    }
}
