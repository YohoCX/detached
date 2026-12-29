//! Whose a running program is.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use super::Kind;
use super::command::Scene;
use super::shell::{self, Cmd};
use crate::env::Env;
use crate::os::{ProcessSnapshot, ProcessTree};

/// In the environment of everything a chat starts, with the name of its mission; it outlives the
/// agent that started the program.
pub(super) const MARK: &str = "DETACHED_MADE_BY";

/// `kill -- -1` stops all that it may, and the process 1 keeps all others running.
pub(super) const EVERYTHING: u32 = 1;

/// Programs that only read, so a substitution of them may run before the owner's answer.
const READERS: &[&str] = &[
    "lsof", "pgrep", "ps", "cat", "head", "tail", "grep", "sort", "uniq", "tr", "cut", "awk",
];

/// What a short read-only command prints, when it succeeds.
pub(super) fn probe(env: &Env, dir: &Path, program: &str, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(crate::env::which(program, &env.path)?);
    crate::os::group(&mut cmd)
        .args(args)
        .current_dir(dir)
        .envs(env.login.iter().chain(&env.vars).map(|(k, v)| (k, v)))
        .env("PATH", &env.path)
        .stdin(Stdio::null());
    let out = crate::proc::probe_output(&mut cmd, Duration::from_secs(10)).ok()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    out.status.success().then_some(text)
}

/// `pid` as the record names it: with its start where the system tells it, as numbers come back.
pub(super) fn key(pid: u32) -> String {
    ProcessTree::new(pid).map_or(pid.to_string(), |p| format!("{pid}:{}", p.started))
}

impl Scene<'_> {
    /// Whether the mission started `pid`: it is under one of its programs, or bears its mark.
    pub(super) fn owns(&self, pid: u32) -> bool {
        let table = ProcessSnapshot::read();
        let made = self.made.read().unwrap_or_default();
        let made = made.get(&Kind::Process).into_iter().flatten();
        let started = made.filter_map(|name| {
            let pid = name.split(':').next()?.parse().ok()?;
            (key(pid) == *name).then_some(pid)
        });
        let mut roots = started.chain(self.agent);
        roots.any(|root| root == pid || table.tree(root).contains(&pid))
            || table.tree(pid).into_iter().any(|p| marked(p, self.mark))
    }
}

#[cfg(target_os = "linux")]
fn marked(pid: u32, mark: &str) -> bool {
    let mark = format!("{MARK}={mark}");
    std::fs::read(format!("/proc/{pid}/environ"))
        .is_ok_and(|env| env.split(|b| *b == 0).any(|var| var == mark.as_bytes()))
}

/// macOS keeps the environment of its own programs to itself.
#[cfg(target_os = "macos")]
fn marked(pid: u32, mark: &str) -> bool {
    let mark = format!("{MARK}={mark}");
    let mut ps = Command::new("/bin/ps");
    ps.args(["eww", "-o", "command=", "-p", &pid.to_string()]);
    ps.output().is_ok_and(|o| {
        String::from_utf8_lossy(&o.stdout)
            .split_whitespace()
            .any(|word| word == mark)
    })
}

#[cfg(windows)]
fn marked(pid: u32, mark: &str) -> bool {
    let mark = format!("{MARK}={mark}");
    crate::os::environment(pid).is_some_and(|env| env.split('\0').any(|var| var == mark))
}

/// The programs that `cmd` would stop, as far as it can be told without running it.
pub(super) fn stopped(env: &Env, cmd: &Cmd) -> Vec<u32> {
    let args = || cmd.words[1..].iter().map(String::as_str);
    let signal = |a: &&str| {
        let a = a.trim_start_matches('-');
        a.chars().all(|c| c.is_ascii_digit()) || a.chars().all(|c| c.is_ascii_uppercase())
    };
    let pids = |text: &str| -> Vec<u32> {
        text.split_whitespace()
            .filter_map(|w| w.parse().ok())
            // `kill 0` is for the script's own group.
            .filter(|pid| *pid != 0)
            .collect()
    };
    match cmd.words[0].as_str() {
        // Git's shell on Windows counts its programs by numbers of its own.
        "kill" if cfg!(windows) || cmd.has(&["-0", "-l", "-L"]) => vec![],
        "taskkill" => {
            let is_name = |w: &str| w.trim_start_matches('/').eq_ignore_ascii_case("im");
            let named = args().zip(args().skip(1)).filter(|(flag, _)| is_name(flag));
            let running = named.filter_map(|(_, name)| {
                let name = format!("IMAGENAME eq {name}");
                probe(
                    env,
                    &cmd.dir,
                    "tasklist",
                    &["/FI", &name, "/FO", "CSV", "/NH"],
                )
            });
            // `"node.exe","1234","Console",…`
            let of = |list: String| -> Vec<u32> {
                let pid = |l: &str| l.split("\",\"").nth(1)?.parse().ok();
                list.lines().filter_map(pid).collect()
            };
            args().flat_map(pids).chain(running.flat_map(of)).collect()
        }
        "kill" => {
            let mut args = args();
            let (mut found, mut signaled) = (vec![], false);
            while let Some(arg) = args.next() {
                let minus = arg.strip_prefix('-');
                if minus.is_some() && !signaled {
                    signaled = true;
                    if arg == "-s" || arg == "-n" {
                        args.next();
                    }
                    continue;
                }
                signaled = true;
                let named = minus.unwrap_or(arg);
                let script = named.strip_prefix("$(").and_then(|a| a.strip_suffix(')'));
                let named = match script {
                    Some(script) => pids(&reads(env, cmd, script).unwrap_or_default()),
                    None => pids(named),
                };
                for pid in named {
                    found.push(pid);
                    if minus.is_some() && pid != EVERYTHING {
                        let members = ["-g", &pid.to_string()];
                        let members = probe(env, &cmd.dir, "pgrep", &members);
                        found.extend(pids(&members.unwrap_or_default()));
                    }
                }
            }
            found
        }
        "pkill" | "killall" => {
            let exact = (cmd.words[0] == "killall").then_some("-x");
            let kept = args().filter(|a| !(a.starts_with('-') && signal(a)));
            let args: Vec<&str> = exact.into_iter().chain(kept).collect();
            pids(&probe(env, &cmd.dir, "pgrep", &args).unwrap_or_default())
        }
        "fuser" if !cmd.has(&["-k"]) => vec![],
        "fuser" | "kill-port" => {
            let ports: Vec<u16> = args()
                .filter_map(|a| a.trim_end_matches("/tcp").parse().ok())
                .collect();
            let listening = crate::os::ports::listening().unwrap_or_default();
            let on_port = listening.iter().filter(|l| ports.contains(&l.port));
            on_port.filter_map(|l| l.pid).collect()
        }
        _ => vec![],
    }
}

/// What `script` prints, when it is made of readers alone.
fn reads(env: &Env, cmd: &Cmd, script: &str) -> Option<String> {
    let all = shell::commands(script, &cmd.dir);
    let reads = |c: &Cmd| {
        READERS
            .contains(&c.words.first()?.as_str())
            .then_some(())
            .filter(|_| c.writes.is_empty())
            .filter(|_| {
                !c.words
                    .iter()
                    .any(|w| w.contains("system") || w.contains("$("))
            })
            .filter(|_| c.words[0] != "awk" || !c.words[1..].iter().any(|w| w.contains(['|', '>'])))
    };
    all.iter().all(|c| reads(c).is_some()).then_some(())?;
    probe(env, &cmd.dir, "sh", &["-c", script])
}
