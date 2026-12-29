//! The terminal strip under the chat: one or more shells, up to two side by side.

use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::{App, Entity, Focusable, Global, Window};
use kernel::calls::{HostedPty, ScopeId};
use kernel::doc::Doc;
use kernel::own::{each, own, owned};
use kernel::pty::Shell;
use kernel::workspace::Workspace;
use serde::{Deserialize, Serialize};

use super::held;
use super::{
    DocKind, DocTab, Layouts, Panel, PanelId, PanelState, PanelView, doc, doc_kind, layout_key,
    panes,
};

#[derive(Default)]
pub(super) struct Strip {
    pub(super) tabs: Vec<Entity<DocTab>>,
    pub(super) shown: usize,
    pub(super) beside: Option<usize>,
    pub(super) open: bool,
    pub(super) expanded: bool,
    pub(super) focused: bool,
    pub(super) pair_next: bool,
    seen: Option<Seen>,
}

/// The shells of the machine, as the strip last caught up with them.
pub(crate) type Seen = Vec<(HostedPty, Shell)>;

#[derive(Default, Serialize, Deserialize)]
pub(super) struct SavedStrip {
    #[serde(default)]
    pub(super) tabs: Vec<PanelState>,
    #[serde(default)]
    pub(super) shown: usize,
    #[serde(default)]
    pub(super) beside: Option<usize>,
    #[serde(default)]
    pub(super) open: bool,
    #[serde(default)]
    pub(super) expanded: bool,
}

/// The documents of the strips that windows let go. A shell without the broker is saved without its
/// id, which ends with the app.
#[derive(Default)]
struct LetGo(HashMap<String, Vec<Doc>>);

impl Global for LetGo {}

pub(super) fn let_go(key: &str, cx: &mut App) {
    if let Some(strip) = own::<Layouts>(cx).terminals.remove(key) {
        let docs = strip.tabs.iter().map(|t| t.read(cx).doc.clone()).collect();
        cx.default_global::<LetGo>().0.insert(key.to_owned(), docs);
    }
}

impl Strip {
    pub(super) fn load(key: &str, saved: SavedStrip, cx: &mut App) -> Self {
        let mut tabs: Vec<Entity<DocTab>> = vec![];
        for state in &saved.tabs {
            let tab = doc::load(state, cx).and_then(|tab| tab.view().downcast::<DocTab>().ok());
            // Before 0.11 one document could stand in both halves.
            if let Some(tab) = tab
                && !tabs.iter().any(|t| {
                    let t = t.read(cx);
                    t.kind.same(&t.doc, &tab.read(cx).doc)
                })
            {
                tabs.push(tab);
            }
        }
        let docs = cx.default_global::<LetGo>().0.remove(key);
        for (tab, doc) in tabs.iter().zip(docs.into_iter().flatten()) {
            tab.update(cx, |tab, _| tab.doc = doc);
        }
        let shown = saved.shown.min(tabs.len().saturating_sub(1));
        let beside = saved.beside.filter(|&b| b < tabs.len() && b != shown);
        let open = saved.open && !tabs.is_empty();
        let mut strip = Self {
            tabs,
            shown,
            beside,
            open,
            expanded: open && saved.expanded,
            focused: false,
            pair_next: false,
            seen: None,
        };
        for at in (0..strip.tabs.len()).rev() {
            let keep = {
                let tab = strip.tabs[at].read(cx);
                tab.kind.keeps(&tab.doc, cx)
            };
            if !keep {
                strip.drop_at(at);
            }
        }
        strip
    }

    pub(super) fn dump(&self, cx: &App) -> SavedStrip {
        SavedStrip {
            tabs: self.tabs.iter().map(|tab| tab.read(cx).dump(cx)).collect(),
            shown: self.shown,
            beside: self.beside,
            open: self.open,
            expanded: self.expanded,
        }
    }

    pub(super) fn active(&self) -> Option<&Entity<DocTab>> {
        self.tabs.get(self.shown).or_else(|| self.tabs.first())
    }

    fn valid_beside(&self) -> Option<usize> {
        self.beside
            .filter(|&b| b < self.tabs.len() && b != self.shown)
    }

    fn drop_at(&mut self, at: usize) {
        self.tabs.remove(at);
        (self.shown, self.beside) = drop_indices(self.tabs.len() + 1, self.shown, self.beside, at);
        if self.tabs.is_empty() {
            self.open = false;
            self.expanded = false;
            self.focused = false;
            self.beside = None;
            self.pair_next = false;
        }
    }
}

