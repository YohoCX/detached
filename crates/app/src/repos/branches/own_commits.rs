use std::collections::{HashMap, HashSet};

use detached_core::types::Branches;
use gpui_kit::{Context, Task};
use kernel::calls::{OwnCommits, Scope};
use kernel::jira as kernel_jira;

/// The subjects of each branch's own commits, for the list of branches; a new load stops the last.
#[derive(Default)]
pub(super) struct BranchCommits {
    subjects: HashMap<String, Vec<String>>,
    loading: Option<Task<()>>,
}

impl BranchCommits {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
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
        if !kernel_jira::has_sources(cx, scope.id()) {
            return;
        }
        let projects = known.unwrap_or_default();
        let of = OwnCommits::Branches { branches, projects };
        let own = scope.own_commits(cx, repo, of);
        self.loading = Some(kernel::spawn_entity(cx, async move |this, cx| {
            if let Ok(subjects) = own.await {
                this.update(cx, |v, cx| {
                    get(v).subjects = subjects;
                    cx.notify();
                })
                .ok();
            }
        }));
    }

    pub(super) fn texts<'a>(&'a self, id: &str, branch: &'a str) -> impl Iterator<Item = &'a str> {
        let extra = self.subjects.get(id).map_or(&[][..], Vec::as_slice);
        std::iter::once(branch).chain(extra.iter().map(String::as_str))
    }
}
