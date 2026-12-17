use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::plugins::{self, Cmd, Plugin, Row, State};
use detached_core::proc::Spec;
use detached_core::state::AppState;
use futures::channel::oneshot;
use gpui::{App, Entity, Global, Task};
use serde::{Deserialize, Serialize};

use crate::activity::{Activity, Level, Notice, ToastAction};
use crate::blocking;
use crate::calls::{Call, HostedPty, Reply, Scope, ScopeId, WriteOutcome, invalid, written};
use crate::pty::{self, Ptys};
use crate::resource::{self, On, Policy, Resource, When};
use crate::settings::Settings;
use crate::workspace::Workspace;

const LIST: &str = "plugins";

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

#[derive(Serialize, Deserialize)]
pub enum Edit {
    Add(plugins::Scope, PathBuf),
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
    let stop = match &edit {
        Edit::Enable(t, false) | Edit::Remove(t) | Edit::Update(t, _) => {
            Some((t.scope.clone(), t.id.clone()))
        }
        Edit::Add(_, _) | Edit::Enable(_, true) | Edit::Approve(_) => None,
    };
    let core = crate::core(cx).clone();
    let workspace = scope.workspace.clone();
    let ptys = Ptys::get(cx);
    let hosted = cx.default_global::<Hosted>().clone();
    let task = blocking::run(cx, move || {
        let mut runs = hosted.0.lock().unwrap();
        let reply = apply_edit(&core, &workspace, edit);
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
    });
    cx.spawn(async move |cx| {
        let reply = task.await;
        if reply.is_ok() {
            cx.update(|cx| {
                if let Some((scope, id)) = stop {
                    stop_plugin_schedules(&scope, &id, cx);
                }
                sync_schedules(true, cx);
            });
        }
        reply
    })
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
    cx.set_global(Schedules::default());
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
        let waits = stop_all_schedules(cx);
        async move {
            futures::future::join_all(waits).await;
        }
    })
    .detach();
}

