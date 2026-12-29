use std::future::pending;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use detached_core::error::{Error, Result};
use detached_core::sessions::Workset;
use detached_core::state::{AppState, Cancel};
use detached_core::types::MrFilter;
use detached_core::{api, chat_index};
use futures::channel::mpsc;
use futures::future::{AbortHandle, AbortRegistration, Abortable, Either, select};
use futures::{SinkExt, Stream, StreamExt, stream};
use gpui::{App, Task};

#[cfg(test)]
use super::tests;
use super::{
    BUFFER, Call, Reply, ScopeId, WorksetQuery, chat, council, files, forge, git, history, invalid,
    jira, repos, review, settings, worksets,
};
use crate::activity::Activity;
use crate::blocking::{self, QueryId};
use crate::places::{self, Counts};
use crate::proc;
use crate::remote;
use crate::update;
use crate::workset::load;
use crate::workspace::Workspace;

/// Begins at once what changes only the app's own settings, so the quit waits for it. Another call comes back.
pub(super) fn keep(
    call: Call,
    scope: &ScopeId,
    cx: &App,
) -> std::result::Result<Task<Result<Reply>>, Box<Call>> {
    Ok(match call {
        Call::EditFileSettings(edit) => files::edit_settings(edit, cx),
        Call::EditSettings(edit) if !edit.is_of_account() => settings::edit(edit, cx),
        Call::EditEnv(edit) => {
            let (core, ws) = (crate::core(cx).clone(), scope.workspace.clone());
            blocking::save(cx, move || {
                crate::secrets::edit(&core, &ws, edit).map(|()| Reply::Written)
            })
        }
        call => return Err(Box::new(call)),
    })
}

