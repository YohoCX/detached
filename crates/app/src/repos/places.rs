//! Places switcher (Mod+O): compact popover of machines, workspaces and sessions under the pill.

use std::collections::HashSet;
use std::rc::Rc;

use detached_core::sessions::MAIN;
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::input::{
    Enter as InputEnter, InputEvent, InputState, MoveDown as InputMoveDown,
    MoveRight as InputMoveRight, MoveUp as InputMoveUp,
};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, ClickEvent, Context, Entity, FocusHandle, Focusable,
    FontWeight, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels,
    Point, Render, Role, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder,
};
use kernel::calls::{Machine, Scope, ScopeId, WorkspaceEdit};
use kernel::places::{self as kplaces, SessionPlace};
use kernel::remote::devices::{self, Access, Knock};
use kernel::remote::{LinkState, Remote};
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::waiting::{Kind as WaitKind, Waiting};
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::menu;
use ui::overlay::{self, Kind as LayerKind, Layer};
use ui::screen::{self, Row, Screen};
use ui::theme::{control, mono, rail, segment};
use ui::{self, Icon, Menu, Signal, fuzzy, highlighted, radius, space, text, theme};

use super::{State, caret, say, workspace_then};
use crate::remote::pair::InviteTarget;
use crate::remote::{self, HostView, Hosts};
use crate::util::{count_label, in_folder, repo_counts, shorten_home};
use crate::{actions, dock, keymap, settings, shell, terminal};

const SCREEN_ID: &str = "places";
const LATENCY_WARN_MS: u32 = 250;
const POPOVER_MAX_HEIGHT_FRAC: f32 = 0.7;

pub(crate) const LOCAL_NAME: &str = if cfg!(target_os = "macos") {
    "This Mac"
} else {
    "This machine"
};

pub(crate) fn pill(_window: &mut Window, cx: &mut App) -> AnyView {
    let hosts = Hosts::global(cx);
    cx.new(|cx| PlacePill {
        _subs: [
            cx.observe(&Settings::global(cx), |_, _, cx| cx.notify()),
            cx.observe(&hosts, |_, _, cx| cx.notify()),
            cx.observe(&Waiting::global(cx), |_, _, cx| cx.notify()),
            Workspace::observe(cx, |_, cx| cx.notify()),
        ],
    })
    .into()
}

struct PlacePill {
    _subs: [Subscription; 4],
}

fn host_signal(host: &HostView) -> Signal {
    if host.state == LinkState::Online
        && host
            .path
            .as_ref()
            .and_then(|p| p.latency_ms)
            .is_some_and(|ms| ms > LATENCY_WARN_MS)
    {
        return Signal::Wait;
    }
    host.signal()
}

fn host_link_state(host: &HostView, now: i64) -> String {
    match &host.state {
        LinkState::Online => match host.path_label() {
            Some(path) => format!("Online · {path}"),
            None => "Online".into(),
        },
        LinkState::Connecting => "Connecting…".into(),
        LinkState::Reconnecting => {
            if host.attempt > 0 {
                format!("Reconnecting… ({})", host.attempt)
            } else {
                "Reconnecting…".into()
            }
        }
        LinkState::Down => match host.last_seen_at {
            Some(ts) => format!("Offline · seen {}", crate::util::ago_text(ts, now)),
            None => "Offline".into(),
        },
        LinkState::Refused(Access::Revoked) => "Revoked".into(),
        LinkState::Refused(Access::Off) => "Remote off".into(),
        LinkState::Refused(Access::Unknown) => "Not paired".into(),
        LinkState::Incompatible { .. } => "Version mismatch".into(),
    }
}

impl Render for PlacePill {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let open = is_open(window, cx);
        let w = Workspace::get(cx);
        let ws_name = w.name(cx).map(str::to_owned);
        let active_host = remote::active_host(cx);
        let chord = keymap::chord_for_in("workspace.switch", window, cx);
        let now = crate::util::now();

        let (aria, desc, tip_text, max_w, signal, machine_label, ws_label) =
            if let Some(host) = active_host {
                let meta = host.chip_meta();
                let link = host_link_state(&host, now);
                let base = match &ws_name {
                    Some(ws) => format!("{} / {ws}", host.name),
                    None => host.name.clone(),
                };
                let aria = format!("{base} · {meta}");
                let tip = if chord.is_empty() {
                    format!("{base} · {link} — Places")
                } else {
                    format!("{base} · {link} — Places ({chord})")
                };
                (
                    aria,
                    host.state_tag(),
                    tip,
                    control::host_max(),
                    Some(host_signal(&host)),
                    host.name,
                    ws_name,
                )
            } else {
                let ws = ws_name.unwrap_or_else(|| "Workspaces".into());
                let aria = format!("{LOCAL_NAME} / {ws}");
                let tip = if chord.is_empty() {
                    format!("{aria} — Places")
                } else {
                    format!("{aria} — Places ({chord})")
                };
                (
                    aria,
                    "local",
                    tip,
                    control::workspace_max(),
                    None,
                    LOCAL_NAME.into(),
                    Some(ws),
                )
            };

        let tip = SharedString::from(tip_text);
        ui::pressable_shrink("workspaces")
            .test_support()
            .role(Role::Button)
            .aria_label(aria)
            .aria_description(desc)
            .max_w(max_w)
            .h(segment::height())
            .px(space::MD)
            .gap(space::XS)
            .rounded(radius::PILL)
            .border_1()
            .border_color(t.line)
            .bg(if open { t.selected_inactive } else { t.card })
            .hover(|s| s.bg(t.card_hover))
            .text_size(text::label())
            .font_weight(FontWeight::MEDIUM)
            .text_color(t.fg)
            .when(!open, |b| {
                b.tooltip(move |window, cx| {
                    let tip = tip.clone();
                    Tooltip::element(move |_, _| tip.clone().test_text(tip.clone()))
                        .build(window, cx)
                })
            })
            .on_hint_click(|_, window, cx| toggle(window, cx))
            .children(signal.map(|s| ui::signal_dot(s, cx)))
            .child(div().min_w_0().truncate().child(machine_label))
            .when_some(ws_label, |d, ws| {
                d.child(div().flex_none().text_color(t.muted).child("/"))
                    .child(div().min_w_0().truncate().child(ws))
            })
            .child(caret(cx))
            .child(ui::anchor("workspaces"))
    }
}

fn is_open(window: &Window, cx: &App) -> bool {
    overlay::of(window, cx).is_some_and(|o| {
        o.read(cx)
            .active()
            .is_some_and(|id| id == SCREEN_ID || id.starts_with("places."))
    })
}

fn popover_anchor(window: &Window, cx: &App) -> Point<Pixels> {
    if let Some(b) = ui::anchors::bounds("workspaces", window, cx) {
        Point {
            x: b.left(),
            y: b.bottom() + space::XS,
        }
    } else {
        Point {
            x: space::XL,
            y: rail::titlebar() + space::XS,
        }
    }
}

fn open_popover(initial_query: String, window: &mut Window, cx: &mut App) {
    let Some(overlay) = overlay::of(window, cx) else {
        return;
    };
    let at = popover_anchor(window, cx);
    let view = cx.new(|cx| PlacesPopover::new(initial_query, window, cx));
    let focus_view = view.clone();
    let mut layer = Layer::new(SCREEN_ID, "Places", LayerKind::popover(at), move |_, _| {
        view.clone().into_any_element()
    })
    .no_header()
    .max_height_frac(POPOVER_MAX_HEIGHT_FRAC)
    .fixed()
    .focus_with(move |cx| focus_view.read(cx).focus_handle(cx));
    if let Some(trigger) = ui::keystroke_for("workspace.switch", cx) {
        layer = layer.trigger_key(trigger);
    }
    overlay.update(cx, |o, cx| o.open(layer, window, cx));
}

/// Toggles the Places popover anchored under the title-bar pill.
pub(crate) fn toggle(window: &mut Window, cx: &mut App) {
    if is_open(window, cx) {
        overlay::close(window, cx);
        return;
    }
    open_popover(String::new(), window, cx);
}

/// Opens Places from Mod+K Tab handover: with a query filters all places, otherwise opens sessions.
pub(crate) fn open_sessions(query: String, window: &mut Window, cx: &mut App) {
    if !query.is_empty() {
        open_popover(query, window, cx);
        return;
    }
    let active = Workspace::get(cx).scope().id().clone();
    open_popover(String::new(), window, cx);
    screen::open(
        sessions_screen(active.machine, active.workspace, String::new(), cx),
        window,
        cx,
    );
}

#[derive(Clone)]
enum Landing {
    Stay,
    Overview,
    Session(String),
    Repo(String),
    NewMission,
}

/// Switches from any scope to any local or host workspace, landing on Overview (or on `session`).
pub(crate) fn open(target: ScopeId, session: Option<String>, window: &mut Window, cx: &mut App) {
    overlay::close(window, cx);
    let landing = session.map_or(Landing::Overview, Landing::Session);
    open_target(target, landing, Some(window), cx);
}

fn open_new_session(target: ScopeId, window: &mut Window, cx: &mut App) {
    overlay::close(window, cx);
    open_target(target, Landing::NewMission, Some(window), cx);
}

/// Switches to `target` without changing the active shell view (for folder additions).
pub(crate) fn switch_only(target: ScopeId, cx: &mut App) {
    open_target(target, Landing::Stay, None, cx);
}

