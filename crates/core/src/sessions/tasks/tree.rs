//! A task's own worktree off the mission's branch, and the way of its commits back into it.

use std::fmt::Write;
use std::path::{Path, PathBuf};

use super::super::acceptance::ancestor;
use super::StepReport;
use super::{Goes, List, Run, Stuck, Task, list};
use crate::asks::Record;
use crate::council::run::copy_local;
use crate::council::tree::check_prefix;
use crate::docs::Docs;
use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::branches::unheld;
use crate::git::runner::{Kind, out};
use crate::git::worktree::{self, Steps, all_linked, hookless, hookless_cancel, hookless_checkout};
use crate::git::{arg, compare, locked_common, locked_pair, status};
use crate::processes::{self, Agents, gate};
use crate::sessions::worker_checkout;
use crate::state::{AppState, Cancel};
use crate::trust::{self, Project};
use crate::types::{RepoInfo, RepoStatus};

pub const PREFIX: &str = "detached-task";

fn trees(core: &AppState, session: &str) -> PathBuf {
    core.data_dir.join("trees/tasks").join(session)
}

/// The task's worktree, made at the mission's head unless an earlier attempt left it.
pub fn open(
    core: &AppState,
    (workspace, session): (&str, &str),
    task: &Task,
    cancel: &Cancel,
) -> Result<Run> {
    let mut run = task.run.clone().unwrap_or_default();
    run.workspace = workspace.into();
    let home = PathBuf::from(&run.home);
    crate::knowledge::require_writable(core, &home)?;
    worker_checkout(core, workspace, session, &run.home)?;
    if !run.tree.is_empty() && Path::new(&run.tree).join(".git").exists() {
        return Ok(run);
    }
    let env = core.env();
    check_prefix(&env, &home, PREFIX)?;
    let recipe = worktree::checked_recipe(core, &home)?;
    let tree = trees(core, session).join(task.id.to_string());
    let branch = format!("{PREFIX}/{session}/{}", task.id);
    let base = locked_common(core, &home, || {
        worktree::cancelled(cancel)?;
        let (_, head) = on_branch(&status::status(&env, &home)?, &run.home)?;
        let path = tree.to_string_lossy();
        if tree.exists() {
            hookless_cancel(
                &env,
                &home,
                &["worktree", "remove", "--force", &path],
                cancel,
            )?;
        }
        hookless_cancel(&env, &home, &["worktree", "prune"], cancel)?;
        let mut args = vec!["worktree", "add", "-q"];
        let kept = worktree::sha(&env, &home, &format!("refs/heads/{branch}")).ok();
        match &kept {
            Some(_) => args.extend([&*path, &branch]),
            None => args.extend(["--no-track", "-b", &branch, &*path, &head]),
        }
        hookless_checkout(core, &home, &args, kept.as_ref().unwrap_or(&head), cancel)?;
        match kept {
            Some(kept) => out(&env, &home, &["merge-base", &kept, &head], Kind::Read),
            None => Ok(head),
        }
    })?;
    run.tree = crate::os::real(&tree).display().to_string();
    if run.base.is_empty() {
        run.base = base.trim().into();
    }
    run.branch = branch;
    Record::of(core, workspace, session)?.checkout(core, &home, &run.branch, &run.tree)?;
    let steps = Steps {
        cancel,
        progress: &|_| {},
        record: &|_| Ok(()),
    };
    let made = worktree::finish(core, &home, &tree, &recipe, false, &steps, &|| Ok(()))
        .and_then(|()| copy_local(&home, &tree));
    if let Err(e) = made {
        _ = remove(core, &run);
        return Err(e);
    }
    Ok(run)
}

fn on_branch(status: &RepoStatus, repo: &str) -> Result<(String, String)> {
    status
        .branch
        .clone()
        .zip(status.head.clone())
        .filter(|_| status.in_progress.is_none())
        .ok_or_else(|| {
            Error::Other(format!(
                "{repo} is not on a branch, or a Git operation is in progress there."
            ))
        })
}

/// The checkout a worker opens in; its agent settings count as trusted when they are the ones the
/// mission's checkout or its main repository is trusted with.
pub fn checkout(
    core: &AppState,
    (workspace, session): (&str, &str),
    home: &str,
    tree: &str,
) -> Result<(RepoInfo, Project, bool)> {
    let info = worker_checkout(core, workspace, session, home)?;
    let own = trust::project(&core.env(), Path::new(tree))?;
    let trusted = [Some(home), info.worktree_of.as_deref()]
        .iter()
        .any(|main| trust::trusted_worktree(core, tree, *main, &own));
    let info = RepoInfo {
        path: tree.into(),
        ..info
    };
    Ok((info, own, trusted))
}

