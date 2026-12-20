//! Places switcher (Mod+O): compact popover of machines, workspaces and sessions under the pill.

mod entries;
mod popover;
mod sheets;

use detached_core::sessions::MAIN;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Pixels, Point, Render, Role, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder,
};
use kernel::calls::{Machine, ScopeId};
use kernel::remote::devices::Access;
use kernel::remote::{LinkState, Remote};
use kernel::settings::Settings;
use kernel::waiting::{Kind as WaitKind, Waiting};
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::overlay::{self, Kind as LayerKind, Layer};
use ui::screen;
use ui::theme::{control, rail, segment};
use ui::{self, Signal, fuzzy, radius, space, text, theme};

use super::{State, caret};
use crate::remote::{self, HostView, Hosts};
use crate::util::{count_label, repo_counts, shorten_home};
use crate::{actions, keymap, shell};
use popover::PlacesPopover;
use sheets::sessions_screen;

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
            .when(!open, |b| b.tooltip(ui::tooltip::for_text(tip)))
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
        kernel::activity::say(format!("Couldn't connect to {}.", host.name), true, cx);
        return;
    }
    let mut attempted = next.read(cx).state() != &LinkState::Down;
    if matches!(
        next.read(cx).state(),
        LinkState::Down | LinkState::Reconnecting
    ) {
        next.read(cx).retry();
    }
    kernel::activity::say(format!("Connecting to {}…", host.name), false, cx);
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
            kernel::activity::say(format!("Couldn't connect to {host_name}."), true, cx);
        }
        LinkState::Refused(_) | LinkState::Incompatible { .. } => {
            State::global(cx).update(cx, |s, _| s.selection.clear());
            kernel::activity::say(format!("Couldn't connect to {host_name}."), true, cx);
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
