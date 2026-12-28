//! An agent's `env`: an environment for the processes it runs.

use detached_core::backend::{self, Tool};
use detached_core::error::{Error, Result};
use detached_core::git::discovery::RepoInfo;
use detached_core::host::{EnvAct, EnvLevel};
use detached_core::secrets::{self, Place};
use detached_core::state::AppState;
use gpui::{App, Entity, Task};

use super::Procs;
use crate::blocking;
use crate::host::Identity;
use crate::session::Session;

const KIND: &str = "env";

/// Does `act` and names the processes that still run with the values from before it.
pub(crate) fn set(
    cx: &mut App,
    who: &Identity,
    me: Entity<Session>,
    act: EnvAct,
) -> Task<std::result::Result<String, String>> {
    let s = me.read(cx);
    let (ws, repos) = (s.workspace().clone(), s.repos(cx));
    let repo = match act.level {
        EnvLevel::Workspace => None,
        EnvLevel::Repository => {
            let repo = who.resolve_repo(&ws, Some(&repos), act.repo.as_deref(), cx);
            match repo.and_then(RepoInfo::writable) {
                Ok(repo) => Some(repo),
                Err(e) => return Task::ready(Err(e)),
            }
        }
    };
    let (of, path) = match repo {
        Some(repo) => (repo.name, Some(repo.path)),
        None => ("this workspace".into(), None),
    };
    let says = act.says(&of);
    let tool = Tool {
        id: backend::random(),
        kind: Some(KIND.into()),
        title: Some(says.clone()),
        input: Some(serde_json::json!(act)),
        ..Default::default()
    };
    let (core, ws) = (crate::core(cx).clone(), ws.workspace);
    let runs: Vec<_> = (cx.global::<Procs>().local.iter())
        .map(|p| p.read(cx))
        .filter(|p| p.workspace == ws)
        .filter_map(|p| {
            Some((
                format!("{} in {}", p.name, p.repo),
                p.run.as_ref()?.given()?,
            ))
        })
        .filter(|(_, given)| given.profile == act.name)
        .collect();
    let done = blocking::run(cx, move || {
        change(&core, &ws, path.as_deref(), &act)?;
        let old = runs.into_iter().filter(|(_, given)| given.is_old(&core));
        Ok(old.map(|(name, _)| name).collect::<Vec<_>>())
    });
    crate::spawn_or(
        cx,
        || Err(crate::app_closed().to_string()),
        async move |cx| {
            let old = done.await.map_err(|e: Error| e.to_string())?;
            cx.update(|cx| me.update(cx, |s, cx| s.did(tool, cx)));
            Ok(match old.is_empty() {
                true => format!("Done: {says}."),
                false => format!(
                    "Done: {says}. Still running with the old values: {}. `restart` gives them the new ones.",
                    old.join(", ")
                ),
            })
        },
    )
}

fn change(core: &AppState, ws: &str, repo: Option<&str>, act: &EnvAct) -> Result<()> {
    let settings = core.get_settings();
    if !secrets::open_to_agents(&settings) {
        return Err(Error::Other(
            "The owner closed environments to agents.".into(),
        ));
    }
    let place = match repo {
        Some(repo) => Place::repository(&settings, ws, repo.as_ref())?,
        None => Place::Workspace(ws.into()),
    };
    if act.delete {
        return secrets::remove(core, &place, &act.name);
    }
    let set: Vec<_> = (act.set.iter())
        .map(|(name, value)| (name.clone(), value.0.clone()))
        .collect();
    secrets::change(core, &place, &act.name, &set, &act.unset)
}