/// `(shown, beside)` after closing `at` out of `len` tabs; when the shown half of a split
/// closes, the neighbour already in sight stays alone.
fn drop_indices(
    len: usize,
    shown: usize,
    beside: Option<usize>,
    at: usize,
) -> (usize, Option<usize>) {
    let new_len = len - 1;
    if new_len == 0 {
        return (0, None);
    }
    let beside = beside
        .filter(|&b| b < len && b != shown)
        .and_then(|b| match b.cmp(&at) {
            std::cmp::Ordering::Equal => None,
            std::cmp::Ordering::Greater => Some(b - 1),
            std::cmp::Ordering::Less => Some(b),
        });
    if at == shown {
        return match beside {
            Some(b) => (b, None),
            None => (shown.min(new_len - 1), None),
        };
    }
    let shown = if at < shown {
        shown - 1
    } else {
        shown.min(new_len - 1)
    };
    (shown, beside.filter(|&b| b != shown))
}

/// Keeps `now` as what the strip has seen, and gives what it saw before; None without a strip.
pub(crate) fn seen(now: Seen, cx: &mut App) -> Option<Option<Seen>> {
    let key = layout_key(cx);
    let strip = own::<Layouts>(cx).terminals.get_mut(&key)?;
    Some(strip.seen.replace(now))
}

fn new_tab(
    place: Option<(&ScopeId, &str)>,
    doc: Doc,
    kind: Rc<dyn DocKind>,
    cx: &mut App,
) -> Entity<DocTab> {
    let number = matches!(doc, Doc::Terminal { id: 0, .. });
    let tab = match place {
        Some((scope, session)) => DocTab::new_in(scope, session, doc, kind, panes::Open::Keep, cx),
        None => DocTab::new(doc, kind, panes::Open::Keep, cx),
    };
    if number {
        tab.update(cx, DocTab::number);
    }
    tab
}

/// Puts a shell at the end of the strip, which stays as it is.
pub(crate) fn add(doc: Doc, cx: &mut App) {
    let Some(kind) = doc_kind(doc.kind(), cx) else {
        return;
    };
    let tab = new_tab(None, doc, kind, cx);
    let key = layout_key(cx);
    let strip = own::<Layouts>(cx).terminals.entry(key).or_default();
    strip.tabs.push(tab);
}

/// Puts a shell at the end of a mission's strip, if a window still holds it; false otherwise.
pub(crate) fn add_in(scope: &ScopeId, session: &str, doc: Doc, cx: &mut App) -> bool {
    let Some(kind) = doc_kind(doc.kind(), cx) else {
        return false;
    };
    let key = scope.ui_key("session", &[session, "layout"]);
    let mut added = false;
    each::<Layouts>(cx, |cx| {
        if added || owned::<Layouts>(cx).is_none_or(|l| !l.terminals.contains_key(&key)) {
            return;
        }
        let tab = new_tab(Some((scope, session)), doc.clone(), kind.clone(), cx);
        if let Some(strip) = own::<Layouts>(cx).terminals.get_mut(&key) {
            strip.tabs.push(tab);
            super::persist_key(&key, cx);
            added = true;
        }
    });
    added
}

/// The tab numbered `of` has got its shell.
pub(crate) fn opened(of: u64, now: Doc, cx: &mut App) {
    let is = |t: &Entity<DocTab>| matches!(t.read(cx).doc, Doc::Terminal { id, .. } if id == of);
    if let Some(tab) = super::all_tabs(cx).into_iter().find(is) {
        let named = tab.update(cx, |tab, cx| {
            let named = match &mut tab.doc {
                Doc::Terminal { title, .. } => title.take().filter(|t| !t.is_empty()),
                _ => None,
            };
            tab.doc = now;
            if let Some(name) = &named {
                tab.doc.set_terminal_title(name);
            }
            cx.notify();
            named
        });
        super::save_tab(&tab, cx);
        if named.is_some() {
            let kind = tab.read(cx).kind();
            kind.renamed(&tab, None, cx);
        }
    }
}

fn current(cx: &App) -> Option<&Strip> {
    owned::<Layouts>(cx)?.terminals.get(&layout_key(cx))
}

