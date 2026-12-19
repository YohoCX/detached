use super::*;
use crate::host::AssembleAct;
use crate::state::Cancel;
use std::cell::{Cell, RefCell};
use std::sync::atomic::Ordering;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub repo: String,
    pub branch: String,
    pub base: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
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
        let (set, plan) = plan_assembly(core, ws, load(&path)?, act)?;
        if &plan != approved {
            return Err(Error::Other(
                "The worktree plan changed. Ask for approval again.".into(),
            ));
        }
        worktree::cancelled(cancel)?;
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

pub fn preview(core: &AppState, ws: &str, request: &Request) -> Result<worktree::Preview> {
    let repo = repository(core, ws, &request.repo)?;
    let recipe = worktree::select_recipe(core, Path::new(&repo.path), ws)?;
    let value = preview_managed(core, &repo, request, recipe)?;
    if let Some(owner) = owned(core, None)?.get(&real(&value.path)) {
        return Err(Error::Other(format!("Worktree path reserved by {owner}")));
    }
    Ok(value)
}

fn preview_managed(
    core: &AppState,
    repo: &RepoInfo,
    request: &Request,
    recipe: worktree::Recipe,
) -> Result<worktree::Preview> {
    let main = Path::new(&repo.path);
    let path = managed_path(core, repo, &request.branch)?;
    worktree::check_managed_destination(core, Path::new(&repo.folder), &path)?;
    worktree::validate_copies(core, main, &recipe)?;
    worktree::preview_at(
        core,
        main,
        path,
        &request.branch,
        request.base.as_deref(),
        recipe,
    )
}

fn managed_path(core: &AppState, repo: &RepoInfo, branch: &str) -> Result<PathBuf> {
    let main = Path::new(&repo.path);
    worktree::check_branch(core, main, branch)?;
    Ok(worktree::root(&core.data_dir, main, Path::new(&repo.folder)).join(branch))
}

pub(super) fn repository(core: &AppState, ws: &str, path: &str) -> Result<RepoInfo> {
    let path = real(Path::new(path));
    core.repos_of(&require_workspace(core, ws)?)
        .into_iter()
        .find(|r| r.worktree_of.is_none() && real(Path::new(&r.path)) == path)
        .ok_or_else(|| Error::Other(format!("{} is outside this workspace", path.display())))
}

pub(super) fn path(core: &AppState, ws: &str, id: &str) -> Result<PathBuf> {
    require_workspace(core, ws)?;
    if !segment(id) || id == MAIN {
        return Err(Error::Other("Choose a named session".into()));
    }
    Ok(root(core).join(ws).join("sessions").join(id).join(MANIFEST))
}

pub(super) fn load(path: &Path) -> Result<Workset> {
    manifest(path)?.ok_or_else(|| Error::Other("Session no longer exists".into()))
}

pub fn get(core: &AppState, ws: &str, id: &str) -> Result<Workset> {
    load(&path(core, ws, id)?)
}

pub fn chat_repos(core: &AppState, workspace: &str, session: &str) -> Result<Vec<RepoInfo>> {
    let set = load(&path(core, workspace, session)?)?;
    active(&set)?;
    if set.members.is_empty() {
        return Ok(vec![]);
    }
    let attached = core.repos_of(&require_workspace(core, workspace)?);
    let listing = list_worksets(core, workspace, &attached, false)?;
    let Some(set) = listing
        .sets
        .into_iter()
        .find(|s| s.id == session && s.visible())
    else {
        return Ok(vec![]);
    };
    Ok(set
        .members
        .into_iter()
        .filter(|m| m.state.usable())
        .filter_map(|m| {
            let main = attached.iter().find(|r| {
                r.worktree_of.is_none()
                    && (r.path == m.repo || real(Path::new(&r.path)) == real(Path::new(&m.repo)))
            })?;
            Some(RepoInfo {
                path: m.path,
                worktree_of: Some(m.repo),
                ..main.clone()
            })
        })
        .collect())
}

