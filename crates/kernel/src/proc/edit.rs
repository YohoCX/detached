//! Changes a person makes to a repository's processes.

use detached_core::error::{Error, Result};
use detached_core::host::Op;
use detached_core::processes::scripts::{self, Candidate};
use detached_core::processes::{self, Agents, Definition};
use gpui::{App, Task};
use serde::{Deserialize, Serialize};

use super::{Procs, detached, get, halt, notify_host, restart_with, start_with, stop};
use crate::blocking;
use crate::calls::ScopeId;

#[derive(Serialize, Deserialize)]
pub enum Edit {
    Create {
        name: String,
        def: Definition,
    },
    Save {
        name: String,
        def: Definition,
        /// The definition `def` was made from; a computer on 0.11.3 sends none.
        #[serde(default)]
        was: Option<Definition>,
    },
    CreateCheck(Candidate),
    Delete(String),
    Control {
        name: String,
        op: Op,
    },
}

pub(crate) fn edit(cx: &mut App, scope: &ScopeId, repo: String, edit: Edit) -> Task<Result<()>> {
    let core = crate::core(cx).clone();
    let ws = scope.workspace.clone();
    let work = match edit {
        Edit::Control { name, op } => {
            return match op {
                Op::Start => start_with(cx, Some(&scope.workspace), &repo, &name, false, false),
                Op::Stop => stop(cx, &repo, &name, false),
                Op::Restart => restart_with(cx, Some(&scope.workspace), &repo, &name, false, false),
            };
        }
        Edit::Create { name, mut def } => {
            // A form of 0.11.3 sends "off" for a new one, which nobody chose.
            (def.name, def.agents) = (name, Agents::default());
            let repo = repo.clone();
            blocking::run(cx, move || processes::create(&core, (&*ws, &repo), &def))
        }
        Edit::Save {
            name,
            mut def,
            mut was,
        } => {
            // Names do not travel in a definition.
            was.iter_mut().for_each(|was| was.name = name.clone());
            def.name = name;
            let repo = repo.clone();
            blocking::run(cx, move || match was {
                Some(was) => processes::change(&core, (&*ws, &repo), &was, &def),
                None => processes::save(&core, (&*ws, &repo), &def),
            })
        }
        Edit::CreateCheck(candidate) => {
            let repo = repo.clone();
            blocking::run(cx, move || {
                scripts::create_check(&core, (&*ws, &repo), candidate)
            })
        }
        Edit::Delete(name) => {
            let key = (repo.clone(), name.clone());
            if !cx.default_global::<Procs>().deleting.insert(key.clone()) {
                return Task::ready(Err(Error::Other(format!("{name} is being deleted."))));
            }
            let stopped = get(cx, &repo, &name).map(|p| halt(cx, p));
            let scope = scope.clone();
            return detached(
                cx,
                || Err(crate::app_closed()),
                async move |cx| {
                    if let Some(stopped) = stopped {
                        stopped.await;
                    }
                    let done = cx.update(|cx| {
                        blocking::run(cx, move || processes::remove(&core, (&*ws, &repo), &name))
                    });
                    let result = done.await;
                    cx.update(|cx| {
                        let gone = result.is_ok().then(|| get(cx, &key.0, &key.1)).flatten();
                        let procs = cx.global_mut::<Procs>();
                        procs.deleting.remove(&key);
                        if let Some(p) = gone {
                            procs.local.retain(|e| e != &p);
                        }
                        notify_host(cx);
                        crate::invalidate::process_definitions_changed(cx, &scope, &key.0);
                    });
                    result
                },
            );
        }
    };
    let scope = scope.clone();
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let result = work.await;
            cx.update(|cx| crate::invalidate::process_definitions_changed(cx, &scope, &repo));
            result
        },
    )
}
