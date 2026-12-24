//! Programs that run the command after them.

use super::assignment;

const RUNNERS: &[&str] = &[
    "sudo",
    "doas",
    "env",
    "command",
    "builtin",
    "exec",
    "nohup",
    "setsid",
    "nice",
    "ionice",
    "stdbuf",
    "caffeinate",
    "timeout",
    "gtimeout",
    "xargs",
    "npx",
    "bunx",
    "pnpx",
];
/// The runners' flags that take a value.
const RUNNER_VALUES: &[&str] = &[
    "-u",
    "-g",
    "-C",
    "-p",
    "-k",
    "-s",
    "-n",
    "-I",
    "-P",
    "-L",
    "-d",
    "-c",
    "--signal",
    "--kill-after",
    "--package",
];

/// Takes `env`, `sudo`, `timeout 5` and the like off; whether one took its arguments from a pipe.
pub(super) fn unwrap(words: &mut Vec<String>) -> bool {
    let mut piped = false;
    while let Some(runner) = words.first().map(|w| w.rsplit('/').next().unwrap_or(w)) {
        let looks_up = runner == "command" && words.get(1).is_some_and(|w| w.starts_with("-"));
        if !RUNNERS.contains(&runner) || looks_up {
            break;
        }
        let timed = runner.ends_with("timeout");
        piped |= runner == "xargs";
        let mut at = 1;
        while let Some(word) = words.get(at) {
            if RUNNER_VALUES.contains(&word.as_str()) {
                at += 2;
            } else if word.starts_with('-') || assignment(word) {
                at += 1;
            } else {
                break;
            }
        }
        words.drain(..(at + timed as usize).min(words.len()));
    }
    piped
}
