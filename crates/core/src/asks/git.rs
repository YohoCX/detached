//! What a `git` command would do to the branches on the server.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::shell::{self, Cmd};
use super::{Danger, Kind, Record, Row};
use crate::env::Env;
use crate::git::remotes;
use crate::git::runner::{self, Opts, out, run};
use crate::state::AppState;

/// Bounds remote checks under `STOP_WAIT` so stopping a turn does not kill a healthy agent.
const CHECK_LIMIT: Duration = Duration::from_secs(3);

pub(super) struct Git<'a> {
    pub core: &'a AppState,
    pub made: &'a Record,
}

/// What the script did so far in each worktree.
pub(super) type Moves = HashMap<PathBuf, Moved>;

/// The branch the script itself switched to, and whether it rewrote commits.
#[derive(Default)]
pub(super) struct Moved {
    branch: Option<String>,
    rewrote: bool,
}

struct Push<'a> {
    dir: &'a Path,
    remote: String,
    /// `(source, destination)`; an empty source deletes.
    refs: Vec<(String, String)>,
    /// The refs one of `+` or `--force` moves back; with a lease only while the server has what
    /// was last fetched.
    forced: Vec<bool>,
    lease: bool,
}

impl Git<'_> {
    pub fn dangers(&self, cmd: &Cmd, moves: &mut Moves) -> Vec<Danger> {
        let Some((sub, args)) = cmd.words[1..].split_first() else {
            return vec![];
        };
        let has = |flags: &[&str]| args.iter().any(|a| flags.contains(&a.as_str()));
        let moved = moves.entry(worktree(&cmd.dir)).or_default();
        match sub.as_str() {
            "checkout" | "switch" => {
                let to = switched(&cmd.dir, sub, args).map(String::from);
                moved.branch = to.or(moved.branch.take());
            }
            "rebase" | "reset" | "filter-branch" | "filter-repo" => moved.rewrote = true,
            "commit" => moved.rewrote |= has(&["--amend"]),
            "credential" if has(&["fill"]) => {
                return vec![
                    Danger::new(Row::Access, "", "It would read a saved password")
                        .title("Read a saved password"),
                ];
            }
            "push" if !has(&["-n", "--dry-run"]) => {
                let still = Moved::default();
                let folders = [
                    Some(&cmd.dir).filter(|d| cmd.or.is_none() || d.is_dir()),
                    cmd.or.as_ref(),
                ];
                let pushed = folders.into_iter().flatten().filter_map(|dir| {
                    let moved = moves.get(&worktree(dir)).unwrap_or(&still);
                    self.pushed(dir, args, moved)
                });
                return pushed.flatten().collect();
            }
            _ => {}
        }
        vec![]
    }

    /// The branches and worktrees that the command makes.
    pub fn makes(&self, cmd: &Cmd) -> Vec<(Kind, String)> {
        let dir = &cmd.dir;
        let words: Vec<&str> = cmd.words[1..].iter().map(String::as_str).collect();
        let named = |flags: &[&str]| {
            let is = |w: &str, f: &str| w == f || f.len() == 2 && short(w) && w.ends_with(&f[1..]);
            let at = words.iter().position(|w| flags.iter().any(|f| is(w, f)))?;
            words.get(at + 1).copied()
        };
        let mut makes = vec![];
        let branch = match words.first() {
            Some(&"checkout") => named(&["-b", "--orphan"]),
            Some(&"switch") => named(&["-c", "--create", "--orphan"]),
            Some(&"branch") if !words.iter().any(|w| w.starts_with('-')) => words.get(1).copied(),
            Some(&"worktree") if words.get(1) == Some(&"add") => {
                let path = words[2..].iter().find(|w| {
                    !w.starts_with('-') && Some(**w) != named(&["-b", "--reason", "--orphan"])
                });
                if let Some(path) = path {
                    let path = shell::path(dir, path).to_string_lossy().into_owned();
                    makes.push((Kind::Worktree, path));
                }
                named(&["-b", "--orphan"])
            }
            _ => None,
        };
        if let Some(name) = branch.and_then(|b| branch_name(&self.core.env(), dir, b)) {
            makes.push((Kind::Branch, name));
        }
        makes
    }

    fn pushed(&self, dir: &Path, args: &[String], moved: &Moved) -> Option<Vec<Danger>> {
        let env = self.core.env();
        let read = |args: &[&str]| {
            let text = out(&env, dir, args, runner::Kind::Read).ok()?;
            Some(text.trim().to_string()).filter(|t| !t.is_empty())
        };
        let current =
            (moved.branch.clone()).or_else(|| read(&["symbolic-ref", "-q", "--short", "HEAD"]));
        let push = parse(dir, args, current.as_deref(), &read)?;
        let head = format!("refs/remotes/{}/HEAD", push.remote);
        let head = read(&["symbolic-ref", "-q", "--short", &head]);
        let head = head.and_then(|h| Some(h.split_once('/')?.1.to_string()));
        let is_main = |b: &str| ["main", "master"].contains(&b) || head.as_deref() == Some(b);
        let repo = super::repository(self.core, dir);
        let mut dangers = vec![];
        for ((from, to), forced) in push.refs.iter().zip(&push.forced) {
            let mut add = |row, act: &str, why: &str, title: String| {
                dangers.push(Danger::new(row, act, why).repo(&repo).title(title));
            };
            if is_main(to) {
                add(
                    Row::Main,
                    &format!("push to {to}"),
                    "Others build on this branch",
                    format!("Push to {to}"),
                );
            }
            if from.is_empty() {
                let made =
                    branch_name(&env, dir, to).is_some_and(|b| self.made.has(Kind::Branch, &b));
                if is_main(to) || !made && !self.merged(&push, to, head.as_deref()) {
                    let why = "It has commits that main does not, and they can't be brought back";
                    add(
                        Row::Lost,
                        "delete unmerged branches",
                        why,
                        format!("Delete the branch {to}"),
                    );
                }
            } else if *forced && let Some(why) = self.overwrites(&push, from, to, &head, moved) {
                add(
                    Row::Lost,
                    "force push over others' commits",
                    &why,
                    format!("Force push to {to}"),
                );
            }
        }
        Some(dangers)
    }

    fn merged(&self, push: &Push, branch: &str, head: Option<&str>) -> bool {
        let of = |b: &str| format!("refs/remotes/{}/{b}", push.remote);
        let args = [
            "merge-base",
            "--is-ancestor",
            &of(branch),
            &of(head.unwrap_or("main")),
        ];
        run(
            &self.core.env(),
            push.dir,
            &args,
            runner::Kind::Read,
            Opts::default(),
        )
        .is_ok_and(|o| o.code == 0)
    }

    /// Why a forced push of `from` to `to` drops commits that are not the user's.
    fn overwrites(
        &self,
        push: &Push,
        from: &str,
        to: &str,
        head: &Option<String>,
        moved: &Moved,
    ) -> Option<String> {
        let env = self.core.env();
        let read = |args: &[&str]| out(&env, push.dir, args, runner::Kind::Read);
        let tracking = format!("refs/remotes/{}/{to}", push.remote);
        let args = [
            "ls-remote",
            "--heads",
            "--",
            &push.remote,
            &format!("refs/heads/{to}"),
        ];
        let on_server = (!push.lease)
            .then(|| {
                let cred = remotes::cred(self.core, push.dir, Some(push.remote.as_str())).ok()?;
                let opts = Opts {
                    cred: cred.as_ref(),
                    silence: Some(CHECK_LIMIT),
                    ..Default::default()
                };
                run(&env, push.dir, &args, runner::Kind::Network, opts)
                    .ok()?
                    .ok()
                    .ok()
            })
            .flatten()
            .map(|o| o.text());
        let there = match &on_server {
            Some(text) => text.split_whitespace().next()?.to_string(),
            None => read(&["rev-parse", "-q", "--verify", &tracking])
                .ok()?
                .trim()
                .into(),
        };
        let kept = match moved.rewrote {
            true => format!(
                "refs/remotes/{}/{}",
                push.remote,
                head.as_deref().unwrap_or("main")
            ),
            false => from.to_string(),
        };
        let Ok(authors) = read(&["log", "--format=%ae", &there, "--not", &kept, "--"]) else {
            return Some("The server has commits that this machine has not seen".into());
        };
        let me = read(&["config", "user.email"]).unwrap_or_default();
        let mut others: Vec<&str> = authors.lines().filter(|a| *a != me.trim()).collect();
        others.sort_unstable();
        others.dedup();
        (!others.is_empty()).then(|| format!("It drops commits of {}", others.join(", ")))
    }
}

