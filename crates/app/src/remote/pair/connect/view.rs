use std::time::Instant;

use gpui_kit::{
    AnyElement, App, Context, Entity, Focusable, IntoElement, ParentElement, Render, Styled, Window,
};
use kernel::remote::Remote;
use kit::Tone;
use kit::basis::{Icon, code, column, row, small, spinner};
use kit::controls::{Button, button, copy, field};
use kit::patterns::{list_row, said, setting, settings};
use kit::tokens::space;

use super::super::super::{live_path, switch_to_host, work_on};
use super::super::{Invitation, countdown, sheet_page, words_shown};
use super::{After, ConnectSheet, ConnectStep, Failure, WaitStatus, Way};
use crate::window;

const PAIR: &str = "detached-cli pair";

impl Render for ConnectSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = cx.background_executor().now();
        let (body, acts): (AnyElement, Vec<Button>) = match &self.step {
            ConnectStep::Choose => (choices(cx).into_any_element(), vec![]),
            ConnectStep::Paste(way) => self.paste(*way, cx),
            ConnectStep::Waiting {
                invitation,
                deadline,
                status,
                ..
            } => self.waiting(invitation, *deadline, status, now, cx),
            ConnectStep::Connected {
                invitation, remote, ..
            } => connected(invitation, remote, cx),
        };
        let (title, sub) = self.head();
        let sheet = sheet_page(
            "remote.connect.sheet",
            title,
            small(sub).dim().wraps(),
            body,
            acts,
        );
        match self.step {
            ConnectStep::Paste(_) => sheet.first(&self.code_input.focus_handle(cx)),
            _ => sheet,
        }
    }
}

fn choices(cx: &Context<ConnectSheet>) -> impl IntoElement + use<> {
    let paste = |way| cx.listener(move |this, _, window, cx| this.choose(way, window, cx));
    column()
        .child(
            list_row("remote.connect.computer", "A computer with Detached open")
                .leading(Icon::Machine)
                .under("It shows a code, you paste it here")
                .on_click(paste(Way::Computer)),
        )
        .child(
            list_row("remote.connect.server", "A server without a screen")
                .leading(Icon::Server)
                .under("A command in its terminal shows the code")
                .on_click(paste(Way::Server)),
        )
        .child(
            list_row("remote.connect.toMe", "Let one connect to this computer")
                .leading(Icon::Share)
                .under("This computer shows a code, for five minutes")
                .on_click(|_, window, cx| super::super::super::open_invite(window, cx)),
        )
}

impl ConnectSheet {
    fn paste(&self, way: Way, cx: &Context<Self>) -> (AnyElement, Vec<Button>) {
        let command = (way == Way::Server).then(|| {
            column()
                .gap(space::XS)
                .child(row().child(code(PAIR)).child(copy(
                    "remote.connect.command",
                    "Copy the command",
                    PAIR,
                )))
                .child(
                    small("For macOS and Linux. On Windows, open Detached there and use Machines.")
                        .dim()
                        .wraps(),
                )
        });
        let [no_code, no_name] = self.faults.clone();
        let body = column()
            .gap(space::LG)
            .children(command)
            .child(
                column()
                    .child(field("remote.connect.code", &self.code_input, "Code"))
                    .children(no_code.map(|e| said("remote.connect.error", e, Tone::Bad))),
            )
            .child(
                setting("remote.connect.name.row", "Name of this computer")
                    .about("How the other one will call it")
                    .under(field("remote.connect.name", &self.name_input, "Name").fault(no_name)),
            );
        let acts = vec![
            button("remote.connect.back", "Back")
                .quiet()
                .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
            button("remote.connect.continue", "Continue")
                .main()
                .grey(
                    self.code_input
                        .read(cx)
                        .value()
                        .trim()
                        .is_empty()
                        .then_some("Paste the code first"),
                )
                .on_click(cx.listener(|this, _, _, cx| this.decode_and_continue(cx))),
        ];
        (body.into_any_element(), acts)
    }

