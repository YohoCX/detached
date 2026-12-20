//! Quick Look body previews (code, diff, markdown, image, commit) and footer.

use std::sync::Arc;

use detached_core::types::FileChange;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, FontWeight, Image, InteractiveElement, IntoElement,
    ParentElement, Role, StatefulInteractiveElement, Styled, div, img, prelude::FluentBuilder,
    relative,
};
use kernel::calls::CommitView;
use kernel::doc::{DiffDoc, Doc};
use kernel::workspace::Workspace;

use super::super::mission_peek::kbd_on_primary;
use super::{Loaded, QuickLook, QuickLookItem};
use crate::dock;
use crate::shell::rails::section_label;
use crate::util::{self, Status, status_of};
use ui::key_hints::HintClick;
use ui::theme::{mono, segment};
use ui::{self, radius, space, text, theme};

impl QuickLook {
    pub(super) fn body(&self, path_label: &str, cx: &Context<Self>) -> AnyElement {
        let t = theme(cx);
        match &self.loaded {
            Loaded::Loading => ui::loading(cx)
                .id("ql.loading")
                .test_support()
                .into_any_element(),
            Loaded::Diff(view) => div()
                .id("ql.diff")
                .test_support()
                .aria_label(format!("Diff · {path_label}"))
                .flex_1()
                .min_h_0()
                .size_full()
                .overflow_hidden()
                .child(view.clone())
                .into_any_element(),
            Loaded::Code { lang, view, .. } => div()
                .id("ql.code")
                .test_support()
                .aria_label(format!("{lang} · {path_label}"))
                .flex_1()
                .min_h_0()
                .size_full()
                .bg(t.code)
                .child(view.clone())
                .into_any_element(),
            Loaded::Markdown { view, .. } => div()
                .id("ql.markdown")
                .test_support()
                .aria_label(path_label.to_owned())
                .flex_1()
                .min_h_0()
                .size_full()
                .bg(t.panel_bg)
                .child(view.clone())
                .into_any_element(),
            Loaded::Image { ext, image } => image_preview(ext, image, path_label, cx),
            Loaded::Commit(preview) => self.commit_preview(preview, cx),
            Loaded::Placeholder(msg) => ui::placeholder(msg.clone(), cx)
                .id("ql.placeholder")
                .test_support()
                .aria_label(msg.clone())
                .into_any_element(),
        }
    }

