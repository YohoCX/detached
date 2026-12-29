use std::collections::BTreeMap;

use detached_core::types::{self, MrAction};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, WeakEntity, Window,
    div, prelude::FluentBuilder,
};
use kernel::calls::ScopeId;
use kernel::ui_state;
use kit::Tone;
use kit::basis::{column, row, small, tiny};
use kit::controls::{AreaState, FieldEvent, button, dot, field, go_on, tip};
use kit::input::Enter;
use kit::markdown::Markdown;
use kit::patterns::{ListRow, list_row};
use kit::theme::colors;
use kit::tokens::{radius, space};

use super::mr_page::MrPage;
use super::now;
use crate::files::{Links, markdown_options};
use crate::util::{ago, first_line};

/// What is typed about one request and not sent yet, by what it is for.
#[derive(Clone)]
pub(super) struct Drafts(String);

impl Drafts {
    pub fn of(scope: &ScopeId, repo: &str, number: u64) -> Self {
        Self(scope.ui_key("forge.words", &[repo, &number.to_string()]))
    }

    fn all(&self, cx: &App) -> BTreeMap<String, String> {
        ui_state::get(&self.0, cx).unwrap_or_default()
    }

    pub fn get(&self, what: &str, cx: &App) -> Option<String> {
        self.all(cx).remove(what)
    }

    pub fn put(&self, what: &str, words: &str, cx: &mut App) {
        let mut all = self.all(cx);
        match words.trim().is_empty() {
            true => _ = all.remove(what),
            false => _ = all.insert(what.into(), words.into()),
        }
        match all.is_empty() {
            true => ui_state::remove(&self.0, cx),
            false => ui_state::set(&self.0, all, cx),
        }
    }

    /// Forgets `words`, which were sent, unless others stand there by now.
    pub fn sent(&self, what: &str, words: &str, cx: &mut App) {
        if self.get(what, cx).is_some_and(|now| now.trim() == words) {
            self.put(what, "", cx);
        }
    }
}

pub(super) fn line_key(path: &str, original: bool, line: usize) -> String {
    let side = if original { "old" } else { "new" };
    format!("{side} {line} {path}")
}

/// An MR thread: its notes, Reply and Resolve. Without a thread, the box for a new comment.
pub struct Thread {
    page: WeakEntity<MrPage>,
    thread: Option<types::Thread>,
    notes: Vec<Entity<Markdown>>,
    /// The open reply or comment box.
    text: Option<(Entity<AreaState>, Subscription)>,
    busy: bool,
    /// Resolved, and shown whole again.
    unfolded: bool,
    /// Under a diff line, where the line needs no `path:line` header.
    zone: bool,
    /// A line comment's draft: what its text becomes.
    start: Option<Box<dyn Fn(String) -> MrAction>>,
    queueable: bool,
    drafts: Drafts,
    /// What the box is for among the drafts.
    key: String,
}

impl Thread {
    pub fn new(
        page: WeakEntity<MrPage>,
        thread: types::Thread,
        zone: bool,
        links: &Links,
        drafts: Drafts,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::empty(page, zone, drafts, format!("reply {}", thread.id));
        this.set(thread, links, cx);
        this
    }

    /// The general comment box: always open, not focused.
    pub fn comment(
        page: WeakEntity<MrPage>,
        drafts: Drafts,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::empty(page, false, drafts, "comment".into());
        this.open(false, window, cx);
        this
    }

    /// A line comment's box, focused; Cancel and Escape drop it from the page.
    pub fn draft(
        page: WeakEntity<MrPage>,
        start: impl Fn(String) -> MrAction + 'static,
        queueable: bool,
        (drafts, key): (Drafts, String),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::empty(page, true, drafts, key);
        this.start = Some(Box::new(start));
        this.queueable = queueable;
        this.open(true, window, cx);
        this
    }

    fn empty(page: WeakEntity<MrPage>, zone: bool, drafts: Drafts, key: String) -> Self {
        Thread {
            page,
            thread: None,
            notes: vec![],
            text: None,
            busy: false,
            unfolded: false,
            zone,
            start: None,
            queueable: false,
            drafts,
            key,
        }
    }

    pub fn thread(&self) -> Option<&types::Thread> {
        self.thread.as_ref()
    }

    /// A reply or a draft, which close; the general box stays.
    fn closes(&self) -> bool {
        self.thread.is_some() || self.start.is_some()
    }

    /// The thread as loaded again; its notes render anew only when they changed.
    pub fn set(&mut self, thread: types::Thread, links: &Links, cx: &mut Context<Self>) {
        if self.thread.as_ref().map(|t| &t.notes) != Some(&thread.notes) {
            let md = |n: &types::Note, cx: &mut Context<Self>| {
                let (body, links) = (n.body.clone(), links.clone());
                let opts = markdown_options(links, cx);
                cx.new(|cx| Markdown::new(body, opts, cx))
            };
            self.notes = thread.notes.iter().map(|n| md(n, cx)).collect();
        }
        self.thread = Some(thread);
        cx.notify();
    }

