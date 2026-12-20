//! Entry builder and context menus for the Places popover.

use std::rc::Rc;

use gpui_kit::{App, SharedString, Window};
use kernel::calls::{Machine, ScopeId};
use kernel::places as kplaces;
use kernel::remote::LinkState;
use kernel::remote::devices::{self, Access, Knock};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use ui::overlay;
use ui::screen;
use ui::{Icon, Menu, Signal};

use super::sheets::{
    open_delete_workspace, open_machine_terminal, open_new_workspace, open_remove_host,
    open_rename_workspace, session_detail, sessions_screen,
};
use super::{
    HostView, LOCAL_NAME, asks_for_machine, asks_for_scope, fuzzy_indices, host_link_state,
    host_signal, host_workspaces, open, remote, workspace_row_detail,
};
use crate::remote::pair::InviteTarget;
use crate::{actions, settings};

pub(super) type ActionFn = Rc<dyn Fn(&mut Window, &mut App)>;
pub(super) type MenuFn = Rc<dyn Fn(&mut App) -> Menu>;

pub(super) struct PlacesRow {
    pub(super) row_ix: usize,
    pub(super) label: SharedString,
    pub(super) indices: Vec<usize>,
    pub(super) detail: Option<SharedString>,
    pub(super) aria_desc: Option<SharedString>,
    pub(super) current: bool,
    pub(super) dimmed: bool,
    pub(super) signal: Option<Signal>,
    pub(super) icon: Option<Icon>,
    pub(super) open: ActionFn,
    pub(super) drill: Option<ActionFn>,
    pub(super) rename: Option<ActionFn>,
    pub(super) menu: Option<MenuFn>,
}

pub(super) struct MachineHeader {
    pub(super) id: SharedString,
    pub(super) more_id: SharedString,
    pub(super) name: SharedString,
    pub(super) signal: Option<Signal>,
    pub(super) status: Option<SharedString>,
    pub(super) tooltip: Option<SharedString>,
    pub(super) aria_desc: Option<SharedString>,
    pub(super) menu: MenuFn,
}

pub(super) enum Entry {
    MachineHeader(MachineHeader),
    GroupHeader {
        id: SharedString,
        title: SharedString,
    },
    Divider,
    Item(PlacesRow),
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

struct QueryCtx<'a> {
    query: &'a str,
    filtering: bool,
    active: ScopeId,
    active_session: String,
}

impl QueryCtx<'_> {
    fn indices(&self, text: &str) -> Vec<usize> {
        if self.filtering {
            fuzzy_indices(text, self.query).unwrap_or_default()
        } else {
            vec![]
        }
    }
}

struct EntryList {
    entries: Vec<Entry>,
    next_ix: usize,
}

impl EntryList {
    fn push(&mut self, entry: Entry) {
        self.entries.push(entry);
    }

    fn push_row(&mut self, mut row: PlacesRow) {
        row.row_ix = self.next_ix;
        self.next_ix += 1;
        self.entries.push(Entry::Item(row));
    }

    fn push_rows(&mut self, rows: Vec<PlacesRow>) {
        for row in rows {
            self.push_row(row);
        }
    }
}

fn workspace_row(
    machine: Machine,
    ws_id: String,
    ws_name: String,
    folders: Option<&[String]>,
    ctx: &QueryCtx<'_>,
    cx: &App,
) -> PlacesRow {
    let indices = ctx.indices(&ws_name);
    let target = ScopeId {
        machine: machine.clone(),
        workspace: ws_id.clone(),
    };
    let current = ctx.active == target;
    let asks = asks_for_scope(&target, cx);
    let detail = workspace_row_detail(folders, &target, asks, cx);
    let open_t = target;
    let drill_m = machine.clone();
    let drill_id = ws_id.clone();
    let rename_m = machine.clone();
    let rename_id = ws_id.clone();
    PlacesRow {
        row_ix: 0,
        label: ws_name.into(),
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
                sessions_screen(drill_m.clone(), drill_id.clone(), String::new(), cx),
                win,
                cx,
            );
        })),
        rename: Some(Rc::new(move |win, cx| {
            open_rename_workspace(rename_m.clone(), rename_id.clone(), win, cx);
        })),
        menu: Some(workspace_menu(machine, ws_id)),
    }
}

