//! The Stillness three-zone window: title bar, left rail (full or slim), center (Overview or
//! session dock), right rail (Working now, Events, Processes), overlay layer and notices.

mod data;
mod overview;
pub(crate) mod popups;
mod rails;

use std::collections::{HashMap, HashSet};

use detached_core::docs::Docs;
use detached_core::plugins::Plugin;
use gpui_kit::base::{Root, TestSupportExt};
use gpui_kit::component::TitleBar;
use gpui_kit::{
    AnyView, AnyWindowHandle, App, AppContext, Context, Entity, EntityId, FocusHandle, FontWeight,
    Global, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Render, Role,
    SharedString, StatefulInteractiveElement, Styled, Subscription, TitlebarOptions, Window,
    WindowBounds, WindowDecorations, WindowOptions, div, point, prelude::FluentBuilder, px,
    relative, size,
};
use kernel::activity::Activity;
use kernel::council::{self, Rounds, fixes, live};
use kernel::doc::Doc;
use kernel::resource::Interest;
use kernel::workspace::{Event, Workspace};
use kernel::{forge as kernel_forge, invalidate, proc, session, ui_state};

use crate::actions::{self, Group, Registration};
use crate::notices::Notices;
use crate::status_bar::StatusBar;
use crate::ui::grip::{Pane, Size};
use crate::ui::theme::{mono, rail, segment};
use crate::ui::{self, Signal, radius, space, text, theme};
use crate::{chat, dock, keymap, sessions};