    fn open(&mut self, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        let saved = self.drafts.get(&self.key, cx);
        let hint = if self.thread.is_some() {
            "Reply"
        } else {
            "Write a comment"
        };
        let text = cx.new(|cx| {
            AreaState::new(window, cx)
                .auto_grow(3, 12)
                .placeholder(hint)
                .default_value(saved.unwrap_or_default())
        });
        if focus {
            go_on(&text, window, cx);
        }
        let typed = cx.subscribe(&text, |this, text, e: &FieldEvent, cx| {
            if matches!(e, FieldEvent::Change) {
                let words = text.read(cx).value();
                this.drafts.put(&this.key, &words, cx);
            }
            cx.notify();
        });
        self.text = Some((text, typed));
        cx.notify();
    }

    fn hide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.text = None;
        if self.start.is_some() {
            self.page.update(cx, |page, cx| page.drop_draft(cx)).ok();
        }
        cx.notify();
        self.focus_page(window, cx);
    }

    fn focus_page(&self, window: &mut Window, cx: &mut App) {
        let page = |page: &mut MrPage, cx: &mut Context<MrPage>| page.focus_list(window, cx);
        self.page.update(cx, page).ok();
    }

    /// Closes a reply or a draft; the general box only empties.
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drafts.put(&self.key, "", cx);
        match &self.text {
            Some((text, _)) if !self.closes() => {
                text.update(cx, |s, cx| s.set_value("", window, cx));
                cx.notify();
            }
            _ => self.hide(window, cx),
        }
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((text, _)) = &self.text else { return };
        let body = text.read(cx).value().trim().to_string();
        if body.is_empty() || self.is_busy(cx) {
            return;
        }
        let a = match (&self.thread, &self.start) {
            (Some(t), _) => MrAction::Reply {
                reply_to: t.reply_to.clone(),
                body: body.clone(),
            },
            (None, Some(start)) => start(body.clone()),
            (None, None) => MrAction::Comment { body: body.clone() },
        };
        self.act(a, Some(body), window, cx);
    }

    fn queue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some((text, _)), Some(start)) = (&self.text, &self.start) else {
            return;
        };
        let body = text.read(cx).value().trim().to_string();
        if body.is_empty() || self.is_busy(cx) {
            return;
        }
        let action = start(body);
        if self
            .page
            .update(cx, |p, cx| p.queue_review_comment(action, cx))
            .unwrap_or(false)
        {
            self.cancel(window, cx);
            self.focus_page(window, cx);
        } else {
            let why = "Your review is on an earlier revision. Submit or discard it first.";
            kernel::activity::say(why, true, cx);
        }
    }

    /// Nothing can be sent while the page changes the request.
    fn is_busy(&self, cx: &App) -> bool {
        let page = self.page.upgrade();
        self.busy || page.is_some_and(|page| page.read(cx).is_busy())
    }

    /// Runs `a` on the page, busy until it has reloaded; the box with the words `sent` closes on
    /// success.
    fn act(
        &mut self,
        a: MrAction,
        sent: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(done) = self.page.update(cx, |p, cx| p.act(a, cx)) else {
            return;
        };
        self.busy = true;
        // The button is grey while it is busy, and would lose the keyboard.
        let text = (self.text.as_ref()).filter(|_| sent.is_some() && self.closes());
        let text = text.map(|(text, _)| text.read(cx).focus_handle(cx));
        if let Some(text) = &text {
            window.focus(text, cx);
        }
        cx.notify();
        let (drafts, key) = (self.drafts.clone(), self.key.clone());
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let done = done.await;
            let sent = sent.filter(|_| done);
            // The box may be gone by now.
            if let Some(sent) = &sent {
                _ = cx.update(|_, cx| drafts.sent(&key, sent, cx));
            }
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                if sent.is_some() {
                    this.cancel(window, cx);
                    if text.is_some_and(|text| text.is_focused(window)) {
                        this.focus_page(window, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn note(&self, k: usize, n: &types::Note) -> impl IntoElement + use<> {
        let time = (n.time > 0).then(|| tiny(ago(n.time, now())).faint());
        column()
            .id(("note", k))
            .test_support()
            .aria_label(n.body.clone())
            .gap(space::XS)
            .child(row().child(small(n.author.clone()).strong()).children(time))
            .child(self.notes[k].clone())
    }

    fn input(&self, text: &Entity<AreaState>, cx: &Context<Self>) -> impl IntoElement + use<> {
        let blank = text.read(cx).value().trim().is_empty();
        let busy = self.is_busy(cx);
        let send = if self.thread.is_some() {
            "Reply"
        } else {
            "Comment"
        };
        let cancel = self.closes().then(|| {
            button(
                "thread.cancel",
                if blank { "Cancel" } else { "Discard draft" },
            )
            .quiet()
            .disabled(busy)
            .on_click(cx.listener(|this, _, window, cx| {
                this.cancel(window, cx);
                this.focus_page(window, cx);
            }))
        });
        let queue = self.queueable.then(|| {
            button("thread.queue", "Add to review")
                .disabled(busy)
                .grey(blank.then_some("Write something first"))
                .on_click(cx.listener(|this, _, window, cx| this.queue(window, cx)))
        });
        column()
            .gap(space::SM)
            .child(field("thread.text", text, "The comment").disabled(self.busy))
            .child(
                row()
                    .justify_end()
                    .gap(space::XS)
                    .children(cancel)
                    .children(queue)
                    .child(
                        button("thread.send", send)
                            .disabled(busy)
                            .grey(blank.then_some("Write something first"))
                            .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
                    ),
            )
    }

    fn buttons(&self, th: &types::Thread, cx: &Context<Self>) -> impl IntoElement + use<> {
        let resolve = MrAction::Resolve {
            thread_id: th.id.clone(),
            resolved: !th.resolved,
        };
        let reply = th.replyable.then(|| {
            let words = match self.drafts.get(&self.key, cx) {
                Some(_) => "Resume reply",
                None => "Reply",
            };
            button("thread.reply", words)
                .quiet()
                .on_click(cx.listener(|this, _, window, cx| this.open(true, window, cx)))
        });
        let resolve = th.resolvable.then(|| {
            button(
                "thread.resolve",
                if th.resolved { "Unresolve" } else { "Resolve" },
            )
            .quiet()
            .disabled(self.is_busy(cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.act(resolve.clone(), None, window, cx);
            }))
        });
        let hide = th.resolved.then(|| {
            button("thread.hide", "Hide")
                .quiet()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.unfolded = false;
                    cx.notify();
                }))
        });
        row()
            .gap(space::XS)
            .ml(-space::MD)
            .children(reply)
            .children(resolve)
            .children(hide)
    }

    /// The one line a resolved thread takes until it is asked for.
    fn folded(&self, th: &types::Thread, cx: &Context<Self>) -> Option<ListRow> {
        if !th.resolved || self.unfolded || self.text.is_some() {
            return None;
        }
        let first = th.notes.first()?;
        let row = list_row("thread.resolved", first_line(&first.body))
            .leading(dot(Tone::Good, "Resolved"))
            .aside(first.author.clone())
            .trailing(tiny("Resolved").faint())
            .on_click(cx.listener(|this, _, _, cx| {
                this.unfolded = true;
                cx.notify();
            }));
        Some(row)
    }
}

