//! A small terminal on a page of settings, with the link and the code it prints shown large.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::calls::Machine;
use kit::basis::{body, column, row, small};
use kit::controls::{button, copy};
use kit::theme::colors;
use kit::tokens::{CONSOLE, radius, space};

use super::{Exited, Said, Session};

pub(crate) struct Console {
    session: Entity<Session>,
    said: Said,
}

/// The person is done with it, or its shell has ended.
pub(crate) struct Closed;

impl EventEmitter<Closed> for Console {}

pub(crate) fn console(session: Entity<Session>, cx: &mut App) -> Entity<Console> {
    cx.new(|cx| {
        cx.observe(&session, |this: &mut Console, session, cx| {
            let said = session.read(cx).said();
            if said != this.said {
                this.said = said;
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&session, |_, _, _: &Exited, cx| cx.emit(Closed))
            .detach();
        cx.on_release(|this: &mut Console, cx| {
            this.session.update(cx, |session, cx| session.close(cx));
        })
        .detach();
        Console {
            session,
            said: Said::default(),
        }
    })
}

impl Console {
    pub(crate) fn running(&self, cx: &App) -> bool {
        self.session.read(cx).running()
    }

    pub(crate) fn close(&mut self, cx: &mut Context<Self>) {
        self.session.update(cx, |session, cx| session.close(cx));
    }
}

impl Render for Console {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = |id: &'static str, name: &'static str, text: SharedString| {
            row()
                .id(id)
                .test_support()
                .aria_label(text.clone())
                .child(small(name).dim())
                .child(body(text.clone()).strong())
                .child(copy(
                    "copy",
                    format!("Copy the {}", name.to_lowercase()),
                    text,
                ))
        };
        let away = self.session.read(cx).away();
        let machine = away.map_or(Machine::Local, |scope| scope.id().machine.clone());
        let link = self.said.link.clone().map(|link| {
            let to = link.clone();
            shown("console.link", "Link", link.into()).child(
                button("open", "Open")
                    .on_click(move |_, _, cx| crate::util::open_link_of(&machine, &to, cx)),
            )
        });
        let code = (self.said.code.clone()).map(|c| shown("console.code", "Code", c.into()));
        let terminal = div()
            .id("console")
            .test_support()
            .w_full()
            .h(CONSOLE)
            .p(space::MD)
            .rounded(radius::CARD)
            .overflow_hidden()
            .bg(colors(cx).code)
            .child(self.session.clone());
        let close = button("console.close", "Close")
            .quiet()
            .on_click(cx.listener(|_, _, _, cx| cx.emit(Closed)));
        column()
            .w_full()
            .py(space::SM)
            .when_some(link, ParentElement::child)
            .when_some(code, ParentElement::child)
            .child(terminal)
            .child(row().justify_end().child(close))
    }
}