fn open_target(target: ScopeId, landing: Landing, window: Option<&mut Window>, cx: &mut App) {
    State::global(cx).update(cx, |s, _| s.selection.clear());
    if target.is_local() {
        Workspace::global(cx).update(cx, |w, cx| {
            w.switch_scope(&target, cx);
            match &landing {
                Landing::Session(sid) => w.select_saved_session(&target, sid, cx),
                Landing::Repo(repo) => {
                    w.select_saved_session(&target, MAIN, cx);
                    if !w.switching() && w.scope().id() == &target {
                        w.set_current(Some(repo.clone()), cx);
                    }
                }
                _ => {}
            }
        });
        if let Some(window) = window {
            let defer = matches!(landing, Landing::NewMission | Landing::Repo(_)) && {
                let w = Workspace::get(cx);
                w.switching() || w.scope().id() != &target
            };
            if defer {
                let handle = window.window_handle();
                let ws = Workspace::global(cx);
                let target_obs = target;
                let selection = cx.observe(&ws, move |w, cx| {
                    let (switching, matched) = {
                        let w = w.read(cx);
                        (w.switching(), w.scope().id() == &target_obs)
                    };
                    if !switching && matched {
                        State::global(cx).update(cx, |s, _| s.selection.clear());
                        if let Landing::Repo(repo) = &landing {
                            w.update(cx, |w, cx| w.set_current(Some(repo.clone()), cx));
                        }
                        let _ = handle.update(cx, |_, window, cx| {
                            apply_landing(&landing, window, cx);
                        });
                    } else if !switching {
                        State::global(cx).update(cx, |s, _| s.selection.clear());
                    }
                });
                State::global(cx).update(cx, |s, _| s.selection = vec![selection]);
            } else {
                apply_landing(&landing, window, cx);
            }
        }
        return;
    }
    let Some(host) = remote::host_for(&target, cx) else {
        return;
    };
    let base_remote = host.remote;
    let base_scope = base_remote.read(cx).scope().clone();
    let next = if base_scope.id() == &target {
        base_remote
    } else {
        Remote::workspace(&base_scope, target.workspace.clone(), cx)
    };
    if next.read(cx).state() == &LinkState::Online {
        State::global(cx).update(cx, |s, _| {
            s.hosts.insert(target.clone(), next.clone());
        });
        finish_remote(next, &target, &landing, cx);
        if let Some(window) = window {
            apply_landing(&landing, window, cx);
        }
        return;
    }
    if matches!(
        next.read(cx).state(),
        LinkState::Refused(_) | LinkState::Incompatible { .. }
    ) {
        say(format!("Couldn't connect to {}.", host.name), true, cx);
        return;
    }
    let mut attempted = next.read(cx).state() != &LinkState::Down;
    if matches!(
        next.read(cx).state(),
        LinkState::Down | LinkState::Reconnecting
    ) {
        next.read(cx).retry();
    }
    say(format!("Connecting to {}…", host.name), false, cx);
    let handle = window.map(|w| w.window_handle());
    let host_name = host.name;
    let start_scope = Workspace::get(cx).scope().id().clone();
    let target_obs = target.clone();
    let target_ws = target.clone();
    let selection = cx.observe(&next, move |remote, cx| match remote.read(cx).state() {
        LinkState::Online => {
            State::global(cx).update(cx, |s, _| s.selection.clear());
            finish_remote(remote, &target_obs, &landing, cx);
            if let Some(win) = handle {
                let _ = win.update(cx, |_, window, cx| apply_landing(&landing, window, cx));
            }
        }
        LinkState::Connecting | LinkState::Reconnecting => {
            attempted = true;
        }
        LinkState::Down if attempted => {
            State::global(cx).update(cx, |s, _| s.selection.clear());
            say(format!("Couldn't connect to {host_name}."), true, cx);
        }
        LinkState::Refused(_) | LinkState::Incompatible { .. } => {
            State::global(cx).update(cx, |s, _| s.selection.clear());
            say(format!("Couldn't connect to {host_name}."), true, cx);
        }
        LinkState::Down => {}
    });
    let ws_sub = cx.observe(&Workspace::global(cx), move |w, cx| {
        let cur = w.read(cx).scope().id();
        if cur != &start_scope && cur != &target_ws {
            State::global(cx).update(cx, |s, _| s.selection.clear());
        }
    });
    State::global(cx).update(cx, |s, _| {
        s.hosts.insert(target, next);
        s.selection = vec![selection, ws_sub];
    });
}

fn finish_remote(remote: Entity<Remote>, target: &ScopeId, landing: &Landing, cx: &mut App) {
    remote::update_host_remote(remote.clone(), cx);
    remote::switch_to_host(remote, cx);
    match landing {
        Landing::Session(sid) => {
            Workspace::global(cx).update(cx, |w, cx| w.select_saved_session(target, sid, cx));
        }
        Landing::Repo(repo) => {
            Workspace::global(cx).update(cx, |w, cx| {
                w.select_saved_session(target, MAIN, cx);
                w.set_current(Some(repo.clone()), cx);
            });
        }
        _ => {}
    }
}

fn apply_landing(landing: &Landing, window: &mut Window, cx: &mut App) {
    match landing {
        Landing::Stay => {}
        Landing::Overview => shell::show_overview(window, cx),
        Landing::Session(_) | Landing::Repo(_) => shell::enter_session(window, cx),
        Landing::NewMission => actions::dispatch(window, cx, "mission.new"),
    }
}

fn machine_name(machine: &Machine, cx: &App) -> String {
    match machine {
        Machine::Local => LOCAL_NAME.into(),
        Machine::Host(id) => remote::host_name(id, cx).into(),
    }
}

fn host_by_id(host_id: &str, cx: &App) -> Option<HostView> {
    remote::host_for(
        &ScopeId {
            machine: Machine::Host(host_id.into()),
            workspace: String::new(),
        },
        cx,
    )
}

fn host_workspaces(host: &HostView, cx: &App) -> Vec<(String, String, Option<Vec<String>>)> {
    if host.state != LinkState::Down
        && let Some(s) = Settings::in_scope(cx, &host.scope)
    {
        return s
            .workspaces
            .iter()
            .map(|w| (w.id.clone(), w.name.clone(), Some(w.folders.clone())))
            .collect();
    }
    host.workspaces
        .iter()
        .map(|(id, name)| (id.clone(), name.clone(), None))
        .collect()
}

fn workspace_folders(target: &ScopeId, cx: &App) -> Option<Vec<String>> {
    match &target.machine {
        Machine::Local => Settings::get(cx)
            .workspaces
            .iter()
            .find(|w| w.id == target.workspace)
            .map(|w| w.folders.clone()),
        Machine::Host(host_id) => host_by_id(host_id, cx).and_then(|h| {
            host_workspaces(&h, cx)
                .into_iter()
                .find(|(id, _, _)| id == &target.workspace)
                .and_then(|(_, _, folders)| folders)
        }),
    }
}

