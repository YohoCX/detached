//! Action toasts at bottom right on `ui::overlay::toast_stack`: one monochrome primary action
//! each, auto-dismiss except failures, hover pauses countdown; replaces and feeds `Activity::notices`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use detached_core::error::Result;
use detached_core::os;
use gpui_kit::base::{SelectableText, TestSupportExt, TestTextExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, ClickEvent, ClipboardItem, Context, FocusHandle, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, SystemNotification, Task, Window, div, prelude::FluentBuilder, relative,
};
use kernel::activity::{Activity, Level, Notice, NoticeTick, ToastAction, ToastSignal};
use kernel::blocking;

use crate::{actions, dock, sessions, shell};
use ui::key_hints::HintClick;
use ui::overlay::{toast_card, toast_stack};
use ui::theme::{mono, segment};
use ui::{self, Icon, Signal, space, text, theme};

pub struct Notices {
    notified: HashSet<u64>,
    focus: HashMap<u64, (FocusHandle, [Subscription; 2])>,
    _activity: Subscription,
}

impl Notices {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let activity = Activity::global(cx);
        Notices {
            notified: HashSet::new(),
            focus: HashMap::new(),
            _activity: Subscription::join(
                cx.observe(&activity, |_, _, cx| cx.notify()),
                cx.subscribe(&activity, |_, _, _: &NoticeTick, cx| cx.notify()),
            ),
        }
    }

    fn mirror_unfocused(&mut self, notices: &[Notice], window: &Window, cx: &mut Context<Self>) {
        if window.is_window_active() {
            for n in notices {
                self.notified.insert(n.id);
            }
            return;
        }
        for n in notices {
            if !self.notified.insert(n.id) {
                continue;
            }
            if matches!(n.signal, Some(ToastSignal::Ready | ToastSignal::Fail)) {
                cx.show_system_notification(SystemNotification {
                    tag: format!("toast:{}", n.id).into(),
                    title: n.title.clone().into(),
                    body: n.body.clone().unwrap_or_default().into(),
                    actions: vec![],
                });
            }
        }
    }
}

impl Render for Notices {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let activity = Activity::global(cx);
        let notices = activity.read(cx).notices.clone();
        self.mirror_unfocused(&notices, window, cx);
        self.focus
            .retain(|id, _| notices.iter().any(|n| n.id == *id));
        for notice in &notices {
            self.focus.entry(notice.id).or_insert_with(|| {
                let id = notice.id;
                let focus = cx.focus_handle();
                let enter = cx.on_focus_in(&focus, window, move |_, _, cx| {
                    Activity::global(cx)
                        .update(cx, |a, cx| a.set_notice_keyboard_paused(id, true, cx));
                });
                let leave = cx.on_focus_out(&focus, window, move |_, _, _, cx| {
                    Activity::global(cx)
                        .update(cx, |a, cx| a.set_notice_keyboard_paused(id, false, cx));
                });
                (focus, [enter, leave])
            });
        }
        if notices.is_empty() {
            return div().into_any_element();
        }
        let items: Vec<_> = notices
            .into_iter()
            .map(|n| {
                let (remaining, paused) = {
                    let a = activity.read(cx);
                    (a.remaining(n.id), a.is_paused(n.id))
                };
                let focus = &self.focus[&n.id].0;
                toast(n, remaining, paused, focus, window, cx)
            })
            .collect();
        toast_stack(items, window)
    }
}

fn toast_signal(n: &Notice) -> Signal {
    match n.signal {
        Some(ToastSignal::Neutral) => Signal::Neutral,
        Some(ToastSignal::Ready) => Signal::Ready,
        Some(ToastSignal::Wait) => Signal::Wait,
        Some(ToastSignal::Fail) => Signal::Fail,
        None => match n.level {
            Level::Info => Signal::Neutral,
            Level::Warn => Signal::Wait,
            Level::Error => Signal::Fail,
        },
    }
}

fn notice_status(remaining: Option<(u64, u64)>, paused: bool) -> String {
    match remaining {
        None => "Stays until dismissed".to_string(),
        Some((rem, _)) if paused => format!("{}s · Paused", rem.div_ceil(1000)),
        Some((rem, _)) => format!("{}s", rem.div_ceil(1000)),
    }
}

