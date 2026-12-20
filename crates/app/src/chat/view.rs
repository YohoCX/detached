//! The chat page: what is set for the session, the conversation, and the box to write in.

mod ask;
mod changes;
mod composer;
mod format;
mod outgoing;
mod queue;
#[cfg(test)]
mod tests;
mod transcript;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use detached_core::backend::{Past, Prompt};
use detached_core::limits::Snapshot;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::{
    App, AppContext, Context, Div, Entity, EntityId, ExternalPaths, FocusHandle,
    InteractiveElement, IntoElement, KeyDownEvent, ListAlignment, ListState, MouseButton,
    ParentElement, Pixels, Render, Role, StatefulInteractiveElement, Styled, Subscription, Task,
    WeakEntity, Window, canvas, div, list, prelude::FluentBuilder, px, relative,
};
use kernel::agents::Agents;
use kernel::calls::ChatQuery;
use kernel::chat::Chats;
use kernel::inbox::Messages;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::theme::chat as size;
use ui::{self, radius, space, theme};

pub(crate) use format::{
    ask_diff_in, ask_input, diff_text, render_diff, tool_summary_in, tool_title_in,
};
pub(super) use outgoing::Outgoing;

use super::Chat;
use super::state::{Attached, Composer, Draft, HostDrafts};
use crate::files::DragFile;
use ask::Choice;
use composer::{Suggest, placeholder};
use format::model_label;
use transcript::{CachedText, Lru, TEXT_CACHE_CAP, Transcript};

/// An item by its session's place in the chat and its own in the session.
type At = (usize, usize);

