//! What the kit's diff shows of a file, followed while the file changes.

use detached_core::git::patch::FilePatch;
use detached_core::types::{Content, FileDiff};
use gpui_kit::{App, AppContext, Context, Entity, SharedString};
use kernel::doc::DiffDoc;
use kernel::resource::Interest;
use kit::diff::{File, Line, Mode, Side, State};
use kit::highlight::Language;

pub(crate) enum Shown {
    Reading,
    Diff,
    /// Why there is no diff to draw.
    Words(SharedString),
}

pub(crate) struct Patch {
    pub(crate) doc: Option<DiffDoc>,
    patch: Option<Interest<FilePatch>>,
    /// What `state` shows, by the patch it came from.
    pub(crate) of: Option<FilePatch>,
    pub(crate) shown: Shown,
    pub(crate) state: Entity<State>,
    /// The line to open at in place of the first change.
    at: Option<Line>,
}

fn landed(this: &mut Patch, cx: &mut Context<Patch>) {
    this.landed(cx);
}

/// The first line that differs.
fn first_change(patch: &str) -> Option<Line> {
    let (mut old, mut new) = (1, 1);
    let body = patch.lines().skip_while(|l| !l.starts_with("@@")).skip(1);
    for line in body {
        match line.as_bytes().first() {
            Some(b'-') => return Some(Line::new(Side::Old, old)),
            Some(b'+') => return Some(Line::new(Side::New, new)),
            _ => (old, new) = (old + 1, new + 1),
        }
    }
    None
}

fn content(side: &Content) -> &'static str {
    match side {
        Content::Binary => "a binary file",
        Content::TooLarge { .. } => "too large to show",
        Content::Missing => "not there",
        Content::Submodule { .. } => "a submodule",
        _ => "text",
    }
}

impl Patch {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        Self {
            doc: None,
            patch: None,
            of: None,
            shown: Shown::Reading,
            state: cx.new(|cx| State::new(Mode::Unified, cx)),
            at: None,
        }
    }

    /// Shows `doc` from `at`, or from its first change.
    pub(crate) fn show(&mut self, doc: Option<DiffDoc>, at: Option<Line>, cx: &mut Context<Self>) {
        if self.doc == doc && self.at == at {
            return;
        }
        self.patch = (doc.as_ref())
            .map(|doc| Interest::observe_view(super::changes::patch(cx, doc), true, landed, cx));
        self.doc = doc;
        self.at = at;
        self.of = None;
        self.shown = Shown::Reading;
        self.landed(cx);
    }

    pub(crate) fn split(&self, split: bool, cx: &mut App) {
        let mode = if split { Mode::Split } else { Mode::Unified };
        if self.state.read(cx).mode() != mode {
            self.state.update(cx, |state, cx| state.set_mode(mode, cx));
        }
    }

    /// The first line that differs.
    pub(crate) fn first_change(&self) -> Option<Line> {
        match self.of.as_ref()? {
            FilePatch::Patch(text) => first_change(text),
            _ => None,
        }
    }

    fn landed(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let (Some(doc), Some(patch)) = (&self.doc, &self.patch) else {
            return;
        };
        let Some(loaded) = patch.loaded(cx) else {
            return;
        };
        let Some(patch) = loaded.value.clone() else {
            if let Some(error) = &loaded.error {
                self.shown = Shown::Words(error.clone().into());
            }
            return;
        };
        if self.of.as_ref() == Some(&patch) {
            return;
        }
        let first = self.of.is_none();
        let language = Language::of_path(&doc.path);
        let file = match &patch {
            FilePatch::Patch(text) => File::parse(text, language).map_err(|e| e.to_string()),
            FilePatch::Unchanged(text) => Ok(File::unchanged(text, language)),
            FilePatch::Sides(FileDiff {
                right: Content::Conflicted { .. },
                ..
            }) => Err("It has conflicts to resolve.".into()),
            FilePatch::Sides(sides) => {
                let (left, right) = (content(&sides.left), content(&sides.right));
                Err(format!("Before it was {left}, now it is {right}."))
            }
        };
        self.of = Some(patch);
        self.shown = match file {
            Ok(file) => {
                let to = self.at.or_else(|| self.first_change()).filter(|_| first);
                self.state.update(cx, |state, cx| {
                    state.set_file(file, cx);
                    if let Some(line) = to {
                        // Some of what is before the line shows too.
                        let from = Line::new(line.side, line.number.saturating_sub(4).max(1));
                        state.scroll_to(from, cx);
                    }
                });
                Shown::Diff
            }
            Err(why) => Shown::Words(why.into()),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_opens_at_its_first_change() {
        let at = |patch: &str| first_change(patch).map(|l| (l.side, l.number));
        let head = "--- a/f\n+++ b/f\n@@ -1,3 +1,3 @@\n";
        assert_eq!(at(&format!("{head} a\n-b\n+c\n")), Some((Side::Old, 2)));
        assert_eq!(at(&format!("{head} a\n b\n+c\n")), Some((Side::New, 3)));
        assert_eq!(at(&format!("{head} a\n")), None);
    }
}
