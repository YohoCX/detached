//! Writes the text to its file, and drops its draft.

use kernel::calls::{TextWrite, WriteOutcome};

use super::*;

const SAVE_CONFLICT: &str =
    "The file changed on disk. Choose which version to keep in the file tab.";

impl Code {
    pub(super) fn remove_draft(&mut self, cx: &App) -> Task<()> {
        let (Some(key), Some(draft)) = (self.draft_key(), self.kept.take()) else {
            return Task::ready(());
        };
        let data_dir = kernel::core(cx).data_dir.clone();
        blocking::run(cx, move || key.remove(&data_dir, &draft))
    }

    pub(in super::super) fn discard(&mut self, cx: &mut Context<Self>) -> Task<()> {
        self.reload_requested = false;
        if !self.dirty {
            return Task::ready(());
        }
        self.dirty = false;
        self.compare = None;
        let removed = self.remove_draft(cx);
        cx.notify();
        removed
    }

    pub(in super::super) fn save(
        &mut self,
        resource: Entity<Resource<TabContent>>,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        if self.saving {
            let (tell, saved) = oneshot::channel();
            self.waiting.push(tell);
            return kernel::spawn_entity_or(
                cx,
                || false,
                async move |this, cx| {
                    if saved.await != Ok(true) {
                        return false;
                    }
                    match this.update(cx, |c, cx| c.save(resource, cx)) {
                        Ok(again) => again.await,
                        Err(_) => false,
                    }
                },
            );
        }
        if self.reload_requested {
            return Task::ready(false);
        }
        if !self.dirty {
            return Task::ready(true);
        }
        let Some((scope, source)) = self.file.clone() else {
            return Task::ready(false);
        };
        if self.external.is_some() {
            say_save_error(SAVE_CONFLICT, cx);
            return Task::ready(false);
        }
        self.saving = true;
        let text = self.text(cx);
        let base = self.disk.as_deref().map(text_version);
        let write = scope.save_file(cx, source, text.clone(), base);
        cx.notify();
        kernel::spawn_entity_or(
            cx,
            || false,
            async move |this, cx| {
                let result = write.await;
                let update = this.update(cx, |c, cx| {
                    if let WriteOutcome::Confirmed(write) = &result {
                        resource.update(cx, |r, cx| {
                            if let TextWrite::Saved(written) = write {
                                r.edit(|tab| tab.set_text(written), cx);
                            }
                            // A read started before the save can still report the old version.
                            if r.loading() {
                                r.refresh(cx);
                            }
                        });
                    }
                    c.saving = false;
                    let result = match result {
                        WriteOutcome::Confirmed(TextWrite::Saved(written)) => {
                            let current = c.text(cx);
                            c.dirty = current != text && format_text(&written, &current) != written;
                            c.disk = Some(written);
                            c.external = None;
                            c.compare = None;
                            Ok(())
                        }
                        WriteOutcome::Confirmed(TextWrite::Conflict(current)) => {
                            c.dirty = true;
                            c.external = Some(current);
                            Err(SAVE_CONFLICT.into())
                        }
                        WriteOutcome::Refused(e) => Err(e.to_string()),
                        WriteOutcome::Unknown => Err("The host did not confirm the save.".into()),
                    };
                    for tell in c.waiting.drain(..) {
                        _ = tell.send(result.is_ok());
                    }
                    if let Err(e) = &result {
                        say_save_error(e, cx);
                    }
                    cx.notify();
                    (result.is_ok() && !c.dirty).then(|| c.remove_draft(cx))
                });
                if let Ok(Some(remove)) = update {
                    remove.await;
                    return this.read_with(cx, |c, _| !c.unsaved()).unwrap_or(false);
                }
                false
            },
        )
    }
}

fn say_save_error(error: &str, cx: &mut App) {
    kernel::activity::say(format!("Could not save: {error}"), true, cx);
}
