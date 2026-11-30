use std::collections::HashSet;

use gpui_kit::{
    AnyWindowHandle, App, AppContext, Bounds, Global, SystemNotification, SystemNotificationAction,
    WindowBounds, WindowKind, WindowOptions, point, size,
};
use kernel::{ui_state, waiting::Waiting};

use super::ask_sheet::{self, AskSheet};
use crate::shell::{desktop_waiting, main_window};
use crate::ui::{overlay::size as popup, space};
use crate::{owner, waiting};

const ENABLED: &str = "waiting.desktopAlerts";
const NOTIFICATION: &str = "needs-you";

#[derive(Default)]
struct Desktop {
    waiting: HashSet<String>,
    window: Option<AnyWindowHandle>,
    #[cfg(target_os = "macos")]
    click_away: Option<mac::ClickAway>,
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
    cx.on_window_closed(|cx, id| {
        if cx
            .global::<Desktop>()
            .window
            .is_some_and(|w| w.window_id() == id)
        {
            dismiss(cx);
        }
    })
    .detach();
    cx.on_system_notification_response(|response, cx| {
        if response.tag.as_str() == NOTIFICATION && desktop_waiting(cx).next().is_some() {
            open_sheet(None, cx);
        }
    });
    refresh(cx);
}

pub(crate) fn dismiss(cx: &mut App) {
    if !cx.has_global::<Desktop>() {
        return;
    }
    let desktop = cx.global_mut::<Desktop>();
    #[cfg(target_os = "macos")]
    drop(desktop.click_away.take());
    if let Some(window) = desktop.window.take() {
        window.update(cx, |_, w, _| w.remove_window()).ok();
    }
    cx.dismiss_system_notification(NOTIFICATION);
}

pub(crate) fn refresh(cx: &mut App) {
    if !cx.has_global::<Desktop>() {
        return;
    }
    let keys: HashSet<_> = desktop_waiting(cx).map(waiting::key).collect();
    let count = keys.len();
    update_badge(count, cx);
    let desktop = cx.global_mut::<Desktop>();
    let added = keys.iter().any(|key| !desktop.waiting.contains(key));
    desktop.waiting = keys;
    if count == 0 || !enabled(cx) {
        dismiss(cx);
        return;
    }
    if main_window(cx).is_none() || crate::shell::main_active(cx) {
        return;
    }
    if cx.global::<Desktop>().window.is_some() {
        return;
    }
    if added && (wayland(cx) || open_hud(cx).is_err()) {
        notify(count, cx);
    }
}

fn wayland(cx: &App) -> bool {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    return cx
        .graphical_environment()
        .is_some_and(|env| env.guess_compositor() == "Wayland");
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        let _ = cx;
        false
    }
}

fn open_hud(cx: &mut App) -> gpui_kit::Result<()> {
    let display = cx.primary_display();
    let bounds = display.as_ref().map(|d| {
        let available = d.visible_bounds();
        let frame = size(popup::HUD_W, popup::HUD_H).min(&available.size);
        let corner = available.top_right();
        WindowBounds::Windowed(Bounds::new(
            point(corner.x - frame.width - space::LG, corner.y + space::LG),
            frame,
        ))
    });
    let options = WindowOptions {
        kind: WindowKind::PopUp,
        focus: false,
        titlebar: None,
        is_resizable: false,
        is_minimizable: false,
        is_movable: false,
        window_bounds: bounds,
        display_id: display.map(|d| d.id()),
        ..WindowOptions::default()
    };
    let window = cx
        .open_window(options, |_, cx| cx.new(|cx| AskSheet::new(None, true, cx)))?
        .into();
    #[cfg(target_os = "macos")]
    {
        let click_away = mac::ClickAway::watch(window, cx);
        cx.global_mut::<Desktop>().click_away = click_away;
    }
    cx.global_mut::<Desktop>().window = Some(window);
    Ok(())
}

fn notify(count: usize, cx: &App) {
    cx.show_system_notification(SystemNotification {
        tag: NOTIFICATION.into(),
        title: "Needs you".into(),
        body: if count == 1 {
            "1 item is waiting in Detached.".into()
        } else {
            format!("{count} items are waiting in Detached.").into()
        },
        actions: vec![SystemNotificationAction {
            id: "open".into(),
            label: "Open Needs you".into(),
        }],
    });
}

pub(super) fn open_sheet(key: Option<String>, cx: &mut App) {
    cx.defer(move |cx| {
        dismiss(cx);
        let shown = owner::show(owner::current_display(), cx);
        cx.spawn(async move |cx| {
            let result = shown.await;
            cx.update(|cx| match result {
                Ok(()) => {
                    if let Some(main) = main_window(cx) {
                        main.update(cx, |_, w, cx| {
                            if crate::shell::waiting_entries(w, cx).next().is_some() {
                                let key = key.filter(|key| {
                                    crate::shell::waiting_entries(w, cx)
                                        .any(|entry| waiting::key(entry) == *key)
                                });
                                ask_sheet::open(key, w, cx);
                            }
                        })
                        .ok();
                    }
                }
                Err(err) => {
                    kernel::activity::Activity::global(cx)
                        .update(cx, |a, cx| a.say(err.to_string(), true, cx));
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

#[cfg(target_os = "macos")]
mod mac {
    use std::ptr::NonNull;

    use gpui_kit::{AnyWindowHandle, App};
    use objc2::{MainThreadMarker, rc::Retained, runtime::AnyObject};
    use objc2_app_kit::{NSEvent, NSEventMask};

    use super::{Desktop, dismiss};

    pub(super) struct ClickAway(Retained<AnyObject>);

    impl ClickAway {
        pub(super) fn watch(window: AnyWindowHandle, cx: &App) -> Option<Self> {
            MainThreadMarker::new()?;
            let cx = cx.to_async();
            let handler = block2::RcBlock::new(move |_: NonNull<NSEvent>| {
                cx.spawn(async move |cx| {
                    cx.update(|cx| {
                        if cx.global::<Desktop>().window == Some(window) {
                            dismiss(cx);
                        }
                    });
                })
                .detach();
            });
            let buttons = NSEventMask::LeftMouseDown
                | NSEventMask::RightMouseDown
                | NSEventMask::OtherMouseDown;
            NSEvent::addGlobalMonitorForEventsMatchingMask_handler(buttons, &handler).map(Self)
        }
    }

    impl Drop for ClickAway {
        fn drop(&mut self) {
            // AppKit returned this monitor on the main thread.
            unsafe { NSEvent::removeMonitor(&self.0) };
        }
    }
}
