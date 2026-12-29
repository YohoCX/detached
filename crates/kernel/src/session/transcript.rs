use super::{Item, Session, Snapshot};
use crate::calls::invalid;
use detached_core::error::Result;
use gpui::App;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

pub(crate) type ChatDeltas = BTreeMap<String, BTreeMap<String, Transcript>>;

/// A session's rows; whoever takes them to write counts as having changed them.
#[derive(Debug, Default)]
pub struct Rows {
    items: Vec<Item>,
    writes: u64,
}

impl Rows {
    /// Moves with each change of any row.
    pub fn writes(&self) -> u64 {
        self.writes
    }
}

impl Deref for Rows {
    type Target = Vec<Item>;

    fn deref(&self) -> &Vec<Item> {
        &self.items
    }
}

impl DerefMut for Rows {
    fn deref_mut(&mut self) -> &mut Vec<Item> {
        self.writes += 1;
        &mut self.items
    }
}

#[derive(Default)]
pub(crate) struct Transcripts {
    pub(crate) chats: ChatDeltas,
    sessions: HashMap<(String, String), Baseline>,
}

#[derive(Default)]
struct Baseline {
    items: Vec<Item>,
    revision: u64,
    /// The writes to the rows and, of them, the appends to the last one, as of `items`.
    read: (u64, u64),
    seen: bool,
}

impl Transcripts {
    pub(crate) fn capture(&mut self, owner: &str, s: &Session, cx: &App) -> Snapshot {
        let previous = self
            .sessions
            .entry((owner.into(), s.entry_id.clone()))
            .or_default();
        previous.seen = true;
        let items = previous.follow(&s.items, s.last_item_rev);
        Snapshot::capture(s, Some(items), cx)
    }

    pub(crate) fn chat(&mut self, owner: &str, s: &Session, cx: &App) -> Snapshot {
        let mut snapshot = self.capture(owner, s, cx);
        if let Some(items) = snapshot.items.take().filter(|items| items.delta.is_some()) {
            self.chats
                .entry(owner.into())
                .or_default()
                .insert(s.entry_id.clone(), items);
        }
        snapshot
    }

