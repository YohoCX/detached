use detached_core::error::{Error, Result};
use detached_core::plugins;
use gpui::App;

use super::ActionResult;
use crate::activity::{Activity, Level, Notice, ToastAction, ToastSignal};

pub(super) fn finish_schedule(
    workspace: &str,
    repo: &str,
    plugin_id: &str,
    label: &str,
    result: Result<plugins::PluginOutput>,
    cx: &mut App,
) -> bool {
    match result {
        Ok(parsed) => {
            if let Some(n) = parsed.notice {
                crate::activity::notify(notice(n, label), cx);
            }
            if let Some(item) = parsed.inbox
                && let Some(warn) =
                    crate::hooks::route_inbox(workspace, Some(repo), plugin_id, item, cx)
            {
                Activity::global(cx).update(cx, |a, cx| {
                    a.record(Level::Warn, format!("{label}: {warn}"), cx);
                });
            }
            false
        }
        Err(Error::Cancelled) => false,
        Err(error) => {
            Activity::global(cx).update(cx, |a, cx| {
                a.record(Level::Error, format!("{label}: {error}"), cx);
            });
            true
        }
    }
}

pub(super) fn action_output(
    title: String,
    output: plugins::ActionOutput,
    stdout: &[u8],
) -> (ActionResult, Option<plugins::PluginInbox>) {
    let parsed = plugins::parse_output(stdout);
    (
        ActionResult {
            title,
            output,
            stdout: String::from_utf8_lossy(stdout).into_owned(),
            notice: parsed.notice,
            inbox_routed: false,
            inbox_warning: None,
        },
        parsed.inbox,
    )
}

pub(super) fn route_action_inbox(
    workspace: &str,
    repo: Option<&str>,
    plugin_id: &str,
    out: &mut ActionResult,
    inbox: Option<plugins::PluginInbox>,
    cx: &mut App,
) {
    if let Some(item) = inbox {
        out.inbox_routed = true;
        out.inbox_warning = crate::hooks::route_inbox(workspace, repo, plugin_id, item, cx);
    }
}

pub fn notice(n: plugins::PluginNotice, fallback_title: &str) -> Notice {
    let (level, signal) = match n.level {
        plugins::NoticeLevel::Info => (Level::Info, None),
        plugins::NoticeLevel::Warn => (Level::Warn, Some(ToastSignal::Wait)),
        plugins::NoticeLevel::Error => (Level::Error, Some(ToastSignal::Fail)),
    };
    let title = if n.title.trim().is_empty() {
        fallback_title.to_owned()
    } else {
        n.title
    };
    let body = n.body.filter(|b| !b.trim().is_empty());
    let action = n
        .url
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        .map(|u| ("Open".into(), ToastAction::Url(u)));
    Notice {
        level,
        signal,
        title,
        body,
        action,
        ..Notice::default()
    }
}
