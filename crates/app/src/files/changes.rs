//! The Changes tool: the working tree's changes, or the branch's since it left a base branch.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use detached_core::types::{CompareBase, FileChange};
use gpui_kit::base::{ElementExt, TestSupportExt, TestTextExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    App, AppContext, ClickEvent, Context, Entity, FocusHandle, FontWeight, Global,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, Role, ScrollStrategy,
    SharedString, StatefulInteractiveElement, Styled, Subscription, UniformListScrollHandle,
    Window, div, prelude::FluentBuilder, uniform_list,
};

use super::api::{DiffDoc, Location, Side, show_companion_diff};
use crate::repos::status::{CheckoutStatus, listing_note};
use crate::util::{base_name, status_of};
use kernel::calls::ScopeId;
use kernel::doc::Doc;
use kernel::invalidate;
use kernel::repo::Repo;
use kernel::resource::{self, Interest, On, Policy, Resource};
use kernel::workspace::{Event, Workspace};
use ui::key_hints::HintClick;
use ui::suggest::Commit;
use ui::{self, Icon, Suggest, space, text, theme};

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
    File {
        repo: String,
        change: FileChange,
    },
}

pub struct Changes {
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    base: Entity<Suggest>,
    repo_scope: crate::repos::RepoScope,
    narrow: bool,
    /// Group titles collapsed.
    collapsed: HashSet<String>,
    /// In Compare, the current repo and its base.
    key: Option<(ScopeId, String, String)>,
    compare: Option<(Interest<Compared>, Subscription)>,
    /// The compare before, of the same repo, shown until the current one loads.
    _subscriptions: Vec<Subscription>,
}

/// Opens Changes in Compare mode pinned to `repo` without changing `Workspace::current()`.
pub fn open_compare_for(repo: String, window: &mut Window, cx: &mut App) {
    Repo::update(cx, &repo, |r, cx| {
        r.compare.get_or_insert_default();
        cx.notify();
    });
    if let Some(view) = crate::dock::open_view::<Changes>("changes", window, cx) {
        view.update(cx, |changes, cx| changes.pin_repo(repo, window, cx));
    }
}

impl Changes {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let workspace = Workspace::global(cx);
        let this = cx.weak_entity();
        let base = cx.new(|cx| {
            Suggest::new(
                move |cx| {
                    let repo = this.upgrade().and_then(|c| c.read(cx).picked_repo(cx));
                    branch_names(repo.as_deref(), cx)
                },
                window,
                cx,
            )
        });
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
            cx.subscribe(&base, |this, _, Commit(base), cx| {
                let Some(repo) = this.picked_repo(cx) else {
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
            repo_scope: crate::repos::RepoScope::Follow,
            narrow: false,
            collapsed: HashSet::new(),
            key: None,
            compare: None,
            _subscriptions: subscriptions,
        };
        this.sync(window, cx);
        this
    }

    pub fn picked_repo(&self, cx: &App) -> Option<String> {
        let w = Workspace::get(cx);
        match &self.repo_scope {
            crate::repos::RepoScope::All => match w.session_repos() {
                [only] => Some(only.path.clone()),
                _ => None,
            },
            scope => scope.resolve(w).map(String::from),
        }
    }

    fn is_all(&self, cx: &App) -> bool {
        self.repo_scope.is_all() && Workspace::get(cx).session_repos().len() >= 2
    }

    pub(crate) fn pin_repo(&mut self, repo: String, window: &mut Window, cx: &mut Context<Self>) {
        self.repo_scope = crate::repos::RepoScope::Pinned(repo);
        self.sync(window, cx);
        cx.notify();
    }

    /// Starts a compare when the picked repo or its base changed.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let scope = Workspace::get(cx).scope().id().clone();
        let key = self.picked_repo(cx).and_then(|path| {
            let r = Repo::get(cx, &path)?;
            Some((scope, r.path.clone(), r.compare.clone()?))
        });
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
        if let Some((_, repo, _)) = &self.key {
            return self.done(cx).map_or(vec![], |(_, changes)| {
                changes
                    .iter()
                    .map(|c| Row::File {
                        repo: repo.clone(),
                        change: c.clone(),
                    })
                    .collect()
            });
        }
        let groups = match (self.is_all(cx), self.picked_repo(cx)) {
            (true, _) => {
                let items = Workspace::get(cx)
                    .session_repos()
                    .iter()
                    .flat_map(|r| {
                        Repo::get(cx, &r.path)
                            .and_then(Repo::status)
                            .into_iter()
                            .flat_map(move |s| {
                                s.changes.iter().map(move |c| (r.path.clone(), c.clone()))
                            })
                    })
                    .collect();
                group_changes(items)
            }
            (false, Some(path)) => Repo::get(cx, &path)
                .and_then(Repo::status)
                .map(|s| {
                    group_changes(
                        s.changes
                            .iter()
                            .map(|c| (path.clone(), c.clone()))
                            .collect(),
                    )
                })
                .unwrap_or_default(),
            (false, None) => vec![],
        };
        let groups = groups.into_iter().filter(|g| !g.1.is_empty());
        groups
            .flat_map(|(title, items)| {
                let open = !self.collapsed.contains(&title);
                let count = items.len();
                let files = open.then_some(items).into_iter().flatten();
                std::iter::once(Row::Group { title, count, open })
                    .chain(files.map(|(repo, change)| Row::File { repo, change }))
            })
            .collect()
    }

