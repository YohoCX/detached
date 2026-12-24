//! Where a script's commands run, as `cd` and its kin lead.

use std::mem::swap;
use std::path::{Path, PathBuf};

use super::{Cmd, Next, Parser, path};

#[derive(Clone, Default)]
pub(super) struct Spot {
    pub dir: PathBuf,
    /// Where it may be instead, when the script does not tell.
    pub or: Option<PathBuf>,
}

#[derive(Clone, Default)]
pub(super) struct Place {
    pub at: Spot,
    /// The script's own folder.
    own: PathBuf,
    /// Where `cd -` leads.
    back: Spot,
    /// What `pushd` left.
    stack: Vec<Spot>,
}

impl Place {
    pub fn new(dir: &Path) -> Place {
        let at = Spot {
            dir: dir.into(),
            or: None,
        };
        Place {
            own: dir.into(),
            back: at.clone(),
            at,
            stack: vec![],
        }
    }
}

impl Parser {
    /// Whether the command after `by` is passed over, as after the `&&` of a `cd` that failed.
    pub(super) fn passed_over(&self, by: Next) -> bool {
        matches!(
            (by, self.went),
            (Next::And, Some(false)) | (Next::Or, Some(true))
        )
    }

    /// Follows `cd`, `pushd` or `popd`; whether it succeeds, where that can be told.
    pub(super) fn go(&mut self, words: &[String]) -> Option<bool> {
        let place = &mut self.place;
        let to = words[1..]
            .iter()
            .find(|w| *w == "-" || !w.starts_with(['-', '+']));
        let to = match (words[0].as_str(), to.map(String::as_str)) {
            ("popd", _) => {
                place.at = place.stack.pop()?;
                return None;
            }
            ("pushd", None) => {
                swap(place.stack.last_mut()?, &mut place.at);
                return None;
            }
            (_, Some("-")) => {
                swap(&mut place.back, &mut place.at);
                return None;
            }
            (_, to) => to.unwrap_or("~"),
        };
        let Some((at, sure)) = self.lead(to) else {
            return Some(false);
        };
        let from = std::mem::replace(&mut self.place.at, at);
        if words[0] == "pushd" {
            self.place.stack.push(from.clone());
        }
        self.place.back = from;
        sure.then_some(true)
    }

    /// Where the folder `to` leads from here, and whether it is there; None when it is not and
    /// nothing in the script could have made it.
    pub(super) fn lead(&self, to: &str) -> Option<(Spot, bool)> {
        let Spot { dir, or } = self.place.at.clone();
        if to.contains(['$', '*', '?', '{']) {
            let or = Some(self.place.own.clone()).filter(|own| *own != dir);
            return Some((Spot { dir, or }, false));
        }
        let to = path(&dir, to);
        if to.is_dir() {
            return Some((Spot { dir: to, or }, true));
        }
        let or = if self.names(&to, true) {
            None
        } else if !dir.is_dir() {
            or
        } else if self.names(&to, false) {
            Some(dir)
        } else {
            return None;
        };
        Some((Spot { dir: to, or }, false))
    }

    /// Whether a command so far names the missing folder `to`, as `mkdir` does; with `repo`, one
    /// that makes a repository there.
    fn names(&self, to: &Path, repo: bool) -> bool {
        let missing: Vec<_> = (to.ancestors().take_while(|a| !a.exists()))
            .filter_map(Path::file_name)
            .collect();
        let makes = |cmd: &&Cmd| !repo || cmd.has(&["clone", "worktree", "init"]);
        self.out.iter().filter(makes).any(|cmd| {
            cmd.words.iter().skip(1).any(|word| {
                let made = path(&cmd.dir, word.trim_end_matches(".git"));
                made.starts_with(to) || made.file_name().is_some_and(|n| missing.contains(&n))
            })
        })
    }
}
