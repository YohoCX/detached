//! What happened, on a small card at the bottom right: it goes by itself except a failure, the
//! pointer over it holds it, and `Activity::notices` feeds it.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use detached_core::links;
use gpui_kit::base::{SelectableText, TestSupportExt};
use gpui_kit::{
    App, ClipboardItem, Context, FocusHandle, Global, InteractiveElement, IntoElement,
    ParentElement, Render, Role, StatefulInteractiveElement, Styled, Subscription,
    SystemNotification, Window, div,
};
use kernel::activity::{Activity, Level, Notice, NoticeTick, ToastAction, ToastSignal};
use kernel::calls::{HistoryEdit, ScopeId};
use kernel::workspace;
use kit::Tone;
use kit::basis::{appear, code};
use kit::controls::{Button, button};
use kit::fmt::took_ms;
use kit::patterns::{more_notices, notice, notices};
use kit::tokens::{space, text};

use crate::{actions, dock, sessions, shell};

/// The last ones, which have their cards.
const SHOWN: usize = 3;

type BringBack = fn(&ScopeId, Option<(String, String)>, HistoryEdit, &mut Window, &mut App);

/// How an ended chat comes back out of History; the chats fill it in.
pub(crate) struct ChatBack(pub BringBack);

impl Global for ChatBack {}

type Open = fn(&str, &mut Window, &mut App);

/// What notices open, by the feature that has it.
#[derive(Default)]
struct Opens(HashMap<&'static str, Open>);

impl Global for Opens {}

pub(crate) fn opens(what: &'static str, open: Open, cx: &mut App) {
    cx.default_global::<Opens>().0.insert(what, open);
}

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
        if window.is_window_active() || shell::main_active(cx) {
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
        let mut shown = activity.read(cx).notices.clone();
        let (open, front) = (workspace::windows(cx), workspace::in_front(cx));
        let here = Some(window.window_handle().window_id());
        shown.retain(|n| match n.window.filter(|id| open.contains(id)) {
            None => front,
            its => its == here,
        });
        self.mirror_unfocused(&shown, window, cx);
        self.focus.retain(|id, _| shown.iter().any(|n| n.id == *id));
        for notice in &shown {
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
        if shown.is_empty() {
            return div().into_any_element();
        }
        let more = shown.len().saturating_sub(SHOWN);
        let cards = shown.into_iter().skip(more).map(|n| {
            let focus = &self.focus[&n.id].0;
            card(n, focus, cx).into_any_element()
        });
        let line = (more > 0).then(|| {
            let dismiss = |_: &mut Window, cx: &mut App| {
                Activity::global(cx).update(cx, |a, cx| a.dismiss_all(cx));
            };
            more_notices(more, dismiss, cx).into_any_element()
        });
        let items: Vec<_> = line.into_iter().chain(cards).collect();
        let spare = ["chat.foot", "mission.foot", "files.foot"];
        let spare = spare.map(|of| kit::basis::anchors::bounds(of, window, cx));
        notices("notices", items, spare.into_iter().flatten(), window).into_any_element()
    }
}

fn tone(n: &Notice) -> Tone {
    match (n.signal, n.level) {
        (Some(ToastSignal::Neutral), _) | (None, Level::Info) => Tone::Dim,
        (Some(ToastSignal::Ready), _) => Tone::Good,
        (Some(ToastSignal::Wait), _) | (None, Level::Warn) => Tone::Waits,
        (Some(ToastSignal::Fail), _) | (None, Level::Error) => Tone::Bad,
    }
}

fn notice_status(remaining: Option<(u64, u64)>, paused: bool) -> String {
    match remaining {
        None => "Stays until dismissed".to_string(),
        Some((rem, _)) if paused => format!("{} · Paused", took_ms(rem)),
        Some((rem, _)) => took_ms(rem),
    }
}

/// The one thing that can be done about it.
fn act(n: &Notice) -> Option<Button> {
    let id = n.id;
    let after = move |act: &dyn Fn(&mut App), cx: &mut App| {
        Activity::global(cx).update(cx, |a, cx| a.dismiss(id, cx));
        act(cx);
    };
    if let Some((label, act)) = n.action.clone() {
        Some(button("notice.act", label).on_click(move |_, w, cx| {
            Activity::global(cx).update(cx, |a, cx| a.dismiss(id, cx));
            run_action(act.clone(), w, cx);
        }))
    } else if let Some(file) = n.open.clone() {
        Some(button("open", "Open file").on_click(move |_, _, cx| {
            after(&|cx| open_file(file.clone(), cx), cx);
        }))
    } else if let Some(file) = n.reveal.clone() {
        let label = crate::files::REVEAL_LABEL;
        Some(button("reveal", label).on_click(move |_, _, cx| {
            after(&|cx| crate::files::reveal_path(file.clone(), cx), cx);
        }))
    } else if n.level == Level::Error {
        let text = [Some(n.title.clone()), n.body.clone()];
        let text = text.into_iter().flatten().collect::<Vec<_>>().join("\n");
        Some(button("copy", "Copy").on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        }))
    } else {
        None
    }
}

