//! A sheet that asks before what cannot be brought back.

use std::cell::Cell;
use std::rc::Rc;

use futures::channel::oneshot;
use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, FocusHandle, IntoElement, ParentElement,
    Render, SharedString, Window, prelude::FluentBuilder,
};
use kit::Tone;
use kit::controls::button;
use kit::patterns::{said, sheet};

use super::{float, float_over, sink, sink_over};

type Act = Box<dyn Fn(&mut Window, &mut App)>;
type Below = Box<dyn Fn(&mut Window, &mut App) -> AnyElement>;

pub(crate) struct Confirm {
    id: &'static str,
    title: SharedString,
    says: SharedString,
    below: Option<Below>,
    cancel: Act,
    go: (SharedString, Act),
    main: Option<(SharedString, Act)>,
    over: bool,
}

/// `title` names the thing; `go` names its button and is what it does; the sheet is gone by then.
pub(crate) fn confirm(
    id: &'static str,
    title: impl Into<SharedString>,
    says: impl Into<SharedString>,
    go: (
        impl Into<SharedString>,
        impl Fn(&mut Window, &mut App) + 'static,
    ),
) -> Confirm {
    Confirm {
        id,
        title: title.into(),
        says: says.into(),
        below: None,
        cancel: Box::new(|_, _| ()),
        go: (go.0.into(), Box::new(go.1)),
        main: None,
        over: false,
    }
}

impl Confirm {
    /// Under its words.
    pub(crate) fn below(
        mut self,
        f: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.below = Some(Box::new(f));
        self
    }

    /// Where Cancel, Esc and a click beside it go.
    pub(crate) fn on_cancel(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.cancel = Box::new(f);
        self
    }

    pub(crate) fn show(self, window: &mut Window, cx: &mut App) {
        let (id, over) = (self.id, self.over);
        let view = cx.new(|cx| Asked {
            asks: self,
            cancel: cx.focus_handle(),
        });
        match over {
            true => float_over(view, window, cx),
            false => float(id, view, window, cx),
        }
    }

    /// Like `show`, over the sheet that asks, which stays.
    pub(crate) fn show_over(mut self, window: &mut Window, cx: &mut App) {
        self.over = true;
        self.show(window, cx);
    }

    /// Asks for a task that waits: `Ok` is a yes, a closed sheet is an error.
    pub(crate) fn answer(mut self, window: &mut Window, cx: &mut App) -> oneshot::Receiver<bool> {
        let (yes, answer) = oneshot::channel();
        let yes = Cell::new(Some(yes));
        self.go.1 = Box::new(move |_, _| {
            if let Some(yes) = yes.take() {
                let _ = yes.send(false);
            }
        });
        self.show(window, cx);
        answer
    }

    /// Like `answer`, with a bright button beside it that loses nothing: `Ok(true)` is that one.
    pub(crate) fn choose(
        mut self,
        main: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut App,
    ) -> oneshot::Receiver<bool> {
        let (chosen, answer) = oneshot::channel();
        let chosen = Rc::new(Cell::new(Some(chosen)));
        let send = |main: bool| -> Act {
            let chosen = chosen.clone();
            Box::new(move |_, _| {
                if let Some(chosen) = chosen.take() {
                    let _ = chosen.send(main);
                }
            })
        };
        self.go.1 = send(false);
        self.main = Some((main.into(), send(true)));
        self.show(window, cx);
        answer
    }

    fn id(&self, part: &str) -> ElementId {
        ElementId::Name(format!("{}.{part}", self.id).into())
    }
}

struct Asked {
    asks: Confirm,
    cancel: FocusHandle,
}

impl Asked {
    fn close(&self, window: &mut Window, cx: &mut App) {
        match self.asks.over {
            true => sink_over(window, cx),
            false => sink(window, cx),
        }
    }
}

impl Render for Asked {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let asks = &self.asks;
        let below = asks.below.as_ref().map(|f| f(window, cx));
        let this = cx.entity();
        let cancel = move |window: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| {
                this.close(window, cx);
                (this.asks.cancel)(window, cx);
            });
        };
        let close = cancel.clone();
        sheet(asks.id, asks.title.clone(), close)
            .first(&self.cancel)
            .when(!asks.says.is_empty(), |s| {
                s.child(said(asks.id("says"), asks.says.clone(), Tone::Dim))
            })
            .when_some(below, |s, below| s.child(below))
            .act(
                button(asks.id("cancel"), "Cancel")
                    .track(&self.cancel)
                    .on_click(move |_, w, cx| cancel(w, cx)),
            )
            .act(
                button(asks.id("go"), asks.go.0.clone())
                    .bad()
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.close(w, cx);
                        (this.asks.go.1)(w, cx);
                    })),
            )
            .when_some(asks.main.as_ref(), |s, (label, _)| {
                s.act(
                    button(asks.id("main"), label.clone())
                        .main()
                        .on_click(cx.listener(|this, _, w, cx| {
                            this.close(w, cx);
                            if let Some((_, act)) = &this.asks.main {
                                act(w, cx);
                            }
                        })),
                )
            })
    }
}
