//! The files open in a session, beside the tree of the tool that has them.

use gpui_kit::base::dock::PanelView;
use gpui_kit::{App, Entity, Focusable, SharedString, Window};
use kernel::doc::Doc;
use kernel::own::{own, owned};
use kernel::workspace::Workspace;

use crate::pages;

use super::held::{self, Held};
use super::{DocTab, Layouts, doc_kind, hooks, layout_key, panes, tool_doc};

const TOOL: &str = "project";

pub(super) fn is_file(doc: &Doc) -> bool {
    matches!(doc, Doc::File(_) | Doc::Loose(_))
}

pub(super) fn is_tool(doc: &Doc) -> bool {
    matches!(doc, Doc::Tool { name, .. } if name == TOOL)
}

fn current(cx: &App) -> Option<&Held> {
    owned::<Layouts>(cx)?.files.get(&layout_key(cx))
}

/// The open files of the current session and which of them is in sight.
pub(crate) fn files(cx: &App) -> (Vec<Entity<DocTab>>, usize) {
    current(cx).map_or_else(Default::default, |held| {
        let last = held.tabs.len().saturating_sub(1);
        (held.tabs.clone(), held.shown.min(last))
    })
}

/// The open files of `repo` (all when `None`), and which of them is in sight.
pub(crate) fn files_of(repo: Option<&str>, cx: &App) -> (Vec<Entity<DocTab>>, Option<usize>) {
    let (tabs, at) = files(cx);
    let shown = tabs.get(at).cloned();
    let tabs: Vec<_> = match repo {
        Some(repo) => tabs
            .into_iter()
            .filter(|t| t.read(cx).doc.repo() == Some(repo))
            .collect(),
        None => tabs,
    };
    let at = shown
        .and_then(|s| tabs.iter().position(|t| *t == s))
        .or_else(|| {
            tabs.iter()
                .enumerate()
                .max_by_key(|(_, t)| t.read(cx).visited)
                .map(|(i, _)| i)
        });
    (tabs, at)
}

/// The file in sight.
pub(crate) fn file(cx: &App) -> Option<Entity<DocTab>> {
    current(cx)?.shown().cloned()
}

/// Opens it where the files are: on the page in sight when that shows them, else in the panel.
pub(super) fn open(
    doc: Doc,
    keep: bool,
    window: &mut Window,
    cx: &mut App,
) -> Option<Entity<DocTab>> {
    if hooks::on_file_page(&doc, window, cx) {
        super::area(window, cx);
    } else {
        hooks::enter_session(window, cx);
        let area = super::area(window, cx);
        super::place::uncover(window, cx);
        let tool = tool_doc(TOOL, cx)?;
        area.update(cx, |a, cx| panes::bring(a, tool, window, cx));
    }
    let tab = show(doc, keep, window, cx)?;
    if keep {
        focus_file(window, cx);
    }
    Some(tab)
}

/// Its tab when it is open, else the one that only looks, else a new one.
fn show(doc: Doc, keep: bool, window: &mut Window, cx: &mut App) -> Option<Entity<DocTab>> {
    let kind = doc_kind(doc.kind(), cx)?;
    let (tabs, _) = files(cx);
    let same = |t: &Entity<DocTab>| {
        let old = &t.read(cx).doc;
        old.kind() == doc.kind() && kind.same(old, &doc)
    };
    let found = tabs.iter().position(same);
    let looks = |t: &Entity<DocTab>| {
        let t = t.read(cx);
        let free = !t.keep && !t.unsaved(cx) && !t.runs(cx);
        !keep
            && kind.preview()
            && t.doc.kind() == doc.kind()
            && free
            && in_strip(&t.doc, window, cx)
    };
    let at = found.or_else(|| tabs.iter().position(looks));
    let at = match at {
        Some(at) => {
            tabs[at].update(cx, |t, cx| {
                t.set_doc(doc, kind.clone(), window, cx);
                if keep || !kind.preview() {
                    t.keep(cx);
                }
            });
            at
        }
        None => {
            let tab = DocTab::new(doc, kind, panes::Open::live(keep), cx);
            let key = layout_key(cx);
            let held = own::<Layouts>(cx).files.entry(key).or_default();
            held.tabs.push(tab);
            held.tabs.len() - 1
        }
    };
    select(at, window, cx)
}

fn select(at: usize, window: &mut Window, cx: &mut App) -> Option<Entity<DocTab>> {
    let key = layout_key(cx);
    own::<Layouts>(cx).files.get_mut(&key)?.shown = at;
    super::chats::leave(cx);
    super::terminals::leave(cx);
    let tab = file(cx)?;
    tab.update(cx, super::visit);
    let doc = tab.read(cx).doc.clone();
    Workspace::global(cx).update(cx, |w, cx| w.set_shown(Some(doc), cx));
    super::save_current(cx);
    super::sync_chat_visibility(cx);
    window.refresh();
    Some(tab)
}