fn push_local_section(ctx: &QueryCtx<'_>, out: &mut EntryList, cx: &App) {
    let local_asks = asks_for_machine(&Machine::Local, cx);
    let local_machine_hit = !ctx.filtering
        || fuzzy_indices(LOCAL_NAME, ctx.query).is_some()
        || fuzzy_indices("local", ctx.query).is_some();
    let mut local_rows = Vec::new();
    for w in &Settings::get(cx).workspaces {
        let hay = format!("{LOCAL_NAME} {}", w.name);
        if ctx.filtering && !local_machine_hit && fuzzy_indices(&hay, ctx.query).is_none() {
            continue;
        }
        local_rows.push(workspace_row(
            Machine::Local,
            w.id.clone(),
            w.name.clone(),
            Some(&w.folders),
            ctx,
            cx,
        ));
    }
    if !local_rows.is_empty() || !ctx.filtering {
        out.push(Entry::MachineHeader(MachineHeader {
            id: "places.machine.local".into(),
            more_id: "places.machine.more.local".into(),
            name: LOCAL_NAME.into(),
            signal: (local_asks > 0).then_some(Signal::Wait),
            status: (local_asks > 0).then(|| format!("{local_asks}!").into()),
            tooltip: None,
            aria_desc: Some("local".into()),
            menu: Rc::new(local_machine_menu),
        }));
        out.push_rows(local_rows);
    }
}

