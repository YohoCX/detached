//! What the desktop tells while the window is behind: the Dock badge, a notification, and the
//! window where an ask is answered.

use std::collections::{HashMap, HashSet};

use gpui_kit::{
    App, AppContext, Context, Entity, EntityId, Global, Subscription, SystemNotification,
    SystemNotificationAction, WindowHandle,
};
use kernel::calls::ScopeId;
use kernel::remote::Remote;
use kernel::resource::Interest;
use kernel::waiting::Waiting;
use kernel::workset::tasks::{self, Tasks};
use kernel::workspace::Workspace;

use super::ask_window::{self, AskWindow, is_ask};
use crate::sessions::attention::{self, Attention};
use crate::settings::{Tell, answers_over_apps, tell};
use crate::shell::main_window;
use crate::today::What;
use crate::{chat, owner, pages, today, waiting};

const NOTIFICATION: &str = "needs-you";

struct Desktop {
    waiting: HashSet<String>,
    snapshots: HashMap<ScopeId, (EntityId, u64)>,
    alerts: HashMap<String, String>,
    window: Option<WindowHandle<AskWindow>>,
    /// Of every workspace, so that the count is right for those not opened yet too.
    tasks: HashMap<ScopeId, Interest<Tasks>>,
    _watch: [Subscription; 4],
}

struct GlobalDesktop(Entity<Desktop>);

impl Global for GlobalDesktop {}

impl Desktop {
    fn new(cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        let watch = [
            cx.observe(&Waiting::global(cx), |_, _, cx| cx.defer(refresh)),
            cx.observe_global::<kernel::chat::Chats>(|_, cx| cx.defer(refresh)),
            kernel::council::live::observe_all(cx, |_, cx| cx.defer(refresh)),
            kernel::workspace::observe_all(cx, move |cx| _ = this.update(cx, Self::follow)),
        ];
        let mut desktop = Self {
            waiting: HashSet::new(),
            snapshots: HashMap::new(),
            alerts: HashMap::new(),
            window: None,
            tasks: HashMap::new(),
            _watch: watch,
        };
        desktop.follow(cx);
        desktop
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let scopes = attention::scopes(cx);
        self.tasks.retain(|id, _| scopes.contains(id));
        for id in scopes {
            if self.tasks.contains_key(&id) {
                continue;
            }
            if let Some(scope) = chat::route(&id, cx) {
                let list = tasks::get(cx, scope);
                let list = Interest::observe_view(list, false, |_, cx| cx.defer(refresh), cx);
                self.tasks.insert(id, list);
            }
        }
        cx.defer(refresh);
    }
}

pub(crate) fn start(cx: &mut App) {
    let desktop = cx.new(Desktop::new);
    cx.set_global(GlobalDesktop(desktop));
    refresh(cx);
}

pub(crate) fn notification_response(tag: &str, cx: &mut App) -> bool {
    if tag != NOTIFICATION {
        return false;
    }
    if today::count(cx) > 0 {
        let home = |cx: &mut App| {
            if let Some(main) = main_window(cx) {
                main.update(cx, |_, window, cx| pages::open(pages::TODAY, window, cx))
                    .ok();
            }
        };
        leave_for(None, home, cx);
    }
    true
}

/// Shows the thing `key` where it waits, if it still does.
pub(super) fn open_need(key: String, cx: &mut App) {
    let find = move |cx: &App| today::needs(cx).into_iter().find(|need| need.key == key);
    let scope = find(cx).and_then(|need| need.scope().cloned());
    let open = move |cx: &mut App| {
        if let Some(need) = find(cx) {
            need.open(cx);
        }
    };
    leave_for(scope, open, cx);
}

pub(crate) fn dismiss(cx: &mut App) {
    if cx.has_global::<GlobalDesktop>() {
        cx.dismiss_system_notification(NOTIFICATION);
        close_window(cx);
    }
}

fn close_window(cx: &mut App) {
    let desktop = cx.global::<GlobalDesktop>().0.clone();
    if let Some(window) = desktop.update(cx, |desktop, _| desktop.window.take()) {
        window
            .update(cx, |_, window, _| window.remove_window())
            .ok();
    }
}

