//! The Changes tool: the working tree's changes, or the branch's since it left a base branch.

use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;

use detached_core::api;
use detached_core::state::AppState;
use detached_core::types::{CompareBase, FileChange};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    App, AppContext, ClickEvent, Context, Entity, FocusHandle, FontWeight, Global,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, Role, ScrollStrategy,
    SharedString, StatefulInteractiveElement, Styled, Subscription, UniformListScrollHandle,
    Window, div, prelude::FluentBuilder, px, uniform_list,
};

use super::api::{DiffDoc, Location, Side, show_companion_diff};
use crate::ui::suggest::Commit;
use crate::ui::{self, Icon, Suggest, space, text, theme};
use crate::util::{Status, base_name, dir_name, status_of};
use crate::ui::key_hints::HintClick;
use kernel::doc::Doc;
use kernel::invalidate;
use kernel::repo::Repo;
use kernel::resource::{self, Interest, On, Policy, Resource};
use kernel::workspace::{Event, Workspace};

/// Around the tool; Show Diff takes the selected change while focus is inside.
const CONTEXT: &str = "Changes";

/// The change last selected in Changes and its repo; it outlives the tool.
struct Selected(String, FileChange);

impl Global for Selected {}

type Compared = (CompareBase, Vec<FileChange>);

enum Row {
    Group {
        title: String,
        count: usize,
        open: bool,
    },
    File(FileChange),
}

pub struct Changes {
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    base: Entity<Suggest>,
    /// Group titles collapsed.
    collapsed: HashSet<String>,
    /// In Compare, the current repo and its base.
    key: Option<(String, String)>,
    compare: Option<(Interest<Compared>, Subscription)>,
    /// The compare before, of the same repo, shown until the current one loads.
    prev: Option<Entity<Resource<Compared>>>,
    _subscriptions: Vec<Subscription>,
}

