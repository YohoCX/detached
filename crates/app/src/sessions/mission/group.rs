//! What runs for a mission: its processes with their ports.

use std::collections::HashMap;

use detached_core::host::Op;
use gpui_kit::{App, AppContext, Context, Entity, Subscription, prelude::FluentBuilder};
use kernel::calls::Scope;
use kernel::doc::Doc;
use kernel::ports::{self, Owner, Port};
use kernel::proc::{self as procs, Proc};
use kernel::resource::Interest;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, tiny};
use kit::controls::icon_button;
use kit::patterns::{ListRow, Section, list_row, section};
use kit::tokens::ICON_SMALL;

use crate::panel;
use crate::processes::stands;

pub(super) struct Services {
    ports: Option<Interest<Vec<Port>>>,
    machine: kernel::calls::ScopeId,
    seen: bool,
    _subscriptions: [Subscription; 2],
}

/// What keeps data shows as it.
fn icon(name: &str) -> Icon {
    let name = name.to_lowercase();
    let data = [
        "postgres", "mysql", "maria", "redis", "mongo", "sqlite", "database",
    ];
    match data.iter().any(|word| name.contains(word)) || name == "db" {
        true => Icon::Database,
        false => Icon::Server,
    }
}

impl Services {
    pub fn new(cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            let mut this = Self {
                ports: None,
                machine: Workspace::get(cx).scope().id().clone(),
                seen: true,
                _subscriptions: [
                    procs::observe_all(cx, |this: &mut Self, cx| {
                        this.sync_ports(cx);
                        cx.notify();
                    }),
                    Workspace::observe(cx, |this: &mut Self, cx| {
                        this.sync_ports(cx);
                        cx.notify();
                    }),
                ],
            };
            this.sync_ports(cx);
            this
        })
    }

    pub(super) fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        if self.seen == seen {
            return;
        }
        self.seen = seen;
        self.sync_ports(cx);
    }

    fn any_running(&self, cx: &App) -> bool {
        let w = Workspace::get(cx);
        w.session_repos().iter().any(|repo| {
            procs::runs_in(cx, w.scope().id(), &repo.path).any(|p| p.read(cx).running())
        })
    }

    fn sync_ports(&mut self, cx: &mut Context<Self>) {
        let scope = Workspace::get(cx).scope().clone();
        if self.machine != *scope.id() {
            self.machine = scope.id().clone();
            self.ports = None;
        }
        let running = self.any_running(cx);
        if self.seen && running {
            if let Some(ports) = &mut self.ports {
                ports.hold(true, cx);
            } else {
                self.ports = Some(Interest::view(ports::listening(cx, scope), cx));
            }
        } else if !running {
            self.ports = None;
        } else if let Some(ports) = &mut self.ports {
            ports.hold(false, cx);
        }
    }

    pub fn group(&self, cx: &App) -> Option<Section> {
        let w = Workspace::get(cx);
        let ports = self
            .ports
            .as_ref()
            .and_then(|p| p.loaded(cx))
            .and_then(|r| r.value.as_deref());
        let mut of: HashMap<(&str, &str), u16> = HashMap::new();
        for port in ports.unwrap_or_default() {
            if let Owner::Process { repo, name, .. } = &port.owner {
                of.entry((repo, name)).or_insert(port.port);
            }
        }
        let mut entries = Vec::new();
        for repo in w.session_repos() {
            for process in procs::runs_in(cx, w.scope().id(), &repo.path) {
                let p = process.read(cx);
                let failed = stands(&p.state, p.ready).0 == Tone::Bad;
                if p.running() || failed {
                    let port = of.get(&(repo.path.as_str(), p.name.as_str())).copied();
                    entries.push((failed, repo.path.as_str(), p, port));
                }
            }
        }
        if entries.is_empty() {
            return None;
        }
        entries.sort_by_key(|(bad, ..)| !bad);
        let failed = entries.iter().filter(|(bad, ..)| *bad).count();
        let running = entries.len() - failed;
        let mut parts = Vec::new();
        if failed > 0 {
            parts.push(format!("{failed} failed"));
        }
        if running > 0 {
            parts.push(format!("{running} running"));
        }
        let scope = w.scope();
        let mut rows: Vec<_> = entries
            .iter()
            .take(super::LIMIT)
            .enumerate()
            .map(|(at, (_, repo, p, port))| service(at, scope, repo, p, *port))
            .collect();
        if entries.len() > super::LIMIT {
            rows.push(
                list_row("mission.services.all", "All services")
                    .on_click(|_, w, cx| panel::open_tool("processes", w, cx)),
            );
        }
        Some(
            section("mission.services", "Services")
                .summary(parts.join(", "))
                .folded(super::folded("services", false, cx))
                .on_fold(|to, _, cx| super::set_folded("services", to, cx))
                .rows(rows),
        )
    }
}

fn service(at: usize, scope: &Scope, repo: &str, p: &Proc, port: Option<u16>) -> ListRow {
    let (_, state) = stands(&p.state, p.ready);
    let port = port.map(|port| format!("port {port}"));
    let tip = [Some(&p.name), port.as_ref(), Some(&state)];
    let tip: Vec<_> = tip.into_iter().flatten().map(String::as_str).collect();
    let row = list_row(("mission.service", at), p.name.clone())
        .tip(tip.join(" · "))
        .leading(icon(&p.name).size(ICON_SMALL))
        .when_some(port, |row, port| row.facts(tiny(port).faint()))
        .aside(state);
    let doc = Doc::Process { repo: repo.into() };
    let row = row.on_click(move |_, w, cx| panel::open_doc(doc.clone(), w, cx));
    let (scope, repo, name) = (scope.clone(), repo.to_owned(), p.name.clone());
    let act = match p.running() {
        true => icon_button("stop", Icon::Stop, "Stop").on_click(move |_, _, cx| {
            crate::processes::control(&scope, repo.clone(), name.clone(), Op::Stop, cx);
        }),
        false => icon_button("again", Icon::Refresh, "Start again").on_click(move |_, _, cx| {
            crate::processes::control(&scope, repo.clone(), name.clone(), Op::Start, cx);
        }),
    };
    row.action(act)
}
