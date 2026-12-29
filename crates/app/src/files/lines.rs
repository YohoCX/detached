//! The runs of changed lines in a patch: what is on the other side of a line, and what is next.

use kit::diff::{Line, Side};

/// A side without lines has end 0 and the line before the change as its start.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LineChange {
    pub(super) old: (usize, usize),
    pub(super) new: (usize, usize),
}

pub(super) fn count((start, end): (usize, usize)) -> usize {
    if end > 0 { end - start + 1 } else { 0 }
}

/// The changes of core's patch, which is the whole file as one hunk.
pub(super) fn line_changes(patch: &str) -> Vec<LineChange> {
    let mut out = vec![];
    let (mut old, mut new) = (1, 1);
    // Where the run being read starts, and how many lines it takes away and adds.
    let mut run: Option<[usize; 4]> = None;
    let mut close = |run: &mut Option<[usize; 4]>| {
        if let Some([old, new, gone, added]) = run.take() {
            let span = |start: usize, n: usize| match n {
                0 => (start - 1, 0),
                _ => (start, start + n - 1),
            };
            out.push(LineChange {
                old: span(old, gone),
                new: span(new, added),
            });
        }
    };
    for line in patch.lines().skip_while(|l| !l.starts_with("@@")) {
        match line.as_bytes().first() {
            Some(b'-') => {
                run.get_or_insert([old, new, 0, 0])[2] += 1;
                old += 1;
            }
            Some(b'+') => {
                run.get_or_insert([old, new, 0, 0])[3] += 1;
                new += 1;
            }
            Some(b' ') => {
                close(&mut run);
                (old, new) = (old + 1, new + 1);
            }
            _ => {}
        }
    }
    close(&mut run);
    out
}

/// The other side's number of an unchanged `line`; None inside a change.
pub(super) fn other_line(changes: &[LineChange], line: Line) -> Option<usize> {
    let mut delta = 0isize;
    for change in changes {
        let (here, there) = match line.side {
            Side::Old => (change.old, change.new),
            Side::New => (change.new, change.old),
        };
        if (here.0..=here.1).contains(&line.number) {
            return None;
        }
        // A side without lines has the change after its start line.
        if here.0.max(here.1) < line.number {
            delta += count(there) as isize - count(here) as isize;
        }
    }
    line.number.checked_add_signed(delta)
}

/// Where each change starts: its first new line, or its first old line when it only deletes.
pub(super) fn starts(changes: &[LineChange]) -> Vec<Line> {
    let start = |change: &LineChange| match change.new.1 {
        0 => Line::new(Side::Old, change.old.0),
        _ => Line::new(Side::New, change.new.0),
    };
    changes.iter().map(start).collect()
}

/// A line's place in the patch: by its new line, a deleted line just before the new lines after it.
pub(super) fn order(changes: &[LineChange], line: Line) -> (usize, bool) {
    if line.side == Side::New {
        return (line.number, true);
    }
    if let Some(new) = other_line(changes, line) {
        return (new, true);
    }
    let change = changes
        .iter()
        .find(|c| (c.old.0..=c.old.1).contains(&line.number));
    change.map_or((line.number, true), |c| {
        (c.new.0 + usize::from(c.new.1 == 0), false)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(old: (usize, usize), new: (usize, usize)) -> LineChange {
        LineChange { old, new }
    }

    fn old(number: usize) -> Line {
        Line::new(Side::Old, number)
    }

    fn new(number: usize) -> Line {
        Line::new(Side::New, number)
    }

    #[test]
    fn pairs_unchanged_lines_across_the_diff() {
        // Old 3 changed into new 3; old 6–7 removed; new 9–10 added after old 10.
        let changes = [
            change((3, 3), (3, 3)),
            change((6, 7), (5, 0)),
            change((10, 0), (9, 10)),
        ];
        let of_new = [1, 3, 5, 6, 8, 9, 11].map(|n| other_line(&changes, new(n)));
        let of_old = [3, 5, 6, 8, 10, 11].map(|n| other_line(&changes, old(n)));
        assert_eq!(
            of_new,
            [Some(1), None, Some(5), Some(8), Some(10), None, Some(11)]
        );
        assert_eq!(of_old, [None, Some(5), None, Some(6), Some(8), Some(11)]);
    }

    #[test]
    fn reads_the_changes_of_a_whole_file_patch() {
        let patch = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1,11 +1,11 @@\n 1\n 2\n-3\n+3x\n 4\n-6\n-7\n 8\n 9\n 10\n+9\n+10\n 11\n\\ No newline at end of file\n";
        let changes = [
            change((3, 3), (3, 3)),
            change((5, 6), (4, 0)),
            change((9, 0), (8, 9)),
        ];
        assert_eq!(line_changes(patch), changes);
        assert_eq!(starts(&changes), [new(3), old(5), new(8)]);
        let added = "--- /dev/null\n+++ b/f\n@@ -0,0 +1,2 @@\n+a\n+b\n";
        assert_eq!(line_changes(added), [change((0, 0), (1, 2))]);
    }

    #[test]
    fn orders_deleted_lines_before_the_new_lines_after_them() {
        let changes = [change((3, 3), (3, 3)), change((6, 7), (5, 0))];
        let at = |line| order(&changes, line);
        assert!(at(old(3)) < at(new(3)));
        assert!(at(new(5)) < at(old(6)));
        assert!(at(old(7)) < at(new(6)));
        assert_eq!(at(old(8)), at(new(6)));
    }
}