fn display_path(path: &str, local: bool) -> String {
    if local {
        return shorten_home(path);
    }
    let trimmed = path.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() || trimmed.ends_with(':') {
        path[..path.len().min(trimmed.len() + 1)].to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn workspace_name(machine: &Machine, ws_id: &str, cx: &App) -> String {
    match machine {
        Machine::Local => Settings::get(cx)
            .workspaces
            .iter()
            .find(|w| w.id == ws_id)
            .map_or_else(|| ws_id.to_owned(), |w| w.name.clone()),
        Machine::Host(host_id) => host_by_id(host_id, cx)
            .and_then(|h| {
                host_workspaces(&h, cx)
                    .into_iter()
                    .find(|(id, _, _)| id == ws_id)
                    .map(|(_, name, _)| name)
            })
            .unwrap_or_else(|| ws_id.to_owned()),
    }
}

fn asks_for_machine(machine: &Machine, cx: &App) -> usize {
    Waiting::get(cx)
        .entries()
        .filter(|e| {
            matches!(e.kind, WaitKind::Ask { .. })
                && match machine {
                    Machine::Local => e.scope.as_ref().is_none_or(ScopeId::is_local),
                    Machine::Host(_) => e.scope.as_ref().is_some_and(|s| &s.machine == machine),
                }
        })
        .count()
}

fn asks_for_scope(scope: &ScopeId, cx: &App) -> usize {
    Waiting::get(cx)
        .entries()
        .filter(|e| match &e.kind {
            WaitKind::Ask { session, .. } if scope.is_local() => session
                .upgrade()
                .is_some_and(|s| s.read(cx).workspace() == scope),
            WaitKind::Ask { .. } => e.scope.as_ref() == Some(scope),
            _ => false,
        })
        .count()
}

fn workspace_row_detail(
    folders: Option<&[String]>,
    target: &ScopeId,
    asks: usize,
    cx: &App,
) -> Option<String> {
    let mut parts = Vec::new();
    let ws = Workspace::get(cx);
    if ws.loaded_in(target) {
        let (repos, _) = repo_counts(ws.repos_in(target));
        parts.push(count_label(repos, "repo", "repos"));
    } else if let Some(folders) = folders {
        if folders.is_empty() {
            parts.push("Empty".into());
        } else {
            parts.push(count_label(folders.len(), "folder", "folders"));
        }
    }
    if asks > 0 {
        parts.push(format!("{asks}!"));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn fuzzy_indices(text: &str, query: &str) -> Option<Vec<usize>> {
    let slice = [text];
    fuzzy::filter(&slice, query, |s| s)
        .into_iter()
        .next()
        .map(|h| h.indices)
}

type ActionFn = Rc<dyn Fn(&mut Window, &mut App)>;
type MenuFn = Rc<dyn Fn(&mut App) -> Menu>;

struct PlacesRow {
    row_ix: usize,
    label: SharedString,
    indices: Vec<usize>,
    detail: Option<SharedString>,
    aria_desc: Option<SharedString>,
    current: bool,
    dimmed: bool,
    signal: Option<Signal>,
    icon: Option<Icon>,
    open: ActionFn,
    drill: Option<ActionFn>,
    rename: Option<ActionFn>,
    menu: Option<MenuFn>,
}

enum Entry {
    MachineHeader {
        id: SharedString,
        more_id: SharedString,
        name: SharedString,
        signal: Option<Signal>,
        status: Option<SharedString>,
        tooltip: Option<SharedString>,
        aria_desc: Option<SharedString>,
        menu: MenuFn,
    },
    GroupHeader {
        id: SharedString,
        title: SharedString,
    },
    Divider,
    Item(PlacesRow),
}

struct PlacesPopover {
    filter: Entity<InputState>,
    selected: usize,
    scroll: ScrollHandle,
    _subs: Vec<Subscription>,
}

impl PlacesPopover {
    fn new(initial_query: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| {
            let input = InputState::new(window, cx).placeholder("Filter machines, workspaces…");
            if initial_query.is_empty() {
                input
            } else {
                input.default_value(initial_query.clone())
            }
        });
        if !initial_query.is_empty() {
            let end = initial_query.len();
            filter.update(cx, |f, cx| f.set_selected_range(end..end, cx));
        }
        let sub = cx.subscribe_in(&filter, window, |this, _, e: &InputEvent, _, cx| {
            if matches!(e, InputEvent::Change) {
                this.selected = 0;
                this.scroll.scroll_to_item(0);
                cx.notify();
            }
        });
        let hosts = Hosts::global(cx);
        let forwards = remote::ports::Forwards::global(cx);
        let settings = Settings::global(cx);
        let workspace = Workspace::global(cx);
        let waiting = Waiting::global(cx);
        let me = cx.weak_entity();
        let dev_sub = devices::observe(cx, move |cx| {
            let _ = me.update(cx, |_, cx| cx.notify());
        });
        let subs = vec![
            sub,
            cx.observe(&hosts, |_, _, cx| cx.notify()),
            cx.observe(&forwards, |_, _, cx| cx.notify()),
            cx.observe(&settings, |_, _, cx| cx.notify()),
            cx.observe(&workspace, |_, _, cx| cx.notify()),
            cx.observe(&waiting, |_, _, cx| cx.notify()),
            dev_sub,
        ];
        let mut this = Self {
            filter,
            selected: 0,
            scroll: ScrollHandle::new(),
            _subs: subs,
        };
        if initial_query.is_empty() {
            let (entries, _) = build_entries("", cx);
            if let Some((entry_ix, row_ix)) = entries.iter().enumerate().find_map(|(ei, e)| match e
            {
                Entry::Item(r) if r.current => Some((ei, r.row_ix)),
                _ => None,
            }) {
                this.selected = row_ix;
                this.scroll.scroll_to_item(entry_ix);
            }
        }
        this
    }

    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.filter.read(cx).focus_handle(cx)
    }

    fn query(&self, cx: &App) -> String {
        self.filter.read(cx).value().to_string()
    }

    fn move_by(&mut self, delta: isize, cx: &mut Context<Self>) {
        let query = self.query(cx);
        let (entries, count) = build_entries(&query, cx);
        if count == 0 {
            return;
        }
        let cur = self.selected.min(count - 1);
        let next = if delta < 0 {
            cur.saturating_sub(delta.unsigned_abs())
        } else {
            (cur + delta as usize).min(count - 1)
        };
        self.selected = next;
        if let Some(entry_ix) = entries
            .iter()
            .position(|e| matches!(e, Entry::Item(r) if r.row_ix == next))
        {
            self.scroll.scroll_to_item(entry_ix);
        }
        cx.notify();
    }

    fn row_at(&self, index: usize, cx: &App) -> Option<(usize, PlacesRow)> {
        let query = self.query(cx);
        let (entries, _) = build_entries(&query, cx);
        entries.into_iter().enumerate().find_map(|(ei, e)| match e {
            Entry::Item(r) if r.row_ix == index => Some((ei, r)),
            _ => None,
        })
    }

    fn selected_row(&self, cx: &App) -> Option<(usize, PlacesRow)> {
        let query = self.query(cx);
        let (entries, count) = build_entries(&query, cx);
        if count == 0 {
            return None;
        }
        let want = self.selected.min(count - 1);
        entries.into_iter().enumerate().find_map(|(ei, e)| match e {
            Entry::Item(r) if r.row_ix == want => Some((ei, r)),
            _ => None,
        })
    }

    fn activate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, row)) = self.selected_row(cx) {
            (row.open)(window, cx);
        }
    }

    fn activate_at(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, row)) = self.row_at(index, cx) {
            self.selected = index;
            (row.open)(window, cx);
        }
    }

    fn drill(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some((_, row)) = self.selected_row(cx)
            && let Some(drill) = row.drill
        {
            drill(window, cx);
            return true;
        }
        false
    }

    fn rename_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some((_, row)) = self.selected_row(cx)
            && let Some(rename) = row.rename
        {
            rename(window, cx);
            return true;
        }
        false
    }

    fn open_row_menu(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((entry_ix, row)) = self.selected_row(cx)
            && let Some(build) = row.menu
        {
            let at = menu::scroll_anchor(&self.scroll, entry_ix);
            build(cx).show(at, window, cx);
        }
    }
}

fn with_device_actions(m: Menu) -> Menu {
    m.item("Connect a device…", |w, cx| {
        overlay::close(w, cx);
        actions::dispatch(w, cx, "remote.connect");
    })
    .item("Manage devices…", |w, cx| {
        overlay::close(w, cx);
        settings::open(cx, "remote");
    })
}

fn local_machine_menu(_cx: &mut App) -> Menu {
    with_device_actions(
        Menu::default()
            .item("New workspace…", |w, cx| {
                open_new_workspace(Machine::Local, w, cx);
            })
            .item("Ports", |w, cx| {
                remote::ports::open_for(Machine::Local, w, cx);
            })
            .item("Open terminal", |w, cx| {
                open_machine_terminal(&Machine::Local, w, cx);
            })
            .separator(),
    )
}

fn remote_machine_menu(host: &HostView) -> MenuFn {
    let id = host.id.clone();
    let name = host.name.clone();
    let state = host.state.clone();
    let remote = host.remote.clone();
    Rc::new(move |_| {
        let mut m = Menu::default();
        if state == LinkState::Online {
            let machine = Machine::Host(id.clone());
            m = m.item("New workspace…", move |w, cx| {
                open_new_workspace(machine.clone(), w, cx);
            });
        }
        if state == LinkState::Down {
            let retry_remote = remote.clone();
            let cached_id = id.clone();
            let cached_remote = remote.clone();
            m = m
                .item("Retry now", move |w, cx| {
                    retry_remote.read(cx).retry();
                    overlay::close(w, cx);
                    remote::switch_to_host(retry_remote.clone(), cx);
                })
                .item("Read cached chats", move |w, cx| {
                    remote::set_browse_cached(&cached_id, true, cx);
                    overlay::close(w, cx);
                    remote::switch_to_host(cached_remote.clone(), cx);
                });
        }
        let pm = Machine::Host(id.clone());
        m = m.item("Ports", move |w, cx| {
            remote::ports::open_for(pm.clone(), w, cx);
        });
        if state == LinkState::Online {
            let tm = Machine::Host(id.clone());
            m = m.item("Host terminal", move |w, cx| {
                open_machine_terminal(&tm, w, cx);
            });
        }
        let rid = id.clone();
        let rname = name.clone();
        with_device_actions(m.separator())
            .separator()
            .item("Remove host…", move |w, cx| {
                open_remove_host(rid.clone(), rname.clone(), w, cx);
            })
    })
}

fn workspace_menu(machine: Machine, ws_id: String) -> MenuFn {
    Rc::new(move |_| {
        let sm = machine.clone();
        let sw = ws_id.clone();
        let nm = machine.clone();
        let rm = machine.clone();
        let rw = ws_id.clone();
        let dm = machine.clone();
        let dw = ws_id.clone();
        with_device_actions(
            Menu::default()
                .item("Sessions…", move |w, cx| {
                    screen::open(
                        sessions_screen(sm.clone(), sw.clone(), String::new(), cx),
                        w,
                        cx,
                    );
                })
                .item("New workspace…", move |w, cx| {
                    open_new_workspace(nm.clone(), w, cx);
                })
                .item("Rename…", move |w, cx| {
                    open_rename_workspace(rm.clone(), rw.clone(), w, cx);
                })
                .item("Delete…", move |w, cx| {
                    open_delete_workspace(dm.clone(), dw.clone(), w, cx);
                })
                .separator(),
        )
    })
}

