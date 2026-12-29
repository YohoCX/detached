//! Several repositories put into a mission at once, after a look at what is made.

use super::*;
use crate::host::AssembleAct;

#[derive(Debug, Serialize, Deserialize)]
pub struct Assembly {
    pub name: String,
    pub branch: String,
    pub worktrees: Vec<ProposedWorktree>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposedWorktree {
    pub request: Request,
    pub name: String,
    pub path: String,
    pub decision: String,
    pub copies: Vec<String>,
    pub install: Option<String>,
    provider: Option<crate::plugins::Provider>,
}

pub fn assembly_repositories(core: &AppState, ws: &str) -> Result<Vec<RepoInfo>> {
    Ok(core
        .repos_of(&require_workspace(core, ws)?)
        .into_iter()
        .filter(|r| r.worktree_of.is_none() && !r.read_only)
        .collect())
}

pub fn preview_assembly(
    core: &AppState,
    ws: &str,
    id: &str,
    act: &AssembleAct,
) -> Result<Assembly> {
    let (_, plan) = plan_assembly(core, ws, load(&path(core, ws, id)?)?, act)?;
    Ok(plan)
}

fn plan_assembly(
    core: &AppState,
    ws: &str,
    mut set: Workset,
    act: &AssembleAct,
) -> Result<(Workset, Assembly)> {
    active(&set)?;
    if act.repos.is_empty() {
        return Err(Error::Other("Select at least one repository".into()));
    }
    let branch = act
        .branch
        .as_deref()
        .or_else(|| set.default_branch())
        .ok_or_else(|| Error::Other("Give the session a shared branch name".into()))?
        .to_string();
    let repos = assembly_repositories(core, ws)?;
    let owners = owned(core, None)?;
    let mut seen = HashSet::new();
    let mut worktrees = Vec::new();
    for row in &act.repos {
        crate::knowledge::require_writable(core, Path::new(&row.repo))?;
        let repo = repos
            .iter()
            .find(|r| r.path == row.repo)
            .ok_or_else(|| Error::Other(format!("{} is outside this workspace", row.repo)))?;
        let main = Path::new(&repo.path);
        let key = real(main);
        if !seen.insert(key.clone()) {
            return Err(Error::Other("Select each repository once".into()));
        }
        let old = set
            .members
            .iter()
            .position(|m| real(Path::new(&m.repo)) == key);
        if let (Some(i), Some(base)) = (old, &row.base)
            && set.members[i].stage == Stage::Ready
        {
            let moved = restart::plan(core, ws, &set, i, base)?;
            let recipe = worktree::saved_recipe(core, main, moved.provider.as_ref())?;
            worktrees.push(ProposedWorktree {
                request: Request {
                    repo: moved.repo.clone(),
                    branch: moved.branch.clone().unwrap_or_default(),
                    base: moved.base.clone(),
                },
                name: repo.name.clone(),
                path: moved.path.clone(),
                decision: format!("Starts again from {base}"),
                copies: recipe.copies,
                install: recipe.install,
                provider: moved.provider.clone(),
            });
            set.members[i] = moved;
            continue;
        }
        if old.is_some_and(|i| set.members[i].stage != Stage::Pending) {
            return Err(Error::Other(format!(
                "{} is already in the session",
                repo.name
            )));
        }
        if row.branch.is_some() {
            worktree::check_branch(core, main, &branch)?;
        }
        let request = Request {
            repo: repo.path.clone(),
            branch: row.branch.clone().unwrap_or_else(|| branch.clone()),
            base: row.base.clone(),
        };
        let previous = old.map(|i| &set.members[i]);
        let recipe = match previous {
            Some(member) => worktree::saved_recipe(core, main, member.provider.as_ref()),
            None => worktree::select_recipe(core, main, ws),
        };
        let preview = recipe
            .and_then(|recipe| preview_managed(core, repo, &request, recipe))
            .map_err(|e| Error::Other(format!("{}: {e}", repo.name)))?;
        if let Some(owner) = owners.get(&real(&preview.path)) {
            return Err(Error::Other(format!("Worktree path reserved by {owner}")));
        }
        let member = pending_member(
            core,
            repo,
            &request,
            &preview.path,
            &preview.recipe,
            previous.filter(|m| m.base == request.base),
        );
        worktrees.push(ProposedWorktree {
            request,
            name: repo.name.clone(),
            path: member.path.clone(),
            decision: preview.decision,
            copies: preview.recipe.copies,
            install: preview.recipe.install,
            provider: member.provider.clone(),
        });
        if let Some(i) = old {
            set.members[i] = member;
        } else {
            set.add_member(member);
        }
    }
    set.branch = Some(branch.clone());
    let plan = Assembly {
        name: set.name.clone(),
        branch,
        worktrees,
    };
    Ok((set, plan))
}

pub fn assemble(
    core: &AppState,
    ws: &str,
    id: &str,
    act: &AssembleAct,
    approved: &Assembly,
    cancel: &Cancel,
    progress: &(dyn Fn(&str) + Sync),
) -> Result<Workset> {
    let (mut set, plan) = {
        let _guard = lock(core)?;
        worktree::cancelled(cancel)?;
        let path = path(core, ws, id)?;
        let mut saved = load(&path)?;
        let (mut set, plan) = plan_assembly(core, ws, saved.clone(), act)?;
        // The mission may have got its name meanwhile.
        if (&plan.branch, &plan.worktrees) != (&approved.branch, &approved.worktrees) {
            return Err(Error::Other(
                "The worktree plan changed. Ask for approval again.".into(),
            ));
        }
        worktree::cancelled(cancel)?;
        for row in &plan.worktrees {
            let Some(i) = set
                .members
                .iter()
                .position(|m| m.repo == row.request.repo && m.stage == Stage::Adding)
            else {
                continue;
            };
            worktree::cancelled(cancel)?;
            if let Some(head) = restart::switch(core, &set.members[i])? {
                set.members[i].base_sha = head;
                set.members[i].state = MemberState::CopyFailed;
            }
            if let Some(j) = saved
                .members
                .iter()
                .position(|m| m.repo == row.request.repo)
            {
                saved.members[j] = set.members[i].clone();
            } else {
                saved.add_member(set.members[i].clone());
            }
            save(&path, &saved)?;
        }
        save(&path, &set)?;
        (set, plan)
    };
    for row in &plan.worktrees {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let repo = &row.request.repo;
        let job = Job {
            ws,
            id,
            repo,
            cancel,
            progress,
        };
        set = provision(core, job, None)?;
        if set
            .members
            .iter()
            .any(|m| m.repo == *repo && m.error.is_some())
        {
            break;
        }
    }
    Ok(set)
}
