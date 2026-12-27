use std::collections::BTreeMap;
use std::time::Duration;

use detached_core::error::Result;
use detached_core::sessions::tasks::{Edit, List, Task as Entry};
use detached_core::state::AppState;
use gpui::{App, Entity, Task};

use crate::calls::{Scope, ScopeId};
use crate::resource::{self, On, Policy, Resource};
use crate::workspace::Workspace;
use crate::{blocking, invalidate};

const KEY: &str = "session-tasks";

/// Each mission's list in the scope's workspace, by session id. A screen holds `get`'s entity and
/// changes a list with `edit` and `Edit`'s constructors: `add`, `start_now`, `place`, `tell`,
/// `set_state`, `drop_task`, `pause`.
pub type Tasks = BTreeMap<String, List>;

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

/// The list of `session` in `scope`, once loaded.
pub fn loaded<'a>(cx: &'a App, scope: &ScopeId, session: &str) -> Option<&'a List> {
    loaded_all(cx, scope)?.get(session)
}

pub(crate) fn loaded_all<'a>(cx: &'a App, scope: &ScopeId) -> Option<&'a Tasks> {
    resource::find_named::<Tasks>(cx, scope, KEY)?
        .read(cx)
        .value
        .as_ref()
}

/// `done` of `total` of the current workspace's `session`, once loaded and with tasks.
pub fn progress(cx: &App, session: &str) -> Option<(usize, usize)> {
    let list = loaded(cx, Workspace::get(cx).scope().id(), session)?;
    let done = list.tasks.iter().filter(|t| t.done()).count();
    (!list.tasks.is_empty()).then_some((done, list.tasks.len()))
}

/// The title of the task `by` is working on, once the list is loaded.
pub fn title_for(cx: &App, scope: &ScopeId, session: &str, by: &str) -> Option<String> {
    Some(of(loaded(cx, scope, session)?, by)?.title.clone())
}

/// The task that conversation `by` works on or did.
pub fn of<'a>(list: &'a List, by: &str) -> Option<&'a Entry> {
    list.tasks.iter().find(|t| {
        t.by.as_deref() == Some(by) || t.run.as_ref().and_then(|r| r.worker.as_deref()) == Some(by)
    })
}

/// The owner's edit; a remote scope's list reloads once the host wrote it.
pub fn edit(cx: &mut App, scope: Scope, session: String, edit: Edit) -> Task<Result<()>> {
    let done = scope.edit_tasks(cx, session, edit);
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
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
    f: impl FnOnce(&AppState, &str, &str) -> Result<List> + Send + 'static,
) -> Task<Result<List>> {
    let core = crate::core(cx).clone();
    let scope = ScopeId::local(ws.clone());
    let owner = (ws.clone(), session.clone());
    let done = blocking::run(cx, move || f(&core, &ws, &session));
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let list = done.await?;
            cx.update(|cx| {
                invalidate::publish(cx, &scope, [On::Tasks].into());
                crate::session::plan::look(cx, owner);
            });
            Ok(list)
        },
    )
}
