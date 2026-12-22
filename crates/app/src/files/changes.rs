//! What a checkout changed, for those who show it.

use std::collections::HashMap;

use detached_core::git::patch::FilePatch;
use detached_core::types::{CompareBase, FileChange};
use gpui_kit::{App, Entity, Global, Window};

use super::api::{DiffDoc, Side};
use super::content::file_input;
use crate::panel;
use kernel::calls::ScopeId;
use kernel::doc::Doc;
use kernel::repo::Repo;
use kernel::resource::{self, On, Policy, Resource};
use kernel::workspace::Workspace;

/// Around the tool; Show Diff takes the selected change while focus is inside.
const CONTEXT: &str = "Changes";

/// The change last selected in Changes and its repo; it outlives the tool.
#[derive(Default)]
struct Selected(HashMap<ScopeId, (String, FileChange)>);

impl Global for Selected {}

pub(crate) type Compared = (CompareBase, Vec<FileChange>);

/// Opens Changes with `repo` compared with its base branch.
pub fn open_compare_for(repo: String, window: &mut Window, cx: &mut App) {
    Repo::update(cx, &repo, |r, cx| {
        r.compare.get_or_insert_default();
        cx.notify();
    });
    panel::open_tool("changes", window, cx);
}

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
pub(crate) fn patch(cx: &mut App, doc: &DiffDoc) -> Entity<Resource<FilePatch>> {
    let mut on = vec![
        On::Refs(doc.repo.clone()),
        On::Head(doc.repo.clone()),
        On::Status(doc.repo.clone()),
    ];
    if doc.right == Side::Worktree {
        on.push(file_input(&doc.repo, &doc.path));
    }
    let scope = Workspace::get(cx).scope().clone();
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
