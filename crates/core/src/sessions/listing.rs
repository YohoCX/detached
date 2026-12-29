use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::{
    Listing, MANIFEST, Member, MemberState, Stage, Workset, holds_claim, lock_file, manifest,
    member_registration, present, real, segment, workspace_dirs,
};
use crate::council::run;
use crate::error::{Error, Result};
use crate::git::worktree;
use crate::paths::directories;
use crate::settings::FileProblem;
use crate::state::AppState;
use crate::types::RepoInfo;

pub type LinkedTrees = HashMap<PathBuf, Vec<worktree::Linked>>;
/// A mission and its workspace.
pub(super) type Placed = (String, Workset);
type RepoCache = HashMap<PathBuf, Result<(PathBuf, Vec<worktree::Linked>)>>;

pub fn list(core: &AppState, workspace: &str) -> Result<Listing> {
    let (repos, linked) = core.list_repos_with_linked(workspace);
    list_all(core, &[(workspace, &repos)], &linked)?
        .pop()
        .unwrap()
}

pub fn list_for(core: &AppState, workspace: &str, attached: &[RepoInfo]) -> Result<Listing> {
    list_all(core, &[(workspace, attached)], &HashMap::new())?
        .pop()
        .unwrap()
}

/// Lists worksets for every workspace in one manifest pass, reusing discovered worktrees.
pub fn list_all(
    core: &AppState,
    workspaces: &[(&str, &[RepoInfo])],
    known_trees: &LinkedTrees,
) -> Result<Vec<Result<Listing>>> {
    let lock = lock_file(core).ok().filter(|file| file.try_lock().is_ok());
    let mut base_problems = vec![];
    let manifests = collect_manifests(core, &mut base_problems)?;
    let mut out: Vec<Result<Listing>> = workspaces
        .iter()
        .map(|(id, _)| match segment(id) {
            true => Ok(Listing {
                sets: vec![],
                problems: base_problems.clone(),
            }),
            false => Err(Error::Other("Invalid workspace id".into())),
        })
        .collect();
    let attached: Vec<HashSet<PathBuf>> = workspaces
        .iter()
        .map(|(_, list)| attached_set(list))
        .collect();
    let mut resolver = Resolver::new(core, known_trees, lock.is_some());
    for (dir, set) in manifests {
        let idx = workspaces
            .iter()
            .position(|(id, _)| dir.file_name().is_some_and(|n| n == *id))
            .filter(|&i| out[i].is_ok());
        let target = idx.and_then(|i| {
            out[i]
                .as_mut()
                .ok()
                .map(|l| (&attached[i], &mut l.problems))
        });
        if let Some(set) = resolver.visit(&dir, set, target)
            && let Some(i) = idx
            && let Ok(listing) = &mut out[i]
        {
            listing.sets.push(set);
        }
    }
    Ok(out)
}

fn attached_set(repos: &[RepoInfo]) -> HashSet<PathBuf> {
    repos
        .iter()
        .filter(|r| r.worktree_of.is_none())
        .map(|r| real(Path::new(&r.path)))
        .collect()
}

fn push_problem(problems: &mut Vec<FileProblem>, file: PathBuf, error: Error) {
    problems.push(FileProblem {
        file,
        error: error.to_string(),
        backup: None,
    });
}

pub(super) fn collect_manifests(
    core: &AppState,
    problems: &mut Vec<FileProblem>,
) -> Result<Vec<(PathBuf, Workset)>> {
    let mut manifests = vec![];
    for dir in workspace_dirs(core)? {
        let parent = dir.join("sessions");
        match directories(&parent) {
            Ok(dirs) => {
                for path in dirs.into_iter().map(|p| p.join(MANIFEST)) {
                    match manifest(&path) {
                        Ok(Some(set)) => manifests.push((dir.clone(), set)),
                        Ok(None) => {}
                        Err(error) => push_problem(problems, path, error),
                    }
                }
            }
            Err(error) => push_problem(problems, parent, error),
        }
    }
    manifests.sort_by(|(x, a), (y, b)| (a.created, &a.id, x).cmp(&(b.created, &b.id, y)));
    Ok(manifests)
}

fn persist_migrations(
    file: &Path,
    set: &mut Workset,
    migrations: Vec<(usize, PathBuf)>,
) -> Result<()> {
    if let Some(mut saved) = manifest(file)? {
        for (i, registration) in migrations {
            saved.members[i].bind(registration)?;
            set.members[i]
                .generation
                .clone_from(&saved.members[i].generation);
        }
        crate::store::atomic(file, &serde_json::to_vec_pretty(&saved)?)?;
    }
    Ok(())
}

