//! The list of every machine's workspaces, and what is in one of them.

use gpui_kit::{App, AppContext, Context, Entity, Subscription, Window};
use kernel::calls::{Machine, ScopeId};
use kernel::places::{self as kplaces, SessionPlace};
use kernel::remote::LinkState;
use kernel::remote::devices::{self, Access, Knock};
use kernel::resource::{Interest, Resource};
use kernel::settings::Settings;
use kernel::waiting::Waiting;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::Icon;
use kit::patterns::{Chooser, Level, Line, group, level, line};
use ui::fuzzy;

use super::sheets::{delete_workspace, new_workspace, remove_host, rename_workspace};
use super::{
    HostView, Hosts, LIST, LOCAL_NAME, Landing, asks_for_machine, asks_for_scope, display_path,
    fuzzy_indices, host_link_state, host_workspaces, machine_name, open, open_target,
    open_terminal, remote, workspace_detail, workspace_name,
};
use crate::remote::pair::InviteTarget;
use crate::util::count_label;
use crate::{actions, window};

/// Redraws the list when what it shows changes, and holds the missions it reads.
struct Seen {
    missions: Option<(Interest<Vec<SessionPlace>>, Subscription)>,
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
        Seen {
            missions: None,
            _seen: vec![
                devices,
                cx.observe(&hosts, |_, _, cx| cx.notify()),
                cx.observe(&forwards, |_, _, cx| cx.notify()),
                cx.observe(&settings, |_, _, cx| cx.notify()),
                cx.observe(&workspace, |_, _, cx| cx.notify()),
                cx.observe(&waiting, |_, _, cx| cx.notify()),
            ],
        }
    }

    fn read(&mut self, missions: Entity<Resource<Vec<SessionPlace>>>, cx: &mut Context<Self>) {
        let redraw = cx.observe(&missions, |_, _, cx| cx.notify());
        self.missions = Some((Interest::view(missions, cx), redraw));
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
    });
    window::float(LIST, chooser, window, cx);
}

fn all(seen: Entity<Seen>) -> Level {
    level(
        "Workspaces",
        "Find a workspace or a mission",
        move |typed, cx| {
            let typed = typed.trim();
            let hosts = remote::hosts(cx);
            let mut lines = Vec::new();
            let local = Settings::get(cx).workspaces.iter();
            let local = local.map(|w| {
                (
                    ScopeId::local(w.id.clone()),
                    w.name.clone(),
                    Some(w.folders.len()),
                )
            });
            let mut machines = vec![(LOCAL_NAME.to_owned(), None, local.collect::<Vec<_>>())];
            for host in &hosts {
                let scope = |id| ScopeId {
                    machine: Machine::Host(host.id.clone()),
                    workspace: id,
                };
                let own = host_workspaces(host, cx).into_iter();
                let own =
                    own.map(|(id, name, folders)| (scope(id), name, folders.map(|f| f.len())));
                let word = off_word(&host.state);
                machines.push((host.name.clone(), word, own.collect()));
            }
            for (name, off, workspaces) in &machines {
                let found = found(workspaces, typed, name, |w| &w.1);
                if !found.is_empty() {
                    lines.push(group(name.clone()));
                }
                for ((target, name, folders), letters) in found {
                    let line = workspace(target, name, *folders, *off, &seen, cx);
                    lines.push(line.typed(letters));
                }
            }
            if !typed.is_empty() {
                let mut missions = Vec::new();
                for (machine, _, workspaces) in &machines {
                    for (target, name, _) in workspaces {
                        let place = format!("{machine}, {name}");
                        let own = kplaces::loaded_sessions(cx, target).unwrap_or_default();
                        for (m, letters) in found(&own, typed, &place, |m| &m.name) {
                            let line = mission(target, m, cx).place(Some(place.clone()));
                            missions.push(line.typed(letters));
                        }
                    }
                }
                if !missions.is_empty() {
                    lines.push(group("Missions"));
                    lines.append(&mut missions);
                }
            }
            lines.extend(machine_lines(&hosts, typed, cx));
            lines
        },
    )
}

/// Those `typed` is in the name of, or in the name with `place` before it.
fn found<'a, T>(
    items: &'a [T],
    typed: &str,
    place: &str,
    name: impl Fn(&T) -> &str,
) -> Vec<(&'a T, Vec<usize>)> {
    let letters = |t: &T| {
        let place = || fuzzy_indices(&format!("{place} {}", name(t)), typed);
        fuzzy_indices(name(t), typed).or_else(|| place().map(|_| vec![]))
    };
    items
        .iter()
        .filter_map(|t| Some((t, letters(t)?)))
        .collect()
}

