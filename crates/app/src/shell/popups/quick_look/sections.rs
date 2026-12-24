//! What Quick Look draws: a diff, a file, a picture, a commit with its files.

use std::sync::Arc;

use detached_core::types::FileChange;
use gpui_kit::base::{ObservedElement, TestSupportExt};
use gpui_kit::{
    AnyElement, ClickEvent, Context, Div, Image, InteractiveElement, IntoElement, ParentElement,
    SharedString, Stateful, StatefulInteractiveElement, Styled, div, img, relative,
};
use kernel::calls::CommitView;
use kernel::doc::{DiffDoc, Doc};
use kernel::workspace::Workspace;
use kit::basis::{self as text, body, column, scroll, tiny};
use kit::code::code;
use kit::patterns::{ListRow, empty, list_row, section};
use kit::theme::colors;
use kit::tokens::{radius, space};

use super::{Loaded, QuickLook, QuickLookItem};
use crate::dock;
use crate::util;
use crate::window;

/// All the room there is; what is in it scrolls itself.
fn filled(id: &'static str, name: impl Into<SharedString>) -> ObservedElement<Stateful<Div>> {
    div()
        .id(id)
        .test_support()
        .aria_label(name)
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_hidden()
        .rounded(radius::ROW)
}

impl QuickLook {
    pub(super) fn body(&self, name: &str, cx: &Context<Self>) -> AnyElement {
        let ground = colors(cx).code;
        match &self.loaded {
            Loaded::Loading => filled("ql.loading", "Loading").child(empty("Loading…")),
            Loaded::Diff(view) => filled("ql.diff", format!("Diff · {name}"))
                .bg(ground)
                .child(view.clone()),
            Loaded::Code { lang, state, .. } => filled("ql.code", format!("{lang} · {name}"))
                .bg(ground)
                .child(code(name.to_owned(), state)),
            Loaded::Markdown { view, .. } => {
                filled("ql.markdown", name.to_owned()).child(view.clone())
            }
            Loaded::Image { ext, image } => picture(ext, image, name),
            Loaded::Commit(preview) => return self.commit(preview, cx),
            Loaded::Placeholder(why) => {
                filled("ql.placeholder", why.clone()).child(empty(why.clone()))
            }
        }
        .into_any_element()
    }

    fn commit(&self, preview: &CommitView, cx: &Context<Self>) -> AnyElement {
        let details = &preview.commit;
        let message = details.message.trim();
        let (first, rest) = message.split_once('\n').unwrap_or((message, ""));
        let rest = rest.trim();
        let sha = kit::fmt::short_sha(&details.sha, 7);
        let when = util::when(details.author_time);
        let by = format!("{} <{}> · {when}", details.author, details.author_email);
        let says = column()
            .gap(space::XS)
            .children((!rest.is_empty()).then(|| body(rest.to_owned()).wraps()))
            .child(tiny(by).faint());
        let files = preview.files.iter().enumerate();
        let files = files.map(|(i, f)| self.commit_file(i, f, preview, cx));
        let files = section("ql.commit.files", "Files")
            .count(preview.files.len())
            .rows(files);
        let part = |id: &'static str, most: f32| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .flex_col()
                .max_h(relative(most))
        };
        let diff = self.commit_diff.as_ref();
        filled("ql.commit", format!("{sha} {first}"))
            .flex()
            .flex_col()
            .gap(space::MD)
            .child(part("ql.commit.info", 0.3).child(scroll("ql.commit.says", says)))
            .child(part("ql.commit.list", 0.25).child(scroll("ql.commit.rows", files)))
            .children(
                diff.map(|(_, view)| {
                    filled("ql.commit.diff", "Diff of the file").child(view.clone())
                }),
            )
            .into_any_element()
    }

    fn commit_file(
        &self,
        i: usize,
        f: &FileChange,
        preview: &CommitView,
        cx: &Context<Self>,
    ) -> ListRow {
        let doc = self.commit_doc(f, preview);
        let scope = self.scope.id().clone();
        let (folder, name) = f.path.split_at(f.path.rfind('/').map_or(0, |at| at + 1));
        let status = util::status_of(f);
        let picked = self.commit_diff.as_ref().is_some_and(|(n, _)| *n == i);
        list_row(("ql.commit.file", i), name.to_owned())
            .folder(folder.to_owned())
            .leading(text::code(util::letter(status)).tone(util::tone(status)))
            .tip(f.path.clone())
            .picked(picked)
            .on_click(cx.listener(move |this, e: &ClickEvent, w, cx| {
                this.focus.focus(w, cx);
                if Workspace::get(cx).scope().id() != &scope {
                    return;
                }
                if e.click_count() > 1
                    && let Some(doc) = doc.clone()
                {
                    window::sink(w, cx);
                    dock::open_doc(Doc::Diff(doc), true, w, cx);
                } else {
                    this.select_commit_file(i, cx);
                }
            }))
    }

    pub(super) fn commit_doc(&self, f: &FileChange, preview: &CommitView) -> Option<DiffDoc> {
        let Some(QuickLookItem::Commit { repo, .. }) = self.current() else {
            return None;
        };
        Some(DiffDoc {
            repo: repo.clone(),
            path: f.path.clone(),
            orig_path: f.orig_path.clone(),
            left: preview.left.clone(),
            right: preview.right.clone(),
        })
    }
}

fn picture(ext: &str, image: &Arc<Image>, name: &str) -> ObservedElement<Stateful<Div>> {
    filled("ql.image", format!("{ext} · {name}"))
        .flex()
        .items_center()
        .justify_center()
        .p(space::LG)
        .child(img(image.clone()).max_w_full().max_h_full())
}
