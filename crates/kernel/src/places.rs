//! Places: sessions of any local or remote workspace, loaded lazily through `Call::Sessions`.

use std::collections::HashMap;
use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::sessions::{self, MAIN, Workset};
use detached_core::state::AppState;
use gpui::{App, Entity, Task};
use serde::{Deserialize, Serialize};

use crate::calls::{Machine, Scope, ScopeId};
use crate::chat::{self, State as ChatState};
use crate::remote::{LinkState, Remote};
use crate::resource::{self, Policy, Resource};
use crate::waiting;
use crate::workspace::Workspace;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionPlace {
    pub id: String,
    pub name: String,
    pub mission: bool,
    pub asks: usize,
    pub working: usize,
}

pub(crate) struct Counts {
    asks: HashMap<String, usize>,
    working: HashMap<String, usize>,
}

impl Counts {
    pub(crate) fn capture(scope: &ScopeId, cx: &App) -> Self {
        let asks = waiting::session_ask_counts(scope, cx);
        let mut working = HashMap::new();
        for c in chat::all(scope, cx) {
            let chat = c.read(cx);
            if chat.state(cx) == ChatState::Working {
                let id = chat.owner().map_or(MAIN, |(_, id)| id);
                *working.entry(id.to_owned()).or_default() += 1;
            }
        }
        Self { asks, working }
    }

    fn build(mut self, sets: impl IntoIterator<Item = Workset>) -> Vec<SessionPlace> {
        let mut out: Vec<SessionPlace> = sets
            .into_iter()
            .filter(Workset::visible)
            .map(|set| SessionPlace {
                asks: self.asks.remove(&set.id).unwrap_or(0),
                working: self.working.remove(&set.id).unwrap_or(0),
                id: set.id,
                name: set.name,
                mission: true,
            })
            .collect();
        out.push(SessionPlace {
            id: MAIN.into(),
            name: "Main checkouts".into(),
            mission: false,
            asks: self.asks.remove(MAIN).unwrap_or(0),
            working: self.working.remove(MAIN).unwrap_or(0),
        });
        out
    }
}

pub(crate) fn list(core: &AppState, workspace: &str, counts: Counts) -> Result<Vec<SessionPlace>> {
    if workspace.is_empty() {
        return Ok(vec![]);
    }
    let listing = sessions::list(core, workspace)?;
    Ok(counts.build(listing.sets))
}

fn sessions_key(machine: &Machine, workspace: &str) -> String {
    match machine {
        Machine::Local => format!("places.sessions:local:{workspace}"),
        Machine::Host(host) => format!("places.sessions:host:{host}:{workspace}"),
    }
}

fn load_sessions(
    machine: &Machine,
    workspace: String,
    cx: &App,
) -> Task<Result<Vec<SessionPlace>>> {
    if matches!(machine, Machine::Local) {
        return Scope::local(workspace.clone()).sessions(cx, workspace);
    }
    let route = Remote::all(cx)
        .into_iter()
        .filter(|r| &r.read(cx).scope().id().machine == machine)
        .max_by_key(|r| {
            let r = r.read(cx);
            (
                r.state() == &LinkState::Online,
                r.scope().id().workspace == workspace,
            )
        });
    match route {
        Some(remote) => remote.read(cx).scope().sessions(cx, workspace),
        None => Task::ready(Err(Error::Other("Host is offline".into()))),
    }
}

/// Sessions in `(machine, workspace)`, loaded via `Call::Sessions` through the host's existing link.
pub fn sessions(
    cx: &mut App,
    machine: Machine,
    workspace: String,
) -> Entity<Resource<Vec<SessionPlace>>> {
    let key = sessions_key(&machine, &workspace);
    resource::get(cx, key, move || {
        Resource::from_task(
            Policy {
                fresh_for: Some(Duration::ZERO),
                poll: None,
            },
            move |cx| load_sessions(&machine, workspace.clone(), cx),
        )
    })
}

/// Already-loaded sessions for `scope` (live from `Workspace` if projected, else cached resource).
pub fn loaded_sessions(cx: &App, scope: &ScopeId) -> Option<Vec<SessionPlace>> {
    let ws = Workspace::get(cx);
    if ws.loaded_in(scope) {
        let counts = Counts::capture(scope, cx);
        return Some(counts.build(ws.sessions_in(scope).iter().cloned()));
    }
    let key = sessions_key(&scope.machine, &scope.workspace);
    resource::find::<Vec<SessionPlace>>(cx, &key)?
        .read(cx)
        .value
        .clone()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use detached_core::api;
    use detached_core::git::testutil::Sandbox;
    use detached_core::sessions;

    use super::*;
    use crate::resource::Interest;

    #[gpui::test]
    fn call_sessions_lists_local_and_unsubscribed_host_workspace_over_loopback(
        cx: &mut gpui::TestAppContext,
    ) {
        let _client = crate::boot(cx);
        let mut host = cx.new_app();
        let sb = Sandbox::new();
        let repo_a = sb.clone_pair("api");
        let (ws1, _) = api::add_folder_in(&sb.state, None, repo_a.display().to_string()).unwrap();
        let ws2 = api::save_workspace(&sb.state, "Second".into(), None).unwrap();
        let repo_b = sb.clone_pair("web");
        api::add_folder_in(&sb.state, Some(ws2.clone()), repo_b.display().to_string()).unwrap();
        let tree = sb.path("topic");
        sb.git(
            &repo_b,
            &["worktree", "add", "-b", "topic", tree.to_str().unwrap()],
        );
        let saved =
            sessions::adopt(&sb.state, &ws2, "Payments", &[tree.display().to_string()]).unwrap();

        host.update(|cx| crate::init(Arc::new(sb.state), cx));
        crate::wait_until(&mut host, |cx| {
            crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
        });

        // Subscribe only to ws1, then query sessions of ws2 through ws1's Remote.
        let remote = host.read(|server| {
            cx.update(|cx| Remote::loopback("studio".into(), ws1.clone(), server, cx))
        });
        crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);

        let res = cx.update(|cx| sessions(cx, Machine::Host("studio".into()), ws2.clone()));
        let held = cx.update(|cx| Interest::new(res.clone(), cx));
        crate::wait_until(cx, |cx| {
            held.loaded(cx).and_then(|r| r.value.as_ref()).is_some()
        });
        let list = cx.read(|cx| res.read(cx).value.clone().unwrap());
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, saved.id);
        assert_eq!(list[0].name, "Payments");
        assert!(list[0].mission);
        assert_eq!(list[1].id, MAIN);
        assert!(!list[1].mission);

        // Local path uses blocking::run and also returns Main checkouts.
        let local_ws = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
        let local_res = host.update(|cx| sessions(cx, Machine::Local, local_ws));
        let local_held = host.update(|cx| Interest::new(local_res.clone(), cx));
        crate::wait_until(&mut host, |cx| {
            local_held
                .loaded(cx)
                .and_then(|r| r.value.as_ref())
                .is_some()
        });
        let local_list = host.read(|cx| local_res.read(cx).value.clone().unwrap());
        assert!(local_list.iter().any(|s| s.id == MAIN));
    }
}
