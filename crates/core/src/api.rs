//! The backend's entry points for the client, one function per command.
//! `repo` is a repo's path, its id everywhere; `op_id` and `query_id` are what `cancel` takes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::git::patch::{self, FilePatch};
use crate::git::snapshot::{self, Restore};
use crate::git::{
    branches, checkout as smart, checkout_of, clone, compare, diff, log as logs, pull as pulls,
    remotes, worktree,
};
use crate::search::{find, quick};
use crate::sessions::Workset;
use crate::sessions::acceptance::stray;
use crate::settings::Settings;
use crate::state::AppState;
use crate::types::*;
use crate::{accounts, forge, os};

type Progress<'a> = &'a (dyn Fn(&str) + Sync);

pub fn get_settings(s: &AppState) -> Settings {
    s.get_settings()
}

pub fn list_repos(s: &AppState, workspace: &str) -> Vec<RepoInfo> {
    s.list_repos(workspace)
}

pub fn assign_ids(s: &AppState) -> Result<()> {
    s.assign_ids()
}

pub fn add_folder(s: &AppState, workspace: Option<String>, path: String) -> Result<Vec<RepoInfo>> {
    s.add_folder(workspace, path)
}

pub fn add_folder_in(
    s: &AppState,
    workspace: Option<String>,
    path: String,
) -> Result<(String, Vec<RepoInfo>)> {
    s.add_folder_in(workspace, path, false)
}

pub fn add_folder_with_mode(
    s: &AppState,
    workspace: Option<String>,
    path: String,
    read_only: bool,
) -> Result<(String, Vec<RepoInfo>)> {
    crate::knowledge::add_folder(s, workspace, path, read_only)
}