    fn waiting(
        &self,
        invitation: &Invitation,
        deadline: Option<Instant>,
        status: &WaitStatus,
        now: Instant,
        cx: &Context<Self>,
    ) -> (AnyElement, Vec<Button>) {
        let name = &invitation.name;
        let left = deadline.map(|d| {
            let left = countdown(d.saturating_duration_since(now));
            said("remote.connect.expiry", left, Tone::Dim)
        });
        let busy = |line: String| {
            row()
                .child(spinner(Tone::Runs.color(cx)))
                .child(small(line))
        };
        let cancel = button("remote.connect.cancel", "Cancel")
            .quiet()
            .on_click(cx.listener(|this, _, _, cx| this.back(cx)));
        let body = column().gap(space::LG);
        match status {
            WaitStatus::Knocking => {
                let body = body.child(busy(format!("Reaching {name}"))).children(left);
                (body.into_any_element(), vec![cancel])
            }
            WaitStatus::Words { words, say } => {
                let body = body
                    .child(words_shown("remote.connect.words", words, cx))
                    .child(
                        small(match say {
                            Some(_) => format!("{name} shows four words too. All four the same?"),
                            None => format!("Waiting for the same answer on {name}"),
                        })
                        .wraps(),
                    )
                    .children(left);
                let say = |id: &'static str, label: &'static str, same: bool| {
                    button(id, label).on_click(cx.listener(move |this, _, _, cx| {
                        this.say(same, cx);
                    }))
                };
                let acts = match status {
                    WaitStatus::Words { say: Some(_), .. } => vec![
                        say("remote.connect.differ", "They differ", false),
                        say("remote.connect.same", "Same words", true).main(),
                    ],
                    _ => vec![cancel],
                };
                (body.into_any_element(), acts)
            }
            WaitStatus::OwnWords(words) => {
                let line = format!("{name} shows these words too. Answer there.");
                let body = body
                    .child(words_shown("remote.connect.words", words, cx))
                    .child(small(line).wraps())
                    .children(left);
                (body.into_any_element(), vec![cancel])
            }
            WaitStatus::Syncing => (
                body.child(busy(format!("Opening {name}")))
                    .into_any_element(),
                vec![cancel],
            ),
            WaitStatus::Failed(failure) => self.failed(failure, cx),
        }
    }

    fn failed(&self, failure: &Failure, cx: &Context<Self>) -> (AnyElement, Vec<Button>) {
        let tone = match failure.after {
            After::Done => Tone::Waits,
            _ => Tone::Bad,
        };
        let body = column()
            .child(said("remote.connect.error", failure.what, tone))
            .child(small(failure.check.clone()).wraps());
        let retry = |id: &'static str, label: &'static str, same: bool| {
            button(id, label).on_click(cx.listener(move |this, _, window, cx| {
                this.retry(same, window, cx);
            }))
        };
        let acts = match failure.after {
            After::Retry => vec![
                retry("remote.connect.newInvite", "Another code", false),
                retry("remote.connect.again", "Try again", true).main(),
            ],
            After::Another => vec![retry("remote.connect.newInvite", "Another code", false).main()],
            After::Done => vec![
                button("remote.connect.done", "Done")
                    .main()
                    .on_click(|_, window, cx| window::sink(window, cx)),
            ],
        };
        (body.into_any_element(), acts)
    }
}

fn connected(
    invitation: &Invitation,
    remote: &Entity<Remote>,
    cx: &App,
) -> (AnyElement, Vec<Button>) {
    let name = &invitation.name;
    let scope = remote.read(cx).scope().id().clone();
    let path = live_path(&invitation.host, cx).map_or("Connected".into(), |p| p.line());
    let body = settings()
        .child(
            setting("remote.connect.path", "Path")
                .says("remote.connect.route", path),
        )
        .child(
            setting("remote.connect.there", format!("On {name}"))
                .says("remote.connect.synced", work_on(&scope, true, cx)),
        )
        .child(
            setting("remote.connect.mine", "This computer can")
                .about(format!("Work in {name}: repositories, missions, terminals and settings. Agents may work there too.")),
        )
        .child(
            setting("remote.connect.theirs", format!("{name} can"))
                .about("Nothing here, until you let it connect to this computer"),
        );
    let to = remote.clone();
    let acts = vec![
        button("remote.connect.close", "Done").on_click(|_, window, cx| window::sink(window, cx)),
        button("remote.connect.open", format!("Open {name}"))
            .main()
            .on_click(move |_, window, cx| {
                switch_to_host(to.clone(), cx);
                window::sink(window, cx);
            }),
    ];
    (body.into_any_element(), acts)
}
