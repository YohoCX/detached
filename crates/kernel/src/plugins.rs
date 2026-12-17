use std::collections::{BTreeSet, HashMap};
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::plugins::{self, Cmd, Plugin, Row, State};
use detached_core::proc::Spec;
use detached_core::state::AppState;
use gpui::{App, Entity, Global, Task};
use serde::{Deserialize, Serialize};

use crate::activity::Activity;
use crate::blocking;
use crate::calls::{
    Call, HostedPty, Machine, Reply, Scope, ScopeId, WriteOutcome, invalid, written,
};
use crate::pty::{self, Ptys};
use crate::resource::{self, Input, On, Policy, Resource};

const LIST: &str = "plugins";

#[derive(Default)]
pub(crate) struct DevDirs(BTreeSet<String>);

impl Global for DevDirs {}

pub(crate) fn dev_dirs(cx: &App) -> BTreeSet<String> {
    cx.try_global::<DevDirs>()
        .map_or_else(BTreeSet::new, |d| d.0.clone())
}

fn sync_dev_dirs(dirs: BTreeSet<String>, cx: &mut App) {
    if dev_dirs(cx) != dirs {
        cx.set_global(DevDirs(dirs));
    }
}

pub(crate) fn init(cx: &mut App) {
    cx.default_global::<DevDirs>();
    cx.on_app_quit(|cx| {
        let core = crate::core(cx).clone();
        let (stopped, done) = futures::channel::oneshot::channel();
        if !cx.is_test() {
            blocking::submit(Box::new(move || {
                core.stop_plugin_mcp();
                _ = stopped.send(());
            }));
        }
        async move { _ = done.await }
    })
    .detach();
}

pub fn list(cx: &mut App, scope: Scope) -> Entity<Resource<Vec<Plugin>>> {
    resource::named(
        cx,
        scope,
        LIST.into(),
        Policy {
            fresh_for: Some(Duration::from_secs(30)),
            poll: None,
        },
        vec![On::Plugins],
        |scope, cx| {
            scope.query(cx, Call::Plugins, |reply| match reply {
                Reply::Plugins(plugins) => Ok(plugins),
                _ => Err(invalid()),
            })
        },
    )
}

pub fn loaded<'a>(cx: &'a App, scope: &ScopeId) -> Option<&'a [Plugin]> {
    resource::find_named::<Vec<Plugin>>(cx, scope, LIST)?
        .read(cx)
        .value
        .as_deref()
}

#[derive(Clone, Serialize, Deserialize)]
pub struct InstallRef {
    scope: plugins::Scope,
    id: String,
    hash: String,
}

impl From<&Plugin> for InstallRef {
    fn from(plugin: &Plugin) -> Self {
        Self {
            scope: plugin.scope.clone(),
            id: plugin.manifest.id.clone(),
            hash: plugin.hash.clone(),
        }
    }
}

impl InstallRef {
    fn matches(&self, plugin: &Plugin) -> bool {
        self.scope == plugin.scope
            && self.id == plugin.manifest.id
            && (plugin.dev || self.hash == plugin.hash)
    }

    fn changed(&self) -> Error {
        Error::Other(format!("{} changed. Review it again.", self.id))
    }
}

#[derive(Serialize, Deserialize)]
pub enum Edit {
    Add(plugins::Scope, PathBuf),
    AddDev(plugins::Scope, PathBuf),
    Update(InstallRef, PathBuf),
    Enable(InstallRef, bool),
    Remove(InstallRef),
    Approve(InstallRef),
}

#[derive(Clone, Serialize, Deserialize)]
pub struct TabRef {
    pub install: InstallRef,
    pub tab: String,
    pub cwd: String,
}

#[derive(Serialize, Deserialize)]
pub struct CommandPreview {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub confirmation: Option<String>,
    pub title: String,
}