pub fn worker_checkout(
    core: &AppState,
    workspace: &str,
    session: &str,
    repo: &str,
) -> Result<RepoInfo> {
    let checkout = chat_repos(core, workspace, session)?
        .into_iter()
        .find(|r| r.path == repo)
        .ok_or_else(|| Error::Other(format!("{repo} is not a usable worktree of this session.")))?;
    let trust = crate::council::marks::checkout(core, Path::new(repo))?;
    if !trust.trusted {
        return Err(Error::Other(format!(
            "A worker needs a trusted checkout: {repo} is {}.",
            trust.why
        )));
    }
    Ok(checkout)
}

pub fn prepare_chat(core: &AppState, cwd: &str) -> Result<()> {
    let (workspace, session) =
        chat_owner(core, cwd).ok_or_else(|| Error::Other("Invalid session chat folder".into()))?;
    let manifest = path(core, workspace, session)?;
    active(&load(&manifest)?)?;
    let folder = Path::new(cwd);
    let parent = folder
        .parent()
        .ok_or_else(|| Error::Other("Invalid chat path".into()))?;
    if let Some(path) = manifest.parent() {
        chat_ancestors(core, path)?;
    }
    for dir in [parent, folder] {
        match fs::create_dir(dir) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists && dir.symlink_metadata()?.is_dir() => {}
            result => result?,
        }
    }
    Ok(())
}