pub(super) fn dispatch_write(
    call: Call,
    scope: &ScopeId,
    remote: bool,
    cx: &mut App,
) -> Task<Result<Reply>> {
    let call = match keep(call, scope, cx) {
        Ok(done) => return done,
        Err(call) => *call,
    };
    match call {
        Call::SaveFile { source, text, base } => files::save(source, text, Some(base), scope, cx),
        Call::EditSettings(edit) => settings::edit(edit, cx),
        call @ (Call::EditPlugin(_)
        | Call::PluginFileKeep { .. }
        | Call::PluginPrivateNew { .. }
        | Call::PluginPrivateMove { .. }
        | Call::SavePluginSecrets { .. }
        | Call::RunPluginAction { .. }
        | Call::RunPluginGlobalAction { .. }
        | Call::OpenPluginTui(_)) => edit_plugin(call, scope, remote, cx),
        Call::EditAgents(edit) => crate::agents::edit(edit, cx),
        Call::OpenAgentTerminal { cwd, id, install } => {
            crate::agents::open_terminal(cwd, id, install, scope, cx)
        }
        Call::EditFinish(edit) => {
            let (core, workspace) = (crate::core(cx).clone(), scope.workspace.clone());
            let notify = !matches!(edit, detached_core::sessions::finish::Edit::Begin { .. });
            let done = blocking::run(cx, move || {
                detached_core::sessions::finish::edit(&core, &workspace, edit)
            });
            let ws = scope.workspace.clone();
            crate::spawn_or(
                cx,
                || Err(crate::app_closed()),
                async move |cx| {
                    let record = done.await?;
                    if notify || record.completed.is_some() {
                        cx.update(|cx| finish_saved(&ws, &record, cx));
                    }
                    Ok(Reply::FinishRecord(record))
                },
            )
        }
        Call::StopFinishAgent {
            session: workset,
            entry,
        } => {
            stop_finish_agent(scope, &workset, &entry, cx);
            Task::ready(Ok(Reply::Written))
        }
        Call::EditProcess { repo, edit } => {
            let done = proc::edit(cx, scope, repo, edit);
            cx.spawn(async move |_| done.await.map(|()| Reply::Written))
        }
        Call::EditSharing(edit) => edit_sharing(edit, scope, cx),
        Call::EditWorkspace(edit) => repos::edit_workspace(edit, scope, cx),
        Call::EditBranch { repo, edit } => repos::edit_branch(repo, edit, scope, cx),
        Call::Sync { repo, op } => git::sync(repo, op, scope, cx),
        Call::EditWorktree { repo, edit } => git::edit_worktree(repo, edit, scope, cx),
        Call::AcceptSession { id, rows, action } => {
            let done = crate::workset::acceptance::start(cx, scope.clone(), id, rows, action);
            cx.spawn(async move |_| done.await.map(|()| Reply::Written))
        }
        Call::DraftAcceptance { id, draft } => review::draft(scope.clone(), id, draft, cx),
        Call::FixAction { finding, action } => review::fix(finding, action, scope, remote, cx),
        Call::EditSession(edit) => worksets::edit(edit, scope, cx),
        Call::RunWorkset { tag, run } => worksets::run(run, tag, scope, cx),
        Call::OpenChat(open) => chat::open(open, scope, cx),
        Call::StopAgent(entry) => chat::stop_agent(entry, scope, cx),
        Call::ChatAction { chat, action } => chat::action(chat, action, scope, cx),
        Call::AnswerAsk { entry, id, answer } => chat::answer(entry, id, answer, scope, cx),
        Call::EditChatHistory(edit) => chat::history_edit(edit, scope, cx),
        Call::RetitleChat { id, title } => {
            let done = crate::session::retitle(id, title, chat_index::retitle, cx);
            cx.spawn(async move |_| done.await.map(|_| Reply::Written))
        }
        call @ (Call::StartCouncil(_)
        | Call::PreviewCouncil(_)
        | Call::AcceptCouncil(_)
        | Call::MarkCouncilBranch(_)
        | Call::CouncilAction { .. }) => council::edit(call, scope, remote, cx),
        Call::CreateMr {
            repo,
            input,
            source,
        } => forge::create(repo, input, *source, scope, cx),
        Call::EditForge { repo, edit } => forge::edit(repo, edit, scope, cx),
        Call::JiraEdit(edit) => jira::edit(edit, scope, cx),
        Call::FetchMr {
            repo,
            project,
            number,
        } => forge::fetch(repo, project, number, scope, cx),
        Call::CancelOp { op } => {
            let ops = Activity::global(cx).read(cx);
            if ops.ops_in(scope).any(|current| current.id == op) {
                Activity::cancel_op(op, cx);
            }
            Task::ready(Ok(Reply::Written))
        }
        call @ (Call::OpenPty { .. } | Call::NamePty { .. } | Call::ClosePty { .. }) => {
            super::pty::serve(&scope.workspace, call, cx)
        }
        Call::HostUpdate { action } => {
            let done = update::host_action(scope.clone(), action, cx);
            cx.spawn(async move |_| done.await.map(|()| Reply::Written))
        }
        Call::EnrollRelay { url, id, code } => {
            let done = remote::enroll_relay(cx, url, id, code);
            cx.spawn(async move |_| done.await.map(|()| Reply::Written))
        }
        #[cfg(test)]
        Call::TestWrite => {
            let done = tests::test_write(cx, scope);
            cx.spawn(async move |_| done.await.map(|()| Reply::Written))
        }
        _ => unreachable!("a write call was checked before dispatch"),
    }
}

fn finish_saved(ws: &str, record: &detached_core::sessions::finish::Record, cx: &mut App) {
    if record.completed.is_some() {
        crate::hooks::finish_completed(ws, record, cx);
    }
    crate::session::history_changed(cx);
}

fn edit_sharing(
    edit: crate::sharing::SharingEdit,
    scope: &ScopeId,
    cx: &mut App,
) -> Task<Result<Reply>> {
    let repo = edit.repo().map(str::to_owned);
    let revoke = matches!(edit, crate::sharing::SharingEdit::Revoke(_));
    let core = crate::core(cx).clone();
    let done = blocking::run(cx, move || crate::sharing::edit(&core, edit));
    let scope = scope.clone();
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let result = done.await;
            cx.update(|cx| {
                if let Some(repo) = repo {
                    crate::invalidate::status_in(cx, &scope, &repo).detach();
                    if result.is_ok() {
                        crate::invalidate::process_definitions_changed(cx, &scope, &repo);
                    }
                } else if revoke && result.is_ok() {
                    crate::invalidate::checks_changed(cx);
                }
            });
            result.map(|()| Reply::Written)
        },
    )
}

