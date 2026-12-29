//! The list of every machine's workspaces, and what is in one of them.

use std::collections::{HashMap, HashSet};

use gpui_kit::{App, AppContext, Context, Entity, Subscription, Window};
use kernel::calls::{Machine, ScopeId};
use kernel::places::{self as kplaces, SessionPlace};
use kernel::remote::LinkState;
use kernel::remote::devices::{self, Knock};
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::waiting::Waiting;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::Icon;
use kit::fuzzy;
use kit::patterns::{Chooser, Level, Line, group, level, line, separator};
use kit::tokens::sheet;

use super::rows::{host_head, local_head, new_workspace_row, workspace_row};
use super::sheets::{delete_workspace, rename_workspace};
use super::{
    HostView, Hosts, LIST, LOCAL_NAME, Landing, host_workspaces, machine_name, open, open_beside,
    open_target, remote, workspace_name,
};
use crate::remote::pair::InviteTarget;
use crate::util::{count_label, shown_path};
use crate::{actions, window};

/// Redraws the list when what it shows changes, and holds session counts and expanded offline hosts.
pub(super) struct Seen {
    missions: HashMap<ScopeId, (Interest<Vec<SessionPlace>>, Subscription)>,
    expanded: HashSet<String>,
    _seen: Vec<Subscription>,
}

impl Seen {
    fn new(cx: &mut Context<Self>) -> Self {
        let me = cx.weak_entity();
        let devices = devices::observe(cx, move |cx| {
            me.update(cx, |_, cx| cx.notify()).ok();
        });
        let (hosts, forwards) = (Hosts::global(cx), remote::ports::Forwards::global(cx));
        let (settings, workspace) = (Settings::global(cx), Workspace::global(cx));
        let waiting = Waiting::global(cx);
        let mut seen = Seen {
            missions: HashMap::new(),
            expanded: HashSet::new(),
            _seen: vec![
                devices,
                cx.observe(&hosts, |this, _, cx| {
                    this.sync_online(cx);
                    cx.notify();
                }),
                cx.observe(&forwards, |_, _, cx| cx.notify()),
                cx.observe(&settings, |this, _, cx| {
                    this.sync_online(cx);
                    cx.notify();
                }),
                cx.observe(&workspace, |this, _, cx| {
                    this.sync_online(cx);
                    cx.notify();
                }),
                cx.observe(&waiting, |_, _, cx| cx.notify()),
                cx.observe(&kernel::inbox::Messages::global(cx), |_, _, cx| cx.notify()),
                cx.observe_global::<kernel::chat::Chats>(|_, cx| cx.notify()),
                kernel::council::live::observe_all(cx, |_, cx| cx.notify()),
                kernel::council::fixes::observe_all(cx, |_, cx| cx.notify()),
            ],
        };
        seen.sync_online(cx);
        seen
    }

    fn sync_online(&mut self, cx: &mut Context<Self>) {
        let ws = Workspace::get(cx);
        let mut needed: Vec<ScopeId> = Settings::get(cx)
            .workspaces
            .iter()
            .map(|w| ScopeId::local(w.id.clone()))
            .collect();
        for host in remote::hosts(cx) {
            if host.state != LinkState::Online {
                continue;
            }
            for (id, _, _) in host_workspaces(&host, cx) {
                needed.push(ScopeId {
                    machine: Machine::Host(host.id.clone()),
                    workspace: id,
                });
            }
        }
        needed.retain(|s| ws.scope().id() != s);
        self.missions.retain(|s, _| needed.contains(s));
        for scope in needed {
            self.watch(scope, cx);
        }
    }

    fn watch(&mut self, scope: ScopeId, cx: &mut Context<Self>) {
        if self.missions.contains_key(&scope) {
            return;
        }
        let res = kplaces::sessions(cx, scope.machine.clone(), scope.workspace.clone());
        let redraw = cx.observe(&res, |_, _, cx| cx.notify());
        self.missions
            .insert(scope, (Interest::view(res, cx), redraw));
    }

    pub(super) fn toggle_expanded(&mut self, host_id: &str, cx: &mut Context<Self>) {
        if !self.expanded.remove(host_id) {
            self.expanded.insert(host_id.to_owned());
        }
        cx.notify();
    }

