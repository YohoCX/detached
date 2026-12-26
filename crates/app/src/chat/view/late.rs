//! The place of a chat of another machine until that machine has it open.

use detached_core::error::Error;
use gpui_kit::{AnyView, App, Context, Entity, IntoElement, Render, Subscription, Task, Window};
use kernel::calls::Scope;
use kernel::chat::{self as model, Chat};
use kernel::workspace::Workspace;
use kit::controls::button;
use kit::patterns::empty;

use crate::chat::open::{projected, show_chat};
use crate::remote;

/// Asks the machine to open the chat, which then takes the place.
pub(in crate::chat) struct Late {
    scope: Scope,
    mission: String,
    repo: String,
    n: u32,
    asking: Option<Task<()>>,
    /// Why the machine did not open it.
    refused: Option<String>,
    /// The machine has answered: the chat stands in another tab, or has ended.
    done: bool,
    _link: Option<Subscription>,
}

impl Late {
    pub fn new(repo: String, n: u32, cx: &mut Context<Self>) -> Self {
        let w = Workspace::get(cx);
        let (scope, mission) = (w.scope().clone(), w.session_id().to_owned());
        let link = remote::host_for(scope.id(), cx).map(|host| {
            cx.observe(&host.remote, |this, _, cx| {
                if !this.scope.is_connected() {
                    this.refused = None;
                } else if this.asking.is_none() && this.refused.is_none() {
                    this.ask(cx);
                }
                cx.notify();
            })
        });
        let mut late = Self {
            scope,
            mission,
            repo,
            n,
            asking: None,
            refused: None,
            done: false,
            _link: link,
        };
        late.ask(cx);
        late
    }

    pub fn has_come(&self, cx: &App) -> bool {
        model::find(self.scope.id(), &self.mission, &self.repo, self.n, cx).is_some()
    }

    fn ask(&mut self, cx: &mut Context<Self>) {
        self.refused = None;
        if !self.scope.is_connected() {
            return;
        }
        let (mission, repo) = (self.mission.clone(), self.repo.clone());
        let opened = self.scope.open_tab(cx, mission, repo, self.n);
        let scope = self.scope.id().clone();
        self.asking = Some(cx.spawn(async move |this, cx| {
            let chat = async {
                let Some(chat) = opened.await? else {
                    return Ok(None);
                };
                let come = cx.update(|cx| projected(scope, chat.id, cx)).await;
                come.map(Some)
                    .ok_or_else(|| Error::Other("It opened the chat, but did not send it".into()))
            };
            let chat = chat.await;
            this.update(cx, |this, cx| {
                this.asking = None;
                match chat {
                    Ok(chat) => this.settle(chat, cx),
                    Err(e) if this.scope.is_connected() => this.refused = Some(e.to_string()),
                    Err(_) => {}
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn settle(&mut self, chat: Option<Entity<Chat>>, cx: &mut Context<Self>) {
        if self.has_come(cx) {
            return;
        }
        // It has ended, or an older machine gave it another tab.
        self.done = true;
        let (scope, mission) = (self.scope.id().clone(), self.mission.clone());
        cx.defer(move |cx| {
            let w = Workspace::get(cx);
            if let Some(chat) =
                chat.filter(|_| *w.scope().id() == scope && w.session_id() == mission)
            {
                show_chat(&chat, cx);
            }
            crate::chat::close_late(cx);
        });
    }
}

pub(in crate::chat) fn is_settled(view: &AnyView, cx: &App) -> bool {
    let late = view.clone().downcast::<Late>();
    late.is_ok_and(|late| late.read(cx).done)
}

impl Render for Late {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let host = remote::host_for(self.scope.id(), cx);
        let name = host.as_ref().map_or("The machine", |host| &host.name);
        if let Some(why) = &self.refused {
            let again = button("chat.late.again", "Try again")
                .on_click(cx.listener(|this, _, _, cx| this.ask(cx)));
            return empty(format!("{name} did not open this chat: {why}"))
                .id("chat.late")
                .button(again);
        }
        let words = match &host {
            Some(host) if !self.scope.is_connected() => format!("{name}. {}", host.link_says()),
            _ => format!("{name} opens this chat…"),
        };
        empty(words).id("chat.late")
    }
}