fn offline_workspace_menu(host: &HostView, target: ScopeId) -> MenuFn {
    let id = host.id.clone();
    let name = host.name.clone();
    let is_down = host.state == LinkState::Down;
    let remote = host.remote.clone();
    Rc::new(move |_| {
        let open_target = target.clone();
        let rid = id.clone();
        let rname = name.clone();
        let mut m = Menu::default().item("Connect & switch", move |w, cx| {
            open(open_target.clone(), None, w, cx);
        });
        if is_down {
            let cached_id = id.clone();
            let cached_remote = remote.clone();
            m = m.item("Read cached chats", move |w, cx| {
                remote::set_browse_cached(&cached_id, true, cx);
                overlay::close(w, cx);
                remote::switch_to_host(cached_remote.clone(), cx);
            });
        }
        with_device_actions(m.separator())
            .separator()
            .item("Remove host…", move |w, cx| {
                open_remove_host(rid.clone(), rname.clone(), w, cx);
            })
    })
}

fn connect_row_menu(_cx: &mut App) -> Menu {
    with_device_actions(Menu::default())
}

fn host_header_status(host: &HostView, asks: usize, forwards: usize) -> Option<SharedString> {
    let mut parts = Vec::new();
    match &host.state {
        LinkState::Online => {}
        LinkState::Connecting => parts.push("connecting…".into()),
        LinkState::Reconnecting => parts.push("reconnecting…".into()),
        LinkState::Down => parts.push("offline".into()),
        LinkState::Refused(Access::Revoked) => parts.push("revoked".into()),
        LinkState::Refused(Access::Off) => parts.push("remote off".into()),
        LinkState::Refused(Access::Unknown) => parts.push("not paired".into()),
        LinkState::Incompatible { .. } => parts.push("version mismatch".into()),
    }
    if asks > 0 {
        parts.push(format!("{asks}!"));
    }
    if forwards > 0 {
        parts.push(format!("⇄{forwards}"));
    }
    (!parts.is_empty()).then(|| parts.join(" · ").into())
}

fn host_header_aria_desc(host: &HostView, forwards: usize) -> SharedString {
    let mut parts = vec![host.chip_meta()];
    if host.state == LinkState::Down {
        parts.push("offline".into());
    }
    if forwards > 0 {
        parts.push(format!("⇄{forwards}"));
    }
    parts.join(" · ").into()
}