fn toast(
    n: Notice,
    remaining: Option<(u64, u64)>,
    paused: bool,
    focus: &FocusHandle,
    window: &Window,
    cx: &App,
) -> impl IntoElement + use<> {
    let t = theme(cx);
    let id = n.id;
    let signal = toast_signal(&n);
    let dismiss = move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
        Activity::global(cx).update(cx, |a, cx| a.dismiss(id, cx))
    };
    let close = ui::titled(
        ui::icon_button("close", Icon::Close.size(theme::control::SMALL_ICON), cx),
        "Dismiss",
    )
    .test_support()
    .tab_index(0)
    .h(segment::height())
    .min_w(segment::height())
    .on_hint_click(dismiss)
    .into_any_element();

    let body = n.body.clone().map(|b| {
        div()
            .id("body")
            .text_size(text::small())
            .text_color(if n.level == Level::Error {
                t.fg
            } else {
                t.muted
            })
            .child(SelectableText::new("text", b))
    });

    let files = (!n.files.is_empty()).then(|| {
        div()
            .id("files")
            .font_family(mono(cx))
            .text_size(text::label())
            .text_color(t.muted)
            .children(
                n.files
                    .iter()
                    .map(|file| div().py(space::XXS).truncate().child(file.clone())),
            )
    });

    let details = (body.is_some() || files.is_some()).then(|| {
        div()
            .id("toast.body")
            .test_support()
            .flex()
            .flex_1()
            .flex_col()
            .min_h_0()
            .max_h(space::PAGE * 5.)
            .overflow_y_scroll()
            .gap(space::SM)
            .pl(space::LG)
            .children(body)
            .children(files)
    });

    let primary: Option<AnyElement> = if let Some((label, act)) = n.action.clone() {
        Some(
            ui::primary_button("toast.action", label.clone(), cx)
                .test_support()
                .aria_label(label)
                .tab_index(0)
                .h(segment::height())
                .px(space::LG)
                .on_hint_click(move |_, w, cx| {
                    Activity::global(cx).update(cx, |a, cx| a.dismiss(id, cx));
                    run_action(act.clone(), w, cx);
                })
                .into_any_element(),
        )
    } else if let Some(file) = n.open.clone() {
        Some(
            ui::primary_button("open", "Open file", cx)
                .test_support()
                .aria_label("Open file")
                .tab_index(0)
                .h(segment::height())
                .px(space::LG)
                .on_hint_click(move |_, _, cx| {
                    Activity::global(cx).update(cx, |a, cx| a.dismiss(id, cx));
                    open_file(file.clone(), cx);
                })
                .into_any_element(),
        )
    } else if let Some(file) = n.reveal.clone() {
        Some(
            ui::primary_button("reveal", crate::files::REVEAL_LABEL, cx)
                .test_support()
                .aria_label(crate::files::REVEAL_LABEL)
                .tab_index(0)
                .h(segment::height())
                .px(space::LG)
                .on_hint_click(move |_, _, cx| {
                    Activity::global(cx).update(cx, |a, cx| a.dismiss(id, cx));
                    crate::files::reveal_path(file.clone(), cx);
                })
                .into_any_element(),
        )
    } else if n.level == Level::Error {
        let text = [Some(n.title.clone()), n.body.clone()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n");
        Some(
            ui::primary_button("copy", "Copy", cx)
                .test_support()
                .tab_index(0)
                .h(segment::height())
                .px(space::LG)
                .on_hint_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                })
                .into_any_element(),
        )
    } else {
        None
    };

    let status_text = notice_status(remaining, paused);
    let progress = remaining.map(|(rem, total)| {
        let frac = if total == 0 {
            0.0
        } else {
            (rem as f32 / total as f32).clamp(0.0, 1.0)
        };
        div()
            .absolute()
            .left_0()
            .bottom_0()
            .h(space::XXS)
            .w(relative(frac))
            .bg(t.fg.opacity(if paused { 0.45 } else { 0.22 }))
    });

    let has_action = primary.is_some();
    let footer = primary.map(|action| {
        div()
            .flex()
            .flex_none()
            .min_w_0()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .pl(space::LG)
            .pt(space::XXS)
            .child(
                div()
                    .id("toast.status")
                    .test_support()
                    .aria_label(status_text.clone())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(mono(cx))
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(status_text.clone()),
            )
            .child(action)
    });

    let max_h = (window.viewport_size().height - space::XL * 2.).max(space::PAGE * 4.);
    let card = toast_card(("notice", id as usize), signal, n.title, Some(close), cx)
        .max_h(max_h)
        .track_focus(focus)
        .on_hover(move |hovered: &bool, _, cx| {
            Activity::global(cx).update(cx, |a, cx| a.set_paused(id, *hovered, cx));
        })
        .when(!has_action, |c| {
            c.aria_description(status_text).tooltip(move |w, cx| {
                let a = Activity::global(cx).read(cx);
                let tip = SharedString::from(notice_status(a.remaining(id), a.is_paused(id)));
                Tooltip::element(move |_, _| tip.clone().test_text(tip.clone())).build(w, cx)
            })
        })
        .children(details)
        .children(footer)
        .children(progress);

    ui::appear(("notice.in", id as usize), card, 8., ui::motion::FAST)
}

