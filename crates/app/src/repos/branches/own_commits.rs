use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::Ordering;

use detached_core::git::branches::own_commit_subjects_for_branches;
use detached_core::state::Cancel;
use detached_core::tracker::extract_keys;
use detached_core::types::Branches;
use gpui_kit::Context;
use kernel::calls::Scope;
use kernel::jira as kernel_jira;

/// Cancellable loader for per-branch own non-merge commit subjects in the Branches picker.
#[derive(Default)]
pub(super) struct BranchCommits {
    seq: u64,
    cancel: Option<Cancel>,
    subjects: HashMap<String, Vec<String>>,
}

impl Drop for BranchCommits {
    fn drop(&mut self) {
        self.abort();
    }
}

impl BranchCommits {
    fn abort(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::SeqCst);
        }
    }

    pub(super) fn clear(&mut self) {
        self.seq += 1;
        self.abort();
        self.subjects.clear();
    }

    pub(super) fn load<V: 'static>(
        &mut self,
        scope: &Scope,
        repo: String,
        branches: Branches,
        known: Option<HashSet<String>>,
        cx: &mut Context<V>,
        get: fn(&mut V) -> &mut Self,
    ) {
        self.clear();
        if !scope.id().is_local() || !kernel_jira::has_sources(cx, scope.id()) {
            return;
        }
        let seq = self.seq;
        let cancel = Cancel::default();
        self.cancel = Some(cancel.clone());
        let core = kernel::core(cx).clone();
        let task = kernel::blocking::run(cx, move || {
            let env = core.env();
            let known = known.unwrap_or_default();
            own_commit_subjects_for_branches(
                &env,
                Path::new(&repo),
                &branches,
                |name| !known.is_empty() && !extract_keys(name, &known).is_empty(),
                &cancel,
            )
        });
        kernel::spawn_entity(cx, async move |this, cx| {
            if let Ok(map) = task.await {
                this.update(cx, |v, cx| {
                    let state = get(v);
                    if state.seq == seq {
                        state.cancel = None;
                        state.subjects = map;
                        cx.notify();
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    pub(super) fn texts<'a>(&'a self, id: &str, branch: &'a str) -> impl Iterator<Item = &'a str> {
        let extra = self.subjects.get(id).map_or(&[][..], Vec::as_slice);
        std::iter::once(branch).chain(extra.iter().map(String::as_str))
    }
}