fn build_entries(raw_query: &str, cx: &App) -> (Vec<Entry>, usize) {
    let q = raw_query.trim();
    let filtering = !q.is_empty();
    let now = crate::util::now();
    let active = Workspace::get(cx).scope().id().clone();
    let active_session = Workspace::get(cx).session_id().to_owned();
    let mut entries = Vec::new();
    let mut next_ix = 0usize;

    // 1. This machine + its workspaces.
    let local_asks = asks_for_machine(&Machine::Local, cx);
    let local_machine_hit =
        !filtering || fuzzy_indices(LOCAL_NAME, q).is_some() || fuzzy_indices("local", q).is_some();
    let mut local_rows = Vec::new();
    for w in &Settings::get(cx).workspaces {
        let hay = format!("{LOCAL_NAME} {}", w.name);
        if filtering && !local_machine_hit && fuzzy_indices(&hay, q).is_none() {
            continue;
        }
        let indices = if filtering {
            fuzzy_indices(&w.name, q).unwrap_or_default()
        } else {
            vec![]
        };
        let target = ScopeId::local(w.id.clone());
        let current = active == target;
        let asks = asks_for_scope(&target, cx);
        let detail = workspace_row_detail(Some(&w.folders), &target, asks, cx);
        let ws_id = w.id.clone();
        let open_t = target.clone();
        let drill_id = ws_id.clone();
        let rename_id = ws_id.clone();
        local_rows.push(PlacesRow {
            row_ix: 0,
            label: w.name.clone().into(),
            indices,
            aria_desc: detail.clone().map(Into::into),
            detail: detail.map(Into::into),
            current,
            dimmed: false,
            signal: (asks > 0).then_some(Signal::Wait),
            icon: None,
            open: Rc::new(move |win, cx| open(open_t.clone(), None, win, cx)),
            drill: Some(Rc::new(move |win, cx| {
                screen::open(
                    sessions_screen(Machine::Local, drill_id.clone(), String::new(), cx),
                    win,
                    cx,
                );
            })),
            rename: Some(Rc::new(move |win, cx| {
                open_rename_workspace(Machine::Local, rename_id.clone(), win, cx);
            })),
            menu: Some(workspace_menu(Machine::Local, ws_id)),
        });
    }
    if !local_rows.is_empty() || !filtering {
        entries.push(Entry::MachineHeader {
            id: "places.machine.local".into(),
            more_id: "places.machine.more.local".into(),
            name: LOCAL_NAME.into(),
            signal: (local_asks > 0).then_some(Signal::Wait),
            status: (local_asks > 0).then(|| format!("{local_asks}!").into()),
            tooltip: None,
            aria_desc: Some("local".into()),
            menu: Rc::new(local_machine_menu),
        });
        for mut row in local_rows {
            row.row_ix = next_ix;
            next_ix += 1;
            entries.push(Entry::Item(row));
        }
    }

    // 2. Paired remote hosts + their workspaces.
    let all_hosts = remote::hosts(cx);
    let mut unpaired_hosts = Vec::new();
    for host in &all_hosts {
        if matches!(host.state, LinkState::Refused(Access::Unknown)) {
            unpaired_hosts.push(host.clone());
            continue;
        }
        let host_hit = !filtering || fuzzy_indices(&host.name, q).is_some();
        let asks = asks_for_machine(&host.scope.machine, cx);
        let forwards = remote::ports::host_count(&host.id, cx);
        let mut host_rows = Vec::new();

        match &host.state {
            LinkState::Online => {
                for (ws_id, ws_name, folders) in host_workspaces(host, cx) {
                    let hay = format!("{} {ws_name}", host.name);
                    if filtering && !host_hit && fuzzy_indices(&hay, q).is_none() {
                        continue;
                    }
                    let indices = if filtering {
                        fuzzy_indices(&ws_name, q).unwrap_or_default()
                    } else {
                        vec![]
                    };
                    let target = ScopeId {
                        machine: Machine::Host(host.id.clone()),
                        workspace: ws_id.clone(),
                    };
                    let current = active == target;
                    let ws_asks = asks_for_scope(&target, cx);
                    let detail = workspace_row_detail(folders.as_deref(), &target, ws_asks, cx);
                    let open_t = target.clone();
                    let dm = Machine::Host(host.id.clone());
                    let dw = ws_id.clone();
                    let rm = Machine::Host(host.id.clone());
                    let rw = ws_id.clone();
                    host_rows.push(PlacesRow {
                        row_ix: 0,
                        label: ws_name.into(),
                        indices,
                        aria_desc: detail.clone().map(Into::into),
                        detail: detail.map(Into::into),
                        current,
                        dimmed: false,
                        signal: (ws_asks > 0).then_some(Signal::Wait),
                        icon: None,
                        open: Rc::new(move |win, cx| open(open_t.clone(), None, win, cx)),
                        drill: Some(Rc::new(move |win, cx| {
                            screen::open(
                                sessions_screen(dm.clone(), dw.clone(), String::new(), cx),
                                win,
                                cx,
                            );
                        })),
                        rename: Some(Rc::new(move |win, cx| {
                            open_rename_workspace(rm.clone(), rw.clone(), win, cx);
                        })),
                        menu: Some(workspace_menu(Machine::Host(host.id.clone()), ws_id)),
                    });
                }
            }
            LinkState::Down | LinkState::Connecting | LinkState::Reconnecting => {
                let is_down = host.state == LinkState::Down;
                let state_word = if is_down {
                    "offline"
                } else if host.state == LinkState::Reconnecting {
                    "reconnecting…"
                } else {
                    "connecting…"
                };
                if !host.workspaces.is_empty() {
                    for (ws_id, ws_name) in &host.workspaces {
                        let hay = format!("{} {ws_name}", host.name);
                        if filtering && !host_hit && fuzzy_indices(&hay, q).is_none() {
                            continue;
                        }
                        let indices = if filtering {
                            fuzzy_indices(ws_name, q).unwrap_or_default()
                        } else {
                            vec![]
                        };
                        let target = ScopeId {
                            machine: Machine::Host(host.id.clone()),
                            workspace: ws_id.clone(),
                        };
                        let current = active == target;
                        let open_t = target.clone();
                        host_rows.push(PlacesRow {
                            row_ix: 0,
                            label: ws_name.clone().into(),
                            indices,
                            detail: Some(state_word.into()),
                            aria_desc: Some(state_word.into()),
                            current,
                            dimmed: true,
                            signal: None,
                            icon: None,
                            open: Rc::new(move |win, cx| open(open_t.clone(), None, win, cx)),
                            drill: None,
                            rename: None,
                            menu: Some(offline_workspace_menu(host, target)),
                        });
                    }
                } else if host_hit {
                    let remote = host.remote.clone();
                    let retry = is_down;
                    let label = if is_down {
                        "Offline — Retry".into()
                    } else {
                        host.chip_meta().into()
                    };
                    host_rows.push(PlacesRow {
                        row_ix: 0,
                        label,
                        indices: vec![],
                        detail: None,
                        aria_desc: Some(host.chip_meta().into()),
                        current: false,
                        dimmed: true,
                        signal: None,
                        icon: None,
                        open: Rc::new(move |win, cx| {
                            if retry {
                                remote.read(cx).retry();
                            }
                            overlay::close(win, cx);
                            remote::switch_to_host(remote.clone(), cx);
                        }),
                        drill: None,
                        rename: None,
                        menu: Some(remote_machine_menu(host)),
                    });
                }
            }
            LinkState::Refused(Access::Revoked) => {
                if host_hit {
                    let rid = host.id.clone();
                    let rname = host.name.clone();
                    host_rows.push(PlacesRow {
                        row_ix: 0,
                        label: "Revoked — Remove host…".into(),
                        indices: vec![],
                        detail: None,
                        aria_desc: Some("revoked".into()),
                        current: false,
                        dimmed: true,
                        signal: None,
                        icon: None,
                        open: Rc::new(move |win, cx| {
                            open_remove_host(rid.clone(), rname.clone(), win, cx);
                        }),
                        drill: None,
                        rename: None,
                        menu: Some(remote_machine_menu(host)),
                    });
                }
            }
            LinkState::Refused(Access::Off) | LinkState::Incompatible { .. } => {
                if host_hit {
                    let remote = host.remote.clone();
                    let meta: SharedString = host.chip_meta().into();
                    host_rows.push(PlacesRow {
                        row_ix: 0,
                        label: meta.clone(),
                        indices: vec![],
                        detail: None,
                        aria_desc: Some(meta),
                        current: false,
                        dimmed: true,
                        signal: None,
                        icon: None,
                        open: Rc::new(move |win, cx| {
                            overlay::close(win, cx);
                            remote::switch_to_host(remote.clone(), cx);
                        }),
                        drill: None,
                        rename: None,
                        menu: Some(remote_machine_menu(host)),
                    });
                }
            }
            LinkState::Refused(Access::Unknown) => {}
        }

        if !host_rows.is_empty() || !filtering {
            entries.push(Entry::MachineHeader {
                id: format!("places.machine.host.{}", host.id).into(),
                more_id: format!("places.machine.more.{}", host.id).into(),
                name: host.name.clone().into(),
                signal: Some(host_signal(host)),
                status: host_header_status(host, asks, forwards),
                tooltip: Some(host_link_state(host, now).into()),
                aria_desc: Some(host_header_aria_desc(host, forwards)),
                menu: remote_machine_menu(host),
            });
            for mut row in host_rows {
                row.row_ix = next_ix;
                next_ix += 1;
                entries.push(Entry::Item(row));
            }
        }
    }

    // 3. Matching sessions as a separate group when the filter has text.
    if filtering {
        let mut session_rows = Vec::new();
        for ws in &Settings::get(cx).workspaces {
            let target = ScopeId::local(ws.id.clone());
            collect_matching_sessions(
                &target,
                LOCAL_NAME,
                &ws.name,
                q,
                &active,
                &active_session,
                cx,
                &mut session_rows,
            );
        }
        for host in &all_hosts {
            if matches!(host.state, LinkState::Refused(_)) || host.state == LinkState::Down {
                continue;
            }
            for (ws_id, ws_name, _) in host_workspaces(host, cx) {
                let target = ScopeId {
                    machine: Machine::Host(host.id.clone()),
                    workspace: ws_id,
                };
                collect_matching_sessions(
                    &target,
                    &host.name,
                    &ws_name,
                    q,
                    &active,
                    &active_session,
                    cx,
                    &mut session_rows,
                );
            }
        }
        if !session_rows.is_empty() {
            entries.push(Entry::GroupHeader {
                id: "places.group.sessions".into(),
                title: "Sessions".into(),
            });
            for mut row in session_rows {
                row.row_ix = next_ix;
                next_ix += 1;
                entries.push(Entry::Item(row));
            }
        }
    }

    // 4. Unpaired/available devices and "Connect a device…".
    let pending_knocks: Vec<Knock> = devices::snapshot(cx).map(|d| d.pending).unwrap_or_default();
    let connect_hit = !filtering
        || fuzzy_indices("Connect a device", q).is_some()
        || fuzzy_indices("pair remote", q).is_some();
    let mut connect_rows = Vec::new();
    for knock in pending_knocks {
        if filtering && fuzzy_indices(&knock.name, q).is_none() && !connect_hit {
            continue;
        }
        let indices = if filtering {
            fuzzy_indices(&knock.name, q).unwrap_or_default()
        } else {
            vec![]
        };
        let knock_open = knock.clone();
        connect_rows.push(PlacesRow {
            row_ix: 0,
            label: knock.name.into(),
            indices,
            detail: Some("waiting to pair".into()),
            aria_desc: Some("waiting to pair".into()),
            current: false,
            dimmed: false,
            signal: Some(Signal::Wait),
            icon: None,
            open: Rc::new(move |win, cx| {
                let target = InviteTarget::Local {
                    name: LOCAL_NAME.into(),
                    host_id: remote::client_id(cx),
                    workspace: Workspace::get(cx).local_id().workspace.clone(),
                };
                remote::pair::open_confirm(target, knock_open.clone(), win, cx);
            }),
            drill: None,
            rename: None,
            menu: Some(Rc::new(connect_row_menu)),
        });
    }
    for host in unpaired_hosts {
        if filtering && fuzzy_indices(&host.name, q).is_none() && !connect_hit {
            continue;
        }
        let indices = if filtering {
            fuzzy_indices(&host.name, q).unwrap_or_default()
        } else {
            vec![]
        };
        let remote = host.remote.clone();
        connect_rows.push(PlacesRow {
            row_ix: 0,
            label: host.name.clone().into(),
            indices,
            detail: Some("not paired".into()),
            aria_desc: Some("not paired".into()),
            current: false,
            dimmed: true,
            signal: Some(Signal::Fail),
            icon: None,
            open: Rc::new(move |win, cx| {
                overlay::close(win, cx);
                remote::switch_to_host(remote.clone(), cx);
            }),
            drill: None,
            rename: None,
            menu: Some(remote_machine_menu(&host)),
        });
    }
    if connect_hit || !connect_rows.is_empty() {
        if !entries.is_empty() {
            entries.push(Entry::Divider);
        }
        if !connect_rows.is_empty() {
            entries.push(Entry::GroupHeader {
                id: "places.group.connect".into(),
                title: "Connect a device…".into(),
            });
            for mut row in connect_rows {
                row.row_ix = next_ix;
                next_ix += 1;
                entries.push(Entry::Item(row));
            }
        }
        if connect_hit {
            entries.push(Entry::Item(PlacesRow {
                row_ix: next_ix,
                label: "Connect a device…".into(),
                indices: if filtering {
                    fuzzy_indices("Connect a device…", q).unwrap_or_default()
                } else {
                    vec![]
                },
                detail: None,
                aria_desc: None,
                current: false,
                dimmed: false,
                signal: None,
                icon: Some(Icon::Plus),
                open: Rc::new(|win, cx| {
                    overlay::close(win, cx);
                    actions::dispatch(win, cx, "remote.connect");
                }),
                drill: None,
                rename: None,
                menu: Some(Rc::new(connect_row_menu)),
            }));
            next_ix += 1;
        }
    }

    (entries, next_ix)
}

#[allow(clippy::too_many_arguments)]
fn collect_matching_sessions(
    target: &ScopeId,
    machine_label: &str,
    ws_name: &str,
    query: &str,
    active: &ScopeId,
    active_session: &str,
    cx: &App,
    out: &mut Vec<PlacesRow>,
) {
    let Some(sessions) = kplaces::loaded_sessions(cx, target) else {
        return;
    };
    for s in sessions {
        let hay = format!("{machine_label} {ws_name} {}", s.name);
        if fuzzy_indices(&hay, query).is_none() {
            continue;
        }
        let indices = fuzzy_indices(&s.name, query).unwrap_or_default();
        let ctx = format!("{machine_label} › {ws_name}");
        let status = session_detail(&s);
        let detail = if status.is_empty() {
            ctx
        } else {
            format!("{ctx} · {status}")
        };
        let signal = if s.asks > 0 {
            Some(Signal::Wait)
        } else if s.working > 0 {
            Some(Signal::Pulse)
        } else {
            None
        };
        let current = active == target && active_session == s.id;
        let open_t = target.clone();
        let sid = s.id.clone();
        out.push(PlacesRow {
            row_ix: 0,
            label: s.name.into(),
            indices,
            aria_desc: Some(detail.clone().into()),
            detail: Some(detail.into()),
            current,
            dimmed: false,
            signal,
            icon: None,
            open: Rc::new(move |win, cx| open(open_t.clone(), Some(sid.clone()), win, cx)),
            drill: None,
            rename: None,
            menu: None,
        });
    }
}

fn hint_chip(
    id: &'static str,
    key_label: &'static str,
    label: &'static str,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    ui::quiet_button(id, "", cx)
        .test_support()
        .role(Role::Button)
        .aria_label(label)
        .h(segment::height())
        .px(space::XS)
        .gap(space::XS)
        .on_hint_click(move |_, window, cx| on_click(window, cx))
        .child(ui::kbd(key_label, cx))
        .child(
            div()
                .text_size(text::label())
                .text_color(t.muted)
                .child(label),
        )
        .into_any_element()
}