impl Changes {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let workspace = Workspace::global(cx);
        let base = cx.new(|cx| Suggest::new(branch_names, window, cx));
        let subscriptions = vec![
            cx.observe_in(&workspace, window, |this, _, window, cx| {
                this.sync(window, cx);
                cx.notify();
            }),
            cx.subscribe_in(&workspace, window, |this, _, _: &Event, window, cx| {
                this.sync(window, cx);
                cx.notify();
            }),
            // Only in Compare: the field also commits when Local hides it.
            cx.subscribe(&base, |_, _, Commit(base), cx| {
                let Some(repo) = Workspace::get(cx).current().map(String::from) else {
                    return;
                };
                Repo::update(cx, &repo, |r, cx| {
                    if let Some(b) = &mut r.compare {
                        *b = base.trim().to_string();
                        cx.notify();
                    }
                });
            }),
        ];
        let mut this = Changes {
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            base,
            collapsed: HashSet::new(),
            key: None,
            compare: None,
            prev: None,
            _subscriptions: subscriptions,
        };
        this.sync(window, cx);
        this
    }

    /// Starts a compare when the current repo or its base changed.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = Repo::current(cx).and_then(|r| Some((r.path.clone(), r.compare.clone()?)));
        if key == self.key {
            return;
        }
        let same = key
            .as_ref()
            .zip(self.key.as_ref())
            .is_some_and(|(a, b)| a.0 == b.0);
        let prev = self
            .compare
            .take()
            .filter(|(c, _)| same && c.loaded(cx).is_some());
        self.prev = prev.map(|(c, _)| c.resource().clone());
        self.key = key;
        if let Some((repo, base)) = self.key.clone() {
            self.base.update(cx, |b, cx| b.set_value(&base, window, cx));
            Repo::update(cx, &repo, |r, cx| r.load_branch_names(cx));
            let compare = compared(cx, &repo, &base);
            let landed = cx.observe_in(&compare, window, |this, _, window, cx| {
                this.show_placeholder(window, cx);
                cx.notify();
            });
            self.compare = Some((Interest::new(compare, cx), landed));
        }
        self.show_placeholder(window, cx);
    }

    fn show_placeholder(&self, window: &mut Window, cx: &mut App) {
        let base = self.done(cx).map(|(info, _)| info.base.clone());
        let base = base.unwrap_or_else(|| "default branch".into());
        self.base
            .update(cx, |b, cx| b.set_placeholder(&base, window, cx));
    }

    /// In Compare, the current compare once it loaded, else the one before.
    fn shown<'a>(&self, cx: &'a App) -> Option<&'a Resource<Compared>> {
        let current = self.compare.as_ref()?.0.loaded(cx);
        current.or_else(|| Some(self.prev.as_ref()?.read(cx)))
    }

    fn done<'a>(&self, cx: &'a App) -> Option<&'a Compared> {
        let shown = self.shown(cx)?;
        shown.value.as_ref().filter(|_| shown.error.is_none())
    }

    fn rows(&self, cx: &App) -> Vec<Row> {
        let groups = match (&self.key, Repo::current(cx)) {
            (Some(_), _) => self.done(cx).map_or(vec![], |(info, changes)| {
                vec![(format!("Changes since {}", info.base), changes.clone())]
            }),
            (None, Some(repo)) => group_changes(repo.status().map_or(&[], |st| &st.changes)),
            (None, None) => vec![],
        };
        let groups = groups.into_iter().filter(|g| !g.1.is_empty());
        groups
            .flat_map(|(title, items)| {
                let open = !self.collapsed.contains(&title);
                let count = items.len();
                let files = open.then_some(items).into_iter().flatten();
                std::iter::once(Row::Group { title, count, open }).chain(files.map(Row::File))
            })
            .collect()
    }

    /// The shown diff's file when it is of the current repo, else the one last selected here.
    fn selected(&self, cx: &App) -> Option<String> {
        let w = Workspace::get(cx);
        let current = w.current()?;
        if let Some(Doc::Diff(d)) = w.shown()
            && d.repo == current
        {
            return Some(d.path.clone());
        }
        let sel = cx.try_global::<Selected>()?;
        (sel.0 == current).then(|| sel.1.path.clone())
    }

    /// Selects `c` and shows its diff against HEAD, or the merge base in Compare.
    fn select(&mut self, c: FileChange, focus: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(repo) = Workspace::get(cx).current().map(String::from) else {
            return;
        };
        let left = self.done(cx).map_or(Side::Head, |(info, _)| Side::Rev {
            rev: info.merge_base.clone(),
        });
        cx.set_global(Selected(repo.clone(), c.clone()));
        let doc = DiffDoc {
            repo,
            path: c.path,
            orig_path: c.orig_path,
            left,
            right: Side::Worktree,
        };
        show_companion_diff(doc, focus, w, cx);
        cx.notify();
    }

    fn key_down(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let rows = self.rows(cx);
        let files: Vec<(usize, &FileChange)> = rows
            .iter()
            .enumerate()
            .filter_map(|(i, r)| match r {
                Row::File(c) => Some((i, c)),
                Row::Group { .. } => None,
            })
            .collect();
        let selected = self.selected(cx);
        let at = files
            .iter()
            .position(|f| Some(&f.1.path) == selected.as_ref());
        let k = &e.keystroke;
        match k.key.as_str() {
            "space" if !k.modifiers.control && !k.modifiers.alt && !k.modifiers.platform => {
                let Some(i) = at else { return };
                let ws = Workspace::get(cx);
                let Some(repo) = ws.current().map(String::from) else {
                    return;
                };
                let repo_name = ws.name_of(&repo).to_string();
                let left = self.done(cx).map_or(Side::Head, |(info, _)| Side::Rev {
                    rev: info.merge_base.clone(),
                });
                let items: Vec<_> = files
                    .iter()
                    .map(|(_, c)| crate::shell::popups::QuickLookItem::Diff {
                        doc: DiffDoc {
                            repo: repo.clone(),
                            path: c.path.clone(),
                            orig_path: c.orig_path.clone(),
                            left: left.clone(),
                            right: Side::Worktree,
                        },
                        repo_name: repo_name.clone(),
                        status: Some(status_of(c)),
                    })
                    .collect();
                let targets: Vec<(usize, FileChange)> =
                    files.iter().map(|&(row, c)| (row, c.clone())).collect();
                let weak = cx.weak_entity();
                let on_select: Rc<dyn Fn(usize, &mut Window, &mut App)> =
                    Rc::new(move |next, w, cx| {
                        if let Some((row, change)) = targets.get(next).cloned() {
                            weak.update(cx, |this, cx| {
                                this.select(change, false, w, cx);
                                this.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
                            })
                            .ok();
                        }
                    });
                crate::shell::popups::open_quick_look(items, i, Some(on_select), w, cx);
            }
            "down" if k.modifiers.secondary(cx) => {
                let repo = Workspace::get(cx).current().map(String::from);
                if let (Some(repo), Some(i)) = (repo, at) {
                    let loc = Location {
                        repo,
                        rev: None,
                        path: files[i].1.path.clone(),
                        line: None,
                        doc: None,
                    };
                    kernel::nav::visit(cx, &loc);
                    crate::dock::open_companion(loc.into(), false, w, cx);
                }
            }
            "down" | "up" if !files.is_empty() => {
                let step = if k.key == "down" { 1 } else { -1 };
                let next = at.map_or(0, |i| i as isize + step);
                let (row, c) = files[next.clamp(0, files.len() as isize - 1) as usize];
                self.select(c.clone(), false, w, cx);
                self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
            }
            "enter" => match at {
                Some(i) => self.select(files[i].1.clone(), true, w, cx),
                None => return,
            },
            _ => return,
        }
        cx.stop_propagation();
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let repo = Workspace::get(cx).current().map(String::from);
        let mode = repo.map(|repo| {
            let options = [
                (false, "Local", None),
                (
                    true,
                    "Compare",
                    Some("Changes since this branch left a base branch, like a merge request"),
                ),
            ];
            let set = move |on: bool, _: &mut Window, cx: &mut App| {
                Repo::update(cx, &repo, |r, cx| {
                    r.compare = on.then(|| r.compare.take().unwrap_or_default());
                    cx.notify();
                });
            };
            ui::segmented_tips("changes.mode", &options, self.key.is_some(), set, cx)
        });
        let refresh = |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            if let Some(repo) = Workspace::get(cx).current().map(String::from) {
                invalidate::status(cx, &repo).detach();
            }
        };
        ui::band(div(), cx)
            .flex()
            .flex_none()
            .items_center()
            .gap(space::XS)
            .h(px(44.))
            .px(space::LG)
            .child(
                div()
                    .flex_1()
                    .text_size(text::TITLE)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Changes"),
            )
            .children(mode)
            .child(
                ui::icon_button("changes.refresh", Icon::Refresh, cx)
                    .tooltip(|window, cx| Tooltip::new("Refresh").build(window, cx))
                    .on_hint_click(refresh)
                    .test_support(),
            )
    }

    fn base_row(&self, cx: &App) -> impl IntoElement + use<> {
        let t = theme(cx);
        let ab = self.done(cx).map(|(info, _)| {
            let ab: SharedString = format!("↑{} ↓{}", info.ahead, info.behind).into();
            let tip: SharedString =
                format!("Commits on this branch / on {} since they split", info.base).into();
            div()
                .id("changes.ab")
                .test_support()
                .aria_label(ab.clone())
                .flex_none()
                .whitespace_nowrap()
                .text_color(t.muted)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .child(ab)
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::SM)
            .px(space::LG)
            .pb(space::MD)
            .text_size(text::SMALL)
            .child(div().text_color(t.muted).child("with"))
            .child(
                div()
                    .id("changes.base")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .child(self.base.clone()),
            )
            .children(ab)
    }

    fn group_row(
        &self,
        i: usize,
        title: &str,
        count: usize,
        open: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let t = theme(cx);
        let count = format!("{count} {}", if count == 1 { "file" } else { "files" });
        let key = title.to_string();
        let toggle = cx.listener(move |this, _, _, cx| {
            if !this.collapsed.remove(&key) {
                this.collapsed.insert(key.clone());
            }
            cx.notify();
        });
        div()
            .id(("changes.group", i))
            .test_support()
            .role(Role::Button)
            .aria_label(title.to_string())
            .aria_description(count.clone())
            .aria_expanded(open)
            .flex()
            .items_center()
            .gap(space::XS)
            .w_full()
            .h(ui::theme::control::HEIGHT)
            .px(space::SM)
            .text_size(text::LABEL)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.muted)
            .cursor_pointer()
            .hover(|s| s.text_color(t.fg))
            .on_hint_click(toggle)
            .child(if open { Icon::Down } else { Icon::Chevron }.size(px(12.)))
            .child(title.to_uppercase())
            .child(div().font_weight(FontWeight::NORMAL).child(count))
            .into_any_element()
    }

    fn file_row(
        &self,
        i: usize,
        c: &FileChange,
        on: bool,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let t = theme(cx);
        let st = status_of(c);
        let name = base_name(&c.path).to_string();
        let tip: SharedString = match &c.orig_path {
            Some(orig) => format!("{orig} → {}", c.path),
            None => c.path.clone(),
        }
        .into();
        let change = c.clone();
        ui::list_row(("changes.row", i), on, focused, cx)
            .test_support()
            .role(Role::ListItem)
            .aria_label(name.clone())
            .aria_description(format!("{st:?}").to_lowercase())
            .aria_selected(on)
            .w_full()
            .h(ui::theme::control::HEIGHT)
            .pl(space::LG)
            .pr(space::MD)
            .whitespace_nowrap()
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_hint_click(cx.listener(move |this, e: &ClickEvent, w, cx| {
                this.select(change.clone(), e.click_count() > 1, w, cx);
            }))
            .child(ui::status(st, cx))
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::MEDIUM)
                    .when(st == Status::Deleted, |d| {
                        d.line_through().text_color(t.muted)
                    })
                    .when(st == Status::Conflict, |d| d.text_color(t.conflict))
                    .child(name),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(text::SMALL)
                    .text_color(t.muted)
                    .child(dir_name(&c.path).to_string()),
            )
            .into_any_element()
    }
}

