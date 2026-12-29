use std::path::{Path, PathBuf};

use detached_core::error::Result;
use detached_core::plugins;
use detached_core::plugins::files::{
    CompleteInput, CompleteResult, Keep, ReadResult, RunInput, RunResult, Taker,
};
use detached_core::plugins::host::{self, Host};
use detached_core::state::{AppState, Cancel};
use detached_core::store::{PrivateItem, RepoStore, Scope as StoreScope};
use gpui::{App, Task};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::workspace_id;
use crate::blocking::QueryId;
use crate::calls::{Call, Reply, Scope, invalid};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivateGroup {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_ext: Option<String>,
    #[serde(default)]
    pub items: Vec<PrivateItem>,
}

/// A file as it was opened: a private one is shared by all checkouts of its repository, and `from`
/// is the one it is used in.
#[derive(Clone, Debug)]
pub struct Opened {
    pub path: String,
    pub from: Option<String>,
}

impl From<&str> for Opened {
    fn from(path: &str) -> Self {
        Self {
            path: path.into(),
            from: None,
        }
    }
}

impl Scope {
    pub fn plugin_files_takers(&self, cx: &App, path: String) -> Task<Result<Vec<Taker>>> {
        if let Err(err) = self.check_plugin_files("") {
            return Task::ready(Err(err));
        }
        self.query(cx, Call::PluginFilesTakers { path }, |reply| match reply {
            Reply::PluginFilesTakers(takers) => Ok(takers),
            _ => Err(invalid()),
        })
    }

    pub fn plugin_file_read(
        &self,
        cx: &App,
        plugin: String,
        file: impl Into<Opened>,
        text: String,
        environment: Option<String>,
    ) -> Task<Result<ReadResult>> {
        if let Err(err) = self.check_plugin_files(&text) {
            return Task::ready(Err(err));
        }
        let Opened { path, from } = file.into();
        self.query(
            cx,
            Call::PluginFileRead {
                plugin,
                path,
                from,
                text,
                environment,
            },
            |reply| match reply {
                Reply::PluginFileRead(read) => Ok(read),
                _ => Err(invalid()),
            },
        )
    }

    pub fn plugin_file_run(
        &self,
        cx: &App,
        plugin: String,
        file: impl Into<Opened>,
        text: String,
        mark: u32,
        environment: Option<String>,
    ) -> (QueryId, Task<Result<RunResult>>) {
        if let Err(err) = self.check_plugin_files(&text) {
            return (QueryId::remote(0).0, Task::ready(Err(err)));
        }
        let Opened { path, from } = file.into();
        self.query_cancellable(
            cx,
            Call::PluginFileRun {
                plugin,
                path,
                from,
                text,
                mark,
                environment,
                screen: true,
            },
            |reply| match reply {
                Reply::PluginFileRun(run) => Ok(run),
                _ => Err(invalid()),
            },
        )
    }

    pub fn plugin_file_complete(
        &self,
        cx: &App,
        plugin: String,
        file: impl Into<Opened>,
        text: String,
        line: u32,
        column: u32,
    ) -> Task<Result<CompleteResult>> {
        if let Err(err) = self.check_plugin_files(&text) {
            return Task::ready(Err(err));
        }
        let Opened { path, from } = file.into();
        self.query(
            cx,
            Call::PluginFileComplete {
                plugin,
                path,
                from,
                text,
                line,
                column,
            },
            |reply| match reply {
                Reply::PluginFileComplete(complete) => Ok(complete),
                _ => Err(invalid()),
            },
        )
    }

    pub fn plugin_file_environments(
        &self,
        cx: &App,
        file: impl Into<Opened>,
    ) -> Task<Result<Vec<String>>> {
        if let Err(err) = self.check_plugin_files("") {
            return Task::ready(Err(err));
        }
        let Opened { path, from } = file.into();
        self.query(
            cx,
            Call::PluginFileEnvironments { path, from },
            |reply| match reply {
                Reply::PluginFileEnvironments(envs) => Ok(envs),
                _ => Err(invalid()),
            },
        )
    }