fn stop_finish_agent(scope: &ScopeId, workset: &str, entry: &str, cx: &mut App) {
    let ready = crate::session::all(cx).find(|agent| {
        let run = agent.read(cx);
        run.workspace() == scope
            && run.entry_id() == entry
            && run
                .who
                .workset
                .as_ref()
                .map_or(workset == detached_core::sessions::MAIN, |(ws, id)| {
                    ws == &scope.workspace && id == workset
                })
    });
    if let Some(agent) = ready {
        crate::inbox::stop_for_finish(cx, &agent);
    }
}

fn edit_plugin(call: Call, scope: &ScopeId, remote: bool, cx: &mut App) -> Task<Result<Reply>> {
    match call {
        Call::EditPlugin(edit) => crate::plugins::change(edit, scope, remote, cx),
        Call::PluginFileKeep {
            path,
            from,
            environment,
            name,
            value,
            to,
        } => {
            let (core, ws) = (crate::core(cx).clone(), scope.workspace.clone());
            blocking::run(cx, move || {
                let variable = (name.as_str(), value.as_str());
                let (at, path) = ((&*ws, from.as_deref()), Path::new(&path));
                crate::plugins::files::keep(&core, at, path, environment.as_deref(), variable, to)
            })
        }
        Call::PluginPrivateNew { repo, kind, name } => {
            edit_private(scope, repo, cx, move |core, path| {
                crate::plugins::files::private_new(core, path, &kind, &name)
            })
        }
        Call::PluginPrivateMove {
            repo,
            kind,
            name,
            share,
        } => edit_private(scope, repo, cx, move |core, path| {
            crate::plugins::files::private_move(core, path, &kind, &name, share)
        }),
        Call::SavePluginSecrets {
            scope: target,
            id,
            vars,
        } => crate::plugins::save_secrets(&scope.workspace, target, &id, vars, cx),
        Call::RunPluginAction {
            tab,
            action,
            row,
            preview,
        } => crate::plugins::run(cx, scope, tab, action, row, preview),
        Call::RunPluginGlobalAction {
            target,
            title,
            preview,
        } => crate::plugins::run_global(cx, scope, target, title, preview),
        Call::OpenPluginTui(tab) => crate::plugins::open_tui(tab, scope, cx),
        _ => unreachable!(),
    }
}

fn edit_private(
    scope: &ScopeId,
    repo: String,
    cx: &App,
    op: impl FnOnce(&AppState, &Path) -> Result<Reply> + Send + 'static,
) -> Task<Result<Reply>> {
    let core = crate::core(cx).clone();
    let repo_key = repo.clone();
    let done = blocking::run(cx, move || op(&core, Path::new(&repo)));
    let scope = scope.clone();
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let result = done.await;
            cx.update(|cx| crate::invalidate::status_in(cx, &scope, &repo_key).detach());
            result
        },
    )
}

type Job = Box<dyn FnOnce() -> Result<Reply> + Send>;
type ForgeObs = (String, Option<MrFilter>);

struct Captured {
    job: Option<Job>,
    sessions: Vec<Workset>,
    catalog_source: Option<crate::plugins::CatalogSource>,
}

struct ReadCtx {
    core: Arc<AppState>,
    workspace: String,
    id: u64,
    cancel: Cancel,
}

fn check_network(cx: &App, cancelled: bool, stop: AbortRegistration) -> Task<Reply> {
    let check = if cancelled {
        Task::ready(Err(Error::Cancelled))
    } else {
        remote::check_network(cx)
    };
    cx.spawn(async move |_| match Abortable::new(check, stop).await {
        Ok(Ok(network)) => Reply::NetworkReport(network),
        Ok(Err(error)) => error.into(),
        Err(_) => Reply::Cancelled,
    })
}

fn prompt_receipt(cx: &App, scope: &ScopeId, chat: &str, receipt: &str, cancelled: bool) -> Reply {
    if cancelled {
        Reply::Cancelled
    } else if let Some(chat) = crate::chat::by_id(scope, chat, cx) {
        Reply::PromptReceipt(chat.read(cx).prompt_state(receipt, cx))
    } else {
        Reply::Refused("The conversation is no longer open on the host".into())
    }
}