fn sync_schedules(force: bool, cx: &mut App) {
    if !cx.has_global::<Schedules>() {
        return;
    }
    let enabled = plugins::any_enabled(Settings::get(cx));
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
    let task = cx.spawn(async move |cx| {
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
        let timer = cx.spawn(async move |cx| {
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
    cx.spawn(async move |cx| {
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
                        a.notify(plugin_notice(notice), cx);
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

fn plugin_notice(n: plugins::PluginNotice) -> Notice {
    let level = match n.level.as_deref() {
        Some("error") => Level::Error,
        Some("warn" | "warning") => Level::Warn,
        _ => Level::Info,
    };
    let action = n
        .url
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        .map(|u| ("Open".into(), ToastAction::Url(u)));
    Notice {
        level,
        title: n.title,
        body: n.body.filter(|b| !b.is_empty()),
        action,
        ..Notice::default()
    }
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
    if let Edit::Add(_, folder) | Edit::Update(_, folder) = &edit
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
            let rows = rows(cx, scope.clone(), table.clone(), None);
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
    fn a_schedule_runs_on_the_clock_does_not_overlap_emits_notices_and_cancels_on_disable(
        cx: &mut TestAppContext,
    ) {
        let sb = Sandbox::new();
        let bin = sb.path("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::copy(
            detached_core::testutil::fake_pg(),
            bin.join(format!("pg-dev{}", std::env::consts::EXE_SUFFIX)),
        )
        .unwrap();
        sb.state.env.write().unwrap().path = bin.display().to_string();

        let dbs = bin.join("dbs.json");
        let sleep_pid = bin.join("sleep.pid");
        fs::write(
            &dbs,
            r#"{"notice":{"level":"warn","title":"Sync done","body":"3 items","url":"https://example.com/sync"}}"#,
        )
        .unwrap();

        let source = sb.path("sched-plugin");
        fs::create_dir(&source).unwrap();
        fs::write(
            source.join("plugin.toml"),
            r#"detached = 2
id = "sched"
name = "Sched"

[[schedules]]
id = "notify"
every_secs = 60
run = ["pg-dev", "list", "--json"]

[[schedules]]
id = "hold"
every_secs = 60
run = ["pg-dev", "sleep"]
"#,
        )
        .unwrap();

        let p = plugins::install(&sb.state, &source, &plugins::Scope::Global).unwrap();
        plugins::accept(&sb.state, &p).unwrap();
        plugins::set_on(&sb.state, &p, true).unwrap();
        let install: InstallRef = (&plugins::list(&sb.state, None).unwrap()[0]).into();

        let Sandbox { dir: _dir, state } = sb;
        cx.update(|cx| crate::init(Arc::new(state), cx));
        crate::wait_until(cx, |cx| {
            crate::settings::loaded(cx)
                && cx
                    .try_global::<Schedules>()
                    .is_some_and(|s| s.active.len() == 2)
        });
        cx.run_until_parked();
        assert!(cx.read(|cx| Activity::global(cx).read(cx).notices.is_empty()));
        assert!(!sleep_pid.exists());

        // First tick runs both schedules: `notify` posts its JSON notice and `hold` stays active.
        cx.executor().advance_clock(Duration::from_secs(60));
        crate::wait_until(cx, |cx| {
            sleep_pid.exists()
                && Activity::global(cx)
                    .read(cx)
                    .ops
                    .iter()
                    .any(|op| op.label == "Sched · hold")
                && Activity::global(cx)
                    .read(cx)
                    .notices
                    .iter()
                    .any(|n| n.title == "Sync done")
        });
        cx.read(|cx| {
            let n = Activity::global(cx)
                .read(cx)
                .notices
                .iter()
                .find(|n| n.title == "Sync done")
                .unwrap();
            assert_eq!(n.level, Level::Warn);
            assert_eq!(n.body.as_deref(), Some("3 items"));
            assert_eq!(
                n.action,
                Some((
                    "Open".into(),
                    ToastAction::Url("https://example.com/sync".into())
                ))
            );
        });

        // Two more periods elapse while `hold` is still running: `notify` runs again, `hold` does not overlap.
        let pid: u32 = fs::read_to_string(&sleep_pid).unwrap().parse().unwrap();
        fs::remove_file(&sleep_pid).unwrap();
        fs::write(&dbs, r#"{"notice":{"title":"Sync two"}}"#).unwrap();
        cx.executor().advance_clock(Duration::from_secs(120));
        crate::wait_until(cx, |cx| {
            Activity::global(cx)
                .read(cx)
                .notices
                .iter()
                .any(|n| n.title == "Sync two")
        });
        assert!(!sleep_pid.exists(), "running schedule must not overlap");
        assert!(detached_core::testutil::alive(pid));
        assert_eq!(
            cx.read(|cx| {
                Activity::global(cx)
                    .read(cx)
                    .ops
                    .iter()
                    .filter(|op| op.label == "Sched · hold")
                    .count()
            }),
            1
        );

        // Turning the plugin off cancels the running schedule process and stops future ticks.
        let disable = cx
            .update(|cx| Scope::local(String::new()).edit_plugin(cx, Edit::Enable(install, false)));
        cx.foreground_executor().block_test(disable).unwrap();
        crate::wait_until(cx, |cx| {
            Activity::global(cx).read(cx).ops.is_empty()
                && cx.global::<Schedules>().active.is_empty()
                && !detached_core::testutil::alive(pid)
        });
        fs::write(&dbs, r#"{"notice":{"title":"Sync three"}}"#).unwrap();
        cx.executor().advance_clock(Duration::from_secs(180));
        cx.run_until_parked();
        assert!(!sleep_pid.exists());
        assert!(!cx.read(|cx| {
            Activity::global(cx)
                .read(cx)
                .notices
                .iter()
                .any(|n| n.title == "Sync three")
        }));
    }

    #[gpui::test]
    fn global_schedules_follow_workspace_changes_and_quit_waits_for_running_children(
        cx: &mut TestAppContext,
    ) {
        let sb = Sandbox::new();
        let folder_a = sb.path("ws-a");
        let folder_b = sb.path("ws-b");
        fs::create_dir(&folder_a).unwrap();
        fs::create_dir(&folder_b).unwrap();
        let ws_a = sb.state.save_workspace("Alpha".into(), None).unwrap();
        sb.state
            .add_folder(Some(ws_a.clone()), folder_a.display().to_string())
            .unwrap();
        let ws_b = sb.state.save_workspace("Beta".into(), None).unwrap();
        sb.state
            .add_folder(Some(ws_b.clone()), folder_b.display().to_string())
            .unwrap();

        let bin = sb.path("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::copy(
            detached_core::testutil::fake_pg(),
            bin.join(format!("pg-dev{}", std::env::consts::EXE_SUFFIX)),
        )
        .unwrap();
        sb.state.env.write().unwrap().path = bin.display().to_string();
        let sleep_pid = bin.join("sleep.pid");

        let source = sb.path("sched-plugin");
        fs::create_dir(&source).unwrap();
        fs::write(
            source.join("plugin.toml"),
            r#"detached = 2
id = "sched"
name = "Sched"

[[schedules]]
id = "hold"
every_secs = 60
run = ["pg-dev", "sleep"]
"#,
        )
        .unwrap();
        let p = plugins::install(&sb.state, &source, &plugins::Scope::Global).unwrap();
        plugins::accept(&sb.state, &p).unwrap();
        plugins::set_on(&sb.state, &p, true).unwrap();

        let Sandbox { dir: _dir, state } = sb;
        cx.update(|cx| crate::init(Arc::new(state), cx));
        let key = ScheduleKey {
            scope: plugins::Scope::Global,
            plugin: "sched".into(),
            schedule: "hold".into(),
        };
        crate::wait_until(cx, |cx| {
            crate::settings::loaded(cx)
                && !crate::invalidate::rescanning(cx)
                && Workspace::get(cx).local_id().workspace == ws_a
                && cx
                    .try_global::<Schedules>()
                    .and_then(|s| s.active.get(&key))
                    .is_some_and(|e| e.cwd == folder_a)
        });

        cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch(ws_b.clone(), cx)));
        crate::wait_until(cx, |cx| {
            Workspace::get(cx).local_id().workspace == ws_b
                && cx
                    .try_global::<Schedules>()
                    .and_then(|s| s.active.get(&key))
                    .is_some_and(|e| e.cwd == folder_b)
        });

        cx.executor().advance_clock(Duration::from_secs(60));
        let scope_b = ScopeId::local(ws_b.clone());
        crate::wait_until(cx, |cx| {
            sleep_pid.exists()
                && Activity::global(cx).read(cx).ops_in(&scope_b).any(|op| {
                    op.label == "Sched · hold" && op.repo == folder_b.display().to_string()
                })
        });
        let pid: u32 = fs::read_to_string(&sleep_pid).unwrap().parse().unwrap();
        assert!(detached_core::testutil::alive(pid));

        let waits = cx.update(stop_all_schedules);
        assert_eq!(waits.len(), 1);
        cx.foreground_executor()
            .block_test(futures::future::join_all(waits));
        assert!(
            !detached_core::testutil::alive(pid),
            "quit shutdown must wait until running schedule child is killed"
        );
    }
}