impl TabRef {
    fn active(&self, core: &AppState, workspace: &str) -> Result<Plugin> {
        let plugin = plugins::active(core, workspace_id(workspace), &self.install.id)?;
        if self.install.matches(&plugin) {
            Ok(plugin)
        } else {
            Err(self.install.changed())
        }
    }

    fn folder(&self, core: &AppState) -> Result<PathBuf> {
        if self.cwd.is_empty() {
            Ok(detached_core::api::browse_folders(core, None)?.path.into())
        } else {
            Ok(PathBuf::from(&self.cwd))
        }
    }

    pub fn with_tui<T>(
        &self,
        core: &AppState,
        workspace: &str,
        start: impl FnOnce(Spec) -> Result<T>,
    ) -> Result<T> {
        let plugin = self.active(core, workspace)?;
        plugins::with_spec(
            core,
            &plugin,
            Cmd::Tui(&self.tab),
            &self.folder(core)?,
            start,
        )
    }
}

fn workspace_id(workspace: &str) -> Option<&str> {
    (!workspace.is_empty()).then_some(workspace)
}

pub fn rows(cx: &mut App, scope: Scope, tab: TabRef) -> Entity<Resource<Vec<Row>>> {
    let key = format!(
        "plugin-rows:{:?}",
        (
            &tab.install.scope,
            &tab.install.id,
            &tab.install.hash,
            &tab.tab,
            &tab.cwd,
        )
    );
    resource::named_for_view(
        cx,
        scope,
        key,
        Policy {
            fresh_for: None,
            poll: None,
        },
        vec![],
        move |scope, cx| {
            scope.query(cx, Call::PluginRows(tab.clone()), |reply| match reply {
                Reply::PluginRows(rows) => Ok(rows),
                _ => Err(invalid()),
            })
        },
    )
}

pub fn log(
    cx: &mut App,
    scope: Scope,
    plugin_scope: plugins::Scope,
    id: String,
) -> Entity<Resource<String>> {
    let key = format!("plugin-log:{plugin_scope:?}:{id}");
    let on = if scope.id().is_local() {
        vec![On::File(
            plugins::log::path(crate::core(cx), &plugin_scope, &id)
                .display()
                .to_string(),
        )]
    } else {
        vec![]
    };
    resource::named_for_view(
        cx,
        scope,
        key,
        Policy {
            fresh_for: None,
            poll: Some((Duration::from_secs(1), |_| true)),
        },
        on,
        move |scope, cx| scope.plugin_log(cx, plugin_scope.clone(), id.clone()),
    )
}

impl Scope {
    pub fn edit_plugin(&self, cx: &App, edit: Edit) -> Task<Result<Option<Plugin>>> {
        if matches!(edit, Edit::AddDev(..)) && !self.id().is_local() {
            return Task::ready(Err(Error::Other(
                "Dev plugins are only available on this machine".into(),
            )));
        }
        self.edit(cx, Call::EditPlugin(edit), |reply| match reply {
            Reply::PluginConsent(plugin) => Ok(plugin.map(|plugin| *plugin)),
            _ => Err(invalid()),
        })
    }

    pub fn plugin_log(&self, cx: &App, scope: plugins::Scope, id: String) -> Task<Result<String>> {
        self.query(cx, Call::PluginLog { scope, id }, |reply| match reply {
            Reply::PluginLog(text) => Ok(text),
            _ => Err(invalid()),
        })
    }

    pub fn preview_plugin_action(
        &self,
        cx: &App,
        tab: TabRef,
        action: String,
        row: Option<Row>,
    ) -> Task<Result<CommandPreview>> {
        self.query(
            cx,
            Call::PluginActionPreview { tab, action, row },
            |reply| match reply {
                Reply::PluginActionPreview(preview) => Ok(preview),
                _ => Err(invalid()),
            },
        )
    }

    pub fn run_plugin_action(
        &self,
        cx: &App,
        tab: TabRef,
        action: String,
        row: Option<Row>,
        preview: CommandPreview,
    ) -> Task<Result<()>> {
        self.edit(
            cx,
            Call::RunPluginAction {
                tab,
                action,
                row,
                preview,
            },
            written,
        )
    }

