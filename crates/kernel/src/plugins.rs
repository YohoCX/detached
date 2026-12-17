use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::plugins::catalog::{self, Catalog, Version};
use detached_core::plugins::{self, Cmd, Plugin, Row, State};
use detached_core::proc::Spec;
use detached_core::state::{AppState, Cancel};
use gpui::{App, Entity, Global, Task};
use serde::{Deserialize, Serialize};

use crate::activity::Activity;
use crate::blocking;
use crate::calls::{Call, HostedPty, Reply, Scope, ScopeId, WriteOutcome, invalid, written};
use crate::pty::{self, Ptys};
use crate::resource::{self, On, Policy, Resource};

const LIST: &str = "plugins";

pub(crate) fn init(cx: &mut App) {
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
        self.scope == plugin.scope && self.id == plugin.manifest.id && self.hash == plugin.hash
    }

    fn changed(&self) -> Error {
        Error::Other(format!("{} changed. Review it again.", self.id))
    }
}

#[derive(Clone)]
pub struct CatalogSource {
    pub url: String,
    pub key: String,
}

impl Default for CatalogSource {
    fn default() -> Self {
        Self {
            url: catalog::CATALOG_URL.into(),
            key: catalog::CATALOG_KEY.into(),
        }
    }
}

impl Global for CatalogSource {}

