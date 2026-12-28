//! What the log file tells of git: what failed, what took long, and the worktrees that come and go.

use std::path::Path;
use std::time::Duration;

use super::runner::{Kind, Output};
use crate::error::{Error, Result};
use crate::logger;

const LONG: Duration = Duration::from_secs(5);
/// These fail to say no.
const ASKS: [&str; 7] = [
    "check-ref-format",
    "rev-parse",
    "symbolic-ref",
    "cat-file",
    "check-ignore",
    "ls-files",
    "config",
];

/// Gives `done` back.
pub(super) fn tell(
    repo: &Path,
    args: &[&str],
    kind: Kind,
    took: Duration,
    done: Result<Output>,
) -> Result<Output> {
    let failed = match &done {
        Ok(done) if done.code == 0 => None,
        Ok(done) if done.code == 1 && done.stderr.trim().is_empty() => None,
        Ok(_) if kind == Kind::Read && args.iter().any(|a| ASKS.contains(a)) => None,
        // The folder is gone, and what reads it finds that out.
        Ok(done) if kind == Kind::Read && done.stderr.contains("cannot change to") => None,
        Ok(done) => {
            let last: Vec<_> = done.stderr.trim().lines().rev().take(5).collect();
            let last: Vec<_> = last.into_iter().rev().collect();
            Some(format!(
                "exited with code {}: {}",
                done.code,
                last.join("\n")
            ))
        }
        Err(Error::Cancelled | Error::OutputLimit { .. }) => None,
        Err(e) => Some(format!("failed: {e}")),
    };
    let at = repo.display();
    if let Some(why) = failed {
        let what = shown(args);
        logger::again("git", format!("git {what} in {at} {why}"));
    } else if done.is_ok()
        && let ["worktree", what @ ("add" | "remove"), rest @ ..] = args
    {
        let tree = rest.iter().find(|a| Path::new(a).is_absolute());
        let tree = tree.unwrap_or(&"");
        logger::info("git", format!("Worktree {what}: {tree}, of {at}"));
    }
    if took > LONG {
        let (what, took) = (shown(args), logger::took(took));
        logger::info("git", format!("git {what} in {at} took {took}"));
    }
    done
}

/// Without the words a person wrote, which come after these.
fn shown(args: &[&str]) -> String {
    let own =
        |a: &&&str| !matches!(**a, "-m" | "-F" | "-e" | "-S" | "-G") && !a.starts_with("--grep");
    let mut shown = args.iter().take_while(own).copied().collect::<Vec<_>>();
    shown.truncate(12);
    shown.join(" ")
}

#[cfg(test)]
mod tests {
    use crate::git::runner::{self, Opts};
    use crate::git::testutil::Sandbox;
    use crate::testutil::logged;

    use super::*;

    #[test]
    fn a_command_that_fails_is_told_without_the_words_of_its_message() {
        let said = logged();
        let sb = Sandbox::new();
        let repo = sb.clone_pair("told");
        let run = |args: &[&str], kind| {
            let opts = Opts::default();
            runner::run(&sb.state.env(), &repo, args, kind, opts).unwrap()
        };
        run(
            &["merge", "-q", "-m", "private words", "no-branch"],
            Kind::Write,
        );
        run(&["rev-parse", "--verify", "no-ref"], Kind::Read);
        let tree = sb.path("told-tree");
        let tree = tree.to_str().unwrap();
        run(&["worktree", "add", "-qb", "side", tree], Kind::Write);
        let said = said();
        let here: Vec<_> = said.lines().filter(|l| l.contains("/told")).collect();
        let [merge, made] = here[..] else {
            panic!("{here:?}");
        };
        assert!(merge.contains("git merge -q in ") && merge.contains("exited with code 1: "));
        assert!(
            merge.contains("no-branch - not something we can merge"),
            "{merge}"
        );
        assert!(
            made.contains(&format!("Worktree add: {tree}, of ")),
            "{made}"
        );
        assert!(!said.contains("private words"));
    }
}
