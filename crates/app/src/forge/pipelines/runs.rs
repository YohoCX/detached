//! Keeps the heights and the place of a list as its rows change.

use std::ops::Range;

use gpui_kit::{ListAlignment, ListState};
use kit::tokens::window;

/// A top-aligned variable-height list state with standard overdraw.
pub fn top_list() -> ListState {
    ListState::new(0, ListAlignment::Top, window::rail())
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

/// Syncs a variable-height `ListState` to `next`: only the changed span is measured again, and rows
/// that changed one for one keep the list's place.
pub fn sync_list<K: PartialEq>(list: &ListState, prev: &mut Vec<K>, next: Vec<K>) {
    let (range, added) = diff_span(prev, &next);
    if range.len() == added {
        list.remeasure_items(range);
    } else {
        list.splice(range, added);
    }
    *prev = next;
}

#[cfg(test)]
mod tests {
    use gpui_kit::{ListOffset, px};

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
    fn rows_that_only_change_keep_the_place_of_the_list() {
        let list = top_list();
        let mut keys = Vec::new();
        sync_list(&list, &mut keys, (0..9).collect());
        list.scroll_to(ListOffset {
            item_ix: 5,
            offset_in_item: px(7.),
        });
        sync_list(&list, &mut keys, (10..19).collect());
        assert_eq!(list.logical_scroll_top().item_ix, 5);
        sync_list(&list, &mut keys, (9..19).collect());
        assert_eq!(list.logical_scroll_top().item_ix, 6);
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