    pub fn open_plugin_tui(&self, cx: &App, tab: TabRef) -> Task<WriteOutcome<HostedPty>> {
        self.open_hosted_pty(cx, Call::OpenPluginTui(tab))
    }

    pub fn plugin_secrets(
        &self,
        cx: &App,
        scope: plugins::Scope,
        id: String,
    ) -> Task<Result<Vec<String>>> {
        self.query(cx, Call::PluginSecrets { scope, id }, |reply| match reply {
            Reply::PluginSecrets(names) => Ok(names),
            _ => Err(invalid()),
        })
    }

    pub fn save_plugin_secrets(
        &self,
        cx: &App,
        scope: plugins::Scope,
        id: String,
        vars: Vec<(String, Option<String>)>,
    ) -> Task<Result<()>> {
        self.edit(cx, Call::SavePluginSecrets { scope, id, vars }, written)
    }

    pub fn test_plugin_mcp(
        &self,
        cx: &App,
        install: InstallRef,
    ) -> Task<Result<Vec<plugins::mcp::ToolInfo>>> {
        self.query(cx, Call::TestPluginMcp(install), |reply| match reply {
            Reply::PluginMcpTools(tools) => Ok(tools),
            _ => Err(invalid()),
        })
    }
}

struct HostedRun {
    workspace: String,
    install: InstallRef,
    id: pty::Id,
}

#[derive(Clone, Default)]
struct Hosted(Arc<Mutex<Vec<HostedRun>>>);

impl Global for Hosted {}

pub(crate) fn change(
    edit: Edit,
    scope: &ScopeId,
    remote: bool,
    cx: &mut App,
) -> Task<Result<Reply>> {
    if matches!(edit, Edit::AddDev(..)) && (remote || !scope.is_local()) {
        return Task::ready(Err(Error::Other(
            "Dev plugins are only available on this machine".into(),
        )));
    }
    let core = crate::core(cx).clone();
    let workspace = scope.workspace.clone();
    let ptys = Ptys::get(cx);
    let hosted = cx.default_global::<Hosted>().clone();
    let run = blocking::run(cx, move || {
        let mut runs = hosted.0.lock().unwrap();
        let reply = apply_edit(&core, &workspace, edit);
        let dirs = plugins::dev_dirs(&core);
        let mut listings = HashMap::new();
        runs.retain(|run| {
            let HostedRun {
                workspace,
                install,
                id,
            } = run;
            if ptys.cwd(id.as_u64()).is_none() {
                return false;
            }
            let keep = listings
                .entry(workspace.clone())
                .or_insert_with(|| plugins::list(&core, workspace_id(workspace)))
                .as_ref()
                .ok()
                .is_none_or(|all| {
                    all.iter().any(|p| {
                        !p.shadowed
                            && p.scope == install.scope
                            && p.manifest.id == install.id
                            && (p.state == State::Consent
                                || p.state == State::On && install.matches(p))
                    })
                });
            if !keep {
                let _ = ptys.close(workspace, *id);
            }
            keep
        });
        (reply, dirs)
    });
    cx.spawn(async move |cx| {
        let (reply, dirs) = run.await;
        cx.update(|cx| {
            sync_dev_dirs(dirs, cx);
            if reply.is_ok() {
                resource::input(cx, Input::Machine(&Machine::Local, On::Plugins));
            }
        });
        reply
    })
}

