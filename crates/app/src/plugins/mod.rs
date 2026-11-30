mod settings;
mod tab;

use detached_core::plugins::{Plugin, State};
use gpui_kit::{App, Window};
use kernel::activity::Activity;
use kernel::settings::Settings;
use kernel::workspace::Workspace;

use crate::actions::{self, Registration};
use crate::{dock, shell};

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
    let workspace = w.id().unwrap_or_default().to_owned();
    let cwd = dock::bound_repo(cx)
        .or_else(|| {
            Settings::get(cx)
                .workspaces
                .iter()
                .find(|w| w.id == workspace)
                .and_then(|w| w.folders.first())
                .cloned()
        })
        .or_else(|| std::env::home_dir().map(|p| p.to_string_lossy().into_owned()));
    if let Some(cwd) = cwd {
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
}

fn say(message: String, error: bool, cx: &mut App) {
    Activity::global(cx).update(cx, |a, cx| a.say(message, error, cx));
}
