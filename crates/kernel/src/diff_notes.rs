use std::fmt::Write as _;

use detached_core::types::{DiffSide, Side};
use gpui::App;
use serde::{Deserialize, Serialize};

use crate::{doc::DiffDoc, ui_state};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Anchor {
    pub doc: DiffDoc,
    pub side: DiffSide,
    pub line: u32,
    pub source: String,
}

impl Anchor {
    pub fn location(&self) -> String {
        let (path, side) = match self.side {
            DiffSide::Old => (
                self.doc.orig_path.as_ref().unwrap_or(&self.doc.path),
                &self.doc.left,
            ),
            DiffSide::New => (&self.doc.path, &self.doc.right),
        };
        let side = match side {
            Side::Head => "HEAD",
            Side::Index => "index",
            Side::Worktree => "working tree",
            Side::Rev { rev } => rev,
        };
        format!("{path:?}:{} ({side})", self.line)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub anchor: Anchor,
    pub body: String,
}

pub struct Review(String);

impl Review {
    pub fn new(workspace: &str, session: &str) -> Self {
        Self(format!("review.notes.{workspace:?}.{session:?}"))
    }

    pub fn notes(&self, cx: &App) -> Vec<Note> {
        ui_state::get(&self.0, cx).unwrap_or_default()
    }

    pub fn save(&self, anchor: Anchor, body: &str, cx: &mut App) {
        let body = body.trim();
        if body.is_empty() {
            return;
        }
        let mut notes = self.notes(cx);
        if let Some(note) = notes.iter_mut().find(|note| note.anchor == anchor) {
            note.body = body.into();
        } else {
            notes.push(Note {
                anchor,
                body: body.into(),
            });
        }
        ui_state::set(&self.0, notes, cx);
    }

    pub fn resolve(&self, anchor: &Anchor, cx: &mut App) {
        let mut notes = self.notes(cx);
        notes.retain(|note| &note.anchor != anchor);
        ui_state::set(&self.0, notes, cx);
    }

    pub fn clear(&self, cx: &mut App) {
        ui_state::set(&self.0, Vec::<Note>::new(), cx);
    }

    /// Drops `sent`, but for those written anew since.
    pub fn sent(&self, sent: &[Note], cx: &mut App) {
        let mut notes = self.notes(cx);
        notes.retain(|note| !sent.contains(note));
        ui_state::set(&self.0, notes, cx);
    }

    pub fn prompt(&self, cx: &App) -> Option<String> {
        let notes = self.notes(cx);
        if notes.is_empty() {
            return None;
        }
        let mut prompt = String::from("Please address these notes on the changes.");
        for (i, note) in notes.iter().enumerate() {
            let a = &note.anchor;
            let _ = write!(
                prompt,
                "\n\n{}. Checkout {:?}, {}\n   Reviewed line: {:?}\n{}",
                i + 1,
                a.doc.repo,
                a.location(),
                a.source,
                note.body,
            );
        }
        Some(prompt)
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn batches_notes_by_session_and_keeps_them_until_resolved(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            ui_state::init(dir.path(), cx);
            let review = Review::new("workspace", "mission");
            let doc = DiffDoc {
                repo: "/trees/api".into(),
                path: "new.rs".into(),
                orig_path: Some("old.rs".into()),
                left: Side::Head,
                right: Side::Worktree,
            };
            let old = Anchor {
                doc: doc.clone(),
                side: DiffSide::Old,
                line: 4,
                source: "old line".into(),
            };
            let new = Anchor {
                doc: DiffDoc {
                    repo: "/trees/web".into(),
                    ..doc
                },
                side: DiffSide::New,
                line: 4,
                source: "new line".into(),
            };
            let mut pinned = old.clone();
            pinned.doc.left = Side::Rev {
                rev: "abc123".into(),
            };
            assert_eq!(pinned.location(), "\"old.rs\":4 (abc123)");
            review.save(old.clone(), "   ", cx);
            assert!(review.prompt(cx).is_none());
            review.save(old.clone(), "Replace me", cx);
            review.save(new.clone(), "Second note", cx);
            review.save(old.clone(), "  First note\nWith detail.  ", cx);
            let first = review.prompt(cx).unwrap();
            assert_eq!(
                first,
                "Please address these notes on the changes.\n\n\
                 1. Checkout \"/trees/api\", \"old.rs\":4 (HEAD)\n   \
                 Reviewed line: \"old line\"\nFirst note\nWith detail.\n\n\
                 2. Checkout \"/trees/web\", \"new.rs\":4 (working tree)\n   \
                 Reviewed line: \"new line\"\nSecond note"
            );
            ui_state::flush(cx);
            ui_state::init(dir.path(), cx);
            assert_eq!(review.prompt(cx), Some(first));
            assert!(Review::new("workspace", "other").prompt(cx).is_none());
            assert!(Review::new("other", "mission").prompt(cx).is_none());
            review.resolve(&old, cx);
            let notes = review.notes(cx);
            assert_eq!(notes.len(), 1);
            assert_eq!(notes[0].anchor, new);
            review.save(new.clone(), "Third note", cx);
            review.sent(&notes, cx);
            assert_eq!(review.notes(cx)[0].body, "Third note");
            review.sent(&review.notes(cx), cx);
            assert!(review.prompt(cx).is_none());
        });
    }
}
