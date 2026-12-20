use std::collections::{BTreeSet, HashMap};
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::plugins::catalog::{self, Catalog, Version};
use detached_core::plugins::{self, Cmd, GitUpdate, Plugin, Row, State};
use detached_core::proc::Spec;
use detached_core::state::{AppState, Cancel};
use futures::channel::oneshot;
use gpui::{App, Entity, Global, Task};
use serde::{Deserialize, Serialize};

use crate::activity::{Activity, Level, Notice, ToastAction};
use crate::blocking;
use crate::calls::{
    Call, HostedPty, Machine, Reply, Scope, ScopeId, WriteOutcome, invalid, written,
};
use crate::pty::{self, Ptys};
use crate::resource::{self, Input, On, Policy, Resource, When};
use crate::settings::Settings;
use crate::workspace::Workspace;

const LIST: &str = "plugins";
const QUIT_TIMEOUT: Duration = Duration::from_secs(5);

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

    fn active(&self, core: &AppState, workspace: &str) -> Result<Plugin> {
        let plugin = plugins::active(core, workspace_id(workspace), &self.id)?;
        if self.matches(&plugin) {
            Ok(plugin)
        } else {
            Err(self.changed())
        }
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
    AddGit {
        scope: plugins::Scope,
        url: String,
        rev: String,
        subdir: Option<String>,
    },
    AddDev(plugins::Scope, PathBuf),
    Update(InstallRef, PathBuf),
    UpdateGit {
        target: InstallRef,
        rev: String,
        commit: String,
    },
    InstallCatalog(plugins::Scope, String, Version),
    UpdateCatalog(InstallRef, Version),
    Enable(InstallRef, bool),
    Remove(InstallRef),
    Approve(InstallRef),
    SetSetting(InstallRef, String, plugins::SettingValue),
}

