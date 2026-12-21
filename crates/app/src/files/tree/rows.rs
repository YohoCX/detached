use std::path::PathBuf;

use detached_core::sessions::MemberState;
use detached_core::types::FileChange;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};

use super::super::api::{DiffDoc, Location, Side};
use super::model::Row;
use super::{DragFile, ExplorerMode, Tree, root_open, set_ref};
use crate::util::{Status, base_name, letter, status_of};
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::theme::control::{ICON, SMALL_ICON};
use ui::{self, Icon, space, text, theme};

#[derive(Clone)]
pub(super) struct TreeRow {
    pub(super) repo: String,
    pub(super) index: usize,
    pub(super) kind: TreeRowKind,
}

#[derive(Clone)]
pub(super) enum TreeRowKind {
    Root {
        name: String,
        detail: String,
        show_detail: bool,
        pinned_ref: bool,
        open: bool,
        available: bool,
        clean: bool,
    },
    File(Row),
    Change(FileChange),
    CleanGroup {
        count: usize,
        open: bool,
        tip: String,
    },
}

impl TreeRow {
    pub(super) fn path(&self) -> &str {
        match &self.kind {
            TreeRowKind::Root { .. } | TreeRowKind::CleanGroup { .. } => "",
            TreeRowKind::File(row) => &row.path,
            TreeRowKind::Change(change) => &change.path,
        }
    }

    pub(super) fn reveal_path(&self, cx: &App) -> Option<PathBuf> {
        if !Workspace::get(cx).scope().id().is_local() {
            return None;
        }
        match &self.kind {
            TreeRowKind::Root {
                available: true, ..
            }
            | TreeRowKind::File(_) => Some(PathBuf::from(ui::menu::checkout_path(
                &self.repo,
                self.path(),
            ))),
            TreeRowKind::Change(c) if status_of(c) != Status::Deleted => {
                Some(PathBuf::from(ui::menu::checkout_path(&self.repo, &c.path)))
            }
            _ => None,
        }
    }

    pub(super) fn menu(&self, cx: &App) -> ui::Menu {
        if let TreeRowKind::Change(c) = &self.kind {
            let doc = DiffDoc {
                repo: self.repo.clone(),
                path: c.path.clone(),
                orig_path: c.orig_path.clone(),
                left: Side::Head,
                right: Side::Worktree,
            };
            return super::super::change_menu(doc, status_of(c), cx);
        }
        let repo = self.repo.clone();
        let rel = self.path().to_owned();
        let abs = ui::menu::checkout_path(&self.repo, &rel);
        let file = matches!(&self.kind, TreeRowKind::File(row) if !row.dir && !row.path.is_empty());
        let hidden = match &self.kind {
            TreeRowKind::File(row) => {
                Some(base_name(&row.path)).filter(|name| name.starts_with('.'))
            }
            _ => None,
        }
        .map(|name| (name.to_owned(), Workspace::get(cx).scope().clone()));
        let mut menu = ui::Menu::default();
        if matches!(
            &self.kind,
            TreeRowKind::Root {
                available: false,
                ..
            }
        ) {
            let w = Workspace::get(cx);
            if let Some(set) = w.sessions().iter().find(|s| s.id == w.session_id())
                && let Some(member) = set.members.iter().find(|m| m.path == self.repo)
            {
                let (drop_id, drop_repo, archive_id) =
                    (set.id.clone(), member.repo.clone(), set.id.clone());
                menu = menu
                    .item("Drop from session", move |_, cx| {
                        crate::sessions::provision::drop_members_now(
                            drop_id.clone(),
                            vec![drop_repo.clone()],
                            cx,
                        );
                    })
                    .item("Archive session", move |_, cx| {
                        crate::sessions::provision::archive_now(archive_id.clone(), cx);
                    })
                    .separator();
            }
        }
        if file {
            let (repo, rel) = (repo.clone(), rel.clone());
            menu = menu
                .item("File History", move |w, cx| {
                    crate::history::open_file_history(repo.clone(), rel.clone(), w, cx);
                })
                .separator();
        }
        if let Some(path) = self.reveal_path(cx) {
            menu = menu
                .item(
                    super::super::REVEAL_LABEL,
                    super::super::reveal_menu_item(path),
                )
                .separator();
        }
        if !rel.is_empty() {
            menu = menu.item("Copy Relative Path", ui::menu::copy_path(&rel));
        }
        menu = menu.item("Copy Absolute Path", ui::menu::copy_path(&abs));
        if let Some((name, scope)) = hidden {
            menu = menu.item(
                format!("Hide '{name}' in every repository"),
                move |_, cx| {
                    super::super::settings::hide(&scope, name.clone(), cx);
                },
            );
        }
        menu
    }

