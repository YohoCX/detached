//! Unsaved-tab draft persistence and discard confirmation for dock tabs.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use futures::FutureExt;
use futures::channel::oneshot;
use futures::future::Shared;
use gpui_kit::{App, Entity, Global, Task, Window};

use super::{DocTab, all_tabs, panes};

pub(super) fn unsaved_tabs(cx: &App) -> Vec<Entity<DocTab>> {
    unsaved(all_tabs(cx), cx)
}

pub(super) fn unsaved(mut tabs: Vec<Entity<DocTab>>, cx: &App) -> Vec<Entity<DocTab>> {
    tabs.retain(|t| t.read(cx).unsaved(cx));
    tabs
}

type DraftBatch = (
    PathBuf,
    Vec<(detached_core::drafts::Key, detached_core::drafts::Draft)>,
    oneshot::Sender<()>,
);

#[derive(Default)]
struct DraftQueue {
    running: bool,
    batches: VecDeque<DraftBatch>,
}

#[derive(Default)]
struct PendingDrafts {
    queue: Arc<Mutex<DraftQueue>>,
    last: Option<Shared<oneshot::Receiver<()>>>,
}

impl Global for PendingDrafts {}

pub(crate) fn pending_drafts(cx: &App) -> Option<Shared<oneshot::Receiver<()>>> {
    cx.try_global::<PendingDrafts>()?.last.clone()
}

pub(super) fn save_drafts(cx: &mut App) -> Option<Shared<oneshot::Receiver<()>>> {
    let drafts: Vec<_> = unsaved_tabs(cx)
        .into_iter()
        .filter_map(|tab| tab.read(cx).draft(cx))
        .collect();
    if drafts.is_empty() {
        return pending_drafts(cx);
    }
    let data_dir = kernel::core(cx).data_dir.clone();
    let (done, wait) = oneshot::channel();
    let wait = wait.shared();
    let queue = {
        let state = cx.default_global::<PendingDrafts>();
        state.last = Some(wait.clone());
        let mut q = state.queue.lock().unwrap_or_else(|e| e.into_inner());
        q.batches.push_back((data_dir, drafts, done));
        if q.running {
            None
        } else {
            q.running = true;
            Some(state.queue.clone())
        }
    };
    if let Some(queue) = queue {
        kernel::blocking::run(cx, move || {
            loop {
                let batch = {
                    let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
                    match q.batches.pop_front() {
                        Some(batch) => batch,
                        None => {
                            q.running = false;
                            return;
                        }
                    }
                };
                let (data_dir, drafts, done) = batch;
                for (key, draft) in drafts {
                    let _ = key.save(&data_dir, &draft);
                }
                let _ = done.send(());
            }
        })
        .detach();
    }
    Some(wait)
}

pub(super) fn discard_tabs(tabs: &[Entity<DocTab>], cx: &mut App) -> Vec<Task<()>> {
    tabs.iter()
        .map(|t| t.update(cx, |t, cx| t.discard(cx)))
        .collect()
}

pub(super) fn confirm_and_discard(
    tabs: Vec<Entity<DocTab>>,
    then: impl FnOnce(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let discard = tabs.clone();
    panes::confirm_unsaved(
        tabs,
        move |discarded, w, cx| {
            if !discarded {
                return then(w, cx);
            }
            let tasks = discard_tabs(&discard, cx);
            crate::spawn_window(w, cx, async move |cx| {
                futures::future::join_all(tasks).await;
                let _ = cx.update(then);
            })
            .detach();
        },
        window,
        cx,
    );
}