/// Links a local dev plugin directly in memory and arms directory watching (for the owner socket).
pub fn add_dev_local(cx: &mut App, scope: plugins::Scope, dir: PathBuf) -> Task<Result<Plugin>> {
    let core = crate::core(cx).clone();
    let run = blocking::run(cx, move || {
        if !dir.is_absolute() {
            return Err(Error::Other("Choose an absolute folder path".into()));
        }
        let plugin = plugins::add_dev(&core, &dir, &scope)?;
        let dirs = plugins::dev_dirs(&core);
        Ok((plugin, dirs))
    });
    cx.spawn(async move |cx| {
        let (plugin, dirs) = run.await?;
        cx.update(|cx| {
            sync_dev_dirs(dirs, cx);
            resource::input(cx, Input::Machine(&Machine::Local, On::Plugins));
        });
        Ok(plugin)
    })
}

pub(crate) fn dev_changed(cx: &mut App, dirs: BTreeSet<String>) {
    let core = crate::core(cx).clone();
    let run = blocking::run(cx, move || plugins::reload_dev(&core, &dirs));
    crate::spawn(cx, async move |cx| {
        if run.await {
            cx.update(|cx| {
                resource::input(cx, Input::Machine(&Machine::Local, On::Plugins));
            });
        }
    })
    .detach();
}

pub(crate) fn open_tui(tab: TabRef, scope: &ScopeId, cx: &mut App) -> Task<Result<Reply>> {
    let core = crate::core(cx).clone();
    let workspace = scope.workspace.clone();
    let ptys = Ptys::get(cx);
    let hosted = cx.default_global::<Hosted>().clone();
    blocking::run(cx, move || {
        let mut runs = hosted.0.lock().unwrap();
        let id = tab.with_tui(&core, &workspace, |spec| {
            Ok(ptys.open_plugin(workspace.clone(), spec)?)
        })?;
        runs.retain(|run| ptys.cwd(run.id.as_u64()).is_some());
        runs.push(HostedRun {
            workspace,
            install: tab.install,
            id,
        });
        Ok(Reply::PtyOpened(id))
    })
}

fn apply_edit(core: &AppState, workspace: &str, edit: Edit) -> Result<Reply> {
    if let Edit::Add(_, folder) | Edit::AddDev(_, folder) | Edit::Update(_, folder) = &edit
        && !folder.is_absolute()
    {
        return Err(Error::Other("Choose an absolute folder path".into()));
    }
    let within = |scope| match scope {
        plugins::Scope::Workspace(ws) if ws != workspace => Err(invalid()),
        scope => Ok(scope),
    };
    let current = |target: InstallRef| {
        within(target.scope.clone())?;
        plugins::list(core, workspace_id(workspace))?
            .into_iter()
            .find(|p| target.matches(p))
            .ok_or_else(|| target.changed())
    };
    let plugin = match edit {
        Edit::Add(scope, folder) => {
            let plugin = plugins::install(core, &folder, &within(scope)?)?;
            plugins::set_on(core, &plugin, true)?;
            plugin
        }
        Edit::AddDev(scope, folder) => {
            plugins::add_dev(core, &folder, &within(scope)?)?;
            return Ok(Reply::PluginConsent(None));
        }
        Edit::Update(target, folder) => {
            let plugin = current(target)?;
            plugins::update(core, &plugin, &folder)?;
            plugin
        }
        Edit::Enable(target, on) => {
            let plugin = current(target)?;
            plugins::set_on(core, &plugin, on)?;
            plugin
        }
        Edit::Remove(target) => {
            plugins::remove(core, &current(target)?)?;
            return Ok(Reply::PluginConsent(None));
        }
        Edit::Approve(target) => {
            plugins::accept(core, &current(target)?)?;
            return Ok(Reply::PluginConsent(None));
        }
    };
    let needs_review = plugins::list(core, workspace_id(workspace))?
        .into_iter()
        .find(|now| {
            now.scope == plugin.scope
                && now.manifest.id == plugin.manifest.id
                && now.state == State::Consent
        });
    Ok(Reply::PluginConsent(needs_review.map(Box::new)))
}

pub(crate) fn read(core: &AppState, workspace: &str) -> Result<Reply> {
    plugins::list(core, workspace_id(workspace)).map(Reply::Plugins)
}

