//! Managed worktrees: `git worktree add` and `remove` with hooks off, and the repo's recipe.

use std::cell::Cell;
use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::runner::{DRAIN, Kind, Opts, out, run};
use crate::git::{arg, locked, pull};
use crate::said::{FETCH_FAILED, Refusal};
use crate::state::{AppState, Cancel};
use crate::store::{self, RepoStore};
use crate::{os, plugins, secrets};

mod gone;
mod place;
mod preview;
mod remove;
pub(crate) use gone::{forget, gone_holder, put_aside};
pub use place::{place, root};
use preview::NEW;
pub(crate) use preview::preview_at;
pub use preview::{Preview, preview};
pub use remove::{Cleanup, cleanup, remove};
pub(crate) use remove::{Remove, cleanup_with_provider, remove_with_provider};

/// The recipe's item name in the store's recipes.
pub const RECIPE: &str = "worktree.toml";

type Progress<'a> = &'a (dyn Fn(&str) + Sync);

#[derive(Debug, Default, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    /// What a new branch starts from, `origin/<base>` when origin has it; HEAD without one.
    pub base: Option<String>,
    /// Ignored files copied from the checkout, relative to it.
    #[serde(default)]
    pub copies: Vec<String>,
    pub install: Option<String>,
    pub teardown: Option<String>,
    #[serde(skip)]
    pub(crate) provider: Option<plugins::Plugin>,
}

#[derive(Debug, Default)]
pub struct Linked {
    pub path: PathBuf,
    pub head: String,
    pub branch: Option<String>,
    pub locked: Option<String>,
    pub prunable: Option<String>,
}

impl Linked {
    /// Its folder is not there, and nobody locked it against that.
    fn is_gone(&self) -> bool {
        self.prunable.is_some() && self.locked.is_none()
    }
}

pub fn linked(env: &Env, repo: &Path) -> Result<Vec<Linked>> {
    Ok(all_linked(env, repo)?.into_iter().skip(1).collect())
}

pub(crate) fn all_linked(env: &Env, repo: &Path) -> Result<Vec<Linked>> {
    // Without `-z`, which git before 2.36 does not know.
    let text = out(env, repo, &["worktree", "list", "--porcelain"], Kind::Read)?;
    Ok(text
        .split("\n\n")
        .filter_map(|entry| {
            let mut tree = Linked::default();
            for field in entry.lines() {
                let (key, value) = field.split_once(' ').unwrap_or((field, ""));
                match key {
                    "worktree" => tree.path = Path::new(value).components().collect(),
                    "HEAD" => tree.head = value.into(),
                    "branch" => tree.branch = value.strip_prefix("refs/heads/").map(String::from),
                    "locked" => tree.locked = Some(value.into()),
                    "prunable" => tree.prunable = Some(value.into()),
                    _ => {}
                }
            }
            (!tree.path.as_os_str().is_empty()).then_some(tree)
        })
        .collect())
}

/// The recipe of `repo`'s store; an empty one without it, an error while it is not accepted.
pub fn recipe(state: &AppState, repo: &Path) -> Result<Recipe> {
    Ok(repo_recipe(state, repo)?.unwrap_or_default())
}

fn repo_recipe(state: &AppState, repo: &Path) -> Result<Option<Recipe>> {
    let store = RepoStore::open(state, repo)?;
    let items = store.list(state, store::Kind::Recipes)?;
    let Some(item) = items.into_iter().find(|i| i.name == RECIPE) else {
        return Ok(None);
    };
    if !item.trusted {
        let path = item.path.display();
        let words = format!("Accept the worktree recipe {path} on the Sharing page first");
        return Err(Error::Refused(Refusal::NotAccepted(words)));
    }
    let files = store.load(state, store::Kind::Recipes, RECIPE, None)?;
    let text = files.as_ref().and_then(|f| f.get(Path::new("")));
    let text = text.ok_or_else(|| Error::Other(format!("{RECIPE} must be one accepted file")))?;
    toml::from_slice(text)
        .map(Some)
        .map_err(|e| Error::Other(format!("{RECIPE}: {e}")))
}

