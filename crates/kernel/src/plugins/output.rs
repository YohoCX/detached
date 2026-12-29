use std::collections::HashSet;

use detached_core::error::{Error, Result};
use detached_core::plugins;
use gpui::{App, Global};

use super::{ActionResult, ScheduleKey};
use crate::activity::{Activity, Level, Notice, ToastAction, ToastSignal};

/// The schedules whose last run failed.
#[derive(Default)]
struct Failed(HashSet<ScheduleKey>);

impl Global for Failed {}

/// Tells how a run ended; of failures one after another only the first, the log has them all.
pub(super) fn finish_schedule(
    workspace: &str,
    repo: &str,
    key: &ScheduleKey,
    label: &str,
    result: Result<plugins::PluginOutput>,
    cx: &mut App,
) -> bool {
    if !matches!(result, Err(Error::Cancelled)) {
        super::schedules::record_run(key, cx);
    }
    let failed = &mut cx.default_global::<Failed>().0;
    match result {
        Ok(parsed) => {
            failed.remove(key);
            if let Some(told) = parsed.notice {
                crate::activity::notify(notice(told, label), cx);
            }
            if let Some(item) = parsed.inbox
                && let Some(warn) =
                    crate::hooks::route_inbox(workspace, Some(repo), &key.plugin, item, cx)
            {
                Activity::global(cx).update(cx, |a, cx| {
                    a.record(Level::Warn, format!("{label}: {warn}"), cx);
                });
            }
            false
        }
        Err(Error::Cancelled) => false,
        Err(error) => {
            let first = failed.insert(key.clone());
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
    let action = n
        .url
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        .map(|u| ("Open".into(), ToastAction::Url(u)));
    Notice {
        level,
        signal,
        title,
        body: n.body.filter(|b| !b.trim().is_empty()),
        action,
        ..Notice::default()
    }
}
