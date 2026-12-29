//! What the desktop tells while no window is in front: the Dock badge, notifications, and the
//! window where an ask is answered.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gpui_kit::{
    AnyWindowHandle, App, AppContext, Context, Entity, EntityId, Global, Subscription,
    SystemNotification, SystemNotificationAction, WindowId,
};
use kernel::activity::{Activity, ToastSignal};
use kernel::calls::ScopeId;
use kernel::remote::Remote;
use kernel::resource::Interest;
use kernel::waiting::Waiting;
use kernel::workset::tasks::{self, Tasks};
use kernel::workspace::Workspace;

use super::ask_window::{self, is_ask};
use crate::sessions::attention::{self, Attention};
use crate::settings::{Tell, answers_over_apps, tell};
use crate::shell::{main_active, main_window};
use crate::today::What;
use crate::{chat, owner, pages, today, waiting, window};

const NOTIFICATION: &str = "needs-you";
const NOTICE: &str = "toast:";
/// Between two windows of the app neither is in front for a moment.
const LEAVES: Duration = Duration::from_millis(300);

struct Desktop {
    waiting: HashSet<String>,
    /// Those of `waiting` that need no telling any more.
    told: HashSet<String>,
    /// The workspaces of other machines that have said what waits there.
    known: HashMap<ScopeId, EntityId>,
    /// The tags the system shows, each with what waits behind it; one of a mere word has nothing.
    alerts: HashMap<String, HashSet<String>>,
    /// The last notice looked at.
    notice: u64,
    window: Option<AnyWindowHandle>,
    /// Of every workspace, so that the count is right for those not opened yet too.
    tasks: HashMap<ScopeId, Interest<Tasks>>,
    _watch: [Subscription; 5],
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
            cx.observe(&Activity::global(cx), |_, _, cx| cx.defer(tell_notices)),
        ];
        let mut desktop = Self {
            waiting: HashSet::new(),
            told: HashSet::new(),
            known: HashMap::new(),
            alerts: HashMap::new(),
            notice: 0,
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
    window::register_ask_window(cx, window_id);
    refresh(cx);
}

pub(crate) fn notification_response(tag: &str, cx: &mut App) -> bool {
    if let Some(id) = tag.strip_prefix(NOTICE) {
        let notices = &Activity::global(cx).read(cx).notices;
        let notice = notices.iter().find(|n| n.id.to_string() == id);
        let window = notice.and_then(|n| n.window);
        forward(window, |_| (), cx);
        return true;
    }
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
            need.open(None, cx);
        }
    };
    leave_for(scope, open, cx);
}

/// Takes back all that was told outside the windows.
pub(crate) fn dismiss(cx: &mut App) {
    let Some(desktop) = desktop(cx) else {
        return;
    };
    let alerts = desktop.update(cx, |desktop, _| std::mem::take(&mut desktop.alerts));
    for tag in alerts.keys() {
        cx.dismiss_system_notification(tag);
    }
    close_window(cx);
}

fn desktop(cx: &App) -> Option<Entity<Desktop>> {
    Some(cx.try_global::<GlobalDesktop>()?.0.clone())
}

pub(crate) fn window_id(cx: &App) -> Option<WindowId> {
    desktop(cx)?.read(cx).window.map(|w| w.window_id())
}

/// Tells it by the system until the person comes back, or until nothing of what `waits` does.
pub(crate) fn show(n: SystemNotification, waits: impl IntoIterator<Item = String>, cx: &mut App) {
    if let Some(desktop) = desktop(cx) {
        desktop.update(cx, |desktop, _| {
            let alert = desktop.alerts.entry(n.tag.to_string()).or_default();
            alert.extend(waits);
        });
    }
    cx.show_system_notification(n);
}

/// Tells of the failures, and of what is done, that are said while no window is in front.
fn tell_notices(cx: &mut App) {
    let Some(desktop) = desktop(cx) else {
        return;
    };
    let notices = &Activity::global(cx).read(cx).notices;
    let last = notices.last().map_or(0, |n| n.id);
    let new: Vec<_> = notices
        .iter()
        .filter(|n| n.id > desktop.read(cx).notice)
        .filter(|n| match n.signal {
            Some(ToastSignal::Fail) => tell(cx) != Tell::Never,
            Some(ToastSignal::Ready) => tell(cx) == Tell::Done,
            _ => false,
        })
        .map(|n| SystemNotification {
            tag: format!("{NOTICE}{}", n.id).into(),
            title: n.title.clone().into(),
            body: n.body.clone().unwrap_or_default().into(),
            actions: vec![],
        })
        .collect();
    let there: HashSet<_> = notices
        .iter()
        .map(|n| format!("{NOTICE}{}", n.id))
        .collect();
    let gone = desktop.update(cx, |desktop, _| {
        desktop.notice = desktop.notice.max(last);
        let gone = |tag: &str| tag.starts_with(NOTICE) && !there.contains(tag);
        let alerts = desktop.alerts.extract_if(|tag, _| gone(tag));
        alerts.map(|(tag, _)| tag).collect::<Vec<_>>()
    });
    for tag in gone {
        cx.dismiss_system_notification(&tag);
    }
    if !new.is_empty() && !main_active(cx) {
        for n in new {
            show(n, None, cx);
        }
    }
}

