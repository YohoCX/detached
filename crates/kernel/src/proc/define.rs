//! An agent's request to define a process.

use std::path::Path;

use detached_core::backend::{self, Answer, Mode, Reply, Tool};
use detached_core::error::{Error, Result};
use detached_core::host::{Act, DefineAct};
use detached_core::processes::{self, Agents, Definition, gate};
use detached_core::state::AppState;
use futures::channel::oneshot;
use gpui::{App, Entity, Task};

use super::DEFINE;
use crate::blocking;
use crate::host::Identity;
use crate::session::{Answer as Decision, Item, Session};

/// An agent's `define`. A brand-new definition without a profile goes by the chat's mode; changing
/// one, a profile or the gate wait for the owner in every mode; one out of agents' reach is refused.
pub(crate) fn define(
    cx: &mut App,
    who: &Identity,
    me: Entity<Session>,
    mut act: DefineAct,
) -> Task<std::result::Result<String, String>> {
    let (scope, defaults, at) = {
        let s = me.read(cx);
        (s.workspace().clone(), s.repos(cx), s.turn_at())
    };
    let resolved = match who.resolve_repo(&scope, Some(&defaults), act.repo.as_deref(), cx) {
        Ok(r) if r.read_only => {
            return Task::ready(Err(format!(
                "{} is a read-only knowledge base repository.",
                r.name
            )));
        }
        Ok(r) => r,
        Err(e) => return Task::ready(Err(e)),
    };
    let (repo_path, shown) = (resolved.path, resolved.name);
    act.repo = Some(repo_path.clone());
    let def = Definition {
        name: act.name.clone(),
        command: act.command.clone(),
        folder: act.folder.clone().unwrap_or_default(),
        profile: act.profile.clone(),
        ready: act.ready.clone(),
        agents: Agents::Start,
    };
    if let Err(e) = processes::check(&def) {
        return Task::ready(Err(e.to_string()));
    }
    let core = crate::core(cx).clone();
    let (repo, name) = (repo_path.clone(), act.name.clone());
    let was = blocking::run(cx, move || existing(&core, &repo, &name));
    crate::spawn_or(
        cx,
        || Err("The definition request ended.".into()),
        async move |cx| {
            let was = was.await.map_err(|e| e.to_string())?;
            let name = def.name.clone();
            if let Some(access) = was
                && access != Agents::Start
            {
                return Err(format!(
                    "{name} in {repo_path} has {access:?} access. Its owner keeps it out of agents' reach."
                ));
            }
            let free = was.is_none() && def.profile.is_none() && name != gate::NAME;
            let card = backend::random();
            let tool = Tool {
                id: card.clone(),
                kind: Some(DEFINE.into()),
                title: Some(format!("Define the process {name} in {shown}")),
                input: Some(serde_json::json!(act)),
                ..Default::default()
            };
            let (said, answer) = oneshot::channel();
            let reply = Reply::new(move |a| _ = said.send((a, detached_core::os::now())));
            let mode = cx.update(|cx| {
                me.update(cx, |s, cx| {
                    match (s.same_turn(at), free) {
                        (false, _) => {}
                        (true, true) => s.ask_action(tool, None, reply, cx),
                        (true, false) => s.ask_user(tool, None, reply, cx),
                    }
                    s.option("mode").and_then(Mode::parse).map(Mode::label)
                })
            });
            let (answer, when) = answer.await.map_err(|_| "The definition request ended.")?;
            let mut result = match answer {
                Answer::Allow if cx.update(|cx| me.read(cx).same_turn(at)) => {
                    let saved = cx.update(|cx| {
                        let (core, repo) = (crate::core(cx).clone(), repo_path.clone());
                        blocking::run(cx, move || save_definition(&core, &repo, &def, was))
                    });
                    saved
                        .await
                        .map_err(|e| format!("Could not save the definition: {e}"))
                }
                Answer::Reject => Err("Declined by the user.".into()),
                _ => Err("The turn ended before the process was defined.".into()),
            };
            cx.update(|cx| {
                if result.is_ok() {
                    crate::invalidate::process_definitions_changed(cx, &scope, &repo_path);
                }
                me.update(cx, |s, cx| {
                    let ask = s
                        .items
                        .iter_mut()
                        .rev()
                        .find(|item| matches!(item, Item::Ask { tool, .. } if tool.id == card));
                    if let Some(Item::Ask { tool, answer, .. }) = ask {
                        let message = match &mut result {
                            Ok(message) | Err(message) => message,
                        };
                        let outcome = if *answer == Decision::Rejected {
                            "No definition written."
                        } else {
                            message.as_str()
                        };
                        tool.output = Some(serde_json::json!({
                            "at": when, "mode": mode, "result": outcome,
                        }));
                        let source = match answer {
                            Decision::Auto => mode,
                            Decision::Once | Decision::Always | Decision::Rejected => Some("owner"),
                            _ => None,
                        };
                        if let Some(source) = source {
                            message.push_str(&format!(
                                " Decision recorded at {when} (Unix seconds, {source})."
                            ));
                        }
                    }
                    if result.is_ok() {
                        s.acted(Act::Define(act), cx);
                    } else {
                        cx.notify();
                    }
                });
            });
            result
        },
    )
}

fn save_definition(
    core: &AppState,
    repo: &str,
    def: &Definition,
    was: Option<Agents>,
) -> Result<String> {
    if existing(core, repo, &def.name)? != was {
        return Err(Error::Other(format!("{} changed meanwhile.", def.name)));
    }
    if was.is_none() {
        processes::create(core, Path::new(repo), def)?;
    } else {
        processes::save(core, Path::new(repo), def)?;
    }
    let status = match processes::entry(core, Path::new(repo), &def.name) {
        Ok(Some(e)) if !e.item.trusted => "Awaiting acceptance in Sharing.".into(),
        Ok(Some(e)) => match e.def {
            Ok(read) if read != *def => {
                "The definition changed before its saved contents could be verified.".into()
            }
            Ok(_) if e.item.scope == detached_core::store::Scope::Local => {
                "Local definition accepted automatically.".into()
            }
            Ok(_) => "Shared definition accepted in Sharing.".into(),
            Err(why) => format!("Accepted in Sharing. Could not load the definition: {why}"),
        },
        Ok(None) => "Could not verify the saved definition in Sharing.".into(),
        Err(why) => format!("Could not verify Sharing status: {why}"),
    };
    Ok(format!(
        "Saved the process {} in {repo}. {status}",
        def.name
    ))
}

/// What agents may do with `name`'s definition, `None` when there is none.
fn existing(core: &AppState, repo: &str, name: &str) -> Result<Option<Agents>> {
    processes::entry(core, Path::new(repo), name)?
        .map(|e| {
            e.def
                .map(|d| d.agents)
                .map_err(|e| Error::Other(format!("{name}: {e}")))
        })
        .transpose()
}