fn card(n: Notice, focus: &FocusHandle, cx: &App) -> impl IntoElement + use<> {
    let id = n.id;
    let says = {
        let a = Activity::global(cx).read(cx);
        notice_status(a.remaining(id), a.is_paused(id))
    };
    let (act, tone) = (act(&n), tone(&n));
    let files = n.files.into_iter().map(|file| code(file).dim());
    let card = notice(
        ("notice", id as usize),
        tone,
        n.title,
        says,
        move |_, cx| {
            Activity::global(cx).update(cx, |a, cx| a.dismiss(id, cx));
        },
    )
    .act(act)
    .track(focus)
    .on_hover(move |hovered, _, cx| {
        Activity::global(cx).update(cx, |a, cx| a.set_paused(id, *hovered, cx));
    })
    .children(n.body.map(|b| {
        div()
            .id("body")
            .test_support()
            .role(Role::Label)
            .aria_label(b.clone())
            .text_size(text::tiny())
            .text_color(Tone::Dim.word(cx))
            .child(SelectableText::new("text", b))
    }))
    .children(files);
    let card = div().flex_none().child(card);
    appear(("notice.in", id as usize), card, space::SM)
}

fn run_action(action: ToastAction, window: &mut Window, cx: &mut App) {
    match action {
        ToastAction::Command(cmd) => actions::dispatch(window, cx, &cmd),
        ToastAction::Url(url) => crate::util::open_link(&url, cx),
        ToastAction::Doc(doc) => {
            shell::enter_session(window, cx);
            dock::open_doc(doc, true, window, cx);
        }
        ToastAction::Session(sid) => {
            sessions::select(&sid, window, cx);
            sessions::open_mission(window, cx);
        }
        ToastAction::Open { what, of } => {
            if let Some(open) = cx.global::<Opens>().0.get(what).copied() {
                open(&of, window, cx);
            }
        }
        ToastAction::BringBack { scope, id } => {
            sessions::bring_back(&scope, &id, window, cx);
        }
        ToastAction::BringBackChat { scope, owner, edit } => {
            let back = cx.global::<ChatBack>().0;
            back(&scope, owner, edit, window, cx);
        }
        ToastAction::ShowHiddenFile { scope, name } => {
            crate::files::restore_hidden(&scope, name, cx);
        }
        ToastAction::EditWorkspace { scope, edits } => {
            kernel::calls::edit_workspaces(&scope, edits, cx);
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
                kernel::activity::say(
                    "Take this computer's own access away on the Machines page",
                    true,
                    cx,
                );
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
                        kernel::activity::say("Host is unavailable", true, cx);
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
                cx.update(|cx| match result {
                    Ok(_) => kernel::activity::say(format!("Device revoked: {name}"), false, cx),
                    Err(err) => kernel::activity::say(err.to_string(), true, cx),
                });
            })
            .detach();
        }
    }
}

fn open_file(file: PathBuf, cx: &mut App) {
    crate::util::notice_failure(crate::util::outside(file, links::open_file, cx), cx);
}