#[derive(Clone, Serialize, Deserialize)]
pub struct TabRef {
    pub install: InstallRef,
    pub tab: String,
    pub cwd: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct GlobalActionRef {
    pub install: InstallRef,
    pub action: String,
    pub repo: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ActionResult {
    pub title: String,
    pub output: plugins::ActionOutput,
    pub stdout: String,
    pub notice: Option<plugins::PluginNotice>,
}

#[derive(Serialize, Deserialize)]
pub struct CommandPreview {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub confirmation: Option<String>,
    pub title: String,
}

impl GlobalActionRef {
    fn repo_path(&self) -> Option<&std::path::Path> {
        self.repo
            .as_deref()
            .filter(|r| !r.is_empty())
            .map(std::path::Path::new)
    }

    fn folder(&self, core: &AppState) -> Result<PathBuf> {
        match self.repo_path() {
            Some(path) => Ok(path.to_path_buf()),
            None => Ok(detached_core::api::browse_folders(core, None)?.path.into()),
        }
    }
}

impl TabRef {
    fn active(&self, core: &AppState, workspace: &str) -> Result<Plugin> {
        self.install.active(core, workspace)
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

pub fn rows(
    cx: &mut App,
    scope: Scope,
    tab: TabRef,
    poll: Option<Duration>,
) -> Entity<Resource<Vec<Row>>> {
    let poll = poll.map(|every| every.max(Duration::from_secs(plugins::MIN_POLL_SECS)));
    let key = format!(
        "plugin-rows:{:?}",
        (
            &tab.install.scope,
            &tab.install.id,
            &tab.install.hash,
            &tab.tab,
            &tab.cwd,
            poll,
        )
    );
    resource::named_for_view(
        cx,
        scope,
        key,
        Policy {
            fresh_for: None,
            poll: poll.map(|every| (every, (|_| true) as When<Vec<Row>>)),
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
    let mut on = vec![On::PluginLog, On::Plugins];
    if scope.id().is_local() {
        on.push(On::File(
            plugins::log::path(crate::core(cx), &plugin_scope, &id)
                .display()
                .to_string(),
        ));
    }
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

    pub fn check_plugin_update(
        &self,
        cx: &App,
        target: InstallRef,
    ) -> Task<Result<Option<GitUpdate>>> {
        self.query(cx, Call::CheckPluginUpdate(target), |reply| match reply {
            Reply::PluginUpdate(update) => Ok(update.map(|update| *update)),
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

    pub fn preview_global_plugin_action(
        &self,
        cx: &App,
        target: GlobalActionRef,
    ) -> Task<Result<CommandPreview>> {
        self.query(
            cx,
            Call::PluginGlobalActionPreview(target),
            |reply| match reply {
                Reply::PluginActionPreview(preview) => Ok(preview),
                _ => Err(invalid()),
            },
        )
    }

    pub fn run_global_plugin_action(
        &self,
        cx: &App,
        target: GlobalActionRef,
        title: String,
        preview: Option<CommandPreview>,
    ) -> Task<Result<ActionResult>> {
        self.edit(
            cx,
            Call::RunPluginGlobalAction {
                target,
                title,
                preview,
            },
            |reply| match reply {
                Reply::PluginActionOutput(result) => Ok(result),
                _ => Err(invalid()),
            },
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

    pub fn search_ext_docs(
        &self,
        cx: &App,
        query: String,
        provider: Option<String>,
        limit: usize,
    ) -> Task<Result<Vec<detached_core::ext_docs::ProviderHits>>> {
        self.query(
            cx,
            Call::PluginExtDocsSearch {
                query,
                provider,
                limit,
            },
            |reply| match reply {
                Reply::PluginExtDocsSearch(hits) => Ok(hits),
                _ => Err(invalid()),
            },
        )
    }

    pub fn get_ext_doc(
        &self,
        cx: &App,
        provider: String,
        id: String,
    ) -> Task<Result<detached_core::ext_docs::ExternalDoc>> {
        self.query(
            cx,
            Call::PluginExtDocGet { provider, id },
            |reply| match reply {
                Reply::PluginExtDocGet(doc) => Ok(*doc),
                _ => Err(invalid()),
            },
        )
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
    let stop = match &edit {
        Edit::Enable(t, false)
        | Edit::Remove(t)
        | Edit::Update(t, _)
        | Edit::UpdateGit { target: t, .. }
        | Edit::UpdateCatalog(t, _) => Some((t.scope.clone(), t.id.clone())),
        Edit::Add(_, _)
        | Edit::AddDev(_, _)
        | Edit::AddGit { .. }
        | Edit::InstallCatalog(..)
        | Edit::Enable(_, true)
        | Edit::Approve(_)
        | Edit::SetSetting(..) => None,
    };
    let core = crate::core(cx).clone();
    let workspace = scope.workspace.clone();
    let ptys = Ptys::get(cx);
    let hosted = cx.default_global::<Hosted>().clone();
    let task = match edit {
        Edit::AddGit {
            scope: install_scope,
            url,
            rev,
            subdir,
        } => {
            let ws = workspace.clone();
            run_staged_op(
                scope,
                "Install plugin",
                hosted,
                ptys,
                move |core, cancel| {
                    let install_scope = within_workspace(&ws, install_scope)?;
                    let staged = plugins::fetch_git(core, &url, &rev, subdir.as_deref(), cancel)?;
                    Ok((install_scope, staged))
                },
                move |core, (install_scope, staged)| {
                    let plugin = staged.install(core, &install_scope)?;
                    plugins::set_on(core, &plugin, true)?;
                    consent_reply(core, &workspace, &plugin)
                },
                cx,
            )
        }
        Edit::UpdateGit {
            target,
            rev,
            commit,
        } => {
            let label = format!("Update {}", target.id);
            let (ws, t) = (workspace.clone(), target.clone());
            run_staged_op(
                scope,
                &label,
                hosted,
                ptys,
                move |core, cancel| {
                    let plugin = current_plugin(core, &ws, &t)?;
                    plugins::fetch_git_update(core, &plugin, &rev, Some(&commit), cancel)
                },
                move |core, staged| {
                    let plugin = current_plugin(core, &workspace, &target)?;
                    let updated = staged.replace(core, &plugin)?;
                    consent_reply(core, &workspace, &updated)
                },
                cx,
            )
        }
        Edit::InstallCatalog(install_scope, id, version) => {
            let ws = workspace.clone();
            run_staged_op(
                scope,
                "Install plugin",
                hosted,
                ptys,
                move |core, cancel| {
                    let install_scope = within_workspace(&ws, install_scope)?;
                    let staged = catalog::stage(&core.data_dir, &id, &version, cancel)?;
                    Ok((install_scope, staged))
                },
                move |core, (install_scope, staged)| {
                    let plugin = staged.install(core, &install_scope)?;
                    plugins::set_on(core, &plugin, true)?;
                    consent_reply(core, &workspace, &plugin)
                },
                cx,
            )
        }
        Edit::UpdateCatalog(target, version) => {
            let label = format!("Update {}", target.id);
            let (ws, t) = (workspace.clone(), target.clone());
            run_staged_op(
                scope,
                &label,
                hosted,
                ptys,
                move |core, cancel| {
                    current_plugin(core, &ws, &t)?;
                    catalog::stage(&core.data_dir, &t.id, &version, cancel)
                },
                move |core, staged| {
                    let plugin = current_plugin(core, &workspace, &target)?;
                    staged.update(core, &plugin)?;
                    consent_reply(core, &workspace, &plugin)
                },
                cx,
            )
        }
        edit => {
            let core = core.clone();
            blocking::run(cx, move || {
                let mut runs = hosted.0.lock().unwrap();
                let reply = apply_edit(&core, &workspace, edit);
                retain_hosted(&core, &ptys, &mut runs);
                reply
            })
        }
    };
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let reply = task.await;
            let dirs = plugins::dev_dirs(&core);
            cx.update(|cx| {
                sync_dev_dirs(dirs, cx);
                if reply.is_ok() {
                    if let Some((scope, id)) = stop {
                        stop_plugin_schedules(&scope, &id, cx);
                        crate::hooks::cancel_plugin(&scope, &id, cx);
                    }
                    sync_schedules(true, cx);
                    resource::input(cx, Input::Machine(&Machine::Local, On::Plugins));
                }
            });
            reply
        },
    )
}

fn run_staged_op<S>(
    scope: &ScopeId,
    label: &str,
    hosted: Hosted,
    ptys: Ptys,
    stage: impl FnOnce(&AppState, &Cancel) -> Result<S> + Send + 'static,
    commit: impl FnOnce(&AppState, S) -> Result<Reply> + Send + 'static,
    cx: &mut App,
) -> Task<Result<Reply>> {
    Activity::global(cx).update(cx, |activity, cx| {
        activity.run_op_in(
            scope.clone(),
            "",
            label,
            move |core, op, _| {
                core.op(op, |cancel| {
                    let staged = stage(core, cancel)?;
                    let mut runs = hosted.0.lock().unwrap();
                    let reply = if cancel.load(Ordering::SeqCst) {
                        Err(Error::Cancelled)
                    } else {
                        commit(core, staged)
                    };
                    retain_hosted(core, &ptys, &mut runs);
                    reply
                })
            },
            cx,
        )
    })
}

fn retain_hosted(core: &AppState, ptys: &Ptys, runs: &mut Vec<HostedRun>) {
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
            .or_insert_with(|| plugins::list(core, workspace_id(workspace)))
            .as_ref()
            .ok()
            .is_none_or(|all| {
                all.iter()
                    .any(|p| !p.shadowed && p.state == State::On && install.matches(p))
            });
        if !keep {
            let _ = ptys.close(workspace, *id);
        }
        keep
    });
}

fn within_workspace(workspace: &str, scope: plugins::Scope) -> Result<plugins::Scope> {
    match scope {
        plugins::Scope::Workspace(ws) if ws != workspace => Err(invalid()),
        scope => Ok(scope),
    }
}

fn current_plugin(core: &AppState, workspace: &str, target: &InstallRef) -> Result<Plugin> {
    within_workspace(workspace, target.scope.clone())?;
    plugins::list(core, workspace_id(workspace))?
        .into_iter()
        .find(|p| target.matches(p))
        .ok_or_else(|| target.changed())
}

fn consent_reply(core: &AppState, workspace: &str, plugin: &Plugin) -> Result<Reply> {
    let needs_review = plugins::list(core, workspace_id(workspace))?
        .into_iter()
        .find(|now| {
            now.scope == plugin.scope
                && now.manifest.id == plugin.manifest.id
                && now.state == State::Consent
        });
    Ok(Reply::PluginConsent(needs_review.map(Box::new)))
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct ScheduleKey {
    scope: plugins::Scope,
    plugin: String,
    schedule: String,
}

struct DesiredSchedule {
    plugin: Plugin,
    every: Duration,
    cwd: PathBuf,
}

struct ActiveSchedule {
    plugin: Plugin,
    every: Duration,
    cwd: PathBuf,
    running_op: Option<u64>,
    _timer: Task<()>,
}

#[derive(Default)]
struct Schedules {
    active: HashMap<ScheduleKey, ActiveSchedule>,
    running: HashMap<u64, oneshot::Receiver<()>>,
    generation: u64,
    sync: Option<Task<()>>,
    syncing: bool,
    stopped: bool,
}

impl Global for Schedules {}

pub(crate) fn init(cx: &mut App) {
    cx.default_global::<DevDirs>();
    cx.set_global(Schedules::default());
    let prune_core = crate::core(cx).clone();
    blocking::submit(Box::new(move || {
        let _ = catalog::prune_binaries(&prune_core);
    }));
    cx.observe(&Settings::global(cx), |_, cx| sync_schedules(false, cx))
        .detach();
    let mut local_ws = Workspace::get(cx).local_id().workspace.clone();
    cx.observe(&Workspace::global(cx), move |w, cx| {
        let ws = w.read(cx).local_id().workspace.clone();
        if ws != local_ws {
            local_ws = ws;
            sync_schedules(false, cx);
        }
    })
    .detach();
    cx.on_app_quit(|cx| {
        let mut waits = stop_all_schedules(cx);
        waits.extend(crate::hooks::cancel_all(cx));
        if !cx.is_test() {
            let core = crate::core(cx).clone();
            let (stopped, done) = oneshot::channel();
            if std::thread::Builder::new()
                .name("plugin-shutdown".into())
                .spawn(move || {
                    core.stop_plugins();
                    let _ = stopped.send(());
                })
                .is_ok()
            {
                waits.push(done);
            }
        }
        let deadline = (!waits.is_empty()).then(|| cx.background_executor().timer(QUIT_TIMEOUT));
        async move {
            if let Some(deadline) = deadline {
                let _ = futures::future::select(
                    std::pin::pin!(futures::future::join_all(waits)),
                    std::pin::pin!(deadline),
                )
                .await;
            }
        }
    })
    .detach();
}

fn sync_schedules(force: bool, cx: &mut App) {
    if !cx.has_global::<Schedules>() {
        return;
    }
    let enabled = plugins::any_enabled(Settings::get(cx)) || !dev_dirs(cx).is_empty();
    let schedules = cx.global_mut::<Schedules>();
    if schedules.stopped
        || (!force && !enabled && schedules.active.is_empty() && !schedules.syncing)
    {
        return;
    }
    schedules.generation += 1;
    schedules.syncing = true;
    let generation = schedules.generation;
    let core = crate::core(cx).clone();
    let active_ws = Workspace::get(cx).local_id().workspace.clone();
    let load = blocking::run(cx, move || collect_schedules(&core, &active_ws));
    let task = crate::spawn(cx, async move |cx| {
        let desired = load.await;
        cx.update(|cx| apply_schedules(generation, desired, cx));
    });
    cx.global_mut::<Schedules>().sync = Some(task);
}

fn collect_schedules(core: &AppState, active_ws: &str) -> HashMap<ScheduleKey, DesiredSchedule> {
    let settings = core.get_settings();
    let mut out = HashMap::new();
    let mut global_plugins = Vec::new();
    let default_cwd = settings
        .workspaces
        .iter()
        .find(|w| w.id == active_ws)
        .or_else(|| settings.workspaces.first())
        .and_then(|w| w.folders.first())
        .map(PathBuf::from)
        .filter(|p| p.is_dir());

    if settings.workspaces.is_empty() {
        if let Ok(all) = plugins::list(core, None) {
            global_plugins = all;
        }
    } else {
        for ws in &settings.workspaces {
            let Ok(all) = plugins::list(core, Some(&ws.id)) else {
                continue;
            };
            let ws_cwd = ws.folders.first().map(PathBuf::from).filter(|p| p.is_dir());
            for p in all {
                match &p.scope {
                    plugins::Scope::Global
                        if !p.shadowed
                            && !global_plugins
                                .iter()
                                .any(|g: &Plugin| g.manifest.id == p.manifest.id) =>
                    {
                        global_plugins.push(p);
                    }
                    plugins::Scope::Workspace(_) if p.state == State::On => {
                        add_schedules(&mut out, p, ws_cwd.clone());
                    }
                    _ => {}
                }
            }
        }
    }

    for p in global_plugins {
        if p.state == State::On {
            add_schedules(&mut out, p, default_cwd.clone());
        }
    }
    out
}

fn add_schedules(
    out: &mut HashMap<ScheduleKey, DesiredSchedule>,
    plugin: Plugin,
    cwd: Option<PathBuf>,
) {
    let cwd = cwd.unwrap_or_else(|| plugin.dir.clone());
    for s in &plugin.manifest.schedules {
        let every = Duration::from_secs(s.every_secs.max(plugins::MIN_SCHEDULE_SECS));
        let key = ScheduleKey {
            scope: plugin.scope.clone(),
            plugin: plugin.manifest.id.clone(),
            schedule: s.id.clone(),
        };
        out.insert(
            key,
            DesiredSchedule {
                plugin: plugin.clone(),
                every,
                cwd: cwd.clone(),
            },
        );
    }
}

fn apply_schedules(generation: u64, desired: HashMap<ScheduleKey, DesiredSchedule>, cx: &mut App) {
    if !cx.has_global::<Schedules>() {
        return;
    }
    let cancelled = {
        let schedules = cx.global_mut::<Schedules>();
        if schedules.stopped || schedules.generation != generation {
            return;
        }
        schedules.syncing = false;
        let mut ops = Vec::new();
        schedules.active.retain(|key, active| {
            let keep = desired.get(key).is_some_and(|want| {
                want.plugin.hash == active.plugin.hash && want.every == active.every
            });
            if !keep && let Some(op) = active.running_op {
                ops.push(op);
            }
            keep
        });
        ops
    };
    for op in cancelled {
        Activity::cancel_op(op, cx);
    }
    for (key, want) in desired {
        if let Some(active) = cx.global_mut::<Schedules>().active.get_mut(&key) {
            active.plugin = want.plugin;
            active.cwd = want.cwd;
            continue;
        }
        let every = want.every;
        let tick_key = key.clone();
        let first = cx.background_executor().timer(every);
        let timer = crate::spawn(cx, async move |cx| {
            first.await;
            loop {
                let keep = cx.update(|cx| trigger_schedule(&tick_key, cx));
                if !keep {
                    return;
                }
                cx.background_executor().timer(every).await;
            }
        });
        cx.global_mut::<Schedules>().active.insert(
            key,
            ActiveSchedule {
                plugin: want.plugin,
                every,
                cwd: want.cwd,
                running_op: None,
                _timer: timer,
            },
        );
    }
}

fn trigger_schedule(key: &ScheduleKey, cx: &mut App) -> bool {
    let Some(schedules) = cx.try_global::<Schedules>() else {
        return false;
    };
    if schedules.stopped {
        return false;
    }
    let Some(entry) = schedules.active.get(key) else {
        return false;
    };
    if entry.running_op.is_some() {
        return true;
    }
    let plugin = entry.plugin.clone();
    let cwd = entry.cwd.clone();
    let scope = match &key.scope {
        plugins::Scope::Global => Workspace::get(cx).local_id().clone(),
        plugins::Scope::Workspace(id) => ScopeId::local(id.clone()),
    };
    let schedule_id = key.schedule.clone();
    let label = format!("{} · {}", plugin.manifest.name, schedule_id);
    let repo = cwd.to_string_lossy().into_owned();
    let (done, wait) = oneshot::channel();
    let (op_id, task) = Activity::global(cx).update(cx, |activity, cx| {
        let schedule = schedule_id.clone();
        let task = activity.run_op_in(
            scope,
            &repo,
            &label,
            move |core, op, progress| {
                progress(&format!("Running {schedule}"));
                let result = core.op(op, |cancel| {
                    let out = plugins::execute(
                        core,
                        &plugin,
                        Cmd::Schedule(&schedule),
                        &cwd,
                        None,
                        cancel,
                    )?;
                    let stdout = out.success()?;
                    Ok(plugins::parse_notice(&stdout))
                });
                let _ = done.send(());
                result
            },
            cx,
        );
        let op_id = activity.ops.last().map(|o| o.id);
        (op_id, task)
    });
    let Some(op_id) = op_id else {
        return true;
    };
    {
        let schedules = cx.global_mut::<Schedules>();
        if let Some(entry) = schedules.active.get_mut(key) {
            entry.running_op = Some(op_id);
        }
        schedules.running.insert(op_id, wait);
    }
    let key = key.clone();
    // Detach so run_op_in always removes its Activity op even when cancelled.
    crate::spawn(cx, async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            if cx.has_global::<Schedules>() {
                let schedules = cx.global_mut::<Schedules>();
                schedules.running.remove(&op_id);
                if let Some(entry) = schedules.active.get_mut(&key)
                    && entry.running_op == Some(op_id)
                {
                    entry.running_op = None;
                }
            }
            match result {
                Ok(Some(notice)) => {
                    Activity::global(cx).update(cx, |a, cx| {
                        a.notify(plugin_notice(notice, &label), cx);
                    });
                }
                Ok(None) | Err(Error::Cancelled) => {}
                Err(error) => {
                    Activity::global(cx).update(cx, |a, cx| {
                        a.record(Level::Error, format!("{label}: {error}"), cx);
                    });
                    sync_schedules(true, cx);
                }
            }
        });
    })
    .detach();
    true
}

fn stop_plugin_schedules(scope: &plugins::Scope, id: &str, cx: &mut App) {
    if !cx.has_global::<Schedules>() {
        return;
    }
    let ops: Vec<u64> = {
        let schedules = cx.global_mut::<Schedules>();
        let mut ops = Vec::new();
        schedules.active.retain(|k, v| {
            let drop = &k.scope == scope && k.plugin == id;
            if drop && let Some(op) = v.running_op {
                ops.push(op);
            }
            !drop
        });
        ops
    };
    for op in ops {
        Activity::cancel_op(op, cx);
    }
}

fn stop_all_schedules(cx: &mut App) -> Vec<oneshot::Receiver<()>> {
    if !cx.has_global::<Schedules>() {
        return Vec::new();
    }
    let (ops, waits): (Vec<u64>, Vec<oneshot::Receiver<()>>) = {
        let schedules = cx.global_mut::<Schedules>();
        schedules.stopped = true;
        schedules.sync = None;
        schedules.syncing = false;
        schedules.active.clear();
        schedules.running.drain().unzip()
    };
    for op in ops {
        Activity::cancel_op(op, cx);
    }
    waits
}

fn plugin_notice(n: plugins::PluginNotice, fallback_title: &str) -> Notice {
    let level = match n.level {
        plugins::NoticeLevel::Info => Level::Info,
        plugins::NoticeLevel::Warn => Level::Warn,
        plugins::NoticeLevel::Error => Level::Error,
    };
    let title = if n.title.trim().is_empty() {
        fallback_title.to_owned()
    } else {
        n.title
    };
    let action = n
        .url
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        .map(|u| ("Open".into(), ToastAction::Url(u)));
    Notice {
        level,
        title,
        body: n.body.filter(|b| !b.is_empty()),
        action,
        ..Notice::default()
    }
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
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let (plugin, dirs) = run.await?;
            cx.update(|cx| {
                sync_dev_dirs(dirs, cx);
                sync_schedules(true, cx);
                resource::input(cx, Input::Machine(&Machine::Local, On::Plugins));
            });
            Ok(plugin)
        },
    )
}

pub(crate) fn dev_changed(cx: &mut App, dirs: BTreeSet<String>) {
    let core = crate::core(cx).clone();
    let run = blocking::run(cx, move || plugins::reload_dev(&core, &dirs));
    crate::spawn(cx, async move |cx| {
        if run.await {
            cx.update(|cx| {
                sync_schedules(true, cx);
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
    let plugin = match edit {
        Edit::Add(scope, folder) => {
            let plugin = plugins::install(core, &folder, &within_workspace(workspace, scope)?)?;
            plugins::set_on(core, &plugin, true)?;
            plugin
        }
        Edit::AddDev(scope, folder) => {
            plugins::add_dev(core, &folder, &within_workspace(workspace, scope)?)?;
            return Ok(Reply::PluginConsent(None));
        }
        Edit::Update(target, folder) => {
            let plugin = current_plugin(core, workspace, &target)?;
            plugins::update(core, &plugin, &folder)?;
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
        Edit::AddGit { .. }
        | Edit::UpdateGit { .. }
        | Edit::InstallCatalog(..)
        | Edit::UpdateCatalog(..) => unreachable!(),
        Edit::SetSetting(target, key, value) => {
            plugins::set_setting(
                core,
                &current_plugin(core, workspace, &target)?,
                &key,
                value,
            )?;
            return Ok(Reply::PluginConsent(None));
        }
    };
    consent_reply(core, workspace, &plugin)
}

pub(crate) fn read(core: &AppState, workspace: &str) -> Result<Reply> {
    plugins::list(core, workspace_id(workspace)).map(Reply::Plugins)
}

pub(crate) fn read_catalog(core: &AppState, source: &CatalogSource, fetch: bool) -> Result<Reply> {
    if source.key.is_empty() {
        return Ok(Reply::PluginCatalog(None));
    }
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
    cancel: &Cancel,
) -> Result<Reply> {
    let plugin = current_plugin(core, workspace, &target)?;
    plugins::mcp::test(core, &plugin, cancel).map(Reply::PluginMcpTools)
}

pub(crate) fn check_update(
    core: &AppState,
    workspace: &str,
    target: InstallRef,
    cancel: &Cancel,
) -> Result<Reply> {
    let plugin = current_plugin(core, workspace, &target)?;
    plugins::check_git_update(core, &plugin, cancel).map(|u| Reply::PluginUpdate(u.map(Box::new)))
}

pub(crate) fn search_ext_docs(
    core: &AppState,
    workspace: &str,
    query: &str,
    provider: Option<&str>,
    limit: usize,
    cancel: &detached_core::state::Cancel,
) -> Result<Reply> {
    detached_core::ext_docs::search(
        core,
        workspace_id(workspace),
        query,
        provider,
        limit,
        cancel,
    )
    .map(Reply::PluginExtDocsSearch)
}

pub(crate) fn get_ext_doc(
    core: &AppState,
    workspace: &str,
    provider: &str,
    id: &str,
    cancel: &detached_core::state::Cancel,
) -> Result<Reply> {
    detached_core::ext_docs::get(core, workspace_id(workspace), provider, id, cancel)
        .map(|doc| Reply::PluginExtDocGet(Box::new(doc)))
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

pub(crate) fn preview_global(
    core: &AppState,
    workspace: &str,
    target: GlobalActionRef,
) -> Result<Reply> {
    let plugin = target.install.active(core, workspace)?;
    let cwd = target.folder(core)?;
    let action = plugin
        .manifest
        .actions
        .iter()
        .find(|a| a.id == target.action)
        .ok_or_else(invalid)?;
    let ctx = plugins::resolve_context(core, target.repo_path().filter(|_| action.needs_repo()));
    let spec = plugins::spec(core, &plugin, Cmd::GlobalAction(&target.action, &ctx), &cwd)?;
    Ok(Reply::PluginActionPreview(CommandPreview {
        program: spec.program,
        args: spec.args,
        confirmation: action.confirmation(&ctx, &plugin.dir)?,
        title: action.title.clone(),
    }))
}

pub(crate) fn run_global(
    cx: &mut App,
    scope: &ScopeId,
    target: GlobalActionRef,
    title: String,
    preview: Option<CommandPreview>,
) -> Task<Result<Reply>> {
    let workspace = scope.workspace.clone();
    let op_repo = target.repo.clone().unwrap_or_default();
    let label = preview.as_ref().map_or(title, |p| p.title.clone());
    Activity::global(cx).update(cx, |activity, cx| {
        activity.run_op_in(
            scope.clone(),
            &op_repo,
            &label,
            move |core, op, _| {
                core.op(op, |cancel| {
                    let plugin = target.install.active(core, &workspace)?;
                    let cwd = target.folder(core)?;
                    let action = plugin
                        .manifest
                        .actions
                        .iter()
                        .find(|a| a.id == target.action)
                        .ok_or_else(invalid)?;
                    let ctx = plugins::resolve_context(
                        core,
                        target.repo_path().filter(|_| action.needs_repo()),
                    );
                    let confirmed = preview
                        .as_ref()
                        .map(|p| (p.program.as_path(), p.args.as_slice()));
                    let stdout = plugins::execute(
                        core,
                        &plugin,
                        Cmd::GlobalAction(&target.action, &ctx),
                        &cwd,
                        confirmed,
                        cancel,
                    )?
                    .success()?;
                    let notice = plugins::parse_notice(&stdout);
                    Ok(Reply::PluginActionOutput(ActionResult {
                        title: action.title.clone(),
                        output: action.output,
                        stdout: String::from_utf8_lossy(&stdout).into_owned(),
                        notice,
                    }))
                })
            },
            cx,
        )
    })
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
mod tests;