    fn commit_preview(&self, preview: &CommitView, cx: &Context<Self>) -> AnyElement {
        let t = theme(cx);
        let details = &preview.commit;
        let first_line = details
            .message
            .lines()
            .next()
            .unwrap_or_default()
            .to_string();
        let when = util::when(details.author_time);
        let repo = match self.current() {
            Some(QuickLookItem::Commit { repo, .. }) => repo.as_str(),
            _ => "",
        };
        let sha = ui::fmt::short_sha(&details.sha, 7);
        div()
            .id("ql.commit")
            .test_support()
            .aria_label(format!("{sha} {first_line}"))
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .p(space::LG)
            .gap(space::MD)
            .child(
                ui::card(div(), cx)
                    .id("ql.commit.info")
                    .flex()
                    .flex_none()
                    .flex_col()
                    .max_h(relative(0.3))
                    .overflow_y_scroll()
                    .gap(space::SM)
                    .p(space::LG)
                    .child(
                        div()
                            .text_size(text::title())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(details.message.trim().to_string()),
                    )
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(format!(
                                "{sha} · {} <{}> · {when}",
                                details.author, details.author_email
                            )),
                    ),
            )
            .child(
                ui::card(div(), cx)
                    .id("ql.commit.files")
                    .flex()
                    .flex_none()
                    .flex_col()
                    .max_h(relative(0.25))
                    .overflow_y_scroll()
                    .gap(space::SM)
                    .p(space::LG)
                    .child(section_label(
                        format!("Changed files · {}", preview.files.len()),
                        cx,
                    ))
                    .children(
                        preview
                            .files
                            .iter()
                            .enumerate()
                            .map(|(i, f)| self.commit_file_row(i, f, repo, preview, cx)),
                    ),
            )
            .children(self.commit_diff.as_ref().map(|(_, view)| {
                div()
                    .id("ql.commit.diff")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .rounded(radius::ITEM)
                    .overflow_hidden()
                    .child(view.clone())
            }))
            .into_any_element()
    }

    fn commit_file_row(
        &self,
        i: usize,
        f: &FileChange,
        repo: &str,
        preview: &CommitView,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let doc = DiffDoc {
            repo: repo.to_owned(),
            path: f.path.clone(),
            orig_path: f.orig_path.clone(),
            left: preview.left.clone(),
            right: preview.right.clone(),
        };
        let scope = self.scope.id().clone();
        let selected = self.commit_diff.as_ref().is_some_and(|(n, _)| *n == i);
        let pick = cx.listener(move |this, e: &ClickEvent, w, cx| {
            if Workspace::get(cx).scope().id() != &scope {
                return;
            }
            if e.click_count() > 1 {
                crate::shell::close_overlay(w, cx);
                dock::open_doc(Doc::Diff(doc.clone()), true, w, cx);
            } else {
                this.select_commit_file(i, cx);
            }
        });
        ui::pressable(("ql.commit.file", i))
            .test_support()
            .aria_label(f.path.clone())
            .aria_selected(selected)
            .flex_none()
            .gap(space::MD)
            .px(space::MD)
            .py(space::XS)
            .rounded(radius::ITEM)
            .when(selected, |d| d.bg(t.selected))
            .hover(|s| s.bg(t.hover))
            .on_hint_click(pick)
            .child(ui::status(status_of(f), cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(mono(cx))
                    .text_size(text::small())
                    .text_color(t.fg)
                    .child(f.path.clone()),
            )
    }

    pub(super) fn footer(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .px(space::XL)
            .py(space::MD)
            .border_t_1()
            .border_color(t.line)
            .bg(t.card)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::MD)
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::XS)
                            .child(ui::kbd("←", cx))
                            .child(ui::kbd("→", cx))
                            .child("siblings"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::XS)
                            .child(ui::kbd("Space", cx))
                            .child("close"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .when(
                        matches!(
                            self.current(),
                            Some(QuickLookItem::Diff { status, .. })
                                if *status != Some(Status::Deleted)
                        ),
                        |bar| {
                            let label = if self.full_file {
                                "Show diff"
                            } else {
                                "Full file"
                            };
                            bar.child(
                                ui::quiet_button("ql.toggleMode", label, cx)
                                    .test_support()
                                    .role(Role::Button)
                                    .aria_label(label)
                                    .h(segment::height())
                                    .on_hint_click(cx.listener(|this, _, w, cx| {
                                        this.full_file = !this.full_file;
                                        this.load_current(w, cx);
                                        cx.notify();
                                    })),
                            )
                        },
                    )
                    .when(self.current().is_some_and(QuickLookItem::can_open), |bar| {
                        bar.child(
                            ui::primary_button("ql.openTab", "Open in tab", cx)
                                .test_support()
                                .h(segment::height())
                                .px(space::LG)
                                .gap(space::XS)
                                .on_hint_click(
                                    cx.listener(|this, _, w, cx| this.open_in_tab(w, cx)),
                                )
                                .child(kbd_on_primary("↵", cx)),
                        )
                    }),
            )
    }
}

fn image_preview(ext: &str, image: &Arc<Image>, path_label: &str, cx: &App) -> AnyElement {
    let t = theme(cx);
    div()
        .id("ql.image")
        .test_support()
        .aria_label(format!("{ext} · {path_label}"))
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .size_full()
        .items_center()
        .justify_center()
        .gap(space::MD)
        .p(space::XXL)
        .bg(t.code)
        .child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .items_center()
                .justify_center()
                .child(img(image.clone()).max_w(relative(1.)).max_h(relative(1.))),
        )
        .child(
            div()
                .font_family(mono(cx))
                .text_size(text::label())
                .text_color(t.muted)
                .child(path_label.to_owned()),
        )
        .into_any_element()
}