/// The top folder of the worktree that `dir` is in; `dir` itself when there is none.
fn worktree(dir: &Path) -> PathBuf {
    let Ok(at) = crate::os::canonical(dir) else {
        return dir.into();
    };
    let top = at.ancestors().find(|d| d.join(".git").exists());
    top.unwrap_or(&at).into()
}

/// The branch that `git checkout` or `git switch` goes to; None when it brings files back.
fn switched<'a>(dir: &Path, sub: &str, args: &'a [String]) -> Option<&'a str> {
    let mut plain = args.iter().filter(|a| !a.starts_with('-'));
    let to = plain.next()?;
    let new = args
        .iter()
        .any(|a| short(a) && a.to_lowercase().ends_with('b'))
        || sub == "switch";
    let files = args.iter().any(|a| a == "--") || plain.next().is_some() || dir.join(to).exists();
    (new || !files).then_some(to)
}

/// Whether `word` is one-letter flags, as `-qb`.
fn short(word: &str) -> bool {
    word.starts_with('-') && !word.starts_with("--")
}

/// `repository#branch`, as the record names a branch.
pub(super) fn branch_name(env: &Env, dir: &Path, branch: &str) -> Option<String> {
    Some(format!("{}#{branch}", repository(env, dir)?))
}

/// The folder that all the worktrees of `dir`'s repository share.
pub(super) fn repository(env: &Env, dir: &Path) -> Option<String> {
    let common = crate::git::git_common_dir(env, dir).ok()?;
    let main = common.parent().filter(|_| common.ends_with(".git"));
    Some(main.unwrap_or(&common).to_string_lossy().into_owned())
}

