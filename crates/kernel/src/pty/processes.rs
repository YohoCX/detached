//! Process-tree handles for live local PTYs.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};

use detached_core::os;
use detached_core::proc::pty::CommandBuilder;

use super::{Id, Ptys};

pub(super) enum RunKind {
    Shell,
    Command(String),
    Plugin,
}

pub(super) fn prepare(
    command: Option<CommandBuilder>,
    default_shell: fn() -> CommandBuilder,
) -> (CommandBuilder, RunKind) {
    match command {
        Some(cmd) => {
            let name = cmd
                .get_argv()
                .first()
                .map(|arg| {
                    let path = Path::new(arg);
                    path.file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy()
                        .into_owned()
                })
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Terminal".into());
            (cmd, RunKind::Command(name))
        }
        None => (default_shell(), RunKind::Shell),
    }
}

pub(super) fn folder_name(cwd: &Path) -> String {
    cwd.file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .map_or_else(|| cwd.display().to_string(), str::to_owned)
}

impl Ptys {
    /// The local process session for `id` (broker-backed or in-process), if still live.
    pub fn processes(&self, id: Id) -> Option<Arc<os::Session>> {
        let state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        #[cfg(unix)]
        if let Some(run) = state.durable.get(&id) {
            return Some(run.processes.clone());
        }
        state
            .runs
            .get(&id)
            .filter(|run| !run.ended.load(Ordering::Acquire))
            .map(|run| run.processes.clone())
    }

    /// The workspace, live folder and whether `id` is a user shell rather than a resumed agent.
    pub fn tab_env(&self, id: u64) -> Option<(String, PathBuf, bool)> {
        let (workspace, fallback, processes, is_shell) = self.tab_env_parts(id)?;
        let cwd = processes.and_then(|p| p.cwd()).unwrap_or(fallback);
        Some((workspace, cwd, is_shell))
    }

    fn tab_env_parts(&self, id: u64) -> Option<(String, PathBuf, Option<Arc<os::Session>>, bool)> {
        let state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        #[cfg(unix)]
        if let Some(run) = state.durable.get(&Id(id)) {
            return Some((
                run.place.workspace.clone(),
                run.place.cwd.clone(),
                Some(run.processes.clone()),
                true,
            ));
        }
        let run = state.runs.get(&Id(id))?;
        Some((
            run.place.workspace.clone(),
            run.place.cwd.clone(),
            (!run.ended.load(Ordering::Acquire)).then(|| run.processes.clone()),
            matches!(run.kind, RunKind::Shell),
        ))
    }

    /// Busy non-broker local shells and `run_command` programs that exit with the app.
    pub fn ends_with_app(&self) -> Vec<String> {
        self.ends_with_app_where(None)
    }

    /// Same as [`Self::ends_with_app`], limited to one local workspace.
    pub fn ends_with_app_in(&self, workspace: &str) -> Vec<String> {
        self.ends_with_app_where(Some(workspace))
    }

    fn ends_with_app_where(&self, workspace: Option<&str>) -> Vec<String> {
        let runs: Vec<_> = {
            let state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            state
                .runs
                .values()
                .filter(|run| {
                    !run.ended.load(Ordering::Acquire)
                        && workspace.is_none_or(|ws| run.place.workspace == ws)
                })
                .filter_map(|run| match &run.kind {
                    RunKind::Plugin => None,
                    RunKind::Command(name) => Some((Some(name.clone()), None, None)),
                    RunKind::Shell => Some((
                        None,
                        Some(run.processes.clone()),
                        Some(run.place.cwd.clone()),
                    )),
                })
                .collect()
        };
        runs.into_iter()
            .filter_map(|(command, processes, cwd)| {
                if let Some(name) = command {
                    return Some(name);
                }
                let processes = processes?;
                processes
                    .in_front()
                    .or_else(|| processes.job())
                    .or_else(|| {
                        processes
                            .busy()
                            .then(|| folder_name(&cwd.unwrap_or_default()))
                    })
            })
            .collect()
    }

    #[cfg(all(unix, any(test, feature = "testutil")))]
    pub fn broker_pid(&self, id: Id) -> Option<u32> {
        let broker = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .broker
            .clone()?;
        broker.metadata(id)?.broker_pid
    }
}