pub(crate) fn tabs(cx: &App) -> (Vec<Entity<DocTab>>, usize, Option<usize>) {
    current(cx).map_or_else(Default::default, |s| {
        let shown = s.shown.min(s.tabs.len().saturating_sub(1));
        (s.tabs.clone(), shown, s.valid_beside())
    })
}

pub(crate) fn active(cx: &App) -> Option<Entity<DocTab>> {
    current(cx)?.active().cloned()
}

pub(super) fn visible_tabs(cx: &App) -> Vec<Entity<DocTab>> {
    let Some(s) = current(cx).filter(|s| s.open) else {
        return vec![];
    };
    let mut out = Vec::new();
    if let Some(t) = s.active() {
        out.push(t.clone());
    }
    if let Some(b) = s.valid_beside().and_then(|b| s.tabs.get(b)) {
        out.push(b.clone());
    }
    out
}

pub(crate) fn is_open(cx: &App) -> bool {
    current(cx).is_some_and(|s| s.open && !s.tabs.is_empty())
}

pub(crate) fn has_any(cx: &App) -> bool {
    current(cx).is_some_and(|s| !s.tabs.is_empty())
}

pub(crate) fn count(cx: &App) -> usize {
    current(cx).map_or(0, |s| s.tabs.len())
}

pub(crate) fn is_expanded(cx: &App) -> bool {
    current(cx).is_some_and(|s| s.open && !s.tabs.is_empty() && s.expanded)
}

pub(crate) fn is_split(cx: &App) -> bool {
    current(cx).is_some_and(|s| s.valid_beside().is_some())
}

pub(crate) fn focused(cx: &App) -> bool {
    current(cx).is_some_and(|s| s.open && !s.tabs.is_empty() && s.focused)
}

pub(crate) fn running_hidden(cx: &App) -> bool {
    let Some(s) = current(cx).filter(|s| !s.open) else {
        return false;
    };
    s.tabs.iter().any(|t| t.read(cx).running(cx).is_some())
}

pub(super) fn leave(cx: &mut App) {
    let key = layout_key(cx);
    if let Some(strip) = own::<Layouts>(cx).terminals.get_mut(&key) {
        strip.focused = false;
    }
}

pub(super) fn open(doc: Doc, window: &mut Window, cx: &mut App) -> Option<Entity<DocTab>> {
    let kind = doc_kind(doc.kind(), cx)?;
    let key = layout_key(cx);
    let existing = current(cx).map_or(vec![], |s| s.tabs.clone());
    let found = existing
        .iter()
        .position(|t| kind.same(&t.read(cx).doc, &doc));
    let new_tab = found
        .is_none()
        .then(|| DocTab::new(doc.clone(), kind.clone(), panes::Open::Keep, cx));
    let strip = own::<Layouts>(cx).terminals.entry(key).or_default();
    let prev = (!strip.tabs.is_empty()).then_some(strip.shown);
    let pair = std::mem::take(&mut strip.pair_next);
    if let Some(tab) = new_tab {
        strip.tabs.push(tab);
        strip.shown = strip.tabs.len() - 1;
        if pair && let Some(prev) = prev.filter(|&p| p != strip.shown) {
            strip.beside = Some(prev);
        }
    } else if let Some(ix) = found {
        if strip.beside == Some(ix) {
            strip.beside = prev.filter(|&p| p != ix);
        }
        strip.shown = ix;
    }
    strip.open = true;
    let tab = strip.active()?.clone();
    if found.is_some() {
        tab.update(cx, |t, cx| t.set_doc(doc, kind, window, cx));
    }
    focus(window, cx);
    Some(tab)
}

pub(crate) fn show(window: &mut Window, cx: &mut App) {
    if !has_any(cx) {
        return;
    }
    let key = layout_key(cx);
    if let Some(strip) = own::<Layouts>(cx).terminals.get_mut(&key) {
        strip.open = true;
    }
    focus(window, cx);
}

pub(crate) fn show_at(ix: usize, window: &mut Window, cx: &mut App) {
    let key = layout_key(cx);
    if let Some(strip) = own::<Layouts>(cx).terminals.get_mut(&key)
        && ix < strip.tabs.len()
    {
        if strip.beside == Some(ix) {
            strip.beside = Some(strip.shown).filter(|&p| p != ix);
        }
        strip.shown = ix;
        strip.open = true;
    }
    focus(window, cx);
}

