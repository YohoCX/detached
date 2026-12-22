//! A past conversation, read as it was, and the button that goes on with it.

use std::collections::{HashMap, HashSet};

use detached_core::adapters::Provider;
use detached_core::backend::Tool;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ListAlignment,
    ListState, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window,
    div, list, prelude::FluentBuilder, relative,
};
use kernel::blocking;
use kernel::calls::{Earlier, Scope};
use kernel::session::{Item, messages};
use kit::basis::{Icon, code, column, heading, raised, row, small, tiny};
use kit::controls::button;
use kit::markdown::Markdown;
use kit::patterns::{banner, empty};
use kit::theme::Tone;
use kit::tokens::{space, width};

use crate::files::{Links, markdown_options_in};

pub(in crate::sessions) struct Transcript {
    scope: Scope,
    chat: Earlier,
    provider: &'static Provider,
    items: Option<Result<Vec<Item>, String>>,
    texts: HashMap<usize, Entity<Markdown>>,
    /// The tool calls whose input and output are in sight.
    open: HashSet<usize>,
    list: ListState,
}

impl Transcript {
    pub(in crate::sessions) fn new(scope: Scope, chat: Earlier, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            scope,
            provider: crate::chat::provider(&chat.provider),
            chat,
            items: None,
            texts: HashMap::new(),
            open: HashSet::new(),
            list: ListState::new(0, ListAlignment::Top, width::menu()),
        };
        view.load(cx);
        view
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.items = None;
        let chat = self.chat.clone();
        let read = self
            .scope
            .chat_transcript(cx, chat.provider, chat.repo, chat.id);
        kernel::spawn_entity(cx, async move |this, cx| {
            let items = match read.await {
                Ok(updates) => {
                    let folded = cx.update(|cx| blocking::run(cx, move || messages(updates)));
                    let shown = |item: &Item| match item {
                        Item::User(_) | Item::Text(_) | Item::Attached(_) | Item::Tool(_) => true,
                        _ => false,
                    };
                    Ok(folded.await.into_iter().filter(shown).collect::<Vec<_>>())
                }
                Err(e) => Err(e.to_string()),
            };
            _ = this.update(cx, |view, cx| {
                view.list.reset(items.as_ref().map_or(0, Vec::len));
                view.items = Some(items);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn text(&mut self, n: usize, text: &str, cx: &mut Context<Self>) -> Entity<Markdown> {
        let (scope, repo) = (&self.scope, &self.chat.repo);
        let made = self.texts.entry(n).or_insert_with(|| {
            let links = Links::Agent {
                folder: repo.into(),
                rev: None,
            };
            let options = markdown_options_in(scope.clone(), links, true);
            cx.new(|cx| Markdown::new(text.to_owned(), options, cx))
        });
        made.clone()
    }

    fn item(&mut self, n: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(Ok(items)) = &self.items else {
            return div().into_any_element();
        };
        let Some(item) = items.get(n).cloned() else {
            return div().into_any_element();
        };
        let line = |label: String, body: AnyElement| {
            div()
                .id(("archive.message", n))
                .test_support()
                .aria_label(label)
                .w_full()
                .pb(space::LG)
                .child(body)
                .into_any_element()
        };
        match item {
            Item::User(words) => {
                let text = self.text(n, &words, cx);
                let mine = raised(cx).max_w(relative(0.8)).child(text);
                line(words, row().justify_end().child(mine).into_any_element())
            }
            Item::Text(words) => {
                let text = self.text(n, &words, cx);
                line(words, text.into_any_element())
            }
            Item::Attached(chips) => {
                let names = chips.iter().map(|c| c.name.as_str()).collect::<Vec<_>>();
                let names = names.join(", ");
                let words = tiny(names.clone()).dim();
                line(names, row().justify_end().child(words).into_any_element())
            }
            Item::Tool(tool) => {
                let title = crate::chat::tool_title_in(&tool, Some(&self.chat.repo), None)
                    .or_else(|| tool.kind.clone())
                    .unwrap_or_else(|| "Tool".into());
                let body = self.tool(n, &title, &tool, cx);
                line(title, body)
            }
            _ => div().into_any_element(),
        }
    }

    fn tool(&self, n: usize, title: &str, tool: &Tool, cx: &mut Context<Self>) -> AnyElement {
        let open = self.open.contains(&n);
        let input = tool.input.as_ref();
        let input = input.map(|v| v.as_str().map_or_else(|| v.to_string(), String::from));
        let said = [input.unwrap_or_default(), tool.output_text()];
        let shut = said.iter().all(String::is_empty);
        let head = row()
            .id(("archive.tool", n))
            .test_support()
            .aria_label(title.to_owned())
            .child(code(title.to_owned()).dim())
            .when(!shut, |d| {
                d.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.open.remove(&n) {
                            this.open.insert(n);
                        }
                        this.list.remeasure_items(n..n + 1);
                        cx.notify();
                    }))
                    .child(if open { Icon::Down } else { Icon::Chevron })
            });
        let said = said.into_iter().filter(|s| !s.is_empty());
        column()
            .child(head)
            .when(open, |d| {
                d.child(raised(cx).children(said.map(|s| code(s).wraps())))
            })
            .into_any_element()
    }
}

impl Render for Transcript {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let place = column()
            .id("archive.transcript")
            .test_support()
            .aria_label("Past conversation")
            .size_full()
            .min_h_0();
        match &self.items {
            None => place.child(empty("Reading the conversation…")),
            Some(Err(e)) => place.child(
                banner("archive.transcript.error", e.clone())
                    .tone(Tone::Bad)
                    .button(
                        button("archive.transcript.retry", "Retry")
                            .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                    ),
            ),
            Some(Ok(items)) if items.is_empty() => place.child(empty("It has no saved messages.")),
            Some(Ok(_)) => {
                let this = cx.weak_entity();
                let item = move |n, _: &mut Window, cx: &mut App| {
                    this.update(cx, |this, cx| this.item(n, cx))
                        .unwrap_or_else(|_| div().into_any_element())
                };
                place.child(list(self.list.clone(), item).size_full())
            }
        }
    }
}