/// Brings an open file into sight with the keyboard in it.
pub(crate) fn select_file(tab: &Entity<DocTab>, window: &mut Window, cx: &mut App) {
    if let Some(at) = files(cx).0.iter().position(|t| t == tab) {
        select(at, window, cx);
        focus_file(window, cx);
    }
}

/// Moves the keyboard to the file in sight.
fn focus_file(window: &mut Window, cx: &mut App) {
    if !hooks::focus_blocked(cx)
        && let Some(tab) = file(cx)
    {
        window.focus(&tab.read(cx).focus_handle(cx), cx);
        tab.update(cx, |tab, cx| tab.take_focus(window, cx));
    }
}

fn has_keyboard(cx: &App) -> bool {
    Workspace::get(cx).shown().is_some_and(is_file) && !super::chat_focused(cx)
}

fn strip_repo(window: &Window, cx: &App) -> Option<SharedString> {
    let page = pages::current(window, cx);
    (page.id == pages::REPOSITORY).then_some(page.of).flatten()
}

fn in_strip(doc: &Doc, window: &Window, cx: &App) -> bool {
    strip_repo(window, cx).is_none_or(|repo| doc.repo() == Some(repo.as_ref()))
}

/// The files in one strip and which of them is in sight: a repository's page shows its own alone.
fn strip(window: &Window, cx: &App) -> (Vec<Entity<DocTab>>, usize) {
    let repo = strip_repo(window, cx);
    let (tabs, at) = files_of(repo.as_deref(), cx);
    (tabs, at.unwrap_or(0))
}

pub(super) fn shown_in(window: &Window, cx: &App) -> Option<Entity<DocTab>> {
    let (tabs, at) = strip(window, cx);
    tabs.into_iter().nth(at)
}

/// The files that have the keyboard; none when their page is not in front.
pub(super) fn at_hand(window: &Window, cx: &App) -> Option<(Vec<Entity<DocTab>>, usize)> {
    let here = if pages::is_open(pages::MISSION, window, cx) {
        has_keyboard(cx)
    } else {
        crate::actions::on_file_tabs(window, cx)
    };
    here.then(|| strip(window, cx))
}

/// Moves the file in sight one place along its strip; false when the files do not have the keyboard.
pub(super) fn shift(by: isize, window: &mut Window, cx: &mut App) -> bool {
    if pages::is_open(pages::MISSION, window, cx) && !has_keyboard(cx) {
        return false;
    }
    let (tabs, at) = strip(window, cx);
    if let Some(to) = at.checked_add_signed(by).and_then(|to| tabs.get(to)) {
        move_file(&tabs[at], to, window, cx);
    }
    true
}

/// Puts an open file in the place of another and shows it.
pub(crate) fn move_file(
    tab: &Entity<DocTab>,
    to: &Entity<DocTab>,
    window: &mut Window,
    cx: &mut App,
) {
    let tabs = files(cx).0;
    let place = |of| tabs.iter().position(|t| t == of);
    let (Some(from), Some(to)) = (place(tab), place(to)) else {
        return;
    };
    tab.update(cx, |tab, cx| tab.keep(cx));
    let key = layout_key(cx);
    if let Some(held) = own::<Layouts>(cx).files.get_mut(&key) {
        let tab = held.tabs.remove(from);
        held.tabs.insert(to, tab);
    }
    select_file(tab, window, cx);
}

pub(crate) fn close_other_files(tab: &Entity<DocTab>, window: &mut Window, cx: &mut App) {
    let others = strip(window, cx).0.into_iter().filter(|t| t != tab);
    let others = others.map(|t| t.panel_id(cx)).collect();
    panes::close_panels(others, window, cx);
}

fn same_file(a: &Doc, b: &Doc) -> bool {
    match (a, b) {
        (Doc::File(a), Doc::File(b)) => (&a.repo, &a.rev, &a.path) == (&b.repo, &b.rev, &b.path),
        (Doc::Loose(a), Doc::Loose(b)) => a == b,
        _ => false,
    }
}

fn draft_path(doc: &Doc) -> Option<std::path::PathBuf> {
    match doc {
        Doc::File(loc) if loc.rev.is_none() => {
            Some(detached_core::any_path::join(&loc.repo, &loc.path).into())
        }
        Doc::Loose(path) => Some(path.into()),
        _ => None,
    }
}

