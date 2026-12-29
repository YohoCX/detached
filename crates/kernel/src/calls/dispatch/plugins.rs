use std::path::Path;

use detached_core::error::Result;
use detached_core::state::AppState;
use gpui::{App, Task};

use super::ReadCtx;
use crate::blocking;
use crate::calls::{Call, Reply, ScopeId};

pub(super) fn edit(call: Call, scope: &ScopeId, remote: bool, cx: &mut App) -> Task<Result<Reply>> {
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

pub(super) fn read(
    ctx: &ReadCtx,
    catalog_source: Option<crate::plugins::CatalogSource>,
    call: Call,
) -> std::result::Result<Result<Reply>, Box<Call>> {
    let core = &ctx.core;
    let workspace = &ctx.workspace;
    let cancel = &ctx.cancel;
    Ok(match call {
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
        call => return Err(Box::new(call)),
    })
}