pub(crate) fn select_recipe(state: &AppState, repo: &Path, ws: &str) -> Result<Recipe> {
    if let Some(recipe) = repo_recipe(state, repo)? {
        return Ok(recipe);
    }
    plugins::provider(state, ws)?
        .map(provider_recipe)
        .transpose()
        .map(Option::unwrap_or_default)
}

fn provider_recipe(p: plugins::Plugin) -> Result<Recipe> {
    p.require_on()?;
    let w = p
        .manifest
        .worktree
        .as_ref()
        .ok_or_else(|| Error::Other(format!("{} has no worktree recipe", p.manifest.name)))?;
    Ok(Recipe {
        base: w.base.clone(),
        copies: w.copies.clone(),
        install: Some(format!("{:?}", w.install)),
        teardown: Some(match &w.removes {
            Some(removes) => format!("{removes} {:?}", w.teardown),
            None => format!("{:?}", w.teardown),
        }),
        provider: Some(p),
    })
}

pub(crate) fn saved_recipe(
    state: &AppState,
    repo: &Path,
    provider: Option<&plugins::Provider>,
) -> Result<Recipe> {
    match provider {
        Some(p) => provider_recipe(p.load(state)?),
        None => recipe(state, repo),
    }
}

pub(crate) struct Create<'a> {
    pub repo: &'a Path,
    pub main: &'a Path,
    pub folder: &'a Path,
    pub branch: &'a str,
    pub base: Option<&'a str>,
}

/// Checks out `branch` in a new worktree below `main`'s root with hooks off, then copies the
/// recipe's files from `repo` and runs its install there. A local branch is checked out, else
/// origin's is tracked, else it starts from the recipe's base. A failed install keeps the worktree.
/// The fetch before it runs `repo`'s own hooks, as Fetch does.
#[allow(clippy::too_many_arguments)]
pub fn create(
    state: &AppState,
    repo: &Path,
    main: &Path,
    folder: &Path,
    branch: &str,
    base: Option<&str>,
    cancel: &Cancel,
    progress: Progress,
) -> Result<PathBuf> {
    create_checked(
        state,
        Create {
            repo,
            main,
            folder,
            branch,
            base,
        },
        cancel,
        progress,
        &|_| Ok(()),
    )
}

pub(crate) fn create_checked(
    state: &AppState,
    target: Create<'_>,
    cancel: &Cancel,
    progress: Progress,
    before_add: &dyn Fn(&Path) -> Result<()>,
) -> Result<PathBuf> {
    crate::knowledge::require_writable(state, target.repo)?;
    crate::knowledge::require_writable(state, target.main)?;
    let (path, recipe) = prepare(
        state,
        target.repo,
        target.main,
        target.folder,
        target.branch,
    )?;
    let steps = Steps {
        cancel,
        progress,
        record: &|_| Ok(()),
    };
    add(
        state,
        Add {
            repo: target.repo,
            path: &path,
            branch: target.branch,
            base: target.base,
            recipe: &recipe,
            existing: false,
        },
        &steps,
        &|_| before_add(&path),
        None,
    )?;
    finish(
        state,
        target.repo,
        &path,
        &recipe,
        false,
        &steps,
        &|| Ok(()),
    )
    .map_err(|e| Error::Other(format!("{} is created, but: {e}", path.display())))?;
    Ok(path)
}

pub(crate) fn prepare(
    state: &AppState,
    repo: &Path,
    main: &Path,
    folder: &Path,
    branch: &str,
) -> Result<(PathBuf, Recipe)> {
    check_branch(state, repo, branch)?;
    let path = place(&state.data_dir, main, folder, branch);
    check_managed_destination(state, folder, &path)?;
    Ok((path, checked_recipe(state, repo)?))
}

pub(crate) fn check_managed_destination(
    state: &AppState,
    folder: &Path,
    path: &Path,
) -> Result<()> {
    check_destination(path)?;
    let boundary = if path.starts_with(&state.data_dir) {
        &state.data_dir
    } else {
        folder
    };
    if let Some(parent) = path
        .ancestors()
        .skip(1)
        .take_while(|p| *p != boundary)
        .find(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_symlink()))
    {
        return Err(Error::Other(format!(
            "{} is a symbolic link",
            parent.display()
        )));
    }
    Ok(())
}