pub(crate) fn read_secrets(
    core: &AppState,
    workspace: &str,
    scope: plugins::Scope,
    id: &str,
) -> Result<Reply> {
    if let plugins::Scope::Workspace(ws) = &scope
        && ws != workspace
    {
        return Err(invalid());
    }
    detached_core::secrets::plugin_names(core, &scope, id).map(Reply::PluginSecrets)
}

pub(crate) fn read_log(
    core: &AppState,
    workspace: &str,
    scope: plugins::Scope,
    id: &str,
) -> Result<Reply> {
    if let plugins::Scope::Workspace(ws) = &scope
        && ws != workspace
    {
        return Err(invalid());
    }
    plugins::log::read(core, &scope, id).map(Reply::PluginLog)
}

pub(crate) fn save_secrets(
    workspace: &str,
    scope: plugins::Scope,
    id: &str,
    vars: Vec<(String, Option<String>)>,
    cx: &mut App,
) -> Task<Result<Reply>> {
    if let plugins::Scope::Workspace(ws) = &scope
        && ws != workspace
    {
        return Task::ready(Err(invalid()));
    }
    let core = crate::core(cx).clone();
    let id = id.to_owned();
    blocking::run(cx, move || {
        detached_core::secrets::save_plugin(&core, &scope, &id, &vars)?;
        Ok(Reply::Written)
    })
}

pub(crate) fn test_mcp(
    core: &AppState,
    workspace: &str,
    target: InstallRef,
    cancel: &detached_core::state::Cancel,
) -> Result<Reply> {
    if let plugins::Scope::Workspace(ws) = &target.scope
        && ws != workspace
    {
        return Err(invalid());
    }
    let plugin = plugins::list(core, workspace_id(workspace))?
        .into_iter()
        .find(|p| target.matches(p))
        .ok_or_else(|| target.changed())?;
    plugins::mcp::test(core, &plugin, cancel).map(Reply::PluginMcpTools)
}

pub(crate) fn read_rows(
    core: &AppState,
    workspace: &str,
    tab: TabRef,
    cancel: &detached_core::state::Cancel,
) -> Result<Reply> {
    let plugin = tab.active(core, workspace)?;
    let cwd = tab.folder(core)?;
    plugins::rows_for(core, &plugin, &tab.tab, &cwd, cancel).map(Reply::PluginRows)
}

pub(crate) fn preview(
    core: &AppState,
    workspace: &str,
    tab: TabRef,
    action: String,
    row: Option<Row>,
) -> Result<Reply> {
    let plugin = tab.active(core, workspace)?;
    let cwd = tab.folder(core)?;
    let spec = plugins::spec(
        core,
        &plugin,
        Cmd::Action(&tab.tab, &action, row.as_ref()),
        &cwd,
    )?;
    let action = plugin
        .manifest
        .tabs
        .iter()
        .find(|t| t.id == tab.tab)
        .and_then(|t| t.actions.iter().find(|a| a.id == action))
        .ok_or_else(invalid)?;
    Ok(Reply::PluginActionPreview(CommandPreview {
        program: spec.program,
        args: spec.args,
        confirmation: action.confirmation(row.as_ref())?,
        title: action.title.clone(),
    }))
}

pub(crate) fn run(
    cx: &mut App,
    scope: &ScopeId,
    tab: TabRef,
    action: String,
    row: Option<Row>,
    preview: CommandPreview,
) -> Task<Result<Reply>> {
    let workspace = scope.workspace.clone();
    let cwd = tab.cwd.clone();
    let label = preview.title.clone();
    Activity::global(cx).update(cx, |activity, cx| {
        activity.run_op_in(
            scope.clone(),
            &cwd,
            &label,
            move |core, op, _| {
                core.op(op, |cancel| {
                    let plugin = tab.active(core, &workspace)?;
                    let cwd = tab.folder(core)?;
                    plugins::execute(
                        core,
                        &plugin,
                        Cmd::Action(&tab.tab, &action, row.as_ref()),
                        &cwd,
                        Some((&preview.program, &preview.args)),
                        cancel,
                    )?
                    .success()?;
                    Ok(Reply::Written)
                })
            },
            cx,
        )
    })
}

