mod api;
mod ext_doc;
mod log_tab;
mod settings;
mod tab;

pub(crate) use api::*;

use detached_core::error::{Error, Result};
use detached_core::plugins::{ActionOutput, NoticeLevel, Plugin, Scope, State};
use gpui_kit::{
    App, AsyncApp, ClipboardItem, IntoElement, ParentElement, SharedString, Styled, Window,
};
use kernel::activity::{Level, Notice, ToastAction};
use kernel::plugins::{ActionResult, CommandPreview, GlobalActionRef};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column};
use kit::controls::{Menu, item};
use kit::patterns::said;
use kit::tokens::space;

use crate::actions::Registration;
use crate::{dock, shell, window};

const NEEDS_REPO: &str = "Select a repository first";
const LOG_GLOBAL: &str = "__log_global";
const LOG_WORKSPACE: &str = "__log_workspace";

pub fn register(cx: &mut App) -> Vec<Registration> {
    dock::register_doc(cx, "plugin", tab::Docs);
    dock::register_new_tab(cx, "plugins", 30, tab_items);
    dock::register_doc(cx, "external-doc", ext_doc::Docs);
    crate::settings::register_page(
        cx,
        "plugins",
        "Installed",
        crate::settings::Group::Plugins,
        settings::installed,
    );
    crate::settings::register_page_after(cx, "plugins", "catalog", "Catalog", settings::catalog);
    let page = |_: &str, _: &mut Window, cx: &mut App| crate::settings::open(cx, "plugins");
    crate::notices::opens("plugins", page, cx);
    vec![]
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
        kernel::activity::say("Plugin action is unavailable", false, cx);
        return;
    };
    let repo = dock::active_repo(cx);
    if action.needs_repo() && repo.is_none() {
        kernel::activity::say(NEEDS_REPO, false, cx);
        return;
    }
    let target = GlobalActionRef {
        install: (&plugin).into(),
        action: action.id.clone(),
        repo,
    };
    let confirm = action.confirm.is_some();
    let title = action.title;
    crate::spawn_window(window, cx, async move |cx| {
        let result = async {
            let preview = if confirm {
                let prep = cx
                    .update(|_, cx| scope.preview_global_plugin_action(cx, target.clone()))
                    .map_err(|_| Error::Cancelled)?;
                let preview = prep.await?;
                let agreed = cx
                    .update(|window, cx| agreed(&preview, None, window, cx))
                    .map_err(|_| Error::Cancelled)?;
                if !agreed.await {
                    return Ok(None);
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
        let result = result.map(|out| {
            if let Some(out) = out {
                _ = cx.update(|_, cx| show_output(out, cx));
            }
        });
        told(result, cx);
    })
    .detach();
}

/// Says why an act failed, wherever the person is by then.
fn told(done: Result<()>, cx: &mut AsyncApp) {
    if let Err(e) = done
        && !matches!(e, Error::Cancelled)
    {
        cx.update(|cx| kernel::activity::say(e.to_string(), true, cx));
    }
}

/// Asks before `preview` runs, when its plugin wants that; `on` is the picked row.
fn agreed(
    preview: &CommandPreview,
    on: Option<String>,
    window: &mut Window,
    cx: &mut App,
) -> impl Future<Output = bool> + use<> {
    let answer = preview.confirmation.clone().map(|says| {
        let args = preview.args.iter().map(|arg| arg.to_string_lossy());
        let command = std::iter::once(preview.program.to_string_lossy())
            .chain(args)
            .collect::<Vec<_>>()
            .join(" ");
        let title = format!("{}?", preview.title);
        window::confirm(
            "plugin.confirm",
            title,
            says,
            (preview.title.clone(), |_, _| ()),
        )
        .below(move |_, _| {
            let row = on
                .clone()
                .map(|on| said("plugin.confirm.row", on, Tone::Ink));
            column()
                .gap(space::SM)
                .children(row)
                .child(said("plugin.confirm.command", command.clone(), Tone::Dim))
                .into_any_element()
        })
        .answer(window, cx)
    });
    async move {
        match answer {
            Some(answer) => answer.await.is_ok(),
            None => true,
        }
    }
}

fn show_output(out: ActionResult, cx: &mut App) {
    if let Some(warn) = out.inbox_warning {
        kernel::activity::say(format!("{}: {warn}", out.title), true, cx);
    }
    if let Some(notice) = out.notice {
        kernel::activity::notify(kernel::plugins::output::notice(notice, &out.title), cx);
        return;
    }
    if out.inbox_routed {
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
            kernel::activity::say(line, false, cx);
        }
        ActionOutput::Notice => {
            let body = out.stdout.trim();
            kernel::activity::notify(
                Notice {
                    title: out.title,
                    body: (!body.is_empty()).then(|| body.to_owned()),
                    ..Notice::default()
                },
                cx,
            );
        }
        ActionOutput::Clipboard => {
            let text = out.stdout.trim_end_matches(['\r', '\n']);
            if text.is_empty() {
                kernel::activity::say(format!("{}: nothing to copy", out.title), false, cx);
            } else {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
                kernel::activity::say(format!("Copied: {}", out.title), false, cx);
            }
        }
    }
}

/// The tabs of the plugins that are on, behind the panel's `+`.
fn tab_items(menu: Menu, target: dock::PaneTarget, cx: &mut App) -> Menu {
    let scope = Workspace::get(cx).scope().clone();
    let plugins = kernel::plugins::list(cx, scope).read(cx).value.clone();
    let on = plugins
        .iter()
        .flat_map(|plugins| plugins.iter())
        .filter(|p| p.state == State::On && !p.shadowed);
    let tabs = on.flat_map(|p| p.manifest.tabs.iter().map(|tab| (&p.manifest.id, tab)));
    tabs.fold(menu, |menu, (plugin, tab)| {
        let (plugin, id) = (plugin.clone(), tab.id.clone());
        let name = SharedString::from(format!("{plugin}.{id}"));
        let row = item(name, tab.title.clone()).icon(icon(tab).unwrap_or(Icon::Plugin));
        menu.item(row.on_click(move |w, cx| {
            target.focus(w, cx);
            open(&plugin, &id, w, cx);
        }))
    })
}

fn open(plugin: &str, tab: &str, window: &mut Window, cx: &mut App) {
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

fn open_logs(plugin: &Plugin, window: &mut Window, cx: &mut App) {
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;
    use detached_core::plugins::{ActionOutput, NoticeLevel, PluginNotice};
    use gpui_kit::TestAppContext;
    use kernel::activity::{Activity, Level, ToastSignal};
    use kernel::plugins::ActionResult;

    use super::show_output;

    #[gpui_kit::test]
    fn global_action_notices_carry_os_signals_for_warn_and_error(cx: &mut TestAppContext) {
        let Sandbox { dir: _dir, state } = Sandbox::new();
        cx.executor().allow_parking();
        cx.update(|cx| kernel::init(Arc::new(state), cx));

        for (level, want) in [
            (NoticeLevel::Info, (Level::Info, None)),
            (NoticeLevel::Warn, (Level::Warn, Some(ToastSignal::Wait))),
            (NoticeLevel::Error, (Level::Error, Some(ToastSignal::Fail))),
        ] {
            let out = ActionResult {
                title: "Fallback".into(),
                output: ActionOutput::Status,
                stdout: String::new(),
                notice: Some(PluginNotice {
                    level,
                    title: format!("{level:?}"),
                    body: None,
                    url: None,
                }),
                inbox_routed: false,
                inbox_warning: None,
            };
            cx.update(|cx| show_output(out, cx));
            cx.read(|cx| {
                let n = Activity::global(cx).read(cx).notices.last().unwrap();
                assert_eq!((n.level, n.signal), want, "{level:?}");
            });
        }
        cx.update(kernel::end);
    }
}