pub fn remove_chat_dir(core: &AppState, cwd: &str) -> Result<()> {
    let (ws, id) =
        chat_owner(core, cwd).ok_or_else(|| Error::Other("Invalid session chat folder".into()))?;
    let root = chat_root(core, ws, id).ok_or_else(|| Error::Other("Invalid chat path".into()))?;
    match chat_ancestors(core, &root).and_then(|()| fs::remove_dir_all(cwd).map_err(Error::from)) {
        Err(Error::Io(e)) if e.kind() == ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn chat_ancestors(core: &AppState, path: &Path) -> Result<()> {
    let root = root(core);
    for dir in path.ancestors().take_while(|d| d.starts_with(&root)) {
        if !dir.symlink_metadata()?.is_dir() {
            return Err(Error::Other(format!(
                "Invalid chat directory {}",
                dir.display()
            )));
        }
    }
    Ok(())
}

fn save(path: &Path, set: &Workset) -> Result<()> {
    crate::store::atomic(path, &serde_json::to_vec_pretty(set)?)
}

pub fn new_mission(core: &AppState, workspace: Option<&str>) -> Result<(String, Workset)> {
    let _guard = lock(core)?;
    let ws = if let Some(ws) = workspace {
        ws.to_owned()
    } else {
        let saved = core.saved_workspaces()?;
        if let Some(ws) = saved.iter().find(|ws| ws.active).or(saved.first()) {
            ws.id.clone()
        } else {
            core.save_workspace("Default".into(), None)?
        }
    };
    let set = Workset {
        id: crate::backend::random()[..16].into(),
        name: NEW_MISSION.into(),
        members: vec![],
        branch: None,
        archived: None,
        draft: false,
        awaiting_repos: true,
        created: crate::os::now(),
    };
    save_new(core, &ws, &set)?;
    Ok((ws, set))
}

pub fn begin(
    core: &AppState,
    ws: &str,
    label: &str,
    branch: &str,
    requests: &[Request],
) -> Result<Workset> {
    let _guard = lock(core)?;
    require_workspace(core, ws)?;
    if requests.is_empty() {
        return Err(Error::Other("Select at least one repository".into()));
    }
    let mut set = Workset {
        id: crate::backend::random()[..16].into(),
        name: name(label)?,
        members: vec![],
        branch: Some(branch.into()),
        archived: None,
        draft: true,
        awaiting_repos: false,
        created: crate::os::now(),
    };
    for request in requests {
        let member = pending(core, ws, &set, request)?;
        set.add_member(member);
    }
    if !requests.iter().any(|r| r.branch == branch) {
        worktree::check_branch(core, Path::new(&set.members[0].repo), branch)?;
    }
    save_new(core, ws, &set)?;
    Ok(set)
}

fn save_new(core: &AppState, ws: &str, set: &Workset) -> Result<()> {
    let path = path(core, ws, &set.id)?;
    let dir = path
        .parent()
        .ok_or_else(|| Error::Other("Invalid session path".into()))?;
    fs::create_dir_all(dir.parent().unwrap_or(dir))?;
    fs::create_dir(dir)?;
    save(&path, set)
}

pub fn discard_draft(core: &AppState, ws: &str, id: &str) -> Result<bool> {
    let _guard = lock(core)?;
    let manifest = path(core, ws, id)?;
    let set = load(&manifest)?;
    if !set.draft
        || set.members.iter().any(|m| {
            holds_claim(core, &manifest, m) || core.session_op_busy(&manifest, Path::new(&m.repo))
        })
    {
        return Ok(false);
    }
    fs::remove_file(&manifest)?;
    if let Some(dir) = manifest.parent() {
        let _ = fs::remove_dir(dir);
    }
    Ok(true)
}

fn pending(core: &AppState, ws: &str, set: &Workset, request: &Request) -> Result<Member> {
    let repo = repository(core, ws, &request.repo)?;
    crate::knowledge::require_writable(core, Path::new(&repo.path))?;
    if set
        .members
        .iter()
        .any(|m| real(Path::new(&m.repo)) == real(Path::new(&repo.path)))
    {
        return Err(Error::Other(
            "This repository is already in the session".into(),
        ));
    }
    let path = managed_path(core, &repo, &request.branch)?;
    let recipe = worktree::select_recipe(core, Path::new(&repo.path), ws)?;
    Ok(pending_member(core, &repo, request, &path, &recipe, None))
}

fn pending_member(
    core: &AppState,
    repo: &RepoInfo,
    request: &Request,
    path: &Path,
    recipe: &worktree::Recipe,
    previous: Option<&Member>,
) -> Member {
    let base = previous
        .and_then(|m| m.comparison_base.clone())
        .unwrap_or_else(|| {
            comparison_base(
                core,
                Path::new(&repo.path),
                request.base.as_deref(),
                Ok(recipe.base.clone()),
            )
        });
    Member {
        repo: repo.path.clone(),
        path: path.to_string_lossy().into_owned(),
        branch: Some(request.branch.clone()),
        base_sha: String::new(),
        state: MemberState::Provisioning,
        stage: Stage::Pending,
        error: None,
        base: request.base.clone(),
        comparison_base: Some(base),
        steps: vec![],
        registration: None,
        generation: None,
        provider: recipe
            .provider
            .as_ref()
            .map(crate::plugins::Plugin::provider),
    }
}

pub fn begin_add(core: &AppState, ws: &str, id: &str, request: &Request) -> Result<Workset> {
    let _guard = lock(core)?;
    let path = path(core, ws, id)?;
    let mut set = load(&path)?;
    active(&set)?;
    let member = pending(core, ws, &set, request)?;
    set.add_member(member);
    save(&path, &set)?;
    Ok(set)
}

pub fn add_existing(core: &AppState, ws: &str, id: &str, worktree: &str) -> Result<Workset> {
    let _guard = lock(core)?;
    let path = path(core, ws, id)?;
    let mut set = load(&path)?;
    active(&set)?;
    let selected = [real(Path::new(worktree))].into();
    let row = candidates_for(core, ws, Some(&selected))?
        .into_iter()
        .next()
        .ok_or_else(|| Error::Other("Choose a linked worktree of this workspace".into()))?;
    if let Some(error) = row.refusal {
        return Err(Error::Other(error));
    }
    crate::knowledge::require_writable(core, Path::new(&row.repo))?;
    if set.members.iter().any(|m| m.repo == row.repo) {
        return Err(Error::Other(
            "This repository is already in the session".into(),
        ));
    }
    set.add_member(row.into_member(core)?);
    save(&path, &set)?;
    Ok(set)
}

fn active(set: &Workset) -> Result<()> {
    if set.archived.is_some() {
        return Err(Error::Other("Resume this session first".into()));
    }
    Ok(())
}

pub(super) fn adding_checkout(
    core: &AppState,
    member: &Member,
) -> Option<(worktree::Linked, PathBuf)> {
    checkout(core, member)
}

pub(super) fn checkout(core: &AppState, member: &Member) -> Option<(worktree::Linked, PathBuf)> {
    let path = Path::new(&member.path);
    if !present(path) {
        return None;
    }
    let repo = Path::new(&member.repo);
    let common = real(&run::common(core, repo).ok()?);
    let env = core.env();
    let tree = worktree::linked(&env, repo)
        .ok()?
        .into_iter()
        .find(|t| t.prunable.is_none() && real(&t.path) == real(path))?;
    let registration = member_registration(&env, &common, path, member, &tree)?;
    Some((tree, registration))
}

pub struct Job<'a> {
    pub ws: &'a str,
    pub id: &'a str,
    pub repo: &'a str,
    pub cancel: &'a Cancel,
    pub progress: &'a (dyn Fn(&str) + Sync),
}

pub fn provision(core: &AppState, job: Job<'_>, override_branch: Option<&str>) -> Result<Workset> {
    let journal = path(core, job.ws, job.id)?;
    let op_lock = core.session_op_lock(&journal, Path::new(job.repo));
    let _op = op_lock.lock().unwrap_or_else(|e| e.into_inner());
    let (member, initial_stage) = {
        let _guard = lock(core)?;
        let mut set = load(&journal)?;
        let i = position(&set, job.repo)?;
        crate::knowledge::require_writable(core, Path::new(&set.members[i].repo))?;
        let mut dirty = false;
        if set.members[i].stage == Stage::Ready && override_branch.is_none() {
            let member = &mut set.members[i];
            repository(core, job.ws, &member.repo)?;
            if matches!(fs::symlink_metadata(&member.path), Err(e) if e.kind() == ErrorKind::NotFound)
            {
                member.stage = Stage::Removed;
                dirty = true;
            }
        }
        let stage = set.members[i].stage;
        if matches!(stage, Stage::Ready | Stage::Removing) {
            return Err(Error::Other(
                "This worktree does not need provisioning".into(),
            ));
        }
        let member = &mut set.members[i];
        if member.comparison_base.is_none() {
            member.comparison_base = Some(if member.base_sha.is_empty() {
                let repo = Path::new(&member.repo);
                let base =
                    worktree::saved_recipe(core, repo, member.provider.as_ref()).map(|r| r.base);
                comparison_base(core, repo, member.base.as_deref(), base)
            } else {
                member.base_ref()
            });
            dirty = true;
        }
        if let Some(branch) = override_branch {
            if stage != Stage::Pending {
                return Err(Error::Other(
                    "This repository already has a worktree".into(),
                ));
            }
            let repo = repository(core, job.ws, &member.repo)?;
            member.path = managed_path(core, &repo, branch)?
                .to_string_lossy()
                .into_owned();
            member.branch = Some(branch.into());
            member.base_sha.clear();
            member.registration = None;
            member.generation = None;
            member.error = None;
            member.steps.clear();
            dirty = true;
        }
        if dirty {
            save(&journal, &set)?;
        }
        (set.members[i].clone(), stage)
    };
    let expected = RefCell::new((member.stage, member.generation.clone()));
    let add_attempted = Cell::new(member.stage == Stage::Adding);
    let result = provision_one(core, &job, &journal, &member, &expected, &add_attempted);
    let (set, ready) = {
        let _guard = lock(core)?;
        let mut set = load(&journal)?;
        let (cur_stage, cur_gen) = expected.into_inner();
        let member = match find_expected(
            &mut set,
            job.repo,
            &member.path,
            cur_stage,
            cur_gen.as_deref(),
        ) {
            Ok(member) => member,
            Err(changed) => return Err(result.err().unwrap_or(changed)),
        };
        if let Err(e) = result {
            member.error = Some(e.to_string());
            if member.stage == Stage::Adding
                && (!add_attempted.get()
                    || matches!(e, Error::Git { .. })
                    || adding_checkout(core, member).is_none())
            {
                member.stage = if initial_stage == Stage::Removed {
                    Stage::Removed
                } else {
                    Stage::Pending
                };
            }
        } else {
            member.error = None;
        }
        member.state = match member.stage {
            Stage::Ready => MemberState::Ready,
            Stage::Pending => MemberState::Provisioning,
            Stage::Removed => MemberState::Removed,
            Stage::Install => MemberState::InstallFailed,
            _ => MemberState::CopyFailed,
        };
        let ready = member.stage == Stage::Ready;
        save(&journal, &set)?;
        (set, ready)
    };
    if ready {
        (job.progress)("Ready");
    }
    Ok(set)
}

fn find_expected<'a>(
    set: &'a mut Workset,
    repo: &str,
    path: &str,
    stage: Stage,
    generation: Option<&str>,
) -> Result<&'a mut Member> {
    let i = position(set, repo)?;
    let member = &mut set.members[i];
    if member.path != path
        || member.stage != stage
        || generation.is_some_and(|id| member.generation.as_deref() != Some(id))
    {
        return Err(Error::Other(
            "The worktree changed while provisioning. Try again.".into(),
        ));
    }
    Ok(member)
}

