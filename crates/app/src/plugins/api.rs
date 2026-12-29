//! What other verticals call on `plugins`.

use detached_core::ext_docs::DocHit;
use detached_core::plugins::{Plugin, State, Tab};
use gpui_kit::{App, Window};
use kernel::workspace::Workspace;
use kit::basis::Icon;

use super::{NEEDS_REPO, open, run_global};
use crate::actions::{self, Registration};
use crate::dock;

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

/// What the plugin named for the tab.
pub(crate) fn icon(tab: &Tab) -> Option<Icon> {
    Icon::named(tab.icon.as_deref()?)
}

pub(crate) fn open_ext_doc(hit: DocHit, window: &mut Window, cx: &mut App) {
    let workspace = Workspace::get(cx).scope().id().workspace.clone();
    super::shell::enter_session(window, cx);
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
    let mission = Workspace::get(cx).session_id().to_owned();
    let title = hit.title.clone();
    let fetch = scope.get_ext_doc(cx, hit.provider, hit.id);
    crate::spawn_window(window, cx, async move |cx| {
        let result = fetch.await;
        let _ = cx.update(|window, cx| {
            let w = Workspace::get(cx);
            if w.scope().id() != scope.id() || w.session_id() != mission {
                let name = if title.is_empty() {
                    "Document"
                } else {
                    title.as_str()
                };
                kernel::activity::say(format!("{name} was not attached"), false, cx);
                return;
            }
            match result {
                Ok(doc) => crate::chat::attach_external_doc(scope, mission, doc, window, cx),
                Err(e) => kernel::activity::say(e.to_string(), true, cx),
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    #[test]
    fn each_icon_a_tab_may_name_is_drawn() {
        for name in detached_core::plugins::TAB_ICONS {
            assert!(super::Icon::named(name).is_some(), "{name}");
        }
    }
}
