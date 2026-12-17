use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::plugins::{self, Cmd, GitUpdate, Plugin, Row, State};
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
    AddGit {
        scope: plugins::Scope,
        url: String,
        rev: String,
        subdir: Option<String>,
    },
    Update(InstallRef, PathBuf),
    UpdateGit {
        target: InstallRef,
        rev: String,
        commit: String,
    },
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
    let workspace = scope.workspace.clone();
    let ptys = Ptys::get(cx);
    let hosted = cx.default_global::<Hosted>().clone();
    match edit {
        Edit::AddGit {
            scope: install_scope,
            url,
            rev,
            subdir,
        } => Activity::global(cx).update(cx, |activity, cx| {
            activity.run_op_in(
                scope.clone(),
                "",
                "Install plugin",
                move |core, op, _| {
                    core.op(op, |cancel| {
                        let install_scope = within_workspace(&workspace, install_scope)?;
                        let staged =
                            plugins::fetch_git(core, &url, &rev, subdir.as_deref(), cancel)?;
                        let mut runs = hosted.0.lock().unwrap();
                        let reply = (|| {
                            if cancel.load(Ordering::SeqCst) {
                                return Err(Error::Cancelled);
                            }
                            let plugin = staged.install(core, &install_scope)?;
                            plugins::set_on(core, &plugin, true)?;
                            consent_reply(core, &workspace, &plugin)
                        })();
                        retain_hosted(core, &ptys, &mut runs);
                        reply
                    })
                },
                cx,
            )
        }),
        Edit::UpdateGit {
            target,
            rev,
            commit,
        } => {
            let label = format!("Update {}", target.id);
            Activity::global(cx).update(cx, |activity, cx| {
                activity.run_op_in(
                    scope.clone(),
                    "",
                    &label,
                    move |core, op, _| {
                        core.op(op, |cancel| {
                            let plugin = current_plugin(core, &workspace, &target)?;
                            let staged = plugins::fetch_git_update(
                                core,
                                &plugin,
                                &rev,
                                Some(&commit),
                                cancel,
                            )?;
                            let mut runs = hosted.0.lock().unwrap();
                            let reply = (|| {
                                if cancel.load(Ordering::SeqCst) {
                                    return Err(Error::Cancelled);
                                }
                                let plugin = current_plugin(core, &workspace, &target)?;
                                let updated = staged.replace(core, &plugin)?;
                                consent_reply(core, &workspace, &updated)
                            })();
                            retain_hosted(core, &ptys, &mut runs);
                            reply
                        })
                    },
                    cx,
                )
            })
        }
        edit => {
            let core = crate::core(cx).clone();
            blocking::run(cx, move || {
                let mut runs = hosted.0.lock().unwrap();
                let reply = apply_edit(&core, &workspace, edit);
                retain_hosted(&core, &ptys, &mut runs);
                reply
            })
        }
    }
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
    let plugin = match edit {
        Edit::Add(scope, folder) => {
            let plugin = plugins::install(core, &folder, &within_workspace(workspace, scope)?)?;
            plugins::set_on(core, &plugin, true)?;
            plugin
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
        Edit::AddGit { .. } | Edit::UpdateGit { .. } => unreachable!(),
    };
    consent_reply(core, workspace, &plugin)
}

