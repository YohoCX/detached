//! Rows, inline actions, and menus for machines and workspaces in Places.

use gpui_kit::{
    AnyElement, App, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement, Styled,
    Window, div, prelude::FluentBuilder,
};
use kernel::calls::Machine;
use kernel::remote::LinkState;
use kernel::remote::devices::Access;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, badge_of, row, tiny};
use kit::controls::{Menu, item, menu, show_menu};
use kit::fuzzy;
use kit::patterns::{Level, Line, level, line, row_action, row_mark, row_more};
use kit::theme::colors;
use kit::tokens::{DOT, HAIR, ICON_SMALL, height, space};

use super::list::{Seen, WsEntry, inside};
use super::sheets::{delete_workspace, new_workspace, remove_host, rename_host, rename_workspace};
use super::{
    Activity, HostView, LOCAL_NAME, open, open_terminal, remote, workspace_activity,
    workspace_detail,
};
use crate::util::count_label;
use crate::window;

fn machine_mark(state: Option<&LinkState>, cx: &App) -> AnyElement {
    let c = colors(cx);
    let (outer, inner, ring) = match state {
        None | Some(LinkState::Online) => (
            Some(Tone::Good.color(cx).opacity(0.22)),
            Some(Tone::Good.color(cx)),
            None,
        ),
        Some(LinkState::Connecting | LinkState::Reconnecting) => (
            Some(Tone::Runs.color(cx).opacity(0.22)),
            Some(Tone::Runs.color(cx)),
            None,
        ),
        Some(LinkState::Down) => (None, None, Some(c.t3)),
        Some(LinkState::Refused(_) | LinkState::Incompatible { .. }) => (
            Some(Tone::Bad.color(cx).opacity(0.22)),
            Some(Tone::Bad.color(cx)),
            None,
        ),
    };
    let mark = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(ICON_SMALL)
        .rounded_full()
        .when_some(outer, |d, bg| d.bg(bg));
    match (inner, ring) {
        (Some(fg), _) => mark
            .child(div().size(DOT).rounded_full().bg(fg))
            .into_any_element(),
        (None, Some(edge)) => mark
            .child(
                div()
                    .size(DOT + HAIR * 2.)
                    .rounded_full()
                    .border(HAIR)
                    .border_color(edge),
            )
            .into_any_element(),
        _ => mark.into_any_element(),
    }
}

fn local_menu() -> Menu {
    menu()
        .item(
            item("places.machine.new", "New workspace…")
                .icon(Icon::Plus)
                .on_click(|w, cx| new_workspace(Machine::Local, w, cx)),
        )
        .item(
            item("places.machine.ports", "Ports")
                .icon(Icon::Share)
                .on_click(|w, cx| {
                    window::sink(w, cx);
                    remote::ports::open_for(Machine::Local, w, cx);
                }),
        )
        .item(
            item("places.machine.terminal", "Terminal")
                .icon(Icon::Terminal)
                .on_click(|w, cx| {
                    window::sink(w, cx);
                    open_terminal(&Machine::Local, w, cx);
                }),
        )
}

pub(super) fn local_head(workspaces: usize, letters: Vec<usize>, lit: bool) -> Line {
    let count = count_label(workspaces, "workspace", "workspaces");
    line(LOCAL_NAME)
        .strong()
        .section_start()
        .typed(letters)
        .here(lit)
        .aside(Some(count))
        .tip(Some(LOCAL_NAME))
        .lead(|_, _, cx| machine_mark(None, cx))
        .hover_end(true, |rank, _, cx| {
            row()
                .flex_none()
                .gap(space::XS)
                .child(row_action(
                    ("places.ports", rank),
                    "Ports",
                    |w, cx| {
                        window::sink(w, cx);
                        remote::ports::open_for(Machine::Local, w, cx);
                    },
                    cx,
                ))
                .child(row_action(
                    ("places.terminal", rank),
                    "Terminal",
                    |w, cx| {
                        window::sink(w, cx);
                        open_terminal(&Machine::Local, w, cx);
                    },
                    cx,
                ))
                .child(row_more(
                    ("places.more", rank),
                    format!("More for {LOCAL_NAME}"),
                    |at, w, cx| show_menu(local_menu(), at, w, cx),
                    cx,
                ))
                .into_any_element()
        })
        .on_menu(|at, w, cx| show_menu(local_menu(), at, w, cx))
        .inside(|_| local_acts())
        .quiet_inside()
}

