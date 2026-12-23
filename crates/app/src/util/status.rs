//! What happened to a file, as git tells it.

use detached_core::types::FileChange;
use kit::Tone;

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
    of(c.index, c.worktree, c.conflicted)
}

fn of(index: char, worktree: char, conflicted: bool) -> Status {
    let either = |x| index == x || worktree == x;
    if conflicted {
        Status::Conflict
    } else if index == '?' {
        Status::Untracked
    } else if either('A') {
        Status::Added
    } else if either('D') {
        Status::Deleted
    } else if matches!(index, 'R' | 'C') {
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

/// Of its letter.
pub fn tone(s: Status) -> Tone {
    match s {
        Status::Added | Status::Untracked => Tone::Good,
        Status::Deleted | Status::Conflict => Tone::Bad,
        Status::Renamed | Status::Modified => Tone::Dim,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_status() {
        let s: Vec<_> = [('A', 'M'), ('.', 'D'), ('R', '.'), ('M', 'M')]
            .map(|(i, w)| of(i, w, false))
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
        assert_eq!(of('?', '?', false), Status::Untracked);
        assert_eq!(letter(of('U', 'U', true)), "C");
        assert_eq!(letter(Status::Untracked), "U");
    }
}