    pub(crate) fn retain_seen(&mut self) {
        self.sessions.retain(|_, s| std::mem::take(&mut s.seen));
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Transcript {
    revision: u64,
    delta: Option<Arc<Delta>>,
}

// Only the resulting revision identifies the content of a captured snapshot.
impl PartialEq for Transcript {
    fn eq(&self, other: &Self) -> bool {
        self.revision == other.revision
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Delta {
    base: u64,
    keep: usize,
    edits: Vec<(usize, Edit)>,
    rows: Vec<Item>,
}

#[derive(Clone, Serialize, Deserialize)]
enum Edit {
    Append { bytes: usize, text: String },
    Replace(Box<Item>),
}

fn text(item: &mut Item) -> Option<&mut String> {
    match item {
        Item::User(t) | Item::Text(t) | Item::Thought(t) => Some(t),
        _ => None,
    }
}

impl Baseline {
    fn follow(&mut self, rows: &Rows, appends: u64) -> Transcript {
        let before = std::mem::replace(&mut self.read, (rows.writes, appends));
        let from = match rows.writes - before.0 {
            0 => rows.len(),
            writes if writes == appends - before.1 => rows.len().saturating_sub(1),
            _ => 0,
        };
        self.diff(rows, from)
    }

    /// Rows before `from` did not change.
    fn diff(&mut self, items: &[Item], from: usize) -> Transcript {
        let keep = self.items.len().min(items.len());
        let mut edits = Vec::new();
        let pairs = self.items.iter_mut().zip(items).enumerate();
        for (index, (old, new)) in pairs.skip(from) {
            if old == new {
                continue;
            }
            let edit = match (&mut *old, new) {
                (Item::User(a), Item::User(b))
                | (Item::Text(a), Item::Text(b))
                | (Item::Thought(a), Item::Thought(b))
                    if b.starts_with(a.as_str()) =>
                {
                    let bytes = a.len();
                    a.push_str(&b[bytes..]);
                    Edit::Append {
                        bytes,
                        text: b[bytes..].into(),
                    }
                }
                (a, b) => {
                    a.clone_from(b);
                    Edit::Replace(Box::new(b.clone()))
                }
            };
            edits.push((index, edit));
        }
        let delta = (self.revision == 0 || self.items.len() != items.len() || !edits.is_empty())
            .then(|| {
                self.items.truncate(keep);
                self.items.extend_from_slice(&items[keep..]);
                let base = self.revision;
                self.revision += 1;
                Arc::new(Delta {
                    base,
                    keep,
                    edits,
                    rows: items[keep..].into(),
                })
            });
        Transcript {
            revision: self.revision,
            delta,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ItemChange {
    None,
    LastDelta,
    Structural,
}

impl Transcript {
    pub(super) fn apply(self, items: &mut Vec<Item>, revision: &mut u64) -> Result<ItemChange> {
        if let Some(delta) = self.delta {
            let Delta {
                base,
                keep,
                edits,
                rows,
            } = Arc::unwrap_or_clone(delta);
            if self.revision.checked_sub(1) != Some(base)
                || (base != 0 && base != *revision)
                || keep > items.len()
                || (base == 0 && keep != 0)
            {
                return Err(invalid());
            }
            let mut previous = None;
            for (index, edit) in &edits {
                if *index >= keep || previous.is_some_and(|i| i >= *index) {
                    return Err(invalid());
                }
                if let Edit::Append { bytes, .. } = edit
                    && text(&mut items[*index]).is_none_or(|s| s.len() != *bytes)
                {
                    return Err(invalid());
                }
                previous = Some(*index);
            }
            let mut structural = keep != items.len() || !rows.is_empty();
            let mut last_delta = false;
            let last = items.len().checked_sub(1);
            items.truncate(keep);
            for (index, edit) in edits {
                match edit {
                    Edit::Append { text: more, .. } => {
                        let stream_tail = Some(index) == last
                            && matches!(items.get(index), Some(Item::Text(_) | Item::Thought(_)));
                        if let Some(s) = text(&mut items[index]) {
                            let was_blank = s.trim_start().is_empty();
                            s.push_str(&more);
                            if stream_tail && (!was_blank || s.trim_start().is_empty()) {
                                last_delta |= !more.is_empty();
                            } else {
                                structural = true;
                            }
                        }
                    }
                    Edit::Replace(new) => {
                        items[index] = *new;
                        structural = true;
                    }
                }
            }
            items.extend(rows);
            *revision = self.revision;
            Ok(if structural {
                ItemChange::Structural
            } else if last_delta {
                ItemChange::LastDelta
            } else {
                ItemChange::None
            })
        } else if self.revision != *revision {
            Err(invalid())
        } else {
            Ok(ItemChange::None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_appends_stay_small_as_the_transcript_grows() {
        for size in [8, 8 << 20] {
            let mut host = vec![
                Item::Note("n".repeat(size)),
                Item::Text("é".repeat(size / 2)),
            ];
            let mut before = Baseline::default();
            let (mut mirror, mut revision) = (Vec::new(), 0);
            before
                .diff(&host, 0)
                .apply(&mut mirror, &mut revision)
                .unwrap();
            text(&mut host[1]).unwrap().push_str(" 🐈");
            host.push(Item::Note("done".into()));
            let bytes = crate::calls::encode(&before.diff(&host, 0)).unwrap();
            assert!(
                bytes.len() < 200,
                "{} bytes for a {size}-byte row",
                bytes.len()
            );
            crate::calls::decode::<Transcript>(&bytes)
                .unwrap()
                .apply(&mut mirror, &mut revision)
                .unwrap();
            assert_eq!(mirror, host);
        }
    }

    #[test]
    fn only_the_rows_written_since_the_last_look_are_compared() {
        let mut rows = Rows::default();
        rows.extend([Item::Note("first".into()), Item::Text("tail".into())]);
        let mut before = Baseline::default();
        before.follow(&rows, 0);
        // What a full comparison would find and send.
        before.items[0] = Item::Note("other".into());
        assert!(before.follow(&rows, 0).delta.is_none());

        text(rows.last_mut().unwrap()).unwrap().push_str(" more");
        let tail = before.follow(&rows, 1).delta.unwrap();
        assert_eq!(tail.edits.len(), 1);
        assert!(matches!(&tail.edits[0], (1, Edit::Append { text, .. }) if text == " more"));

        rows[1] = Item::Note("written".into());
        let all = before.follow(&rows, 1).delta.unwrap();
        assert_eq!(all.edits.len(), 2);
    }

    #[test]
    fn skipped_edit_requires_a_reset_that_preserves_old_rows() {
        let mut host = vec![
            Item::Note("earlier".into()),
            Item::Thought("old".into()),
            Item::Text("tail".into()),
        ];
        let mut before = Baseline::default();
        let (mut mirror, mut revision) = (Vec::new(), 0);
        before
            .diff(&host, 0)
            .apply(&mut mirror, &mut revision)
            .unwrap();
        host[0] = Item::Error("edited".into());
        host.truncate(2);
        let missed = before.diff(&host, 0);
        host.push(Item::Text("new".into()));
        let next = before.diff(&host, 0);
        assert!(next.clone().apply(&mut mirror, &mut revision).is_err());
        missed.apply(&mut mirror, &mut revision).unwrap();
        next.apply(&mut mirror, &mut revision).unwrap();
        assert_eq!(mirror, host);
        host.remove(0);
        Baseline::default()
            .diff(&host, 0)
            .apply(&mut mirror, &mut revision)
            .unwrap();
        assert_eq!(mirror, host);
    }

    #[test]
    fn apply_classifies_tail_text_appends_separately_from_structural_changes() {
        let mut host = vec![Item::User("hi".into()), Item::Text(" ".into())];
        let mut before = Baseline::default();
        let (mut mirror, mut revision) = (Vec::new(), 0);
        assert_eq!(
            before
                .diff(&host, 0)
                .apply(&mut mirror, &mut revision)
                .unwrap(),
            ItemChange::Structural
        );
        // No-op diff.
        assert_eq!(
            before
                .diff(&host, 0)
                .apply(&mut mirror, &mut revision)
                .unwrap(),
            ItemChange::None
        );
        // Blank tail becoming visible is structural.
        text(&mut host[1]).unwrap().push_str("hello");
        assert_eq!(
            before
                .diff(&host, 0)
                .apply(&mut mirror, &mut revision)
                .unwrap(),
            ItemChange::Structural
        );
        // Subsequent append to the non-blank tail is a delta only.
        text(&mut host[1]).unwrap().push_str(" world");
        assert_eq!(
            before
                .diff(&host, 0)
                .apply(&mut mirror, &mut revision)
                .unwrap(),
            ItemChange::LastDelta
        );
        // Pushing a new row is structural.
        host.push(Item::Thought("step".into()));
        assert_eq!(
            before
                .diff(&host, 0)
                .apply(&mut mirror, &mut revision)
                .unwrap(),
            ItemChange::Structural
        );
        // Appending to the trailing thought is a delta only.
        text(&mut host[2]).unwrap().push_str(" 2");
        assert_eq!(
            before
                .diff(&host, 0)
                .apply(&mut mirror, &mut revision)
                .unwrap(),
            ItemChange::LastDelta
        );
        // Appending to a non-tail row is structural.
        text(&mut host[1]).unwrap().push('!');
        assert_eq!(
            before
                .diff(&host, 0)
                .apply(&mut mirror, &mut revision)
                .unwrap(),
            ItemChange::Structural
        );
    }
}
