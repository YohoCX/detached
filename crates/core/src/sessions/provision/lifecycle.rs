use std::path::{Path, PathBuf};

use super::super::{
    Member, MemberState, Stage, Workset, chat_root, has_checkout_claim, lock, present, tasks,
};
use super::{Job, active, checkout, load, other_owner, path, position, save, told};
use crate::error::{Error, Result};
use crate::git::worktree;
use crate::logger;
use crate::said::{RECREATE, Refusal};
use crate::state::{AppState, Cancel};

pub fn archive(core: &AppState, ws: &str, id: &str) -> Result<Workset> {
    let (set, folders) = {
        let _guard = lock(core)?;
        let path = path(core, ws, id)?;
        let mut set = load(&path)?;
        active(&set)?;
        if set
            .members
            .iter()
            .any(|m| core.session_op_busy(&path, Path::new(&m.repo)))
        {
            return Err(Error::Other(
                "A worktree operation is in progress for this session.".into(),
            ));
        }
        let mut folders = Vec::new();
        for member in set.members.iter_mut().filter(|m| m.claims_path()) {
            folders.push(PathBuf::from(&member.path));
            if let Some((tree, registration)) = checkout(core, member) {
                member.branch = tree.branch;
                member.bind(registration)?;
            } else {
                release_gone(member);
            }
        }
        if let Some(root) = chat_root(core, ws, &set.id) {
            folders.push(root);
        }
        set.archived = Some(crate::os::now());
        save(&path, &set)?;
        logger::info("mission", format!("{} goes to History", told(&set)));
        (set, folders)
    };
    let _ = crate::chat_index::archive_session(core, ws, id, &folders);
    Ok(set)
}

/// Lets go of a worktree that is not on the disk.
fn release_gone(member: &mut Member) {
    if member.claims_path() && !present(Path::new(&member.path)) {
        member.stage = Stage::Removed;
        member.state = MemberState::Removed;
        member.error = None;
    }
}

/// Lets go of the worktrees of a mission in History that went since.
pub(in crate::sessions) fn release_all_gone(core: &AppState, ws: &str, id: &str) -> Result<()> {
    let _guard = lock(core)?;
    let path = path(core, ws, id)?;
    let mut set = load(&path)?;
    for member in &mut set.members {
        if !core.session_op_busy(&path, Path::new(&member.repo)) {
            release_gone(member);
        }
    }
    save(&path, &set)
}

#[derive(Clone, Debug)]
pub struct FinishPreview {
    pub set: Workset,
    pub worktrees: Vec<(String, bool)>,
    pub already_gone: Vec<String>,
    /// What git ignores in them, by the worktree.
    pub goes: Vec<(String, String)>,
    /// Files the recipe copied that were changed there.
    pub edited: Vec<String>,
}

impl FinishPreview {
    /// The worktrees with files that are nowhere else.
    pub fn unclean(&self) -> Vec<String> {
        let unclean = self.worktrees.iter().filter(|(_, clean)| !clean);
        unclean.map(|(path, _)| path.clone()).collect()
    }
}

#[derive(Clone, Debug)]
pub struct FinishOutcome {
    pub set: Workset,
    pub removed: Vec<String>,
    pub already_gone: Vec<String>,
    pub goes: Vec<(String, String)>,
    /// Branches with work of its tasks that was not brought in.
    pub kept: Vec<String>,
}

struct FinishPlan {
    remove: Vec<(Member, bool)>,
    already_gone: Vec<String>,
    goes: Vec<(String, String)>,
    edited: Vec<String>,
}

