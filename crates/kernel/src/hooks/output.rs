use detached_core::plugins::{self, Plugin};
use gpui::App;
use serde::Deserialize;

use crate::activity::{Level, Notice, ToastAction, ToastSignal};
use crate::inbox;
use crate::workspace::{View, Workspace};

const DETAIL_CAP: usize = 240;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HookOutput {
    notice: Option<HookNotice>,
    inbox: Option<plugins::PluginInbox>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HookNotice {
    #[serde(default)]
    level: String,
    title: String,
    body: Option<String>,
    url: Option<String>,
}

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
        match serde_json::from_str::<HookOutput>(trimmed) {
            Ok(parsed) => {
                if let Some(notice) = parsed.notice {
                    route_notice(notice, cx);
                }
                if let Some(item) = parsed.inbox
                    && let Some(warn) = route_inbox(workspace, repo, &plugin.manifest.id, item, cx)
                {
                    notes.push(warn);
                }
            }
            Err(_) => notes.push(clip(trimmed, DETAIL_CAP)),
        }
    }
    let stderr = out.stderr.trim();
    if !stderr.is_empty() {
        notes.push(format!("stderr: {}", clip(stderr, DETAIL_CAP)));
    }
    let detail = (!notes.is_empty()).then(|| notes.join(" | "));
    (out.code, detail)
}

fn route_notice(n: HookNotice, cx: &mut App) {
    if n.title.trim().is_empty() {
        return;
    }
    let (level, signal) = match n.level.to_ascii_lowercase().as_str() {
        "warn" | "warning" => (Level::Warn, Some(ToastSignal::Wait)),
        "error" => (Level::Error, Some(ToastSignal::Fail)),
        _ => (Level::Info, None),
    };
    let action = n
        .url
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
        .map(|u| ("Open".into(), ToastAction::Url(u)));
    crate::activity::notify(
        Notice {
            level,
            signal,
            title: n.title,
            body: n.body.filter(|b| !b.is_empty()),
            action,
            ..Notice::default()
        },
        cx,
    );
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
