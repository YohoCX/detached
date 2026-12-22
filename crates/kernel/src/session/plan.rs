//! The list that runs itself.

use detached_core::sessions::tasks::{self, Edit, Lead, List};
use gpui::{App, Entity, Task};

use super::Session;
use crate::{blocking, workset};

type Owner = (String, String);

/// The lead's `track`: changes the list, or only reads it.
pub(super) fn track(
    cx: &mut App,
    me: Entity<Session>,
    (ws, id): Owner,
    edit: Edit,
) -> Task<detached_core::error::Result<List>> {
    if edit.is_read() {
        let core = crate::core(cx).clone();
        return blocking::run(cx, move || Ok(tasks::list(&core, &ws, &id)?.for_lead()));
    }
    let lead = lead(me.read(cx));
    let done = workset::tasks::apply(cx, ws, id, move |core, ws, id| match lead {
        Some(lead) => tasks::edit_as_lead(core, ws, id, &edit, lead),
        None => tasks::edit(core, ws, id, &edit),
    });
    cx.spawn(async move |_| done.await.map(List::for_lead))
}

fn lead(s: &Session) -> Option<Lead> {
    Some(Lead {
        id: s.id.clone()?,
        provider: s.spec.provider.id.into(),
        model: s.option("model").map(Into::into),
        effort: s.option("effort").map(Into::into),
        mode: s.option("mode").unwrap_or_default().into(),
        plugins: s.plugin_filter(),
    })
}