#[derive(Serialize, Deserialize)]
pub enum Edit {
    Add(plugins::Scope, PathBuf),
    Update(InstallRef, PathBuf),
    InstallCatalog(plugins::Scope, String, Version),
    UpdateCatalog(InstallRef, Version),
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

impl Scope {
    pub fn edit_plugin(&self, cx: &App, edit: Edit) -> Task<Result<Option<Plugin>>> {
        self.edit(cx, Call::EditPlugin(edit), |reply| match reply {
            Reply::PluginConsent(plugin) => Ok(plugin.map(|plugin| *plugin)),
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

    pub fn plugin_catalog(&self, cx: &App, fetch: bool) -> Task<Result<Option<Catalog>>> {
        self.query(cx, Call::PluginCatalog { fetch }, |reply| match reply {
            Reply::PluginCatalog(catalog) => Ok(catalog),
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

pub(crate) fn change(edit: Edit, scope: &ScopeId, cx: &mut App) -> Task<Result<Reply>> {
    let core = crate::core(cx).clone();
    let workspace = scope.workspace.clone();
    let ptys = Ptys::get(cx);
    let hosted = cx.default_global::<Hosted>().clone();
    blocking::run(cx, move || {
        // Stage catalog archives outside `hosted` so downloads do not block `open_tui`.
        let staged = match &edit {
            Edit::InstallCatalog(scope, id, version) => {
                within_workspace(scope.clone(), &workspace)?;
                Some(catalog::stage(
                    &core.data_dir,
                    id,
                    version,
                    &Cancel::default(),
                )?)
            }
            Edit::UpdateCatalog(target, version) => {
                current_plugin(&core, &workspace, target)?;
                Some(catalog::stage(
                    &core.data_dir,
                    &target.id,
                    version,
                    &Cancel::default(),
                )?)
            }
            _ => None,
        };
        let mut runs = hosted.0.lock().unwrap();
        let reply = apply_edit(&core, &workspace, edit, staged.as_ref());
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
        reply
    })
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

fn within_workspace(scope: plugins::Scope, workspace: &str) -> Result<plugins::Scope> {
    match scope {
        plugins::Scope::Workspace(ws) if ws != workspace => Err(invalid()),
        scope => Ok(scope),
    }
}

fn current_plugin(core: &AppState, workspace: &str, target: &InstallRef) -> Result<Plugin> {
    within_workspace(target.scope.clone(), workspace)?;
    plugins::list(core, workspace_id(workspace))?
        .into_iter()
        .find(|p| target.matches(p))
        .ok_or_else(|| target.changed())
}

fn apply_edit(
    core: &AppState,
    workspace: &str,
    edit: Edit,
    staged: Option<&catalog::Staged>,
) -> Result<Reply> {
    if let Edit::Add(_, folder) | Edit::Update(_, folder) = &edit
        && !folder.is_absolute()
    {
        return Err(Error::Other("Choose an absolute folder path".into()));
    }
    let plugin = match edit {
        Edit::Add(scope, folder) => {
            let plugin = plugins::install(core, &folder, &within_workspace(scope, workspace)?)?;
            plugins::set_on(core, &plugin, true)?;
            plugin
        }
        Edit::Update(target, folder) => {
            let plugin = current_plugin(core, workspace, &target)?;
            plugins::update(core, &plugin, &folder)?;
            plugin
        }
        Edit::InstallCatalog(scope, _, _) => {
            let scope = within_workspace(scope, workspace)?;
            let plugin = staged.ok_or_else(invalid)?.install(core, &scope)?;
            plugins::set_on(core, &plugin, true)?;
            plugin
        }
        Edit::UpdateCatalog(target, _) => {
            let plugin = current_plugin(core, workspace, &target)?;
            staged.ok_or_else(invalid)?.update(core, &plugin)?;
            plugin
        }
        Edit::Enable(target, on) => {
            let plugin = current_plugin(core, workspace, &target)?;
            plugins::set_on(core, &plugin, on)?;
            plugin
        }
        Edit::Remove(target) => {
            plugins::remove(core, &current_plugin(core, workspace, &target)?)?;
            return Ok(Reply::PluginConsent(None));
        }
        Edit::Approve(target) => {
            plugins::accept(core, &current_plugin(core, workspace, &target)?)?;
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

pub(crate) fn read_catalog(core: &AppState, source: &CatalogSource, fetch: bool) -> Result<Reply> {
    if fetch {
        catalog::fetch(&source.url, &source.key, &core.data_dir)
            .map(|c| Reply::PluginCatalog(Some(c)))
    } else {
        Ok(Reply::PluginCatalog(catalog::stored(&core.data_dir)))
    }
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
    fn catalog_fetch_install_and_update_require_consent(cx: &mut TestAppContext) {
        use detached_core::plugins::catalog::testutil::Fixture;

        let _dir = crate::boot(cx);
        let f = Fixture::new();
        let (url, key) = (f.url(), f.key.clone());
        cx.update(|cx| cx.set_global(CatalogSource { url, key }));
        let scope = Scope::local(String::new());
        let fg = cx.foreground_executor().clone();

        let v1_toml = "detached = 2\nid = \"demo\"\nname = \"Demo\"\nversion = \"0.1.0\"\n\n[mcp]\nrun = [\"fake-mcp\"]\n";
        let v1 = f.entry(
            "demo",
            "Demo",
            "Demo plugin",
            "0.1.0",
            &[("plugin.toml", v1_toml.as_bytes())],
        );
        f.publish(1, &[v1]);
        let cat = fg
            .block_test(cx.update(|cx| scope.plugin_catalog(cx, true)))
            .unwrap()
            .unwrap();
        assert_eq!(cat.serial, 1);

        let needs_consent = fg
            .block_test(cx.update(|cx| {
                scope.edit_plugin(
                    cx,
                    Edit::InstallCatalog(
                        plugins::Scope::Global,
                        "demo".into(),
                        Version::new(0, 1, 0),
                    ),
                )
            }))
            .unwrap()
            .expect("catalog install requires consent");
        assert!(needs_consent.from_catalog);
        assert_eq!(needs_consent.state, State::Consent);
        let install: InstallRef = (&needs_consent).into();
        fg.block_test(cx.update(|cx| scope.edit_plugin(cx, Edit::Approve(install.clone()))))
            .unwrap();

        let v2_toml = "detached = 2\nid = \"demo\"\nname = \"Demo\"\nversion = \"0.2.0\"\n\n[mcp]\nrun = [\"fake-mcp\"]\n";
        let v2 = f.entry(
            "demo",
            "Demo",
            "Demo plugin",
            "0.2.0",
            &[("plugin.toml", v2_toml.as_bytes())],
        );
        f.publish(2, &[v2]);
        fg.block_test(cx.update(|cx| scope.plugin_catalog(cx, true)))
            .unwrap()
            .unwrap();
        let re_consent = fg
            .block_test(cx.update(|cx| {
                scope.edit_plugin(cx, Edit::UpdateCatalog(install, Version::new(0, 2, 0)))
            }))
            .unwrap()
            .expect("catalog update re-enters consent");
        assert_eq!(re_consent.manifest.version, "0.2.0");
        assert_eq!(re_consent.state, State::Consent);
    }
}
