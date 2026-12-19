//! Saving unsaved tab drafts before a finish operation archives or closes tabs.

use detached_core::error::{Error, Result};
use detached_core::sessions::finish::{Outcome, Record};
use gpui_kit::AsyncWindowContext;
use kernel::calls::Scope;

use crate::dock::{self, DocTab};

pub(super) fn tab_id(tab: &DocTab) -> String {
    serde_json::to_string(&tab.doc).unwrap_or_default()
}

pub(super) async fn ensure_current_drafts(
    scope: &Scope,
    session: &str,
    record: &Record,
    cx: &mut AsyncWindowContext,
) -> Result<()> {
    // Save drafts again if they were edited since the earlier step. Unlisted files need an explicit save.
    let saves = cx
        .update(|_, cx| {
            let tabs = dock::tabs_in(scope.id(), cx);
            let mut saves = Vec::new();
            for tab in tabs {
                let tab = tab.read(cx);
                if tab.session.as_deref() != Some(session) || !tab.unsaved(cx) {
                    continue;
                }
                let key = format!("draft:{session}:{}", tab_id(tab));
                if !matches!(record.results.get(&key), Some(Outcome::Confirmed(_))) {
                    return Err(Error::Other(format!(
                        "{} has new unsaved changes. Save it before resuming.",
                        tab.title(cx)
                    )));
                }
                let Some(draft) = tab.draft(cx) else {
                    return Err(Error::Other(format!(
                        "Save {} before closing it.",
                        tab.title(cx)
                    )));
                };
                saves.push(draft);
            }
            Ok(saves)
        })
        .map_err(|_| Error::Cancelled)??;
    if !saves.is_empty() {
        cx.update(|_, cx| {
            let data = kernel::core(cx).data_dir.clone();
            kernel::blocking::run(cx, move || {
                for (key, draft) in saves {
                    key.save(&data, &draft)?;
                }
                Ok::<_, Error>(())
            })
        })
        .map_err(|_| Error::Cancelled)?
        .await?;
    }
    Ok(())
}