/// The person came to a window of the app.
pub(crate) fn came(cx: &mut App) {
    today::activated(true, cx);
    Activity::global(cx).update(cx, |a, _| a.set_away(false));
    cx.defer(dismiss);
}

/// A window went behind or closed: the person has left, unless another one is in front by then.
pub(crate) fn left(cx: &mut App) {
    kernel::spawn(cx, async move |cx| {
        cx.background_executor().timer(LEAVES).await;
        cx.update(|cx| {
            if !main_active(cx) {
                today::activated(false, cx);
                Activity::global(cx).update(cx, |a, _| a.set_away(true));
                refresh(cx);
            }
        });
    })
    .detach();
}

fn close_window(cx: &mut App) {
    let window = desktop(cx).and_then(|d| d.update(cx, |desktop, _| desktop.window.take()));
    if let Some(window) = window {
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

/// Compares what waits with what was told, and tells the rest when no window is in front.
pub(crate) fn refresh(cx: &mut App) {
    let Some(desktop) = desktop(cx) else {
        return;
    };
    let needs = today::needs(cx);
    let keys: HashSet<_> = needs.iter().map(|need| need.key.clone()).collect();
    let count = needs.len();
    let asks = needs.iter().any(is_ask);
    update_badge(count);
    let enabled = tell(cx) != Tell::Never;
    let away = !main_active(cx);
    let known: HashMap<_, _> = Remote::all(cx)
        .into_iter()
        .filter(|remote| remote.read(cx).snapshot_gen() > 0)
        .map(|remote| (remote.read(cx).scope().id().clone(), remote.entity_id()))
        .collect();
    let (added, expired) = desktop.update(cx, |desktop, cx| {
        if desktop.waiting != keys {
            // The tasks of another workspace redraw nothing by themselves.
            cx.refresh_windows();
        }
        desktop.told.retain(|key| keys.contains(key));
        let new = |scope: &ScopeId| known.get(scope) != desktop.known.get(scope);
        let mut added = vec![];
        for need in needs {
            // An ask seen in a window is still told once the person leaves it.
            let seen = !away && !is_ask(&need);
            let silent = !enabled || seen || need.scope().is_some_and(new);
            if !silent && !away || !desktop.told.insert(need.key.clone()) {
                continue;
            }
            if !silent {
                added.push(need);
            }
        }
        desktop.known = known;
        desktop.waiting = keys;
        let waits = |key: &String| enabled && desktop.waiting.contains(key);
        let expired = desktop
            .alerts
            .extract_if(|_, of| !of.is_empty() && !of.iter().any(waits));
        (added, expired.map(|(tag, _)| tag).collect::<Vec<_>>())
    });
    for tag in expired {
        cx.dismiss_system_notification(&tag);
    }
    let window = enabled && answers_over_apps(cx);
    if !asks || !window {
        close_window(cx);
    }
    let mut elsewhere = vec![];
    for need in added {
        if window && is_ask(&need) && in_window(&need.key, cx) {
            continue;
        }
        let chat = match &need.what {
            What::Entry(entry) => waiting::entry_chat(entry, cx),
            What::Stuck(Attention::Failed(chat)) => {
                chat::alert_ended(chat, "failed", Some(need.key), cx);
                continue;
            }
            What::Stuck(_) => None,
        };
        match (chat, &need.what) {
            (Some(chat), What::Entry(entry)) => {
                let says = waiting::label(entry, cx).0;
                chat::alert_waiting(&chat, says, need.key, cx);
            }
            _ => elsewhere.push(need.key),
        }
    }
    if !elsewhere.is_empty() {
        notify(count, elsewhere, cx);
    }
}

fn notify(count: usize, waits: Vec<String>, cx: &mut App) {
    let n = SystemNotification {
        tag: NOTIFICATION.into(),
        title: "Needs you".into(),
        body: (kit::fmt::count(count, "thing waits", "things wait") + " in Detached.").into(),
        actions: vec![SystemNotificationAction {
            id: "open".into(),
            label: "Open Home".into(),
        }],
    };
    show(n, waits, cx);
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
    let then = |cx: &mut App| {
        crate::settings::close(cx);
        then(cx);
    };
    forward(scope.and_then(|s| Workspace::window_of(s, cx)), then, cx);
}

fn forward(window: Option<WindowId>, then: impl FnOnce(&mut App) + 'static, cx: &mut App) {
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