pub fn check_branch(state: &AppState, repo: &Path, branch: &str) -> Result<()> {
    let check = ["check-ref-format", "--branch", arg(branch)?];
    if out(&state.env(), repo, &check, Kind::Read)
        .ok()
        .as_deref()
        .map(str::trim)
        != Some(branch)
    {
        let why = "Git takes no spaces, no .. and none of ~^:?*[\\";
        return Err(Error::Other(format!(
            "Invalid branch name: {branch}. {why}"
        )));
    }
    Ok(())
}

fn check_destination(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(Error::Other(format!("{} already exists", path.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn checked_recipe(state: &AppState, repo: &Path) -> Result<Recipe> {
    let recipe = recipe(state, repo)?;
    validate_copies(state, repo, &recipe)?;
    Ok(recipe)
}

pub(crate) fn validate_copies(state: &AppState, repo: &Path, recipe: &Recipe) -> Result<()> {
    let env = state.env();
    for rel in &recipe.copies {
        let normal = Path::new(rel)
            .components()
            .all(|c| matches!(c, Component::Normal(_)));
        if rel.is_empty() || !normal {
            return Err(Error::Other(format!("Copy {rel:?} must stay in the repo")));
        }
        let ignored = run(
            &env,
            repo,
            &["check-ignore", "-q", "--", rel],
            Kind::Read,
            Opts::default(),
        )?;
        if ignored.code != 0 {
            return Err(Error::Other(format!(
                "{rel} is not ignored by the repo; only ignored files are copied"
            )));
        }
    }
    Ok(())
}

/// Whether `branch` is here or on `origin`, as last fetched.
pub(crate) fn has_branch(env: &Env, repo: &Path, branch: &str) -> bool {
    let refs = ["refs/heads", "refs/remotes/origin"];
    refs.iter()
        .any(|at| sha(env, repo, &format!("{at}/{branch}")).is_ok())
}

fn start(
    env: &Env,
    repo: &Path,
    branch: &str,
    base: Option<&str>,
    recipe: &Recipe,
) -> Result<(String, bool, String)> {
    let has = |r: &str| sha(env, repo, r).is_ok();
    let remote = format!("refs/remotes/origin/{branch}");
    if has(&format!("refs/heads/{branch}")) {
        return Ok((
            branch.into(),
            false,
            format!("Checks out the local branch {branch}"),
        ));
    }
    if has(&remote) {
        return Ok((remote, false, format!("Tracks origin/{branch}")));
    }
    let base = match (base, recipe.base.as_deref()) {
        (Some(b), _) => arg(b)?.to_string(),
        (None, Some(b)) => recipe_base(env, repo, b)?,
        (None, None) => "HEAD".into(),
    };
    let decision = format!("{NEW}{}", base.trim_start_matches("refs/remotes/"));
    Ok((base, true, decision))
}

pub(crate) fn recipe_base(env: &Env, repo: &Path, base: &str) -> Result<String> {
    let remote = format!("refs/remotes/origin/{base}");
    if sha(env, repo, &remote).is_ok() {
        return Ok(remote);
    }
    Ok(arg(base)?.to_owned())
}

pub(crate) fn sha(env: &Env, repo: &Path, reference: &str) -> Result<String> {
    let commit = format!("{reference}^{{commit}}");
    Ok(out(
        env,
        repo,
        &["rev-parse", "--verify", "--end-of-options", &commit],
        Kind::Read,
    )?
    .trim()
    .to_string())
}

pub(crate) struct Steps<'a> {
    pub cancel: &'a Cancel,
    pub progress: Progress<'a>,
    pub record: &'a dyn Fn(&str) -> Result<()>,
}

impl Steps<'_> {
    pub fn report(&self, line: &str) -> Result<()> {
        (self.record)(line)?;
        (self.progress)(line);
        Ok(())
    }
}

#[derive(PartialEq, Eq)]
struct AddPlan {
    start: String,
    new: bool,
    head: String,
    report: String,
}

impl AddPlan {
    fn args<'a>(&'a self, to: &'a str, branch: &'a str) -> Vec<&'a str> {
        if self.new {
            vec!["--no-track", "-b", branch, "--", to, &self.head]
        } else if self.start != branch {
            vec!["--track", "-b", branch, "--", to, &self.start]
        } else {
            vec!["--", to, branch]
        }
    }
}