/// What is read off the main thread by what the app knows now.
fn job(cx: &App, scope: &ScopeId, call: &Call) -> Option<Job> {
    Some(match call {
        Call::HostUpdateStatus => {
            let status = update::host_status(cx);
            Box::new(move || status().map(Reply::HostUpdateStatus))
        }
        Call::Ports => {
            let ports = crate::ports::Snapshot::capture(cx);
            Box::new(move || ports.collect().map(Reply::Ports))
        }
        Call::ProcessLog { repo, name } => {
            let log = proc::log_tail(cx, scope, repo, name);
            Box::new(move || Ok(Reply::ProcessLog(log)))
        }
        Call::RemoteInfo => {
            let info = remote::host_info(cx);
            Box::new(move || Ok(Reply::RemoteInfo(info)))
        }
        Call::Sessions { workspace } => {
            let (core, workspace) = (crate::core(cx).clone(), workspace.clone());
            let counts = Counts::capture(&ScopeId::local(workspace.clone()), cx);
            Box::new(move || places::list(&core, &workspace, counts).map(Reply::Sessions))
        }
        Call::WorksetQuery(WorksetQuery::Load(id)) => Box::new(load::read(cx, scope, id)),
        _ => return None,
    })
}

fn capture(
    cx: &App,
    scope: &ScopeId,
    call: &Call,
    cancelled: bool,
) -> (Captured, Option<ForgeObs>) {
    let captured = Captured {
        job: job(cx, scope, call).filter(|_| !cancelled),
        sessions: match call {
            Call::SessionsForMr { .. } => Workspace::get(cx).sessions_in(scope).to_vec(),
            _ => vec![],
        },
        catalog_source: matches!(call, Call::PluginCatalog { .. }).then(|| {
            cx.try_global::<crate::plugins::CatalogSource>()
                .cloned()
                .unwrap_or_default()
        }),
    };
    let forge_obs = match call {
        Call::Forge {
            repo,
            read: forge::ForgeRead::Mrs(filter),
        } => Some((repo.clone(), Some(filter.clone()))),
        Call::Forge {
            repo,
            read:
                forge::ForgeRead::Pipelines { .. }
                | forge::ForgeRead::CurrentMr
                | forge::ForgeRead::Mr(_),
        } => Some((repo.clone(), None)),
        _ => None,
    };
    (captured, forge_obs)
}

fn dispatch_repo_read(
    core: &AppState,
    id: u64,
    call: Call,
    tx: mpsc::Sender<Reply>,
    stop: AbortRegistration,
) -> Result<Reply> {
    match call {
        Call::Status { repo } => {
            detached_core::git::if_present(Path::new(&repo), || api::repo_status(core, &repo))?
                .map(Reply::Status)
                .ok_or(Error::Cancelled)
        }
        Call::WorkingLineCounts { repo, base } => match base {
            Some(base) => api::compare_line_counts(core, &repo, &base),
            None => api::working_line_counts(core, &repo),
        }
        .map(Reply::WorkingLineCounts),
        Call::Log { repo, query } => {
            history::log(&repo, &query, StreamOutput::new(core, id, tx, stop))
        }
        Call::CommitDetails {
            repo,
            shas,
            comparison,
        } => history::details(core, &repo, &shas, comparison),
        Call::CommitSubjects { repo, shas } => {
            api::commit_subjects(core, &repo, &shas).map(Reply::CommitSubjects)
        }
        Call::BranchesContaining {
            repo,
            sha,
            worktree,
        } => api::branches_containing(core, &repo, &sha, worktree.as_deref())
            .map(Reply::BranchesContaining),
        Call::CommitUrl { repo, sha } => api::commit_url(core, &repo, &sha).map(Reply::CommitUrl),
        Call::Find { repos, rev, query } => history::find(
            &repos,
            rev.as_deref(),
            &query,
            StreamOutput::new(core, id, tx, stop),
        ),
        Call::QuickOpen {
            repos,
            rev,
            query,
            limit,
        } => api::quick_open(core, &repos, rev.as_deref(), &query, limit).map(Reply::QuickOpen),
        Call::FileTree { repo, rev, dir } => {
            files::tree(core, &repo, rev.as_deref(), dir.as_deref())
        }
        Call::ReadFile { source, image } => files::read(core, source, image),
        Call::PreviewDocs(repo) => files::preview_docs(&repo),
        Call::InlineImage { root, rev, path } => {
            files::inline_image(core, &root, rev.as_deref(), &path)
        }
        Call::FilePatch(doc) => files::patch(core, doc),
        Call::CompareFiles { repo, base, target } => {
            files::compare(core, &repo, &base, target.as_deref())
        }
        Call::ResolveFiles { paths, places } => {
            let home = core.home_dir();
            Ok(Reply::OpenedFiles(
                paths
                    .iter()
                    .filter_map(|path| files::resolve(path, &places, home.as_deref()))
                    .collect(),
            ))
        }
        Call::AvailableFiles(mut files) => {
            files.retain(crate::nav::file_available);
            Ok(Reply::AvailableFiles(files))
        }
        Call::Folders { path } => api::browse_folders(core, path).map(Reply::Folders),
        Call::FindRepos { folder } => api::find_repos(&folder).map(Reply::FoundRepos),
        Call::Branches { repo } => {
            detached_core::git::if_present(Path::new(&repo), || api::list_branches(core, &repo))?
                .map(Reply::Branches)
                .ok_or(Error::Cancelled)
        }
        Call::WorktreeRecipe { repo } => git::worktree_recipe(core, &repo),
        Call::OwnCommits { repo, of } => repos::own_commits(core, id, &repo, of),
        _ => unreachable!("repo read call was matched before dispatch"),
    }
}