fn host_state_line(host: &HostView) -> String {
    match &host.state {
        LinkState::Online => match host.path_label() {
            Some(path) => format!("online · {path}"),
            None => "online".into(),
        },
        LinkState::Connecting => "Connecting…".into(),
        LinkState::Reconnecting => match host.attempt {
            0 => "Reconnecting…".into(),
            n => format!("Reconnecting… ({n})"),
        },
        LinkState::Down => match host.last_seen_at {
            Some(ts) => format!(
                "Offline, seen {}",
                crate::util::ago_text(ts, crate::util::now())
            ),
            None => "Offline".into(),
        },
        LinkState::Refused(Access::Revoked) => "Revoked".into(),
        LinkState::Refused(Access::Off) => "Remote off".into(),
        LinkState::Refused(Access::Unknown) => "Not paired".into(),
        LinkState::Incompatible { .. } => "Version mismatch".into(),
    }
}

fn host_menu(host: &HostView) -> Menu {
    let machine = Machine::Host(host.id.clone());
    let mut m = menu();
    if host.state == LinkState::Online {
        let new = machine.clone();
        m = m.item(
            item("places.machine.new", "New workspace…")
                .icon(Icon::Plus)
                .on_click(move |w, cx| new_workspace(new.clone(), w, cx)),
        );
    }
    if host.state == LinkState::Down {
        let (kept, id) = (host.remote.clone(), host.id.clone());
        m = m.item(
            item("places.machine.cached", "Read the chats kept here")
                .icon(Icon::Chat)
                .on_click(move |w, cx| {
                    window::sink(w, cx);
                    remote::set_browse_cached(&id, true, cx);
                    remote::switch_to_host(kept.clone(), cx);
                }),
        );
    }
    if matches!(
        host.state,
        LinkState::Refused(_) | LinkState::Incompatible { .. }
    ) {
        let shown = host.remote.clone();
        m = m.item(
            item("places.machine.open", "Open")
                .icon(Icon::External)
                .on_click(move |w, cx| {
                    window::sink(w, cx);
                    remote::switch_to_host(shown.clone(), cx);
                }),
        );
    }
    if host.state != LinkState::Online {
        let ports = machine.clone();
        m = m.item(
            item("places.machine.ports", "Ports")
                .icon(Icon::Share)
                .on_click(move |w, cx| {
                    window::sink(w, cx);
                    remote::ports::open_for(ports.clone(), w, cx);
                }),
        );
    }
    let (rename_id, rename_name) = (host.id.clone(), host.name.clone());
    let (drop_id, drop_name) = (host.id.clone(), host.name.clone());
    m.item(
        item("places.machine.rename", "Rename…")
            .icon(Icon::Edit)
            .on_click(move |w, cx| rename_host(rename_id.clone(), &rename_name, w, cx)),
    )
    .line()
    .item(
        item("places.machine.remove", "Disconnect…")
            .icon(Icon::Trash)
            .danger()
            .on_click(move |w, cx| remove_host(drop_id.clone(), drop_name.clone(), w, cx)),
    )
}

fn host_actions(host: &HostView, rank: usize, cx: &App) -> AnyElement {
    let more_host = host.clone();
    let more = row_more(
        ("places.more", rank),
        format!("More for {}", host.name),
        move |at, w, cx| show_menu(host_menu(&more_host), at, w, cx),
        cx,
    );
    // Stops presses on inline buttons from folding or opening an offline machine head.
    let mut bar = row()
        .flex_none()
        .gap(space::XS)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
    match &host.state {
        LinkState::Online => {
            let ports = Machine::Host(host.id.clone());
            let term = Machine::Host(host.id.clone());
            bar = bar
                .child(row_action(
                    ("places.ports", rank),
                    "Ports",
                    move |w, cx| {
                        window::sink(w, cx);
                        remote::ports::open_for(ports.clone(), w, cx);
                    },
                    cx,
                ))
                .child(row_action(
                    ("places.terminal", rank),
                    "Terminal",
                    move |w, cx| {
                        window::sink(w, cx);
                        open_terminal(&term, w, cx);
                    },
                    cx,
                ));
        }
        LinkState::Down => {
            let again = host.remote.clone();
            bar = bar.child(row_action(
                ("places.connect", rank),
                "Connect",
                move |w, cx| {
                    window::sink(w, cx);
                    again.read(cx).retry();
                    remote::switch_to_host(again.clone(), cx);
                },
                cx,
            ));
        }
        LinkState::Refused(_) | LinkState::Incompatible { .. } => {
            let shown = host.remote.clone();
            bar = bar.child(row_action(
                ("places.connect", rank),
                "Open",
                move |w, cx| {
                    window::sink(w, cx);
                    remote::switch_to_host(shown.clone(), cx);
                },
                cx,
            ));
        }
        LinkState::Connecting | LinkState::Reconnecting => {
            let ports = Machine::Host(host.id.clone());
            bar = bar.child(row_action(
                ("places.ports", rank),
                "Ports",
                move |w, cx| {
                    window::sink(w, cx);
                    remote::ports::open_for(ports.clone(), w, cx);
                },
                cx,
            ));
        }
    }
    bar.child(more).into_any_element()
}