fn offline_host_rows(host: &HostView, host_hit: bool, ctx: &QueryCtx<'_>) -> Vec<PlacesRow> {
    let is_down = host.state == LinkState::Down;
    let state_word = if is_down {
        "offline"
    } else if host.state == LinkState::Reconnecting {
        "reconnecting…"
    } else {
        "connecting…"
    };
    let mut rows = Vec::new();
    if !host.workspaces.is_empty() {
        for (ws_id, ws_name) in &host.workspaces {
            let hay = format!("{} {ws_name}", host.name);
            if ctx.filtering && !host_hit && fuzzy_indices(&hay, ctx.query).is_none() {
                continue;
            }
            let target = ScopeId {
                machine: Machine::Host(host.id.clone()),
                workspace: ws_id.clone(),
            };
            let current = ctx.active == target;
            let open_t = target.clone();
            rows.push(PlacesRow {
                row_ix: 0,
                label: ws_name.clone().into(),
                indices: ctx.indices(ws_name),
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
        let label = if is_down {
            "Offline — Retry".into()
        } else {
            host.chip_meta().into()
        };
        rows.push(PlacesRow {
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
                if is_down {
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
    rows
}

fn host_rows(host: &HostView, host_hit: bool, ctx: &QueryCtx<'_>, cx: &App) -> Vec<PlacesRow> {
    match &host.state {
        LinkState::Online => {
            let mut rows = Vec::new();
            for (ws_id, ws_name, folders) in host_workspaces(host, cx) {
                let hay = format!("{} {ws_name}", host.name);
                if ctx.filtering && !host_hit && fuzzy_indices(&hay, ctx.query).is_none() {
                    continue;
                }
                rows.push(workspace_row(
                    Machine::Host(host.id.clone()),
                    ws_id,
                    ws_name,
                    folders.as_deref(),
                    ctx,
                    cx,
                ));
            }
            rows
        }
        LinkState::Down | LinkState::Connecting | LinkState::Reconnecting => {
            offline_host_rows(host, host_hit, ctx)
        }
        LinkState::Refused(Access::Revoked) if host_hit => {
            let rid = host.id.clone();
            let rname = host.name.clone();
            vec![PlacesRow {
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
            }]
        }
        LinkState::Refused(Access::Off) | LinkState::Incompatible { .. } if host_hit => {
            let remote = host.remote.clone();
            let meta: SharedString = host.chip_meta().into();
            vec![PlacesRow {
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
            }]
        }
        LinkState::Refused(_) | LinkState::Incompatible { .. } => vec![],
    }
}

fn push_remote_sections(
    all_hosts: &[HostView],
    now: i64,
    ctx: &QueryCtx<'_>,
    out: &mut EntryList,
    cx: &App,
) -> Vec<HostView> {
    let mut unpaired_hosts = Vec::new();
    for host in all_hosts {
        if matches!(host.state, LinkState::Refused(Access::Unknown)) {
            unpaired_hosts.push(host.clone());
            continue;
        }
        let host_hit = !ctx.filtering || fuzzy_indices(&host.name, ctx.query).is_some();
        let asks = asks_for_machine(&host.scope.machine, cx);
        let forwards = remote::ports::host_count(&host.id, cx);
        let rows = host_rows(host, host_hit, ctx, cx);
        if !rows.is_empty() || !ctx.filtering {
            out.push(Entry::MachineHeader(MachineHeader {
                id: format!("places.machine.host.{}", host.id).into(),
                more_id: format!("places.machine.more.{}", host.id).into(),
                name: host.name.clone().into(),
                signal: Some(host_signal(host)),
                status: host_header_status(host, asks, forwards),
                tooltip: Some(host_link_state(host, now).into()),
                aria_desc: Some(host_header_aria_desc(host, forwards)),
                menu: remote_machine_menu(host),
            }));
            out.push_rows(rows);
        }
    }
    unpaired_hosts
}

fn push_sessions_section(
    all_hosts: &[HostView],
    ctx: &QueryCtx<'_>,
    out: &mut EntryList,
    cx: &App,
) {
    if !ctx.filtering {
        return;
    }
    let mut session_rows = Vec::new();
    for ws in &Settings::get(cx).workspaces {
        let target = ScopeId::local(ws.id.clone());
        collect_matching_sessions(
            &target,
            LOCAL_NAME,
            &ws.name,
            ctx.query,
            &ctx.active,
            &ctx.active_session,
            cx,
            &mut session_rows,
        );
    }
    for host in all_hosts {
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
                ctx.query,
                &ctx.active,
                &ctx.active_session,
                cx,
                &mut session_rows,
            );
        }
    }
    if !session_rows.is_empty() {
        out.push(Entry::GroupHeader {
            id: "places.group.sessions".into(),
            title: "Sessions".into(),
        });
        out.push_rows(session_rows);
    }
}

fn push_connect_section(
    unpaired_hosts: Vec<HostView>,
    ctx: &QueryCtx<'_>,
    out: &mut EntryList,
    cx: &App,
) {
    let pending_knocks: Vec<Knock> = devices::snapshot(cx).map(|d| d.pending).unwrap_or_default();
    let connect_hit = !ctx.filtering
        || fuzzy_indices("Connect a device", ctx.query).is_some()
        || fuzzy_indices("pair remote", ctx.query).is_some();
    let mut connect_rows = Vec::new();
    for knock in pending_knocks {
        if ctx.filtering && fuzzy_indices(&knock.name, ctx.query).is_none() && !connect_hit {
            continue;
        }
        let indices = ctx.indices(&knock.name);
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
        if ctx.filtering && fuzzy_indices(&host.name, ctx.query).is_none() && !connect_hit {
            continue;
        }
        let indices = ctx.indices(&host.name);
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
    if !connect_hit && connect_rows.is_empty() {
        return;
    }
    if !out.entries.is_empty() {
        out.push(Entry::Divider);
    }
    if !connect_rows.is_empty() {
        out.push(Entry::GroupHeader {
            id: "places.group.connect".into(),
            title: "Connect a device…".into(),
        });
        out.push_rows(connect_rows);
    }
    if connect_hit {
        out.push_row(PlacesRow {
            row_ix: 0,
            label: "Connect a device…".into(),
            indices: ctx.indices("Connect a device…"),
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
        });
    }
}

pub(super) fn build_entries(raw_query: &str, cx: &App) -> (Vec<Entry>, usize) {
    let q = raw_query.trim();
    let ctx = QueryCtx {
        query: q,
        filtering: !q.is_empty(),
        active: Workspace::get(cx).scope().id().clone(),
        active_session: Workspace::get(cx).session_id().to_owned(),
    };
    let now = crate::util::now();
    let all_hosts = remote::hosts(cx);
    let mut out = EntryList {
        entries: Vec::new(),
        next_ix: 0,
    };

    push_local_section(&ctx, &mut out, cx);
    let unpaired_hosts = push_remote_sections(&all_hosts, now, &ctx, &mut out, cx);
    push_sessions_section(&all_hosts, &ctx, &mut out, cx);
    push_connect_section(unpaired_hosts, &ctx, &mut out, cx);

    (out.entries, out.next_ix)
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
