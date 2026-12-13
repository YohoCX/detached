//! The Changes tool: the working tree's changes, or the branch's since it left a base branch.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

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
use crate::repos::status::{CheckoutStatus, listing_note};
use crate::ui::key_hints::HintClick;
use crate::ui::suggest::Commit;
use crate::ui::{self, Icon, Suggest, space, text, theme};
use crate::util::{base_name, status_of};
use kernel::calls::ScopeId;
use kernel::doc::Doc;
use kernel::invalidate;
use kernel::repo::Repo;
use kernel::resource::{self, Interest, On, Policy, Resource};
use kernel::workspace::{Event, Workspace};

/// Around the tool; Show Diff takes the selected change while focus is inside.
const CONTEXT: &str = "Changes";

/// The change last selected in Changes and its repo; it outlives the tool.
#[derive(Default)]
struct Selected(HashMap<ScopeId, (String, FileChange)>);

impl Global for Selected {}

pub(crate) type Compared = (CompareBase, Vec<FileChange>);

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
    key: Option<(ScopeId, String, String)>,
    compare: Option<(Interest<Compared>, Subscription)>,
    /// The compare before, of the same repo, shown until the current one loads.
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
            _subscriptions: subscriptions,
        };
        this.sync(window, cx);
        this
    }

    /// Starts a compare when the current repo or its base changed.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let scope = Workspace::get(cx).scope().id().clone();
        let key = Repo::current(cx).and_then(|r| Some((scope, r.path.clone(), r.compare.clone()?)));
        if key == self.key {
            return;
        }
        self.compare = None;
        self.key = key;
        if let Some((_, repo, base)) = self.key.clone() {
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

    fn shown<'a>(&self, cx: &'a App) -> Option<&'a Resource<Compared>> {
        let current = &self.compare.as_ref()?.0;
        if !Workspace::get(cx).scope().is_connected() && current.read(cx).value.is_some() {
            return Some(current.read(cx));
        }
        current.loaded(cx)
    }

    fn done<'a>(&self, cx: &'a App) -> Option<&'a Compared> {
        let shown = self.shown(cx)?;
        shown
            .value
            .as_ref()
            .filter(|_| shown.error.is_none() || !Workspace::get(cx).scope().is_connected())
    }

    fn rows(&self, cx: &App) -> Vec<Row> {
        let groups = match (&self.key, Repo::current(cx)) {
            (Some(_), _) => self.done(cx).map_or(vec![], |(info, changes)| {
                vec![(format!("Changes since {}", info.base), changes.clone())]
            }),
            (None, Some(repo)) => repo
                .status()
                .map(|s| group_changes(&s.changes))
                .unwrap_or_default(),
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

    fn status_note(&self, cx: &App) -> Option<(String, bool)> {
        let w = Workspace::get(cx);
        let Some(path) = w.current() else {
            return Some((listing_note(cx).unwrap_or("No repository").into(), false));
        };
        let offline = |empty: Option<bool>| {
            let text = match empty {
                Some(true) => "Host offline · No changes at last check",
                Some(false) => "Host offline · Showing last known changes",
                None => "Status unavailable · Host offline",
            };
            Some((text.into(), empty.is_none()))
        };
        if let Some((compare, _)) = &self.compare {
            let done = self.done(cx);
            if !w.scope().is_connected() {
                return offline(done.map(|(_, files)| files.is_empty()));
            }
            if compare.read(cx).loading() {
                let base = self
                    .key
                    .as_ref()
                    .map(|(_, _, base)| base.as_str())
                    .filter(|base| !base.is_empty())
                    .unwrap_or("default branch");
                return Some((format!("Comparing with {base}…"), false));
            }
            if let Some(error) = &compare.read(cx).error {
                return Some((error.clone(), true));
            }
            return match done {
                Some((base, files)) if files.is_empty() => {
                    Some((format!("No changes since {}", base.base), false))
                }
                Some(_) => None,
                None => Some(("Comparing…".into(), false)),
            };
        }
        match CheckoutStatus::read(path, cx) {
            CheckoutStatus::Loading => Some(("Loading status…".into(), false)),
            CheckoutStatus::Failed(e) => Some((format!("Status unavailable · {e}"), true)),
            CheckoutStatus::Offline(s) => offline(s.map(|s| s.changes.is_empty())),
            CheckoutStatus::Checked(s) if s.changes.is_empty() => {
                Some(("No local changes".into(), false))
            }
            CheckoutStatus::Checked(_) => None,
        }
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
        let (repo, change) = cx.try_global::<Selected>()?.0.get(w.scope().id())?;
        (repo == current).then(|| change.path.clone())
    }

    /// Selects `c` and shows its diff against HEAD, or the merge base in Compare.
    fn select(&mut self, c: FileChange, focus: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(repo) = Workspace::get(cx).current().map(String::from) else {
            return;
        };
        let compared = self.done(cx);
        if self.key.is_some() && compared.is_none() {
            return;
        }
        let left = compared.map_or(Side::Head, |(info, _)| Side::Rev {
            rev: info.merge_base.clone(),
        });
        let scope = Workspace::get(cx).scope().id().clone();
        cx.default_global::<Selected>()
            .0
            .insert(scope, (repo.clone(), c.clone()));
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
                let compared = self.done(cx);
                if self.key.is_some() && compared.is_none() {
                    return;
                }
                let left = compared.map_or(Side::Head, |(info, _)| Side::Rev {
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
                let on_select: crate::shell::popups::OnSelect = Rc::new(move |next, w, cx| {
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
        let refresh = cx.listener(|this, _: &ClickEvent, _, cx| {
            if let Some((compare, _)) = &this.compare {
                compare.refresh(cx);
            } else {
                let w = Workspace::get(cx);
                if let Some(repo) = w.current().map(String::from) {
                    let scope = w.scope().id().clone();
                    invalidate::status_in(cx, &scope, &repo).detach();
                }
            }
        });
        ui::band(div(), cx)
            .flex()
            .flex_none()
            .items_center()
            .gap(space::XS)
            .h(theme::scale(px(44.)))
            .px(space::LG)
            .child(
                div()
                    .flex_1()
                    .text_size(text::title())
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
            .text_size(text::small())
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
        let tip: SharedString = title.to_string().into();
        div()
            .id(("changes.group", i))
            .test_support()
            .role(Role::Button)
            .aria_label(title.to_string())
            .aria_description(count.clone())
            .aria_expanded(open)
            .flex()
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .gap(space::XS)
            .w_full()
            .h(ui::theme::control::height())
            .px(space::SM)
            .text_size(text::label())
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.muted)
            .cursor_pointer()
            .hover(|s| s.text_color(t.fg))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_hint_click(toggle)
            .child(if open { Icon::Down } else { Icon::Chevron }.size(px(12.)))
            .child(
                div()
                    .id(("changes.group.title", i))
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(title.to_uppercase()),
            )
            .child(
                div()
                    .id(("changes.group.count", i))
                    .test_support()
                    .flex_none()
                    .whitespace_nowrap()
                    .font_weight(FontWeight::NORMAL)
                    .child(count),
            )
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
        let st = status_of(c);
        let name = base_name(&c.path).to_string();
        let tip = ui::change_tip(&c.path, c.orig_path.as_deref());
        let menu_doc = Workspace::get(cx).current().map(|repo| {
            let left = self.done(cx).map_or(Side::Head, |(info, _)| Side::Rev {
                rev: info.merge_base.clone(),
            });
            DiffDoc {
                repo: repo.to_owned(),
                path: c.path.clone(),
                orig_path: c.orig_path.clone(),
                left,
                right: Side::Worktree,
            }
        });
        let change = c.clone();
        ui::list_row(("changes.row", i), on, focused, cx)
            .test_support()
            .role(Role::ListItem)
            .aria_label(name)
            .aria_description(format!("{st:?}").to_lowercase())
            .aria_selected(on)
            .w_full()
            .h(ui::theme::control::height())
            .pl(space::LG)
            .pr(space::MD)
            .whitespace_nowrap()
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_aux_click(move |e, w, cx| {
                if e.is_secondary()
                    && let Some(doc) = &menu_doc
                {
                    ui::menu::change_menu(doc.clone(), st).show(e.position(), w, cx);
                }
            })
            .on_hint_click(cx.listener(move |this, e: &ClickEvent, w, cx| {
                this.select(change.clone(), e.click_count() > 1, w, cx);
            }))
            .child(ui::status(st, cx))
            .child(ui::change_label(&c.path, c.orig_path.as_deref(), st, cx))
            .into_any_element()
    }
}

impl Render for Changes {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let rows = self.rows(cx);
        let note = self.status_note(cx).map(|(text, error)| {
            let text: SharedString = text.into();
            div()
                .id(if rows.is_empty() {
                    "changes.empty"
                } else {
                    "changes.status"
                })
                .test_support()
                .aria_label(text.clone())
                .flex_none()
                .px(space::XL)
                .py(space::LG)
                .text_color(if error { t.error } else { t.muted })
                .child(text)
        });
        let body = (!rows.is_empty()).then(|| {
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
        });
        div()
            .id("changes")
            .key_context(CONTEXT)
            .flex()
            .flex_col()
            .size_full()
            .pb(space::SM)
            .child(self.header(cx))
            .when(self.key.is_some(), |d| d.child(self.base_row(cx)))
            .children(note)
            .children(body)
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