struct ProvisionJournal<'a> {
    core: &'a AppState,
    id: &'a str,
    repo: &'a str,
    path: &'a Path,
    member_path: &'a str,
    expected: &'a RefCell<(Stage, Option<String>)>,
}

impl ProvisionJournal<'_> {
    fn advance(
        &self,
        stage: Stage,
        head: Option<String>,
        registration: Option<PathBuf>,
    ) -> Result<()> {
        let _guard = lock(self.core)?;
        let mut set = load(self.path)?;
        let (cur_stage, cur_gen) = self.expected.borrow().clone();
        if stage == Stage::Adding
            && let Some(owner) = other_owner(self.core, self.id, self.member_path)?
        {
            return Err(Error::Other(format!("Worktree path reserved by {owner}")));
        }
        let m = find_expected(
            &mut set,
            self.repo,
            self.member_path,
            cur_stage,
            cur_gen.as_deref(),
        )?;
        m.stage = stage;
        if let Some(head) = head {
            m.base_sha = head;
        }
        if stage == Stage::Adding {
            m.registration = None;
            m.generation = None;
        }
        if let Some(registration) = registration {
            m.bind(registration)?;
        }
        let next_gen = m.generation.clone();
        if stage == Stage::Copy {
            set.draft = false;
        }
        save(self.path, &set)?;
        *self.expected.borrow_mut() = (stage, next_gen);
        Ok(())
    }

    fn record(&self, line: &str) -> Result<()> {
        let _guard = lock(self.core)?;
        let mut set = load(self.path)?;
        let (cur_stage, cur_gen) = self.expected.borrow().clone();
        let m = find_expected(
            &mut set,
            self.repo,
            self.member_path,
            cur_stage,
            cur_gen.as_deref(),
        )?;
        if m.steps.last().is_none_or(|last| last != line) {
            if m.steps.len() == 20 {
                m.steps.remove(0);
            }
            m.steps.push(line.to_owned());
            save(self.path, &set)?;
        }
        Ok(())
    }
}