pub(super) fn host_head(
    host: &HostView,
    has_workspaces: bool,
    letters: Vec<usize>,
    lit: bool,
    seen: &Entity<Seen>,
    cx: &App,
) -> Line {
    let state_line = host_state_line(host);
    let ports = remote::ports::host_count(&host.id, cx);
    let aside = (ports > 0).then(|| count_label(ports, "port", "ports"));
    let tip = format!("{} — {state_line}", host.name);
    let state = host.state.clone();
    let act_host = host.clone();
    let menu_host = host.clone();
    let head = line(host.name.clone())
        .strong()
        .section_start()
        .typed(letters)
        .here(lit)
        .place(Some(state_line))
        .aside(aside)
        .tip(Some(tip))
        .lead(move |_, _, cx| machine_mark(Some(&state), cx))
        .on_menu(move |at, w, cx| show_menu(host_menu(&menu_host), at, w, cx));
    // The one thing to do with a machine that is away stays in sight.
    let head = match host.state {
        LinkState::Down => head.end(move |rank, _, cx| host_actions(&act_host, rank, cx)),
        _ => head.hover_end(true, move |rank, _, cx| host_actions(&act_host, rank, cx)),
    };
    if host.state == LinkState::Down && has_workspaces {
        let (toggle, open_seen, close_seen) = (seen.clone(), seen.clone(), seen.clone());
        let (id_t, id_o, id_c) = (host.id.clone(), host.id.clone(), host.id.clone());
        head.stays()
            .on_pick(move |_, cx| toggle.update(cx, |s, cx| s.toggle_expanded(&id_t, cx)))
            .on_right(move |_, cx| open_seen.update(cx, |s, cx| s.set_expanded(&id_o, true, cx)))
            .on_left(move |_, cx| close_seen.update(cx, |s, cx| s.set_expanded(&id_c, false, cx)))
    } else {
        let own = host.clone();
        head.inside(move |_| host_acts(own.clone())).quiet_inside()
    }
}

fn workspace_summary(activity: &Activity, detail: Option<&str>) -> Option<String> {
    if activity.working > 0 || activity.waits > 0 {
        let mut parts = Vec::new();
        if activity.working > 0 {
            parts.push(format!("{} at work", activity.working));
        }
        if activity.waits > 0 {
            parts.push(count_label(activity.waits, "waits for you", "wait for you"));
        }
        return Some(parts.join(", "));
    }
    detail.map(str::to_owned)
}

fn workspace_menu(machine: Machine, id: String, name: String) -> Menu {
    let (rm_m, rm_id, rm_name) = (machine.clone(), id.clone(), name.clone());
    menu()
        .item(
            item("places.ws.rename", "Rename…")
                .icon(Icon::Edit)
                .on_click(move |w, cx| rename_workspace(machine.clone(), id.clone(), &name, w, cx)),
        )
        .item(
            item("places.ws.delete", "Delete…")
                .icon(Icon::Trash)
                .danger()
                .on_click(move |w, cx| {
                    delete_workspace(rm_m.clone(), rm_id.clone(), &rm_name, w, cx)
                }),
        )
}

pub(super) fn workspace_row(
    entry: &WsEntry,
    offline: bool,
    letters: Vec<usize>,
    lit: bool,
    seen: &Entity<Seen>,
    cx: &App,
) -> Line {
    let is_current = Workspace::get(cx).scope().id() == &entry.target;
    let badge_name = entry.name.clone();
    let pick_target = entry.target.clone();
    let row_line = line(entry.name.clone())
        .indent()
        .typed(letters)
        .here(lit)
        .tip(Some(entry.name.clone()))
        .lead(move |_, _, _| badge_of(&badge_name).into_any_element())
        .on_pick(move |window, cx| open(pick_target.clone(), None, window, cx));
    if offline {
        return row_line.dim();
    }
    let activity = workspace_activity(&entry.target, cx);
    let detail = (activity.working == 0 && activity.waits == 0)
        .then(|| workspace_detail(entry.folders, &entry.target, cx))
        .flatten();
    let summary = workspace_summary(&activity, detail.as_deref());
    let (working, waits) = (activity.working, activity.waits);
    let (m_btn, id_btn, name_btn) = (
        entry.target.machine.clone(),
        entry.target.workspace.clone(),
        entry.name.clone(),
    );
    let (m_key, id_key, name_key) = (m_btn.clone(), id_btn.clone(), name_btn.clone());
    let (seen, inside_target) = (seen.clone(), entry.target.clone());
    row_line
        .desc(summary)
        .end(move |_, _, cx| {
            row()
                .flex_none()
                .gap(space::SM)
                .when(working > 0, |r| {
                    r.child(tiny(format!("{working} at work")).dim())
                })
                .when(waits > 0, |r| {
                    r.child(
                        tiny(count_label(waits, "waits for you", "wait for you")).tone(Tone::Waits),
                    )
                })
                .when_some(detail.clone(), |r, d| r.child(tiny(d).faint()))
                .when(is_current, |r| {
                    r.child(row_mark(
                        "places.current",
                        Icon::Check,
                        "Current workspace",
                        cx,
                    ))
                })
                .into_any_element()
        })
        .hover_end(false, move |rank, _, cx| {
            let (m, id, name) = (m_btn.clone(), id_btn.clone(), name_btn.clone());
            row_more(
                ("places.more", rank),
                format!("More for {name}"),
                move |at, w, cx| {
                    show_menu(
                        workspace_menu(m.clone(), id.clone(), name.clone()),
                        at,
                        w,
                        cx,
                    )
                },
                cx,
            )
            .into_any_element()
        })
        .on_menu(move |at, w, cx| {
            show_menu(
                workspace_menu(m_key.clone(), id_key.clone(), name_key.clone()),
                at,
                w,
                cx,
            )
        })
        .inside(move |cx| inside(inside_target.clone(), &seen, cx))
        .quiet_inside()
}

