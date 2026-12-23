use std::path::Path;

use detached_core::error::Result;
use detached_core::plugins;
use detached_core::plugins::files::{
    CompleteInput, CompleteResult, ReadResult, RunInput, RunResult, Taker,
};
use detached_core::state::{AppState, Cancel};
use gpui::{App, Task};

use super::workspace_id;
use crate::blocking::QueryId;
use crate::calls::{Call, Reply, Scope, invalid};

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
        path: String,
        text: String,
    ) -> Task<Result<ReadResult>> {
        if let Err(err) = self.check_plugin_files(&text) {
            return Task::ready(Err(err));
        }
        self.query(
            cx,
            Call::PluginFileRead { plugin, path, text },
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
        path: String,
        text: String,
        mark: u32,
        environment: Option<String>,
    ) -> (QueryId, Task<Result<RunResult>>) {
        if let Err(err) = self.check_plugin_files(&text) {
            return (QueryId::remote(0).0, Task::ready(Err(err)));
        }
        self.query_cancellable(
            cx,
            Call::PluginFileRun {
                plugin,
                path,
                text,
                mark,
                environment,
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
        path: String,
        text: String,
        line: u32,
        column: u32,
    ) -> Task<Result<CompleteResult>> {
        if let Err(err) = self.check_plugin_files(&text) {
            return Task::ready(Err(err));
        }
        self.query(
            cx,
            Call::PluginFileComplete {
                plugin,
                path,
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
}

pub(crate) fn takers(core: &AppState, workspace: &str, path: &Path) -> Result<Reply> {
    plugins::files::takes(core, workspace_id(workspace), path).map(Reply::PluginFilesTakers)
}

pub(crate) fn read(
    core: &AppState,
    workspace: &str,
    plugin_id: &str,
    path: &Path,
    text: &str,
    cancel: &Cancel,
) -> Result<Reply> {
    let plugin = plugins::active(core, workspace_id(workspace), plugin_id)?;
    plugins::files::read(core, &plugin, path, text, cancel, None).map(Reply::PluginFileRead)
}

pub(crate) fn run(
    core: &AppState,
    workspace: &str,
    plugin_id: &str,
    input: &RunInput<'_>,
    cancel: &Cancel,
) -> Result<Reply> {
    let plugin = plugins::active(core, workspace_id(workspace), plugin_id)?;
    plugins::files::run(core, &plugin, input, cancel, None).map(Reply::PluginFileRun)
}

pub(crate) fn complete(
    core: &AppState,
    workspace: &str,
    plugin_id: &str,
    input: &CompleteInput<'_>,
    cancel: &Cancel,
) -> Result<Reply> {
    let plugin = plugins::active(core, workspace_id(workspace), plugin_id)?;
    plugins::files::complete(core, &plugin, input, cancel, None).map(Reply::PluginFileComplete)
}