pub(crate) fn read(core: &AppState, workspace: &str) -> Result<Reply> {
    plugins::list(core, workspace_id(workspace)).map(Reply::Plugins)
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
    fn git_install_check_and_update_reenters_consent(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let root = sb.dir.path();
        let bare = root.join("plug.git");
        let work = root.join("plug-work");
        sb.git(root, &["init", "-q", "--bare", bare.to_str().unwrap()]);
        sb.git(
            root,
            &[
                "clone",
                "-q",
                bare.to_str().unwrap(),
                work.to_str().unwrap(),
            ],
        );
        fs::write(
            work.join("plugin.toml"),
            "detached = 1\nid = \"git-k\"\nname = \"Git K\"\nversion = \"0.1.0\"\n\
             [[tabs]]\nid = \"t\"\ntitle = \"T\"\nsource = [\"echo\", \"[]\"]\n",
        )
        .unwrap();
        sb.git(&work, &["add", "-A"]);
        sb.git(&work, &["commit", "-qm", "v0.1.0"]);
        sb.git(&work, &["push", "-q", "origin", "HEAD:main"]);
        sb.git(&work, &["tag", "v0.1.0"]);
        sb.git(&work, &["push", "-q", "origin", "v0.1.0"]);

        let ws = sb.state.save_workspace("W".into(), None).unwrap();
        let url = bare.display().to_string();
        let Sandbox { dir: _dir, state } = sb;
        cx.update(|cx| crate::init(Arc::new(state), cx));
        crate::wait_until(cx, |cx| {
            crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
        });
        let scope = Scope::local(ws);
        fn resolve<T: 'static>(cx: &mut TestAppContext, task: Task<Result<T>>) -> Result<T> {
            let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
            let out = slot.clone();
            cx.spawn(async move |_| *out.borrow_mut() = Some(task.await))
                .detach();
            crate::wait_until(cx, |_| slot.borrow().is_some());
            slot.borrow_mut().take().unwrap()
        }

        let ended = std::rc::Rc::new(std::cell::Cell::new(0usize));
        let ended_sub = ended.clone();
        let _sub = cx.update(|cx| {
            let activity = Activity::global(cx);
            cx.subscribe(&activity, move |_, _: &crate::activity::OpEnded, _| {
                ended_sub.set(ended_sub.get() + 1);
            })
        });

        let task = cx.update(|cx| {
            scope.edit_plugin(
                cx,
                Edit::AddGit {
                    scope: plugins::Scope::Global,
                    url,
                    rev: "v0.1.0".into(),
                    subdir: None,
                },
            )
        });
        let plugin = resolve(cx, task).unwrap().expect("needs consent");
        assert_eq!(ended.get(), 1);
        assert_eq!(plugin.state, State::Consent);
        let target: InstallRef = (&plugin).into();
        let task = cx.update(|cx| scope.edit_plugin(cx, Edit::Approve(target.clone())));
        resolve(cx, task).unwrap();
        let task = cx.update(|cx| scope.check_plugin_update(cx, target.clone()));
        assert!(resolve(cx, task).unwrap().is_none());

        fs::write(
            work.join("plugin.toml"),
            "detached = 1\nid = \"git-k\"\nname = \"Git K\"\nversion = \"0.2.0\"\n\
             [[tabs]]\nid = \"t\"\ntitle = \"T\"\nsource = [\"echo\", \"[1]\"]\n",
        )
        .unwrap();
        let env = cx.read(|cx| crate::core(cx).env());
        for args in [
            &["add", "-A"][..],
            &["commit", "-qm", "v0.2.0"],
            &["push", "-q", "origin", "HEAD:main"],
            &["tag", "v0.2.0"],
            &["push", "-q", "origin", "v0.2.0"],
        ] {
            detached_core::git::runner::run(
                &env,
                &work,
                args,
                detached_core::git::runner::Kind::Write,
                Default::default(),
            )
            .unwrap()
            .ok()
            .unwrap();
        }
        let task = cx.update(|cx| scope.check_plugin_update(cx, target.clone()));
        let upd = resolve(cx, task).unwrap().expect("update available");
        assert_eq!(upd.next_rev, "v0.2.0");
        assert_eq!(upd.diff.new_version, "0.2.0");

        let task = cx.update(|cx| {
            scope.edit_plugin(
                cx,
                Edit::UpdateGit {
                    target,
                    rev: upd.next_rev,
                    commit: upd.next_commit,
                },
            )
        });
        let after = resolve(cx, task).unwrap().expect("re-enters consent");
        assert_eq!(ended.get(), 2);
        assert_eq!(after.state, State::Consent);
        assert_ne!(after.hash, plugin.hash);
    }
}
