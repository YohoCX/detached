//! A past conversation, read as it was, and the button that goes on with it.

use std::collections::{HashMap, HashSet};

use detached_core::adapters::Provider;
use detached_core::backend::Tool;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ListAlignment,
    ListState, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window,
    div, list, prelude::FluentBuilder,
};
use kernel::blocking;
use kernel::calls::{Earlier, Scope, ScopeId};
use kernel::resource::{self, Interest, On, Policy};
use kernel::session::{Item, messages};
use kit::basis::{code, column, heading, row, small};
use kit::controls::button;
use kit::markdown::Markdown;
use kit::patterns::{banner, bubble, empty, happened, held, work};
use kit::theme::Tone;
use kit::tokens::{space, width};

use crate::files::{Links, markdown_options_in};

/// The rest of a step's output is not shown.
const OUTPUT_LINES: usize = 40;

#[derive(Clone)]
enum Row {
    Asked(String),
    Happened(SharedString),
    Said(String),
    Attached(String),
    Work(Vec<Tool>),
}

fn rows(items: Vec<Item>) -> Vec<Row> {
    let mut rows = vec![];
    for item in items {
        if let Some(line) = item.own_line() {
            rows.push(Row::Happened(line.into()));
            continue;
        }
        match (item, rows.last_mut()) {
            (Item::Tool(tool), Some(Row::Work(tools))) => tools.push(tool),
            (Item::Tool(tool), _) => rows.push(Row::Work(vec![tool])),
            (Item::User(text), _) => rows.push(Row::Asked(text)),
            (Item::Text(text), _) => rows.push(Row::Said(text)),
            (Item::Note(text), _) => rows.push(Row::Happened(text.into())),
            (Item::Attached(chips), _) => {
                let names: Vec<_> = chips.iter().map(|c| c.name.as_str()).collect();
                rows.push(Row::Attached(names.join(", ")));
            }
            _ => {}
        }
    }
    rows
}

pub(in crate::sessions) struct Transcript {
    scope: Scope,
    chat: Earlier,
    provider: &'static Provider,
    said: Interest<Vec<Row>>,
    texts: HashMap<usize, Entity<Markdown>>,
    /// The runs of work whose steps are in sight.
    open: HashSet<usize>,
    list: ListState,
}

