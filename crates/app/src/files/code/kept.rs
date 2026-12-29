//! What is not saved yet, kept on disk while it is written.

use std::time::Duration;

use detached_core::drafts::{Draft, Key};
use gpui_kit::{App, Context, Task};
use kernel::{activity, blocking};

use super::Code;

/// How long the typing rests before it is written.
const REST: Duration = Duration::from_secs(1);

impl Code {
    pub(in crate::files) fn draft(&self, cx: &App) -> Option<Draft> {
        self.dirty.then(|| Draft {
            text: self.text(cx),
            base: self.disk.clone(),
        })
    }

    fn draft_key(&self) -> Option<Key> {
        let (scope, source) = self.file.as_ref()?;
        Some(scope.id().draft_key(source.draft_path()?))
    }

    pub(super) fn keep_draft(&mut self, cx: &mut Context<Self>) {
        let rest = blocking::until_rest(&mut self.first, REST, cx);
        self._keep = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(rest).await;
            let written = this.update(cx, |c, cx| {
                c.first = None;
                let (key, draft) = (c.draft_key()?, c.draft(cx)?);
                let data = kernel::core(cx).data_dir.clone();
                Some(blocking::save(cx, move || key.save(&data, &draft)))
            });
            let Ok(Some(written)) = written else { return };
            let written = written.await;
            _ = this.update(cx, |c, cx| {
                let told = std::mem::replace(&mut c.not_kept, written.is_err());
                if let Err(e) = written
                    && !told
                {
                    let e = format!("Could not keep what is not saved yet: {e}");
                    activity::say(e, true, cx);
                }
            });
        });
    }

    pub(super) fn remove_draft(&mut self, cx: &App) -> Task<()> {
        (self._keep, self.first) = (Task::ready(()), None);
        let Some(key) = self.draft_key() else {
            return Task::ready(());
        };
        let data = kernel::core(cx).data_dir.clone();
        blocking::save(cx, move || key.remove(&data))
    }
}
