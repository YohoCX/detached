//! A conversation that goes on under another id.

use detached_core::error::Result;
use gpui::{App, Task};

use super::{Messages, leave, write};
use crate::session::plan_loop;

/// Whether a worker, a Council, a plan or a watch still reports to `id`.
pub(crate) fn awaited(cx: &App, id: &str) -> bool {
    let view = Messages::get(cx);
    let saved = &view.saved;
    saved.dispatches.values().any(|d| d.conductor == id)
        || (saved.councils.values()).any(|c| c.askers.iter().any(|a| a == id))
        || plan_loop::local_plans(cx).any(|p| p.conductor == id)
        || view.watches().any(|w| w.watcher == id)
}

/// Gives `new` the messages, the group and the wakes of `old`.
pub(crate) fn rename(cx: &mut App, old: String, new: String) -> Task<Result<()>> {
    Messages::global(cx).update(cx, |m, _| {
        if let Some(budget) = m.woken.remove(&old) {
            m.woken.insert(new.clone(), budget);
        }
    });
    let edit = move |saved: &mut super::Saved| {
        leave(saved, &new);
        for id in saved.groups.iter_mut().flat_map(|g| &mut g.members) {
            if *id == old {
                id.clone_from(&new);
            }
        }
        if saved.wake.remove(&old) {
            saved.wake.insert(new.clone());
        }
        if let Some(inbox) = saved.inboxes.remove(&old) {
            saved.inboxes.insert(new, inbox);
        }
        Ok(true)
    };
    write(cx, edit, None)
}