impl Transcript {
    pub(in crate::sessions) fn new(scope: Scope, chat: Earlier, cx: &mut Context<Self>) -> Self {
        let Earlier {
            provider, repo, id, ..
        } = chat.clone();
        let said = resource::named_for_view(
            cx,
            scope.clone(),
            format!("chat.transcript:{provider}:{repo}:{id}"),
            Policy {
                fresh_for: None,
                poll: None,
            },
            vec![On::ChatHistory, On::Turns],
            move |scope, cx| {
                let read = scope.chat_transcript(cx, provider.clone(), repo.clone(), id.clone());
                kernel::spawn_or(
                    cx,
                    || Err(kernel::app_closed()),
                    async move |cx| {
                        let said = read.await?;
                        let rows = cx.update(|cx| blocking::run(cx, || rows(messages(said))));
                        Ok(rows.await)
                    },
                )
            },
        );
        Self {
            said: Interest::observe_view(said, true, Self::changed, cx),
            scope,
            provider: crate::chat::provider(&chat.provider),
            chat,
            texts: HashMap::new(),
            open: HashSet::new(),
            list: ListState::new(0, ListAlignment::Top, width::tag()),
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        let rows = self.said.read(cx).value.as_ref().map_or(0, Vec::len);
        let had = self.list.item_count();
        if rows >= had {
            // It only grows, its last message or run of work too, and the reader stays where they are.
            let last = had.saturating_sub(1);
            self.texts.remove(&last);
            self.list.remeasure_items(last..had);
            self.list.splice(had..had, rows - had);
        } else if rows < had {
            self.list.reset(rows);
            self.texts.clear();
        }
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

    fn row(&mut self, n: usize, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.said.read(cx).value.as_ref();
        let id = ("archive.message", n);
        let row = match rows.and_then(|rows| rows.get(n)).cloned() {
            None => return div().into_any_element(),
            Some(Row::Asked(words)) => {
                let text = self.text(n, &words, cx);
                let mine = bubble(id, words).child(text);
                row().justify_end().child(mine).into_any_element()
            }
            Some(Row::Happened(line)) => happened(id, line).into_any_element(),
            Some(Row::Said(words)) => div()
                .id(id)
                .test_support()
                .aria_label(words.clone())
                .child(self.text(n, &words, cx))
                .into_any_element(),
            Some(Row::Attached(names)) => row()
                .justify_end()
                .child(held(id, names))
                .into_any_element(),
            Some(Row::Work(tools)) => self.work(n, &tools, cx),
        };
        div().w_full().pb(space::LG).child(row).into_any_element()
    }

    fn work(&self, n: usize, tools: &[Tool], cx: &mut Context<Self>) -> AnyElement {
        let open = self.open.contains(&n);
        let steps = kit::fmt::count(tools.len(), "step", "steps");
        let line = work(("archive.work", n), "Worked", steps)
            .open(open)
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.open.remove(&n) {
                    this.open.insert(n);
                }
                this.list.remeasure_items(n..n + 1);
                cx.notify();
            }));
        let step = |(at, tool): (usize, &Tool)| {
            let title = crate::chat::tool_summary_in(tool, Some(&self.chat.repo), None);
            let output = tool.output_text();
            let output = output.lines().take(OUTPUT_LINES).collect::<Vec<_>>();
            column()
                .id(("archive.step", at))
                .test_support()
                .aria_label(title.clone())
                .gap(space::XS)
                .child(small(title).dim())
                .children((!output.is_empty()).then(|| {
                    let output = output.join("\n");
                    code(output).faint().wraps()
                }))
        };
        column()
            .items_start()
            .child(line)
            .when(open, |d| {
                let steps = tools.iter().enumerate().map(step);
                d.child(column().pl(space::XL).children(steps))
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
        let said = self.said.read(cx);
        match (&said.value, &said.error) {
            (None, Some(e)) if !said.loading() => place.child(
                banner("archive.transcript.error", e.clone())
                    .tone(Tone::Bad)
                    .button(
                        button("archive.transcript.retry", "Retry")
                            .on_click(cx.listener(|this, _, _, cx| this.said.refresh(cx))),
                    ),
            ),
            (None, _) => place.child(empty("Reading the conversation…")),
            (Some(rows), _) if rows.is_empty() => place.child(empty("It has no saved messages.")),
            (Some(_), _) => {
                let this = cx.weak_entity();
                let row = move |n, _: &mut Window, cx: &mut App| {
                    this.update(cx, |this, cx| this.row(n, cx))
                        .unwrap_or_else(|_| div().into_any_element())
                };
                place.child(list(self.list.clone(), row).size_full())
            }
        }
    }
}

/// A conversation with its name and the button that goes on with it.
pub(in crate::sessions) struct Past {
    pub(super) chat: Earlier,
    scope: Scope,
    target_workspace: Option<String>,
    starting: bool,
    when: Option<i64>,
    transcript: Entity<Transcript>,
    untitled: bool,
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
            target_workspace: None,
            starting: false,
            when,
            untitled: false,
        }
    }

    /// Starts the new mission in `workspace` on `self.scope`'s machine when not connected yet.
    pub(super) fn in_workspace(mut self, workspace: Option<String>) -> Self {
        self.target_workspace = workspace;
        self
    }

    /// Leaves the title out where it is said above.
    pub(super) fn untitled(mut self, on: bool) -> Self {
        self.untitled = on;
        self
    }

    fn go_on(&mut self, cx: &mut Context<Self>) {
        let Some(ws) = self
            .target_workspace
            .clone()
            .filter(|ws| *ws != self.scope.id().workspace)
        else {
            return crate::chat::go_on(self.scope.clone(), self.chat.clone(), cx);
        };
        if self.scope.id().is_local() {
            return crate::chat::go_on(self.scope.for_workspace(ws), self.chat.clone(), cx);
        }
        if self.starting {
            return kernel::activity::say("A mission is being made", false, cx);
        }
        self.starting = true;
        let ready = crate::repos::ready_workspace(&self.scope, ws, cx);
        let chat = self.chat.clone();
        kernel::spawn_entity(cx, async move |this, cx| {
            let ready = ready.await;
            _ = this.update(cx, |this, cx| {
                this.starting = false;
                match ready {
                    Ok(scope) => crate::chat::go_on(scope, chat, cx),
                    Err(e) => kernel::activity::say(e.to_string(), true, cx),
                }
            });
        })
        .detach();
    }
}

impl Render for Past {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let agent = self.transcript.read(cx).provider.name;
        let label_id = match &self.target_workspace {
            Some(ws) => ScopeId {
                machine: self.scope.id().machine.clone(),
                workspace: ws.clone(),
            },
            None => self.scope.id().clone(),
        };
        let folder = crate::chat::label_in(&label_id, &self.chat.repo, cx);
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
        let title: SharedString = self.chat.title.clone().into();
        let head = row()
            .flex_none()
            .gap(space::LG)
            .child(
                column()
                    .flex_1()
                    .gap(space::XS)
                    .children((!self.untitled).then(|| heading(title)))
                    .child(small(about.join(" · ")).dim()),
            )
            .child(
                button("archive.goOn", "Go on in a new mission")
                    .quiet()
                    .tip("Starts a new mission that knows this conversation")
                    .disabled(!self.scope.is_connected())
                    .on_click(cx.listener(|this, _, _, cx| this.go_on(cx))),
            );
        column()
            .size_full()
            .min_h_0()
            .gap(space::LG)
            .child(head)
            .child(div().flex_1().min_h_0().child(self.transcript.clone()))
    }
}