fn dispatch_plugin_read(
    ctx: &ReadCtx,
    catalog_source: Option<crate::plugins::CatalogSource>,
    call: Call,
) -> Result<Reply> {
    let core = &ctx.core;
    let workspace = &ctx.workspace;
    let cancel = &ctx.cancel;
    match call {
        Call::Plugins => crate::plugins::read(core, workspace),
        Call::PluginCatalog { fetch } => {
            crate::plugins::read_catalog(core, &catalog_source.unwrap_or_default(), fetch)
        }
        Call::PluginRows(tab) => crate::plugins::read_rows(core, workspace, tab, cancel),
        Call::PluginActionPreview { tab, action, row } => {
            crate::plugins::preview(core, workspace, tab, action, row)
        }
        Call::PluginSecrets { scope, id } => {
            crate::plugins::read_secrets(core, workspace, scope, &id)
        }
        Call::PluginLog { scope, id } => crate::plugins::read_log(core, workspace, scope, &id),
        Call::TestPluginMcp(install) => crate::plugins::test_mcp(core, workspace, install, cancel),
        Call::PluginGlobalActionPreview(target) => {
            crate::plugins::preview_global(core, workspace, target)
        }
        Call::CheckPluginUpdate(target) => {
            crate::plugins::check_update(core, workspace, target, cancel)
        }
        Call::PluginExtDocsSearch {
            query,
            provider,
            limit,
        } => crate::plugins::search_ext_docs(
            core,
            workspace,
            &query,
            provider.as_deref(),
            limit,
            cancel,
        ),
        Call::PluginExtDocGet { provider, id } => {
            crate::plugins::get_ext_doc(core, workspace, &provider, &id, cancel)
        }
        Call::PluginFilesTakers { path } => {
            crate::plugins::files::takers(core, workspace, Path::new(&path))
        }
        Call::PluginFileRead {
            plugin,
            path,
            from,
            text,
            environment,
        } => {
            let file = (Path::new(&path), text.as_str());
            let environment = environment.as_deref();
            let at = (&**workspace, from.as_deref());
            crate::plugins::files::read(core, at, &plugin, file, environment, cancel)
        }
        Call::PluginFileRun {
            plugin,
            path,
            from,
            text,
            mark,
            environment,
            screen,
        } => {
            let input = detached_core::plugins::files::RunInput {
                path: Path::new(&path),
                text: &text,
                mark,
                environment: environment.as_deref(),
            };
            let at = (&**workspace, from.as_deref());
            crate::plugins::files::run(core, at, &plugin, &input, screen, cancel)
        }
        Call::PluginFileComplete {
            plugin,
            path,
            from,
            text,
            line,
            column,
        } => {
            let input = detached_core::plugins::files::CompleteInput {
                path: Path::new(&path),
                text: &text,
                line,
                column,
            };
            let at = (&**workspace, from.as_deref());
            crate::plugins::files::complete(core, at, &plugin, &input, cancel)
        }
        Call::PluginFileEnvironments { path, from } => {
            let at = (&**workspace, from.as_deref());
            crate::plugins::files::environments(core, at, Path::new(&path))
        }
        Call::PluginFileWaiting { plugin } => {
            Ok(crate::plugins::files::waiting(core, workspace, &plugin))
        }
        Call::PluginPrivateFiles { repo } => {
            crate::plugins::files::private_files(core, workspace, Path::new(&repo))
        }
        _ => unreachable!("plugin read call was matched before dispatch"),
    }
}

