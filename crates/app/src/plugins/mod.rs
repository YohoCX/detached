mod ext_doc;
mod log_tab;
mod settings;
mod tab;

use detached_core::error::Error;
use detached_core::ext_docs::DocHit;
use detached_core::plugins::{ActionOutput, NoticeLevel, Plugin, Scope, State};
use gpui_kit::{App, ClipboardItem, PromptLevel, Window};
use kernel::activity::{Activity, Level, Notice, ToastAction};
use kernel::plugins::{ActionResult, GlobalActionRef};
use kernel::settings::Settings;
use kernel::workspace::Workspace;

use crate::actions::{self, Registration};
use crate::{dock, shell};

const NEEDS_REPO: &str = "Select a repository first";
pub(super) const LOG_GLOBAL: &str = "__log_global";
pub(super) const LOG_WORKSPACE: &str = "__log_workspace";

pub fn register(cx: &mut App) -> Vec<Registration> {
    dock::register_doc(cx, "plugin", tab::Docs);
    dock::register_doc(cx, "external-doc", ext_doc::Docs);
    crate::settings::register_page(
        cx,
        "plugins",
        "Plugins",
        crate::settings::Group::App,
        settings::page,
    );
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "plugins-v2",
            since: "0.9.4",
            welcome: false,
            order: 40,
            title: "Plugins v2",
            steps: vec![
                crate::tour::Step {
                    target: "plugins.addGit.global",
                    title: "Install plugins from Git",
                    body: "Install plugins from a Git repository pinned to a tag, branch, or commit, or add them from a local folder.",
                    chord: None,
                    prepare: Some(|w, cx| crate::tour::prepare_settings("plugins", w, cx)),
                },
                crate::tour::Step {
                    target: "plugins.catalog.browse",
                    title: "MCP tools and skills for agents",
                    body: "Browse the signed catalog or enable plugins here to give agents MCP tools, skills, mission playbooks, and external docs.",
                    chord: None,
                    prepare: Some(|w, cx| crate::tour::prepare_settings("plugins", w, cx)),
                },
                crate::tour::Step {
                    target: "plugins.section.global",
                    title: "Dev plugins and live logs",
                    body: "Link a local plugin folder with Dev… while developing, and click Logs on any installed plugin to watch its output in a tab.",
                    chord: None,
                    prepare: Some(|w, cx| crate::tour::prepare_settings("plugins", w, cx)),
                },
                crate::tour::Step {
                    target: "status.bar",
                    title: "Plugin actions in Find Action",
                    body: "Enabled plugins register their global actions and tabs in Find Action and the keymap without changing default shortcuts.",
                    chord: Some(crate::tour::Chord::Action("action.find")),
                    prepare: Some(crate::tour::prepare_overview),
                },
            ],
        },
    );
    vec![]
}

pub(crate) fn register_tabs(plugins: &[Plugin], cx: &mut App) -> Vec<Registration> {
    let mut regs = Vec::new();
    for p in plugins
        .iter()
        .filter(|p| p.state == State::On && !p.shadowed)
    {
        for tab in &p.manifest.tabs {
            let (plugin, tab_id) = (p.manifest.id.clone(), tab.id.clone());
            regs.push(actions::register_plugin(
                cx,
                &format!("plugin.{plugin}.{tab_id}"),
                &format!("{} · {}", p.manifest.name, tab.title),
                move |window, cx| open(&plugin, &tab_id, window, cx),
            ));
        }
        for action in &p.manifest.actions {
            let (plugin, action_id) = (p.manifest.id.clone(), action.id.clone());
            let needs_repo = action.needs_repo();
            regs.push(actions::register_plugin_when(
                cx,
                &format!("plugin.{plugin}.{action_id}"),
                &format!("{} · {}", p.manifest.name, action.title),
                move |cx| (needs_repo && dock::active_repo(cx).is_none()).then_some(NEEDS_REPO),
                move |window, cx| run_global(&plugin, &action_id, window, cx),
            ));
        }
    }
    regs
}

fn run_global(plugin_id: &str, action_id: &str, window: &mut Window, cx: &mut App) {
    let scope = Workspace::get(cx).scope().clone();
    let Some((plugin, action)) = kernel::plugins::loaded(cx, scope.id()).and_then(|all| {
        let p = all
            .iter()
            .find(|p| !p.shadowed && p.state == State::On && p.manifest.id == plugin_id)?;
        let a = p.manifest.actions.iter().find(|a| a.id == action_id)?;
        Some((p.clone(), a.clone()))
    }) else {
        say("Plugin action is unavailable".into(), false, cx);
        return;
    };
    let repo = dock::active_repo(cx);
    if action.needs_repo() && repo.is_none() {
        say(NEEDS_REPO.into(), false, cx);
        return;
    }
    let target = GlobalActionRef {
        install: (&plugin).into(),
        action: action.id.clone(),
        repo,
    };
    let confirm = action.confirm.is_some();
    let title = action.title;
    window
        .spawn(cx, async move |cx| {
            let result = async {
                let preview = if confirm {
                    let prep = cx
                        .update(|_, cx| scope.preview_global_plugin_action(cx, target.clone()))
                        .map_err(|_| Error::Cancelled)?;
                    let preview = prep.await?;
                    if let Some(message) = &preview.confirmation {
                        let detail =
                            format!("{message}\n\n{:?} {:?}", preview.program, preview.args);
                        let prompt = cx
                            .update(|window, cx| {
                                window.prompt(
                                    PromptLevel::Warning,
                                    &preview.title,
                                    Some(&detail),
                                    &[&preview.title, "Cancel"],
                                    cx,
                                )
                            })
                            .map_err(|_| Error::Cancelled)?;
                        if !matches!(prompt.await, Ok(0)) {
                            return Ok(None);
                        }
                    }
                    Some(preview)
                } else {
                    None
                };
                let task = cx
                    .update(|_, cx| scope.run_global_plugin_action(cx, target, title, preview))
                    .map_err(|_| Error::Cancelled)?;
                task.await.map(Some)
            }
            .await;
            let _ = cx.update(|_, cx| match result {
                Ok(Some(out)) => show_output(out, cx),
                Ok(None) | Err(Error::Cancelled) => {}
                Err(e) => say(e.to_string(), true, cx),
            });
        })
        .detach();
}