pub(super) fn new_workspace_row() -> Line {
    line("New workspace")
        .indent()
        .lead(|_, _, _| {
            row()
                .flex_none()
                .justify_center()
                .w(height::badge())
                .child(Icon::Plus)
                .into_any_element()
        })
        .on_pick(|w, cx| new_workspace(Machine::Local, w, cx))
}

fn act(
    label: &'static str,
    icon: Icon,
    f: impl Fn(&mut Window, &mut App) + 'static,
) -> (String, Line) {
    (label.into(), line(label).icon(icon).on_pick(f))
}

fn acts(name: String, make: impl Fn() -> Vec<(String, Line)> + 'static) -> Level {
    level(name, "What to do with it", move |typed, _| {
        let own = make();
        let found = fuzzy::filter(&own, typed.trim(), |l| &l.0).into_iter();
        found
            .map(|hit| hit.item.1.clone().typed(hit.indices))
            .collect()
    })
}

fn local_acts() -> Level {
    acts(LOCAL_NAME.into(), || {
        vec![
            act("New workspace…", Icon::Plus, |w, cx| {
                new_workspace(Machine::Local, w, cx)
            }),
            act("Terminal", Icon::Terminal, |w, cx| {
                open_terminal(&Machine::Local, w, cx)
            }),
            act("Ports", Icon::Share, |w, cx| {
                remote::ports::open_for(Machine::Local, w, cx)
            }),
        ]
    })
}

fn host_acts(host: HostView) -> Level {
    let name = host.name.clone();
    acts(name.clone(), move || {
        let machine = || Machine::Host(host.id.clone());
        let mut lines = Vec::new();
        if host.state == LinkState::Online {
            let (new, terminal) = (machine(), machine());
            lines.push(act("New workspace…", Icon::Plus, move |w, cx| {
                new_workspace(new.clone(), w, cx);
            }));
            lines.push(act("Terminal", Icon::Terminal, move |w, cx| {
                open_terminal(&terminal, w, cx);
            }));
        }
        if host.state == LinkState::Down {
            let (again, kept, id) = (host.remote.clone(), host.remote.clone(), host.id.clone());
            lines.push(act("Try now", Icon::Refresh, move |_, cx| {
                again.read(cx).retry();
                remote::switch_to_host(again.clone(), cx);
            }));
            lines.push(act("Read the chats kept here", Icon::Chat, move |_, cx| {
                remote::set_browse_cached(&id, true, cx);
                remote::switch_to_host(kept.clone(), cx);
            }));
        }
        if matches!(
            host.state,
            LinkState::Refused(_) | LinkState::Incompatible { .. }
        ) {
            let shown = host.remote.clone();
            lines.push(act("Open", Icon::External, move |_, cx| {
                remote::switch_to_host(shown.clone(), cx);
            }));
        }
        let ports = machine();
        lines.push(act("Ports", Icon::Share, move |w, cx| {
            remote::ports::open_for(ports.clone(), w, cx);
        }));
        let (rename_id, rename_name) = (host.id.clone(), name.clone());
        lines.push(act("Rename…", Icon::Edit, move |w, cx| {
            rename_host(rename_id.clone(), &rename_name, w, cx);
        }));
        let (id, name) = (host.id.clone(), name.clone());
        lines.push(act("Disconnect…", Icon::Trash, move |w, cx| {
            remove_host(id.clone(), name.clone(), w, cx);
        }));
        lines
    })
}
