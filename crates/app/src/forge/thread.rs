use detached_core::types::{self, MrAction};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{Enter, InputEvent, Textarea, TextareaState};
use gpui_kit::{
    AppContext, ClickEvent, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, Role, StatefulInteractiveElement, Styled, Subscription,
    WeakEntity, Window, div, prelude::FluentBuilder,
};

use super::mr_page::MrPage;
use super::now;
use crate::files::{Links, markdown_options};
use crate::util::ago;
use render::Markdown;
use ui::key_hints::HintClick;
use ui::page::button;
use ui::{self, radius, space, text, theme};

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum DraftKey {
    Reply(String),
    Line {
        path: String,
        head: String,
        original: bool,
        line: u32,
    },
}

/// An MR thread: its notes, Reply and Resolve. Without a thread, the box for a new comment.
pub struct Thread {
    page: WeakEntity<MrPage>,
    thread: Option<types::Thread>,
    notes: Vec<Entity<Markdown>>,
    /// The open reply or comment box.
    text: Option<(Entity<TextareaState>, Subscription)>,
    busy: bool,
    /// Under a diff line, where the line needs no `path:line` header.
    zone: bool,
    /// A line comment's draft: what its text becomes.
    start: Option<Box<dyn Fn(String) -> MrAction>>,
    queueable: bool,
    line_draft: Option<DraftKey>,
}

impl Thread {
    pub fn new(
        page: WeakEntity<MrPage>,
        thread: types::Thread,
        zone: bool,
        links: &Links,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::empty(page, zone);
        this.set(thread, links, cx);
        this
    }

    /// The general comment box: always open, not focused.
    pub fn comment(page: WeakEntity<MrPage>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::empty(page, false);
        this.open(false, window, cx);
        this
    }

    /// A line comment's box, focused; Cancel and Escape drop it from the page.
    pub fn draft(
        page: WeakEntity<MrPage>,
        start: impl Fn(String) -> MrAction + 'static,
        queueable: bool,
        key: DraftKey,
        saved: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::empty(page, true);
        this.start = Some(Box::new(start));
        this.queueable = queueable;
        this.line_draft = Some(key);
        this.open_with(saved, true, window, cx);
        this
    }