fn run_action(action: ToastAction, window: &mut Window, cx: &mut App) {
    match action {
        ToastAction::Command(cmd) => actions::dispatch(window, cx, &cmd),
        ToastAction::Url(url) => cx.open_url(&url),
        ToastAction::Doc(doc) => {
            shell::enter_session(window, cx);
            dock::open_doc(doc, true, window, cx);
        }
        ToastAction::Session(sid) => {
            sessions::select(&sid, window, cx);
            dock::open_doc(kernel::doc::Doc::SessionOverview, true, window, cx);
        }
        ToastAction::ShowHiddenFile { scope, name } => {
            crate::files::restore_hidden(&scope, name, cx);
        }
        ToastAction::ForwardPort { host, port, open } => {
            crate::remote::ports::start(host, port, port, open, cx);
        }
        ToastAction::RevokeDevice {
            host,
            endpoint,
            name,
        } => {
            use kernel::calls::{Machine, WriteOutcome};
            use kernel::remote::devices::{self, Command};
            use kernel::remote::{LinkState, Remote};

            if host.is_some() && crate::remote::client_id(cx).as_ref() == Some(&endpoint) {
                Activity::global(cx).update(cx, |a, cx| {
                    a.say(
                        "Confirm revoking this device in Settings › Remote",
                        true,
                        cx,
                    );
                });
                return;
            }
            let cmd = Command::Revoke { endpoint };
            let task = match host {
                Some(id) => {
                    let Some(remote) = Remote::all(cx).into_iter().find(|remote| {
                        let r = remote.read(cx);
                        r.state() == &LinkState::Online
                            && matches!(&r.scope().id().machine, Machine::Host(host) if *host == id)
                    }) else {
                        Activity::global(cx)
                            .update(cx, |a, cx| a.say("Host is unavailable", true, cx));
                        return;
                    };
                    let task = remote.read(cx).manage(cmd, cx);
                    cx.spawn(async move |_| match task.await {
                        WriteOutcome::Confirmed(reply) => Ok(reply),
                        WriteOutcome::Refused(err) => Err(err),
                        WriteOutcome::Unknown => Err(detached_core::error::Error::Other(
                            "The host did not confirm the revocation".into(),
                        )),
                    })
                }
                None => devices::local(cx, cmd),
            };
            kernel::spawn(cx, async move |cx| {
                let result = task.await;
                cx.update(|cx| {
                    Activity::global(cx).update(cx, |a, cx| match result {
                        Ok(_) => a.say(format!("Revoked {name}"), false, cx),
                        Err(err) => a.say(err.to_string(), true, cx),
                    });
                });
            })
            .detach();
        }
    }
}

fn open_file(file: PathBuf, cx: &mut App) {
    say_error(blocking::run(cx, move || os::open_path(&file)), cx);
}

fn say_error(opened: Task<Result<()>>, cx: &mut App) {
    kernel::spawn(cx, async move |cx| {
        if let Err(e) = opened.await {
            cx.update(|cx| Activity::global(cx).update(cx, |a, cx| a.say(e.to_string(), true, cx)));
        }
    })
    .detach();
}
