mod log_tab;
mod settings;
mod tab;

use detached_core::plugins::{Plugin, Scope, State};
use gpui_kit::{App, Window};
use kernel::activity::Activity;
use kernel::settings::Settings;
use kernel::workspace::Workspace;

use crate::actions::{self, Registration};
use crate::{dock, shell};

pub(super) const LOG_GLOBAL: &str = "__log_global";
pub(super) const LOG_WORKSPACE: &str = "__log_workspace";

pub fn register(cx: &mut App) -> Vec<Registration> {
    dock::register_doc(cx, "plugin", tab::Docs);
    crate::settings::register_page(
        cx,
        "plugins",
        "Plugins",
        crate::settings::Group::App,
        settings::page,
    );
    vec![]
}

pub(crate) fn register_tabs(plugins: &[Plugin], cx: &mut App) -> Vec<Registration> {
    plugins
        .iter()
        .filter(|p| p.state == State::On && !p.shadowed)
        .flat_map(|p| p.manifest.tabs.iter().map(move |t| (p, t)))
        .map(|(p, tab)| {
            let (plugin, tab_id) = (p.manifest.id.clone(), tab.id.clone());
            actions::register_plugin(
                cx,
                &format!("plugin.{plugin}.{tab_id}"),
                &format!("{} · {}", p.manifest.name, tab.title),
                move |window, cx| open(&plugin, &tab_id, window, cx),
            )
        })
        .collect()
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