fn dispatch_workspace_read(ctx: &ReadCtx, captured: Captured, call: Call) -> Result<Reply> {
    let core = &ctx.core;
    let workspace = &ctx.workspace;
    match call {
        Call::Forge { repo, read } => forge::read(core, &repo, read),
        Call::JiraRead(read) => jira::read(core, workspace, read),
        Call::SessionsForMr { number } => Ok(Reply::SessionsForMr(api::sessions_for_mr(
            core,
            &captured.sessions,
            number,
            ctx.id,
        ))),
        Call::ReadSettings { repo } => Ok(settings::read(core, repo.as_deref())),
        Call::Skills { repo } => {
            let ws = (!workspace.is_empty()).then_some(workspace.as_str());
            detached_core::skills::Skills::load_in(core, ws, repo.as_deref()).map(Reply::Skills)
        }
        Call::Docs { repo } => Ok(Reply::Docs(detached_core::docs::Docs::load(
            &core.env(),
            Path::new(&repo),
        ))),
        Call::EnvOverrides { checkout } => {
            crate::secrets::overrides(core, workspace, &checkout).map(Reply::EnvOverrides)
        }
        Call::ProcessDefinitions { repo } => {
            detached_core::processes::list(core, (workspace.as_str(), &repo))
                .map(Reply::ProcessDefinitions)
        }
        Call::CheckScripts { repo } => {
            detached_core::processes::scripts::candidates(repo.as_ref()).map(Reply::CheckScripts)
        }
        Call::ReadSharing { repo } => crate::sharing::read(core, &repo).map(Reply::Sharing),
        Call::WorkHistory => {
            detached_core::sessions::finish::list(core, workspace).map(Reply::WorkHistory)
        }
        Call::ReportManifest(report) => {
            detached_core::report::manifest(core, workspace, &report).map(Reply::ReportManifest)
        }
        Call::ReportChunk {
            report,
            part,
            offset,
        } => detached_core::report::chunk(core, workspace, &report, &part, offset)
            .map(Reply::ReportChunk),
        Call::PreviewSharing { repo, item } => {
            if item.scope == detached_core::store::Scope::Personal {
                Err(Error::Other("This item does not need acceptance.".into()))
            } else {
                detached_core::store::RepoStore::open(core, repo.as_ref())
                    .and_then(|store| store.preview(core, &item))
                    .map(Reply::SharingPreview)
            }
        }
        Call::VerifyAccount(id) => api::verify_account(core, &id).map(Reply::AccountVerified),
        Call::PreviewAcceptance(id) => review::preview(core, workspace, &id),
        Call::ReadLimits => detached_core::limits::Snapshot::load(core).map(Reply::Limits),
        Call::WorksetQuery(query) => worksets::query(core, workspace, query),
        Call::ChatQuery(query) => chat::query(core, workspace, query, &ctx.cancel),
        Call::CouncilHistory { repo, read_only } => crate::council::history(core, &repo, read_only)
            .map(|rounds| Reply::CouncilHistory(Box::new(rounds))),
        _ => unreachable!("a query call was checked before dispatch"),
    }
}