    fn status_note(&self, cx: &App) -> Option<(String, bool)> {
        let w = Workspace::get(cx);
        if w.session_repos().is_empty() {
            return Some((listing_note(cx).unwrap_or("No repository").into(), false));
        }
        let offline = |empty: Option<bool>| {
            let text = match empty {
                Some(true) => "Host offline · No changes at last check",
                Some(false) => "Host offline · Showing last known changes",
                None => "Status unavailable · Host offline",
            };
            Some((text.into(), empty.is_none()))
        };
        if !self.is_all(cx) {
            let Some(path) = self.picked_repo(cx) else {
                return Some((listing_note(cx).unwrap_or("No repository").into(), false));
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
            return match CheckoutStatus::read(&path, cx) {
                CheckoutStatus::Loading => Some(("Loading status…".into(), false)),
                CheckoutStatus::Failed(e) => Some((format!("Status unavailable · {e}"), true)),
                CheckoutStatus::Offline(s) => offline(s.map(|s| s.changes.is_empty())),
                CheckoutStatus::Checked(s) if s.changes.is_empty() => {
                    Some(("No local changes".into(), false))
                }
                CheckoutStatus::Checked(_) => None,
            };
        }
        let (mut loading, mut failed, mut any_known, mut any_changes) = (false, None, false, false);
        for r in w.session_repos() {
            match CheckoutStatus::read(&r.path, cx) {
                CheckoutStatus::Checked(s) => {
                    any_known = true;
                    any_changes |= !s.changes.is_empty();
                }
                CheckoutStatus::Offline(Some(s)) => {
                    any_known = true;
                    any_changes |= !s.changes.is_empty();
                }
                CheckoutStatus::Offline(None) => {}
                CheckoutStatus::Loading => loading = true,
                CheckoutStatus::Failed(e) => {
                    failed.get_or_insert(e);
                }
            }
        }
        if !w.scope().is_connected() {
            return offline(any_known.then_some(!any_changes));
        }
        if any_changes {
            None
        } else if loading {
            Some(("Loading status…".into(), false))
        } else if let Some(e) = failed {
            Some((format!("Status unavailable · {e}"), true))
        } else {
            Some(("No local changes".into(), false))
        }
    }

    /// The shown diff's file when it is in this view's scope, else the one last selected here.
    fn selected(&self, cx: &App) -> Option<(String, String)> {
        let w = Workspace::get(cx);
        let active = self.repo_scope.repos(w);
        if let Some(Doc::Diff(d)) = w.shown()
            && active.contains(&d.repo.as_str())
        {
            return Some((d.repo.clone(), d.path.clone()));
        }
        let (repo, change) = cx.try_global::<Selected>()?.0.get(w.scope().id())?;
        active
            .contains(&repo.as_str())
            .then(|| (repo.clone(), change.path.clone()))
    }

    /// Selects `c` and shows its diff against HEAD, or the merge base in Compare.
    fn select(
        &mut self,
        repo: String,
        c: FileChange,
        focus: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        let files: Vec<(usize, &str, &FileChange)> = rows
            .iter()
            .enumerate()
            .filter_map(|(i, r)| match r {
                Row::File { repo, change } => Some((i, repo.as_str(), change)),
                Row::Group { .. } => None,
            })
            .collect();
        let selected = self.selected(cx);
        let at = files.iter().position(|&(_, repo, c)| {
            selected
                .as_ref()
                .is_some_and(|(sr, sp)| sr == repo && sp == &c.path)
        });
        if ui::menu::is_trigger(e) {
            if let Some(i) = at {
                let (row, repo, c) = files[i];
                let left = self.done(cx).map_or(Side::Head, |(info, _)| Side::Rev {
                    rev: info.merge_base.clone(),
                });
                let doc = DiffDoc {
                    repo: repo.to_owned(),
                    path: c.path.clone(),
                    orig_path: c.orig_path.clone(),
                    left,
                    right: Side::Worktree,
                };
                let pos = ui::menu::list_anchor(&self.scroll, row, ui::theme::control::height());
                super::change_menu(doc, status_of(c), cx).show(pos, w, cx);
                cx.stop_propagation();
            }
            return;
        }
        let k = &e.keystroke;
        match k.key.as_str() {
            "space" if !k.modifiers.control && !k.modifiers.alt && !k.modifiers.platform => {
                let Some(i) = at else { return };
                let ws = Workspace::get(cx);
                let compared = self.done(cx);
                if self.key.is_some() && compared.is_none() {
                    return;
                }
                let left = compared.map_or(Side::Head, |(info, _)| Side::Rev {
                    rev: info.merge_base.clone(),
                });
                let items: Vec<_> = files
                    .iter()
                    .map(|&(_, repo, c)| crate::shell::popups::QuickLookItem::Diff {
                        doc: DiffDoc {
                            repo: repo.to_string(),
                            path: c.path.clone(),
                            orig_path: c.orig_path.clone(),
                            left: left.clone(),
                            right: Side::Worktree,
                        },
                        repo_name: ws.name_of(repo).to_string(),
                        status: Some(status_of(c)),
                    })
                    .collect();
                let targets: Vec<(usize, String, FileChange)> = files
                    .iter()
                    .map(|&(row, repo, c)| (row, repo.to_string(), c.clone()))
                    .collect();
                let weak = cx.weak_entity();
                let on_select: crate::shell::popups::OnSelect = Rc::new(move |next, w, cx| {
                    if let Some((row, repo, change)) = targets.get(next).cloned() {
                        weak.update(cx, |this, cx| {
                            this.select(repo, change, false, w, cx);
                            this.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
                        })
                        .ok();
                    }
                });
                crate::shell::popups::open_quick_look(items, i, Some(on_select), w, cx);
            }
            "down" if k.modifiers.secondary(cx) => {
                if let Some(i) = at {
                    let loc = Location {
                        repo: files[i].1.to_string(),
                        rev: None,
                        path: files[i].2.path.clone(),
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
                let (row, repo, c) = files[next.clamp(0, files.len() as isize - 1) as usize];
                self.select(repo.to_string(), c.clone(), false, w, cx);
                self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
            }
            "enter" => match at {
                Some(i) => self.select(files[i].1.to_string(), files[i].2.clone(), true, w, cx),
                None => return,
            },
            _ => return,
        }
        cx.stop_propagation();
    }

    fn header(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let entity = cx.entity();
        let picker = crate::repos::repo_picker(
            "changes.repo",
            &self.repo_scope,
            true,
            move |next, window, cx| {
                entity.update(cx, |this, cx| {
                    if this.repo_scope != next {
                        this.repo_scope = next;
                        this.sync(window, cx);
                        cx.notify();
                    }
                });
            },
            window,
            cx,
        );
        let mode = self.picked_repo(cx).map(|repo| {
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
            ui::segmented_tips("changes.mode", &options, self.key.is_some(), set, cx).flex_none()
        });
        let refresh = cx.listener(|this, _: &ClickEvent, _, cx| {
            if let Some((compare, _)) = &this.compare {
                compare.refresh(cx);
            } else {
                let w = Workspace::get(cx);
                let scope = w.scope().id().clone();
                let repos: Vec<String> = this
                    .repo_scope
                    .repos(w)
                    .into_iter()
                    .map(String::from)
                    .collect();
                for repo in repos {
                    invalidate::status_in(cx, &scope, &repo).detach();
                }
            }
        });
        let inline_base = self.key.is_some() && !self.narrow;
        let bar = div()
            .id("changes.bar")
            .test_support()
            .flex()
            .flex_none()
            .min_w_0()
            .items_center()
            .gap(space::SM)
            .h(theme::control::height() + space::XS)
            .px(space::LG)
            .children(picker)
            .children(mode)
            .when(inline_base, |d| d.children(self.base_controls(cx)))
            .when(!inline_base, |d| d.child(div().flex_1()))
            .child(
                ui::icon_button("changes.refresh", Icon::Refresh, cx)
                    .tooltip(|window, cx| Tooltip::new("Refresh").build(window, cx))
                    .on_hint_click(refresh)
                    .test_support(),
            );
        ui::band(div(), cx)
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .child(bar)
            .when(self.key.is_some() && self.narrow, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .min_w_0()
                        .items_center()
                        .gap(space::SM)
                        .h(theme::control::height() + space::XS)
                        .px(space::LG)
                        .children(self.base_controls(cx)),
                )
            })
    }

    fn base_controls(&self, cx: &App) -> Vec<gpui_kit::AnyElement> {
        let t = theme(cx);
        let mut items = vec![
            div()
                .flex_none()
                .text_size(text::small())
                .text_color(t.muted)
                .child("with")
                .into_any_element(),
            div()
                .id("changes.base")
                .test_support()
                .flex_1()
                .min_w_0()
                .child(self.base.clone())
                .into_any_element(),
        ];
        if let Some((info, files)) = self.done(cx) {
            let ab: SharedString = format!("↑{} ↓{}", info.ahead, info.behind).into();
            let ab_tip: SharedString =
                format!("Commits on this branch / on {} since they split", info.base).into();
            items.push(
                div()
                    .id("changes.ab")
                    .test_support()
                    .aria_label(ab.clone())
                    .flex_none()
                    .whitespace_nowrap()
                    .text_size(text::small())
                    .text_color(t.muted)
                    .tooltip(move |window, cx| Tooltip::new(ab_tip.clone()).build(window, cx))
                    .child(ab)
                    .into_any_element(),
            );
            if !files.is_empty() {
                let n = files.len();
                let count: SharedString =
                    format!("{n} {}", if n == 1 { "file" } else { "files" }).into();
                let count_tip: SharedString = format!("Changes since {}", info.base).into();
                items.push(
                    div()
                        .id("changes.count")
                        .aria_label(count.clone())
                        .flex_none()
                        .whitespace_nowrap()
                        .text_size(text::small())
                        .text_color(t.muted)
                        .tooltip(move |window, cx| {
                            let tip = count_tip.clone();
                            Tooltip::element(move |_, _| tip.clone().test_text(tip.clone()))
                                .build(window, cx)
                        })
                        .test_support()
                        .child(count)
                        .into_any_element(),
                );
            }
        }
        items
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
            .child(if open { Icon::Down } else { Icon::Chevron }.size(theme::control::SMALL_ICON))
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
        repo: &str,
        c: &FileChange,
        on: bool,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let st = status_of(c);
        let name = base_name(&c.path).to_string();
        let tip = ui::change_tip(&c.path, c.orig_path.as_deref());
        let left = self.done(cx).map_or(Side::Head, |(info, _)| Side::Rev {
            rev: info.merge_base.clone(),
        });
        let menu_doc = DiffDoc {
            repo: repo.to_owned(),
            path: c.path.clone(),
            orig_path: c.orig_path.clone(),
            left,
            right: Side::Worktree,
        };
        let chip = self
            .is_all(cx)
            .then(|| Workspace::get(cx).name_of(repo).to_owned());
        let (row_repo, change) = (repo.to_owned(), c.clone());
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
                if e.is_secondary() {
                    super::change_menu(menu_doc.clone(), st, cx).show(e.position(), w, cx);
                }
            })
            .on_hint_click(cx.listener(move |this, e: &ClickEvent, w, cx| {
                this.select(row_repo.clone(), change.clone(), e.click_count() > 1, w, cx);
            }))
            .child(ui::status(st, cx))
            .child(ui::change_label(&c.path, c.orig_path.as_deref(), st, cx))
            .children(chip.map(|r| ui::repo_chip(r, cx)))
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
        let selected = self.selected(cx);
        let selected_reveal = Workspace::get(cx)
            .scope()
            .id()
            .is_local()
            .then(|| {
                let (repo, path) = selected.as_ref()?;
                let deleted = rows.iter().any(|row| {
                    matches!(row, Row::File { repo: r, change }
                        if r == repo && &change.path == path && status_of(change) == ui::Status::Deleted)
                });
                (!deleted).then(|| std::path::PathBuf::from(ui::menu::checkout_path(repo, path)))
            })
            .flatten();
        match selected_reveal {
            Some(path) => super::bind_reveal(&self.focus, super::RevealTarget::Path(path), cx),
            None => super::unbind_reveal(&self.focus, cx),
        }
        let body = (!rows.is_empty()).then(|| {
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
                        Row::File { repo, change } => {
                            let on = selected
                                .as_ref()
                                .is_some_and(|(sr, sp)| sr == repo && sp == &change.path);
                            this.file_row(i, repo, change, on, focused, cx)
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
        let this = cx.weak_entity();
        let narrow = self.narrow;
        div()
            .id("changes")
            .key_context(CONTEXT)
            .flex()
            .flex_col()
            .size_full()
            .pb(space::SM)
            .on_prepaint(move |bounds, window, cx| {
                let next = bounds.size.width < theme::files::changes_inline_min();
                if next != narrow {
                    window.defer(cx, move |_, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.narrow = next;
                            cx.notify();
                        });
                    });
                }
            })
            .child(self.header(window, cx))
            .children(note)
            .children(body)
    }
}