/// `may_lose` says of a worktree whether what is in it may go.
fn check_finish(
    core: &AppState,
    ws: &str,
    set: &Workset,
    may_lose: impl Fn(&str) -> bool,
) -> Result<FinishPlan> {
    active(set)?;
    let manifest = path(core, ws, &set.id)?;
    if set
        .members
        .iter()
        .any(|m| core.session_op_busy(&manifest, Path::new(&m.repo)))
    {
        return Err(Error::Other(
            "A worktree operation is in progress for this session.".into(),
        ));
    }
    let mut remove = vec![];
    let mut already_gone = vec![];
    let (mut goes, mut edited) = (vec![], vec![]);
    for m in &set.members {
        if !has_checkout_claim(core, m) {
            continue;
        }
        if checkout(core, m).is_none() {
            if present(Path::new(&m.path)) {
                return Err(Error::Other(format!(
                    "{} has a different worktree registration",
                    m.path
                )));
            }
            already_gone.push(m.path.clone());
            continue;
        }
        if let Some(owner) = other_owner(core, &set.id, &m.path)? {
            return Err(Error::Other(format!("Worktree path reserved by {owner}")));
        }
        let (_, _, preview) = cleanup_member(core, m)?;
        if preview.locked {
            return Err(Error::Other(format!(
                "{} is locked; git worktree unlock frees it.",
                m.path
            )));
        }
        if preview.detached {
            return Err(Error::Other(format!(
                "{} has a detached HEAD. Check out a branch before finishing.",
                m.path
            )));
        }
        let clean = preview.clean();
        if !clean && !may_lose(&m.path) {
            return Err(Error::DirtyWorktree(format!(
                "{} has uncommitted or untracked changes or ignored repositories. Commit or stash them, or call finish_session with force: true to discard them.",
                m.path
            )));
        }
        goes.extend(preview.goes().map(|what| (m.path.clone(), what)));
        let files = preview
            .edited
            .iter()
            .map(|file| Path::new(&m.path).join(file));
        edited.extend(files.map(|file| file.display().to_string()));
        remove.push((m.clone(), clean));
    }
    Ok(FinishPlan {
        remove,
        already_gone,
        goes,
        edited,
    })
}

pub fn finish_preview(core: &AppState, ws: &str, id: &str, force: bool) -> Result<FinishPreview> {
    let set = load(&path(core, ws, id)?)?;
    let plan = check_finish(core, ws, &set, |_| force)?;
    Ok(FinishPreview {
        set,
        worktrees: plan
            .remove
            .into_iter()
            .map(|(m, clean)| (m.path, clean))
            .collect(),
        already_gone: plan.already_gone,
        goes: plan.goes,
        edited: plan.edited,
    })
}

/// `lose` are the worktrees whose files that are nowhere else were agreed to go.
pub fn finish_session(
    core: &AppState,
    ws: &str,
    id: &str,
    lose: &[String],
    cancel: &Cancel,
    progress: &(dyn Fn(&str) + Sync),
) -> Result<FinishOutcome> {
    worktree::cancelled(cancel)?;
    let set = load(&path(core, ws, id)?)?;
    let may_lose = |path: &str| lose.iter().any(|p| p == path);
    let plan = check_finish(core, ws, &set, may_lose)?;
    let (mut removed, mut kept) = (vec![], vec![]);
    let going: Vec<_> = plan.remove.into_iter().map(|(m, _)| m).collect();
    for (at, member) in going.iter().enumerate() {
        let job = Job {
            ws,
            id,
            repo: &member.repo,
            cancel,
            progress,
        };
        match remove_whole(core, job, may_lose(&member.path), member) {
            Ok(stay) => kept.extend(stay),
            Err(e) => return Err(half_done(e, &removed, &going[at..], &kept)),
        }
        removed.push(member.path.clone());
    }
    let set = archive(core, ws, id).map_err(|e| half_done(e, &removed, &[], &kept))?;
    logger::info("mission", format!("{} is finished", told(&set)));
    Ok(FinishOutcome {
        set,
        removed,
        already_gone: plan.already_gone,
        goes: plan.goes,
        kept,
    })
}

/// Removes one worktree of a finish; returns the branches with work of its tasks.
fn remove_whole(
    core: &AppState,
    job: Job<'_>,
    force: bool,
    member: &Member,
) -> Result<Vec<String>> {
    worktree::cancelled(job.cancel)?;
    let (after, kept) = remove_checked(core, job, force, false, Some(member))?;
    let now = after.members.into_iter().find(|m| m.repo == member.repo);
    match now.and_then(|m| m.error) {
        Some(e) => Err(Error::Other(e)),
        None => Ok(kept),
    }
}

/// Says what a finish did before `e` stopped it; the next one goes on from there.
fn half_done(e: Error, removed: &[String], left: &[Member], kept: &[String]) -> Error {
    if removed.is_empty() {
        return e;
    }
    let mut text = format!("{e}\nAlready removed: {}.", removed.join(", "));
    if !left.is_empty() {
        let left: Vec<_> = left.iter().map(|m| m.path.as_str()).collect();
        text += &format!(" Still there: {}.", left.join(", "));
    }
    if !kept.is_empty() {
        let kept = kept.join(", ");
        text += &format!(" Work of tasks that was not brought in is on {kept}.");
    }
    Error::Other(text + " The mission stays open; finish it again to go on.")
}