fn provision_one(
    core: &AppState,
    job: &Job<'_>,
    journal: &Path,
    member: &Member,
    expected: &RefCell<(Stage, Option<String>)>,
    add_attempted: &Cell<bool>,
) -> Result<()> {
    worktree::cancelled(job.cancel)?;
    let info = repository(core, job.ws, &member.repo)?;
    let repo = Path::new(&info.path);
    let path = Path::new(&member.path);
    let branch = member
        .branch
        .as_deref()
        .ok_or_else(|| Error::Other("This worktree no longer has a branch".into()))?;
    (job.progress)(&format!("Working on {} · {branch}", info.name));
    let log = ProvisionJournal {
        core,
        id: job.id,
        repo: job.repo,
        path: journal,
        member_path: &member.path,
        expected,
    };
    {
        let _guard = lock(core)?;
        if let Some(owner) = other_owner(core, job.id, &member.path)? {
            return Err(Error::Other(format!("Worktree path reserved by {owner}")));
        }
    }
    let mut stage = member.stage;
    if stage == Stage::Adding {
        if let Some((tree, registration)) = adding_checkout(core, member) {
            stage = Stage::Copy;
            log.advance(stage, Some(tree.head), Some(registration))?;
        } else {
            stage = Stage::Pending;
            add_attempted.set(false);
            log.advance(stage, None, None)?;
        }
    }
    let record = |line: &str| log.record(line);
    let steps = worktree::Steps {
        cancel: job.cancel,
        progress: job.progress,
        record: &record,
    };
    let recipe = worktree::saved_recipe(core, repo, member.provider.as_ref())?;
    if stage != Stage::Install {
        worktree::validate_copies(core, repo, &recipe)?;
    }
    if matches!(stage, Stage::Pending | Stage::Removed) {
        if stage == Stage::Removed {
            worktree::sha(&core.env(), repo, &format!("refs/heads/{branch}"))?;
            worktree::check_branch(core, repo, branch)?;
        } else if managed_path(core, &info, branch)? != path {
            return Err(Error::Other("The managed worktree path changed".into()));
        }
        worktree::check_managed_destination(core, Path::new(&info.folder), path)?;
        let head = worktree::add(
            core,
            worktree::Add {
                repo,
                path,
                branch,
                base: member.base.as_deref(),
                recipe: &recipe,
                existing: stage == Stage::Removed,
            },
            &steps,
            &|head| log.advance(Stage::Adding, Some(head.to_owned()), None),
            Some(add_attempted),
        )?;
        let added = Member {
            stage: Stage::Adding,
            base_sha: head.clone(),
            registration: None,
            generation: None,
            ..member.clone()
        };
        let registration = checkout(core, &added)
            .ok_or_else(|| {
                Error::Other("The new worktree registration could not be verified".into())
            })?
            .1;
        log.advance(Stage::Copy, Some(head), Some(registration))?;
    } else {
        let (tree, _) = checkout(core, member)
            .ok_or_else(|| Error::Other("The worktree is missing or has moved".into()))?;
        if tree.locked.is_some() {
            return Err(Error::Other("The worktree is locked".into()));
        }
    }
    worktree::finish(
        core,
        repo,
        path,
        &recipe,
        stage == Stage::Install,
        &steps,
        &|| log.advance(Stage::Install, None, None),
    )?;
    log.record("Ready")?;
    log.advance(Stage::Ready, None, None)
}

