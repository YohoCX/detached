use std::ops::Range;

pub use detached_core::os::now;
use detached_core::types::FileChange;
use gpui_kit::{ListAlignment, ListState, px};

pub fn base_name(p: &str) -> &str {
    p.rsplit_once('/').map_or(p, |(_, b)| b)
}

pub fn dir_name(p: &str) -> &str {
    p.rsplit_once('/').map_or("", |(d, _)| d)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Conflict,
    Untracked,
    Added,
    Deleted,
    Renamed,
    Modified,
}

pub fn status_of(c: &FileChange) -> Status {
    let either = |x| c.index == x || c.worktree == x;
    if c.conflicted {
        Status::Conflict
    } else if c.index == '?' {
        Status::Untracked
    } else if either('A') {
        Status::Added
    } else if either('D') {
        Status::Deleted
    } else if matches!(c.index, 'R' | 'C') {
        Status::Renamed
    } else {
        Status::Modified
    }
}

pub fn letter(s: Status) -> &'static str {
    match s {
        Status::Modified => "M",
        Status::Renamed => "R",
        Status::Added => "A",
        Status::Deleted => "D",
        Status::Untracked => "U",
        Status::Conflict => "C",
    }
}

/// A span of seconds, coarse: "13 min", "2 h 5 min", "3 d 4 h".
pub fn span(s: i64) -> String {
    let m = s / 60;
    match m {
        ..1 => "under a minute".into(),
        1..60 => format!("{m} min"),
        60..1440 => format!("{} h {} min", m / 60, m % 60),
        _ => format!("{} d {} h", m / 1440, m % 1440 / 60),
    }
}

/// A top-aligned variable-height list state with standard overdraw.
pub fn top_list() -> ListState {
    ListState::new(0, ListAlignment::Top, px(200.))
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
pub fn sync_list<K: PartialEq>(list: &ListState, prev: &mut Vec<K>, next: Vec<K>) {
    let (range, added) = diff_span(prev, &next);
    if !range.is_empty() || added != 0 {
        list.splice(range, added);
    }
    *prev = next;
}

/// Matching for short lists (actions, branches, recent files); files are ranked in core.
pub mod fuzzy {
    pub struct Hit<'a, T> {
        pub item: &'a T,
        /// Char indices of the matched characters in the item's text.
        pub indices: Vec<usize>,
    }

    /// Case-insensitive subsequence match; tighter and earlier matches score higher.
    fn score(query: &str, text: &str) -> Option<(f64, Vec<usize>)> {
        let q: Vec<char> = query
            .chars()
            .filter(|c| !c.is_whitespace())
            .flat_map(char::to_lowercase)
            .collect();
        let mut indices = vec![];
        for (i, c) in text.chars().enumerate() {
            match q.get(indices.len()) {
                Some(&want) if c.to_lowercase().next() == Some(want) => indices.push(i),
                None => break,
                _ => {}
            }
        }
        if indices.len() < q.len() {
            return None;
        }
        let (Some(&first), Some(&last)) = (indices.first(), indices.last()) else {
            return Some((0.0, indices));
        };
        Some((first as f64 - last as f64 - first as f64 / 100.0, indices))
    }

    /// Matching items, best first; an empty query keeps them all in order.
    pub fn filter<'a, T>(
        items: &'a [T],
        query: &str,
        text: impl Fn(&T) -> &str,
    ) -> Vec<Hit<'a, T>> {
        let mut out: Vec<_> = items
            .iter()
            .filter_map(|item| {
                score(query, text(item)).map(|(s, indices)| (s, Hit { item, indices }))
            })
            .collect();
        out.sort_by(|a, b| b.0.total_cmp(&a.0));
        out.into_iter().map(|(_, hit)| hit).collect()
    }

    /// `text` split into runs, each marked whether its chars are at `indices`.
    pub fn segments(text: &str, indices: &[usize]) -> Vec<(String, bool)> {
        let mut out: Vec<(String, bool)> = vec![];
        for (i, c) in text.chars().enumerate() {
            let hit = indices.contains(&i);
            match out.last_mut() {
                Some((run, h)) if *h == hit => run.push(c),
                _ => out.push((c.to_string(), hit)),
            }
        }
        out
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn matches_subsequences_case_insensitively() {
            assert_eq!(score("gtf", "Go to File").unwrap().1, [0, 3, 6]);
            assert!(score("xyz", "Go to File").is_none());
            assert_eq!(score("", "anything"), Some((0.0, vec![])));
        }

        #[test]
        fn ranks_tighter_matches_first_and_keeps_order_for_an_empty_query() {
            let items = ["feature/login", "fix-logging", "main"];
            let names = |q| {
                filter(&items, q, |s| s)
                    .iter()
                    .map(|h| *h.item)
                    .collect::<Vec<_>>()
            };
            assert_eq!(names("log"), ["fix-logging", "feature/login"]);
            assert_eq!(names(""), items);
            assert_eq!(*filter(&["a-x-b-c", "abc"], "abc", |s| s)[0].item, "abc");
        }

        #[test]
        fn splits_text_into_highlight_runs() {
            assert_eq!(
                segments("main", &[0, 1]),
                [("ma".to_string(), true), ("in".to_string(), false)]
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(index: char, worktree: char) -> FileChange {
        FileChange {
            path: "p".into(),
            orig_path: None,
            index,
            worktree,
            conflicted: false,
        }
    }

    #[test]
    fn names_the_status() {
        let s: Vec<_> = [('A', 'M'), ('.', 'D'), ('R', '.'), ('M', 'M')]
            .map(|(i, w)| status_of(&change(i, w)))
            .into();
        assert_eq!(
            s,
            [
                Status::Added,
                Status::Deleted,
                Status::Renamed,
                Status::Modified
            ]
        );
        assert_eq!(status_of(&change('?', '?')), Status::Untracked);
        let conflict = FileChange {
            conflicted: true,
            ..change('U', 'U')
        };
        assert_eq!(letter(status_of(&conflict)), "C");
        assert_eq!(letter(Status::Untracked), "U");
    }

    #[test]
    fn names_base_and_dir() {
        assert_eq!(base_name("src/lib/a.ts"), "a.ts");
        assert_eq!(base_name("a.ts"), "a.ts");
        assert_eq!(dir_name("src/lib/a.ts"), "src/lib");
        assert_eq!(dir_name("a.ts"), "");
    }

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