    /// Fills in a variable of the file at `path`.
    pub fn plugin_file_keep(
        &self,
        cx: &App,
        file: impl Into<Opened>,
        environment: Option<String>,
        (name, value): (String, String),
        to: Keep,
    ) -> Task<Result<()>> {
        if let Err(err) = self.check_plugin_files("") {
            return Task::ready(Err(err));
        }
        let Opened { path, from } = file.into();
        let call = Call::PluginFileKeep {
            path,
            from,
            environment,
            name,
            value,
            to,
        };
        self.edit(cx, call, |reply| match reply {
            Reply::PluginFileKept => Ok(()),
            _ => Err(invalid()),
        })
    }

    pub fn plugin_file_waiting(&self, cx: &App, plugin: String) -> Task<Result<Option<String>>> {
        if let Err(err) = self.check_plugin_files("") {
            return Task::ready(Err(err));
        }
        self.query(
            cx,
            Call::PluginFileWaiting { plugin },
            |reply| match reply {
                Reply::PluginFileWaiting(waiting) => Ok(waiting),
                _ => Err(invalid()),
            },
        )
    }

    pub fn plugin_private_files(&self, cx: &App, repo: String) -> Task<Result<Vec<PrivateGroup>>> {
        if let Err(err) = self.check_plugin_files("") {
            return Task::ready(Err(err));
        }
        self.query(cx, Call::PluginPrivateFiles { repo }, |reply| match reply {
            Reply::PluginPrivateFiles(groups) => Ok(groups),
            _ => Err(invalid()),
        })
    }

    pub fn plugin_private_new(
        &self,
        cx: &App,
        repo: String,
        kind: String,
        name: String,
    ) -> Task<Result<PathBuf>> {
        if let Err(err) = self.check_plugin_files("") {
            return Task::ready(Err(err));
        }
        let (scope, path) = (self.id().clone(), repo.clone());
        let done = self.edit(
            cx,
            Call::PluginPrivateNew { repo, kind, name },
            |reply| match reply {
                Reply::PluginPrivatePath(path) => Ok(path),
                _ => Err(invalid()),
            },
        );
        crate::spawn_or(
            cx,
            || Err(crate::app_closed()),
            async move |cx| {
                let out = done.await;
                if out.is_ok() {
                    cx.update(|cx| crate::invalidate::status_changed(cx, &scope, &path));
                }
                out
            },
        )
    }

    pub fn plugin_private_move(
        &self,
        cx: &App,
        repo: String,
        kind: String,
        name: String,
        share: bool,
    ) -> Task<Result<PathBuf>> {
        if let Err(err) = self.check_plugin_files("") {
            return Task::ready(Err(err));
        }
        let (scope, path) = (self.id().clone(), repo.clone());
        let done = self.edit(
            cx,
            Call::PluginPrivateMove {
                repo,
                kind,
                name,
                share,
            },
            |reply| match reply {
                Reply::PluginPrivatePath(path) => Ok(path),
                _ => Err(invalid()),
            },
        );
        crate::spawn_or(
            cx,
            || Err(crate::app_closed()),
            async move |cx| {
                let out = done.await;
                if out.is_ok() {
                    cx.update(|cx| crate::invalidate::status_changed(cx, &scope, &path));
                }
                out
            },
        )
    }
}

pub(crate) fn takers(core: &AppState, workspace: &str, path: &Path) -> Result<Reply> {
    plugins::files::takes(core, workspace_id(workspace), path).map(Reply::PluginFilesTakers)
}

/// The workspace, and the checkout a private file was opened from.
type At<'a> = (&'a str, Option<&'a str>);

pub(crate) fn read(
    core: &AppState,
    (workspace, from): At,
    plugin_id: &str,
    file: (&Path, &str),
    environment: Option<&str>,
    cancel: &Cancel,
) -> Result<Reply> {
    let plugin = plugins::active(core, workspace_id(workspace), plugin_id)?;
    let place = host::used_in(core, file.0, from.map(Path::new));
    let mut host = Host::reading(core, &plugin, (workspace, place), cancel);
    let mut handle = |method: &str, params: Value| host.handle(method, params);
    plugins::files::read(core, &plugin, file, environment, cancel, Some(&mut handle))
        .map(Reply::PluginFileRead)
}