pub fn brief(core: &AppState, list: &List, task: &Task) -> String {
    let mut text = format!("Your task\n{}\n", task.title);
    let mut part = |name: &str, body: &str| {
        if !body.trim().is_empty() {
            _ = write!(text, "\n{name}\n{}\n", body.trim());
        }
    };
    part("Details", &task.brief);
    part("How it is checked", &task.check);
    part("Files it is about", &task.paths.join("\n"));
    part("The goal it is a part of", &list.goal);
    let decided: Vec<_> = list
        .decided
        .iter()
        .map(|d| format!("- {}", d.text))
        .collect();
    part("Decided already", &decided.join("\n"));
    let before = task.after.iter().filter_map(|&id| {
        let t = list.task(id)?;
        Some(format!("- {}: {}", t.title, t.report.as_deref()?))
    });
    part("Done before it", &before.collect::<Vec<_>>().join("\n"));
    if let Some(run) = &task.run {
        let docs = Docs::read(Path::new(&run.tree));
        let docs = docs.may_need(&task.paths);
        let docs: Vec<_> = docs
            .iter()
            .map(|d| format!("{} ({})", d.doc, d.section))
            .collect();
        part("Docs that may need an update", &docs.join("\n"));
        part("Notes", &run.notes.join("\n"));
        let checked = processes::entry(core, (&*run.workspace, &run.tree), gate::NAME)
            .ok()
            .flatten();
        if let Some(def) = checked.and_then(|e| e.def.ok()) {
            part(
                "The repository's check, which Detached runs after you",
                &def.command,
            );
        }
    }
    text.push('\n');
    text.push_str(include_str!("../../playbooks/step.md").trim_end());
    text
}

pub enum Joined {
    /// The worker changed nothing.
    Nothing,
    /// The commit that has both the task and the mission in it.
    At(String),
    /// What the worker has to merge by hand, and the files that clash.
    Conflict(String, Vec<String>),
}

/// Brings the mission's branch, and the local main when the work goes there, into the task's.
pub fn join(
    core: &AppState,
    run: &Run,
    title: &str,
    report: &StepReport,
) -> std::result::Result<Joined, Stuck> {
    let (env, tree) = (core.env(), Path::new(&run.tree));
    let (branch, mut head) = on_branch(&status::status(&env, tree)?, &run.tree)?;
    let state = status::status(&env, tree)?;
    if branch != run.branch || !state.changes.is_empty() {
        return Err(Stuck::Uncommitted {
            branch: run.branch.clone(),
        });
    }
    if head != report.sha && !ancestor(&env, tree, arg(&report.sha)?, &head)? {
        return Err(Stuck::Elsewhere {
            sha: report.sha.clone(),
            branch: run.branch.clone(),
        });
    }
    if head == run.base {
        return Ok(Joined::Nothing);
    }
    for (name, target) in targets(core, run)? {
        if ancestor(&env, tree, &target, &head)? {
            continue;
        }
        let message = format!("Merge {name} into {title}");
        let args = ["merge", "--no-gpg-sign", "-q", "-m", &message, &target];
        if let Err(e) = hookless(&env, tree, &args) {
            let clash = ["diff", "--name-only", "--diff-filter=U"];
            let clash = out(&env, tree, &clash, Kind::Read)?;
            _ = hookless(&env, tree, &["merge", "--abort"]);
            return match clash.trim() {
                "" => Err(e.into()),
                files => Ok(Joined::Conflict(
                    target,
                    files.lines().map(String::from).collect(),
                )),
            };
        }
        head = out(&env, tree, &["rev-parse", "HEAD"], Kind::Read)?
            .trim()
            .into();
    }
    Ok(Joined::At(head))
}

/// The branches a task lands in, with their heads.
fn targets(core: &AppState, run: &Run) -> Result<Vec<(String, String)>> {
    let (env, home) = (core.env(), Path::new(&run.home));
    let mut targets = vec![on_branch(&status::status(&env, home)?, &run.home)?];
    if let Some(main) = main_of(core, run)?
        && main != targets[0].0
    {
        let head = worktree::sha(&env, home, &format!("refs/heads/{main}"))?;
        targets.push((main, head));
    }
    Ok(targets)
}

/// The local main branch, when the repository's work goes there.
fn main_of(core: &AppState, run: &Run) -> Result<Option<String>> {
    let (env, home) = (core.env(), Path::new(&run.home));
    let repo = all_linked(&env, home)?.swap_remove(0).path;
    if Goes::of(&core.get_settings(), (&*run.workspace, &repo)) != Goes::Main {
        return Ok(None);
    }
    compare::default_branch(&env, home).map(Some)
}

#[derive(Debug, PartialEq)]
pub enum Check {
    Passed,
    /// The repository has no check, or one closed to agents.
    None,
    Failed {
        summary: String,
        log: String,
    },
}

