//! A changed picture as it was and as it is, beside each other.

use std::path::Path;

use detached_core::git::patch::FilePatch;
use detached_core::types::{Content, FileDiff, Side};
use gpui_kit::{App, Context, IntoElement, ParentElement, Styled, div};
use kernel::calls::{FileSource, Scope};
use kernel::doc::DiffDoc;
use kernel::resource::Interest;
use kit::basis::{column, row, small};
use kit::tokens::space;

use super::content::{self, Loaded, TabContent};
use super::diff::DiffView;

pub(super) struct Pictures(Vec<(&'static str, Interest<TabContent>)>);

impl Pictures {
    /// None for a file that is no picture, or staged, which cannot be read as one.
    pub(super) fn of(
        scope: &Scope,
        doc: &DiffDoc,
        patch: &FilePatch,
        cx: &mut Context<DiffView>,
    ) -> Option<Self> {
        let FilePatch::Sides(FileDiff { left, right, .. }) = patch else {
            return None;
        };
        content::format(Path::new(&doc.path))?;
        let was = doc.orig_path.as_ref().unwrap_or(&doc.path);
        let sides = [
            ("Before", &doc.left, was, left),
            ("Now", &doc.right, &doc.path, right),
        ];
        let mut all = Vec::new();
        for (name, side, path, _) in sides.into_iter().filter(|s| *s.3 != Content::Missing) {
            let rev = match side {
                Side::Head => Some("HEAD".into()),
                Side::Rev { rev } => Some(rev.clone()),
                Side::Worktree => None,
                Side::Index => return None,
            };
            let (repo, path) = (doc.repo.clone(), path.clone());
            let source = FileSource::Repo { repo, rev, path };
            let read = content::tab(cx, scope.clone(), source, false);
            let read = Interest::observe_view(read, true, |_, cx| cx.notify(), cx);
            all.push((name, read));
        }
        Some(Self(all))
    }

    pub(super) fn draw(&self, scope: &Scope, cx: &App) -> impl IntoElement + use<> {
        let sides = self.0.iter().map(|(name, read)| {
            let read = content::tab_value(read.read(cx), scope).map(|tab| tab.content);
            let body = match read {
                None => small("Reading the file…").faint().into_any_element(),
                Some(Ok(Loaded::Image(data))) => content::image(&data, name, cx).into_any_element(),
                Some(Ok(Loaded::File(file))) => small(content::describe(&file)).into_any_element(),
                Some(Err(e)) => small(e).wraps().into_any_element(),
            };
            column()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(small(*name).dim())
                .child(div().flex_1().min_h_0().w_full().child(body))
        });
        let sides: Vec<_> = sides.collect();
        row()
            .size_full()
            .items_start()
            .gap(space::LG)
            .p(space::MD)
            .children(sides)
    }
}