fn other_owner(core: &AppState, id: &str, path: &str) -> Result<Option<String>> {
    Ok(owned(core, Some(id))?.remove(&real(Path::new(path))))
}

fn position(set: &Workset, repo: &str) -> Result<usize> {
    set.members
        .iter()
        .position(|m| m.repo == repo)
        .ok_or_else(|| Error::Other("That repository is no longer in the session".into()))
}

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
            } else if !present(Path::new(&member.path)) {
                member.stage = Stage::Removed;
                member.state = MemberState::Removed;
                member.error = None;
            }
        }
        if let Some(root) = chat_root(core, ws, &set.id) {
            folders.push(root);
        }
        set.archived = Some(crate::os::now());
        save(&path, &set)?;
        (set, folders)
    };
    let _ = crate::chat_index::archive_session(core, ws, id, &folders);
    Ok(set)
}

#[derive(Clone, Debug)]
pub struct FinishPreview {
    pub set: Workset,
    pub worktrees: Vec<(String, bool)>,
    pub already_gone: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct FinishOutcome {
    pub set: Workset,
    pub removed: Vec<String>,
    pub already_gone: Vec<String>,
}

struct FinishPlan {
    remove: Vec<(Member, bool)>,
    already_gone: Vec<String>,
}

fn check_finish(core: &AppState, ws: &str, set: &Workset, force: bool) -> Result<FinishPlan> {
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
        repository(core, ws, &m.repo)?;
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
        if !force && !clean {
            return Err(Error::DirtyWorktree(format!(
                "{} has uncommitted or untracked changes or ignored repositories. Commit or stash them, or call finish_session with force: true to discard them.",
                m.path
            )));
        }
        remove.push((m.clone(), clean));
    }
    Ok(FinishPlan {
        remove,
        already_gone,
    })
}