/// Whether `to` is a substitution that prints the current branch.
fn names_current(to: &str) -> bool {
    to.starts_with("$(git ")
        && !to.contains('|')
        && (to.contains("--show-current") || to.ends_with("HEAD)"))
}

fn parse<'a>(
    dir: &'a Path,
    args: &[String],
    current: Option<&str>,
    read: &dyn Fn(&[&str]) -> Option<String>,
) -> Option<Push<'a>> {
    let (mut force, mut lease, mut delete) = (false, false, false);
    let (mut all, mut tags) = (false, false);
    let (mut words, mut remote, mut args) = (vec![], None, args.iter().map(String::as_str));
    while let Some(arg) = args.next() {
        match arg {
            "-o" | "--push-option" | "--receive-pack" | "--exec" => _ = args.next(),
            "--repo" => remote = args.next().map(String::from),
            "--force" => force = true,
            "--delete" => delete = true,
            "--tags" => tags = true,
            "--all" | "--branches" | "--mirror" => {
                all = true;
                force |= arg == "--mirror";
            }
            a if a.starts_with("--force-with-lease") => (force, lease) = (true, true),
            a if a.starts_with("--") => {}
            a if short(a) => {
                force |= a.contains('f');
                delete |= a.contains('d');
            }
            word => words.push(word),
        }
    }
    let mut words = words.into_iter();
    let config = |key: &str| read(&["config", key]);
    let of_branch = |key: &str| config(&format!("branch.{}.{key}", current?));
    let remote = (words.next().map(String::from))
        .or(remote)
        .or_else(|| of_branch("pushRemote"))
        .or_else(|| config("remote.pushDefault"))
        .or_else(|| of_branch("remote"))
        .unwrap_or_else(|| "origin".into());
    let mut refs: Vec<(String, String)> = vec![];
    let mut forced = vec![];
    for word in words {
        let (plus, word) = (word.starts_with('+'), word.trim_start_matches('+'));
        let (from, to) = word.split_once(':').unwrap_or((word, word));
        let to = match to {
            "HEAD" | "@" => current?,
            to if names_current(to) => current?,
            to => (to.strip_prefix("refs/heads/"))
                .or_else(|| to.strip_prefix("heads/"))
                .unwrap_or(to),
        };
        if to.starts_with("refs/") {
            continue;
        }
        let from = if delete { "" } else { from };
        refs.push((from.into(), to.into()));
        forced.push(force || plus);
    }
    if refs.is_empty() && all {
        let local = read(&["for-each-ref", "--format=%(refname:short)", "refs/heads"])?;
        refs = local.lines().map(|b| (b.into(), b.into())).collect();
        forced = vec![force; refs.len()];
    } else if refs.is_empty() && !tags {
        let to = match config("push.default").as_deref() {
            Some("upstream" | "tracking") => {
                let merge = of_branch("merge")?;
                merge.trim_start_matches("refs/heads/").to_string()
            }
            _ => current?.to_string(),
        };
        refs.push(("HEAD".into(), to));
        forced.push(force);
    }
    Some(Push {
        dir,
        remote,
        refs,
        forced,
        lease,
    })
}