impl Render for Changes {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let rows = self.rows(cx);
        let current = Workspace::get(cx).current();
        let note = |text: String, error: bool| {
            let text: SharedString = text.into();
            div()
                .id("changes.empty")
                .test_support()
                .aria_label(text.clone())
                .px(space::XL)
                .py(space::LG)
                .text_color(if error { t.error } else { t.muted })
                .child(text)
                .into_any_element()
        };
        let status = Repo::current(cx).and_then(|r| r.status.as_ref());
        let failed = self.shown(cx).and_then(|c| c.error.clone());
        let body = match (current, status, failed) {
            (None, ..) => note("No repository".into(), false),
            (_, Some(Err(e)), _) => note(e.clone(), true),
            (_, _, Some(e)) => note(e, true),
            _ if rows.is_empty() => {
                let text = match (&self.key, self.done(cx)) {
                    (None, _) => "No local changes".into(),
                    (_, Some((info, _))) => format!("No changes since {}", info.base),
                    _ => "Comparing…".into(),
                };
                note(text, false)
            }
            _ => {
                let selected = self.selected(cx);
                let focused = self.focus.contains_focused(window, cx);
                let rows = Rc::new(rows);
                let n = rows.len();
                let list = uniform_list(
                    "changes.list",
                    n,
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        let row = |i: usize, cx: &mut Context<Self>| match &rows[i] {
                            Row::Group { title, count, open } => {
                                this.group_row(i, title, *count, *open, cx)
                            }
                            Row::File(c) => {
                                let on = selected.as_ref() == Some(&c.path);
                                this.file_row(i, c, on, focused, cx)
                            }
                        };
                        range.map(|i| row(i, cx)).collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll)
                .size_full()
                .px(space::SM);
                div()
                    .id("changes.rows")
                    .test_support()
                    .track_focus(&self.focus)
                    .flex_1()
                    .min_h_0()
                    .on_key_down(cx.listener(Self::key_down))
                    .child(list)
                    .into_any_element()
            }
        };
        div()
            .id("changes")
            .key_context(CONTEXT)
            .flex()
            .flex_col()
            .size_full()
            .pb(space::SM)
            .child(self.header(cx))
            .when(self.key.is_some(), |d| d.child(self.base_row(cx)))
            .child(body)
    }
}

