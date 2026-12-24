//! What a checkout changed, for those who show it.

use std::collections::HashMap;

use detached_core::git::patch::FilePatch;
use detached_core::types::{CompareBase, FileChange};
use gpui_kit::{App, ElementId, Entity, Global, Window};

use super::api::{DiffDoc, Side};
use super::content::file_input;
use crate::util::{Status, status_of};
use kernel::calls::{Scope, ScopeId};
use kernel::doc::Doc;
use kernel::resource::{self, On, Policy, Resource};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::tiny;
use kit::patterns::{ListRow, list_row};

/// Around the tool; Show Diff takes the selected change while focus is inside.
const CONTEXT: &str = "Changes";

/// The change last selected in Changes and its repo; it outlives the tool.
#[derive(Default)]
struct Selected(HashMap<ScopeId, (String, FileChange)>);

impl Global for Selected {}

pub(crate) type Compared = (CompareBase, Vec<FileChange>);

pub(crate) fn select_change(repo: &str, change: FileChange, cx: &mut App) {
    let scope = Workspace::get(cx).scope().id().clone();
    let selected = &mut cx.default_global::<Selected>().0;
    selected.insert(scope, (repo.into(), change));
}

/// Show Diff's first case: the selected change against HEAD, when focus is in Changes or no file
/// is shown.
pub(super) fn selected_diff(window: &Window, cx: &App) -> Option<(DiffDoc, bool)> {
    let scope = Workspace::get(cx).scope().id();
    let (repo, c) = cx.try_global::<Selected>()?.0.get(scope)?;
    let inside = window.context_stack().iter().any(|k| k.contains(CONTEXT));
    let file = matches!(Workspace::get(cx).shown(), Some(Doc::File(_)));
    (inside || !file).then(|| {
        let doc = DiffDoc {
            repo: repo.clone(),
            path: c.path.clone(),
            orig_path: c.orig_path.clone(),
            left: Side::Head,
            right: Side::Worktree,
        };
        (doc, inside)
    })
}

pub(crate) fn compared(cx: &mut App, repo: &str, base: &str) -> Entity<Resource<Compared>> {
    let (repo, base) = (repo.to_string(), base.to_string());
    let scope = Workspace::get(cx).scope().clone();
    resource::named_for_view(
        cx,
        scope,
        format!("changes\0{repo}\0{base}"),
        Policy {
            fresh_for: None,
            poll: None,
        },
        vec![On::Status(repo.clone())],
        move |scope, cx| scope.compare_files(cx, repo.clone(), base.clone()),
    )
}

/// The two sides of `doc` as one patch; reads them again when either changes.
pub(super) fn patch(scope: Scope, doc: &DiffDoc, cx: &mut App) -> Entity<Resource<FilePatch>> {
    let mut on = vec![
        On::Refs(doc.repo.clone()),
        On::Head(doc.repo.clone()),
        On::Status(doc.repo.clone()),
    ];
    if doc.right == Side::Worktree {
        on.push(file_input(&doc.repo, &doc.path));
    }
    let of = doc.clone();
    resource::named_for_view(
        cx,
        scope,
        format!("file.patch\0{doc:?}"),
        Policy {
            fresh_for: None,
            poll: None,
        },
        on,
        move |scope, cx| scope.file_patch(cx, of.clone()),
    )
}

/// The row of a changed file: where it is, its name, and what became of it if it is not only edited.
pub(crate) fn changed_row(id: impl Into<ElementId>, path: &str, change: &FileChange) -> ListRow {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    let (word, tone) = match status_of(change) {
        Status::Modified => ("", Tone::Faint),
        Status::Conflict => ("conflict", Tone::Bad),
        Status::Untracked | Status::Added => ("new", Tone::Faint),
        Status::Deleted => ("deleted", Tone::Bad),
        Status::Renamed => ("renamed", Tone::Faint),
    };
    let row = list_row(id, name.to_owned())
        .tip(path.to_owned())
        .says(path.to_owned())
        .facts(tiny(word).tone(tone));
    match folder {
        "" => row,
        folder => row.beside(folder.to_owned()),
    }
}