    fn context_menu(&self) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + use<> {
        let row = self.clone();
        move |event, window, cx| {
            if event.is_secondary() {
                row.menu(cx).show(event.position(), window, cx);
            }
        }
    }

    pub(super) fn expandable(&self) -> Option<bool> {
        match &self.kind {
            TreeRowKind::Root {
                open,
                available: true,
                clean: false,
                ..
            } => Some(*open),
            TreeRowKind::CleanGroup { open, .. } => Some(*open),
            TreeRowKind::File(r) if r.dir || r.kids => Some(r.open),
            _ => None,
        }
    }
}

impl Tree {
    pub(super) fn build_rows(
        &self,
        mode: ExplorerMode,
        nest: bool,
        hidden: &dyn Fn(&str) -> bool,
        cx: &App,
    ) -> Vec<TreeRow> {
        let w = Workspace::get(cx);
        let current = w.session_current();
        let mut rows = vec![];
        let mut file_index = 0;
        let changes = mode == ExplorerMode::Changes;
        let set = w.sessions().iter().find(|s| s.id == w.session_id());
        let mut roots: Vec<_> = w
            .session_repos()
            .iter()
            .map(|r| {
                let detail = Repo::get(cx, &r.path)
                    .and_then(|r| r.tree_ref.clone().or_else(|| r.status()?.branch.clone()));
                let count = changes
                    .then(|| {
                        Repo::get(cx, &r.path)
                            .and_then(Repo::status)
                            .map(|s| s.changes.len())
                    })
                    .flatten();
                (
                    r.path.clone(),
                    r.name.clone(),
                    true,
                    if changes {
                        count
                            .filter(|&n| n > 0)
                            .map_or_else(String::new, |n| n.to_string())
                    } else {
                        detail.unwrap_or_default()
                    },
                    count == Some(0),
                )
            })
            .collect();
        if let Some(set) = set {
            roots.extend(
                set.members
                    .iter()
                    .filter(|m| m.state != MemberState::Ready)
                    .map(|m| {
                        let name = if w.name_of(&m.repo) == m.repo {
                            crate::util::folder_name(&m.repo)
                        } else {
                            w.name_of(&m.repo)
                        };
                        let state = if m.state.is_gone() {
                            "Worktree removed"
                        } else {
                            m.state.label()
                        };
                        (m.path.clone(), name.into(), false, state.into(), false)
                    }),
            );
        }
        let shared = set.and_then(crate::sessions::shared_branch);
        let mut clean_roots = Vec::new();
        for (index, (repo, name, available, detail, clean)) in roots.into_iter().enumerate() {
            if changes && available && clean {
                clean_roots.push((index, repo, name));
                continue;
            }
            let pinned_ref =
                !changes && available && Repo::get(cx, &repo).is_some_and(|r| r.tree_ref.is_some());
            let show_detail = !detail.is_empty()
                && (!self.live
                    || changes
                    || !available
                    || Some(detail.as_str()) != shared
                    || pinned_ref);
            let open = available && root_open(&repo, current, cx);
            rows.push(TreeRow {
                repo: repo.clone(),
                index,
                kind: TreeRowKind::Root {
                    name,
                    detail,
                    show_detail,
                    pinned_ref,
                    open,
                    available,
                    clean: false,
                },
            });
            if open && changes {
                if let Some(status) = Repo::get(cx, &repo).and_then(Repo::status) {
                    for change in &status.changes {
                        rows.push(TreeRow {
                            repo: repo.clone(),
                            index: file_index,
                            kind: TreeRowKind::Change(change.clone()),
                        });
                        file_index += 1;
                    }
                }
                continue;
            }
            if open && let Some(listing) = self.roots.get(&repo) {
                for mut row in self.file_rows(&repo, listing, nest, hidden, cx) {
                    row.depth += 1;
                    rows.push(TreeRow {
                        repo: repo.clone(),
                        index: file_index,
                        kind: TreeRowKind::File(row),
                    });
                    file_index += 1;
                }
            }
        }
        if !clean_roots.is_empty() {
            let tip = clean_roots
                .iter()
                .map(|(_, _, name)| name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            rows.push(TreeRow {
                repo: String::new(),
                index: 0,
                kind: TreeRowKind::CleanGroup {
                    count: clean_roots.len(),
                    open: self.clean_open,
                    tip,
                },
            });
            if self.clean_open {
                for (index, repo, name) in clean_roots {
                    rows.push(TreeRow {
                        repo,
                        index,
                        kind: TreeRowKind::Root {
                            name,
                            detail: String::new(),
                            show_detail: false,
                            pinned_ref: false,
                            open: false,
                            available: true,
                            clean: true,
                        },
                    });
                }
            }
        }
        rows
    }

    pub(super) fn row(&self, entry: &TreeRow, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let on = self.selected(&entry.repo, entry.path());
        let i = entry.index;
        let r = match &entry.kind {
            TreeRowKind::CleanGroup { count, open, tip } => {
                let label: SharedString = format!("{count} clean").into();
                let tip: SharedString = tip.clone().into();
                let open = *open;
                return ui::list_row("tree.clean", on, focused, cx)
                    .role(Role::TreeItem)
                    .aria_label(label.clone())
                    .aria_expanded(open)
                    .tooltip(ui::tooltip::for_text(tip))
                    .test_support()
                    .w_full()
                    .min_w_0()
                    .aria_selected(on)
                    .h(theme::files::tree_row())
                    .px(space::MD)
                    .gap(space::SM)
                    .text_size(text::small())
                    .text_color(t.muted)
                    .on_hint_click(cx.listener(move |this, _, w, cx| {
                        this.activate("", "", Some(open), false, w, cx)
                    }))
                    .child(
                        div().w(theme::control::SMALL_ICON).flex_none().child(
                            if open { Icon::Down } else { Icon::Chevron }
                                .size(theme::control::SMALL_ICON),
                        ),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .into_any_element();
            }
            TreeRowKind::Change(change) => {
                let (repo, change) = (entry.repo.clone(), change.clone());
                let status = status_of(&change);
                let tip = ui::change_tip(&change.path, change.orig_path.as_deref());
                return ui::list_row(("tree.change", i), on, focused, cx)
                    .w_full()
                    .test_support()
                    .aria_label(change.path.clone())
                    .aria_selected(on)
                    .h(theme::files::tree_row())
                    .pl(space::MD + space::LG)
                    .pr(space::MD)
                    .gap(space::SM)
                    .tooltip(ui::tooltip::for_text(tip))
                    .child(
                        ui::status(status, cx)
                            .id("tree.changeStatus")
                            .test_support()
                            .aria_label(letter(status)),
                    )
                    .child(ui::change_label(
                        &change.path,
                        change.orig_path.as_deref(),
                        status,
                        cx,
                    ))
                    .on_aux_click(entry.context_menu())
                    .on_hint_click(
                        cx.listener(move |this, _, w, cx| this.open_change(&repo, &change, w, cx)),
                    )
                    .into_any_element();
            }
            TreeRowKind::File(r) => r,
            TreeRowKind::Root {
                name,
                detail,
                show_detail,
                pinned_ref,
                open,
                available,
                clean,
            } => {
                let (open, available, clean) = (*open, *available, *clean);
                let (repo, expand) = (entry.repo.clone(), (available && !clean).then_some(open));
                let reset_repo = entry.repo.clone();
                let tip = if detail.is_empty() {
                    name.clone()
                } else {
                    format!("{name} · {detail}")
                };
                return ui::list_row(("tree.root", i), on, focused, cx)
                    .test_support()
                    .role(Role::TreeItem)
                    .aria_label(name.clone())
                    .aria_description(detail.clone())
                    .tooltip(ui::tooltip::for_text(tip))
                    .w_full()
                    .min_w_0()
                    .aria_selected(on)
                    .when(available && !clean, |el| el.aria_expanded(open))
                    .on_aux_click(entry.context_menu())
                    .h(theme::files::tree_row())
                    .when(clean, |d| {
                        d.pl(space::MD + space::LG)
                            .pr(space::MD)
                            .text_color(t.muted)
                    })
                    .when(!clean, |d| d.px(space::MD))
                    .gap(space::SM)
                    .on_hint_click(cx.listener(move |this, _, w, cx| {
                        this.activate(&repo, "", expand, false, w, cx)
                    }))
                    .when(!clean, |d| {
                        d.child(
                            div()
                                .w(theme::control::SMALL_ICON)
                                .flex_none()
                                .text_color(t.muted)
                                .child(
                                    if open { Icon::Down } else { Icon::Chevron }
                                        .size(theme::control::SMALL_ICON),
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(!clean, |d| d.font_weight(FontWeight::SEMIBOLD))
                            .child(name.clone()),
                    )
                    .when(*show_detail, |d| {
                        d.child(
                            div()
                                .id(("tree.root.detail", i))
                                .test_support()
                                .aria_label(detail.clone())
                                .max_w(gpui_kit::relative(0.36))
                                .min_w_0()
                                .truncate()
                                .font_family(ui::theme::mono(cx))
                                .text_size(text::label())
                                .text_color(if !available {
                                    t.warning
                                } else if *pinned_ref {
                                    t.accent
                                } else {
                                    t.muted
                                })
                                .child(detail.clone()),
                        )
                    })
                    .when(*pinned_ref, |d| {
                        d.child(
                            ui::titled(
                                ui::icon_button(
                                    ("tree.root.reset", i),
                                    Icon::Close.size(theme::control::CHEVRON),
                                    cx,
                                ),
                                "Back to the working tree",
                            )
                            .test_support()
                            .h(theme::scale(px(18.)))
                            .min_w(theme::scale(px(18.)))
                            .px(space::XXS)
                            .on_hint_click(move |_, _, cx| {
                                cx.stop_propagation();
                                set_ref(&reset_repo, "", cx);
                            }),
                        )
                    })
                    .into_any_element();
            }
        };
        if let Some(e) = &r.error {
            return ui::list_row(("tree.error", i), on, focused, cx)
                .test_support()
                .aria_label(e.clone())
                .h(theme::files::tree_row())
                .pl(space::XXL + space::LG * r.depth)
                .pr(space::MD)
                .text_color(t.error)
                .child(div().min_w_0().truncate().child(e.clone()))
                .into_any_element();
        }
        let name = base_name(&r.path).to_string();
        let chevron = div()
            .flex()
            .flex_none()
            .w(theme::control::SMALL_ICON)
            .text_color(t.muted)
            .when(r.dir || r.kids, |d| {
                d.child(
                    if r.open { Icon::Down } else { Icon::Chevron }
                        .size(theme::control::SMALL_ICON),
                )
            });
        let chevron = match r.dir || r.kids {
            true => {
                let (repo, path, open) = (entry.repo.clone(), r.path.clone(), r.open);
                let toggle = cx.listener(move |this, _, _, cx| {
                    this.expand(&repo, &path, !open, cx);
                    cx.stop_propagation();
                });
                let chevron = chevron.id(("tree.chevron", i)).test_support();
                chevron.on_hint_click(toggle).into_any_element()
            }
            false => chevron.into_any_element(),
        };
        const NOT_INDEXED: &str = "Not indexed: ignored by git, so quick open and search skip it";
        let tip: SharedString = if r.ignored {
            NOT_INDEXED.into()
        } else {
            r.path.clone().into()
        };
        let repo = entry.repo.clone();
        let (path, expand) = (r.path.clone(), r.dir.then_some(r.open));
        let fresh = self.opened.as_ref().is_some_and(|(repo, folder)| {
            *repo == entry.repo
                && (r.parent.as_deref() == Some(folder)
                    || r.path
                        .strip_prefix(folder)
                        .is_some_and(|p| p.starts_with('/')))
        });
        let el = ui::list_row(("tree.row", i), on, focused, cx)
            .test_support()
            .role(Role::TreeItem)
            .aria_label(name.clone())
            .when_some(r.status, |d, s| {
                d.aria_description(format!("{s:?}").to_lowercase())
            })
            .when(r.status == Some(Status::Conflict), |d| {
                d.text_color(t.error)
            })
            .when(r.ignored, |d| {
                d.text_color(t.muted).aria_description("ignored")
            })
            .when(
                self.scope.is_local()
                    && !r.dir
                    && self.roots.get(&entry.repo).is_some_and(|l| l.rev.is_none()),
                |d| {
                    let file = DragFile(std::path::Path::new(&repo).join(&r.path));
                    d.on_drag(file, |file, _, _, cx| cx.new(|_| file.clone()))
                },
            )
            .on_aux_click(entry.context_menu())
            .aria_selected(on)
            .when(r.dir || r.kids, |d| d.aria_expanded(r.open))
            .relative()
            .w_full()
            .h(theme::files::tree_row())
            .gap(space::XS)
            .pl(space::MD + space::LG * r.depth)
            .pr(space::MD)
            .whitespace_nowrap()
            .tooltip(ui::tooltip::for_text(tip))
            .on_hint_click(cx.listener(move |this, e: &gpui_kit::ClickEvent, w, cx| {
                if e.modifiers().alt && expand.is_none() && !path.is_empty() {
                    let loc = Location {
                        repo: repo.clone(),
                        rev: this.roots.get(&repo).and_then(|r| r.rev.clone()),
                        path: path.clone(),
                        line: None,
                        doc: None,
                    };
                    kernel::nav::visit(cx, &loc);
                    crate::dock::open_beside(loc.into(), true, e.click_count() > 1, w, cx);
                } else {
                    this.activate(&repo, &path, expand, e.click_count() > 1, w, cx);
                }
            }))
            .children((0..r.depth).map(|d| {
                let guide = div().absolute().top_0().bottom_0().w(px(1.)).bg(t.line);
                guide.left(space::MD + theme::control::SMALL_ICON / 2. + space::LG * d)
            }))
            .child(chevron)
            .when(r.dir, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .text_color(t.muted)
                        .child(Icon::Folder.size(ICON)),
                )
            })
            .child(
                div()
                    .id("name")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(name),
            )
            .when_some(r.status.filter(|_| !r.ignored && !r.dir), |d, s| {
                d.child(
                    div()
                        .id(("tree.fileStatus", i))
                        .test_support()
                        .aria_label(letter(s))
                        .flex_none()
                        .font_family(ui::theme::mono(cx))
                        .text_size(text::letter())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.status(s))
                        .child(letter(s)),
                )
            })
            .when(r.ignored, |d| {
                d.child(
                    div()
                        .id("tree.not-indexed")
                        .test_support()
                        .aria_label("Not indexed")
                        .flex()
                        .flex_none()
                        .text_color(t.muted)
                        .tooltip(ui::tooltip::for_text(NOT_INDEXED))
                        .child(Icon::EyeOff.size(SMALL_ICON)),
                )
            });
        match fresh {
            true => ui::appear(r.path.clone(), el, 2., ui::motion::FAST).into_any_element(),
            false => el.into_any_element(),
        }
    }
}