/// Why nothing can be read there now.
fn off_word(state: &LinkState) -> Option<&'static str> {
    match state {
        LinkState::Online => None,
        LinkState::Connecting => Some("Connecting"),
        LinkState::Reconnecting => Some("Connecting again"),
        LinkState::Down => Some("Offline"),
        LinkState::Refused(Access::Revoked) => Some("Shut this computer out"),
        LinkState::Refused(Access::Off) => Some("Lets nobody in now"),
        LinkState::Refused(Access::Unknown) => Some("Not connected yet"),
        LinkState::Incompatible { .. } => Some("Another version"),
    }
}

fn workspace(
    target: &ScopeId,
    name: &str,
    folders: Option<usize>,
    off: Option<&'static str>,
    seen: &Entity<Seen>,
    cx: &App,
) -> Line {
    let here = Workspace::get(cx).scope().id() == target;
    let asks = asks_for_scope(target, cx);
    let line = line(name.to_owned()).here(here);
    let line = match (here, asks) {
        (_, 1..) => line.dot(Tone::Waits, "Needs you"),
        (true, _) => line.icon(Icon::Check),
        _ => line.icon(Icon::Case),
    };
    let line = match off {
        Some(word) => line.aside(Some(word)),
        None => {
            let (seen, target) = (seen.clone(), target.clone());
            line.place(workspace_detail(folders, &target, cx))
                .aside((asks > 0).then(|| format!("{asks} waiting")))
                .inside(move |cx| inside(target.clone(), &seen, cx))
        }
    };
    let target = target.clone();
    line.on_pick(move |window, cx| open(target.clone(), None, window, cx))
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

fn inside(target: ScopeId, seen: &Entity<Seen>, cx: &mut App) -> Level {
    if !Workspace::get(cx).loaded_in(&target) {
        let own = kplaces::sessions(cx, target.machine.clone(), target.workspace.clone());
        seen.update(cx, |seen, cx| seen.read(own, cx));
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
        let own = vec![("Rename…".into(), rename), ("Delete…".into(), delete)];
        let groups = [
            ("Missions", missions),
            ("Repositories", repositories(&target, cx)),
            ("This workspace", own),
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
            .place(Some(display_path(&path, target.is_local())))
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

fn machine_lines(hosts: &[HostView], typed: &str, cx: &App) -> Vec<Line> {
    let asks = asks_for_machine(&Machine::Local, cx);
    let local = line(LOCAL_NAME)
        .icon(Icon::Machine)
        .aside((asks > 0).then(|| format!("{asks} waiting")))
        .inside(|_| local_acts());
    let mut lines = vec![(LOCAL_NAME.to_owned(), local)];
    lines.extend(hosts.iter().map(|h| (h.name.clone(), host(h, cx))));
    let knocks = devices::snapshot(cx).map(|d| d.pending).unwrap_or_default();
    lines.extend(knocks.into_iter().map(|k| (k.name.clone(), knock(k))));
    let connect = line("Connect a machine…").icon(Icon::Plus);
    let connect = connect.on_pick(|w, cx| actions::dispatch(w, cx, "remote.connect"));
    lines.push(("Connect a machine…".into(), connect));
    grouped([("Machines", lines)], typed)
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

fn host(host: &HostView, cx: &App) -> Line {
    let state = host_link_state(host, crate::util::now());
    let tone = match &host.state {
        LinkState::Online => Tone::Good,
        LinkState::Connecting | LinkState::Reconnecting => Tone::Runs,
        _ => Tone::Bad,
    };
    let asks = asks_for_machine(&host.scope.machine, cx);
    let ports = remote::ports::host_count(&host.id, cx);
    let counts = [(asks, "waiting", "waiting"), (ports, "port", "ports")].into_iter();
    let counts = counts.filter(|(n, ..)| *n > 0);
    let words: Vec<_> = counts
        .map(|(n, one, many)| count_label(n, one, many))
        .collect();
    let line = line(host.name.clone())
        .dot(tone, state.clone())
        .place(Some(state))
        .aside((!words.is_empty()).then(|| words.join(", ")));
    let own = host.clone();
    line.inside(move |_| host_acts(own.clone()))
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
        let (id, name) = (host.id.clone(), name.clone());
        lines.push(act("Disconnect…", Icon::Trash, move |w, cx| {
            remove_host(id.clone(), name.clone(), w, cx);
        }));
        lines
    })
}