pub fn finish_preview(core: &AppState, ws: &str, id: &str, force: bool) -> Result<FinishPreview> {
    let set = load(&path(core, ws, id)?)?;
    let plan = check_finish(core, ws, &set, force)?;
    Ok(FinishPreview {
        set,
        worktrees: plan
            .remove
            .into_iter()
            .map(|(m, clean)| (m.path, clean))
            .collect(),
        already_gone: plan.already_gone,
    })
}

pub fn finish_session(
    core: &AppState,
    ws: &str,
    id: &str,
    force: bool,
    cancel: &Cancel,
    progress: &(dyn Fn(&str) + Sync),
) -> Result<FinishOutcome> {
    let set = load(&path(core, ws, id)?)?;
    let plan = check_finish(core, ws, &set, force)?;
    let mut removed = vec![];
    for (member, _) in plan.remove {
        worktree::cancelled(cancel)?;
        let job = Job {
            ws,
            id,
            repo: &member.repo,
            cancel,
            progress,
        };
        let after = remove_checked(core, job, force, false, Some(&member))?;
        if let Some(err) = after
            .members
            .iter()
            .find(|m| m.repo == member.repo)
            .and_then(|m| m.error.clone())
        {
            return Err(Error::Other(err));
        }
        removed.push(member.path);
    }
    let set = archive(core, ws, id)?;
    Ok(FinishOutcome {
        set,
        removed,
        already_gone: plan.already_gone,
    })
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
    remove_checked(core, job, force, drop_member, None)
}

pub fn remove_checked(
    core: &AppState,
    job: Job<'_>,
    force: bool,
    drop_member: bool,
    expected: Option<&Member>,
) -> Result<Workset> {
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
        repository(core, job.ws, &m.repo)?;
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
        return Ok(set);
    }
    if m.path != member.path || m.stage != Stage::Removing || m.generation != member.generation {
        return Err(result
            .err()
            .unwrap_or_else(|| Error::Other("The worktree changed while removing it.".into())));
    }
    match result {
        Ok(()) if drop_member => {
            set.members.remove(i);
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
    Ok(set)
}

pub fn drop_member(core: &AppState, ws: &str, id: &str, repo: &str) -> Result<Workset> {
    let (set, removed) = {
        let _guard = lock(core)?;
        let path = path(core, ws, id)?;
        let mut set = load(&path)?;
        active(&set)?;
        let i = position(&set, repo)?;
        if core.session_op_busy(&path, Path::new(&set.members[i].repo)) {
            return Err(Error::Other(
                "A worktree operation is in progress for this repository.".into(),
            ));
        }
        let removed = set.members.remove(i);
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
                Some((tree, registration)) if has_checkout_claim(core, m) => {
                    m.branch = tree.branch;
                    m.bind(registration)?;
                    if m.stage == Stage::Removing {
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
            return Err(Error::Other(
                "Confirm recreating the missing worktrees".into(),
            ));
        }
        if !missing {
            set.archived = None;
        }
        save(&path, &set)?;
        (set, !missing)
    };
    if reopened {
        let _ = crate::chat_index::unarchive_session(core, ws, id);
    }
    Ok(set)
}
