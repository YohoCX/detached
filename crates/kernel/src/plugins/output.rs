use std::collections::HashSet;

use detached_core::error::{Error, Result};
use detached_core::plugins;
use gpui::{App, Global};

use super::ActionResult;
use crate::activity::{Activity, Level, Notice, ToastAction};

/// The schedules whose last run failed, by their workspace and name.
#[derive(Default)]
struct Failed(HashSet<(String, String)>);

impl Global for Failed {}

/// Tells how a run ended; of failures one after another only the first, the log has them all.
pub(super) fn finish_schedule(
    workspace: &str,
    repo: &str,
    plugin_id: &str,
    label: &str,
    result: Result<plugins::PluginOutput>,
    cx: &mut App,
) -> bool {
    let failed = &mut cx.default_global::<Failed>().0;
    let key = (workspace.to_owned(), label.to_owned());
    match result {
        Ok(parsed) => {
            failed.remove(&key);
            if let Some(notice) = parsed.notice {
                crate::activity::notify(plugin_notice(notice, label), cx);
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
            let first = failed.insert(key);
            let text = format!("{label}: {error}");
            match first {
                true => crate::activity::say(text, true, cx),
                false => {
                    let log = Activity::global(cx);
                    log.update(cx, |a, cx| a.record(Level::Error, text, cx));
                }
            }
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

fn plugin_notice(n: plugins::PluginNotice, fallback_title: &str) -> Notice {
    let level = match n.level {
        plugins::NoticeLevel::Info => Level::Info,
        plugins::NoticeLevel::Warn => Level::Warn,
        plugins::NoticeLevel::Error => Level::Error,
    };
    let title = if n.title.trim().is_empty() {
        fallback_title.to_owned()
    } else {
        n.title
    };
    let action = n
        .url
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        .map(|u| ("Open".into(), ToastAction::Url(u)));
    Notice {
        level,
        title,
        body: n.body.filter(|b| !b.is_empty()),
        action,
        ..Notice::default()
    }
}
