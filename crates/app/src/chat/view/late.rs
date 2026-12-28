//! The place of a chat of another machine until that machine has it open.

use detached_core::adapters::PROVIDERS;
use detached_core::backend::Past;
use detached_core::error::Error;
use gpui_kit::{
    AnyView, App, AsyncApp, Context, Entity, IntoElement, Render, Subscription, Task, Window,
};
use kernel::calls::{ChatQuery, Earlier, Scope};
use kernel::chat::{self as model, Chat};
use kernel::workspace::Workspace;
use kit::controls::button;
use kit::patterns::empty;

use crate::chat::open::{open_gone_in_archive, projected, show_chat};
use crate::remote;

enum Settled {
    Chat(Entity<Chat>),
    Gone(Earlier),
}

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
        let (scope_call, mission, repo) =
            (self.scope.clone(), self.mission.clone(), self.repo.clone());
        let opened = self.scope.open_tab(cx, mission, repo.clone(), self.n);
        let scope = self.scope.id().clone();
        self.asking = Some(cx.spawn(async move |this, cx| {
            let found = async {
                if let Some(chat) = opened.await? {
                    let come = cx.update(|cx| projected(scope, chat.id, cx)).await;
                    return come.map(|chat| Some(Settled::Chat(chat))).ok_or_else(|| {
                        Error::Other("It opened the chat, but did not send it".into())
                    });
                }
                match cx
                    .update(|cx| scope_call.folders(cx, Some(repo.clone())))
                    .await
                {
                    Ok(_) => return Ok(None),
                    Err(e @ Error::Link(_)) => return Err(e),
                    Err(_) => {}
                }
                Ok(find_gone_past(&scope_call, &repo, cx)
                    .await
                    .map(Settled::Gone))
            };
            let found = found.await;
            this.update(cx, |this, cx| {
                this.asking = None;
                match found {
                    Ok(found) => this.settle(found, cx),
                    Err(e) if this.scope.is_connected() => this.refused = Some(e.to_string()),
                    Err(_) => {}
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn settle(&mut self, found: Option<Settled>, cx: &mut Context<Self>) {
        if self.has_come(cx) {
            return;
        }
        // It has ended, or an older machine gave it another tab.
        self.done = true;
        let (scope, mission) = (self.scope.id().clone(), self.mission.clone());
        cx.defer(move |cx| {
            let same = {
                let w = Workspace::get(cx);
                *w.scope().id() == scope && w.session_id() == mission
            };
            crate::chat::close_late(cx);
            match found.filter(|_| same) {
                Some(Settled::Chat(chat)) => show_chat(&chat, cx),
                Some(Settled::Gone(past)) => open_gone_in_archive(
                    past.repo,
                    model::provider(&past.provider),
                    past.id,
                    Some(past.title),
                    cx,
                ),
                None => {}
            }
        });
    }
}

async fn find_gone_past(scope: &Scope, repo: &str, cx: &mut AsyncApp) -> Option<Earlier> {
    let providers = cx.update(|cx| {
        let shown = model::providers_in(scope.id(), cx);
        if shown.is_empty() {
            PROVIDERS.to_vec()
        } else {
            shown
        }
    });
    let mut best: Option<Past> = None;
    for p in providers {
        let query = ChatQuery::Past {
            provider: p.id.into(),
            repo: repo.to_owned(),
        };
        let list = cx.update(|cx| scope.chat_history(cx, query)).await;
        for chat in list.ok().into_iter().flatten() {
            let better = best
                .as_ref()
                .is_none_or(|b| (chat.archived(), chat.modified) > (b.archived(), b.modified));
            if better {
                best = Some(chat);
            }
        }
    }
    let chat = best?;
    let title = if chat.title.is_empty() {
        "Earlier chat".into()
    } else {
        chat.title
    };
    Some(Earlier {
        provider: chat.provider,
        repo: repo.to_owned(),
        id: chat.id,
        title,
    })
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
