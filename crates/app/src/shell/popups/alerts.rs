//! What the desktop tells while the window is behind: the Dock badge and a notification.

use std::collections::{HashMap, HashSet};

use gpui_kit::{App, EntityId, Global, SystemNotification, SystemNotificationAction};
use kernel::calls::ScopeId;
use kernel::remote::Remote;
use kernel::{ui_state, waiting::Waiting};

use crate::shell::main_window;
use crate::{owner, pages, waiting};

const ENABLED: &str = "waiting.desktopAlerts";
const NOTIFICATION: &str = "needs-you";

#[derive(Default)]
struct Desktop {
    waiting: HashSet<String>,
    snapshots: HashMap<ScopeId, (EntityId, u64)>,
    alerts: HashMap<String, String>,
}

impl Global for Desktop {}

pub(crate) fn enabled(cx: &App) -> bool {
    ui_state::get(ENABLED, cx).unwrap_or(true)
}

pub(crate) fn set_enabled(on: bool, cx: &mut App) {
    ui_state::set(ENABLED, on, cx);
    cx.defer(refresh);
}

pub(crate) fn start(cx: &mut App) {
    cx.set_global(Desktop::default());
    cx.observe(&Waiting::global(cx), |_, cx| refresh(cx))
        .detach();
    refresh(cx);
}

pub(crate) fn notification_response(tag: &str, cx: &mut App) -> bool {
    if tag != NOTIFICATION {
        return false;
    }
    if Waiting::get(cx).entries().next().is_some() {
        open_today(cx);
    }
    true
}

pub(crate) fn dismiss(cx: &App) {
    if cx.has_global::<Desktop>() {
        cx.dismiss_system_notification(NOTIFICATION);
    }
}

pub(crate) fn refresh(cx: &mut App) {
    if !cx.has_global::<Desktop>() {
        return;
    }
    let entries: Vec<_> = Waiting::get(cx)
        .entries()
        .map(|entry| (waiting::key(entry), entry.clone()))
        .collect();
    let keys: HashSet<_> = entries.iter().map(|(key, _)| key.clone()).collect();
    let count = entries.len();
    update_badge(count, cx);
    let enabled = enabled(cx);
    let snapshots: HashMap<_, _> = Remote::all(cx)
        .into_iter()
        .map(|remote| {
            let r = remote.read(cx);
            (
                r.scope().id().clone(),
                (remote.entity_id(), r.snapshot_gen()),
            )
        })
        .collect();
    let (added, expired) = {
        let desktop = cx.global_mut::<Desktop>();
        let added = entries
            .into_iter()
            .filter(|(key, entry)| {
                !desktop.waiting.contains(key)
                    && entry
                        .scope
                        .as_ref()
                        .is_none_or(|scope| snapshots.get(scope) == desktop.snapshots.get(scope))
            })
            .collect::<Vec<_>>();
        desktop.snapshots = snapshots;
        desktop.waiting = keys;
        let mut expired = Vec::new();
        desktop.alerts.retain(|tag, key| {
            let keep = enabled && desktop.waiting.contains(key);
            if !keep {
                expired.push(tag.clone());
            }
            keep
        });
        (added, expired)
    };
    for tag in expired {
        cx.dismiss_system_notification(&tag);
    }
    if count == 0 || !enabled {
        dismiss(cx);
        return;
    }
    if crate::shell::main_active(cx) {
        return;
    }
    let mut elsewhere = false;
    for (key, entry) in added {
        if let Some(chat) = waiting::entry_chat(&entry, cx) {
            let (summary, _, _) = waiting::label(&entry, cx);
            let tag = crate::chat::alert_waiting(&chat, summary, cx);
            cx.global_mut::<Desktop>().alerts.insert(tag, key);
        } else {
            elsewhere = true;
        }
    }
    if elsewhere && main_window(cx).is_some() {
        notify(count, cx);
    }
}

fn notify(count: usize, cx: &App) {
    cx.show_system_notification(SystemNotification {
        tag: NOTIFICATION.into(),
        title: "Needs you".into(),
        body: if count == 1 {
            "1 thing waits in Detached.".into()
        } else {
            format!("{count} things wait in Detached.").into()
        },
        actions: vec![SystemNotificationAction {
            id: "open".into(),
            label: "Open Today".into(),
        }],
    });
}

fn open_today(cx: &mut App) {
    cx.defer(|cx| {
        dismiss(cx);
        let shown = owner::show(owner::current_display(), cx);
        kernel::spawn(cx, async move |cx| {
            let result = shown.await;
            cx.update(|cx| match result {
                Ok(()) => {
                    if let Some(main) = main_window(cx) {
                        main.update(cx, |_, w, cx| pages::open(pages::TODAY, w, cx))
                            .ok();
                    }
                }
                Err(err) => {
                    kernel::activity::say(err.to_string(), true, cx);
                }
            });
        })
        .detach();
    });
}

#[cfg(target_os = "macos")]
fn update_badge(waiting: usize, cx: &App) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    use objc2_foundation::NSString;

    if let Some(thread) = MainThreadMarker::new() {
        let count = waiting + crate::chat::unseen_count(cx);
        let label = (count > 0).then(|| NSString::from_str(&count.to_string()));
        NSApplication::sharedApplication(thread)
            .dockTile()
            .setBadgeLabel(label.as_deref());
    }
}

#[cfg(not(target_os = "macos"))]
fn update_badge(_: usize, _: &App) {}