pub(crate) fn hide(window: &mut Window, cx: &mut App) {
    let key = layout_key(cx);
    if let Some(strip) = own::<Layouts>(cx).terminals.get_mut(&key) {
        strip.open = false;
        strip.focused = false;
    }
    super::save_current(cx);
    super::sync_chat_visibility(cx);
    super::focus_seen(window, cx);
    window.refresh();
}

pub(crate) fn toggle_expanded(window: &mut Window, cx: &mut App) {
    if !is_expanded(cx) {
        super::place::return_to_chat(window, cx);
    }
    let key = layout_key(cx);
    if let Some(strip) = own::<Layouts>(cx).terminals.get_mut(&key) {
        strip.expanded = !strip.expanded;
    }
    if !focus(window, cx) {
        super::save_current(cx);
        window.refresh();
    }
}

/// Gives the center back to what was opened in the panel under the strip.
pub(crate) fn shrink(cx: &mut App) {
    let key = layout_key(cx);
    if let Some(strip) = own::<Layouts>(cx).terminals.get_mut(&key) {
        strip.expanded = false;
    }
}

pub(crate) fn split_existing(window: &mut Window, cx: &mut App) {
    let key = layout_key(cx);
    if let Some(strip) = own::<Layouts>(cx).terminals.get_mut(&key)
        && strip.tabs.len() >= 2
    {
        strip.beside = Some((strip.shown + 1) % strip.tabs.len());
    }
    if !focus(window, cx) {
        super::save_current(cx);
        super::sync_chat_visibility(cx);
        window.refresh();
    }
}

pub(crate) fn unsplit(window: &mut Window, cx: &mut App) {
    let key = layout_key(cx);
    if let Some(strip) = own::<Layouts>(cx).terminals.get_mut(&key) {
        strip.beside = None;
        strip.pair_next = false;
    }
    if !focus(window, cx) {
        super::save_current(cx);
        super::sync_chat_visibility(cx);
        window.refresh();
    }
}

/// Whether the next terminal comes beside the one in sight.
pub(crate) fn pair_next(pair: bool, cx: &mut App) {
    let key = layout_key(cx);
    own::<Layouts>(cx)
        .terminals
        .entry(key)
        .or_default()
        .pair_next = pair;
}

pub(crate) fn click(ix: usize, cx: &mut App) {
    let key = layout_key(cx);
    let Some(strip) = own::<Layouts>(cx).terminals.get_mut(&key) else {
        return;
    };
    if ix >= strip.tabs.len() {
        return;
    }
    if strip.beside == Some(ix) {
        strip.beside = Some(strip.shown).filter(|&p| p != ix);
    }
    strip.shown = ix;
    strip.focused = true;
    let tab = strip.tabs[ix].clone();
    tab.update(cx, super::visit);
    let doc = tab.read(cx).doc.clone();
    Workspace::global(cx).update(cx, |w, cx| w.set_shown(Some(doc), cx));
}

pub(crate) fn focus(window: &mut Window, cx: &mut App) -> bool {
    let Some(tab) = active(cx) else {
        return false;
    };
    let key = layout_key(cx);
    if let Some(strip) = own::<Layouts>(cx).terminals.get_mut(&key) {
        strip.focused = true;
    }
    tab.update(cx, super::visit);
    let doc = tab.read(cx).doc.clone();
    Workspace::global(cx).update(cx, |w, cx| w.set_shown(Some(doc), cx));
    if !super::hooks::focus_blocked(cx) {
        window.focus(&tab.read(cx).focus_handle(cx), cx);
        tab.update(cx, |tab, cx| tab.take_focus(window, cx));
    }
    super::save_current(cx);
    super::sync_chat_visibility(cx);
    window.refresh();
    true
}

pub(super) fn find_cwd(cwd: &str, cx: &App) -> Option<usize> {
    current(cx)?.tabs.iter().position(|tab| {
        let tab = tab.read(cx);
        super::tabs::mine(tab, cx) && matches!(&tab.doc, Doc::Terminal { cwd: at, .. } if at == cwd)
    })
}

pub(super) fn select_panel_id(id: PanelId, window: &mut Window, cx: &mut App) -> bool {
    let Some(ix) = current(cx).and_then(|s| s.tabs.iter().position(|t| t.panel_id(cx) == id))
    else {
        return false;
    };
    show_at(ix, window, cx);
    true
}