pub struct ChatView {
    session: Entity<Chat>,
    input: Entity<TextareaState>,
    /// Long pastes held as chips; they join the message on Send.
    pasted: Vec<String>,
    attached: Vec<Attached>,
    outgoing: Vec<Entity<Outgoing>>,
    composer_focus: FocusHandle,
    provider_focus: FocusHandle,
    /// The agent's row the keys are on while its menu is open.
    menu: Option<usize>,
    /// Measured width of the composer card; decides which bar controls fit inline.
    bar_width: Pixels,
    panel_width: Pixels,
    panel_height: Pixels,
    transcript_height: Pixels,
    /// Lays out only the rows on screen, so a long chat costs a keystroke no more than a short one.
    list: ListState,
    /// Whether the transcript follows the bottom.
    stick: bool,
    suggest: Option<Suggest>,
    /// Groups of tool calls opened or closed against their default, by their first call's id.
    toggled: HashSet<String>,
    /// Tool calls whose output shows.
    outputs: HashSet<String>,
    /// Thought blocks expanded by the user.
    expanded_thoughts: HashSet<(EntityId, usize)>,
    /// Ask cards whose folded input is expanded, by ask id.
    expanded_asks: HashSet<String>,
    open_resolved_asks: HashSet<String>,
    trust_details_open: bool,
    transcript: Option<Rc<Transcript>>,
    texts: Lru<(EntityId, usize), CachedText>,
    picked: HashMap<String, Vec<Choice>>,
    /// The question an ask card of several shows, by ask id.
    pages: HashMap<String, usize>,
    ask_needs_answer: Option<String>,
    changed_files: HashSet<At>,
    /// The past conversations of the provider it names.
    past: Option<(&'static str, Interest<Vec<Past>>)>,
    quota: Option<Interest<Snapshot>>,
    plugins: Option<Interest<Vec<detached_core::plugins::Plugin>>>,
    /// The provider the box's placeholder names.
    named: &'static str,
    me: WeakEntity<ChatView>,
    unlisted: bool,
    /// Entries before this one were there on open and do not animate in.
    seen: usize,
    /// The `/clear` whose earlier entries show.
    earlier: Option<usize>,
    _files: Option<Task<()>>,
    queue_edit: Option<queue::QueueEdit>,
    queue_removed: Vec<kernel::session::Submission>,
    _subscriptions: Vec<Subscription>,
    #[cfg(test)]
    transcript_builds: usize,
    #[cfg(test)]
    markdown_checks: HashMap<At, usize>,
    #[cfg(test)]
    markdown_updates: HashMap<At, usize>,
}

impl ChatView {
    pub fn new(session: Entity<Chat>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let p = session.read(cx).provider;
        let local = !session.read(cx).is_mirror();
        if local {
            super::session::track(&session, cx);
            cx.on_release(|view: &mut Self, cx| {
                if let Some(edit) = view.queue_edit.take() {
                    view.session
                        .update(cx, |chat, cx| chat.requeue(edit.original, cx));
                }
            })
            .detach();
        }
        let Composer { draft, outgoing } = if local {
            let prompt = super::session::returned(&session, cx).unwrap_or_default();
            Composer {
                draft: Draft {
                    text: prompt.text,
                    attached: prompt.parts.into_iter().map(Attached::restored).collect(),
                    ..Draft::default()
                },
                outgoing: Vec::new(),
            }
        } else {
            let chat = session.read(cx);
            let key = (chat.scope().clone(), chat.id().to_owned());
            let saved = cx
                .default_global::<HostDrafts>()
                .0
                .remove(&key)
                .unwrap_or_else(|| {
                    let prompt = super::session::returned(&session, cx).unwrap_or_default();
                    Composer {
                        draft: Draft {
                            text: prompt.text,
                            attached: prompt.parts.into_iter().map(Attached::restored).collect(),
                            ..Draft::default()
                        },
                        outgoing: Vec::new(),
                    }
                });
            cx.on_release(move |view: &mut Self, cx| {
                let draft = view.take_draft(cx);
                if !draft.is_empty() || !view.outgoing.is_empty() {
                    let outgoing = std::mem::take(&mut view.outgoing);
                    cx.default_global::<HostDrafts>()
                        .0
                        .insert(key, Composer { draft, outgoing });
                }
            })
            .detach();
            saved
        };
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 8)
                .placeholder(placeholder(p.name))
                .default_value(draft.text)
        });
        input.update(cx, |s, cx| s.focus(window, cx));
        let composer_focus = cx.focus_handle();
        let agents = Agents::global(cx);
        agents.update(cx, |a, cx| a.ensure_loaded(cx));
        let mut subscriptions = vec![
            cx.observe(&Workspace::global(cx), |_, _, cx| cx.notify()),
            cx.observe_in(&session, window, |this, session, window, cx| {
                if !this.outgoing.is_empty() {
                    this.transcript = None;
                }
                if let Some(Prompt { text, parts, .. }) = super::session::returned(&session, cx) {
                    this.attached
                        .extend(parts.into_iter().map(Attached::restored));
                    this.input.update(cx, |s, cx| {
                        let input = s.value();
                        if input.is_empty() {
                            s.set_value(&text, window, cx);
                        } else {
                            let offset = text.len() + 1;
                            let range = s.selected_range();
                            let reversed = s.is_selection_reversed();
                            s.set_value(format!("{text}\n{input}"), window, cx);
                            s.set_selected_range_with_direction(
                                range.start + offset..range.end + offset,
                                reversed,
                                cx,
                            );
                        }
                    });
                    this.composer_changed(cx);
                } else {
                    this.refresh_slash(cx);
                }
                cx.notify();
            }),
            cx.observe(&Messages::global(cx), |_, _, cx| cx.notify()),
            cx.observe_global::<Chats>(|_, cx| cx.notify()),
            kernel::council::live::observe_runs(cx),
            cx.observe(&agents, |_, _, cx| cx.notify()),
            cx.on_focus_in(&composer_focus, window, |_, _, cx| cx.notify()),
            cx.on_focus_out(&composer_focus, window, |_, _, _, cx| cx.notify()),
            cx.observe(&Settings::global(cx), |this: &mut ChatView, _, cx| {
                if this.session.read(cx).untouched(cx) {
                    this.session.update(cx, |s, cx| s.refresh_defaults(cx));
                }
                this.refresh_slash(cx);
                cx.notify();
            }),
            cx.subscribe(&input, |this, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    this.composer_changed(cx);
                }
            }),
        ];
        if local {
            session.update(cx, |s, cx| s.check_trust(cx));
        } else if let Some(settings) = Settings::entity_in(cx, session.read(cx).scope()) {
            subscriptions.push(cx.observe(&settings, |_, _, cx| cx.notify()));
        }
        let past = Self::history(&session, cx).map(|past| (p.id, Interest::view(past, cx)));
        let quota = super::route(session.read(cx).scope(), cx)
            .map(|scope| Interest::shared_view(kernel::session::limits::get(cx, scope), cx));
        let plugins = super::route(session.read(cx).scope(), cx)
            .map(|scope| Interest::shared_view(kernel::plugins::list(cx, scope), cx));
        let list = ListState::new(0, ListAlignment::Bottom, px(200.));
        let me = cx.weak_entity();
        list.set_scroll_handler(move |event, _, cx| {
            let stick = !event.is_scrolled;
            me.update(cx, |this, cx| {
                if this.stick != stick {
                    this.stick = stick;
                    cx.notify();
                }
            })
            .ok();
        });
        let mut view = ChatView {
            session,
            input,
            pasted: draft.pasted,
            attached: draft.attached,
            outgoing,
            composer_focus,
            provider_focus: cx.focus_handle(),
            menu: None,
            bar_width: px(0.),
            panel_width: Pixels::ZERO,
            panel_height: Pixels::ZERO,
            transcript_height: Pixels::ZERO,
            list,
            stick: true,
            suggest: None,
            toggled: HashSet::new(),
            outputs: HashSet::new(),
            expanded_thoughts: HashSet::new(),
            expanded_asks: HashSet::new(),
            open_resolved_asks: HashSet::new(),
            trust_details_open: false,
            transcript: None,
            texts: Lru::new(TEXT_CACHE_CAP),
            picked: HashMap::new(),
            pages: HashMap::new(),
            ask_needs_answer: None,
            changed_files: HashSet::new(),
            past,
            quota,
            plugins,
            named: p.id,
            me: cx.weak_entity(),
            unlisted: false,
            seen: 0,
            earlier: None,
            _files: None,
            queue_edit: None,
            queue_removed: Vec::new(),
            _subscriptions: subscriptions,
            #[cfg(test)]
            transcript_builds: 0,
            #[cfg(test)]
            markdown_checks: HashMap::new(),
            #[cfg(test)]
            markdown_updates: HashMap::new(),
        };
        for entry in &view.outgoing {
            Self::observe_outgoing(entry, cx);
        }
        view.seen = view.transcript(cx).items.len();
        view
    }

    /// Follows a change of the chat's provider: the box's placeholder and the past conversations.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chat = self.session.read(cx);
        let p = chat.provider;
        if self.named != p.id {
            self.named = p.id;
            let text = placeholder(p.name);
            self.input
                .update(cx, |s, cx| s.set_placeholder(text, window, cx));
        }
        if self.past.as_ref().is_some_and(|(id, _)| *id != p.id) {
            self.past =
                Self::history(&self.session, cx).map(|past| (p.id, Interest::view(past, cx)));
        }
    }

    fn history(
        chat: &Entity<Chat>,
        cx: &mut App,
    ) -> Option<Entity<kernel::resource::Resource<Vec<Past>>>> {
        let chat = chat.read(cx);
        let (p, repo) = (chat.provider, chat.repo.clone());
        if chat.is_mirror() {
            let scope = super::route(chat.scope(), cx)?;
            let key = format!("chat.past:{}:{repo}", p.id);
            let query = ChatQuery::Past {
                provider: p.id.into(),
                repo,
            };
            Some(kernel::session::scoped_past(scope, query, key, cx))
        } else {
            Some(kernel::session::past_of(p, &repo, cx))
        }
    }

    pub(crate) fn shows(&self, chat: &Entity<Chat>) -> bool {
        &self.session == chat
    }

    /// `<provider> · <model>` for the chat-only title bar, and whether it can move to a terminal.
    pub(crate) fn heading(&self, cx: &App) -> (String, bool) {
        let chat = self.session.read(cx);
        let s = chat.current().map(|s| s.read(cx));
        let opened = s.filter(|s| s.version.is_some());
        let models = s.map_or(&[][..], |s| &s.models);
        let model = (opened.map_or(chat.model.as_deref(), |s| s.option("model")))
            .filter(|m| *m != "default")
            .map(|m| model_label(m, models));
        let label = match model {
            Some(m) => format!("{} · {m}", chat.provider.name),
            None => chat.provider.name.to_string(),
        };
        (label, chat.can_continue_in_terminal(cx))
    }

    pub(crate) fn continue_in_terminal(view: &Entity<Self>, window: &Window, cx: &mut App) {
        let chat = view.read(cx).session.clone();
        super::session::continue_in_terminal(&chat, window, cx);
    }

    pub(super) fn input_focus(&self, cx: &App) -> FocusHandle {
        gpui_kit::Focusable::focus_handle(self.input.read(cx), cx)
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| s.focus(window, cx));
    }
}