/// The repository's check on the joined commit; the same `attempt` runs it once.
pub fn check(
    core: &AppState,
    run: &Run,
    sha: &str,
    attempt: &str,
    cancel: &Cancel,
) -> Result<Check> {
    let tree = (&*run.workspace, &run.tree);
    let entry = processes::entry(core, tree, gate::NAME)?;
    if !entry.is_some_and(|e| e.def.is_ok_and(|d| d.agents == Agents::Start)) {
        return Ok(Check::None);
    }
    let ran = gate::run_once_on(core, tree, &run.branch, sha, attempt, cancel)?;
    Ok(match ran.exit_code {
        Some(0) => Check::Passed,
        _ => Check::Failed {
            summary: ran.summary,
            log: ran.log_path.display().to_string(),
        },
    })
}

#[derive(Debug, PartialEq)]
pub enum Landed {
    Yes,
    /// The branch went on meanwhile: join again.
    Moved,
    /// Edits nobody committed stand in the way.
    Blocked(String),
}

/// Moves the mission's branch, and main when the work goes there, forward to `sha`.
pub fn land(core: &AppState, run: &Run, sha: &str) -> Result<Landed> {
    let (env, home) = (core.env(), Path::new(&run.home));
    for (branch, _) in targets(core, run)? {
        let target_tree = all_linked(&env, home)?
            .into_iter()
            .find(|t| t.branch.as_ref() == Some(&branch))
            .map(|t| t.path);
        let other = target_tree.as_deref().unwrap_or(home);
        let landed = locked_pair(core, home, other, || {
            let from = worktree::sha(&env, home, &format!("refs/heads/{branch}"))?;
            if from == sha {
                return Ok(Landed::Yes);
            }
            if !ancestor(&env, home, &from, sha)? {
                return Ok(Landed::Moved);
            }
            let trees = all_linked(&env, home)?;
            let current = trees.iter().find(|t| t.branch.as_ref() == Some(&branch));
            if current.map(|t| t.path.as_path()) != target_tree.as_deref() {
                return Ok(Landed::Moved);
            }
            match current {
                Some(tree) => forward(&env, &tree.path, &from, sha),
                None => {
                    let name = format!("refs/heads/{branch}");
                    hookless(
                        &env,
                        home,
                        &["update-ref", "-m", "detached: task", &name, sha, &from],
                    )?;
                    Ok(Landed::Yes)
                }
            }
        })?;
        if landed != Landed::Yes {
            return Ok(landed);
        }
    }
    Ok(Landed::Yes)
}

/// Fast-forwards a checkout; git leaves uncommitted edits alone and refuses when they meet.
fn forward(env: &Env, tree: &Path, from: &str, sha: &str) -> Result<Landed> {
    let status = status::status(env, tree)?;
    let name = tree.file_name().unwrap_or_default().to_string_lossy();
    if status.in_progress.is_some() {
        return Ok(Landed::Blocked(format!(
            "Waits for the Git operation in {name} to end"
        )));
    }
    let args = ["merge", "--ff-only", "--no-overwrite-ignore", "-q", sha];
    let Err(e) = hookless(env, tree, &args) else {
        return Ok(Landed::Yes);
    };
    let range = [from, sha];
    let changed = out(
        env,
        tree,
        &["diff", "--name-only", "--no-renames", range[0], range[1]],
        Kind::Read,
    )?;
    let meets: Vec<_> = (status.changes.iter())
        .filter(|c| {
            changed.lines().any(|f| {
                [Some(&c.path), c.orig_path.as_ref()]
                    .into_iter()
                    .flatten()
                    .any(|p| {
                        f == p
                            || p.strip_suffix('/')
                                .is_some_and(|dir| Path::new(f).starts_with(dir))
                    })
            })
        })
        .map(|c| c.path.as_str())
        .collect();
    match meets.is_empty() {
        true => Err(e),
        false => Ok(Landed::Blocked(format!(
            "Waits: uncommitted edits in {name} stand in the way ({})",
            meets.join(", ")
        ))),
    }
}

pub enum Delivery {
    /// In the mission's branch; its report in words for a person.
    Done(String),
    /// What the worker has to put right.
    Again(Stuck),
    /// Edits nobody committed stand in the way.
    Blocked(String),
}

