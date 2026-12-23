//! A list of rows of different heights that keeps its place while they change.

use std::ops::Range;

use gpui_kit::{ListAlignment, ListState};
use kit::tokens::height;

/// A top-aligned variable-height list state that draws a few rows beyond its edges.
pub(super) fn top_list() -> ListState {
    ListState::new(0, ListAlignment::Top, height::row() * 6.)
}

/// Minimal `(replaced_range, inserted_count)` splice turning `prev` into `next`.
fn diff_span<K: PartialEq>(prev: &[K], next: &[K]) -> (Range<usize>, usize) {
    let pre = prev.iter().zip(next).take_while(|(a, b)| a == b).count();
    let suf = prev[pre..]
        .iter()
        .rev()
        .zip(next[pre..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let old_end = prev.len() - suf;
    let added = next.len() - pre - suf;
    (pre..old_end, added)
}

/// Syncs a variable-height `ListState` to `next`, splicing only the changed span so unchanged
/// items keep their measured heights and scroll position.
pub(super) fn sync_list<K: PartialEq>(list: &ListState, prev: &mut Vec<K>, next: Vec<K>) {
    let (range, added) = diff_span(prev, &next);
    if !range.is_empty() || added != 0 {
        list.splice(range, added);
    }
    *prev = next;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_minimal_diff_span_for_list_splices() {
        assert_eq!(diff_span(&[] as &[i32], &[1, 2, 3]), (0..0, 3));
        assert_eq!(diff_span(&[1, 2, 3], &[1, 2, 3]), (3..3, 0));
        assert_eq!(diff_span(&[1, 2, 3], &[0, 1, 2, 3]), (0..0, 1));
        assert_eq!(diff_span(&[1, 2, 3], &[1, 2, 3, 4]), (3..3, 1));
        assert_eq!(diff_span(&[0, 1, 2, 3], &[0, 1, 9, 3]), (2..3, 1));
        assert_eq!(diff_span(&[0, 1, 9, 3], &[0, 1]), (2..4, 0));
        assert_eq!(diff_span(&[1, 1], &[1]), (1..2, 0));
        assert_eq!(diff_span(&[1], &[1, 1]), (1..1, 1));
        assert_eq!(diff_span(&[1, 2, 1], &[1]), (1..3, 0));
        assert_eq!(diff_span(&[1, 2, 3], &[]), (0..3, 0));
    }

    #[test]
    fn syncs_list_state_on_key_changes() {
        let list = top_list();
        let mut keys = Vec::new();
        for next in [
            vec![1, 2, 3],
            vec![1, 2, 3],
            vec![0, 1, 2, 3],
            vec![0, 1, 9, 3],
            vec![0, 1],
            vec![1, 1],
            vec![1],
            vec![],
        ] {
            let expected = next.len();
            sync_list(&list, &mut keys, next);
            assert_eq!(list.item_count(), expected);
            assert_eq!(keys.len(), expected);
        }
    }
}