fn plan_add(
    env: &Env,
    repo: &Path,
    path: &Path,
    branch: &str,
    base: Option<&str>,
    recipe: &Recipe,
    existing: bool,
) -> Result<AddPlan> {
    check_destination(path)?;
    let (start, new, decision) = start(env, repo, branch, base, recipe)?;
    if existing && (new || start != branch) {
        return Err(Error::Other(format!("The local branch {branch} is gone")));
    }
    let head = if new || start != branch {
        sha(env, repo, &start)?
    } else {
        sha(env, repo, &format!("refs/heads/{branch}"))?
    };
    let report = if new {
        format!("{decision} at {}", &head[..7.min(head.len())])
    } else {
        decision
    };
    Ok(AddPlan {
        start,
        new,
        head,
        report,
    })
}

pub(crate) struct Add<'a> {
    pub repo: &'a Path,
    pub path: &'a Path,
    pub branch: &'a str,
    pub base: Option<&'a str>,
    pub recipe: &'a Recipe,
    pub existing: bool,
}

pub(crate) fn add(
    state: &AppState,
    target: Add<'_>,
    steps: &Steps<'_>,
    before_add: &dyn Fn(&str) -> Result<()>,
    attempted: Option<&Cell<bool>>,
) -> Result<String> {
    let Add {
        repo,
        path,
        branch,
        base,
        recipe,
        existing,
    } = target;
    cancelled(steps.cancel)?;
    match pull::fetch(state, repo, steps.cancel, steps.progress) {
        Err(Error::Cancelled) => return Err(Error::Cancelled),
        Err(e) => steps.report(&format!("{FETCH_FAILED}, using the refs at hand: {e}"))?,
        Ok(()) => steps.report("Fetched")?,
    }
    cancelled(steps.cancel)?;
    let env = state.env();
    let to = path.to_string_lossy();
    // Persist the Adding stage before taking `locked(repo)` so `.sessions.lock` stays outer.
    let plan = plan_add(&env, repo, path, branch, base, recipe, existing)?;
    steps.report(&plan.report)?;
    before_add(&plan.head)?;
    locked(state, repo, || {
        cancelled(steps.cancel)?;
        let current = plan_add(&env, repo, path, branch, base, recipe, existing)?;
        if current != plan {
            return Err(Error::Other(
                "The target branch or base changed while creating the worktree. Try again.".into(),
            ));
        }
        if existing
            && let Some(tree) = linked(&env, repo)?.into_iter().find(|t| {
                t.prunable.is_some() && t.branch.as_deref() == Some(branch) && t.path == path
            })
        {
            if tree.locked.is_some() {
                return Err(Error::Other(format!(
                    "{} is locked; git worktree unlock frees it",
                    path.display()
                )));
            }
            check_destination(path)?;
            hookless(&env, repo, &["worktree", "remove", "--", &to])?;
        }
        if let Some(flag) = attempted {
            flag.set(true);
        }
        let from = plan.args(&to, branch);
        hookless(
            &env,
            repo,
            &[&["worktree", "add", "-q"][..], &from].concat(),
        )?;
        Ok(plan.head)
    })
}

const GENERATION: &str = "detached-registration";

pub(crate) fn generation(git: &Path) -> Option<String> {
    let marker = git.join(GENERATION);
    if !fs::symlink_metadata(&marker).ok()?.is_file() {
        return None;
    }
    let value = fs::read_to_string(marker).ok()?;
    (value.len() == 32 && value.bytes().all(|b| b.is_ascii_hexdigit())).then_some(value)
}

