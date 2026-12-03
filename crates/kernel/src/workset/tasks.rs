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
    cx.spawn(async move |cx| {
        done.await?;
        if !scope.id().is_local() {
            cx.update(|cx| invalidate::publish(cx, scope.id(), [On::Tasks].into()));
        }
        Ok(())
    })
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
    cx.spawn(async move |cx| {
        let tasks = done.await?;
        cx.update(|cx| invalidate::publish(cx, &scope, [On::Tasks].into()));
        Ok(tasks)
    })
}

/// A started plan loop's steps, as tasks `by` the loop.
pub(crate) fn plan_started(cx: &mut App, owner: (String, String), plan: &str, steps: Vec<String>) {
    let by = Some(format!("loop:{plan}"));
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
    logged(cx, owner, move |core, ws, id| {
        tasks::edit(core, ws, id, &edit)
    });
}

/// Ticks the loop's first open task of the passed step.
pub(crate) fn step_passed(cx: &mut App, owner: (String, String), plan: &str, item: String) {
    let by = format!("loop:{plan}");
    logged(cx, owner, move |core, ws, id| {
        let list = tasks::list(core, ws, id)?;
        let Some(task) = list
            .iter()
            .find(|t| !t.done && t.title == item.trim() && t.by.as_deref() == Some(&by))
        else {
            return Ok(list);
        };
        let tick = Item {
            id: Some(task.id),
            done: Some(true),
            ..Item::default()
        };
        tasks::edit(
            core,
            ws,
            id,
            &Edit {
                items: vec![tick],
                remove: vec![],
            },
        )
    });
}

fn logged(
    cx: &mut App,
    (ws, session): (String, String),
    f: impl FnOnce(&AppState, &str, &str) -> Result<Vec<Entry>> + Send + 'static,
) {
    let done = apply(cx, ws, session, f);
    cx.spawn(async move |cx| {
        if let Err(e) = done.await {
            cx.update(|cx| {
                Activity::global(cx).update(cx, |a, cx| {
                    a.say(format!("Could not update the task list. {e}"), true, cx)
                })
            });
        }
    })
    .detach();
}
