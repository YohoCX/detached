//! Places picker (Mod+O): machine → workspaces → sessions, plus the title-bar `machine / workspace` pill.

use std::collections::HashSet;

use detached_core::sessions::MAIN;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, Focusable, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder,
};
use kernel::calls::{Machine, Scope, ScopeId, WorkspaceEdit};
use kernel::places::{self as kplaces, SessionPlace};
use kernel::remote::devices::Access;
use kernel::remote::{LinkState, Remote};
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::waiting::{Kind as WaitKind, Waiting};
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::overlay::{self, Kind as LayerKind, Layer};
use ui::screen::{self, Row, Screen};
use ui::theme::{control, mono, segment};
use ui::{self, Menu, Signal, radius, space, text, theme};

use super::{State, caret, say, workspace_then};
use crate::remote::{self, HostView, Hosts};
use crate::util::{count_label, in_folder, repo_counts, shorten_home};
use crate::{actions, dock, keymap, settings, shell, terminal};

const SCREEN_ID: &str = "places";
const LATENCY_WARN_MS: u32 = 250;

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

fn pill_signal(host: &HostView) -> Signal {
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

impl Render for PlacePill {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let open = is_open(window, cx);
        let w = Workspace::get(cx);
        let ws_name = w.name(cx).map(str::to_owned);
        let active_host = remote::active_host(cx);
        let chord = keymap::chord_for_in("workspace.switch", window, cx);

        let (aria, desc, tip_text, max_w, signal, machine_label, ws_label, meta) =
            if let Some(host) = active_host {
                let meta = host.chip_meta();
                let aria = match &ws_name {
                    Some(ws) => format!("{} / {ws} · {meta}", host.name),
                    None => format!("{} · {meta}", host.name),
                };
                let tip = if chord.is_empty() {
                    format!("{aria} — Places")
                } else {
                    format!("{aria} — Places ({chord})")
                };
                (
                    aria,
                    host.state_tag(),
                    tip,
                    control::host_max(),
                    Some(pill_signal(&host)),
                    host.name,
                    ws_name,
                    Some(meta),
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
                    None,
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
                b.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .on_hint_click(|_, window, cx| toggle(window, cx))
            .children(signal.map(|s| ui::signal_dot(s, cx)))
            .child(div().min_w_0().truncate().child(machine_label))
            .when_some(ws_label, |d, ws| {
                d.child(div().flex_none().text_color(t.muted).child("/"))
                    .child(div().min_w_0().truncate().child(ws))
            })
            .when_some(meta, |d, meta| {
                d.child(
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .font_family(mono(cx))
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(format!("· {meta}")),
                )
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

/// Toggles Places on the window overlay; opens on the current workspace with Machines in Back.
pub(crate) fn toggle(window: &mut Window, cx: &mut App) {
    if is_open(window, cx) {
        overlay::close(window, cx);
        return;
    }
    let active = Workspace::get(cx).scope().id().clone();
    screen::open_stack(
        vec![machines_screen(cx), workspaces_screen(active.machine, cx)],
        window,
        cx,
    );
}

/// Opens Places at the session level with `query` pre-filled (Tab hand-over from session switcher).
pub(crate) fn open_sessions(query: String, window: &mut Window, cx: &mut App) {
    let active = Workspace::get(cx).scope().id().clone();
    screen::open_stack(
        vec![
            machines_screen(cx),
            workspaces_screen(active.machine.clone(), cx),
            sessions_screen(active.machine, active.workspace, query, cx)
                .search_rows(all_places_rows),
        ],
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
    State::global(cx).update(cx, |s, _| s.selection = None);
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
                    let ready = {
                        let w = w.read(cx);
                        !w.switching() && w.scope().id() == &target_obs
                    };
                    if ready {
                        State::global(cx).update(cx, |s, _| s.selection = None);
                        if let Landing::Repo(repo) = &landing {
                            w.update(cx, |w, cx| w.set_current(Some(repo.clone()), cx));
                        }
                        let _ = handle.update(cx, |_, window, cx| {
                            apply_landing(&landing, window, cx);
                        });
                    }
                });
                State::global(cx).update(cx, |s, _| s.selection = Some(selection));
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
    let handle = window.map(|w| w.window_handle());
    let target_obs = target.clone();
    let selection = cx.observe(&next, move |remote, cx| {
        if remote.read(cx).state() == &LinkState::Online {
            State::global(cx).update(cx, |s, _| s.selection = None);
            finish_remote(remote, &target_obs, &landing, cx);
            if let Some(win) = handle {
                let _ = win.update(cx, |_, window, cx| apply_landing(&landing, window, cx));
            }
        }
    });
    State::global(cx).update(cx, |s, _| {
        s.hosts.insert(target, next);
        s.selection = Some(selection);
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

fn folder_summary(folders: &[String], local: bool) -> Option<String> {
    let [first, rest @ ..] = folders else {
        return None;
    };
    let shown = display_path(first, local);
    Some(if rest.is_empty() {
        shown
    } else {
        format!("{shown} +{} more", rest.len())
    })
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

fn machines_screen(cx: &mut App) -> Screen {
    let active = Workspace::get(cx).scope().id().machine.clone();
    let hosts = remote::hosts(cx);
    let selected = match &active {
        Machine::Local => 0,
        Machine::Host(id) => hosts.iter().position(|h| &h.id == id).map_or(0, |i| i + 1),
    };
    base_screen("Places", cx)
        .search_rows(all_places_rows)
        .selected(selected)
        .open_label("Open")
        .section("Machines", machine_rows)
        .key("p", "Ports", |row, w, cx| {
            open_machine_ports(&row.id, w, cx);
        })
        .screen_key("c", "Connect", |w, cx| {
            overlay::close(w, cx);
            actions::dispatch(w, cx, "remote.connect");
        })
        .screen_key("s", "Remote settings", |w, cx| {
            overlay::close(w, cx);
            settings::open(cx, "remote");
        })
        .key("t", "Terminal", |row, w, cx| {
            open_machine_terminal(&row.id, w, cx);
        })
        .key("d", "Remove", |row, w, cx| {
            prompt_remove_host_row(&row.id, w, cx);
        })
}

fn machine_rows(cx: &App) -> Vec<Row> {
    let now = crate::util::now();
    let local_ws = Settings::get(cx).workspaces.clone();
    let local_asks = asks_for_machine(&Machine::Local, cx);
    let mut local_detail = format!("{} ws", local_ws.len());
    if local_asks > 0 {
        local_detail.push_str(&format!(" · {local_asks}!"));
    }
    let local_single = (local_ws.len() == 1).then(|| local_ws[0].id.clone());
    let mut rows = vec![
        Row::new(LOCAL_NAME)
            .id("machine:local")
            .signal(if local_asks > 0 {
                Signal::Wait
            } else {
                Signal::Ready
            })
            .detail(local_detail)
            .search(format!("local {LOCAL_NAME}"))
            .drill(|_, cx| workspaces_screen(Machine::Local, cx))
            .open(move |w, cx| {
                if let Some(id) = &local_single {
                    open(ScopeId::local(id.clone()), None, w, cx);
                } else {
                    screen::open(workspaces_screen(Machine::Local, cx), w, cx);
                }
            })
            .menu(|_| {
                Menu::default()
                    .item("Ports", |w, cx| {
                        open_machine_ports("machine:local", w, cx);
                    })
                    .item("Open terminal", |w, cx| {
                        open_machine_terminal("machine:local", w, cx);
                    })
            }),
    ];

    for host in remote::hosts(cx) {
        let host_id = host.id.clone();
        let host_name = host.name.clone();
        let ws = host_workspaces(&host, cx);
        let asks = asks_for_machine(&host.scope.machine, cx);
        let forwards = remote::ports::host_count(&host_id, cx);
        let detail = host_machine_detail(&host, ws.len(), asks, forwards, now);
        let remote = host.remote.clone();
        let state = host.state.clone();
        let single_ws = (state == LinkState::Online && ws.len() == 1).then(|| ws[0].0.clone());

        let mut row = Row::new(host.name.clone())
            .id(format!("machine:host:{host_id}"))
            .signal(pill_signal(&host))
            .detail(detail);

        if !matches!(state, LinkState::Refused(Access::Revoked)) {
            let drill_id = host_id.clone();
            row = row.drill(move |_, cx| workspaces_screen(Machine::Host(drill_id.clone()), cx));
        }

        let open_id = host_id.clone();
        let open_name = host_name.clone();
        let open_state = state.clone();
        let open_remote = remote.clone();
        row = row.open(move |w, cx| match &open_state {
            LinkState::Online => {
                if let Some(ws_id) = &single_ws {
                    open(
                        ScopeId {
                            machine: Machine::Host(open_id.clone()),
                            workspace: ws_id.clone(),
                        },
                        None,
                        w,
                        cx,
                    );
                } else {
                    screen::open(workspaces_screen(Machine::Host(open_id.clone()), cx), w, cx);
                }
            }
            LinkState::Down => {
                screen::open(workspaces_screen(Machine::Host(open_id.clone()), cx), w, cx);
            }
            LinkState::Refused(Access::Revoked) => {
                open_remove_host(open_id.clone(), open_name.clone(), w, cx);
            }
            _ => {
                overlay::close(w, cx);
                remote::switch_to_host(open_remote.clone(), cx);
            }
        });

        let menu_id = host_id.clone();
        let menu_name = host_name.clone();
        let menu_online = state == LinkState::Online;
        row = row.menu(move |_| {
            let pid = format!("machine:host:{menu_id}");
            let mut m = Menu::default()
                .item("Ports", move |w, cx| {
                    open_machine_ports(&pid, w, cx);
                })
                .item("Remote settings", |w, cx| {
                    overlay::close(w, cx);
                    settings::open(cx, "remote");
                });
            if menu_online {
                let tid = format!("machine:host:{menu_id}");
                m = m.item("Host terminal", move |w, cx| {
                    open_machine_terminal(&tid, w, cx);
                });
            }
            let rid = menu_id.clone();
            let rname = menu_name.clone();
            m.separator().item("Remove host…", move |w, cx| {
                open_remove_host(rid.clone(), rname.clone(), w, cx);
            })
        });
        rows.push(row);
    }

    rows.push(
        Row::new("+ Connect a host…")
            .id("places.connect")
            .chord("c")
            .open(|w, cx| {
                overlay::close(w, cx);
                actions::dispatch(w, cx, "remote.connect");
            }),
    );
    rows
}

fn host_machine_detail(
    host: &HostView,
    ws_count: usize,
    asks: usize,
    forwards: usize,
    now: i64,
) -> String {
    let mut parts = Vec::new();
    match &host.state {
        LinkState::Online => {
            parts.push(host.chip_meta());
            if ws_count > 0 {
                parts.push(format!("{ws_count} ws"));
            }
            if asks > 0 {
                parts.push(format!("{asks}!"));
            }
        }
        LinkState::Connecting => parts.push("connecting…".into()),
        LinkState::Reconnecting => {
            if host.attempt > 0 {
                parts.push(format!("reconnecting… ({})", host.attempt));
            } else {
                parts.push("reconnecting…".into());
            }
        }
        LinkState::Down => {
            match host.last_seen_at {
                Some(ts) => parts.push(format!("seen {}", crate::util::ago_text(ts, now))),
                None => parts.push("down".into()),
            }
            if !host.workspaces.is_empty() {
                parts.push("cached".into());
            }
        }
        LinkState::Refused(Access::Revoked) => parts.push("revoked".into()),
        LinkState::Refused(Access::Off) => parts.push("remote off".into()),
        LinkState::Refused(Access::Unknown) => parts.push("not paired".into()),
        LinkState::Incompatible { .. } => parts.push("version mismatch".into()),
    }
    if forwards > 0 {
        parts.push(format!("⇄{forwards}"));
    }
    parts.join(" · ")
}

fn workspaces_screen(machine: Machine, cx: &mut App) -> Screen {
    let title = format!("{} ▸ Workspaces", machine_name(&machine, cx));
    let active = Workspace::get(cx).scope().id().clone();
    let selected = match &machine {
        Machine::Local => {
            let cur = Workspace::get(cx).local_id().workspace.as_str();
            Settings::get(cx)
                .workspaces
                .iter()
                .position(|w| w.id == cur)
                .unwrap_or(0)
        }
        Machine::Host(id) => host_by_id(id, cx)
            .and_then(|host| {
                let want = if active.machine == machine {
                    active.workspace.as_str()
                } else {
                    host.scope.workspace.as_str()
                };
                host_workspaces(&host, cx)
                    .iter()
                    .position(|(ws_id, _, _)| ws_id == want)
            })
            .unwrap_or(0),
    };
    let editable = match &machine {
        Machine::Local => true,
        Machine::Host(id) => host_by_id(id, cx).is_some_and(|h| h.state == LinkState::Online),
    };
    let rows_machine = machine.clone();
    let mut screen = base_screen(title, cx)
        .search_rows(all_places_rows)
        .selected(selected)
        .empty("No workspaces.")
        .open_label("Switch")
        .section("Workspaces", move |cx| workspace_rows(&rows_machine, cx))
        .screen_key("c", "Connect", |w, cx| {
            overlay::close(w, cx);
            actions::dispatch(w, cx, "remote.connect");
        });
    if editable {
        let m_new = machine;
        screen = screen
            .screen_key("n", "New workspace", move |w, cx| {
                open_new_workspace(m_new.clone(), w, cx);
            })
            .key("r", "Rename", |row, w, cx| {
                if let Some((machine, ws_id)) = parse_ws_row(&row.id) {
                    open_rename_workspace(machine, ws_id, w, cx);
                }
            })
            .key_hidden("f2", |row, w, cx| {
                if let Some((machine, ws_id)) = parse_ws_row(&row.id) {
                    open_rename_workspace(machine, ws_id, w, cx);
                }
            })
            .key("d", "Delete", |row, w, cx| {
                if let Some((machine, ws_id)) = parse_ws_row(&row.id) {
                    open_delete_workspace(machine, ws_id, w, cx);
                }
            })
            .key_hidden("delete", |row, w, cx| {
                if let Some((machine, ws_id)) = parse_ws_row(&row.id) {
                    open_delete_workspace(machine, ws_id, w, cx);
                }
            });
    }
    screen
}

fn parse_ws_row(id: &str) -> Option<(Machine, String)> {
    if let Some(ws) = id.strip_prefix("ws:local:") {
        return Some((Machine::Local, ws.to_owned()));
    }
    let (host, ws) = id.strip_prefix("ws:host:")?.split_once(':')?;
    Some((Machine::Host(host.to_owned()), ws.to_owned()))
}

fn workspace_rows(machine: &Machine, cx: &App) -> Vec<Row> {
    let active = Workspace::get(cx).scope().id().clone();
    let mut rows = Vec::new();
    match machine {
        Machine::Local => {
            for w in &Settings::get(cx).workspaces {
                let target = ScopeId::local(w.id.clone());
                let current = active == target;
                let asks = asks_for_scope(&target, cx);
                let detail = workspace_detail(Some(&w.folders), &target, asks, cx);
                let ws_id = w.id.clone();
                let open_target = target.clone();
                let drill_id = ws_id.clone();
                let rename_id = ws_id.clone();
                let del_id = ws_id.clone();
                let mut row = Row::new(w.name.clone())
                    .id(format!("ws:local:{ws_id}"))
                    .detail(detail)
                    .open(move |win, cx| open(open_target.clone(), None, win, cx))
                    .drill(move |_, cx| {
                        sessions_screen(Machine::Local, drill_id.clone(), String::new(), cx)
                    })
                    .menu(move |_| {
                        let r = rename_id.clone();
                        let d = del_id.clone();
                        Menu::default()
                            .item("Rename…", move |w, cx| {
                                open_rename_workspace(Machine::Local, r.clone(), w, cx);
                            })
                            .item("Delete…", move |w, cx| {
                                open_delete_workspace(Machine::Local, d.clone(), w, cx);
                            })
                    });
                if asks > 0 {
                    row = row.signal(Signal::Wait);
                } else if current {
                    row = row.signal(Signal::Ready);
                }
                rows.push(row);
            }
            rows.push(
                Row::new("+ New workspace…")
                    .id("places.newWorkspace")
                    .chord("n")
                    .open(|w, cx| open_new_workspace(Machine::Local, w, cx)),
            );
        }
        Machine::Host(host_id) => {
            let Some(host) = host_by_id(host_id, cx) else {
                return rows;
            };
            if host.state == LinkState::Down {
                for (ws_id, ws_name) in &host.workspaces {
                    rows.push(
                        Row::new(ws_name.clone())
                            .id(format!("ws:cached:{host_id}:{ws_id}"))
                            .detail("cached · offline")
                            .disabled(true),
                    );
                }
                let retry_remote = host.remote.clone();
                rows.push(Row::new("Retry now").id("places.retry").open(move |w, cx| {
                    retry_remote.read(cx).retry();
                    overlay::close(w, cx);
                    remote::switch_to_host(retry_remote.clone(), cx);
                }));
                let cached_id = host.id.clone();
                let cached_remote = host.remote.clone();
                rows.push(
                    Row::new("Read cached chats")
                        .id("places.cached")
                        .open(move |w, cx| {
                            remote::set_browse_cached(&cached_id, true, cx);
                            overlay::close(w, cx);
                            remote::switch_to_host(cached_remote.clone(), cx);
                        }),
                );
                return rows;
            }
            let online = host.state == LinkState::Online;
            for (ws_id, ws_name, folders) in host_workspaces(&host, cx) {
                let target = ScopeId {
                    machine: Machine::Host(host_id.clone()),
                    workspace: ws_id.clone(),
                };
                let current = active == target;
                let asks = asks_for_scope(&target, cx);
                let detail = workspace_detail(folders.as_deref(), &target, asks, cx);
                let open_target = target.clone();
                let mut row = Row::new(ws_name)
                    .id(format!("ws:host:{host_id}:{ws_id}"))
                    .detail(detail)
                    .open(move |win, cx| open(open_target.clone(), None, win, cx));
                if online {
                    let dm = Machine::Host(host_id.clone());
                    let dw = ws_id.clone();
                    row = row.drill(move |_, cx| {
                        sessions_screen(dm.clone(), dw.clone(), String::new(), cx)
                    });
                    let rm = Machine::Host(host_id.clone());
                    let dm2 = Machine::Host(host_id.clone());
                    let r_id = ws_id.clone();
                    let d_id = ws_id.clone();
                    row = row.menu(move |_| {
                        let rm = rm.clone();
                        let dm2 = dm2.clone();
                        let r = r_id.clone();
                        let d = d_id.clone();
                        Menu::default()
                            .item("Rename…", move |w, cx| {
                                open_rename_workspace(rm.clone(), r.clone(), w, cx);
                            })
                            .item("Delete…", move |w, cx| {
                                open_delete_workspace(dm2.clone(), d.clone(), w, cx);
                            })
                    });
                }
                if asks > 0 {
                    row = row.signal(Signal::Wait);
                } else if current {
                    row = row.signal(Signal::Ready);
                }
                rows.push(row);
            }
            if online {
                let m = Machine::Host(host_id.clone());
                rows.push(
                    Row::new("+ New workspace…")
                        .id("places.newWorkspace")
                        .chord("n")
                        .open(move |w, cx| open_new_workspace(m.clone(), w, cx)),
                );
            }
        }
    }
    rows
}

fn workspace_detail(folders: Option<&[String]>, target: &ScopeId, asks: usize, cx: &App) -> String {
    let mut parts = Vec::new();
    let ws = Workspace::get(cx);
    if ws.loaded_in(target) {
        let (repos, _) = repo_counts(ws.repos_in(target));
        parts.push(count_label(repos, "repo", "repos"));
    }
    if let Some(summary) = folders.and_then(|f| folder_summary(f, target.is_local())) {
        parts.push(summary);
    }
    if let Some(sessions) = kplaces::loaded_sessions(cx, target) {
        let missions = sessions.iter().filter(|s| s.mission).count();
        if missions > 0 {
            parts.push(count_label(missions, "session", "sessions"));
        }
    }
    if asks > 0 {
        parts.push(format!("{asks}!"));
    }
    if parts.is_empty() && folders.is_some() {
        parts.push("Empty".into());
    }
    parts.join(" · ")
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

/// Cross-level search rows across all machines, workspaces and already-loaded sessions.
fn all_places_rows(cx: &App) -> Vec<Row> {
    let mut rows = Vec::new();
    let active = Workspace::get(cx).scope().id().clone();
    let active_session = Workspace::get(cx).session_id().to_owned();

    // Local machine, workspaces, and loaded sessions.
    rows.push(
        Row::new(LOCAL_NAME)
            .id("machine:local")
            .signal(Signal::Ready)
            .search(format!("local {LOCAL_NAME}"))
            .drill(|_, cx| workspaces_screen(Machine::Local, cx))
            .open(|w, cx| screen::open(workspaces_screen(Machine::Local, cx), w, cx)),
    );
    for ws in &Settings::get(cx).workspaces {
        let target = ScopeId::local(ws.id.clone());
        let label = format!("{LOCAL_NAME} › {}", ws.name);
        let detail = workspace_detail(Some(&ws.folders), &target, asks_for_scope(&target, cx), cx);
        let open_t = target.clone();
        let drill_id = ws.id.clone();
        let mut row = Row::new(label)
            .id(format!("ws:local:{}", ws.id))
            .search(format!("local {LOCAL_NAME} {}", ws.name))
            .open(move |w, cx| open(open_t.clone(), None, w, cx))
            .drill(move |_, cx| {
                sessions_screen(Machine::Local, drill_id.clone(), String::new(), cx)
            });
        if !detail.is_empty() {
            row = row.detail(detail);
        }
        rows.push(row);
        if let Some(sessions) = kplaces::loaded_sessions(cx, &target) {
            for s in sessions {
                let slabel = format!("{LOCAL_NAME} › {} › {}", ws.name, s.name);
                let sid = s.id.clone();
                let open_s = target.clone();
                let mut row = Row::new(slabel)
                    .id(format!("session:local:{}:{}", ws.id, s.id))
                    .search(format!("local {LOCAL_NAME} {} {}", ws.name, s.name))
                    .open(move |w, cx| open(open_s.clone(), Some(sid.clone()), w, cx));
                let detail = session_detail(&s);
                if !detail.is_empty() {
                    row = row.detail(detail);
                }
                if s.asks > 0 {
                    row = row.signal(Signal::Wait);
                } else if s.working > 0 {
                    row = row.signal(Signal::Pulse);
                } else if active == target && active_session == s.id {
                    row = row.signal(Signal::Ready);
                }
                rows.push(row);
            }
        }
    }

    // Remote hosts, their workspaces (live or cached), and already-loaded sessions.
    for host in remote::hosts(cx) {
        let host_id = host.id.clone();
        let host_name = host.name.clone();
        let down = host.state == LinkState::Down;
        let revoked = matches!(host.state, LinkState::Refused(Access::Revoked));
        let remote = host.remote.clone();
        let open_id = host_id.clone();
        let open_name = host_name.clone();
        let open_state = host.state.clone();
        let mut mrow = Row::new(host_name.clone())
            .id(format!("machine:host:{host_id}"))
            .signal(pill_signal(&host))
            .detail(host.chip_meta())
            .open(move |w, cx| match &open_state {
                LinkState::Online | LinkState::Down => {
                    screen::open(workspaces_screen(Machine::Host(open_id.clone()), cx), w, cx);
                }
                LinkState::Refused(Access::Revoked) => {
                    open_remove_host(open_id.clone(), open_name.clone(), w, cx);
                }
                _ => {
                    overlay::close(w, cx);
                    remote::switch_to_host(remote.clone(), cx);
                }
            });
        if !revoked {
            let did = host_id.clone();
            mrow = mrow.drill(move |_, cx| workspaces_screen(Machine::Host(did.clone()), cx));
        }
        rows.push(mrow);
        if revoked {
            continue;
        }
        for (ws_id, ws_name, folders) in host_workspaces(&host, cx) {
            let target = ScopeId {
                machine: Machine::Host(host_id.clone()),
                workspace: ws_id.clone(),
            };
            let label = format!("{host_name} › {ws_name}");
            if down {
                rows.push(
                    Row::new(label)
                        .id(format!("ws:cached:{host_id}:{ws_id}"))
                        .detail("cached · offline")
                        .disabled(true),
                );
                continue;
            }
            let detail =
                workspace_detail(folders.as_deref(), &target, asks_for_scope(&target, cx), cx);
            let open_t = target.clone();
            let dm = Machine::Host(host_id.clone());
            let dw = ws_id.clone();
            let mut wrow = Row::new(label)
                .id(format!("ws:host:{host_id}:{ws_id}"))
                .open(move |w, cx| open(open_t.clone(), None, w, cx));
            if !detail.is_empty() {
                wrow = wrow.detail(detail);
            }
            if host.state == LinkState::Online {
                wrow = wrow
                    .drill(move |_, cx| sessions_screen(dm.clone(), dw.clone(), String::new(), cx));
            }
            rows.push(wrow);
            if let Some(sessions) = kplaces::loaded_sessions(cx, &target) {
                for s in sessions {
                    let slabel = format!("{host_name} › {ws_name} › {}", s.name);
                    let sid = s.id.clone();
                    let open_s = target.clone();
                    let mut row = Row::new(slabel)
                        .id(format!("session:{host_id}:{ws_id}:{}", s.id))
                        .open(move |w, cx| open(open_s.clone(), Some(sid.clone()), w, cx));
                    let detail = session_detail(&s);
                    if !detail.is_empty() {
                        row = row.detail(detail);
                    }
                    if s.asks > 0 {
                        row = row.signal(Signal::Wait);
                    } else if s.working > 0 {
                        row = row.signal(Signal::Pulse);
                    } else if active == target && active_session == s.id {
                        row = row.signal(Signal::Ready);
                    }
                    rows.push(row);
                }
            }
        }
    }
    rows
}

fn open_machine_ports(row_id: &str, window: &mut Window, cx: &mut App) {
    let machine = if row_id == "machine:local" {
        Machine::Local
    } else if let Some(host_id) = row_id.strip_prefix("machine:host:") {
        Machine::Host(host_id.to_owned())
    } else {
        return;
    };
    remote::ports::open_for(machine, window, cx);
}

fn open_machine_terminal(row_id: &str, window: &mut Window, cx: &mut App) {
    if row_id == "machine:local" {
        overlay::close(window, cx);
        if !Workspace::get(cx).scope().id().is_local() {
            remote::switch_to_local(cx);
        }
        shell::enter_session(window, cx);
        terminal::open_local(window, cx);
        return;
    }
    let Some(host_id) = row_id.strip_prefix("machine:host:") else {
        return;
    };
    let Some(host) = host_by_id(host_id, cx).filter(|h| h.state == LinkState::Online) else {
        return;
    };
    overlay::close(window, cx);
    remote::switch_to_host(host.remote, cx);
    shell::enter_session(window, cx);
    terminal::open_current(None, window, cx);
}

fn prompt_remove_host_row(row_id: &str, window: &mut Window, cx: &mut App) {
    let Some(host_id) = row_id.strip_prefix("machine:host:") else {
        return;
    };
    let Some(host) = host_by_id(host_id, cx) else {
        return;
    };
    open_remove_host(host.id, host.name, window, cx);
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