    fn empty(page: WeakEntity<MrPage>, zone: bool) -> Self {
        Thread {
            page,
            thread: None,
            notes: vec![],
            text: None,
            busy: false,
            zone,
            start: None,
            queueable: false,
            line_draft: None,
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
                let opts = markdown_options(links, true, cx);
                cx.new(|cx| Markdown::new(body, opts, cx))
            };
            self.notes = thread.notes.iter().map(|n| md(n, cx)).collect();
        }
        self.thread = Some(thread);
        cx.notify();
    }

    fn draft_key(&self) -> Option<DraftKey> {
        self.line_draft.clone().or_else(|| {
            self.thread
                .as_ref()
                .map(|thread| DraftKey::Reply(thread.id.clone()))
        })
    }

    fn saved_draft(&self, cx: &gpui_kit::App) -> Option<String> {
        let key = self.draft_key()?;
        self.page
            .upgrade()?
            .read(cx)
            .discussion_drafts
            .get(&key)
            .cloned()
    }

    fn open(&mut self, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        let saved = self.saved_draft(cx);
        self.open_with(saved, focus, window, cx);
    }

    fn open_with(
        &mut self,
        saved: Option<String>,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let hint = if self.thread.is_some() {
            "Reply"
        } else {
            "Write a comment"
        };
        let text = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(3)
                .placeholder(hint)
                .default_value(saved.unwrap_or_default())
        });
        if focus {
            text.update(cx, |s, cx| s.focus(window, cx));
        }
        let typed = cx.subscribe(&text, |_, _, _: &InputEvent, cx| cx.notify());
        self.text = Some((text, typed));
        cx.notify();
    }

    fn hide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let draft = self.draft_key().zip(
            self.text
                .as_ref()
                .map(|(text, _)| text.read(cx).value().to_string()),
        );
        if let Some((key, text)) = draft.filter(|(_, text)| !text.trim().is_empty()) {
            self.text = None;
            self.page
                .update(cx, |page, cx| {
                    page.discussion_drafts.insert(key, text);
                    if self.start.is_some() {
                        page.drop_draft(cx);
                    }
                    cx.notify();
                })
                .ok();
            kernel::activity::Activity::global(cx)
                .update(cx, |a, cx| a.say("Discussion draft saved", false, cx));
            cx.notify();
        } else {
            self.cancel(window, cx);
        }
    }

    /// Closes a reply or a draft; the general box only empties.
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self.draft_key() {
            self.page
                .update(cx, |page, cx| {
                    page.discussion_drafts.remove(&key);
                    cx.notify();
                })
                .ok();
        }
        match &self.text {
            Some((text, _)) if !self.closes() => {
                text.update(cx, |s, cx| s.set_value("", window, cx))
            }
            _ => self.text = None,
        }
        if self.start.is_some() {
            self.page.update(cx, |p, cx| p.drop_draft(cx)).ok();
        }
        cx.notify();
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((text, _)) = &self.text else { return };
        let body = text.read(cx).value().trim().to_string();
        if body.is_empty() || self.busy {
            return;
        }
        let a = match (&self.thread, &self.start) {
            (Some(t), _) => MrAction::Reply {
                reply_to: t.reply_to.clone(),
                body,
            },
            (None, Some(start)) => start(body),
            (None, None) => MrAction::Comment { body },
        };
        self.act(a, true, window, cx);
    }

    fn queue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some((text, _)), Some(start)) = (&self.text, &self.start) else {
            return;
        };
        let body = text.read(cx).value().trim().to_string();
        if body.is_empty() || self.busy {
            return;
        }
        let action = start(body);
        if self
            .page
            .update(cx, |p, cx| p.queue_review_comment(action, cx))
            .unwrap_or(false)
        {
            self.cancel(window, cx);
        }
    }

    /// Runs `a` on the page, busy until it has reloaded; `close` cancels the box on success.
    fn act(&mut self, a: MrAction, close: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(done) = self.page.update(cx, |p, cx| p.act(a, cx)) else {
            return;
        };
        self.busy = true;
        cx.notify();
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let ok = done.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                if ok && close {
                    this.cancel(window, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn note(&self, k: usize, n: &types::Note, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        div()
            .id(("note", k))
            .test_support()
            .aria_label(n.body.clone())
            .flex()
            .flex_col()
            .gap(space::XXS)
            .when(k > 0, |d| d.pt(space::MD).border_t_1().border_color(t.line))
            .child(
                div()
                    .flex()
                    .gap(space::MD)
                    .text_size(text::small())
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(n.author.clone()),
                    )
                    .when(n.time > 0, |d| {
                        d.child(div().text_color(t.muted).child(ago(n.time, now())))
                    }),
            )
            .child(self.notes[k].clone())
    }

    fn input(&self, text: &Entity<TextareaState>, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (reply, closes) = (self.thread.is_some(), self.closes());
        let blank = text.read(cx).value().trim().is_empty();
        div()
            .flex()
            .flex_col()
            .gap(space::MD)
            .child(
                div()
                    .id("thread.text")
                    .test_support()
                    .child(Textarea::new(text).disabled(self.busy)),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(space::SM)
                    .when(closes, |d| {
                        let label = if blank { "Cancel" } else { "Discard draft" };
                        let cancel = ui::button("thread.cancel", label, cx)
                            .min_w(theme::forge::cancel_min())
                            .justify_center()
                            .role(Role::Button)
                            .aria_label(label)
                            .map(|b| match !self.busy {
                                true => b.on_hint_click(cx.listener(
                                    |this, _: &ClickEvent, window, cx| this.cancel(window, cx),
                                )),
                                false => b.opacity(0.5),
                            });
                        d.child(ui::disabled(cancel, self.busy).test_support())
                    })
                    .when(self.queueable, |d| {
                        d.child(button(
                            "thread.queue",
                            "Add to review",
                            !self.busy && !blank,
                            cx,
                            |this, window, cx| this.queue(window, cx),
                        ))
                    })
                    .child({
                        let label = if reply { "Reply" } else { "Comment" };
                        ui::page::primary(
                            "thread.send",
                            label,
                            !self.busy && !blank,
                            cx,
                            |this, window, cx| this.send(window, cx),
                        )
                    }),
            )
    }

    fn buttons(&self, th: &types::Thread, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let resolve = MrAction::Resolve {
            thread_id: th.id.clone(),
            resolved: !th.resolved,
        };
        div()
            .flex()
            .items_center()
            .justify_end()
            .gap(space::SM)
            .when(th.resolved, |d| {
                d.child(
                    div()
                        .id("thread.resolved")
                        .test_support()
                        .aria_label("Resolved")
                        .mr_auto()
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child("Resolved"),
                )
            })
            .when(th.replyable, |d| {
                d.child(button(
                    "thread.reply",
                    if self.saved_draft(cx).is_some() {
                        "Resume reply"
                    } else {
                        "Reply"
                    },
                    true,
                    cx,
                    |this, window, cx| this.open(true, window, cx),
                ))
            })
            .when(th.resolvable, |d| {
                d.child(button(
                    "thread.resolve",
                    if th.resolved { "Unresolve" } else { "Resolve" },
                    !self.busy,
                    cx,
                    move |this, window, cx| this.act(resolve.clone(), false, window, cx),
                ))
            })
    }
}

impl Render for Thread {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let th = self.thread.as_ref();
        let at = th.and_then(|x| x.position.as_ref()).filter(|_| !self.zone);
        let at = at.map(|p| {
            let at = format!("{}:{}", p.path, p.line);
            div()
                .id("thread.where")
                .test_support()
                .aria_label(at.clone())
                .flex()
                .items_center()
                .gap(space::SM)
                .min_w_0()
                .text_color(t.muted)
                .child(
                    div()
                        .min_w_0()
                        .font_family(theme::mono(cx))
                        .truncate()
                        .child(at),
                )
                .when(p.outdated, |d| {
                    d.child(
                        div()
                            .id("thread.outdated")
                            .test_support()
                            .flex_none()
                            .px(space::SM)
                            .border_1()
                            .border_color(t.warning)
                            .rounded(radius::PILL)
                            .text_size(text::label())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.warning)
                            .child("outdated"),
                    )
                })
        });
        let notes = th.into_iter().flat_map(|x| &x.notes);
        let notes: Vec<_> = notes
            .enumerate()
            .map(|(k, n)| self.note(k, n, cx))
            .collect();
        let can_write = self.page.upgrade().is_some_and(|p| !p.read(cx).read_only);
        let footer = match (&self.text, th.filter(|_| can_write)) {
            (Some((text, _)), _) => Some(self.input(text, cx).into_any_element()),
            (None, Some(x)) if x.replyable || x.resolvable => {
                Some(self.buttons(x, cx).into_any_element())
            }
            _ => None,
        };
        div()
            .flex()
            .flex_col()
            .gap(space::MD)
            .px(space::LG)
            .py(space::MD)
            .border_1()
            .border_color(t.line)
            .rounded(radius::FIELD)
            .bg(t.header_bg)
            .when(th.is_some_and(|x| x.resolved), |d| d.opacity(0.75))
            // Taken before the textarea, which would add a line for Cmd+Enter first.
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
            .children(at)
            .children(notes)
            .children(footer)
    }
}