fn show_output(out: ActionResult, cx: &mut App) {
    if let Some(notice) = out.notice {
        let level = match notice.level {
            NoticeLevel::Info => Level::Info,
            NoticeLevel::Warn => Level::Warn,
            NoticeLevel::Error => Level::Error,
        };
        let title = if notice.title.trim().is_empty() {
            out.title
        } else {
            notice.title
        };
        let body = notice.body.filter(|b| !b.trim().is_empty());
        let action = notice
            .url
            .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
            .map(|u| ("Open".into(), ToastAction::Url(u)));
        Activity::global(cx).update(cx, |a, cx| {
            a.notify(
                Notice {
                    level,
                    title,
                    body,
                    action,
                    ..Notice::default()
                },
                cx,
            );
        });
        return;
    }
    match out.output {
        ActionOutput::Status => {
            let line = out
                .stdout
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{} done", out.title));
            say(line, false, cx);
        }
        ActionOutput::Notice => {
            let body = out.stdout.trim();
            Activity::global(cx).update(cx, |a, cx| {
                a.notify(
                    Notice {
                        title: out.title,
                        body: (!body.is_empty()).then(|| body.to_owned()),
                        ..Notice::default()
                    },
                    cx,
                );
            });
        }
        ActionOutput::Clipboard => {
            let text = out.stdout.trim_end_matches(['\r', '\n']);
            if text.is_empty() {
                say(format!("{}: nothing to copy", out.title), false, cx);
            } else {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
                say(format!("Copied: {}", out.title), false, cx);
            }
        }
    }
}

fn open(plugin: &str, tab: &str, window: &mut Window, cx: &mut App) {
    if !crate::sessions::provision::dismiss_new(cx) {
        return;
    }
    let w = Workspace::get(cx);
    let scope = w.scope().id();
    let workspace = scope.workspace.clone();
    let cwd = dock::active_repo(cx)
        .or_else(|| {
            Settings::in_scope(cx, scope)?
                .workspaces
                .iter()
                .find(|w| w.id == workspace)
                .and_then(|w| w.folders.first())
                .cloned()
        })
        .or_else(|| {
            scope
                .is_local()
                .then(std::env::home_dir)
                .flatten()
                .map(|p| p.to_string_lossy().into_owned())
        })
        .unwrap_or_default();
    shell::enter_session(window, cx);
    dock::open_doc(
        kernel::doc::Doc::Plugin {
            workspace,
            plugin: plugin.into(),
            tab: tab.into(),
            cwd,
        },
        true,
        window,
        cx,
    );
}

pub(super) fn open_logs(plugin: &Plugin, window: &mut Window, cx: &mut App) {
    let w = Workspace::get(cx);
    let workspace = match &plugin.scope {
        Scope::Global => w.scope().id().workspace.clone(),
        Scope::Workspace(ws) => ws.clone(),
    };
    let tab = match &plugin.scope {
        Scope::Global => LOG_GLOBAL,
        Scope::Workspace(_) => LOG_WORKSPACE,
    };
    crate::settings::close(cx);
    shell::enter_session(window, cx);
    dock::open_doc(
        kernel::doc::Doc::Plugin {
            workspace,
            plugin: plugin.manifest.id.clone(),
            tab: tab.into(),
            cwd: String::new(),
        },
        true,
        window,
        cx,
    );
}

fn say(message: String, error: bool, cx: &mut App) {
    Activity::global(cx).update(cx, |a, cx| a.say(message, error, cx));
}

pub(crate) fn open_ext_doc(hit: DocHit, window: &mut Window, cx: &mut App) {
    if !crate::sessions::provision::dismiss_new(cx) {
        return;
    }
    let workspace = Workspace::get(cx).scope().id().workspace.clone();
    shell::enter_session(window, cx);
    dock::open_doc(
        kernel::doc::Doc::ExternalDoc {
            workspace,
            provider: hit.provider,
            id: hit.id,
            title: hit.title,
        },
        true,
        window,
        cx,
    );
}

pub(crate) fn attach_ext_doc_hit(
    scope: kernel::calls::Scope,
    hit: DocHit,
    window: &mut Window,
    cx: &mut App,
) {
    let fetch = scope.get_ext_doc(cx, hit.provider, hit.id);
    window
        .spawn(cx, async move |cx| {
            let result = fetch.await;
            let _ = cx.update(|window, cx| {
                if Workspace::get(cx).scope().id() != scope.id() {
                    return;
                }
                match result {
                    Ok(doc) => crate::chat::attach_external_doc(doc, window, cx),
                    Err(e) => say(e.to_string(), true, cx),
                }
            });
        })
        .detach();
}