/// A conversation with its name and the button that goes on with it.
pub(in crate::sessions) struct Past {
    pub(super) chat: Earlier,
    scope: Scope,
    when: Option<i64>,
    transcript: Entity<Transcript>,
}

impl Past {
    /// `when` in seconds.
    pub(in crate::sessions) fn new(
        scope: Scope,
        chat: Earlier,
        when: Option<i64>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            transcript: cx.new(|cx| Transcript::new(scope.clone(), chat.clone(), cx)),
            chat,
            scope,
            when,
        }
    }
}

impl Render for Past {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let agent = self.transcript.read(cx).provider.name;
        let folder = crate::chat::label(&self.chat.repo, cx);
        let about = [
            Some(agent.to_owned()),
            Some(folder),
            self.when.map(crate::util::when),
        ];
        let about: Vec<_> = about
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect();
        let (scope, chat) = (self.scope.clone(), self.chat.clone());
        let title: SharedString = self.chat.title.clone().into();
        let head = row()
            .flex_none()
            .gap(space::LG)
            .child(
                column()
                    .flex_1()
                    .gap(space::XS)
                    .child(heading(title))
                    .child(small(about.join(" · ")).dim()),
            )
            .child(
                button("archive.goOn", "Go on")
                    .tip("Starts a new mission that knows this conversation")
                    .disabled(!self.scope.is_connected())
                    .on_click(move |_, _, cx| {
                        crate::chat::go_on(scope.clone(), chat.clone(), cx);
                    }),
            );
        column()
            .size_full()
            .min_h_0()
            .gap(space::LG)
            .child(head)
            .child(div().flex_1().min_h_0().child(self.transcript.clone()))
    }
}