fn run_read(
    ctx: &ReadCtx,
    call: Call,
    captured: Captured,
    tx: mpsc::Sender<Reply>,
    stop: AbortRegistration,
) -> Result<Reply> {
    match call {
        call @ (Call::Status { .. }
        | Call::WorkingLineCounts { .. }
        | Call::Log { .. }
        | Call::CommitDetails { .. }
        | Call::CommitSubjects { .. }
        | Call::BranchesContaining { .. }
        | Call::CommitUrl { .. }
        | Call::Find { .. }
        | Call::QuickOpen { .. }
        | Call::FileTree { .. }
        | Call::ReadFile { .. }
        | Call::PreviewDocs(_)
        | Call::InlineImage { .. }
        | Call::FilePatch(_)
        | Call::CompareFiles { .. }
        | Call::ResolveFiles { .. }
        | Call::AvailableFiles(_)
        | Call::Folders { .. }
        | Call::FindRepos { .. }
        | Call::Branches { .. }
        | Call::OwnCommits { .. }
        | Call::WorktreeRecipe { .. }) => dispatch_repo_read(&ctx.core, ctx.id, call, tx, stop),
        call @ (Call::Plugins
        | Call::PluginCatalog { .. }
        | Call::PluginRows(_)
        | Call::PluginActionPreview { .. }
        | Call::PluginSecrets { .. }
        | Call::PluginLog { .. }
        | Call::TestPluginMcp(_)
        | Call::PluginGlobalActionPreview(_)
        | Call::CheckPluginUpdate(_)
        | Call::PluginExtDocsSearch { .. }
        | Call::PluginExtDocGet { .. }
        | Call::PluginFilesTakers { .. }
        | Call::PluginFileRead { .. }
        | Call::PluginFileRun { .. }
        | Call::PluginFileComplete { .. }
        | Call::PluginFileEnvironments { .. }
        | Call::PluginFileWaiting { .. }
        | Call::PluginPrivateFiles { .. }) => {
            dispatch_plugin_read(ctx, captured.catalog_source, call)
        }
        call => dispatch_workspace_read(ctx, captured, call),
    }
}

pub(super) fn dispatch(
    cx: &App,
    scope: &ScopeId,
    call: Call,
    cancelled: bool,
) -> (QueryId, impl Stream<Item = Reply> + use<>) {
    let (wake, stop) = AbortHandle::new_pair();
    let op = QueryId::local(cx, Some(wake));
    if cancelled {
        op.cancel();
    }
    let core = crate::core(cx).clone();
    let id = op.id;
    let (tx, rx) = mpsc::channel(BUFFER);
    if matches!(&call, Call::CheckNetwork) {
        core.ops.finish(id);
        return (
            op,
            rx.chain(stream::once(check_network(cx, cancelled, stop))),
        );
    }
    if let Call::PromptReceipt { chat, receipt } = &call {
        core.ops.finish(id);
        let reply = prompt_receipt(cx, scope, chat, receipt, cancelled);
        return (op, rx.chain(stream::once(Task::ready(reply))));
    }
    let cancel = core.ops.start(id);
    let (captured, forge_obs) = capture(cx, scope, &call, cancelled);
    let ctx = ReadCtx {
        core,
        workspace: scope.workspace.clone(),
        id,
        cancel,
    };
    let ask = matches!(&call, Call::Forge { read, .. } if read.asks());
    let done = blocking::run_as(cx, ask, move || {
        let result = if ctx.cancel.load(Ordering::SeqCst) {
            Err(Error::Cancelled)
        } else if let Some(job) = captured.job {
            job()
        } else {
            run_read(&ctx, call, captured, tx, stop)
        };
        ctx.core.ops.finish(ctx.id);
        if ctx.cancel.load(Ordering::SeqCst) {
            Reply::Cancelled
        } else {
            result.unwrap_or_else(Reply::from)
        }
    });
    let done = if let Some((repo, filter)) = forge_obs {
        let forge_ws = scope.workspace.clone();
        crate::spawn_or(
            cx,
            || Reply::Cancelled,
            async move |cx| {
                let reply = done.await;
                if let Reply::Forge(view) = &reply {
                    cx.update(|cx| {
                        crate::hooks::observe_forge(&forge_ws, &repo, filter.as_ref(), view, cx)
                    });
                }
                reply
            },
        )
    } else {
        done
    };
    (op, rx.chain(stream::once(done)))
}

pub(super) struct StreamOutput<'a> {
    pub(super) core: &'a AppState,
    pub(super) id: u64,
    tx: mpsc::Sender<Reply>,
    stop: Abortable<std::future::Pending<()>>,
    pub(super) result: Result<Reply>,
}

impl<'a> StreamOutput<'a> {
    pub(super) fn new(
        core: &'a AppState,
        id: u64,
        tx: mpsc::Sender<Reply>,
        stop: AbortRegistration,
    ) -> Self {
        Self {
            core,
            id,
            tx,
            stop: Abortable::new(pending(), stop),
            result: Err(invalid()),
        }
    }

    pub(super) fn send(&mut self, chunk: Reply) {
        let sent = futures::executor::block_on(select(&mut self.stop, self.tx.send(chunk)));
        if !matches!(sent, Either::Right((Ok(()), _))) {
            self.core.ops.cancel(self.id);
        }
    }
}