/// The local chat `view` shows when it was closed elsewhere, as archiving its session does.
pub(super) fn ended(view: &gpui_kit::AnyView, cx: &App) -> Option<Entity<Chat>> {
    let chat = view
        .clone()
        .downcast::<ChatView>()
        .ok()?
        .read(cx)
        .session
        .clone();
    let c = chat.read(cx);
    (!c.is_mirror() && kernel::chat::by_id(c.scope(), c.id(), cx).is_none()).then_some(chat)
}

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chat = self.session.read(cx);
        if chat.is_mirror() && kernel::chat::by_id(chat.scope(), chat.id(), cx).is_none() {
            return unavailable(cx).into_any_element();
        }
        let t = theme(cx);
        self.follow(window, cx);
        let transcript = self.transcript(cx);
        let rows = &transcript.rows;
        let had = self.list.item_count();
        match rows.len().cmp(&had) {
            std::cmp::Ordering::Greater => self.list.splice(had..had, rows.len() - had),
            std::cmp::Ordering::Less => self.list.splice(rows.len()..had, 0),
            std::cmp::Ordering::Equal => {}
        }
        let has_rows = !rows.is_empty();
        let row_count = rows.len();
        let empty = (!has_rows).then(|| self.empty(cx));
        let working = self.working_overlay(cx);
        let working_clearance = working.is_some();
        let clearance = if working_clearance {
            size::status() + space::MD
        } else {
            Pixels::ZERO
        };
        let list_h = self.list.viewport_bounds().size.height;
        let ask_pane_h = if list_h > Pixels::ZERO {
            (list_h - clearance).max(Pixels::ZERO)
        } else if self.transcript_height > Pixels::ZERO {
            (self.transcript_height - size::PAD - size::GAP - clearance).max(Pixels::ZERO)
        } else {
            Pixels::ZERO
        };
        let panel_w = if self.panel_width > Pixels::ZERO {
            self.panel_width
        } else {
            window.viewport_size().width
        };
        let inset = if panel_w < size::CONVERSATION {
            space::LG
        } else {
            size::INSET
        };
        let me = self.me.clone();
        let rows = list(self.list.clone(), move |ix, window, cx| {
            let row = transcript.rows.get(ix).cloned();
            let el = row.zip(me.upgrade()).map(|(row, me)| {
                me.update(cx, |v, cx| {
                    v.transcript_row(row, &transcript.items, ask_pane_h, window, cx)
                })
            });
            div()
                .w_full()
                .flex()
                .justify_center()
                .px(inset)
                .when(working_clearance && ix + 1 == row_count, |d| {
                    d.pb(size::status() + space::MD)
                })
                .child(
                    div()
                        .w_full()
                        .max_w(size::CONVERSATION)
                        .min_w_0()
                        .children(el),
                )
                .into_any_element()
        });
        let latest = (!self.stick && empty.is_none()).then(|| {
            let label = if self.session.read(cx).busy(cx) {
                "↓ Streaming…"
            } else {
                "↓ Latest"
            };
            ui::pill("chat.latest", label)
                .test_support()
                .role(Role::Button)
                .aria_label(label)
                .min_w(size::latest_min())
                .justify_center()
                .bg(t.popover_bg)
                .border_color(t.panel_edge)
                .text_color(t.fg)
                .shadow(t.shadow.clone())
                .hover(|s| s.bg(t.popover_bg.blend(t.hover)))
                .on_hint_click(cx.listener(|this, _, _, cx| {
                    this.stick = true;
                    this.list.scroll_to_end();
                    cx.notify();
                }))
        });
        let removed = self.queue_removed_toasts(cx);
        let bottom_row = match (working, latest) {
            (Some(working), Some(latest)) => Some(
                div()
                    .w_full()
                    .max_w(size::CONVERSATION)
                    .min_w_0()
                    .flex()
                    .items_end()
                    .gap(space::SM)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .child(working),
                    )
                    .child(latest.flex_none())
                    .child(div().flex_1().min_w_0()),
            ),
            (Some(working), None) => Some(
                div()
                    .w_full()
                    .max_w(size::CONVERSATION)
                    .min_w_0()
                    .flex()
                    .items_center()
                    .child(working),
            ),
            (None, Some(latest)) => Some(
                div()
                    .w_full()
                    .max_w(size::CONVERSATION)
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(latest),
            ),
            (None, None) => None,
        };
        let overlays = (bottom_row.is_some() || removed.is_some()).then(|| {
            div()
                .absolute()
                .bottom(space::MD)
                .left_0()
                .right_0()
                .px(inset)
                .flex()
                .flex_col()
                .items_center()
                .gap(space::XS)
                .children(bottom_row)
                .children(removed)
        });
        let me_transcript = self.me.clone();
        let measure_transcript = canvas(
            move |bounds, _, cx| {
                let h = bounds.size.height;
                me_transcript
                    .update(cx, |this, cx| {
                        if (this.transcript_height - h).abs() > px(0.5) {
                            this.transcript_height = h;
                            cx.notify();
                        }
                    })
                    .ok();
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let transcript = div()
            .id("chat.items")
            .test_support()
            .relative()
            .flex()
            .flex_col()
            .items_center()
            .flex_1()
            .min_h_0()
            .pt(size::PAD)
            .pb(size::GAP)
            .child(measure_transcript)
            .map(|d| match empty {
                Some(empty) => d.px(inset).overflow_y_scroll().child(div().flex_1()).child(
                    div()
                        .flex_none()
                        .w_full()
                        .max_w(size::CONVERSATION)
                        .min_w_0()
                        .when(working_clearance, |d| d.pb(size::status() + space::MD))
                        .child(empty),
                ),
                None => d.child(rows.size_full()),
            })
            .children(overlays);
        let me_panel = self.me.clone();
        let measure_panel = canvas(
            move |bounds, _, cx| {
                let (w, h) = (bounds.size.width, bounds.size.height);
                me_panel
                    .update(cx, |this, cx| {
                        if (this.panel_width - w).abs() > px(0.5)
                            || (this.panel_height - h).abs() > px(0.5)
                        {
                            this.panel_width = w;
                            this.panel_height = h;
                            cx.notify();
                        }
                    })
                    .ok();
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let panel = div()
            .id("chat")
            .test_support()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(t.panel_bg)
            .child(measure_panel)
            .child(transcript);
        let panel_h = if self.panel_height > Pixels::ZERO {
            self.panel_height
        } else {
            window.viewport_size().height
        };
        let has_review = self.session.read(cx).review.is_some();
        let footer = self.footer(cx);
        let suggestions = self.suggestions(cx);
        let queue_rows = self.queue_rows(cx);
        let chips = self.chips(window, cx);
        let only_review =
            has_review && footer.is_none() && suggestions.is_none() && queue_rows.is_none();
        let has_stack =
            has_review || footer.is_some() || suggestions.is_some() || queue_rows.is_some();
        let review_cap = panel_h * 0.25;
        let stack_cap = if only_review {
            review_cap
        } else if chips.is_some() {
            panel_h * 0.36
        } else {
            panel_h * 0.45
        };
        let chips_cap = if has_stack {
            panel_h * 0.09
        } else {
            panel_h * 0.22
        };
        let review = self.review(review_cap.min(stack_cap), only_review, cx);
        let stack = has_stack.then(|| {
            div()
                .id("chat.composer.stack")
                .flex()
                .flex_1()
                .flex_col()
                .min_h_0()
                .max_h(stack_cap)
                .map(|d| match only_review {
                    true => d.overflow_hidden(),
                    false => d.overflow_y_scroll(),
                })
                .gap(size::PAD)
                .children(review)
                .children(footer)
                .children(suggestions)
                .children(queue_rows)
        });
        let chips = chips.map(|chips| {
            div()
                .id("chat.composer.chips")
                .flex_none()
                .min_h_0()
                .max_h(chips_cap)
                .overflow_y_scroll()
                .child(chips)
        });
        if !self.session.read(cx).is_new(cx) {
            self.menu = None;
        }
        let bar = self.bar(window, cx);
        let me = self.me.clone();
        let measure = canvas(
            move |bounds, _, cx| {
                let w = bounds.size.width;
                me.update(cx, |this, cx| {
                    if (this.bar_width - w).abs() > px(0.5) {
                        this.bar_width = w;
                        cx.notify();
                    }
                })
                .ok();
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let composer = div()
            .flex()
            .justify_center()
            .flex_none()
            .min_h_0()
            .max_h(relative(0.88))
            .overflow_hidden()
            .px(inset)
            .pt(size::PAD)
            .pb(ui::GAP)
            .child(
                div()
                    .id("chat.input")
                    .test_support()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .w_full()
                    .max_w(size::CONVERSATION)
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .gap(size::PAD)
                    .children(stack)
                    .children(self.checkout_label(window, cx))
                    .child(
                        div()
                            .id("chat.composer")
                            .test_support()
                            .relative()
                            .flex_none()
                            .child(ui::anchor("chat.composer"))
                            .track_focus(&self.composer_focus)
                            // A click beside the text puts the caret in it.
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    if !window.default_prevented() {
                                        window.prevent_default();
                                        this.focus(window, cx);
                                    }
                                }),
                            )
                            .bg(t.header_bg)
                            .rounded(radius::FIELD)
                            .border_1()
                            .border_color(match self.composer_focus.contains_focused(window, cx) {
                                true => t.selected_ring,
                                false => t.line,
                            })
                            .drag_over::<ExternalPaths>({
                                let (ring, hover) = (t.selected_ring, t.hover);
                                move |d, _, _, _| d.border_color(ring).bg(hover)
                            })
                            .on_drop(cx.listener(|this, p: &ExternalPaths, _, cx| {
                                this.attach(p.paths().to_vec(), false, cx)
                            }))
                            .drag_over::<DragFile>({
                                let (ring, hover) = (t.selected_ring, t.hover);
                                move |d, _, _, _| d.border_color(ring).bg(hover)
                            })
                            .on_drop(cx.listener(|this, f: &DragFile, _, cx| {
                                this.attach(vec![f.0.clone()], true, cx)
                            }))
                            .flex()
                            .flex_col()
                            .p(size::PAD)
                            .gap(size::GAP)
                            .child(measure)
                            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                                if e.keystroke.key == "escape" && this.menu.take().is_some() {
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                            }))
                            .children(chips)
                            .child(div().flex_none().child(self.textarea(cx)))
                            .child(div().flex_none().child(bar)),
                    ),
            );
        panel.child(composer).into_any_element()
    }
}

pub(super) struct Unavailable;

impl Render for Unavailable {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        unavailable(cx)
    }
}

fn unavailable(cx: &App) -> Div {
    div()
        .text_color(theme(cx).muted)
        .p(space::LG)
        .child("Chat unavailable")
}