/// The file and the line a thread is on, or the file alone.
fn place(p: &types::Position) -> impl IntoElement + use<> {
    let at = match p.line {
        0 => p.path.clone(),
        line => format!("{}:{line}", p.path),
    };
    let outdated = p.outdated.then(|| {
        div()
            .id("thread.outdated")
            .test_support()
            .flex_none()
            .child(tiny("outdated").tone(Tone::Waits))
    });
    row()
        .id("thread.where")
        .test_support()
        .aria_label(at.clone())
        .min_w_0()
        .tooltip(tip(at.clone()))
        .child(tiny(at).dim())
        .children(outdated)
}

impl Render for Thread {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = self.thread.as_ref();
        if let Some(folded) = th.and_then(|th| self.folded(th, cx)) {
            return folded.into_any_element();
        }
        let at = th.and_then(|x| x.position.as_ref()).filter(|_| !self.zone);
        let notes = th.into_iter().flat_map(|x| &x.notes).enumerate();
        let notes: Vec<_> = notes.map(|(k, n)| self.note(k, n)).collect();
        let more = th.is_some_and(|x| x.more).then(|| {
            let url = self
                .page
                .upgrade()
                .and_then(|p| p.read(cx).mr.as_ref().map(|m| m.web_url.clone()))
                .filter(|u| !u.is_empty());
            match url {
                Some(url) => row()
                    .ml(-space::MD)
                    .child(
                        button("thread.more", "More on the web")
                            .quiet()
                            .on_click(move |_, _, cx| crate::util::open_link(&url, cx)),
                    )
                    .into_any_element(),
                None => div()
                    .id("thread.more")
                    .test_support()
                    .aria_label("More on the web")
                    .child(tiny("More on the web").dim())
                    .into_any_element(),
            }
        });
        let can_write = self.page.upgrade().is_some_and(|p| !p.read(cx).read_only);
        let foot = match (&self.text, th.filter(|_| can_write)) {
            (Some((text, _)), _) => Some(self.input(text, cx).into_any_element()),
            (None, Some(x)) if x.replyable || x.resolvable => {
                Some(self.buttons(x, cx).into_any_element())
            }
            _ => None,
        };
        column()
            .gap(space::SM)
            .when(self.zone, |d| {
                d.m(space::XS)
                    .p(space::SM)
                    .rounded(radius::ROW)
                    .bg(colors(cx).pane)
            })
            // Taken before the field, which would add a line for Cmd+Enter first.
            .capture_action(cx.listener(|this, e: &Enter, window, cx| {
                if e.secondary {
                    cx.stop_propagation();
                    this.send(window, cx);
                }
            }))
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" && this.closes() && this.text.is_some() {
                    cx.stop_propagation();
                    this.hide(window, cx);
                }
            }))
            .children(at.map(place))
            .children(notes)
            .children(more)
            .children(foot)
            .into_any_element()
    }
}