pub(crate) fn bind_generation(git: &Path) -> Result<String> {
    if let Some(value) = generation(git) {
        return Ok(value);
    }
    let mut staged = tempfile::NamedTempFile::new_in(git)?;
    let random = crate::backend::random();
    let value = &random[..32];
    staged.write_all(value.as_bytes())?;
    store::flush(staged.as_file())?;
    match staged.persist_noclobber(git.join(GENERATION)) {
        Ok(_) => Ok(value.to_owned()),
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => generation(git)
            .ok_or_else(|| Error::Other("Invalid worktree registration marker".into())),
        Err(e) => Err(e.error.into()),
    }
}

pub(crate) fn finish(
    state: &AppState,
    repo: &Path,
    path: &Path,
    recipe: &Recipe,
    copied: bool,
    steps: &Steps<'_>,
    on_copy: &dyn Fn() -> Result<()>,
) -> Result<()> {
    cancelled(steps.cancel)?;
    if !copied {
        steps.report("Worktree added")?;
        if !recipe.copies.is_empty() {
            let git = crate::git::git_dir(&state.env(), path)?;
            let git = os::canonical(&git)?;
            if git.starts_with(os::canonical(path)?) {
                return Err(Error::Other(
                    "The worktree has no separate directory for private recipe staging".into(),
                ));
            }
            copy(repo, path, &git, &recipe.copies, steps)?;
        }
        on_copy()?;
    }
    cancelled(steps.cancel)?;
    if let Some(script) = &recipe.install {
        steps.report(&format!("Running {script}…"))?;
        if let Some(p) = &recipe.provider {
            let output =
                plugins::execute(state, p, plugins::Cmd::Install, path, None, steps.cancel)?;
            if let Some(profile) = p
                .manifest
                .worktree
                .as_ref()
                .and_then(|w| w.profile.as_deref())
            {
                if output.code != Some(0) {
                    let status = output
                        .code
                        .map_or_else(|| "was stopped".into(), |c| format!("exited with {c}"));
                    return Err(Error::Other(format!(
                        "{} install {status}",
                        p.manifest.name
                    )));
                }
                let values: std::collections::BTreeMap<String, String> =
                    serde_json::from_slice(&output.stdout).map_err(|_| {
                        Error::Other(
                            "Provider install must print an object of environment variables".into(),
                        )
                    })?;
                secrets::save_checkout(state, path, profile, values)?;
            } else {
                output.success()?;
            }
        } else {
            shell(state, path, script, steps.cancel, steps.progress)?;
        }
    }
    Ok(())
}

pub fn cancelled(cancel: &Cancel) -> Result<()> {
    if cancel.load(Ordering::SeqCst) {
        return Err(Error::Cancelled);
    }
    Ok(())
}

/// Runs git with `core.hooksPath` at an empty folder, so no hook of the repo or a branch runs.
pub(crate) fn hookless(env: &Env, repo: &Path, args: &[&str]) -> Result<()> {
    let none = tempfile::tempdir()?;
    let hooks = format!("core.hooksPath={}", none.path().display());
    let args = [&["-c", &hooks][..], args].concat();
    run(env, repo, &args, Kind::Write, Opts::default())?
        .ok()
        .map(drop)
}

/// Copies each of `copies` that `from` has into `to`, readable by the owner only; a file the new
/// worktree already has is kept.
fn copy(from: &Path, to: &Path, git: &Path, copies: &[String], steps: &Steps<'_>) -> Result<()> {
    for rel in copies {
        cancelled(steps.cancel)?;
        let (source, dest) = (from.join(rel), to.join(rel));
        let Ok(meta) = fs::symlink_metadata(&source) else {
            continue;
        };
        if !meta.is_file() || !source.canonicalize()?.starts_with(from.canonicalize()?) {
            return Err(Error::Other(format!("Copy {rel} is not a regular file")));
        }
        // The new branch may have a symlink where the checkout has a folder.
        let mut dir = to.to_path_buf();
        for part in Path::new(rel)
            .parent()
            .into_iter()
            .flat_map(Path::components)
        {
            dir.push(part);
            match fs::symlink_metadata(&dir) {
                Ok(m) if !m.is_dir() => {
                    return Err(Error::Other(format!("Copy {rel} leaves the worktree")));
                }
                Ok(_) => {}
                Err(_) => fs::create_dir(&dir)?,
            }
        }
        if fs::symlink_metadata(&dest).is_ok() {
            continue;
        }
        let published = on_its_disk(git, to, |dir| {
            publish_copy(&mut fs::File::open(&source)?, dir, &dest, steps.cancel)
        })?;
        if !published {
            continue;
        }
        steps.report(&format!("{rel} copied"))?;
    }
    Ok(())
}

