//! What runs for a mission: its processes with their ports.

use std::collections::HashMap;

use gpui_kit::{App, AppContext, Context, Entity, Subscription};
use kernel::doc::Doc;
use kernel::ports::{self, Owner, Port};
use kernel::proc::{self as procs, Proc, State};
use kernel::resource::Interest;
use kernel::workspace::Workspace;
use kit::basis::Icon;
use kit::controls::icon_button;
use kit::patterns::{ListRow, Section, list_row, section};
use kit::tokens::ICON_SMALL;

use crate::panel;

pub(super) struct Services {
    ports: Interest<Vec<Port>>,
    machine: kernel::calls::ScopeId,
    _subscriptions: [Subscription; 2],
}

fn listening(cx: &mut Context<Services>) -> Interest<Vec<Port>> {
    let scope = Workspace::get(cx).scope().clone();
    Interest::view(ports::listening(cx, scope), cx)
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

fn state(p: &Proc, port: Option<u16>) -> String {
    match (&p.state, port) {
        (State::Running, Some(port)) => format!("port {port}"),
        (State::Running, None) => "runs".into(),
        (State::Starting, _) => "starts".into(),
        (State::Failed(_), _) => "failed".into(),
        (State::Exited(Some(code)), _) if *code != 0 => format!("ended with {code}"),
        _ => "stopped".into(),
    }
}

fn broken(p: &Proc) -> bool {
    matches!(p.state, State::Failed(_)) || matches!(p.state, State::Exited(Some(c)) if c != 0)
}

impl Services {
    pub fn new(cx: &mut App) -> Entity<Self> {
        cx.new(|cx| Self {
            ports: listening(cx),
            machine: Workspace::get(cx).scope().id().clone(),
            _subscriptions: [
                procs::observe_runs(cx),
                Workspace::observe(cx, |this: &mut Self, cx| {
                    let scope = Workspace::get(cx).scope().id().clone();
                    if this.machine != scope {
                        this.machine = scope;
                        this.ports = listening(cx);
                    }
                    cx.notify();
                }),
            ],
        })
    }

    pub fn group(&self, cx: &App) -> Option<Section> {
        let w = Workspace::get(cx);
        let ports = self.ports.loaded(cx).and_then(|r| r.value.as_deref());
        let mut of: HashMap<(&str, &str), u16> = HashMap::new();
        for port in ports.unwrap_or_default() {
            if let Owner::Process { repo, name, .. } = &port.owner {
                of.entry((repo, name)).or_insert(port.port);
            }
        }
        let mut rows = Vec::new();
        for repo in w.session_repos() {
            for process in procs::runs_in(cx, w.scope().id(), &repo.path) {
                let p = process.read(cx);
                if p.running() || broken(p) {
                    let port = of.get(&(repo.path.as_str(), p.name.as_str())).copied();
                    rows.push(service(rows.len(), &repo.path, p, port));
                }
            }
        }
        (!rows.is_empty()).then(|| section("mission.services", "Services").rows(rows))
    }
}

fn service(at: usize, repo: &str, p: &Proc, port: Option<u16>) -> ListRow {
    let row = list_row(("mission.service", at), p.name.clone())
        .leading(icon(&p.name).size(ICON_SMALL))
        .aside(state(p, port));
    let doc = Doc::Process { repo: repo.into() };
    let row = row.on_click(move |_, w, cx| panel::open_doc(doc.clone(), w, cx));
    let (repo, name) = (repo.to_owned(), p.name.clone());
    let act = match p.running() {
        true => icon_button("stop", Icon::Stop, "Stop").on_click(move |_, _, cx| {
            procs::stop(cx, &repo, &name, false).detach();
        }),
        false => icon_button("again", Icon::Refresh, "Start again").on_click(move |_, _, cx| {
            procs::start(cx, &repo, &name, false).detach();
        }),
    };
    row.action(act)
}
