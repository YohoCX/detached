use std::collections::{HashMap, HashSet};

use detached_core::host::Op as ProcOp;
use detached_core::processes::Entry as ProcEntry;
use detached_core::types::Side;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, EntityId, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder,
};
use kernel::calls::Machine;
use kernel::doc::{DiffDoc, Doc};
use kernel::ports::{self as kports, Owner as PortOwner, Port};
use kernel::proc as procs;
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::workspace::Workspace;

use super::super::changes::{status_code, status_signal};
use super::super::room;
use super::{FAMILY, QuickLookItem, open_quick_look, open_source, screen_repos, toggle_room};
use crate::files::show_diff;
use crate::remote::ports::{self as remote_ports, ForwardState};
use crate::{dock, processes, util};
use ui::key_hints::HintClick;
use ui::theme::{mono, segment};
use ui::{self, Row, Screen, Signal, space, text, theme};

struct ProcessesState {
    defs: HashMap<String, Interest<Vec<ProcEntry>>>,
    ports: Option<(kernel::calls::ScopeId, Interest<Vec<Port>>)>,
    watched_log: Option<(EntityId, Subscription)>,
    _subs: [Subscription; 3],
}

impl ProcessesState {
    fn new(cx: &mut Context<Self>) -> Self {
        let forwards = crate::remote::ports::Forwards::global(cx);
        let _subs = [
            Workspace::observe(cx, |this: &mut Self, cx| this.sync(cx)),
            procs::observe_runs(cx),
            cx.observe(&forwards, |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            defs: HashMap::new(),
            ports: None,
            watched_log: None,
            _subs,
        };
        this.sync(cx);
        this
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let repos = screen_repos(cx);
        let active: HashSet<&str> = repos.iter().map(|r| r.path.as_str()).collect();
        self.defs.retain(|p, _| active.contains(p.as_str()));
        let scope = Workspace::get(cx).scope().clone();
        for r in &repos {
            self.defs.entry(r.path.clone()).or_insert_with(|| {
                Interest::view(procs::definitions_in(cx, scope.clone(), &r.path), cx)
            });
        }
        if self.ports.as_ref().map(|(id, _)| id) != Some(scope.id()) {
            let id = scope.id().clone();
            let interest = Interest::view(kports::listening(cx, scope), cx);
            self.ports = Some((id, interest));
        }
        cx.notify();
    }

    fn port_for(&self, repo: &str, name: &str, cx: &App) -> Option<Port> {
        let (_, interest) = self.ports.as_ref()?;
        let list = interest.loaded(cx)?.value.as_ref()?;
        list.iter()
            .find(|p| {
                matches!(
                    &p.owner,
                    PortOwner::Process { repo: r, name: n, .. } if r == repo && n == name
                )
            })
            .cloned()
    }

    fn port_column(&self, repo: &str, name: &str, cx: &App) -> Option<String> {
        let port = self.port_for(repo, name, cx)?;
        let machine = &Workspace::get(cx).scope().id().machine;
        match machine {
            Machine::Host(host_id) => {
                if let Some(fwd) = remote_ports::get(host_id, port.port, cx)
                    && matches!(fwd.state, ForwardState::Listening | ForwardState::Offline)
                {
                    Some(format!(":{} → :{}", port.port, fwd.local))
                } else {
                    Some(format!(":{}", port.port))
                }
            }
            Machine::Local => Some(format!(":{}", port.port)),
        }
    }

    fn process_rows(&self, cx: &App) -> Vec<Row> {
        let repos = screen_repos(cx);
        let multi = repos.len() > 1;
        room::session_processes(&repos, &self.defs, cx)
            .into_iter()
            .map(|p| {
                let (log_repo, log_name) = (p.repo.clone(), p.name.clone());
                let detail = if multi {
                    format!("{} · {}", p.repo_name, p.detail)
                } else {
                    p.detail
                };
                let port_col = self.port_column(&p.repo, &p.name, cx);
                let meta = match &port_col {
                    Some(col) => format!("{col} · {}", p.state_text),
                    None => p.state_text,
                };
                let mut search = format!("{} {}", p.repo_name, p.name);
                if let Some(col) = &port_col {
                    search.push(' ');
                    search.push_str(col);
                }
                Row::new(p.name.clone())
                    .id(format!("proc\0{}\0{}", p.repo, p.name))
                    .detail(detail)
                    .meta(meta)
                    .search(search)
                    .signal(p.signal)
                    .open(move |window, cx| {
                        ui::overlay::close(window, cx);
                        processes::show_run(log_repo.clone(), log_name.clone(), window, cx);
                    })
            })
            .collect()
    }

    fn file_rows(&self, cx: &App) -> Vec<Row> {
        let repos = screen_repos(cx);
        let multi = repos.len() > 1;
        let mut touched = Vec::new();
        for repo in &repos {
            if let Some(status) = Repo::get(cx, &repo.path).and_then(Repo::status) {
                for c in &status.changes {
                    touched.push((repo.path.clone(), repo.name.clone(), c.clone()));
                }
            }
        }
        let ql_items: Vec<_> = touched
            .iter()
            .map(|(repo, repo_name, c)| QuickLookItem::File {
                repo: repo.clone(),
                repo_name: repo_name.clone(),
                path: c.path.clone(),
                rev: None,
                status: Some(util::status_of(c)),
            })
            .collect();
        touched
            .into_iter()
            .enumerate()
            .map(|(idx, (repo, repo_name, c))| {
                let st = util::status_of(&c);
                let (open_repo, open_path) = (repo.clone(), c.path.clone());
                let diff = DiffDoc {
                    repo: repo.clone(),
                    path: c.path.clone(),
                    orig_path: c.orig_path.clone(),
                    left: Side::Head,
                    right: Side::Worktree,
                };
                let items = ql_items.clone();
                let mut row = Row::new(c.path.clone())
                    .id(format!("file\0{repo}\0{}", c.path))
                    .meta(status_code(st))
                    .search(format!("{repo_name} {}", c.path))
                    .signal(status_signal(st))
                    .open(move |window, cx| {
                        open_source(&open_repo, &open_path, window, cx);
                    })
                    .peek(move |window, cx| {
                        open_quick_look(items.clone(), idx, None, window, cx);
                    })
                    .menu(move |cx| crate::files::change_menu(diff.clone(), st, cx));
                if multi {
                    row = row.detail(repo_name);
                }
                row
            })
            .collect()
    }

    fn detail(&mut self, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let mut parts = row.id.split('\0');
        match parts.next() {
            Some("proc") => {
                let (Some(repo), Some(name)) = (parts.next(), parts.next()) else {
                    self.watched_log = None;
                    return div().into_any_element();
                };
                let repos = screen_repos(cx);
                let found = room::session_processes(&repos, &self.defs, cx)
                    .into_iter()
                    .find(|p| p.repo == repo && p.name == name);
                let scope = Workspace::get(cx).scope().clone();
                let run = procs::get_in(cx, scope.id(), repo, name);
                match (&run, scope.id().is_local()) {
                    (Some(p), true)
                        if self.watched_log.as_ref().map(|(id, _)| *id) != Some(p.entity_id()) =>
                    {
                        self.watched_log =
                            Some((p.entity_id(), cx.observe(p, |_, _, cx| cx.notify())));
                    }
                    (None, _) | (_, false) => self.watched_log = None,
                    _ => {}
                }
                let running = run.as_ref().is_some_and(|p| p.read(cx).running());
                let log_lines: Vec<String> = run
                    .as_ref()
                    .map(|p| {
                        let log = &p.read(cx).log;
                        log.iter()
                            .skip(log.len().saturating_sub(24))
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                let (act_repo, act_name) = (repo.to_owned(), name.to_owned());
                let (log_repo, log_name) = (repo.to_owned(), name.to_owned());
                let (signal, state_text, detail_text, repo_name) = match found {
                    Some(p) => (p.signal, p.state_text, p.detail, p.repo_name),
                    None => (
                        Signal::Neutral,
                        "stopped".into(),
                        String::new(),
                        Workspace::get(cx).name_of(repo).to_string(),
                    ),
                };
                let port_info = self.port_for(repo, name, cx);
                let port_col = self.port_column(repo, name, cx);
                let port_button: Option<AnyElement> = port_info.as_ref().and_then(|p| {
                    let remote_port = p.port;
                    match &scope.id().machine {
                        Machine::Local => Some(
                            ui::quiet_button(
                                "room.proc.openPort",
                                format!("Open :{remote_port}"),
                                cx,
                            )
                            .test_support()
                            .aria_label(format!("Open :{remote_port}"))
                            .h(segment::height())
                            .on_hint_click(move |_, _, cx| {
                                util::open_link(&format!("http://localhost:{remote_port}"), cx);
                            })
                            .into_any_element(),
                        ),
                        Machine::Host(host_id) => match remote_ports::get(host_id, remote_port, cx)
                        {
                            Some(fwd) if fwd.state == ForwardState::Listening => {
                                let local = fwd.local;
                                Some(
                                    ui::quiet_button(
                                        "room.proc.openPort",
                                        format!("Open :{local}"),
                                        cx,
                                    )
                                    .test_support()
                                    .aria_label(format!("Open :{local}"))
                                    .h(segment::height())
                                    .on_hint_click(move |_, _, cx| {
                                        util::open_link(&format!("http://localhost:{local}"), cx);
                                    })
                                    .into_any_element(),
                                )
                            }
                            Some(fwd) if !matches!(fwd.state, ForwardState::Failed(_)) => None,
                            _ if p.forwardable => {
                                let host_id = host_id.clone();
                                Some(
                                    ui::quiet_button(
                                        "room.proc.forward",
                                        format!("Forward :{remote_port}"),
                                        cx,
                                    )
                                    .test_support()
                                    .aria_label(format!("Forward :{remote_port}"))
                                    .h(segment::height())
                                    .on_hint_click(move |_, _, cx| {
                                        remote_ports::start(
                                            host_id.clone(),
                                            remote_port,
                                            remote_port,
                                            false,
                                            cx,
                                        );
                                    })
                                    .into_any_element(),
                                )
                            }
                            _ => None,
                        },
                    }
                });
                let meta_line = match &port_col {
                    Some(col) => format!("{repo_name} · {state_text} · {col} · {detail_text}"),
                    None => format!("{repo_name} · {state_text} · {detail_text}"),
                };
                let name_tip = SharedString::from(name.to_owned());
                div()
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(space::SM)
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap(space::SM)
                                    .child(ui::signal_dot(signal, cx))
                                    .child(
                                        div()
                                            .id("room.proc.title")
                                            .test_support()
                                            .min_w_0()
                                            .truncate()
                                            .tooltip(ui::tooltip::for_text(name_tip))
                                            .text_size(text::title())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.fg)
                                            .child(name.to_owned()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(space::XS)
                                    .child(if running {
                                        ui::quiet_button("room.proc.stop", "Stop", cx)
                                            .test_support()
                                            .h(segment::height())
                                            .on_hint_click(move |_, _, cx| {
                                                processes::control(
                                                    &scope,
                                                    act_repo.clone(),
                                                    act_name.clone(),
                                                    ProcOp::Stop,
                                                    cx,
                                                );
                                            })
                                            .into_any_element()
                                    } else {
                                        ui::primary_button("room.proc.start", "Start", cx)
                                            .test_support()
                                            .h(segment::height())
                                            .on_hint_click(move |_, _, cx| {
                                                processes::control(
                                                    &scope,
                                                    act_repo.clone(),
                                                    act_name.clone(),
                                                    ProcOp::Start,
                                                    cx,
                                                );
                                            })
                                            .into_any_element()
                                    })
                                    .children(port_button)
                                    .child(
                                        ui::quiet_button("room.proc.log", "Log", cx)
                                            .test_support()
                                            .h(segment::height())
                                            .on_hint_click(move |_, window, cx| {
                                                ui::overlay::close(window, cx);
                                                processes::show_run(
                                                    log_repo.clone(),
                                                    log_name.clone(),
                                                    window,
                                                    cx,
                                                );
                                            }),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(meta_line),
                    )
                    .when(!log_lines.is_empty(), |d| {
                        d.child(
                            ui::card_inset(div(), cx)
                                .p(space::SM)
                                .flex()
                                .flex_col()
                                .gap(space::XXS)
                                .font_family(mono(cx))
                                .text_size(text::label())
                                .text_color(t.muted)
                                .children(log_lines.into_iter().map(|line| div().child(line))),
                        )
                    })
                    .into_any_element()
            }
            Some("file") => {
                self.watched_log = None;
                let (Some(repo), Some(path)) = (parts.next(), parts.next()) else {
                    return div().into_any_element();
                };
                let (open_repo, open_path) = (repo.to_owned(), path.to_owned());
                let diff = DiffDoc {
                    repo: repo.to_owned(),
                    path: path.to_owned(),
                    orig_path: None,
                    left: Side::Head,
                    right: Side::Worktree,
                };
                let path_tip = SharedString::from(path.to_owned());
                div()
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(space::SM)
                            .child(
                                div()
                                    .id("room.file.title")
                                    .test_support()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .tooltip(ui::tooltip::for_text(path_tip))
                                    .font_family(mono(cx))
                                    .text_size(text::title())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(path.to_owned()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(space::XS)
                                    .child(
                                        ui::primary_button("room.file.open", "Open file", cx)
                                            .test_support()
                                            .h(segment::height())
                                            .on_hint_click(move |_, window, cx| {
                                                open_source(&open_repo, &open_path, window, cx);
                                            }),
                                    )
                                    .child(
                                        ui::quiet_button("room.file.diff", "Show diff", cx)
                                            .test_support()
                                            .h(segment::height())
                                            .on_hint_click(move |_, window, cx| {
                                                ui::overlay::close(window, cx);
                                                show_diff(cx, diff.clone(), true);
                                            }),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child(Workspace::get(cx).name_of(repo).to_string()),
                    )
                    .into_any_element()
            }
            _ => {
                self.watched_log = None;
                div().into_any_element()
            }
        }
    }
}

fn parse_proc_id(id: &str) -> Option<(&str, &str)> {
    let mut parts = id.split('\0');
    (parts.next() == Some("proc"))
        .then(|| Some((parts.next()?, parts.next()?)))
        .flatten()
}

pub(crate) fn toggle_processes(window: &mut Window, cx: &mut App) {
    toggle_room(
        "room.processes",
        |cx| {
            let state = cx.new(ProcessesState::new);
            let proc_state = state.clone();
            let file_state = state.clone();
            let detail_state = state.clone();
            let port_state = state.clone();
            Screen::new("room.processes", "Processes & Files")
                .action("room.processes")
                .family(FAMILY)
                .empty("No processes or modified files in this session.")
                .section("Processes", move |cx| proc_state.read(cx).process_rows(cx))
                .section("Files", move |cx| file_state.read(cx).file_rows(cx))
                .detail(move |row, _, cx| detail_state.update(cx, |s, cx| s.detail(row, cx)))
                .section_key(0, "s", "Start / Stop", |row, _, cx| {
                    let Some((repo, name)) = parse_proc_id(&row.id) else {
                        return;
                    };
                    let scope = Workspace::get(cx).scope().clone();
                    let running = procs::get_in(cx, scope.id(), repo, name)
                        .is_some_and(|p| p.read(cx).running());
                    let op = if running { ProcOp::Stop } else { ProcOp::Start };
                    processes::control(&scope, repo.to_owned(), name.to_owned(), op, cx);
                })
                .section_key(0, "p", "Forward port", move |row, _, cx| {
                    let Some((repo, name)) = parse_proc_id(&row.id) else {
                        return;
                    };
                    let Some(port) = port_state.read(cx).port_for(repo, name, cx) else {
                        return;
                    };
                    let p = port.port;
                    match &Workspace::get(cx).scope().id().machine {
                        Machine::Local => util::open_link(&format!("http://localhost:{p}"), cx),
                        Machine::Host(host_id) => match remote_ports::get(host_id, p, cx) {
                            Some(fwd) if fwd.state == ForwardState::Listening => {
                                util::open_link(&format!("http://localhost:{}", fwd.local), cx);
                            }
                            Some(fwd) if !matches!(fwd.state, ForwardState::Failed(_)) => {}
                            _ if port.forwardable => {
                                remote_ports::start(host_id.clone(), p, p, false, cx);
                            }
                            _ => {}
                        },
                    }
                })
                .section_key(0, "l", "Log", |row, window, cx| {
                    let Some((repo, name)) = parse_proc_id(&row.id) else {
                        return;
                    };
                    ui::overlay::close(window, cx);
                    processes::show_run(repo.to_owned(), name.to_owned(), window, cx);
                })
                .open_tab_with("Open as tab", |_, row, window, cx| {
                    ui::overlay::close(window, cx);
                    if let Some((repo, _)) = row.and_then(|r| parse_proc_id(&r.id)) {
                        dock::open_doc(
                            Doc::Process {
                                repo: repo.to_owned(),
                            },
                            true,
                            window,
                            cx,
                        );
                    } else {
                        dock::open("processes", window, cx);
                    }
                })
                .watch(&state)
        },
        window,
        cx,
    );
}