/// Moves the shell in sight one place along the strip; false when the strip has no keyboard.
pub(super) fn shift(by: isize, window: &mut Window, cx: &mut App) -> bool {
    if !focused(cx) {
        return false;
    }
    let (tabs, at, _) = tabs(cx);
    let to = at.checked_add_signed(by).filter(|to| *to < tabs.len());
    if let Some(to) = to {
        move_to(&tabs[at], to, window, cx);
    }
    true
}

/// Puts a shell in the place `to` of the strip and shows it.
pub(crate) fn move_to(tab: &Entity<DocTab>, to: usize, window: &mut Window, cx: &mut App) {
    let Some(from) = tabs(cx).0.iter().position(|t| t == tab) else {
        return;
    };
    show_at(from, window, cx);
    let key = layout_key(cx);
    if let Some(strip) = own::<Layouts>(cx).terminals.get_mut(&key) {
        let beside = strip.valid_beside().map(|b| strip.tabs[b].clone());
        let tab = strip.tabs.remove(from);
        strip.tabs.insert(to, tab);
        strip.shown = to;
        strip.beside = beside.and_then(|b| strip.tabs.iter().position(|t| *t == b));
    }
    super::save_current(cx);
    window.refresh();
}

pub(crate) fn close_others(keep: &Entity<DocTab>, window: &mut Window, cx: &mut App) {
    let mut others = Vec::new();
    let mut blocked = None;
    for tab in tabs(cx).0.into_iter().filter(|t| t != keep) {
        if let Some(why) = tab.read(cx).close_blocked(cx) {
            blocked.get_or_insert(why);
        } else {
            others.push(tab.panel_id(cx));
        }
    }
    if let Some(why) = blocked {
        kernel::activity::say(format!("Cannot close tab: {why}"), true, cx);
    }
    panes::close_panels(others, window, cx);
}

pub(super) fn remove(tab: &Entity<DocTab>, window: &mut Window, cx: &mut App) -> bool {
    let mut found = None;
    for (key, strip) in own::<Layouts>(cx).terminals.iter_mut() {
        if let Some(at) = strip.tabs.iter().position(|t| t == tab) {
            strip.drop_at(at);
            found = Some(key.clone());
            break;
        }
    }
    let Some(key) = found else {
        return false;
    };
    let was_shown = Workspace::get(cx).shown() == Some(&tab.read(cx).doc);
    let was_focused = held::closed(tab, window, cx);
    super::persist_key(&key, cx);
    if key == layout_key(cx) {
        if was_shown && let Some(area) = super::current_area(cx) {
            panes::changed(&area, cx);
        }
        if was_focused {
            if is_open(cx) {
                focus(window, cx);
            } else {
                super::focus_seen(window, cx);
            }
        }
        super::sync_chat_visibility(cx);
        window.refresh();
    }
    true
}

pub(crate) fn terminal_below_in(cwd: Option<String>, w: &mut Window, cx: &mut App) {
    super::hooks::enter_session(w, cx);
    let Some(cwd) = super::hooks::shell_folder(cwd, cx) else {
        return;
    };
    super::area(w, cx);
    match find_cwd(&cwd, cx) {
        Some(ix) => show_at(ix, w, cx),
        None => super::hooks::open_below(cwd, w, cx),
    }
}

#[cfg(test)]
mod tests {
    use super::drop_indices;

    #[test]
    fn closing_the_shown_half_of_a_split_shows_its_neighbour_alone() {
        // Right half shown with a third tab after it.
        assert_eq!(drop_indices(3, 1, Some(0), 1), (0, None));
        // Left half shown with a non-adjacent neighbour.
        assert_eq!(drop_indices(3, 0, Some(2), 0), (1, None));
        // Right half shown with a middle unseen tab between them.
        assert_eq!(drop_indices(3, 2, Some(0), 2), (0, None));
        // Closing the unfocused neighbour ends the split and keeps the shown tab.
        assert_eq!(drop_indices(3, 1, Some(0), 0), (0, None));
        // Closing an unseen tab preserves the split and shifts indices.
        assert_eq!(drop_indices(3, 1, Some(0), 2), (1, Some(0)));
        assert_eq!(drop_indices(3, 2, Some(1), 0), (1, Some(0)));
        // Unsplit closes step to the next tab, or back from the end.
        assert_eq!(drop_indices(3, 1, None, 1), (1, None));
        assert_eq!(drop_indices(3, 2, None, 2), (1, None));
        assert_eq!(drop_indices(1, 0, None, 0), (0, None));
    }
}
