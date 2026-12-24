//! Programs that run the command after them.

use super::assignment;

/// The runners, each with its one-letter flags that take a value.
const RUNNERS: &[(&str, &str)] = &[
    ("sudo", "CDghpRrTtUu"),
    ("doas", "Cu"),
    ("env", "CPu"),
    ("command", ""),
    ("builtin", ""),
    ("exec", "a"),
    ("time", "fo"),
    ("nohup", ""),
    ("setsid", ""),
    ("nice", "n"),
    ("ionice", "cn"),
    ("stdbuf", "eio"),
    ("caffeinate", "tw"),
    ("timeout", "ks"),
    ("gtimeout", "ks"),
    ("xargs", "adEIJLnPRSs"),
    ("npx", "cp"),
    ("bunx", "p"),
    ("pnpx", "cp"),
];
const LONG_VALUES: &[&str] = &["--signal", "--kill-after", "--package", "--user", "--unset"];

/// What the runners before a command change for it.
#[derive(Default)]
pub(super) struct Run {
    /// Its last arguments come from a pipe.
    pub piped: bool,
    /// The folders it is run in, each from the one before.
    pub dirs: Vec<String>,
}

/// Takes `env`, `sudo`, `timeout 5` and the like off.
pub(super) fn unwrap(words: &mut Vec<String>) -> Run {
    let mut run = Run::default();
    while let Some(first) = words.first() {
        let name = first.rsplit('/').next().unwrap_or(first);
        let looks_up = name == "command" && words.get(1).is_some_and(|w| w == "-v" || w == "-V");
        let Some((runner, values)) = RUNNERS.iter().find(|(r, _)| *r == name && !looks_up) else {
            break;
        };
        run.piped |= *runner == "xargs";
        let folder = match *runner {
            "env" => "-C",
            "sudo" => "-D",
            _ => "--chdir",
        };
        let mut at = 1;
        while let Some(word) = words.get(at) {
            let short = |flag: &str| flag.len() == 1 && values.contains(flag);
            if word == folder || word == "--chdir" {
                run.dirs.extend(words.get(at + 1).cloned());
                at += 2;
            } else if word.strip_prefix('-').is_some_and(short)
                || LONG_VALUES.contains(&word.as_str())
            {
                at += 2;
            } else if word.starts_with('-') || assignment(word) {
                run.dirs
                    .extend(word.strip_prefix("--chdir=").map(String::from));
                at += 1;
            } else {
                break;
            }
        }
        at += runner.ends_with("timeout") as usize;
        words.drain(..at.min(words.len()));
    }
    run
}

/// Takes the options of `git` itself off; the folders they lead to.
pub(super) fn git_folders(words: &mut Vec<String>) -> Vec<String> {
    let mut dirs = vec![];
    if words.first().is_none_or(|w| super::name(w) != "git") {
        return dirs;
    }
    let mut at = 1;
    while let Some(word) = words.get(at) {
        match word.as_str() {
            "-C" | "--git-dir" => {
                dirs.extend(words.get(at + 1).cloned());
                at += 2;
            }
            "-c" | "--work-tree" | "--namespace" | "--exec-path" => at += 2,
            w if w.starts_with('-') => {
                dirs.extend(w.strip_prefix("--git-dir=").map(String::from));
                at += 1;
            }
            _ => break,
        }
    }
    words.drain(1..at.min(words.len()));
    dirs
}