/// The current repo's branch names loaded so far, for a ref field's suggestions.
pub(super) fn branch_names(cx: &App) -> Vec<SharedString> {
    let names = Repo::current(cx).and_then(|r| r.branch_names.as_ref());
    names
        .into_iter()
        .flatten()
        .map(|n| n.clone().into())
        .collect()
}

/// Show Diff's first case: the selected change against HEAD, when focus is in Changes or no file
/// is shown.
pub(super) fn selected_diff(window: &Window, cx: &App) -> Option<(DiffDoc, bool)> {
    let Selected(repo, c) = cx.try_global::<Selected>()?;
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

/// `repo`'s changes since it left `base`, reloaded with its status.
fn compared(cx: &mut App, repo: &str, base: &str) -> Entity<Resource<Compared>> {
    let (r, b) = (repo.to_string(), base.to_string());
    let policy = Policy {
        fresh_for: None,
        poll: None,
    };
    resource::get(cx, format!("changes\0{repo}\0{base}"), || {
        let load = move |cx: &App| {
            let (core, repo, base) = (kernel::core(cx).clone(), r.clone(), b.clone());
            move || compare(&core, &repo, &base)
        };
        Resource::new(policy, load).on(On::Status(repo.into()))
    })
}

fn compare(core: &AppState, repo: &str, base: &str) -> detached_core::error::Result<Compared> {
    let info = api::compare_base(core, repo, Some(base).filter(|b| !b.is_empty()))?;
    let from = Side::Rev {
        rev: info.merge_base.clone(),
    };
    let mut changes = api::list_changes(core, repo, &from, &Side::Worktree)?;
    sort(&mut changes);
    Ok((info, changes))
}

/// Case-insensitive first, as localeCompare orders paths.
fn sort(changes: &mut [FileChange]) {
    changes.sort_by_cached_key(|c| (c.path.to_lowercase(), c.path.clone()));
}

/// Conflicts, then the other changes, then untracked files, each sorted; empty groups dropped.
fn group_changes(changes: &[FileChange]) -> Vec<(String, Vec<FileChange>)> {
    let mut sorted = changes.to_vec();
    sort(&mut sorted);
    let (conflicts, rest): (Vec<_>, Vec<_>) = sorted.into_iter().partition(|c| c.conflicted);
    let (untracked, changed): (Vec<_>, Vec<_>) = rest.into_iter().partition(|c| c.index == '?');
    let groups = [
        ("Conflicts", conflicts),
        ("Changes", changed),
        ("Unversioned Files", untracked),
    ];
    groups
        .into_iter()
        .filter(|g| !g.1.is_empty())
        .map(|(title, items)| (title.to_string(), items))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(path: &str, index: char, worktree: char, conflicted: bool) -> FileChange {
        FileChange {
            path: path.into(),
            orig_path: None,
            index,
            worktree,
            conflicted,
        }
    }

    #[test]
    fn groups_conflicts_changes_and_unversioned_files() {
        let g = group_changes(&[
            change("b", '.', 'M', false),
            change("u", '?', '?', false),
            change("c", 'U', 'U', true),
            change("a", 'A', '.', false),
        ]);
        let g: Vec<_> = g
            .iter()
            .map(|(t, items)| (t.as_str(), items.iter().map(|c| c.path.as_str()).collect()))
            .collect();
        let want: Vec<(&str, Vec<&str>)> = vec![
            ("Conflicts", vec!["c"]),
            ("Changes", vec!["a", "b"]),
            ("Unversioned Files", vec!["u"]),
        ];
        assert_eq!(g, want);
    }

    #[test]
    fn sorts_paths_ignoring_case_first() {
        let mut cs =
            ["src/b", "README.md", "notes.txt", "Src/a"].map(|p| change(p, 'M', '.', false));
        sort(&mut cs);
        let paths: Vec<_> = cs.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(paths, ["notes.txt", "README.md", "Src/a", "src/b"]);
    }
}
