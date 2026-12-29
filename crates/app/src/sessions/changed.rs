//! The files a checkout changed: since its work began, or since its last commit.

use std::collections::HashSet;

use detached_core::sessions::{ComparisonBase, Workset};
use detached_core::types::{FileChange, Side, WorkingLineCounts};
use gpui_kit::{App, Context};
use kernel::doc::DiffDoc;
use kernel::repo::{Repo, compare_line_counts};
use kernel::resource::Interest;
use kernel::workspace::Workspace;

use crate::files::{Compared, compared};

/// What the work of a checkout is compared with.
#[derive(Clone, PartialEq)]
struct Base {
    /// None is the default branch, which the comparison names.
    reference: Option<String>,
    sha: String,
    /// It is a mission's, which began at `sha` and goes to `reference`.
    mission: bool,
}

const DEFAULT: Base = Base {
    reference: None,
    sha: String::new(),
    mission: false,
};

#[derive(Default)]
pub(super) struct Changed {
    base: Option<Base>,
    since: Option<Interest<Compared>>,
    /// The files git does not know, which a machine of an older version leaves out of `since`.
    new: Vec<FileChange>,
    lines: Option<(Option<String>, Interest<WorkingLineCounts>)>,
}

#[derive(Clone)]
pub(super) struct ChangedFile {
    pub doc: DiffDoc,
    pub change: FileChange,
    /// None while it is counted, or for a file without lines.
    pub lines: Option<(usize, usize)>,
}

/// The branch someone chose (when `chosen`), that of the mission, else the default one.
fn base(repo: &str, chosen: bool, cx: &App) -> Option<Base> {
    let picked = chosen
        .then(|| Repo::get(cx, repo).and_then(|r| r.compare.clone()))
        .flatten();
    if let Some(branch) = picked.filter(|b| !b.is_empty()) {
        return Some(Base {
            reference: Some(branch.clone()),
            sha: branch,
            mission: false,
        });
    }
    let w = Workspace::get(cx);
    let member = |set: &Workset| set.members.iter().any(|m| m.path == repo);
    let here = |set: &Workset| set.id == w.session_id();
    let sets = w.sessions().iter().filter(|set| member(set) || here(set));
    let Some(set) = sets.max_by_key(|set| (member(set), here(set))) else {
        return Some(DEFAULT);
    };
    match set.members.iter().find(|m| m.path == repo)?.base_ref() {
        ComparisonBase::Selected {
            reference,
            sha: Ok(sha),
        } => Some(Base {
            reference: Some(reference),
            sha,
            mission: true,
        }),
        _ => Some(DEFAULT),
    }
}

impl Changed {
    /// Loads what `repo` changed since its base, or since its last commit when `since` is false.
    /// `chosen` lets a comparison picked in Changes override the mission's base.
    pub fn follow<V: 'static>(
        &mut self,
        repo: &str,
        since: bool,
        chosen: bool,
        then: fn(&mut V, &mut Context<V>),
        cx: &mut Context<V>,
    ) {
        let base = since.then(|| base(repo, chosen, cx)).flatten();
        if self.base != base || (self.since.is_none() && base.is_some()) {
            self.since = base.as_ref().map(|b| {
                let target = b.reference.as_deref().filter(|_| b.mission);
                let since = compared(cx, repo, &b.sha, target);
                Interest::observe_view(since, true, then, cx)
            });
            self.base = base;
            self.lines = None;
        }
        // Not while it compares: a file just committed is in neither the status nor `since`.
        let settled = |s: &Interest<Compared>| s.loaded(cx).is_some_and(|r| !r.loading());
        if self.since.as_ref().is_some_and(settled) {
            let status = Repo::get(cx, repo).and_then(Repo::status);
            let changes = status.map(|s| &s.changes[..]).unwrap_or_default().iter();
            let new = changes.filter(|c| c.conflicted || c.index == '?');
            self.new = new.cloned().collect();
        }
        let from = self.merge_base(cx);
        if (self.since.is_some() && from.is_none())
            || self.lines.as_ref().is_some_and(|(of, _)| *of == from)
        {
            return;
        }
        let counts = compare_line_counts(cx, repo, from.clone());
        self.lines = Some((from, Interest::observe_view(counts, true, then, cx)));
    }

    pub fn hold(&mut self, seen: bool, cx: &mut App) {
        if let Some(since) = &mut self.since {
            since.hold(seen, cx);
        }
        if let Some((_, lines)) = &mut self.lines {
            lines.hold(seen, cx);
        }
    }

    fn merge_base(&self, cx: &App) -> Option<String> {
        let (base, _) = self.since.as_ref()?.loaded(cx)?.value.as_ref()?;
        Some(base.merge_base.clone())
    }

    /// The branch or the commit the work is compared with.
    pub fn against(&self, repo: &str, cx: &App) -> Option<String> {
        if let Some(reference) = base(repo, true, cx).and_then(|b| b.reference) {
            return Some(reference);
        }
        let (base, _) = self.since.as_ref()?.loaded(cx)?.value.as_ref()?;
        Some(base.base.clone())
    }

    pub fn error<'a>(&self, cx: &'a App) -> Option<&'a str> {
        self.since.as_ref()?.loaded(cx)?.error.as_deref()
    }

    /// None until it is known what changed.
    pub fn files(&self, repo: &str, cx: &App) -> Option<Vec<ChangedFile>> {
        let (left, changes): (_, Vec<&FileChange>) = match &self.since {
            Some(since) => {
                let (base, files) = since.loaded(cx)?.value.as_ref()?;
                let rev = base.merge_base.clone();
                (Side::Rev { rev }, self.new.iter().chain(files).collect())
            }
            None => {
                let status = Repo::get(cx, repo)?.status()?;
                (Side::Head, status.changes.iter().collect())
            }
        };
        let lines = (self.lines.as_ref()).and_then(|(_, counts)| counts.loaded(cx)?.value.as_ref());
        let mut seen = HashSet::new();
        let files = changes.into_iter().filter(|c| seen.insert(&c.path));
        let mut out: Vec<ChangedFile> = files
            .map(|c| ChangedFile {
                doc: DiffDoc {
                    repo: repo.into(),
                    path: c.path.clone(),
                    orig_path: c.orig_path.clone(),
                    left: left.clone(),
                    right: Side::Worktree,
                },
                change: c.clone(),
                lines: lines.and_then(|l| l.get(&c.path).copied().flatten()),
            })
            .collect();
        out.sort_by(|a, b| kit::fmt::natural(&a.doc.path, &b.doc.path));
        Some(out)
    }
}