pub fn cleanup_preview(
    core: &AppState,
    ws: &str,
    id: &str,
) -> Result<Vec<(Member, Result<worktree::Cleanup>)>> {
    let set = load(&path(core, ws, id)?)?;
    Ok(set
        .members
        .into_iter()
        .filter(Member::claims_path)
        .map(|m| {
            let result = cleanup_member(core, &m).map(|(_, _, preview)| preview);
            (m, result)
        })
        .collect())
}

fn cleanup_member(
    core: &AppState,
    m: &Member,
) -> Result<(worktree::Linked, PathBuf, worktree::Cleanup)> {
    let (tree, registration) = checkout(core, m)
        .ok_or_else(|| Error::Other("The worktree is missing or has moved".into()))?;
    let preview = worktree::cleanup_with_provider(
        core,
        Path::new(&m.repo),
        Path::new(&m.path),
        m.provider.as_ref(),
    )?;
    Ok((tree, registration, preview))
}

pub fn remove(core: &AppState, job: Job<'_>, force: bool, drop_member: bool) -> Result<Workset> {
    remove_checked(core, job, force, drop_member, None).map(|(set, _)| set)
}

/// Removes a member's worktree and those of the tasks that worked for it. Returns the branches with
/// work of these tasks that was not brought in.
pub fn remove_checked(
    core: &AppState,
    job: Job<'_>,
    force: bool,
    drop_member: bool,
    expected: Option<&Member>,
) -> Result<(Workset, Vec<String>)> {
    let (ws, id, progress) = (job.ws, job.id, job.progress);
    let (set, home) = remove_member(core, job, force, drop_member, expected)?;
    let gone = |m: &Member| m.path != home || m.stage == Stage::Removed;
    if !set.members.iter().all(gone) {
        return Ok((set, vec![]));
    }
    let kept = tasks::tree::remove_all(core, ws, id, Some(&home)).unwrap_or_else(|e| {
        logger::warn("mission", format!("The worktrees of its tasks stay: {e}"));
        progress(&format!("The worktrees of its tasks stay: {e}"));
        vec![]
    });
    Ok((set, kept))
}

fn remove_member(
    core: &AppState,
    job: Job<'_>,
    force: bool,
    drop_member: bool,
    expected: Option<&Member>,
) -> Result<(Workset, String)> {
    let journal = path(core, job.ws, job.id)?;
    let op_lock = core.session_op_lock(&journal, Path::new(job.repo));
    let _op = op_lock.lock().unwrap_or_else(|e| e.into_inner());
    let (member, stage) = {
        let _guard = lock(core)?;
        let mut set = load(&journal)?;
        let i = position(&set, job.repo)?;
        worktree::cancelled(job.cancel)?;
        let m = &mut set.members[i];
        if expected.is_some_and(|expected| {
            expected.path != m.path
                || expected
                    .generation
                    .as_ref()
                    .is_some_and(|id| m.generation.as_ref() != Some(id))
        }) {
            return Err(Error::Other(
                "The worktree changed. Inspect it again before removing it.".into(),
            ));
        }
        if let Some(owner) = other_owner(core, job.id, &m.path)? {
            return Err(Error::Other(format!("Worktree path reserved by {owner}")));
        }
        if !has_checkout_claim(core, m) {
            return Err(Error::Other("This member has no worktree to remove".into()));
        }
        let (tree, registration, _) = cleanup_member(core, m)?;
        m.branch = tree.branch;
        m.bind(registration)?;
        let stage = m.stage;
        m.stage = Stage::Removing;
        save(&journal, &set)?;
        (set.members[i].clone(), stage)
    };
    let before_remove = || {
        let _guard = lock(core)?;
        let set = load(&journal)?;
        let i = position(&set, job.repo)?;
        let m = &set.members[i];
        if m.path != member.path || m.stage != Stage::Removing || m.generation != member.generation
        {
            return Err(Error::Other(
                "The worktree changed while removing it.".into(),
            ));
        }
        Ok(())
    };
    let result = worktree::remove_with_provider(
        core,
        Path::new(&member.repo),
        Path::new(&member.path),
        worktree::Remove {
            force,
            expected: member
                .registration
                .as_deref()
                .zip(member.generation.as_deref()),
            provider: member.provider.as_ref(),
            before_remove: Some(&before_remove),
        },
        job.cancel,
        job.progress,
    );
    let _guard = lock(core)?;
    let mut set = load(&journal)?;
    let i = match position(&set, job.repo) {
        Ok(i) => i,
        Err(changed) => return Err(result.err().unwrap_or(changed)),
    };
    let m = &mut set.members[i];
    if m.path == member.path
        && m.stage == Stage::Removed
        && m.generation == member.generation
        && result.is_ok()
        && !drop_member
    {
        return Ok((set, member.path));
    }
    if m.path != member.path || m.stage != Stage::Removing || m.generation != member.generation {
        return Err(result
            .err()
            .unwrap_or_else(|| Error::Other("The worktree changed while removing it.".into())));
    }
    match result {
        Ok(()) if drop_member => {
            let removed = set.members.remove(i);
            set.drop_repo(removed.repo);
        }
        Ok(()) => {
            m.state = MemberState::Removed;
            m.stage = Stage::Removed;
            m.error = None;
        }
        Err(e) => {
            m.stage = stage;
            m.error = Some(e.to_string());
        }
    }
    save(&journal, &set)?;
    Ok((set, member.path))
}