/// Moves any open tab showing `old` over to `new`, keeping its unsaved draft.
pub(super) fn replace_file(old: Doc, new: Doc, window: &mut Window, cx: &mut App) {
    if same_file(&old, &new) {
        return;
    }
    let scope = Workspace::get(cx).scope().id().clone();
    let matches = matching_tabs(&scope, &old, cx);
    if matches.is_empty() {
        return;
    }
    let moved: Vec<_> = matches
        .iter()
        .filter_map(|tab| {
            let (old_key, draft) = tab.read(cx).draft(cx)?;
            let new_key = scope.draft_key(draft_path(&new)?);
            Some((old_key, new_key, draft))
        })
        .collect();
    if moved.is_empty() {
        apply_replace(&scope, &old, new, window, cx);
        return;
    }
    let data_dir = kernel::core(cx).data_dir.clone();
    let wrote = kernel::blocking::save(cx, move || {
        for (old_key, new_key, draft) in moved {
            let _ = new_key.save(&data_dir, &draft);
            if old_key.file() != new_key.file() {
                old_key.remove(&data_dir);
            }
        }
    });
    crate::spawn_window(window, cx, async move |cx| {
        wrote.await;
        _ = cx.update(|window, cx| apply_replace(&scope, &old, new, window, cx));
    })
    .detach();
}

fn matching_tabs(scope: &kernel::calls::ScopeId, old: &Doc, cx: &App) -> Vec<Entity<DocTab>> {
    let Some(layouts) = owned::<Layouts>(cx) else {
        return vec![];
    };
    layouts
        .files
        .values()
        .flat_map(|held| held.tabs.iter())
        .filter(|tab| {
            let t = tab.read(cx);
            t.machine == scope.machine
                && t.workspace.as_deref().unwrap_or_default() == scope.workspace
                && same_file(&t.doc, old)
        })
        .cloned()
        .collect()
}

fn apply_replace(
    scope: &kernel::calls::ScopeId,
    old: &Doc,
    new: Doc,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(kind) = doc_kind(new.kind(), cx) else {
        return;
    };
    let tabs = matching_tabs(scope, old, cx);
    if tabs.is_empty() {
        return;
    }
    let was_shown = Workspace::get(cx).scope().id() == scope
        && Workspace::get(cx)
            .shown()
            .is_some_and(|s| same_file(s, old));
    let left_page =
        was_shown && hooks::on_file_page(old, window, cx) && !hooks::on_file_page(&new, window, cx);
    for tab in &tabs {
        tab.update(cx, |t, cx| t.set_doc(new.clone(), kind.clone(), window, cx));
    }
    if was_shown {
        if left_page {
            hooks::enter_session(window, cx);
            super::place::uncover(window, cx);
            if let Some(tool) = tool_doc(TOOL, cx) {
                let area = super::area(window, cx);
                area.update(cx, |a, cx| panes::bring(a, tool, window, cx));
            }
        }
        Workspace::global(cx).update(cx, |w, cx| w.set_shown(Some(new), cx));
    }
    super::save_current(cx);
    super::sync_chat_visibility(cx);
    window.refresh();
}

/// Drops the tab when it is an open file; false when it is not.
pub(super) fn remove(tab: &Entity<DocTab>, window: &mut Window, cx: &mut App) -> bool {
    let strip_pos = strip(window, cx).0.iter().position(|t| t == tab);
    let Some(key) = held::remove(own::<Layouts>(cx).files.iter_mut(), tab) else {
        return false;
    };
    let was_shown = Workspace::get(cx).shown() == Some(&tab.read(cx).doc);
    let focused = held::closed(tab, window, cx);
    if key == layout_key(cx)
        && let Some(pos) = strip_pos
        && file(cx).is_none_or(|f| !in_strip(&f.read(cx).doc, window, cx))
    {
        let same = strip(window, cx).0;
        if let Some(next) = same.get(pos.min(same.len().saturating_sub(1)))
            && let Some(at) = files(cx).0.iter().position(|t| t == next)
            && let Some(held) = own::<Layouts>(cx).files.get_mut(&key)
        {
            held.shown = at;
        }
    }
    super::persist_key(&key, cx);
    if key == layout_key(cx) {
        let shown_here = file(cx).filter(|f| in_strip(&f.read(cx).doc, window, cx));
        if was_shown {
            if let Some(tab) = &shown_here {
                tab.update(cx, super::visit);
                let doc = tab.read(cx).doc.clone();
                Workspace::global(cx).update(cx, |w, cx| w.set_shown(Some(doc), cx));
            } else if let Some(area) = super::current_area(cx) {
                panes::changed(&area, cx);
            }
        }
        if focused && shown_here.is_some() {
            focus_file(window, cx);
        } else if focused && pages::is_open(pages::MISSION, window, cx) {
            super::place::focus_panel(window, cx);
        }
        window.refresh();
    }
    true
}