    pub(super) fn set_expanded(&mut self, host_id: &str, open: bool, cx: &mut Context<Self>) {
        let changed = match open {
            true => self.expanded.insert(host_id.to_owned()),
            false => self.expanded.remove(host_id),
        };
        if changed {
            cx.notify();
        }
    }

    fn is_expanded(&self, host_id: &str) -> bool {
        self.expanded.contains(host_id)
    }
}

pub(super) struct WsEntry {
    pub(super) target: ScopeId,
    pub(super) name: String,
    pub(super) folders: Option<usize>,
}

struct Query<'a> {
    typed: &'a str,
    lit: bool,
}

impl Query<'_> {
    fn active(&self) -> bool {
        !self.typed.is_empty()
    }

    fn take(&mut self, matched: bool) -> bool {
        if matched && !self.lit {
            self.lit = true;
            true
        } else {
            false
        }
    }
}

/// All places, or what is in `within`.
pub(super) fn show(typed: &str, within: Option<&ScopeId>, window: &mut Window, cx: &mut App) {
    let seen = cx.new(Seen::new);
    let first = match within {
        Some(target) => inside(target.clone(), &seen, cx),
        None => all(seen.clone()),
    };
    let chooser = cx.new(|cx| {
        cx.observe(&seen, |_, _, cx| cx.notify()).detach();
        Chooser::new(LIST, first, typed, |w, cx| window::sink(w, cx), window, cx)
            .width(sheet::NARROW)
    });
    window::float(LIST, chooser, window, cx);
}

fn all(seen: Entity<Seen>) -> Level {
    level(
        "Workspaces",
        "Find a workspace or a machine",
        move |typed, cx| {
            let mut q = Query {
                typed: typed.trim(),
                lit: false,
            };
            let mut lines = Vec::new();
            let local_ws: Vec<WsEntry> = Settings::get(cx)
                .workspaces
                .iter()
                .map(|w| WsEntry {
                    target: ScopeId::local(w.id.clone()),
                    name: w.name.clone(),
                    folders: Some(w.folders.len()),
                })
                .collect();
            let hosts = remote::hosts(cx);
            let mut online_machines: Vec<(String, Vec<WsEntry>)> = Vec::new();

            append_local(&local_ws, &mut q, &seen, &mut lines, cx);
            online_machines.push((LOCAL_NAME.to_owned(), local_ws));

            for host in &hosts {
                let own: Vec<WsEntry> = host_workspaces(host, cx)
                    .into_iter()
                    .map(|(id, name, folders)| WsEntry {
                        target: ScopeId {
                            machine: Machine::Host(host.id.clone()),
                            workspace: id,
                        },
                        name,
                        folders: folders.map(|f| f.len()),
                    })
                    .collect();
                append_host(host, &own, &mut q, &seen, &mut lines, cx);
                if host.state == LinkState::Online {
                    online_machines.push((host.name.clone(), own));
                }
            }

            let knocks = devices::snapshot(cx).map(|d| d.pending).unwrap_or_default();
            for k in knocks {
                if let Some(letters) = fuzzy::find(q.typed, &k.name) {
                    let lit = q.active() && q.take(true);
                    lines.push(knock(k).typed(letters).here(lit));
                }
            }

            if q.active() {
                append_missions(&online_machines, &mut q, &mut lines, cx);
            }

            if let Some(letters) = fuzzy::find(q.typed, "Connect a machine…") {
                if !lines.is_empty() {
                    lines.push(separator());
                }
                let lit = q.active() && q.take(true);
                lines.push(
                    line("Connect a machine…")
                        .icon(Icon::Plus)
                        .section_start()
                        .typed(letters)
                        .here(lit)
                        .on_pick(|w, cx| {
                            crate::settings::close(cx);
                            actions::dispatch(w, cx, "remote.connect");
                        }),
                );
            }
            lines
        },
    )
}

