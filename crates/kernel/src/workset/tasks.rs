use std::collections::BTreeMap;
use std::time::Duration;

use detached_core::error::Result;
use detached_core::sessions::tasks::{self, Edit, Item, Task as Entry};
use detached_core::state::AppState;
use gpui::{App, Entity, Task};

use crate::activity::Activity;
use crate::calls::{Scope, ScopeId};
use crate::resource::{self, On, Policy, Resource};
use crate::workspace::Workspace;
use crate::{blocking, invalidate};

const KEY: &str = "session-tasks";

/// Each session's tasks in the scope's workspace, by session id.
pub type Tasks = BTreeMap<String, Vec<Entry>>;

pub fn get(cx: &mut App, scope: Scope) -> Entity<Resource<Tasks>> {
    resource::named(
        cx,
        scope,
        KEY.into(),
        Policy {
            fresh_for: Some(Duration::ZERO),
            poll: None,
        },
        vec![On::Tasks],
        |scope, cx| scope.session_tasks(cx),
    )
}

/// `done` of `total` of the current workspace's `session`, once loaded and with tasks.
pub fn progress(cx: &App, session: &str) -> Option<(usize, usize)> {
    let scope = Workspace::get(cx).scope().id();
    let list = resource::find_named::<Tasks>(cx, scope, KEY)?
        .read(cx)
        .value
        .as_ref()?
        .get(session)?;
    Some((list.iter().filter(|t| t.done).count(), list.len()))
}

/// The owner's edit; a remote scope's list reloads once the host wrote it.
pub fn edit(cx: &mut App, scope: Scope, session: String, edit: Edit) -> Task<Result<()>> {
    let done = scope.edit_tasks(cx, session, edit);
    crate::spawn_or(
        cx,
        || Err(crate::calls::closed()),
        async move |cx| {
            done.await?;
            if !scope.id().is_local() {
                cx.update(|cx| invalidate::publish(cx, scope.id(), [On::Tasks].into()));
            }
            Ok(())
        },
    )
}

/// Writes this machine's list of `session` and reloads who shows it.
pub(crate) fn apply(
    cx: &mut App,
    ws: String,
    session: String,
    f: impl FnOnce(&AppState, &str, &str) -> Result<Vec<Entry>> + Send + 'static,
) -> Task<Result<Vec<Entry>>> {
    let core = crate::core(cx).clone();
    let scope = ScopeId::local(ws.clone());
    let done = blocking::run(cx, move || f(&core, &ws, &session));
    crate::spawn_or(
        cx,
        || Err(crate::calls::closed()),
        async move |cx| {
            let tasks = done.await?;
            cx.update(|cx| invalidate::publish(cx, &scope, [On::Tasks].into()));
            Ok(tasks)
        },
    )
}

/// A started plan loop's steps, as tasks `by` the loop; their ids in step order, none when the
/// write failed.
pub(crate) fn plan_started(
    cx: &mut App,
    owner: (String, String),
    plan: &str,
    steps: Vec<String>,
) -> Task<Vec<u32>> {
    let (n, by) = (steps.len(), Some(format!("loop:{plan}")));
    let items = steps
        .into_iter()
        .map(|title| Item {
            title: Some(title),
            by: by.clone(),
            ..Item::default()
        })
        .collect();
    let edit = Edit {
        items,
        remove: vec![],
    };
    let done = logged(cx, owner, move |core, ws, id| {
        let kept: Vec<_> = tasks::list(core, ws, id)?
            .into_iter()
            .filter(|t| t.by == by)
            .collect();
        if kept.is_empty() {
            let mut all = tasks::edit(core, ws, id, &edit)?;
            Ok(all.split_off(all.len() - n))
        } else {
            Ok(kept)
        }
    });
    cx.spawn(async move |_| {
        done.await
            .filter(|tasks| tasks.len() == n)
            .unwrap_or_default()
            .into_iter()
            .map(|t| t.id)
            .collect()
    })
}

/// Ticks the task of a passed step, unless it is done or gone.
pub(crate) fn step_passed(cx: &mut App, owner: (String, String), task: u32) {
    logged(cx, owner, move |core, ws, id| {
        let list = tasks::list(core, ws, id)?;
        if !list.iter().any(|t| t.id == task && !t.done) {
            return Ok(list);
        }
        let tick = Item {
            id: Some(task),
            done: Some(true),
            ..Item::default()
        };
        let edit = Edit {
            items: vec![tick],
            remove: vec![],
        };
        tasks::edit(core, ws, id, &edit)
    })
    .detach();
}

fn logged(
    cx: &mut App,
    (ws, session): (String, String),
    f: impl FnOnce(&AppState, &str, &str) -> Result<Vec<Entry>> + Send + 'static,
) -> Task<Option<Vec<Entry>>> {
    let done = apply(cx, ws, session, f);
    crate::spawn_or(
        cx,
        || None,
        async move |cx| match done.await {
            Ok(tasks) => Some(tasks),
            Err(e) => {
                cx.update(|cx| {
                    Activity::global(cx).update(cx, |a, cx| {
                        a.say(format!("Could not update the task list. {e}"), true, cx)
                    })
                });
                None
            }
        },
    )
}