const MAC: bool = cfg!(target_os = "macos");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopBar {
    Workspace,
    Branch,
    /// The MR chip and the pipeline badge, after the branch widget.
    Center,
    Search,
    /// Fetch and pull.
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellView {
    Overview,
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

impl Global for Slots {}

/// Registers shell navigation actions before the window opens.
pub fn register(cx: &mut App) -> Vec<Registration> {
    vec![
        actions::register(cx, "needs.jump", "Needs you", Group::Navigate, jump_waiting),
        actions::register(cx, "panel.overview", "Overview", Group::View, show_overview),
        actions::register(cx, "panel.review", "Review", Group::View, open_review),
        actions::register(
            cx,
            "panel.rightRail",
            "Show or Hide Right Rail",
            Group::View,
            |w, cx| toggle_side(Side::Right, w, cx),
        ),
        actions::register(
            cx,
            "session.chatOnly",
            "Chat Only",
            Group::View,
            toggle_chat_only,
        ),
        actions::register(
            cx,
            "peek.toggle",
            "Quick Look / Peek",
            Group::View,
            popups::peek_toggle,
        ),
    ]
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
            Self::Explorer => (288., 248., 520.),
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

    fn open_width(self, size: &Size, room: Pixels) -> Option<Pixels> {
        let (_, min, max) = self.limits();
        let preferred = size.pixels(min, max);
        if preferred <= room {
            Some(preferred)
        } else if size.fit_to_room && px(min) <= room {
            Some(room)
        } else {
            None
        }
    }

    fn pane(self, size: &Entity<Size>, width: Option<Pixels>) -> Pane {
        let (default, min, max) = self.limits();
        // A zero-width pane still receives drag events after folding.
        ui::pane(self.size_key(), self.edge(), default, min, max)
            .with_size(size.clone(), width.unwrap_or_default(), width.is_some())
            .h_full()
    }

    fn key_for(self, width: Pixels, view: ShellView, creating: bool) -> &'static str {
        let narrow = width < rail::NARROW;
        let overview = match self {
            Self::Sessions => view == ShellView::Overview || creating,
            Self::Right => view == ShellView::Overview,
            Self::Explorer => false,
        };
        match (self, view, overview, narrow) {
            (Self::Sessions, _, true, false) => "shell.left.overview",
            (Self::Sessions, _, true, true) => "shell.left.overview.narrow",
            (Self::Sessions, _, false, false) => "session.list.open",
            (Self::Sessions, _, false, true) => "session.list.open.narrow",
            (Self::Explorer, ShellView::ChatOnly, _, false) => "shell.chatOnly.explorer",
            (Self::Explorer, ShellView::ChatOnly, _, true) => "shell.chatOnly.explorer.narrow",
            (Self::Explorer, _, _, false) => "session.explorer.open",
            (Self::Explorer, _, _, true) => "session.explorer.open.narrow",
            (Self::Right, _, true, false) => "shell.right.open",
            (Self::Right, _, true, true) => "shell.right.open.narrow",
            (Self::Right, _, false, false) => "shell.right.session",
            (Self::Right, _, false, true) => "shell.right.session.narrow",
        }
    }
}

const SIDES: [Side; 3] = [Side::Sessions, Side::Explorer, Side::Right];

fn shell(window: &Window, cx: &App) -> Option<Entity<Shell>> {
    let root = window.root::<Root>()??;
    root.read(cx).view().clone().downcast().ok()
}

pub(crate) fn show_overview(window: &mut Window, cx: &mut App) {
    sessions::provision::dismiss_new(cx);
    if let Some(shell) = shell(window, cx) {
        shell.update(cx, |s, cx| {
            s.view = ShellView::Overview;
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
            s.view = ShellView::Session;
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
        s.view = ShellView::ChatOnly;
        let key = (repo.clone(), n);
        let view = match &s.chat_only {
            Some((k, v)) if *k == key => v.clone(),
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
    if is_chat_only(window, cx) {
        enter_session(window, cx);
        window.refresh();
    } else {
        enter_chat_only(window, cx);
    }
}

fn jump_waiting(window: &mut Window, cx: &mut App) {
    popups::toggle_ask_sheet(window, cx);
}

pub(crate) fn current_view(window: &Window, cx: &App) -> Option<ShellView> {
    shell(window, cx).map(|s| s.read(cx).view)
}

pub(crate) fn overlay_active(window: &Window, cx: &App) -> Option<String> {
    shell(window, cx)
        .and_then(|s| s.read(cx).overlay_layer.read(cx).active().map(String::from))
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

pub(crate) fn loaded_signals(
    window: &Window,
    cx: &App,
) -> (Vec<data::StaleDoc>, Vec<data::ReadyFix>) {
    shell(window, cx).map_or_else(Default::default, |s| s.read(cx).loaded_signals(cx))
}

pub(crate) fn mission_peek_snapshot(
    session_id: &str,
    window: &Window,
    cx: &App,
) -> Option<(usize, usize, data::MissionPeekData)> {
    let shell = shell(window, cx)?;
    let s = shell.read(cx);
    let (stale, fixes) = s.loaded_signals(cx);
    let waiting = data::waiting_items(cx, &stale, &fixes);
    let (mut ready, working) = data::mission_cards(cx, &waiting);
    ready.extend(working);
    if ready.is_empty() {
        return None;
    }
    let idx = ready
        .iter()
        .position(|c| c.session_id == session_id)
        .unwrap_or(0);
    let peek = data::mission_peek_data(cx, &ready[idx], &waiting, &s.rounds);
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

pub(crate) fn ignore_stale_doc(repo: String, path: String, window: &Window, cx: &mut App) {
    if let Some(shell) = shell(window, cx) {
        let state = shell.read(cx).overview_state.clone();
        state.update(cx, |st, cx| {
            st.ignored_docs.insert((repo, path));
            cx.notify();
        });
    }
}

fn open_review(window: &mut Window, cx: &mut App) {
    let Some(shell) = shell(window, cx) else {
        return;
    };
    let ready = {
        let s = shell.read(cx);
        let (stale, fixes) = s.loaded_signals(cx);
        let waiting = data::waiting_items(cx, &stale, &fixes);
        data::mission_cards(cx, &waiting).0
    };
    if let Some(card) = ready.first() {
        sessions::select(&card.session_id, window, cx);
        dock::open_doc(Doc::SessionOverview, true, window, cx);
    } else {
        show_overview(window, cx);
        Activity::global(cx).update(cx, |a, cx| a.say("No missions ready to review", false, cx));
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

pub(crate) fn side_open(side: Side, window: &Window, cx: &App) -> bool {
    window_columns(window, cx, dock::minimum_width(cx))[side as usize].is_some()
}

pub(crate) fn set_side(side: Side, open: bool, window: &mut Window, cx: &mut App) {
    let (view, creating) = shell(window, cx).map_or((ShellView::Session, false), |s| {
        (s.read(cx).view, sessions::provision::page(cx).is_some())
    });
    ui_state::set(
        side.key_for(window.viewport_size().width, view, creating),
        open,
        cx,
    );
    if let Some(shell) = shell(window, cx) {
        let size = shell.read(cx).side_sizes[side as usize].clone();
        size.update(cx, |size, _| size.fit_to_room = open);
    }
    window.refresh();
}

pub(crate) fn toggle_side(side: Side, window: &mut Window, cx: &mut App) {
    set_side(side, !side_open(side, window, cx), window, cx);
}

pub struct Shell {
    view: ShellView,
    chat_only: Option<((String, u32), Entity<chat::ChatView>)>,
    workspaces: Vec<AnyView>,
    branches: Vec<AnyView>,
    explorer: AnyView,
    side_sizes: [Entity<Size>; 3],
    center: Vec<AnyView>,
    search: Vec<AnyView>,
    right: Vec<AnyView>,
    overlays: Vec<AnyView>,
    overlay_layer: Entity<ui::Overlay>,
    overview_state: Entity<overview::OverviewState>,
    plugins: (Option<String>, Interest<Vec<Plugin>>),
    docs: HashMap<String, Interest<Docs>>,
    rounds: HashMap<String, Interest<Rounds>>,
    observed: HashMap<EntityId, Subscription>,
    status: Entity<StatusBar>,
    notices: Entity<Notices>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let config_dir = kernel::core(cx).config_dir.clone();
        ui::theme::init(&config_dir, cx);
        ui::theme::sync(window, cx);
        let workspace = Workspace::global(cx);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        dock::new_window(window, cx);
        let side_sizes = SIDES.map(|side| cx.new(|cx| side.load_size(cx)));
        let overview_state = cx.new(|_| overview::OverviewState::default());
        let overlay_layer = cx.new(ui::Overlay::new);
        let ws_id = Workspace::get(cx).id().map(str::to_owned);
        let plugins_interest = Interest::view(kernel::plugins::list(cx, ws_id.as_deref()), cx);
        window.on_window_should_close(cx, dock::confirm_window_close);
        let mut subscriptions = vec![
            // The app's chords need focus inside the shell's key context.
            cx.on_focus_lost(window, |this, window, cx| window.focus(&this.focus, cx)),
            cx.observe(&workspace, |_, _, cx| cx.notify()),
            cx.observe(&Activity::global(cx), |_, _, cx| cx.notify()),
            cx.observe(&overview_state, |_, _, cx| cx.notify()),
            chat::observe_open(cx),
            proc::observe_runs(cx),
            live::observe_runs(cx),
            fixes::observe_runs(cx),
            cx.subscribe_in(&workspace, window, |this, w, e: &Event, window, cx| {
                if let (Event::Shown { keep }, Some(doc)) = (e, w.read(cx).shown().cloned()) {
                    if this.view == ShellView::ChatOnly
                        && let Doc::Chat { ref repo, n } = doc
                    {
                        let chat = chat::session(repo, n, cx);
                        let key = (repo.clone(), n);
                        if this.chat_only.as_ref().is_none_or(|(k, _)| *k != key) {
                            let v = cx.new(|cx| chat::ChatView::new(chat, window, cx));
                            this.chat_only = Some((key, v));
                        }
                        cx.notify();
                    } else {
                        this.view = ShellView::Session;
                        dock::open_doc(doc, *keep, window, cx);
                    }
                } else if matches!(e, Event::SessionChanged) {
                    this.view = ShellView::Session;
                    this.chat_only = None;
                    dock::restore(window, cx);
                } else if matches!(e, Event::Switched) {
                    this.chat_only = None;
                    dock::restore(window, cx);
                }
            }),
            cx.observe_window_bounds(window, |_, window, _| window.refresh()),
            cx.observe_window_appearance(window, |_, window, cx| ui::theme::sync(window, cx)),
            cx.observe_window_activation(window, |_, window, cx| {
                if window.is_window_active() {
                    invalidate::activated(cx);
                } else {
                    invalidate::deactivated(cx);
                }
            }),
            cx.observe_window_visibility(window, |_, v, _, cx| {
                invalidate::set_visible(cx, v.is_visible())
            }),
        ];
        subscriptions.extend(
            side_sizes
                .iter()
                .map(|size| cx.observe(size, |_, _, cx| cx.notify())),
        );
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
            view: ShellView::Overview,
            chat_only: None,
            workspaces: bar(TopBar::Workspace),
            branches: bar(TopBar::Branch),
            search: bar(TopBar::Search),
            explorer: crate::files::explorer(window, cx),
            side_sizes,
            center,
            right,
            overlays: overlays.iter().map(|view| view(window, cx)).collect(),
            overlay_layer,
            overview_state,
            plugins: (ws_id, plugins_interest),
            docs: HashMap::new(),
            rounds: HashMap::new(),
            observed: HashMap::new(),
            status: cx.new(StatusBar::new),
            notices: cx.new(Notices::new),
            focus,
            _subscriptions: subscriptions,
        }
    }

    fn sync_watchers(&mut self, cx: &mut Context<Self>) {
        let ws = Workspace::get(cx).id().map(str::to_owned);
        if self.plugins.0 != ws {
            self.plugins = (
                ws.clone(),
                Interest::view(kernel::plugins::list(cx, ws.as_deref()), cx),
            );
        }
        let repos = data::workspace_repos(cx);
        let active_paths: HashSet<String> = repos.iter().map(|(p, ..)| p.clone()).collect();
        self.docs.retain(|p, _| active_paths.contains(p));
        self.rounds.retain(|p, _| active_paths.contains(p));
        let mut seen = HashSet::new();
        for path in active_paths {
            self.docs
                .entry(path.clone())
                .or_insert_with(|| Interest::view(kernel::docs::get(cx, &path), cx));
            self.rounds
                .entry(path.clone())
                .or_insert_with(|| Interest::view(council::rounds(cx, &path), cx));
            if let Some(res) = kernel_forge::loaded_pipelines(cx, &path) {
                self.watch(&res, &mut seen, cx);
            }
        }

        for (_, _, c) in chat::open(cx) {
            self.watch(&c, &mut seen, cx);
        }
        for s in session::all(cx) {
            self.watch(&s, &mut seen, cx);
        }
        for p in proc::all(cx) {
            self.watch(&p, &mut seen, cx);
        }
        for c in live::all(cx) {
            self.watch(&c, &mut seen, cx);
        }
        for f in fixes::all(cx) {
            self.watch(&f, &mut seen, cx);
        }
        self.observed.retain(|id, _| seen.contains(id));
    }

    fn watch<T: 'static>(
        &mut self,
        entity: &Entity<T>,
        seen: &mut HashSet<EntityId>,
        cx: &mut Context<Self>,
    ) {
        let id = entity.entity_id();
        seen.insert(id);
        self.observed
            .entry(id)
            .or_insert_with(|| cx.observe(entity, |_, _, cx| cx.notify()));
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
        let (stale, fixes) = self.loaded_signals(cx);
        let waiting = data::waiting_items(cx, &stale, &fixes);
        let (mut cards, working) = data::mission_cards(cx, &waiting);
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
                    window.defer(cx, move |w, cx| {
                        sessions::select(&sid, w, cx);
                        dock::open_doc(Doc::SessionOverview, true, w, cx);
                    });
                    cx.stop_propagation();
                }
            }
            _ => {}
        }
    }

    fn loaded_signals(&self, cx: &App) -> (Vec<data::StaleDoc>, Vec<data::ReadyFix>) {
        let repos = data::workspace_repos(cx);
        let ignored = &self.overview_state.read(cx).ignored_docs;
        let stale = data::collect_stale_docs(&repos, &self.docs, ignored, cx);
        let fixes = data::collect_ready_fixes(&repos, &self.rounds, cx);
        (stale, fixes)
    }

    fn columns(&self, window: &Window, cx: &App, minimum: Pixels) -> [Option<Pixels>; 3] {
        let [list_size, files_size, right_size] = &self.side_sizes;
        let width = window.viewport_size().width;
        let creating = sessions::provision::page(cx).is_some();
        let overview = self.view == ShellView::Overview;
        let chat_only = self.view == ShellView::ChatOnly;
        let wide = width >= rail::NARROW;

        let prefers_left = !chat_only
            && ui_state::get(Side::Sessions.key_for(width, self.view, creating), cx)
                .unwrap_or((overview || creating) && wide);
        let prefers_explorer = !overview
            && !creating
            && ui_state::get(Side::Explorer.key_for(width, self.view, creating), cx)
                .unwrap_or(!chat_only && wide);
        let prefers_right = !creating
            && !chat_only
            && ui_state::get(Side::Right.key_for(width, self.view, creating), cx)
                .unwrap_or(overview && wide);

        // Reserve outer padding, left gap and the center panel's 1px left+right border.
        let left_room = width - minimum - space::MD * 3. - px(2.);
        let list = prefers_left
            .then_some(left_room)
            .and_then(|room| Side::Sessions.open_width(list_size.read(cx), room));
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
        let files = prefers_explorer
            .then_some(files_room)
            .and_then(|room| Side::Explorer.open_width(files_size.read(cx), room));
        let files_used = files.map_or(px(0.), |w| w + space::MD);
        let right = prefers_right
            .then_some(left_room - left_used - files_used - space::MD)
            .and_then(|room| Side::Right.open_width(right_size.read(cx), room));
        [list, files, right]
    }

    fn title_bar(
        &self,
        waiting_count: usize,
        files_open: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let host = data::remote_host(cx).map(|h| {
            let dot = if h.connected {
                Signal::Ready
            } else {
                Signal::Fail
            };
            div()
                .id("title.host")
                .test_support()
                .flex()
                .flex_none()
                .items_center()
                .gap(space::SM)
                .h(segment::HEIGHT)
                .px(space::MD)
                .rounded(radius::PILL)
                .border_1()
                .border_color(t.line)
                .bg(t.panel_bg)
                .font_family(mono(cx))
                .text_size(text::LABEL)
                .text_color(t.muted)
                .child(ui::signal_dot(dot, cx))
                .child(format!("{} · {}", h.name, h.transport))
        });

        let jump_chord = keymap::chord_for("needs.jump", cx);
        let needs_label = if waiting_count > 0 {
            format!("Needs you · {waiting_count}")
        } else {
            "Needs you".into()
        };
        let needs = ui::pressable("title.needs")
            .test_support()
            .role(Role::Button)
            .aria_label(needs_label.clone())
            .h(segment::HEIGHT)
            .px(space::MD)
            .gap(space::SM)
            .rounded(radius::ITEM)
            .text_size(text::SMALL)
            .font_weight(FontWeight::MEDIUM)
            .text_color(if waiting_count > 0 { t.fg } else { t.muted })
            .hover(|s| s.bg(t.hover).text_color(t.fg))
            .on_click(|_, w, cx| actions::dispatch(w, cx, "needs.jump"))
            .when(waiting_count > 0, |b| b.child(ui::signal_dot(Signal::Wait, cx)))
            .child(needs_label)
            .when(!jump_chord.is_empty(), |b| b.child(ui::kbd(jump_chord, cx)));

        if self.view == ShellView::ChatOnly {
            let session_name = Workspace::get(cx).session_name().to_string();
            let files_chord = keymap::chord_for("panel.project", cx);
            let back = ui::quiet_button("title.sessionRoom", "← Session room", cx)
                .test_support()
                .h(segment::HEIGHT)
                .on_click(|_, w, cx| {
                    enter_session(w, cx);
                    w.refresh();
                });
            let files_btn = ui::pressable("title.files")
                .test_support()
                .role(Role::Button)
                .aria_label("Files")
                .aria_toggled(files_open.into())
                .h(segment::HEIGHT)
                .px(space::MD)
                .gap(space::SM)
                .rounded(radius::ITEM)
                .text_size(text::SMALL)
                .font_weight(FontWeight::MEDIUM)
                .text_color(if files_open { t.fg } else { t.muted })
                .when(files_open, |b| b.bg(t.active_bg).shadow(vec![ui::marker(cx)]))
                .when(!files_open, |b| b.hover(|s| s.bg(t.hover).text_color(t.fg)))
                .on_click(|_, w, cx| actions::dispatch(w, cx, "panel.project"))
                .child("Files")
                .when(!files_chord.is_empty(), |b| b.child(ui::kbd(files_chord, cx)));
            return TitleBar::new()
                .h(rail::TITLEBAR)
                .pl_0()
                .bg(t.window_bg)
                .border_b_1()
                .border_color(t.line)
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .items_center()
                        .gap(space::SM)
                        .px(space::LG)
                        .when(MAC, |b| b.pl(rail::TITLEBAR_MAC_PL))
                        .child(back)
                        .child(div().text_color(t.muted).child("·"))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(text::SMALL)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.fg)
                                .child(session_name),
                        )
                        .child(div().flex_1())
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(space::SM)
                                .child(files_btn)
                                .child(needs),
                        ),
                );
        }

        let chat_only_btn = (self.view == ShellView::Session).then(|| {
            ui::titled_action(
                ui::quiet_button("title.chatOnly", "Chat only", cx).h(segment::HEIGHT),
                "Chat only",
                "session.chatOnly",
            )
            .test_support()
            .on_click(|_, w, cx| actions::dispatch(w, cx, "session.chatOnly"))
        });

        let new_chord = keymap::chord_for("session.new", cx);
        let new_mission = ui::primary_button("title.newMission", "New mission", cx)
            .test_support()
            .role(Role::Button)
            .aria_label("New mission")
            .h(segment::HEIGHT)
            .px(space::LG)
            .gap(space::SM)
            .on_click(|_, w, cx| actions::dispatch(w, cx, "session.new"))
            .when(!new_chord.is_empty(), |b| b.child(kbd_primary(new_chord, cx)));

        TitleBar::new()
            .h(rail::TITLEBAR)
            .pl_0()
            .bg(t.window_bg)
            .border_b_1()
            .border_color(t.line)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .gap(space::SM)
                    .px(space::LG)
                    .when(MAC, |b| b.pl(rail::TITLEBAR_MAC_PL))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .min_w_0()
                            .children(self.workspaces.iter().cloned())
                            .children(host),
                    )
                    .children(self.branches.iter().cloned())
                    .children(self.center.iter().cloned())
                    .child(div().flex_1())
                    .children(self.search.iter().cloned())
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(space::SM)
                            .children(chat_only_btn)
                            .child(needs)
                            .children(self.right.iter().cloned())
                            .child(new_mission),
                    ),
            )
    }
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
        .text_size(text::LABEL)
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.primary_fg)
        .child(chord.into())
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_watchers(cx);
        let creating = sessions::provision::page(cx).is_some();
        let [list, files, right_col] = self.columns(window, cx, dock::minimum_width(cx));
        let [list_size, files_size, right_size] = &self.side_sizes;
        let t = theme(cx);
        let (stale_docs, ready_fixes) = self.loaded_signals(cx);

        // Avoid borrowing `Chat` entities when in Session view with both rails collapsed.
        let need_full = self.view == ShellView::Overview || list.is_some() || right_col.is_some();
        let (waiting, waiting_count, ready_cards, working_cards, ready_count, turns) = if need_full
        {
            let waiting = data::waiting_items(cx, &stale_docs, &ready_fixes);
            let count = waiting.len();
            let (ready, working) = data::mission_cards(cx, &waiting);
            let ready_count = ready.len();
            let turns = data::live_turns(cx);
            (waiting, count, ready, working, ready_count, turns)
        } else {
            let count = data::waiting_count(cx, &stale_docs, &ready_fixes);
            let ready_count = data::ready_count(cx);
            (vec![], count, vec![], vec![], ready_count, vec![])
        };

        let chat_only = self.view == ShellView::ChatOnly;
        let slim_zone = (!chat_only && list.is_none()).then(|| {
            div()
                .flex_none()
                .h_full()
                .mr(space::MD)
                .child(rails::slim_left(
                    self.view,
                    waiting_count,
                    ready_count,
                    !creating && files.is_none(),
                    cx,
                ))
        });

        let left_pane = (!chat_only).then(|| {
            Side::Sessions
                .pane(list_size, list)
                .when(list.is_some(), |pane| {
                    let plugins = self
                        .plugins
                        .1
                        .loaded(cx)
                        .and_then(|r| r.value.as_deref())
                        .unwrap_or_default();
                    let quota = data::quota_rows(cx);
                    let chats_count = chat::tabs(cx).len();
                    pane.mr(space::MD).child(rails::full_left(
                        rails::LeftData {
                            view: self.view,
                            waiting: &waiting,
                            waiting_count,
                            ready_count,
                            chats_count,
                            plugins,
                            quota: &quota,
                        },
                        cx,
                    ))
                })
        });

        let explorer = (!creating && self.view != ShellView::Overview).then(|| {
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

        let center_body: gpui_kit::AnyElement = match self.view {
            ShellView::Overview => {
                let center_w = window.viewport_size().width
                    - list.unwrap_or(rail::WIDTH)
                    - right_col.unwrap_or_default();
                overview::render(
                    &waiting,
                    &ready_cards,
                    &working_cards,
                    turns.len(),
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
                div().flex_1().min_h_0().min_w_0().child(dock).into_any_element()
            }
        };

        let right_zone = (!chat_only).then(|| {
            let events = if right_col.is_some() {
                data::right_rail_events(cx, &stale_docs, &self.rounds)
            } else {
                vec![]
            };
            let anchored = self.overview_state.read(cx).anchored_event.clone();
            Side::Right
                .pane(right_size, right_col)
                .when_some(right_col, |pane, w| {
                    pane.ml(space::MD).child(rails::right_rail(
                        &turns,
                        &events,
                        anchored.as_deref(),
                        w,
                        cx,
                    ))
                })
        });

        div()
            .key_context(keymap::CONTEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::overview_key))
            .capture_any_mouse_down(|_, _, cx| keymap::DoubleShift::reset(cx))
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
            .text_size(text::BODY)
            .line_height(relative(1.4))
            .font_weight(FontWeight::NORMAL)
            .child(self.title_bar(waiting_count, files.is_some(), cx))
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
            assert!(start.elapsed() < Duration::from_secs(10), "no progress");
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