/// Joins a reported task with the mission's branch, checks the result and moves the branch to it.
/// One at a time for a repository.
pub fn deliver(
    core: &AppState,
    task: &Task,
    run: &Run,
    report: &StepReport,
    cancel: &Cancel,
) -> Result<Delivery> {
    let summary = report.summary.trim().to_owned();
    loop {
        worktree::cancelled(cancel)?;
        let home = Path::new(&run.home);
        if status::status(&core.env(), home)?.in_progress.is_some() {
            let name = home.file_name().unwrap_or_default().to_string_lossy();
            return Ok(Delivery::Blocked(format!(
                "Waits for the Git operation in {name} to end"
            )));
        }
        let sha = match join(core, run, &task.title, report) {
            Ok(Joined::Nothing) => return Ok(Delivery::Done(summary)),
            Ok(Joined::At(sha)) => sha,
            Ok(Joined::Conflict(with, files)) => {
                return Ok(Delivery::Again(Stuck::Conflict { with, files }));
            }
            Err(Stuck::Error(e)) if !matches!(e, Error::Other(_)) => return Err(e),
            Err(why) => return Ok(Delivery::Again(why)),
        };
        let attempt = format!("t{}r{}a{}s{sha}", task.id, run.tries, run.attempts);
        let checked = check(core, run, &sha, &attempt, cancel)?;
        if let Check::Failed { summary, log } = checked {
            return Ok(Delivery::Again(Stuck::Check { summary, log }));
        }
        match land(core, run, &sha)? {
            Landed::Yes if checked == Check::None => {
                return Ok(Delivery::Done(format!(
                    "{summary}\nNot checked: the repository has no check that agents may run."
                )));
            }
            Landed::Yes => return Ok(Delivery::Done(summary)),
            Landed::Moved => {}
            Landed::Blocked(why) => return Ok(Delivery::Blocked(why)),
        }
    }
}

/// Says where the work of a task is that did not come into the mission.
pub fn stays(task: &str, branch: &str) -> String {
    format!("{task}: its work was not brought in, it is on {branch}.")
}

/// Removes a task's worktree, and its branch once nothing on it is missing elsewhere. Returns the
/// branches that hold work of its own still.
pub fn remove(core: &AppState, run: &Run) -> Result<Vec<String>> {
    if run.tree.is_empty() {
        return Ok(vec![]);
    }
    let (env, home, tree) = (core.env(), Path::new(&run.home), Path::new(&run.tree));
    let repo = match (home.exists(), tree.exists()) {
        (true, _) => home.to_path_buf(),
        (false, true) => crate::git::git_common_dir(&env, tree)?,
        _ => return Ok(vec![]),
    };
    locked_common(core, &repo, || {
        let mut branches = vec![run.branch.clone()];
        if tree.exists() {
            if !status::status(&env, tree)?.changes.is_empty() {
                hookless(&env, tree, &["add", "-A"])?;
                let mut args = vec![];
                if out(&env, tree, &["var", "GIT_COMMITTER_IDENT"], Kind::Read).is_err() {
                    args = vec![
                        "-c",
                        "user.name=Detached",
                        "-c",
                        "user.email=detached@local",
                    ];
                }
                args.extend([
                    "commit",
                    "--no-gpg-sign",
                    "-qm",
                    "Unfinished work of a task",
                ]);
                hookless(&env, tree, &args)?;
            }
            let head = worktree::sha(&env, tree, "HEAD")?;
            if unheld(&env, &repo, &head, &run.base)? > 0 {
                let name = format!("{}-{}", run.branch, &head[..8]);
                hookless(&env, &repo, &["branch", &name, &head])?;
                branches.push(name);
            }
            core.leaving(tree);
            hookless(&env, &repo, &["worktree", "remove", "--force", &run.tree])?;
        }
        let mut kept = vec![];
        for branch in branches {
            let Ok(head) = worktree::sha(&env, &repo, &format!("refs/heads/{branch}")) else {
                continue;
            };
            let others = format!("--exclude={branch}");
            if head == run.base || unheld(&env, &repo, &head, &others)? == 0 {
                hookless(&env, &repo, &["branch", "-D", &branch])?;
            } else {
                kept.push(branch);
            }
        }
        Ok(kept)
    })
}

/// How many worktrees of a mission's tasks are there.
pub(in crate::sessions) fn count(core: &AppState, workspace: &str, session: &str) -> Result<usize> {
    let list = list(core, workspace, session)?;
    let runs = list.tasks.iter().filter_map(|t| t.run.as_ref());
    let there = |run: &&Run| !run.tree.is_empty() && Path::new(&run.tree).exists();
    Ok(runs.chain(&list.over).filter(there).count())
}

/// `remove` for the tasks of a mission that goes, or for those of its checkout `home` alone.
pub fn remove_all(
    core: &AppState,
    workspace: &str,
    session: &str,
    home: Option<&str>,
) -> Result<Vec<String>> {
    let list = list(core, workspace, session)?;
    let open = list.tasks.iter().filter_map(|t| t.run.as_ref());
    let mut kept = vec![];
    for run in open.chain(&list.over) {
        if home.is_none_or(|home| home == run.home) {
            kept.extend(remove(core, run)?);
        }
    }
    _ = std::fs::remove_dir(trees(core, session));
    Ok(kept)
}