/// The target repo's branch names loaded so far, for a ref field's suggestions.
fn branch_names(repo: Option<&str>, cx: &App) -> Vec<SharedString> {
    let names = repo
        .and_then(|path| Repo::get(cx, path))
        .and_then(|r| r.branch_names.as_ref());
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
fn sort(changes: &mut [(String, FileChange)]) {
    changes.sort_by_cached_key(|(repo, c)| (c.path.to_lowercase(), c.path.clone(), repo.clone()));
}

/// Conflicts, then the other changes, then untracked files, each sorted; empty groups dropped.
fn group_changes(
    mut changes: Vec<(String, FileChange)>,
) -> Vec<(String, Vec<(String, FileChange)>)> {
    sort(&mut changes);
    let (conflicts, rest): (Vec<_>, Vec<_>) = changes.into_iter().partition(|(_, c)| c.conflicted);
    let (untracked, changed): (Vec<_>, Vec<_>) =
        rest.into_iter().partition(|(_, c)| c.index == '?');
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

    fn change(path: &str, index: char, worktree: char, conflicted: bool) -> (String, FileChange) {
        (
            "repo".into(),
            FileChange {
                path: path.into(),
                orig_path: None,
                index,
                worktree,
                conflicted,
            },
        )
    }

    #[test]
    fn groups_conflicts_changes_and_unversioned_files() {
        let g = group_changes(vec![
            change("b", '.', 'M', false),
            change("u", '?', '?', false),
            change("c", 'U', 'U', true),
            change("a", 'A', '.', false),
        ]);
        let g: Vec<_> = g
            .iter()
            .map(|(t, items)| {
                (
                    t.as_str(),
                    items.iter().map(|(_, c)| c.path.as_str()).collect(),
                )
            })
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
        let paths: Vec<_> = cs.iter().map(|(_, c)| c.path.as_str()).collect();
        assert_eq!(paths, ["notes.txt", "README.md", "Src/a", "src/b"]);
    }
}