struct Resolver<'a> {
    core: &'a AppState,
    env: crate::env::Env,
    known_trees: &'a LinkedTrees,
    repos: RepoCache,
    claimed: HashSet<PathBuf>,
    migrate: bool,
}

impl<'a> Resolver<'a> {
    fn new(core: &'a AppState, known_trees: &'a LinkedTrees, migrate: bool) -> Self {
        Self {
            core,
            env: core.env(),
            known_trees,
            repos: HashMap::new(),
            claimed: HashSet::new(),
            migrate,
        }
    }

    fn visit(
        &mut self,
        dir: &Path,
        mut set: Workset,
        target: Option<(&HashSet<PathBuf>, &mut Vec<FileProblem>)>,
    ) -> Option<Workset> {
        let manifest_path = dir.join("sessions").join(&set.id).join(MANIFEST);
        let mut migrations = vec![];
        for (i, member) in set.members.iter_mut().enumerate() {
            let path = real(Path::new(&member.path));
            if !holds_claim(self.core, &manifest_path, member) {
                if member.stage == Stage::Adding {
                    member.stage = Stage::Pending;
                    member.state = MemberState::Provisioning;
                }
                continue;
            }
            let first = self.claimed.insert(path.clone());
            let Some((attached, _)) = &target else {
                continue;
            };
            if member.stage == Stage::Adding && !present(&path) {
                member.state = if first {
                    MemberState::Provisioning
                } else {
                    MemberState::Conflict
                };
                continue;
            }
            if !first {
                member.state = MemberState::Conflict;
                continue;
            }
            if let Some(reg) = self.resolve_member(&manifest_path, attached, member) {
                migrations.push((i, reg));
            }
        }
        let (_, problems) = target?;
        if self.migrate
            && !migrations.is_empty()
            && let Err(error) = persist_migrations(&manifest_path, &mut set, migrations)
        {
            push_problem(problems, manifest_path, error);
        }
        if set.draft && set.members.iter().any(|m| m.state.usable()) {
            set.draft = false;
        }
        (!set.draft).then_some(set)
    }

    fn resolve_member(
        &mut self,
        manifest_path: &Path,
        attached: &HashSet<PathBuf>,
        member: &mut Member,
    ) -> Option<PathBuf> {
        let path = real(Path::new(&member.path));
        let mut migrate = None;
        let repo_key = real(Path::new(&member.repo));
        member.state = if !attached.contains(&repo_key) {
            MemberState::Unavailable
        } else if !present(&path) {
            MemberState::Missing
        } else {
            match self.repos.entry(repo_key.clone()).or_insert_with(|| {
                let repo = Path::new(&member.repo);
                let common = real(&run::common(self.core, repo)?);
                let trees = match self.known_trees.get(&repo_key) {
                    Some(trees) => trees.clone(),
                    None => worktree::linked(&self.env, repo)?,
                };
                Ok((common, trees))
            }) {
                Err(_) => MemberState::Unavailable,
                Ok((common, trees)) => match trees
                    .iter()
                    .find(|t| t.prunable.is_none() && real(&t.path) == path)
                {
                    Some(tree) => {
                        if let Some(registration) =
                            member_registration(&self.env, common, &path, member, tree)
                        {
                            if member.generation.is_none() && member.stage != Stage::Adding {
                                migrate = Some(registration.clone());
                            }
                            member.registration = Some(registration);
                            member.branch.clone_from(&tree.branch);
                            match member.stage {
                                Stage::Adding | Stage::Copy => MemberState::CopyFailed,
                                Stage::Install => MemberState::InstallFailed,
                                _ => MemberState::Ready,
                            }
                        } else {
                            MemberState::Unavailable
                        }
                    }
                    None => MemberState::Missing,
                },
            }
        };
        member.busy = matches!(
            member.state,
            MemberState::CopyFailed | MemberState::InstallFailed
        ) && self
            .core
            .session_op_busy(manifest_path, Path::new(&member.repo));
        if member.stage == Stage::Removing && member.state == MemberState::Missing {
            member.stage = Stage::Removed;
            member.state = MemberState::Removed;
        }
        migrate
    }
}

pub(super) fn read_worksets(core: &AppState, attached: HashSet<PathBuf>) -> Result<Vec<Placed>> {
    let mut problems = vec![];
    let manifests = collect_manifests(core, &mut problems)?;
    let empty = HashMap::new();
    let mut resolver = Resolver::new(core, &empty, false);
    let mut sets = vec![];
    for (dir, set) in manifests {
        let of = dir
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let target = set.archived.is_none().then_some((&attached, &mut problems));
        if let Some(set) = resolver.visit(&dir, set, target) {
            sets.push((of, set));
        }
    }
    Ok(sets)
}