#[cfg(test)]
mod tests {
    use std::{fs, sync::Arc};

    use detached_core::git::testutil::Sandbox;
    use gpui::TestAppContext;

    use super::*;
    use crate::resource::Interest;

    #[gpui::test]
    fn refresh_loads_workspace_shadowing_after_install_and_removal(cx: &mut TestAppContext) {
        let Sandbox { dir, state } = Sandbox::new();
        let ws = state.save_workspace("Test".into(), None).unwrap();
        let from = dir.path().join("source");
        fs::create_dir(&from).unwrap();
        fs::write(
            from.join("plugin.toml"),
            "detached = 1\nid = \"sample\"\nname = \"Sample\"\n",
        )
        .unwrap();
        let global = plugins::Scope::Global;
        let own = plugins::Scope::Workspace(ws.clone());
        plugins::install(&state, &from, &global).unwrap();
        let state = Arc::new(state);
        cx.update(|cx| crate::init(state.clone(), cx));
        let held = cx.update(|cx| {
            let r = list(cx, Scope::local(ws.clone()));
            Interest::new(r, cx)
        });
        crate::wait_until(cx, |cx| held.read(cx).value.is_some());
        assert!(!cx.read(|cx| held.read(cx).value.as_ref().unwrap()[0].shadowed));

        let installed = plugins::install(&state, &from, &own).unwrap();
        cx.update(|cx| held.refresh(cx));
        crate::wait_until(cx, |cx| held.read(cx).value.as_ref().unwrap()[0].shadowed);
        plugins::remove(&state, &installed).unwrap();
        cx.update(|cx| held.refresh(cx));
        crate::wait_until(cx, |cx| held.read(cx).value.as_ref().unwrap().len() == 1);
        assert!(!cx.read(|cx| held.read(cx).value.as_ref().unwrap()[0].shadowed));
    }