fn append_local(
    workspaces: &[WsEntry],
    q: &mut Query<'_>,
    seen: &Entity<Seen>,
    lines: &mut Vec<Line>,
    cx: &App,
) {
    let m_hit = fuzzy::find(q.typed, LOCAL_NAME);
    let ws_hits = found(workspaces, q.typed, LOCAL_NAME, |w| &w.name);
    let new_hit = fuzzy::find(q.typed, "New workspace");
    if q.active() && m_hit.is_none() && ws_hits.is_empty() && new_hit.is_none() {
        return;
    }
    let m_found = m_hit.is_some();
    let head_lit = q.active() && q.take(m_found);
    lines.push(local_head(
        workspaces.len(),
        m_hit.unwrap_or_default(),
        head_lit,
    ));
    for (w, letters) in ws_hits {
        let direct = !m_found || fuzzy::find(q.typed, &w.name).is_some();
        let lit = match q.active() {
            true => q.take(direct),
            false => Workspace::get(cx).scope().id() == &w.target,
        };
        lines.push(workspace_row(w, false, letters, lit, seen, cx));
    }
    if let Some(letters) = new_hit {
        let lit = q.active() && q.take(true);
        lines.push(new_workspace_row().typed(letters).here(lit));
    }
}

fn append_host(
    host: &HostView,
    workspaces: &[WsEntry],
    q: &mut Query<'_>,
    seen: &Entity<Seen>,
    lines: &mut Vec<Line>,
    cx: &App,
) {
    let online = host.state == LinkState::Online;
    let expanded = host.state == LinkState::Down && seen.read(cx).is_expanded(&host.id);
    let m_hit = fuzzy::find(q.typed, &host.name);
    let ws_hits: Vec<(&WsEntry, Vec<usize>)> = match (q.active(), online || expanded) {
        (false, true) => workspaces.iter().map(|w| (w, Vec::new())).collect(),
        (false, false) => Vec::new(),
        (true, true) => found(workspaces, q.typed, &host.name, |w| &w.name),
        (true, false) => workspaces
            .iter()
            .filter_map(|w| Some((w, fuzzy::find(q.typed, &w.name)?)))
            .collect(),
    };
    if q.active() && m_hit.is_none() && ws_hits.is_empty() {
        return;
    }
    let m_found = m_hit.is_some();
    let head_lit = q.active() && q.take(m_found);
    lines.push(host_head(
        host,
        !workspaces.is_empty(),
        m_hit.unwrap_or_default(),
        head_lit,
        seen,
        cx,
    ));
    for (w, letters) in ws_hits {
        let direct = !m_found || fuzzy::find(q.typed, &w.name).is_some();
        let lit = match q.active() {
            true => q.take(direct),
            false => online && Workspace::get(cx).scope().id() == &w.target,
        };
        lines.push(workspace_row(w, !online, letters, lit, seen, cx));
    }
}

fn append_missions(
    machines: &[(String, Vec<WsEntry>)],
    q: &mut Query<'_>,
    lines: &mut Vec<Line>,
    cx: &App,
) {
    let mut missions = Vec::new();
    for (machine, workspaces) in machines {
        for w in workspaces {
            let place = format!("{machine}, {}", w.name);
            let own = kplaces::loaded_sessions(cx, &w.target).unwrap_or_default();
            for (m, letters) in found(&own, q.typed, &place, |m| &m.name) {
                let lit = q.take(true);
                let row = mission(&w.target, m, cx)
                    .place(Some(place.clone()))
                    .typed(letters)
                    .here(lit);
                missions.push(row);
            }
        }
    }
    if !missions.is_empty() {
        lines.push(group("Missions"));
        lines.append(&mut missions);
    }
}

/// Those `typed` is in the name of, or in the name with `place` before it.
fn found<'a, T>(
    items: &'a [T],
    typed: &str,
    place: &str,
    name: impl Fn(&T) -> &str,
) -> Vec<(&'a T, Vec<usize>)> {
    let letters = |t: &T| {
        let place = || fuzzy::find(typed, &format!("{place} {}", name(t)));
        fuzzy::find(typed, name(t)).or_else(|| place().map(|_| vec![]))
    };
    items
        .iter()
        .filter_map(|t| Some((t, letters(t)?)))
        .collect()
}

fn mission(target: &ScopeId, m: &SessionPlace, cx: &App) -> Line {
    let w = Workspace::get(cx);
    let here = w.scope().id() == target && w.session_id() == m.id;
    let line = line(m.name.clone()).here(here);
    let line = match m {
        m if m.asks > 0 => line.dot(Tone::Waits, "Needs you"),
        m if m.working > 0 => line.dot(Tone::Runs, "Working"),
        _ if here => line.icon(Icon::Check),
        _ => line.icon(Icon::Chat),
    };
    let (target, id) = (target.clone(), m.id.clone());
    line.on_pick(move |window, cx| open(target.clone(), Some(id.clone()), window, cx))
}