/// Stages in the git folder, or beside the worktree when that is on another disk.
fn on_its_disk<T>(git: &Path, to: &Path, publish: impl Fn(&Path) -> Result<T>) -> Result<T> {
    match (publish(git), to.parent()) {
        (Err(Error::Io(e)), Some(beside)) if e.kind() == std::io::ErrorKind::CrossesDevices => {
            publish(beside)
        }
        (published, _) => published,
    }
}

fn publish_copy(input: &mut impl Read, dir: &Path, dest: &Path, cancel: &Cancel) -> Result<bool> {
    let mut staged = tempfile::Builder::new()
        .prefix("detached-copy-")
        .tempfile_in(dir)?;
    let mut chunk = [0; 64 * 1024];
    loop {
        cancelled(cancel)?;
        let n = input.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        staged.write_all(&chunk[..n])?;
    }
    store::flush(staged.as_file())?;
    cancelled(cancel)?;
    match staged.persist_noclobber(dest) {
        Ok(_) => Ok(true),
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e.error.into()),
    }
}

/// Runs `script` in `dir` with the login PATH, each output line to `progress`; the last lines make
/// the error.
fn shell(
    state: &AppState,
    dir: &Path,
    script: &str,
    cancel: &Cancel,
    progress: Progress,
) -> Result<()> {
    let _runs = state.scripts.read().unwrap_or_else(|e| e.into_inner());
    let stopped = || cancel.load(Ordering::SeqCst) || state.closing.load(Ordering::SeqCst);
    if stopped() {
        return Err(Error::Cancelled);
    }
    let env = state.env();
    let (read, write) = std::io::pipe()?;
    let mut cmd = os::shell(script);
    cmd.current_dir(dir)
        .envs(env.vars.iter().map(|(k, v)| (k, v)))
        .env("PATH", &env.path)
        .stdin(Stdio::null())
        .stdout(write.try_clone()?)
        .stderr(write);
    os::group(&mut cmd);
    let mut child = cmd.spawn()?;
    drop(cmd);
    let (tx, rx) = mpsc::channel();
    // Reads to the end even when no one listens, so a background job never gets a broken pipe.
    std::thread::spawn(move || {
        let (mut read, mut buf) = (BufReader::new(read), vec![]);
        while read.read_until(b'\n', &mut buf).is_ok_and(|n| n > 0) {
            let line = String::from_utf8_lossy(&buf);
            let _ = tx.send(line.trim_end_matches(['\r', '\n']).to_string());
            buf.clear();
        }
    });
    let poll = Duration::from_millis(50);
    let mut tail = VecDeque::new();
    let mut exit: Option<(_, Instant)> = None;
    let status = loop {
        let line = rx.recv_timeout(poll);
        match &line {
            Ok(line) => {
                progress(line);
                tail.push_back(line.clone());
                if tail.len() > 20 {
                    tail.pop_front();
                }
            }
            Err(RecvTimeoutError::Disconnected) if exit.is_none() => std::thread::sleep(poll),
            Err(_) => {}
        }
        // After the exit, a background job may still hold the pipe: read until it goes quiet.
        match exit {
            Some((status, at)) if line.is_err() || at.elapsed() >= DRAIN => break status,
            Some(_) => continue,
            None => {}
        }
        if stopped() {
            os::kill(child.id(), false);
            let _ = child.wait();
            return Err(Error::Cancelled);
        }
        exit = child.try_wait()?.map(|s| (s, Instant::now()));
    };
    if status.success() {
        return Ok(());
    }
    let tail = Vec::from(tail).join("\n");
    Err(Error::Other(format!(
        "`{script}` failed ({status})\n{tail}"
    )))
}

#[cfg(test)]
mod tests;
