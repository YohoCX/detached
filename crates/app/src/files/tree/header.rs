use std::collections::HashSet;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Role, ScrollStrategy,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};

use super::{Column, ExplorerMode, MODE, Tree, set_ref, shell};
use crate::actions;
use kernel::repo::Repo;
use kernel::ui_state;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::theme::control::{ICON, SMALL_ICON};
use ui::{self, Icon, segmented, space, text, theme};

impl Tree {
    pub(super) fn header(
        &self,
        current: ExplorerMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        use ExplorerMode::{Changes, Files};
        let t = theme(cx);
        let at = self.key.as_ref().is_some_and(|k| k.1.is_some());
        let any_at = at
            || Workspace::get(cx)
                .session_repos()
                .iter()
                .any(|r| Repo::get(cx, &r.path).is_some_and(|r| r.tree_ref.is_some()));
        let nest = ui_state::get("tree.nesting", cx).unwrap_or(true);
        let tip = |tip: &'static str| ui::tooltip::for_text(tip);
        let mode_entity = cx.entity();
        let mode = |index, id, label, icon, value, count, action| {
            let entity = mode_entity.clone();
            let set_mode = move |next: ExplorerMode, cx: &mut App| {
                entity.update(cx, |this, cx| {
                    ui_state::set(MODE, next, cx);
                    this.sel = None;
                    this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                });
            };
            let on_click = set_mode.clone();
            segmented::on_arrows(
                segmented::icon(id, label, icon, count, action, current == value, cx)
                    .test_support()
                    .on_hint_click(move |_, _, cx| on_click(value, cx)),
                index,
                2,
                move |next, _, cx| set_mode([Files, Changes][next], cx),
            )
        };
        let changes = if self.live {
            let mut seen = HashSet::new();
            Workspace::get(cx)
                .session_repos()
                .iter()
                .try_fold(0, |total, repo| {
                    let repo = Repo::get(cx, &repo.path)?;
                    if seen.insert(repo.path.as_str()) {
                        Some(total + repo.status()?.changes.len())
                    } else {
                        Some(total)
                    }
                })
        } else {
            None
        };
        let tools = div()
            .flex()
            .flex_none()
            .items_center()
            .ml_auto()
            .child(
                ui::titled(
                    ui::icon_button("tree.find", Icon::Search.size(ICON), cx).on_hint_click(
                        |_, window, cx| actions::dispatch(window, cx, "find.inFiles"),
                    ),
                    "Find in files",
                )
                .test_support(),
            )
            .when(self.live, |d| {
                let can_browse = self.key.is_some() && current == Files;
                let browse = ui::titled(
                    ui::icon_button("tree.browse", Icon::Branch.size(ICON), cx),
                    "Browse a branch, tag or commit",
                )
                .when(any_at && can_browse, |d| d.text_color(t.accent))
                .when(!can_browse, |d| d.opacity(0.4))
                .when(can_browse, |d| {
                    d.on_hint_click(cx.listener(|this, _, _, cx| {
                        this.browse = !this.browse;
                        cx.notify();
                    }))
                });
                let fold = ui::icon_button("explorer.fold", Icon::PanelLeft.size(ICON), cx);
                let fold = if current == Files {
                    ui::titled_action(fold, "Hide files", "panel.project")
                } else {
                    ui::titled(fold, "Hide explorer")
                };
                d.child(ui::disabled(browse, !can_browse).test_support())
                    .child(
                        fold.test_support()
                            .on_hint_click(|_, w, cx| shell::toggle_side(Column::Explorer, w, cx)),
                    )
            });
        let modes = div()
            .id("tree.header")
            .test_support()
            .flex()
            .flex_none()
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .gap(space::XXS)
            .when(self.live, |d| d.px(space::XS).py(space::XS))
            .when(!self.live, |d| {
                ui::band(d, cx).h(ui::GAP * 4.).px(ui::GAP * 0.8)
            })
            .child(
                segmented::group("tree.modes", cx)
                    .flex_shrink(1.)
                    .min_w_0()
                    .child(mode(
                        0,
                        "tree.files",
                        "Files",
                        Icon::Folder,
                        Files,
                        None,
                        Some("panel.project"),
                    ))
                    .child(mode(
                        1,
                        "tree.changes",
                        "Changes",
                        Icon::Changes,
                        Changes,
                        changes,
                        None,
                    )),
            )
            .child(tools);
        let entity = cx.entity();
        let repo_picker = crate::repos::repo_picker(
            "tree.repo",
            &self.repo_scope,
            false,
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
        let back = ui::icon_button("tree.back", Icon::Close.size(SMALL_ICON), cx)
            .test_support()
            .aria_label("Back to the working tree")
            .tooltip(tip("Back to the working tree"))
            .on_hint_click(cx.listener(|this, _, _, cx| {
                if let Some(repo) = this.ref_repo(cx) {
                    set_ref(&repo, "", cx);
                }
            }));
        let ref_input = div()
            .id("tree.ref")
            .test_support()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::XS)
            .when(self.live, |d| d.min_w_0().flex_1())
            .when(!self.live, |d| d.w(px(120.)))
            .tooltip(tip("Browse a branch, tag or commit"))
            .child(
                div()
                    .flex()
                    .text_color(if at { t.accent } else { t.muted })
                    .child(Icon::Branch.size(SMALL_ICON)),
            )
            .child(div().flex_1().min_w_0().child(self.field.clone()));
        let nesting = ui::icon_button("tree.nesting", Icon::Tree.size(ICON), cx)
            .test_support()
            .role(Role::Button)
            .aria_label("Nest related files")
            .aria_toggled(nest.into())
            .when(nest, |b| b.text_color(t.accent))
            .tooltip(tip("Nest related files"))
            .on_hint_click(cx.listener(move |_, _, _, cx| {
                ui_state::set("tree.nesting", !nest, cx);
                cx.notify();
            }));
        let editing = self.live && self.browse && current == Files && self.key.is_some();
        let ref_bar = if self.live {
            let done = ui::quiet_button("tree.browse.done", "Done", cx)
                .test_support()
                .on_hint_click(cx.listener(|this, _, w, cx| {
                    this.browse = false;
                    w.focus(&this.focus, cx);
                    cx.notify();
                }));
            let bar = ui::band(div(), cx)
                .flex()
                .flex_col()
                .flex_none()
                .min_w_0()
                .overflow_hidden()
                .gap(space::XS)
                .px(space::MD)
                .py(space::XS);
            if let Some(picker) = repo_picker {
                bar.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::XS)
                        .min_w_0()
                        .child(picker)
                        .child(div().flex_1())
                        .child(nesting)
                        .child(done),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::XS)
                        .min_w_0()
                        .child(ref_input)
                        .when(at, |d| d.child(back)),
                )
            } else {
                bar.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::XS)
                        .min_w_0()
                        .child(ref_input)
                        .when(at, |d| d.child(back))
                        .child(nesting)
                        .child(done),
                )
            }
        } else {
            ui::band(div(), cx)
                .flex()
                .flex_none()
                .min_w_0()
                .overflow_hidden()
                .items_center()
                .gap(space::SM)
                .h(theme::scale(px(36.)))
                .px(space::LG)
                .child(
                    div()
                        .flex_1()
                        .text_size(text::title())
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Browse"),
                )
                .children(repo_picker)
                .child(ref_input)
                .when(at, |d| d.child(back))
                .child(nesting)
        };
        div()
            .flex()
            .flex_col()
            .when(!editing, |d| d.child(modes))
            .when(
                editing || (!self.live && current == Files && self.key.is_some()),
                |d| d.child(ref_bar),
            )
    }
}