pub fn drop_member(core: &AppState, ws: &str, id: &str, repo: &str) -> Result<Workset> {
    let (set, removed) = {
        let _guard = lock(core)?;
        let path = path(core, ws, id)?;
        let mut set = load(&path)?;
        let i = position(&set, repo)?;
        if set.members[i].claims_path() {
            active(&set)?;
        }
        if core.session_op_busy(&path, Path::new(&set.members[i].repo)) {
            return Err(Error::Other(
                "A worktree operation is in progress for this repository.".into(),
            ));
        }
        let removed = set.members.remove(i);
        set.drop_repo(removed.repo.clone());
        save(&path, &set)?;
        (set, removed)
    };
    if removed.claims_path() {
        let _ = crate::chat_index::archive_paths(core, &[PathBuf::from(removed.path)]);
    }
    Ok(set)
}

pub fn resume(core: &AppState, ws: &str, id: &str, recreate: bool) -> Result<Workset> {
    let (set, reopened) = {
        let _guard = lock(core)?;
        let path = path(core, ws, id)?;
        let mut set = load(&path)?;
        if set.archived.is_none() {
            return Err(Error::Other("This session is already open".into()));
        }
        if set
            .members
            .iter()
            .any(|m| core.session_op_busy(&path, Path::new(&m.repo)))
        {
            return Err(Error::Other(
                "A worktree operation is in progress for this session.".into(),
            ));
        }
        let mut missing = false;
        for m in &mut set.members {
            if let Some(owner) = other_owner(core, id, &m.path)? {
                return Err(Error::Other(format!("Worktree path reserved by {owner}")));
            }
            match checkout(core, m) {
                // A disk that was away took the claim, not the worktree.
                Some((tree, registration))
                    if has_checkout_claim(core, m)
                        || (m.stage == Stage::Removed && m.generation.is_some()) =>
                {
                    m.branch = tree.branch;
                    m.bind(registration)?;
                    if matches!(m.stage, Stage::Removing | Stage::Removed) {
                        m.stage = Stage::Ready;
                    }
                }
                _ if m.claims_path() && present(Path::new(&m.path)) => {
                    return Err(Error::Other(format!(
                        "{} has a different worktree registration",
                        m.path
                    )));
                }
                _ if m.stage != Stage::Pending => {
                    m.stage = Stage::Removed;
                    m.state = MemberState::Removed;
                    missing = true;
                }
                _ => {}
            }
        }
        if missing && !recreate {
            return Err(Error::Refused(Refusal::Recreate(RECREATE.into())));
        }
        if !missing {
            set.archived = None;
        }
        save(&path, &set)?;
        let _ = crate::sessions::finish::forget(core, ws, id);
        (set, !missing)
    };
    if reopened {
        logger::info("mission", format!("{} is back from History", told(&set)));
        let _ = crate::chat_index::unarchive_session(core, ws, id);
    }
    Ok(set)
}
