//! An agent's request to define a process.

use std::path::Path;

use detached_core::asks::{self, Danger, Guard, Row};
use detached_core::backend::{self, Answer, Mode, Reply, Tool};
use detached_core::error::{Error, Result};
use detached_core::git::discovery::RepoInfo;
use detached_core::host::{Act, DefineAct};
use detached_core::processes::{self, Agents, Definition};
use detached_core::secrets;
use detached_core::state::AppState;
use futures::channel::oneshot;
use gpui::{App, Entity, Task};

use super::DEFINE;
use crate::blocking;
use crate::host::Identity;
use crate::session::{Answer as Decision, Item, Session};

/// An agent's `define`: it goes by the chat's mode, a profile waits for the owner when environments
/// are closed to agents, and a definition out of agents' reach is refused.
pub(crate) fn define(
    cx: &mut App,
    who: &Identity,
    me: Entity<Session>,
    mut act: DefineAct,
) -> Task<std::result::Result<String, String>> {
    let s = me.read(cx);
    let (scope, defaults, at) = (s.workspace().clone(), s.repos(cx), s.turn_at());
    let guard = s.spec.guard.clone();
    let resolved = who.resolve_repo(&scope, Some(&defaults), act.repo.as_deref(), cx);
    let resolved = match resolved.and_then(RepoInfo::writable) {
        Ok(r) => r,
        Err(e) => return Task::ready(Err(e)),
    };
    let (repo_path, shown) = (resolved.path, resolved.name);
    act.repo = Some(repo_path.clone());
    let core = crate::core(cx).clone();
    let (repo, asked) = (repo_path.clone(), act.clone());
    let ws = scope.workspace.clone();
    let read = blocking::run(cx, move || {
        let was = existing(&core, (&ws, &repo), &asked.name)?;
        if was.as_ref().is_some_and(|was| was.agents != Agents::Start) {
            return Err(Error::Other(format!(
                "The owner closed {} in {repo} to agents, so it stays as it is.",
                asked.name
            )));
        }
        let def = merged(&asked, was.clone().unwrap_or_default());
        processes::check(&def)?;
        let danger = danger(&core, &def, Path::new(&repo), guard.as_deref());
        Ok((was, def, danger))
    });
    crate::spawn_or(
        cx,
        || Err("The definition request ended.".into()),
        async move |cx| {
            let (was, def, danger) = read.await.map_err(|e: Error| e.to_string())?;
            let tool = card(&act, &shown, was.as_ref());
            let card = tool.id.clone();
            let asked = cx.update(|cx| ask(cx, &me, at, tool, danger));
            let (answer, decided) = asked.await.map_err(|_| "The definition request ended.")?;
            let result = match answer {
                Answer::Allow if cx.update(|cx| me.read(cx).same_turn(at)) => {
                    let saved = cx.update(|cx| {
                        let (core, repo) = (crate::core(cx).clone(), repo_path.clone());
                        let ws = scope.workspace.clone();
                        blocking::run(cx, move || {
                            save_definition(&core, (&ws, &repo), &def, was.as_ref())
                        })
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
                settle(cx, &me, &card, decided, Act::Define(act), result)
            })
        },
    )
}

/// When an ask was answered, and the mode the chat was in as it was asked.
type Decided = (i64, Option<&'static str>);

/// Asks for `tool` as the chat's mode says, or its owner for a `danger`: the answer comes later.
fn ask(
    cx: &mut App,
    me: &Entity<Session>,
    at: Option<std::time::Instant>,
    tool: Tool,
    danger: Option<Danger>,
) -> oneshot::Receiver<(Answer, Decided)> {
    let (said, answer) = oneshot::channel();
    let mode = (me.read(cx).option("mode"))
        .and_then(Mode::parse)
        .map(Mode::label);
    let reply = Reply::new(move |a| _ = said.send((a, (detached_core::os::now(), mode))));
    me.update(cx, |s, cx| match danger {
        _ if !s.same_turn(at) => {}
        Some(danger) => s.ask_owner(tool, danger, reply, cx),
        None => s.ask_action(tool, None, reply, cx),
    });
    answer
}

/// Writes what came of the asked `act` on its `card`, and says it to the agent.
fn settle(
    cx: &mut App,
    me: &Entity<Session>,
    card: &str,
    (when, mode): Decided,
    act: Act,
    mut result: std::result::Result<String, String>,
) -> std::result::Result<String, String> {
    me.update(cx, |s, cx| {
        let ask = (s.items.iter_mut().rev())
            .find(|item| matches!(item, Item::Ask { tool, .. } if tool.id == card));
        if let Some(Item::Ask { tool, answer, .. }) = ask {
            let (Ok(message) | Err(message)) = &mut result;
            let outcome = match answer {
                Decision::Rejected => "Nothing was written.",
                _ => message.as_str(),
            };
            tool.output = Some(serde_json::json!({"at": when, "mode": mode, "result": outcome}));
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
        match result.is_ok() {
            true => s.acted(act, cx),
            false => cx.notify(),
        }
    });
    result
}

/// What the act leaves out stays as it `was`; an empty text clears it.
fn merged(act: &DefineAct, was: Definition) -> Definition {
    let new = |given: &Option<String>, was: Option<String>| {
        given.clone().or(was).filter(|text| !text.is_empty())
    };
    Definition {
        name: act.name.clone(),
        command: act.command.clone(),
        folder: act.folder.clone().unwrap_or(was.folder),
        profile: new(&act.profile, was.profile),
        ready: new(&act.ready, was.ready),
        agents: Agents::Start,
    }
}

/// Of a process that is there it shows the command and what else changes.
fn card(act: &DefineAct, repo: &str, was: Option<&Definition>) -> Tool {
    let mut act = act.clone();
    if let Some(was) = was {
        act.folder.take_if(|folder| *folder == was.folder);
        act.profile
            .take_if(|profile| Some(&*profile) == was.profile.as_ref());
        act.ready
            .take_if(|ready| Some(&*ready) == was.ready.as_ref());
    }
    let does = was.map_or("Define", |_| "Change");
    Tool {
        id: backend::random(),
        kind: Some(DEFINE.into()),
        title: Some(format!("{does} the process {} in {repo}", act.name)),
        input: Some(serde_json::json!(act)),
        ..Default::default()
    }
}

/// Why the owner has to allow `def`: closed secrets it would get, or what it would run.
fn danger(core: &AppState, def: &Definition, repo: &Path, guard: Option<&Guard>) -> Option<Danger> {
    if let Some(profile) = &def.profile
        && !secrets::open_to_agents(&core.get_settings())
    {
        let why = format!("The process would get the secrets of {profile}");
        return Some(Danger::new(Row::Access, "", why));
    }
    let run = serde_json::json!({"command": def.command});
    guard?.check(DEFINE, &asks::Act::read(&run, &repo.join(&def.folder)))
}

fn save_definition(
    core: &AppState,
    at: (&str, &str),
    def: &Definition,
    was: Option<&Definition>,
) -> Result<String> {
    match was {
        None => processes::create(core, at, def)?,
        Some(was) => processes::change(core, at, was, def)?,
    }
    let status = match processes::entry(core, at, &def.name) {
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
        "Saved the process {} in {}. {status}",
        def.name, at.1
    ))
}

fn existing(core: &AppState, at: (&str, &str), name: &str) -> Result<Option<Definition>> {
    processes::entry(core, at, name)?
        .map(|e| e.def.map_err(|e| Error::Other(format!("{name}: {e}"))))
        .transpose()
}
