use std::time::Duration;

use detached_core::plugins::{self, Plugin};
use gpui::{App, Entity};

use crate::resource::{self, Policy, Resource};

/// Global plugins and `ws`'s own, reloaded on window activation.
pub fn list(cx: &mut App, ws: Option<&str>) -> Entity<Resource<Vec<Plugin>>> {
    let ws = ws.map(str::to_owned);
    let key = key(ws.as_deref());
    resource::get(cx, key, || {
        let policy = Policy {
            fresh_for: Some(Duration::from_secs(30)),
            poll: None,
        };
        Resource::new(policy, move |cx| {
            let (core, ws) = (crate::core(cx).clone(), ws.clone());
            move || plugins::list(&core, ws.as_deref())
        })
    })
}

fn key(workspace: Option<&str>) -> String {
    format!("plugins:{}", workspace.unwrap_or_default())
}

pub fn refresh(cx: &mut App) {
    let keys: Vec<_> = std::iter::once(key(None))
        .chain(
            crate::settings::Settings::get(cx)
                .workspaces
                .iter()
                .map(|w| key(Some(&w.id))),
        )
        .collect();
    for key in keys {
        if let Some(r) = resource::find::<Vec<Plugin>>(cx, &key) {
            r.update(cx, |r, cx| r.refresh(cx));
        }
    }
}

pub fn loaded<'a>(cx: &'a App, ws: Option<&str>) -> Option<&'a [Plugin]> {
    resource::find::<Vec<Plugin>>(cx, &key(ws))?
        .read(cx)
        .value
        .as_deref()
}

pub fn rows(
    cx: &mut App,
    ws: &str,
    plugin: &str,
    tab: &str,
    cwd: &str,
) -> Entity<Resource<Vec<plugins::Row>>> {
    let key = format!("plugin-rows:{ws}/{plugin}/{tab}/{cwd}");
    let (ws, plugin, tab, cwd) = (
        ws.to_owned(),
        plugin.to_owned(),
        tab.to_owned(),
        cwd.to_owned(),
    );
    resource::get(cx, key, || {
        Resource::new(
            Policy {
                fresh_for: None,
                poll: None,
            },
            move |cx| {
                let core = crate::core(cx).clone();
                let query = crate::blocking::QueryId::new(cx);
                let (ws, plugin, tab, cwd) = (ws.clone(), plugin.clone(), tab.clone(), cwd.clone());
                move || {
                    let result = core.op(query.id, |cancel| {
                        plugins::rows(
                            &core,
                            &ws,
                            &plugin,
                            &tab,
                            std::path::Path::new(&cwd),
                            cancel,
                        )
                    });
                    drop(query);
                    result
                }
            },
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
            let r = list(cx, Some(&ws));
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
}