fn more_button(
    id: impl Into<gpui_kit::ElementId>,
    label: String,
    menu_fn: MenuFn,
    fallback_scroll: ScrollHandle,
    fallback_index: usize,
    cx: &App,
) -> AnyElement {
    ui::titled(
        ui::icon_button(id, Icon::More.size(control::SMALL_ICON), cx)
            .h(segment::height())
            .min_w(segment::height())
            .px(space::XS),
        label,
    )
    .test_support()
    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    .on_hint_click(move |e: &ClickEvent, window, cx| {
        cx.stop_propagation();
        let at = if e.is_keyboard() {
            menu::scroll_anchor(&fallback_scroll, fallback_index)
        } else {
            e.position()
        };
        menu_fn(cx).show(at, window, cx);
    })
    .into_any_element()
}

impl Render for PlacesPopover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let query = self.query(cx);
        let (entries, count) = build_entries(&query, cx);
        if count == 0 {
            self.selected = 0;
        } else if self.selected >= count {
            self.selected = count - 1;
        }
        let selected_ix = self.selected;
        let selected_can_drill = entries
            .iter()
            .any(|e| matches!(e, Entry::Item(r) if r.row_ix == selected_ix && r.drill.is_some()));
        let filter_focused = self.filter.read(cx).focus_handle(cx).is_focused(window);

        let filter_bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::SM)
            .px(space::MD)
            .py(space::SM)
            .border_b_1()
            .border_color(t.line)
            .child(
                div()
                    .flex_none()
                    .text_color(t.muted)
                    .child(Icon::Search.size(control::ICON)),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .child(
                        ui::input(&self.filter, cx)
                            .id("places.filter")
                            .aria_label("Filter places"),
                    )
                    .child(ui::anchor("places.filter")),
            );

        let list_body: AnyElement = if count == 0 {
            div()
                .px(space::LG)
                .py(space::XL)
                .child(ui::placeholder(format!("No matches for \"{query}\"."), cx))
                .into_any_element()
        } else {
            let scroll = self.scroll.clone();
            let children: Vec<AnyElement> = entries
                .into_iter()
                .enumerate()
                .map(|(entry_ix, entry)| match entry {
                    Entry::Divider => div()
                        .flex_none()
                        .h(space::XXS)
                        .my(space::XS)
                        .mx(space::MD)
                        .border_t_1()
                        .border_color(t.line)
                        .into_any_element(),
                    Entry::GroupHeader { id, title } => div()
                        .id(id)
                        .test_support()
                        .flex()
                        .flex_none()
                        .items_center()
                        .px(space::MD)
                        .pt(space::SM)
                        .pb(space::XXS)
                        .text_size(text::label())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.muted)
                        .child(title)
                        .into_any_element(),
                    Entry::MachineHeader {
                        id,
                        more_id,
                        name,
                        signal,
                        status,
                        tooltip,
                        aria_desc,
                        menu: menu_fn,
                    } => {
                        let more_label = format!("Actions for {name}");
                        let mut header = div()
                            .id(id)
                            .test_support()
                            .aria_label(name.clone())
                            .when_some(aria_desc, |d, desc| d.aria_description(desc))
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_between()
                            .gap(space::SM)
                            .px(space::MD)
                            .pt(space::SM)
                            .pb(space::XXS)
                            .when_some(tooltip, |d, tip| {
                                d.tooltip(move |w, cx| {
                                    let tip = tip.clone();
                                    Tooltip::element(move |_, _| tip.clone().test_text(tip.clone()))
                                        .build(w, cx)
                                })
                            })
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap(space::SM)
                                    .children(signal.map(|s| ui::signal_dot(s, cx)))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(text::label())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.muted)
                                            .child(name),
                                    )
                                    .when_some(status, |d, s| {
                                        d.child(
                                            div()
                                                .flex_none()
                                                .font_family(mono(cx))
                                                .text_size(text::label())
                                                .text_color(t.muted)
                                                .child(s),
                                        )
                                    }),
                            )
                            .child(more_button(
                                more_id,
                                more_label,
                                menu_fn.clone(),
                                scroll.clone(),
                                entry_ix,
                                cx,
                            ));
                        header = header.on_aux_click(move |e, w, cx| {
                            if e.is_secondary() {
                                menu_fn(cx).show(e.position(), w, cx);
                            }
                        });
                        header.into_any_element()
                    }
                    Entry::Item(row) => {
                        let ix = row.row_ix;
                        let sel = ix == selected_ix;
                        let dimmed = row.dimmed;
                        let fg = if dimmed { t.muted } else { t.fg };
                        let label_el = div()
                            .min_w_0()
                            .truncate()
                            .text_size(text::body())
                            .font_weight(if row.current {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(fg)
                            .child(if row.indices.is_empty() {
                                row.label.clone().into_any_element()
                            } else {
                                highlighted(row.label.clone(), &row.indices, cx).into_any_element()
                            });
                        let leading = div()
                            .flex()
                            .flex_none()
                            .w(control::ICON)
                            .items_center()
                            .justify_center()
                            .children(if let Some(sig) = row.signal {
                                Some(ui::signal_dot(sig, cx).into_any_element())
                            } else if row.current {
                                Some(
                                    div()
                                        .text_color(t.fg)
                                        .child(Icon::Check.size(control::SMALL_ICON))
                                        .into_any_element(),
                                )
                            } else {
                                row.icon.map(|ic| {
                                    div()
                                        .text_color(t.muted)
                                        .child(ic.size(control::SMALL_ICON))
                                        .into_any_element()
                                })
                            });

                        let open_fn = row.open;
                        let drill_fn = row.drill;
                        let menu_fn = row.menu;
                        let more_el = menu_fn.as_ref().map(|mf| {
                            more_button(
                                ("places.more", ix),
                                format!("Actions for {}", row.label),
                                mf.clone(),
                                scroll.clone(),
                                entry_ix,
                                cx,
                            )
                        });
                        let chevron_el = drill_fn.map(|df| {
                            ui::titled(
                                ui::icon_button(
                                    ("places.drill", ix),
                                    Icon::Chevron.size(control::CHEVRON),
                                    cx,
                                )
                                .h(segment::height())
                                .min_w(segment::height())
                                .px(space::XXS),
                                format!("Sessions in {}", row.label),
                            )
                            .test_support()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_hint_click(move |_, w, cx| {
                                cx.stop_propagation();
                                df(w, cx);
                            })
                        });

                        ui::list_row(("places.row", ix), sel, filter_focused, cx)
                            .role(Role::ListItem)
                            .aria_label(row.label)
                            .when_some(row.aria_desc, |el, d| el.aria_description(d))
                            .aria_selected(sel)
                            .when(row.current, |el| el.aria_toggled(true.into()))
                            .test_support()
                            .h(rail::row())
                            .mx(space::XS)
                            .px(space::SM)
                            .when(dimmed, |el| el.opacity(0.55))
                            .on_hint_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.selected = ix;
                                open_fn(window, cx);
                            }))
                            .when_some(menu_fn, |el, mf| {
                                el.on_aux_click(move |e, w, cx| {
                                    if e.is_secondary() {
                                        mf(cx).show(e.position(), w, cx);
                                    }
                                })
                            })
                            .child(leading)
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap(space::SM)
                                    .overflow_hidden()
                                    .child(label_el)
                                    .when_some(row.detail, |d, detail| {
                                        d.child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(text::label())
                                                .text_color(t.muted)
                                                .child(detail),
                                        )
                                    }),
                            )
                            .children(more_el)
                            .children(chevron_el)
                            .into_any_element()
                    }
                })
                .collect();

            div()
                .id("places.list")
                .test_support()
                .flex()
                .flex_1()
                .flex_col()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .py(space::XS)
                .children(children)
                .into_any_element()
        };

        let me_enter = cx.weak_entity();
        let me_drill = cx.weak_entity();
        let mut hints = Vec::with_capacity(3);
        if count > 0 {
            hints.push(hint_chip(
                "places.key.enter",
                "↵",
                "Switch",
                move |window, cx| {
                    let _ = me_enter.update(cx, |v, cx| v.activate(window, cx));
                },
                cx,
            ));
        }
        if selected_can_drill {
            hints.push(hint_chip(
                "places.key.drill",
                "→",
                "Sessions",
                move |window, cx| {
                    let _ = me_drill.update(cx, |v, cx| {
                        v.drill(window, cx);
                    });
                },
                cx,
            ));
        }
        hints.push(hint_chip(
            "places.key.esc",
            "Esc",
            "Close",
            overlay::close,
            cx,
        ));

        let footer = div()
            .id("places.footer")
            .test_support()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::MD)
            .px(space::MD)
            .py(space::XS)
            .border_t_1()
            .border_color(t.line)
            .children(hints)
            .child(ui::anchor("places.footer"));

        div()
            .id(SCREEN_ID)
            .key_context("Places")
            .test_support()
            .role(Role::Dialog)
            .aria_label("Places")
            .flex()
            .flex_1()
            .flex_col()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .capture_action(cx.listener(|this, jump: &actions::JumpRecent, window, cx| {
                this.activate_at(jump.0, window, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &InputMoveDown, _, cx| {
                this.move_by(1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &InputMoveUp, _, cx| {
                this.move_by(-1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &InputEnter, window, cx| {
                this.activate(window, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &InputMoveRight, window, cx| {
                let f = this.filter.read(cx);
                if f.cursor() >= f.value().len() && this.drill(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                let m = &e.keystroke.modifiers;
                if m.control && !m.platform && !m.alt && !m.shift {
                    match e.keystroke.key.as_str() {
                        "n" => {
                            this.move_by(1, cx);
                            window.prevent_default();
                            cx.stop_propagation();
                            return;
                        }
                        "p" => {
                            this.move_by(-1, cx);
                            window.prevent_default();
                            cx.stop_propagation();
                            return;
                        }
                        _ => {}
                    }
                }
                if !m.modified() && e.keystroke.key == "f2" && this.rename_selected(window, cx) {
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                if menu::is_trigger(e) {
                    this.open_row_menu(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .child(filter_bar)
            .child(list_body)
            .child(footer)
    }
}

fn base_screen(title: impl Into<SharedString>, cx: &mut App) -> Screen {
    Screen::new(SCREEN_ID, title)
        .picker()
        .list_first()
        .action("workspace.switch")
        .watch(&Hosts::global(cx))
        .watch(&remote::ports::Forwards::global(cx))
        .watch(&Settings::global(cx))
        .watch(&Workspace::global(cx))
        .watch(&Waiting::global(cx))
}

fn sessions_screen(
    machine: Machine,
    workspace: String,
    initial_query: String,
    cx: &mut App,
) -> Screen {
    let target = ScopeId {
        machine: machine.clone(),
        workspace: workspace.clone(),
    };
    let loaded = Workspace::get(cx).loaded_in(&target);
    let title = format!(
        "{} ▸ {}",
        machine_name(&machine, cx),
        workspace_name(&machine, &workspace, cx)
    );
    let mut screen = base_screen(title, cx)
        .empty("Nothing here yet.")
        .open_label("Open");
    if !initial_query.is_empty() {
        screen = screen.query(initial_query);
    }
    if !loaded {
        let res = kplaces::sessions(cx, machine.clone(), workspace.clone());
        let holder = cx.new(|cx| Interest::view(res.clone(), cx));
        screen = screen.watch(&res).watch(&holder);
    }
    let sessions_target = target.clone();
    let folders_target = target.clone();
    let repos_target = target.clone();
    let new_target = target;
    screen = screen
        .section("Sessions", move |cx| session_rows(&sessions_target, cx))
        .section("Folders", move |cx| {
            workspace_folder_rows(&folders_target, cx)
        });
    if loaded || new_target.is_local() {
        screen = screen.section("Repositories", move |cx| {
            workspace_repo_rows(&repos_target, cx)
        });
    }
    screen.screen_key("n", "New session", move |w, cx| {
        open_new_session(new_target.clone(), w, cx);
    })
}

fn workspace_folder_rows(target: &ScopeId, cx: &App) -> Vec<Row> {
    let Some(folders) = workspace_folders(target, cx) else {
        return vec![];
    };
    let ws = Workspace::get(cx);
    let loaded = ws.loaded_in(target);
    let repos = ws.repos_in(target);
    folders
        .into_iter()
        .enumerate()
        .map(|(i, folder)| {
            let label = display_path(&folder, target.is_local());
            let open_target = target.clone();
            let mut row = Row::new(label)
                .id(format!("ws.folder:{i}"))
                .open(move |win, cx| open(open_target.clone(), None, win, cx));
            if loaded {
                let norm = folder.trim_end_matches(['/', '\\']);
                let mains: HashSet<&str> = repos
                    .iter()
                    .filter(|r| r.worktree_of.is_none() && in_folder(&r.path, norm))
                    .map(|r| r.path.as_str())
                    .collect();
                let wts = repos
                    .iter()
                    .filter(|r| r.worktree_of.as_deref().is_some_and(|m| mains.contains(m)))
                    .count();
                let mut detail = count_label(mains.len(), "repo", "repos");
                if wts > 0 {
                    detail.push_str(&format!(" · {}", count_label(wts, "worktree", "worktrees")));
                }
                row = row.detail(detail);
            }
            row
        })
        .collect()
}

fn workspace_repo_rows(target: &ScopeId, cx: &App) -> Vec<Row> {
    let repos = Workspace::get(cx).repos_in(target);
    repos
        .iter()
        .filter(|r| r.worktree_of.is_none())
        .enumerate()
        .map(|(i, r)| {
            let wts = repos
                .iter()
                .filter(|wt| wt.worktree_of.as_deref() == Some(r.path.as_str()))
                .count();
            let mut detail = display_path(&r.path, target.is_local());
            if wts > 0 {
                detail.push_str(&format!(" · {}", count_label(wts, "worktree", "worktrees")));
            }
            let open_target = target.clone();
            let repo_path = r.path.clone();
            Row::new(r.name.clone())
                .id(format!("ws.repo:{i}"))
                .detail(detail)
                .open(move |win, cx| open_repo(open_target.clone(), repo_path.clone(), win, cx))
        })
        .collect()
}

fn open_repo(target: ScopeId, repo: String, window: &mut Window, cx: &mut App) {
    overlay::close(window, cx);
    open_target(target, Landing::Repo(repo), Some(window), cx);
}

fn session_rows(target: &ScopeId, cx: &App) -> Vec<Row> {
    let Some(list) = kplaces::loaded_sessions(cx, target) else {
        return vec![];
    };
    let w = Workspace::get(cx);
    let active_here = w.scope().id() == target;
    let active_session = w.session_id();
    let mut rows: Vec<Row> = list
        .into_iter()
        .map(|s| session_row(target, s, active_here, active_session))
        .collect();
    let new_target = target.clone();
    rows.push(
        Row::new("+ New session…")
            .id("places.newSession")
            .chord("n")
            .open(move |win, cx| {
                open_new_session(new_target.clone(), win, cx);
            }),
    );
    rows
}

fn session_row(target: &ScopeId, s: SessionPlace, active_here: bool, active_session: &str) -> Row {
    let detail = session_detail(&s);
    let open_target = target.clone();
    let sid = s.id.clone();
    let mut row = Row::new(s.name)
        .id(format!("session:{}", s.id))
        .open(move |win, cx| open(open_target.clone(), Some(sid.clone()), win, cx));
    if !detail.is_empty() {
        row = row.detail(detail);
    }
    if s.asks > 0 {
        row = row.signal(Signal::Wait);
    } else if s.working > 0 {
        row = row.signal(Signal::Pulse);
    } else if active_here && active_session == s.id {
        row = row.signal(Signal::Ready);
    }
    row
}

fn session_detail(s: &SessionPlace) -> String {
    let mut parts = Vec::new();
    if s.mission {
        parts.push("Mission".into());
    }
    if s.asks > 0 {
        parts.push(format!("Needs you ({})", s.asks));
    } else if s.working > 0 {
        parts.push(format!("Working {}", s.working));
    }
    parts.join(" · ")
}

fn open_machine_terminal(machine: &Machine, window: &mut Window, cx: &mut App) {
    match machine {
        Machine::Local => {
            overlay::close(window, cx);
            if !Workspace::get(cx).scope().id().is_local() {
                remote::switch_to_local(cx);
            }
            shell::enter_session(window, cx);
            terminal::open_local(window, cx);
        }
        Machine::Host(host_id) => {
            let Some(host) = host_by_id(host_id, cx).filter(|h| h.state == LinkState::Online)
            else {
                return;
            };
            overlay::close(window, cx);
            remote::switch_to_host(host.remote, cx);
            shell::enter_session(window, cx);
            terminal::open_current(None, window, cx);
        }
    }
}

fn edit_scope(machine: &Machine, cx: &App) -> Option<Scope> {
    match machine {
        Machine::Local => Some(Scope::local(
            Workspace::get(cx).local_id().workspace.clone(),
        )),
        Machine::Host(id) => host_by_id(id, cx).map(|h| h.remote.read(cx).scope().clone()),
    }
}

fn open_new_workspace(machine: Machine, window: &mut Window, cx: &mut App) {
    let Some(overlay) = overlay::of(window, cx) else {
        return;
    };
    let input = cx.new(|cx| InputState::new(window, cx).placeholder("Workspace name"));
    let focus = input.read(cx).focus_handle(cx);
    let submit_input = input.clone();
    let submit_machine = machine.clone();
    let submit = move |window: &mut Window, cx: &mut App| {
        let name = submit_input.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return;
        }
        let Some(scope) = edit_scope(&submit_machine, cx) else {
            return;
        };
        let win = window.window_handle();
        let target_machine = submit_machine.clone();
        workspace_then(
            &scope,
            WorkspaceEdit::Save { name, from: None },
            cx,
            move |id, cx| {
                if let Some(id) = id {
                    let target = ScopeId {
                        machine: target_machine,
                        workspace: id,
                    };
                    let _ = win.update(cx, |_, window, cx| open(target, None, window, cx));
                }
            },
        )
        .detach();
    };
    let enter_submit = submit.clone();
    let enter_win = window.window_handle();
    let sub = cx.subscribe(&input, move |_, e: &InputEvent, cx| {
        if matches!(e, InputEvent::PressEnter { .. }) {
            let _ = enter_win.update(cx, |_, window, cx| enter_submit(window, cx));
        }
    });
    let holder = cx.new(|_| sub);
    let body_input = input.clone();
    let primary_submit = submit.clone();
    let btn_submit = submit;
    let layer = Layer::new(
        "places.new",
        format!("New workspace · {}", machine_name(&machine, cx)),
        LayerKind::sheet(overlay::size::SHEET),
        move |_, cx| {
            let _keep = &holder;
            div()
                .flex()
                .flex_col()
                .gap(space::MD)
                .child(
                    ui::input(&body_input, cx)
                        .id("places.new.input")
                        .aria_label("Workspace name"),
                )
                .into_any_element()
        },
    )
    .focus(focus)
    .primary(primary_submit)
    .footer(move |_, cx| {
        let s = btn_submit.clone();
        div()
            .flex()
            .justify_end()
            .gap(space::SM)
            .child(
                ui::quiet_button("places.new.cancel", "Cancel", cx)
                    .test_support()
                    .on_hint_click(|_, w, cx| overlay::back(w, cx)),
            )
            .child(
                ui::primary_button("places.new.submit", "Create", cx)
                    .test_support()
                    .on_hint_click(move |_, w, cx| s(w, cx)),
            )
            .into_any_element()
    });
    overlay.update(cx, |o, cx| o.open(layer, window, cx));
}

fn open_rename_workspace(machine: Machine, ws_id: String, window: &mut Window, cx: &mut App) {
    let Some(overlay) = overlay::of(window, cx) else {
        return;
    };
    let current_name = workspace_name(&machine, &ws_id, cx);
    let input = cx.new(|cx| InputState::new(window, cx).default_value(current_name.clone()));
    input.update(cx, |s, cx| {
        s.focus(window, cx);
        s.select_all(window, cx);
    });
    let focus = input.read(cx).focus_handle(cx);
    let submit_input = input.clone();
    let submit_machine = machine.clone();
    let submit_id = ws_id.clone();
    let submit = move |window: &mut Window, cx: &mut App| {
        let to = submit_input.read(cx).value().trim().to_owned();
        if to.is_empty() || to == current_name {
            overlay::back(window, cx);
            return;
        }
        let Some(scope) = edit_scope(&submit_machine, cx) else {
            return;
        };
        let edit = WorkspaceEdit::Save {
            name: to,
            from: Some(submit_id.clone()),
        };
        let win = window.window_handle();
        workspace_then(&scope, edit, cx, move |_, cx| {
            let _ = win.update(cx, |_, w, cx| overlay::back(w, cx));
        })
        .detach();
    };
    let enter_submit = submit.clone();
    let enter_win = window.window_handle();
    let sub = cx.subscribe(&input, move |_, e: &InputEvent, cx| {
        if matches!(e, InputEvent::PressEnter { .. }) {
            let _ = enter_win.update(cx, |_, window, cx| enter_submit(window, cx));
        }
    });
    let holder = cx.new(|_| sub);
    let body_input = input.clone();
    let primary_submit = submit.clone();
    let btn_submit = submit;
    let layer = Layer::new(
        "places.rename",
        "Rename workspace",
        LayerKind::sheet(overlay::size::SHEET),
        move |_, cx| {
            let _keep = &holder;
            div()
                .flex()
                .flex_col()
                .gap(space::MD)
                .child(
                    ui::input(&body_input, cx)
                        .id("places.rename.input")
                        .aria_label("Workspace name"),
                )
                .into_any_element()
        },
    )
    .focus(focus)
    .primary(primary_submit)
    .footer(move |_, cx| {
        let s = btn_submit.clone();
        div()
            .flex()
            .justify_end()
            .gap(space::SM)
            .child(
                ui::quiet_button("places.rename.cancel", "Cancel", cx)
                    .test_support()
                    .on_hint_click(|_, w, cx| overlay::back(w, cx)),
            )
            .child(
                ui::primary_button("places.rename.submit", "Rename", cx)
                    .test_support()
                    .on_hint_click(move |_, w, cx| s(w, cx)),
            )
            .into_any_element()
    });
    overlay.update(cx, |o, cx| o.open(layer, window, cx));
}

fn open_delete_workspace(machine: Machine, ws_id: String, window: &mut Window, cx: &mut App) {
    let Some(overlay) = overlay::of(window, cx) else {
        return;
    };
    let name = workspace_name(&machine, &ws_id, cx);
    let confirm_machine = machine.clone();
    let confirm_id = ws_id.clone();
    let confirm = move |window: &mut Window, cx: &mut App| {
        delete_workspace(confirm_machine.clone(), confirm_id.clone(), window, cx);
    };
    let primary_confirm = confirm.clone();
    let title = format!("Delete {name}?");
    let layer = Layer::new(
        "places.delete",
        title,
        LayerKind::sheet(overlay::size::SHEET),
        move |_, cx| {
            div()
                .text_size(text::body())
                .text_color(theme(cx).muted)
                .child("Its folders stay on disk.")
                .into_any_element()
        },
    )
    .primary(primary_confirm)
    .footer(move |_, cx| {
        let c = confirm.clone();
        div()
            .flex()
            .justify_end()
            .gap(space::SM)
            .child(
                ui::quiet_button("places.delete.cancel", "Cancel", cx)
                    .test_support()
                    .on_hint_click(|_, w, cx| overlay::back(w, cx)),
            )
            .child(
                ui::danger_button("places.delete.confirm", "Delete", cx)
                    .test_support()
                    .on_hint_click(move |_, w, cx| c(w, cx)),
            )
            .into_any_element()
    });
    overlay.update(cx, |o, cx| o.open(layer, window, cx));
}

fn delete_workspace(machine: Machine, id: String, window: &mut Window, cx: &mut App) {
    let Some(scope) = edit_scope(&machine, cx) else {
        return;
    };
    let removed = ScopeId {
        machine: machine.clone(),
        workspace: id.clone(),
    };
    let tabs = dock::tabs_in(&removed, cx);
    let terminals: Vec<_> = tabs
        .iter()
        .filter(|t| {
            matches!(t.read(cx).doc, kernel::doc::Doc::Terminal { id, .. }
            if removed.is_local() && !t.read(cx).archived() && terminal::docked(id, cx))
        })
        .map(|t| t.read(cx).title(cx).to_string())
        .collect();
    if !terminals.is_empty() {
        say(
            format!("Close its terminal tabs first: {}", terminals.join(", ")),
            true,
            cx,
        );
        overlay::back(window, cx);
        return;
    }
    let fallback = Settings::in_scope(cx, scope.id())
        .and_then(|s| {
            s.workspaces
                .iter()
                .find(|w| w.id != id)
                .map(|w| w.id.clone())
        })
        .unwrap_or_default();
    let win = window.window_handle();
    workspace_then(&scope, WorkspaceEdit::Remove(id), cx, move |_, cx| {
        let _ = win.update(cx, |_, window, cx| {
            dock::forget_workspace_in(&removed, window, cx);
            if !removed.is_local() && Workspace::get(cx).scope().id() == &removed {
                open(
                    ScopeId {
                        machine: removed.machine.clone(),
                        workspace: fallback,
                    },
                    None,
                    window,
                    cx,
                );
            } else {
                overlay::back(window, cx);
            }
        });
        State::global(cx).update(cx, |state, _| state.hosts.remove(&removed));
    })
    .detach();
}

fn open_remove_host(id: String, name: String, window: &mut Window, cx: &mut App) {
    let Some(overlay) = overlay::of(window, cx) else {
        return;
    };
    let split = id.char_indices().nth(32).map_or(id.len(), |(i, _)| i);
    let (first, rest) = (id[..split].to_owned(), id[split..].to_owned());
    let confirm_id = id.clone();
    let confirm = move |window: &mut Window, cx: &mut App| {
        remote::remove_host(&confirm_id, window, cx);
        overlay::back(window, cx);
    };
    let primary_confirm = confirm.clone();
    let layer = Layer::new(
        "places.host.remove",
        format!("Remove {name}?"),
        LayerKind::sheet(overlay::size::SHEET),
        move |_, cx| {
            div()
                .flex()
                .flex_col()
                .gap(space::XS)
                .text_size(text::small())
                .text_color(theme(cx).muted)
                .child("Host ID")
                .child(div().font_family(mono(cx)).child(first.clone()))
                .when(!rest.is_empty(), |d| {
                    d.child(div().font_family(mono(cx)).child(rest.clone()))
                })
                .into_any_element()
        },
    )
    .primary(primary_confirm)
    .footer(move |_, cx| {
        let c = confirm.clone();
        div()
            .flex()
            .justify_end()
            .gap(space::SM)
            .child(
                ui::quiet_button("places.host.remove.cancel", "Cancel", cx)
                    .test_support()
                    .on_hint_click(|_, w, cx| overlay::back(w, cx)),
            )
            .child(
                ui::danger_button("places.host.remove.confirm", "Remove host", cx)
                    .test_support()
                    .on_hint_click(move |_, w, cx| c(w, cx)),
            )
            .into_any_element()
    });
    overlay.update(cx, |o, cx| o.open(layer, window, cx));
}

#[cfg(test)]
mod tests {
    use super::display_path;

    #[test]
    fn remote_display_path_strips_trailing_separators_except_roots() {
        assert_eq!(display_path("/srv/app/", false), "/srv/app");
        assert_eq!(display_path("/", false), "/");
        assert_eq!(display_path(r"C:\dev\", false), r"C:\dev");
        assert_eq!(display_path(r"C:\", false), r"C:\");
    }
}