/// The repositories a folder has, without adding it.
pub fn find_repos(folder: &str) -> Result<Vec<RepoInfo>> {
    let folder = crate::any_path::trimmed(folder);
    let path = Path::new(folder);
    if !path.is_absolute() {
        return Err(Error::Other(format!("There is no folder {folder}")));
    }
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Err(Error::Other(format!("There is no folder {folder}"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(Error::Other(format!("There is no folder {folder}")));
        }
        Err(e) => return Err(e.into()),
    }
    std::fs::read_dir(path)?;
    Ok(crate::git::discovery::discover(&[folder.to_owned()], &[]))
}

/// Clones `url` into a new folder of `parent` and lists it in the workspace, as `add_folder_in`.
pub fn clone_repo(
    s: &AppState,
    workspace: Option<String>,
    url: &str,
    parent: &str,
    op_id: u64,
    progress: Progress,
) -> Result<(String, Vec<RepoInfo>)> {
    let path = s.op(op_id, |c| {
        clone::clone(s, url, Path::new(parent), c, progress)
    })?;
    if let Some(id) = &workspace {
        let repos = s.include_repo(id.clone(), path.clone())?;
        if repos.iter().any(|r| r.path == path) {
            return Ok((id.clone(), repos));
        }
    }
    s.add_folder_in(workspace, path, false)
}

pub fn set_repo_read_only(
    s: &AppState,
    workspace: String,
    path: String,
    read_only: bool,
) -> Result<Vec<RepoInfo>> {
    crate::knowledge::set_read_only(s, &workspace, path, read_only)
}

pub fn remove_folder(s: &AppState, workspace: String, path: String) -> Result<Vec<RepoInfo>> {
    s.remove_folder(workspace, path)
}

pub fn exclude_repo(s: &AppState, workspace: String, path: String) -> Result<Vec<RepoInfo>> {
    s.exclude_repo(workspace, path)
}

pub fn include_repo(s: &AppState, workspace: String, path: String) -> Result<Vec<RepoInfo>> {
    s.include_repo(workspace, path)
}

pub fn relocate_repo(
    s: &AppState,
    workspace: String,
    from: String,
    to: String,
) -> Result<Vec<RepoInfo>> {
    s.relocate_repo(workspace, from, to)
}

pub fn save_workspace(s: &AppState, name: String, from: Option<String>) -> Result<String> {
    s.save_workspace(name, from)
}

pub fn remove_workspace(s: &AppState, id: String) -> Result<()> {
    s.remove_workspace(id)
}

pub fn set_repo_account(
    s: &AppState,
    repo: String,
    account_id: Option<String>,
) -> Result<Settings> {
    s.set_repo_account(repo, account_id)
}

pub fn set_forge_account(
    s: &AppState,
    repo: String,
    host: String,
    account_id: Option<String>,
) -> Result<Settings> {
    s.set_forge_account(repo, host, account_id)
}

pub fn set_mr_remote(s: &AppState, repo: String, remote: Option<String>) -> Result<Settings> {
    s.set_mr_remote(repo, remote)
}

pub fn set_git_path(s: &AppState, path: Option<String>) -> Result<EnvInfo> {
    s.set_git_path(path)
}

pub fn env_info(s: &AppState) -> EnvInfo {
    s.env().info()
}

pub fn keymap_overrides(s: &AppState) -> BTreeMap<String, String> {
    s.keymap_overrides()
}

pub fn browse_folders(s: &AppState, path: Option<String>) -> Result<Folders> {
    let path = path.map(PathBuf::from).or_else(|| s.home_dir());
    let path = path
        .filter(|p| p.is_absolute())
        .ok_or_else(|| Error::Other("Choose an absolute folder path".into()))?;
    let path = os::canonical(&path)?;
    let mut children = std::fs::read_dir(&path)?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .filter_map(|path| path.into_os_string().into_string().ok())
        .collect::<Vec<_>>();
    children.sort_unstable();
    let parent = path.parent().and_then(Path::to_str).map(str::to_owned);
    let path = path
        .into_os_string()
        .into_string()
        .map_err(|_| Error::Other("The folder path is not valid UTF-8".into()))?;
    Ok(Folders {
        path,
        parent,
        children,
    })
}

/// Also drops the repo's cached quick-open lists: a status refresh follows every change.
pub fn repo_status(s: &AppState, repo: &str) -> Result<RepoStatus> {
    s.quick.invalidate(repo);
    crate::git::status::status(&s.env(), Path::new(repo))
}

/// The worktree as a tree behind a private ref, for an agent's turn.
pub fn snapshot(s: &AppState, repo: &str) -> Result<String> {
    snapshot::snapshot(s, Path::new(repo))
}

pub fn snapshot_after(s: &AppState, repo: &str, previous: &str) -> Result<String> {
    snapshot::snapshot_after(s, Path::new(repo), Some(previous))
}

pub fn snapshot_if_present(s: &AppState, repo: &str) -> Result<Option<String>> {
    snapshot::snapshot_if_present(s, Path::new(repo))
}

/// What going back to `to` changes, `end` being the tree at the end of that turn.
pub fn plan_restore(s: &AppState, repo: &str, to: &str, end: &str) -> Result<Restore> {
    snapshot::plan(s, Path::new(repo), to, end)
}

/// Returns the tree after it, to undo against; None when the worktree changed since the plan.
pub fn restore(s: &AppState, repo: &str, r: &Restore) -> Result<Option<String>> {
    snapshot::apply(s, Path::new(repo), r)
}

pub fn list_branches(s: &AppState, repo: &str) -> Result<Branches> {
    branches::list(s, Path::new(repo))
}

pub fn checkout(s: &AppState, repo: &str, target: &CheckoutTarget) -> Result<CheckoutResult> {
    smart::checkout(s, Path::new(repo), target)
}

pub fn create_branch(s: &AppState, repo: &str, name: &str, start: &str) -> Result<()> {
    branches::create(s, Path::new(repo), name, start)
}

pub fn set_upstream(s: &AppState, repo: &str, branch: &str, upstream: Option<&str>) -> Result<()> {
    branches::set_upstream(s, Path::new(repo), branch, upstream)
}

pub fn delete_branch(s: &AppState, repo: &str, name: &str, force: bool) -> Result<DeleteResult> {
    branches::delete(s, Path::new(repo), name, force)
}

pub fn delete_remote_branch(
    s: &AppState,
    repo: &str,
    branch: (&str, &str),
    force: bool,
    op_id: u64,
    progress: Progress,
) -> Result<DeleteResult> {
    s.op(op_id, |c| {
        branches::delete_remote(s, Path::new(repo), branch, force, c, progress)
    })
}

pub fn prune(s: &AppState, repo: &str, op_id: u64, progress: Progress) -> Result<()> {
    s.op(op_id, |c| branches::prune(s, Path::new(repo), c, progress))
}

/// Returns the new worktree's path.
pub fn create_worktree(
    s: &AppState,
    repo: &str,
    main: &str,
    folder: &str,
    branch: &str,
    op_id: u64,
    progress: Progress,
) -> Result<String> {
    let (repo, main, folder) = (Path::new(repo), Path::new(main), Path::new(folder));
    let path = s.op(op_id, |c| {
        worktree::check_branch(s, repo, branch)?;
        let check_free = |target: &Path| {
            let _guard = crate::sessions::lock(s)?;
            crate::sessions::require_free(s, target)
        };
        check_free(&worktree::place(&s.data_dir, main, folder, branch))?;
        crate::sessions::free_branch(s, None, repo, branch)?;
        worktree::create_checked(
            s,
            worktree::Create {
                repo,
                main,
                folder,
                branch,
                base: None,
            },
            c,
            progress,
            &check_free,
        )
    })?;
    Ok(path.display().to_string())
}

/// What goes with a worktree that no mission has.
pub fn inspect_worktree(s: &AppState, repo: &str, path: &str) -> Result<worktree::Cleanup> {
    let (repo, path) = (Path::new(repo), Path::new(path));
    crate::sessions::require_free(s, path)?;
    worktree::cleanup(s, repo, path)
}

pub fn remove_worktree(
    s: &AppState,
    repo: &str,
    path: &str,
    force: bool,
    op_id: u64,
    progress: Progress,
) -> Result<()> {
    let (repo, path) = (Path::new(repo), Path::new(path));
    s.op(op_id, |c| {
        let check_free = || {
            let _guard = crate::sessions::lock(s)?;
            crate::sessions::require_free(s, path)
        };
        check_free()?;
        worktree::remove_with_provider(
            s,
            repo,
            path,
            worktree::Remove {
                force,
                expected: None,
                provider: None,
                before_remove: Some(&check_free),
            },
            c,
            progress,
        )
    })
}

pub fn fetch(s: &AppState, repo: &str, op_id: u64, progress: Progress) -> Result<()> {
    s.op(op_id, |c| pulls::fetch(s, Path::new(repo), c, progress))
}

pub fn auto_fetch(s: &AppState, repo: &str, op_id: u64) -> Result<Option<pulls::AutoFetch>> {
    s.op(op_id, |c| pulls::auto_fetch(s, Path::new(repo), c))
}

pub fn pull(s: &AppState, repo: &str, op_id: u64, progress: Progress) -> Result<PullResult> {
    s.op(op_id, |c| pulls::pull(s, Path::new(repo), c, progress))
}

pub fn list_changes(s: &AppState, repo: &str, from: &Side, to: &Side) -> Result<Vec<FileChange>> {
    diff::list_changes(&s.env(), Path::new(repo), from, to)
}

pub fn working_line_counts(s: &AppState, repo: &str) -> Result<WorkingLineCounts> {
    diff::working_line_counts(&s.env(), Path::new(repo))
}

pub fn compare_line_counts(s: &AppState, repo: &str, base: &str) -> Result<WorkingLineCounts> {
    diff::line_counts(&s.env(), Path::new(repo), base)
}

pub fn compare_base(s: &AppState, repo: &str, base: Option<&str>) -> Result<CompareBase> {
    compare::with_base(&s.env(), Path::new(repo), base)
}

pub fn compare_work(s: &AppState, repo: &str, target: &str, began: &str) -> Result<CompareBase> {
    compare::with_target(&s.env(), Path::new(repo), target, began)
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct SessionBase {
    pub reference: String,
    #[serde(with = "crate::error::result_message")]
    pub comparison: Result<CompareBase>,
}

/// Base selection errors return directly. Comparison errors accompany the saved label.
pub fn compare_session_base(s: &AppState, member: &crate::sessions::Member) -> Result<SessionBase> {
    use crate::sessions::ComparisonBase;

    let env = s.env();
    let (reference, sha) = match member.base_here(&env) {
        ComparisonBase::Selected { reference, sha } => (reference, sha),
        ComparisonBase::Unavailable(error) => return Err(Error::Other(error)),
    };
    let comparison = sha
        .map_err(Error::Other)
        .and_then(|sha| compare::with_target(&env, Path::new(&member.path), &reference, &sha));
    Ok(SessionBase {
        reference,
        comparison,
    })
}

pub fn file_patch(
    s: &AppState,
    repo: &str,
    path: &str,
    orig_path: Option<&str>,
    left: &Side,
    right: &Side,
) -> Result<FilePatch> {
    #[cfg(feature = "testutil")]
    crate::testutil::wait_file_read(repo, path);
    patch::file_patch(s, Path::new(repo), path, orig_path, left, right)
}

pub fn read_file(s: &AppState, repo: &str, rev: Option<&str>, path: &str) -> Result<Content> {
    #[cfg(feature = "testutil")]
    crate::testutil::wait_file_read(repo, path);
    let side = rev.map_or(Side::Worktree, |rev| Side::Rev { rev: rev.into() });
    diff::content(s, Path::new(repo), &side, path)
}

/// A file outside any repo, read as `read_file` reads a working-tree one.
pub fn read_loose(file: &Path) -> Result<Content> {
    diff::loose(file)
}

/// The checkout holding `file`, if any; a private file of a plugin lies in the `.git` of one.
pub fn repo_root(file: &Path) -> Option<PathBuf> {
    checkout_of(file)
}

pub fn read_image(
    s: &AppState,
    repo: &str,
    rev: Option<&str>,
    path: &str,
) -> Result<Option<String>> {
    diff::image(s, Path::new(repo), rev, path)
}

/// Reads image bytes within the selected checkout or revision, up to the file viewer's limit.
pub fn read_image_bytes(
    s: &AppState,
    repo: &str,
    rev: Option<&str>,
    path: &str,
) -> Result<Option<Vec<u8>>> {
    diff::image_bytes(s, Path::new(repo), rev, path)
}

/// Reads image bytes from a loose file, up to the file viewer's limit.
pub fn read_loose_image(file: &Path) -> Result<Option<Vec<u8>>> {
    diff::loose_image(file)
}

/// Errors arrive as `LogEvent::Error`.
pub fn log(
    s: &AppState,
    repo: &str,
    query: &LogQuery,
    query_id: u64,
    events: &(dyn Fn(LogEvent) + Sync),
) {
    s.op(query_id, |c| {
        logs::log(&s.env(), Path::new(repo), query, query_id, c, events)
    })
}

pub fn commit_details(s: &AppState, repo: &str, sha: &str) -> Result<CommitDetails> {
    logs::commit_details(&s.env(), Path::new(repo), sha)
}

pub fn commit_subjects(s: &AppState, repo: &str, shas: &[String]) -> Result<Vec<(String, String)>> {
    logs::commit_subjects(&s.env(), Path::new(repo), shas)
}

/// None for the head of a `worktree` that never got commits of its own.
pub fn branches_containing(
    s: &AppState,
    repo: &str,
    sha: &str,
    worktree: Option<&str>,
) -> Result<Vec<String>> {
    let (env, repo) = (s.env(), Path::new(repo));
    match worktree.is_some_and(|at| !stray::has_work(&env, repo, Path::new(at))) {
        true => Ok(vec![]),
        false => logs::branches_containing(&env, repo, sha),
    }
}

pub fn merge_base(s: &AppState, repo: &str, a: &str, b: &str) -> Result<String> {
    logs::merge_base(&s.env(), Path::new(repo), a, b)
}

pub fn range_log(s: &AppState, repo: &str, base: &str, head: &str) -> Result<Vec<CommitSummary>> {
    logs::range_log(&s.env(), Path::new(repo), base, head)
}

pub fn hunk_ranges(
    s: &AppState,
    repo: &str,
    base: &str,
    head: &str,
    path: &str,
    orig_path: Option<&str>,
) -> Result<Vec<Hunk>> {
    logs::hunk_ranges(&s.env(), Path::new(repo), base, head, path, orig_path)
}

pub fn fetch_mr(
    s: &AppState,
    repo: &str,
    remote: &str,
    head_ref: &str,
    target_branch: &str,
    op_id: u64,
    progress: Progress,
) -> Result<String> {
    s.op(op_id, |c| {
        remotes::fetch_mr(
            s,
            Path::new(repo),
            remote,
            head_ref,
            target_branch,
            c,
            progress,
        )
    })
}

pub fn list_accounts(s: &AppState) -> Result<Vec<Account>> {
    accounts::load(&s.config_dir)
}

pub fn save_account(s: &AppState, input: AccountInput) -> Result<Account> {
    accounts::save(s, input)
}

pub fn sign_in(s: &AppState, input: AccountInput) -> Result<Account> {
    accounts::sign_in(s, input)
}

pub fn remove_account(s: &AppState, id: &str) -> Result<()> {
    accounts::remove(s, id)
}

pub fn verify_account(s: &AppState, id: &str) -> Result<VerifyResult> {
    accounts::verify(s, id)
}

pub fn repo_accounts(s: &AppState, repo: &str) -> Result<Vec<HostAccount>> {
    accounts::repo_accounts(s, Path::new(repo))
}

pub fn forge_hosts(s: &AppState, repo: &str) -> Result<ForgeHosts> {
    forge::forge_hosts(s, Path::new(repo))
}

pub fn commit_url(s: &AppState, repo: &str, sha: &str) -> Result<Option<String>> {
    forge::commit_url(s, Path::new(repo), sha)
}

pub fn list_mrs(s: &AppState, repo: &str, filter: MrFilter) -> Result<Vec<MergeRequest>> {
    forge::list_mrs(s, Path::new(repo), filter)
}

pub fn current_mr(s: &AppState, repo: &str) -> Result<Option<MergeRequest>> {
    forge::current_mr(s, Path::new(repo))
}

pub fn get_mr(s: &AppState, repo: &str, number: u64) -> Result<MergeRequest> {
    forge::get_mr(s, Path::new(repo), number)
}

pub fn sessions_for_mr(s: &AppState, sets: &[Workset], number: u64, op_id: u64) -> Vec<String> {
    s.op(op_id, |cancel| {
        forge::sessions_for_mr(s, sets, number, cancel)
    })
}

pub fn mr_threads(s: &AppState, repo: &str, number: u64) -> Result<Vec<Thread>> {
    forge::mr_threads(s, Path::new(repo), number)
}

pub fn mr_action(s: &AppState, repo: &str, number: u64, action: &MrAction) -> Result<()> {
    forge::mr_action(s, Path::new(repo), number, action)
}

pub fn mr_action_on(
    s: &AppState,
    repo: &str,
    project: &Project,
    number: u64,
    action: &MrAction,
) -> Result<()> {
    forge::mr_action_on(s, Path::new(repo), Some(project), number, action)
}

pub fn new_mr(s: &AppState, repo: &str) -> Result<NewMr> {
    forge::new_mr(s, Path::new(repo))
}

pub fn create_mr(s: &AppState, repo: &str, input: &CreateMr) -> Result<MergeRequest> {
    forge::create_mr(s, Path::new(repo), input)
}

pub fn create_mr_from(
    s: &AppState,
    repo: &str,
    input: &CreateMr,
    source: &NewMr,
) -> Result<MergeRequest> {
    forge::create_mr_from(s, Path::new(repo), input, source)
}

pub fn list_pipelines(
    s: &AppState,
    repo: &str,
    all: bool,
    branch: Option<&str>,
) -> Result<Vec<Pipeline>> {
    forge::list_pipelines(s, Path::new(repo), all, branch)
}

pub fn mr_pipelines(s: &AppState, repo: &str, number: u64) -> Result<Vec<Pipeline>> {
    forge::mr_pipelines(s, Path::new(repo), number)
}

pub fn pipeline_jobs(s: &AppState, repo: &str, project: &Project, id: u64) -> Result<Vec<Stage>> {
    forge::pipeline_jobs(s, Path::new(repo), project, id)
}

pub fn pipeline_action(
    s: &AppState,
    repo: &str,
    project: &Project,
    id: u64,
    action: PipelineAction,
) -> Result<()> {
    forge::pipeline_action(s, Path::new(repo), project, id, action)
}

pub fn job_action(
    s: &AppState,
    repo: &str,
    project: &Project,
    id: u64,
    action: JobAction,
) -> Result<()> {
    forge::job_action(s, Path::new(repo), project, id, action)
}

pub fn job_log(
    s: &AppState,
    repo: &str,
    project: &Project,
    id: u64,
    offset: u64,
) -> Result<JobLogChunk> {
    forge::job_log(s, Path::new(repo), project, id, offset)
}

// JSON can use six bytes for each byte of a trace.
const JOB_LOG_PAGE: usize = 4 << 20;

pub fn job_log_page(
    s: &AppState,
    repo: &str,
    project: &Project,
    id: u64,
    offset: u64,
) -> Result<JobLogChunk> {
    forge::job_log_page(s, Path::new(repo), project, id, offset, JOB_LOG_PAGE)
}

pub fn job_log_tail(
    s: &AppState,
    repo: &str,
    project: &Project,
    id: u64,
    limit: usize,
) -> Result<JobLogChunk> {
    forge::log::tail(s, Path::new(repo), project, id, limit.min(JOB_LOG_PAGE))
}

pub fn workflows(s: &AppState, repo: &str, project: &Project) -> Result<Vec<Workflow>> {
    forge::workflows(s, Path::new(repo), project)
}

pub fn run_pipeline(s: &AppState, repo: &str, input: &RunPipeline) -> Result<Option<Pipeline>> {
    forge::run_pipeline(s, Path::new(repo), input)
}

/// Repos whose list fails (a rev missing there) are skipped, unless every one fails.
pub fn quick_open(
    s: &AppState,
    repos: &[String],
    rev: Option<&str>,
    query: &str,
    limit: u32,
) -> Result<Vec<FileMatch>> {
    quick_open_with(s, repos, rev, query, limit, None)
}

pub fn quick_open_op(
    s: &AppState,
    repos: &[String],
    rev: Option<&str>,
    query: &str,
    limit: u32,
    op_id: u64,
) -> Result<Vec<FileMatch>> {
    s.op(op_id, |c| {
        quick_open_with(s, repos, rev, query, limit, Some(c))
    })
}

fn quick_open_with(
    s: &AppState,
    repos: &[String],
    rev: Option<&str>,
    query: &str,
    limit: u32,
    cancel: Option<&crate::state::Cancel>,
) -> Result<Vec<FileMatch>> {
    let env = s.env();
    let cancelled = || cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed));
    let mut lists = vec![];
    let mut error = None;
    for repo in repos {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        match s.quick.paths_with(&env, repo, rev, cancel) {
            Ok(p) => lists.push((repo.as_str(), p)),
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e) => error = Some(e),
        }
    }
    if cancelled() {
        return Err(Error::Cancelled);
    }
    match error {
        Some(e) if lists.is_empty() => Err(e),
        _ => Ok(quick::rank(&lists, query, limit as usize)),
    }
}

/// Errors arrive as `FindEvent::Error`.
pub fn find_in_files(
    s: &AppState,
    repos: &[String],
    rev: Option<&str>,
    query: &FindQuery,
    query_id: u64,
    events: &(dyn Fn(FindEvent) + Sync),
) {
    s.op(query_id, |c| {
        find::find(&s.env(), repos, rev, query, query_id, c, events)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;

    #[test]
    fn folder_browsing_starts_at_the_hosts_home_and_lists_directories() {
        let sb = Sandbox::new();
        std::fs::create_dir(sb.path("home/child")).unwrap();
        std::fs::write(sb.path("home/file.txt"), "file").unwrap();
        let home = os::canonical(&sb.path("home")).unwrap();

        let folders = browse_folders(&sb.state, None).unwrap();
        assert_eq!(Path::new(&folders.path), home);
        assert_eq!(folders.parent.as_deref().map(Path::new), home.parent());
        assert_eq!(folders.children, [home.join("child").to_str().unwrap()]);
        assert!(browse_folders(&sb.state, Some("home".into())).is_err());
        assert!(
            browse_folders(&sb.state, Some(folders.children[0].clone()))
                .unwrap()
                .children
                .is_empty()
        );
    }
}