    #[cfg(unix)]
    #[gpui::test]
    fn a_hosted_action_rechecks_argv_and_disabling_stops_the_host_pty(cx: &mut TestAppContext) {
        use crate::remote::{LinkState, Remote};
        use crate::workspace::Workspace;

        let _client = crate::boot(cx);
        let host = cx.new_app();
        let sandbox = Sandbox::new();
        let cwd = sandbox.dir.path().to_path_buf();
        let source = sandbox.path("source");
        fs::create_dir(&source).unwrap();
        fs::write(
            source.join("plugin.toml"),
            r#"
detached = 1
id = "sample"
name = "Sample"

[[tabs]]
id = "table"
title = "Table"
source = ["sh", "-c", "cat rows.json"]

[[tabs.actions]]
id = "mark"
title = "Mark"
run = ["sh", "-c", "printf '%s' \"$1\" > marked", "mark", "{name}"]
confirm = "Mark {name}?"

[[tabs]]
id = "tui"
title = "TUI"
tui = ["sh", "-c", "read line"]
"#,
        )
        .unwrap();
        fs::write(cwd.join("rows.json"), r#"[{"name":"host row"}]"#).unwrap();
        let Sandbox { dir: _dir, state } = sandbox;
        host.update(|cx| {
            crate::init(Arc::new(state), cx);
            Ptys::get(cx).set_emulator(|_| {
                Ok(crate::pty::Emulator {
                    change: Box::new(|_| {}),
                    snapshot: None,
                })
            });
        });
        let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
        let remote = host
            .read(|server| cx.update(|cx| Remote::loopback("home".into(), workspace, server, cx)));
        crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
        let scope = cx.read(|cx| remote.read(cx).scope().clone());
        let foreground = cx.foreground_executor().clone();
        let edit = |cx: &mut TestAppContext, edit| {
            let task = cx.update(|cx| scope.edit_plugin(cx, edit));
            foreground.block_test(task).unwrap()
        };
        let plugin = edit(cx, Edit::Add(plugins::Scope::Global, source)).unwrap();
        let install: InstallRef = (&plugin).into();
        edit(cx, Edit::Approve(install.clone()));
        let table = TabRef {
            install: install.clone(),
            tab: "table".into(),
            cwd: cwd.to_string_lossy().into_owned(),
        };
        let held = cx.update(|cx| {
            let rows = rows(cx, scope.clone(), table.clone());
            Interest::new(rows, cx)
        });
        crate::wait_until(cx, |cx| held.read(cx).value.is_some());
        let row = cx.read(|cx| held.read(cx).value.as_ref().unwrap()[0].clone());
        assert_eq!(row["name"], "host row");
        let preview = |cx: &mut TestAppContext| {
            let task = cx.update(|cx| {
                scope.preview_plugin_action(cx, table.clone(), "mark".into(), Some(row.clone()))
            });
            foreground.block_test(task).unwrap()
        };
        let run = |cx: &mut TestAppContext, preview| {
            let task = cx.update(|cx| {
                scope.run_plugin_action(
                    cx,
                    table.clone(),
                    "mark".into(),
                    Some(row.clone()),
                    preview,
                )
            });
            foreground.block_test(task)
        };
        let mut stale = preview(cx);
        assert_eq!(stale.confirmation.as_deref(), Some("Mark host row?"));
        stale.args.push("unexpected".into());
        assert!(run(cx, stale).is_err());
        assert!(!cwd.join("marked").exists());
        let approved = preview(cx);
        run(cx, approved).unwrap();
        assert_eq!(fs::read_to_string(cwd.join("marked")).unwrap(), "host row");

        let tui = TabRef {
            tab: "tui".into(),
            ..table
        };
        let task = cx.update(|cx| scope.open_plugin_tui(cx, tui));
        let WriteOutcome::Confirmed(pty) = foreground.block_test(task) else {
            panic!("the plugin did not start on the host");
        };
        assert_eq!(
            host.read(|cx| Ptys::get(cx).cwd(pty.id.as_u64())).as_ref(),
            Some(&cwd)
        );
        assert!(cx.read(|cx| Ptys::get(cx).cwd(pty.id.as_u64())).is_none());
        edit(cx, Edit::Enable(install, false));
        assert!(host.read(|cx| Ptys::get(cx).cwd(pty.id.as_u64())).is_none());
    }

    #[gpui::test]
    fn a_dev_plugin_reloads_and_restarts_mcp_when_manifest_changes(cx: &mut TestAppContext) {
        use serde_json::json;
        use std::env::consts::EXE_SUFFIX;

        let Sandbox { dir, state } = Sandbox::new();
        let bin = dir.path().join("bin");
        fs::create_dir(&bin).unwrap();
        fs::copy(
            detached_core::testutil::fake_mcp(),
            bin.join(format!("fake-mcp{EXE_SUFFIX}")),
        )
        .unwrap();
        state.env.write().unwrap().path = bin.display().to_string();

        let dev_dir = dir.path().join("local-dev-folder");
        fs::create_dir(&dev_dir).unwrap();
        fs::write(
            dev_dir.join("plugin.toml"),
            "detached = 2\nid = \"dev-mcp\"\nname = \"Dev V1\"\n[mcp]\nrun = [\"fake-mcp\"]\n",
        )
        .unwrap();

        let core = Arc::new(state);
        cx.executor().allow_parking();
        cx.update(|cx| {
            crate::init(core.clone(), cx);
            crate::invalidate::watch(cx);
        });
        let held = cx.update(|cx| {
            let r = list(cx, Scope::local(String::new()));
            Interest::new(r, cx)
        });
        let linked = cx.update(|cx| add_dev_local(cx, plugins::Scope::Global, dev_dir.clone()));
        let plugin = cx.foreground_executor().block_test(linked).unwrap();
        assert!(plugin.dev);
        assert_eq!(plugin.state, State::On);

        crate::wait_until(cx, |cx| {
            crate::invalidate::watching(cx)
                && held
                    .read(cx)
                    .value
                    .as_deref()
                    .is_some_and(|all| all.iter().any(|p| p.manifest.name == "Dev V1" && p.dev))
        });

        let cancel = detached_core::state::Cancel::default();
        let pid1: u32 =
            plugins::mcp::call_tool(&core, &plugin, "read_item", json!({"key": "pid"}), &cancel)
                .unwrap()["content"][0]["text"]
                .as_str()
                .unwrap()
                .parse()
                .unwrap();

        // Update plugin.toml on disk: watcher reloads manifest and restarts the running MCP server.
        fs::write(
            dev_dir.join("plugin.toml"),
            "detached = 2\nid = \"dev-mcp\"\nname = \"Dev V2\"\n[mcp]\nrun = [\"fake-mcp\"]\ntools = [\"read_item\"]\n",
        )
        .unwrap();

        crate::wait_watched(cx, |cx| {
            held.read(cx).value.as_deref().is_some_and(|all| {
                all.iter()
                    .any(|p| p.manifest.name == "Dev V2" && p.state == State::On && p.dev)
            })
        });

        let updated = cx.read(|cx| {
            held.read(cx)
                .value
                .as_ref()
                .unwrap()
                .iter()
                .find(|p| p.manifest.id == "dev-mcp")
                .unwrap()
                .clone()
        });
        let pid2: u32 =
            plugins::mcp::call_tool(&core, &updated, "read_item", json!({"key": "pid"}), &cancel)
                .unwrap()["content"][0]["text"]
                .as_str()
                .unwrap()
                .parse()
                .unwrap();
        assert_ne!(
            pid2, pid1,
            "MCP server must restart after dev manifest change"
        );
        assert!(
            plugins::mcp::call_tool(
                &core,
                &updated,
                "write_item",
                json!({"key": "k", "value": "v"}),
                &cancel,
            )
            .is_err(),
            "updated tools allowlist must take effect"
        );
    }

    #[gpui::test]
    fn a_remote_peer_cannot_add_a_dev_plugin(cx: &mut TestAppContext) {
        use crate::remote::{LinkState, Remote};
        use crate::workspace::Workspace;

        let _client = crate::boot(cx);
        let host = cx.new_app();
        let sandbox = Sandbox::new();
        let source = sandbox.path("dev-source");
        fs::create_dir(&source).unwrap();
        fs::write(
            source.join("plugin.toml"),
            "detached = 2\nid = \"remote-dev\"\nname = \"Remote Dev\"\n",
        )
        .unwrap();
        let Sandbox { dir: _dir, state } = sandbox;
        let host_core = Arc::new(state);
        host.update(|cx| crate::init(host_core.clone(), cx));
        let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
        let remote = host
            .read(|server| cx.update(|cx| Remote::loopback("home".into(), workspace, server, cx)));
        crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
        let scope = cx.read(|cx| remote.read(cx).scope().clone());
        let foreground = cx.foreground_executor().clone();

        let client_guard = cx.update(|cx| {
            scope.edit_plugin(cx, Edit::AddDev(plugins::Scope::Global, source.clone()))
        });
        assert!(foreground.block_test(client_guard).is_err());

        // Send the wire call directly to exercise the host's remote guard.
        let host_guard = cx.update(|cx| {
            scope.edit(
                cx,
                Call::EditPlugin(Edit::AddDev(plugins::Scope::Global, source)),
                |_| Ok(()),
            )
        });
        let err = foreground.block_test(host_guard).unwrap_err();
        assert!(err.to_string().contains("this machine"), "{err}");
        assert!(plugins::dev_dirs(&host_core).is_empty());
        assert!(plugins::list(&host_core, None).unwrap().is_empty());
    }
}