pub(super) fn inside(target: ScopeId, seen: &Entity<Seen>, cx: &mut App) -> Level {
    if Workspace::get(cx).scope().id() != &target {
        let target_watch = target.clone();
        seen.update(cx, |seen, cx| seen.watch(target_watch, cx));
    }
    let name = workspace_name(&target.machine, &target.workspace, cx);
    let title = match target.machine {
        Machine::Local => name.clone(),
        Machine::Host(_) => format!("{name} on {}", machine_name(&target.machine, cx)),
    };
    level(title, "Find a mission or a repository", move |typed, cx| {
        let typed = typed.trim();
        let new = target.clone();
        let new = line("New mission…")
            .icon(Icon::Plus)
            .on_pick(move |window, cx| {
                open_target(new.clone(), Landing::NewMission, Some(window), cx);
            });
        let missions = kplaces::loaded_sessions(cx, &target).unwrap_or_default();
        let missions = missions
            .iter()
            .map(|m| (m.name.clone(), mission(&target, m, cx)));
        let missions = missions.chain([("New mission…".into(), new)]).collect();
        let (machine, id, name) = (
            target.machine.clone(),
            target.workspace.clone(),
            name.clone(),
        );
        let rename = line("Rename…").icon(Icon::Edit);
        let rename = {
            let (machine, id, name) = (machine.clone(), id.clone(), name.clone());
            rename.on_pick(move |w, cx| {
                rename_workspace(machine.clone(), id.clone(), &name, w, cx);
            })
        };
        let delete = line("Delete…").icon(Icon::Trash).on_pick(move |w, cx| {
            delete_workspace(machine.clone(), id.clone(), &name, w, cx);
        });
        let beside = Workspace::window_of(&target, cx).is_none().then(|| {
            let (name, target) = ("Open in a new window", target.clone());
            let beside = line(name).icon(Icon::External).on_pick(move |w, cx| {
                window::sink(w, cx);
                open_beside(&target, cx);
            });
            (name.into(), beside)
        });
        let own = beside.into_iter();
        let own = own.chain([("Rename…".into(), rename), ("Delete…".into(), delete)]);
        let groups = [
            ("Missions", missions),
            ("Repositories", repositories(&target, cx)),
            ("This workspace", own.collect()),
        ];
        grouped(groups, typed)
    })
}

fn grouped<const N: usize>(
    groups: [(&'static str, Vec<(String, Line)>); N],
    typed: &str,
) -> Vec<Line> {
    let mut lines = Vec::new();
    for (name, own) in groups {
        let found = fuzzy::filter(&own, typed, |l| &l.0);
        if !found.is_empty() {
            lines.push(group(name));
        }
        let found = found.into_iter();
        lines.extend(found.map(|hit| hit.item.1.clone().typed(hit.indices)));
    }
    lines
}

fn repositories(target: &ScopeId, cx: &App) -> Vec<(String, Line)> {
    let repos = Workspace::get(cx).repos_in(target);
    let own = repos.iter().filter(|r| r.worktree_of.is_none());
    own.map(|r| {
        let own = Some(r.path.as_str());
        let trees = repos.iter().filter(|w| w.worktree_of.as_deref() == own);
        let trees = trees.count();
        let (target, path) = (target.clone(), r.path.clone());
        let line = line(r.name.clone())
            .icon(Icon::Repo)
            .place(Some(shown_path(&path, target.is_local())))
            .aside((trees > 0).then(|| count_label(trees, "worktree", "worktrees")))
            .on_pick(move |window, cx| {
                open_target(
                    target.clone(),
                    Landing::Repo(path.clone()),
                    Some(window),
                    cx,
                );
            });
        (r.name.clone(), line)
    })
    .collect()
}

/// A machine that asks to come in.
fn knock(knock: Knock) -> Line {
    let line = line(knock.name.clone()).dot(Tone::Waits, "Wants in");
    line.aside(Some("Wants in")).on_pick(move |window, cx| {
        let target = InviteTarget::Local {
            name: LOCAL_NAME.into(),
            host_id: remote::client_id(cx),
            workspace: Workspace::get(cx).local_id().workspace.clone(),
        };
        remote::pair::open_confirm(target, knock.clone(), window, cx);
    })
}