pub(crate) fn run(
    core: &AppState,
    (workspace, from): At,
    plugin_id: &str,
    input: &RunInput<'_>,
    screen: bool,
    cancel: &Cancel,
) -> Result<Reply> {
    let plugin = plugins::active(core, workspace_id(workspace), plugin_id)?;
    let place = host::used_in(core, input.path, from.map(Path::new));
    let mut host = Host::person(core, &plugin, (workspace, place), cancel);
    let mut result = {
        let mut handle = |method: &str, params: Value| host.handle(method, params);
        plugins::files::run(core, &plugin, input, cancel, Some(&mut handle))?
    };
    if screen {
        host.unmask(&mut result);
    }
    Ok(Reply::PluginFileRun(result))
}

pub(crate) fn complete(
    core: &AppState,
    (workspace, from): At,
    plugin_id: &str,
    input: &CompleteInput<'_>,
    cancel: &Cancel,
) -> Result<Reply> {
    let plugin = plugins::active(core, workspace_id(workspace), plugin_id)?;
    let place = host::used_in(core, input.path, from.map(Path::new));
    let mut host = Host::reading(core, &plugin, (workspace, place), cancel);
    let mut handle = |method: &str, params: Value| host.handle(method, params);
    plugins::files::complete(core, &plugin, input, cancel, Some(&mut handle))
        .map(Reply::PluginFileComplete)
}

pub(crate) fn environments(core: &AppState, (workspace, from): At, path: &Path) -> Result<Reply> {
    let place = host::used_in(core, path, from.map(Path::new));
    host::environments(core, (workspace, place)).map(Reply::PluginFileEnvironments)
}

pub(crate) fn keep(
    core: &AppState,
    (workspace, from): At,
    path: &Path,
    environment: Option<&str>,
    variable: (&str, &str),
    to: Keep,
) -> Result<Reply> {
    let place = host::used_in(core, path, from.map(Path::new));
    host::keep_variable(core, (workspace, place), environment, variable, to)
        .map(|()| Reply::PluginFileKept)
}

pub(crate) fn waiting(core: &AppState, workspace: &str, plugin_id: &str) -> Reply {
    // One of its own stands in the place of the global one.
    let plugin = plugins::active(core, workspace_id(workspace), plugin_id);
    let question = plugin.ok().and_then(|p| core.plugin_files.question(&p));
    Reply::PluginFileWaiting(question)
}

pub(crate) fn private_files(core: &AppState, workspace: &str, repo: &Path) -> Result<Reply> {
    let kinds = host::private_kinds(core, workspace_id(workspace))?;
    if kinds.is_empty() {
        return Ok(Reply::PluginPrivateFiles(Vec::new()));
    }
    let store = RepoStore::open(core, repo)?;
    let mut groups = Vec::with_capacity(kinds.len());
    for (kind, default_ext) in kinds {
        let items = store.list_private(&kind)?;
        groups.push(PrivateGroup {
            kind,
            default_ext,
            items,
        });
    }
    Ok(Reply::PluginPrivateFiles(groups))
}

pub(crate) fn private_new(core: &AppState, repo: &Path, kind: &str, name: &str) -> Result<Reply> {
    let store = RepoStore::open(core, repo)?;
    store
        .new_private(core, kind, name)
        .map(Reply::PluginPrivatePath)
}

pub(crate) fn private_move(
    core: &AppState,
    repo: &Path,
    kind: &str,
    name: &str,
    share: bool,
) -> Result<Reply> {
    let store = RepoStore::open(core, repo)?;
    let to = if share {
        StoreScope::Shared
    } else {
        StoreScope::Local
    };
    store
        .move_private(core, kind, name, to)
        .map(Reply::PluginPrivatePath)
}
