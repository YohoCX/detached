use detached_core::plugins::{self, Plugin};
use gpui::App;

use crate::inbox;
use crate::workspace::{View, Workspace};

const DETAIL_CAP: usize = 240;

pub(super) fn handle_output(
    workspace: &str,
    repo: Option<&str>,
    plugin: &Plugin,
    res: detached_core::error::Result<plugins::Output>,
    cx: &mut App,
) -> (Option<i32>, Option<String>) {
    let out = match res {
        Ok(out) => out,
        Err(e) => return (None, Some(clip(&e.to_string(), DETAIL_CAP))),
    };
    let mut notes = Vec::new();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let trimmed = stdout.trim();
    if !trimmed.is_empty() {
        let parsed = plugins::parse_output(&out.stdout);
        if parsed.notice.is_none() && parsed.inbox.is_none() {
            notes.push(clip(trimmed, DETAIL_CAP));
        } else {
            if let Some(n) = parsed.notice {
                let notice = crate::plugins::output::notice(n, &plugin.manifest.name);
                crate::activity::notify(notice, cx);
            }
            if let Some(item) = parsed.inbox
                && let Some(warn) = route_inbox(workspace, repo, &plugin.manifest.id, item, cx)
            {
                notes.push(warn);
            }
        }
    }
    let stderr = out.stderr.trim();
    if !stderr.is_empty() {
        notes.push(format!("stderr: {}", clip(stderr, DETAIL_CAP)));
    }
    let detail = (!notes.is_empty()).then(|| notes.join(" | "));
    (out.code, detail)
}

pub(crate) fn route_inbox(
    workspace: &str,
    repo: Option<&str>,
    plugin_id: &str,
    item: plugins::PluginInbox,
    cx: &mut App,
) -> Option<String> {
    if item.text.trim().is_empty() {
        return None;
    }
    let target = if item.session == "current" {
        match current_session_id(workspace, repo, cx) {
            Some(id) => id,
            None => return Some("inbox target \"current\" had no active session".into()),
        }
    } else if item.session.trim().is_empty() {
        return Some("inbox target session was empty".into());
    } else {
        item.session
    };
    let done = inbox::deliver_plugin(cx, plugin_id, target, item.text);
    let plugin_id = plugin_id.to_owned();
    crate::spawn(cx, async move |cx| {
        if let Err(e) = done.await {
            cx.update(|cx| {
                crate::activity::say(
                    format!("Plugin {plugin_id} inbox delivery failed: {e}"),
                    true,
                    cx,
                );
            });
        }
    })
    .detach();
    None
}

fn current_session_id(workspace: &str, repo: Option<&str>, cx: &App) -> Option<String> {
    let has = |w: &View| w.scope_id().is_local() && w.id() == Some(workspace);
    if let Some(here) = Workspace::try_get(cx)
        && let w = Workspace::all(cx).find(has).unwrap_or(here)
        && w.scope_id().is_local()
        && let Some(crate::doc::Doc::Chat { repo: chat_repo, n }) = w.shown()
        && let Some(chat) = crate::chat::find(w.scope().id(), w.session_id(), chat_repo, *n, cx)
        && let Some(id) = chat.read(cx).current().and_then(|s| s.read(cx).id.clone())
    {
        return Some(id);
    }
    let live: Vec<_> = crate::session::all(cx)
        .filter_map(|s| {
            let s = s.read(cx);
            (s.workspace().is_local()
                && s.who.council.is_none()
                && !matches!(s.state, crate::session::State::Ended(_)))
            .then(|| {
                (
                    s.workspace().workspace.clone(),
                    s.spec.repo.clone(),
                    s.id.clone(),
                )
            })
        })
        .filter_map(|(ws, r, id)| Some((ws, r, id?)))
        .collect();
    if let Some(repo) = repo
        && let Some((_, _, id)) = live.iter().rev().find(|(_, r, _)| r == repo)
    {
        return Some(id.clone());
    }
    if !workspace.is_empty()
        && let Some((_, _, id)) = live.iter().rev().find(|(ws, _, _)| ws == workspace)
    {
        return Some(id.clone());
    }
    live.last().map(|(_, _, id)| id.clone())
}

fn clip(text: &str, max: usize) -> String {
    let single = text.replace(['\r', '\n'], " ");
    if single.len() <= max {
        single
    } else {
        format!("{}…", &single[..single.floor_char_boundary(max)])
    }
}
