//! What a checkout changed, for those who show it.

use std::collections::HashMap;

use detached_core::git::patch::FilePatch;
use detached_core::types::{CompareBase, FileChange};
use gpui_kit::{App, ElementId, Entity, FocusHandle, Global, Window, prelude::FluentBuilder};

use super::api::{DiffDoc, Side, history_item, path_items};
use super::content::file_input;
use crate::keymap::act_item;
use crate::panel;
use crate::util::{Status, base_name, dir_name, status_of, tone, word};
use kernel::calls::{Scope, ScopeId};
use kernel::doc::{Doc, Location};
use kernel::repo::Repo;
use kernel::resource::{self, On, Policy, Resource};
use kernel::workspace::Workspace;
use kit::controls::{Menu, item, menu};
use kit::patterns::{ListRow, list_row};

/// Around the tool; Show Diff takes the selected change while focus is inside.
const CONTEXT: &str = "Changes";

/// The change last selected in Changes for each mission; it outlives the tool.
#[derive(Default)]
struct Selected(HashMap<(ScopeId, String), DiffDoc>);

impl Global for Selected {}

pub(crate) type Compared = (CompareBase, Vec<FileChange>);

pub(crate) fn select_change(doc: Option<DiffDoc>, cx: &mut App) {
    let w = Workspace::get(cx);
    let key = (w.scope().id().clone(), w.session_id().to_owned());
    let selected = &mut cx.default_global::<Selected>().0;
    match doc {
        Some(doc) => {
            selected.insert(key, doc);
        }
        None => {
            selected.remove(&key);
        }
    }
}

/// Show Diff's first case: the selected change, when focus is in Changes or no file is shown.
pub(super) fn selected_diff(window: &Window, cx: &App) -> Option<(DiffDoc, bool)> {
    let w = Workspace::get(cx);
    let key = (w.scope().id().clone(), w.session_id().to_owned());
    let doc = cx.try_global::<Selected>()?.0.get(&key)?;
    let inside = window.context_stack().iter().any(|k| k.contains(CONTEXT));
    let file = matches!(w.shown(), Some(Doc::File(_) | Doc::Loose(_)));
    (inside || !file).then(|| (doc.clone(), inside))
}

pub(crate) fn compared(
    cx: &mut App,
    repo: &str,
    base: &str,
    target: Option<&str>,
) -> Entity<Resource<Compared>> {
    let (repo, base) = (repo.to_string(), base.to_string());
    let target = target.map(String::from);
    let scope = Workspace::get(cx).scope().clone();
    resource::named_for_view(
        cx,
        scope,
        format!("changes\0{repo}\0{base}\0{target:?}"),
        Policy {
            fresh_for: None,
            poll: None,
        },
        vec![On::Status(repo.clone()), On::Refs(repo.clone())],
        move |scope, cx| scope.compare_files(cx, repo.clone(), base.clone(), target.clone()),
    )
}

/// The two sides of `doc` as one patch; reads them again when either changes.
pub(super) fn patch(scope: Scope, doc: &DiffDoc, cx: &mut App) -> Entity<Resource<FilePatch>> {
    let mut on = vec![On::Head(doc.repo.clone())];
    if matches!(doc.left, Side::Rev { .. }) || matches!(doc.right, Side::Rev { .. }) {
        on.push(On::Refs(doc.repo.clone()));
    }
    if doc.left == Side::Index || doc.right == Side::Index {
        on.push(On::status_changed(scope.id(), doc.repo.clone()));
    }
    if doc.left == Side::Worktree {
        let path = doc.orig_path.as_deref().unwrap_or(&doc.path);
        on.push(file_input(&doc.repo, path));
    }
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

/// What a field over many changed files says.
pub(crate) const FIND: &str = "Find a file";

/// The row of a changed file: its name, where it is and what became of it, when it is not only edited.
pub(crate) fn changed_row(id: impl Into<ElementId>, change: &FileChange) -> ListRow {
    let (path, status) = (&change.path, status_of(change));
    let folder = dir_name(path);
    let tip = match &change.orig_path {
        Some(from) => format!("{from} → {path}"),
        None => path.clone(),
    };
    list_row(id, base_name(path).to_owned())
        .file()
        .gone(status == Status::Deleted)
        .says(path.clone())
        .tip(tip)
        .when(!folder.is_empty(), |row| row.beside(folder.to_owned()))
        .when(status != Status::Modified, |row| {
            row.aside(word(status)).aside_tone(tone(status))
        })
}

/// Path to ask `git log` for: an uncommitted rename has no commits at its new path yet.
pub(crate) fn history_path(
    repo: &str,
    path: &str,
    worktree: bool,
    orig: Option<&str>,
    cx: &App,
) -> String {
    if worktree {
        if let Some(from) = Repo::get(cx, repo)
            .and_then(|r| r.status())
            .and_then(|s| s.changes.iter().find(|c| c.path == path))
            .and_then(|c| c.orig_path.as_deref())
        {
            return from.to_owned();
        }
        if let Some(from) = orig {
            return from.to_owned();
        }
    }
    path.to_owned()
}

/// What can be done with a changed file; `text` has the diff's keyboard when it is in sight.
pub(crate) fn changed_menu(
    doc: &DiffDoc,
    change: &FileChange,
    text: Option<FocusHandle>,
    cx: &App,
) -> Menu {
    let deleted = status_of(change) == Status::Deleted;
    let at = Location {
        repo: doc.repo.clone(),
        rev: None,
        path: doc.path.clone(),
        line: None,
        doc: None,
    };
    let edit = item("edit", "Edit")
        .grey(deleted.then_some("The file is deleted"))
        .on_click(move |window, cx| panel::open_doc(Doc::File(at.clone()), window, cx));
    let find = text.map(|text| {
        act_item("find.here", "Find in the diff", cx)
            .on_click(move |window, cx| kit::find::open_at(text.clone(), window, cx))
    });
    let orig = (doc.left == Side::Head)
        .then_some(doc.orig_path.as_deref())
        .flatten();
    let history = history_path(&doc.repo, &doc.path, doc.right == Side::Worktree, orig, cx);
    let all = find.into_iter().fold(menu().item(edit), Menu::item);
    let all = all.item(history_item(&doc.repo, &history)).line();
    let full = crate::util::checkout_path(&doc.repo, &doc.path);
    let reveal = !deleted && doc.right == Side::Worktree;
    path_items(all, Some(&doc.path), &full, reveal, cx)
}
