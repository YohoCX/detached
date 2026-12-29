//! What a command would write in a repository that is only read.

use std::path::{Path, PathBuf};

use super::command::{Scene, listed};
use super::shell::{self, Cmd};

/// Programs that change every file they are given; those of `ONTO` only the last one.
const CHANGES: &str = "rm, rmdir, mkdir, touch, truncate, tee, mv, chmod, chown, dd, sed, del, move, \
    set-content, add-content, clear-content, out-file, new-item, move-item, remove-item";
const ONTO: &str = "cp, ln, install, rsync, copy, copy-item";
/// Flags of a program whose value is no file.
const VALUED: &[(&str, &str)] = &[
    ("truncate", "-s"),
    ("touch", "-d, -t"),
    ("mkdir", "-m"),
    ("install", "-m, -o, -g"),
];
const BRANCH: &str = "-d, -D, -m, -M, -c, -C, -f, -u, --delete, --move, --copy, --force, \
    --set-upstream-to, --unset-upstream";
const TAG: &str = "-a, -s, -m, -F, -d, -f, --annotate, --sign, --delete, --force";

/// The files that `cmd` changes, or the folder of the repository that `git` does.
fn written(cmd: &Cmd) -> Vec<PathBuf> {
    let mut files = cmd.writes.clone();
    let program = cmd.words.first().map_or("", String::as_str);
    match program {
        "git" if git_writes(&cmd.words[1..]) => files.push(".".into()),
        _ if listed(CHANGES, program) || listed(ONTO, program) => files.extend(given(program, cmd)),
        _ => {}
    }
    // Where a variable leads that is not set here nobody knows.
    let known = files.iter().filter(|f| !f.starts_with('$'));
    known.map(|f| shell::path(&cmd.dir, f)).collect()
}

fn given(program: &str, cmd: &Cmd) -> Vec<String> {
    let has = |start: &str| cmd.words.iter().any(|w| w.starts_with(start));
    let valued = VALUED.iter().find(|(of, _)| *of == program);
    let is_value = |at: usize| valued.is_some_and(|(_, flags)| listed(flags, &cmd.words[at - 1]));
    let words = cmd.words.iter().enumerate().skip(1);
    let words = words.filter(|(at, w)| !w.is_empty() && !w.starts_with('-') && !is_value(*at));
    let mut words: Vec<_> = words.map(|(_, w)| w.clone()).collect();
    match program {
        "dd" => {
            let to = words.iter().filter_map(|w| w.strip_prefix("of="));
            words = to.map(String::from).collect();
        }
        "sed" if !has("-i") && !has("--in-place") => words.clear(),
        // Its first word is what to do, not a file.
        "chmod" | "chown" | "sed" if !words.is_empty() => _ = words.remove(0),
        _ => {}
    }
    if !listed(ONTO, program) {
        return words;
    }
    let to = cmd.value("-t").or(cmd.value("--target-directory"));
    match to.filter(|_| program != "rsync") {
        Some(to) => vec![to.into()],
        None if program == "ln" && words.len() == 1 => vec![".".into()],
        None => words.pop().into_iter().collect(),
    }
}

fn git_writes(args: &[String]) -> bool {
    let Some((sub, args)) = args.split_first() else {
        return false;
    };
    let first = args.first().map_or("", String::as_str);
    let has = |flags: &str| {
        let mut names = args.iter().filter_map(|a| a.split('=').next());
        names.any(|a| listed(flags, a))
    };
    // Without a flag that changes one, these only list.
    let names = |flags: &str| !first.is_empty() && !first.starts_with('-') || has(flags);
    match sub.as_str() {
        "branch" => names(BRANCH),
        "tag" => names(TAG),
        "stash" | "worktree" => !["list", "show"].contains(&first),
        "apply" => !has("--check, --stat, --numstat, --summary"),
        "add" | "clean" | "mv" | "push" | "rm" => !has("-n, --dry-run"),
        "commit" => !has("--dry-run"),
        "am" | "checkout" | "cherry-pick" | "merge" | "rebase" | "reset" | "restore" | "revert"
        | "switch" | "update-ref" => true,
        _ => false,
    }
}

impl Scene<'_> {
    /// Why the owner's settings keep the script from what it would write.
    pub fn refuses(&self, script: &str, dir: &Path) -> Option<String> {
        let all = shell::commands(script, dir);
        let here = all.iter().filter(|cmd| cmd.via.is_empty());
        here.flat_map(written)
            .find_map(|file| self.only_read(&file))
    }

    /// Why nothing may write to `file`.
    pub fn only_read(&self, file: &Path) -> Option<String> {
        let file = crate::os::real(file);
        let repo = file.ancestors().find(|dir| dir.join(".git").exists());
        let refused = crate::knowledge::require_writable(self.core, repo.unwrap_or(&file));
        refused.err().map(|e| e.to_string())
    }
}