/// Whether the ask `key` is in the window: it opens for it, or is open already.
fn in_window(key: &str, cx: &mut App) -> bool {
    let desktop = cx.global::<GlobalDesktop>().0.clone();
    let open = desktop.read(cx).window;
    if open.is_some_and(|window| window.update(cx, |_, _, _| ()).is_ok()) {
        return true;
    }
    let window = ask_window::open(key.to_owned(), cx).ok();
    desktop.update(cx, |desktop, _| desktop.window = window);
    window.is_some()
}

pub(crate) fn refresh(cx: &mut App) {
    let Some(desktop) = cx.try_global::<GlobalDesktop>().map(|d| d.0.clone()) else {
        return;
    };
    let needs = today::needs(cx);
    let keys: HashSet<_> = needs.iter().map(|need| need.key.clone()).collect();
    let count = needs.len();
    let asks = needs.iter().any(is_ask);
    update_badge(count);
    let enabled = tell(cx) != Tell::Never;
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
    let (added, expired) = desktop.update(cx, |desktop, cx| {
        if desktop.waiting != keys {
            // The tasks of another workspace redraw nothing by themselves.
            cx.refresh_windows();
        }
        let known = |scope: &ScopeId| snapshots.get(scope) == desktop.snapshots.get(scope);
        let added: Vec<_> = needs
            .into_iter()
            .filter(|need| !desktop.waiting.contains(&need.key))
            .filter(|need| need.scope().is_none_or(known))
            .collect();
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
    });
    for tag in expired {
        cx.dismiss_system_notification(&tag);
    }
    if count == 0 || !enabled {
        dismiss(cx);
        return;
    }
    let window = answers_over_apps(cx);
    if !asks || !window {
        close_window(cx);
    }
    if crate::shell::main_active(cx) {
        return;
    }
    let mut elsewhere = false;
    for need in added {
        if window && is_ask(&need) && in_window(&need.key, cx) {
            continue;
        }
        let tag = match &need.what {
            What::Entry(entry) => waiting::entry_chat(entry, cx)
                .map(|chat| chat::alert_waiting(&chat, waiting::label(entry, cx).0, cx)),
            What::Stuck(Attention::Failed(chat)) => Some(chat::alert_ended(chat, "failed", cx)),
            What::Stuck(_) => None,
        };
        match tag {
            Some(tag) => desktop.update(cx, |d, _| _ = d.alerts.insert(tag, need.key)),
            None => elsewhere = true,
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
        body: (kit::fmt::count(count, "thing waits", "things wait") + " in Detached.").into(),
        actions: vec![SystemNotificationAction {
            id: "open".into(),
            label: "Open Home".into(),
        }],
    });
}

/// Leaves the window over other apps for that of `scope`, and does `then` there.
fn leave_for(scope: Option<ScopeId>, then: impl FnOnce(&mut App) + 'static, cx: &mut App) {
    cx.defer(move |cx| {
        dismiss(cx);
        come_forward(scope.as_ref(), then, cx);
    });
}

/// Brings the window of `scope` forward, or the one last in front, and does `then` as its work.
pub(crate) fn come_forward(
    scope: Option<&ScopeId>,
    then: impl FnOnce(&mut App) + 'static,
    cx: &mut App,
) {
    let window = scope.and_then(|scope| Workspace::window_of(scope, cx));
    cx.at_window(window, |cx| {
        let shown = owner::show(owner::current_display(), cx);
        kernel::spawn(cx, async move |cx| {
            let shown = shown.await;
            cx.update(|cx| match shown {
                Ok(()) => then(cx),
                Err(e) => kernel::activity::say(e.to_string(), true, cx),
            });
        })
        .detach();
    });
}

#[cfg(target_os = "macos")]
fn update_badge(waiting: usize) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    use objc2_foundation::NSString;

    if let Some(thread) = MainThreadMarker::new() {
        let label = (waiting > 0).then(|| NSString::from_str(&waiting.to_string()));
        NSApplication::sharedApplication(thread)
            .dockTile()
            .setBadgeLabel(label.as_deref());
    }
}

#[cfg(not(target_os = "macos"))]
fn update_badge(_: usize) {}
