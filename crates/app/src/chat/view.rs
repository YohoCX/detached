//! The chat page: what is set for the session, the conversation, and the box to write in.

mod ask;
mod changes;
mod composer;
mod find;
mod format;
mod kept;
mod layout;
mod outgoing;
mod preparing;
mod queue;
mod standing;
#[cfg(test)]
mod tests;
mod transcript;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use detached_core::backend::{Past, Prompt};
use detached_core::limits::Snapshot;
use gpui_kit::base::TestSupportExt;
use gpui_kit::base::input::InputContent;
use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::{
    App, AppContext, Context, Div, Entity, EntityId, ExternalPaths, FocusHandle, FollowMode,
    InteractiveElement, IntoElement, ListAlignment, ListState, ParentElement, Pixels, Render,
    SharedString, Styled, Subscription, Task, WeakEntity, Window, canvas, div, px,
};
use kernel::agents::Agents;
use kernel::calls::ChatQuery;
use kernel::chat::Chats;
use kernel::inbox::Messages;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::basis::column;
use kit::find::{Find, findable};
use ui::theme::chat as size;
use ui::{space, theme};

pub(crate) use format::{
    ask_diff_in, ask_input, diff_text, model_name, tool_summary_in, tool_title_in,
};
pub(super) use outgoing::Outgoing;

use super::Chat;
use super::state::{Attached, Composer, Draft, HostDrafts};
use crate::files::DragFile;
use ask::{Choice, Telling};
use composer::{Suggest, placeholder};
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
    panel_width: Pixels,
    panel_height: Pixels,
    transcript_height: Pixels,
    /// Lays out only the rows on screen, so a long chat costs a keystroke no more than a short one.
    list: ListState,
    /// Whether the transcript follows the bottom.
    stick: bool,
    /// How many items there were when it was last on screen, and when it changed after that.
    read: usize,
    changed: Option<Instant>,
    /// The agent worked when it was last heard of.
    cut: bool,
    /// The item that was found, marked.
    found: Option<At>,
    suggest: Option<Suggest>,
    /// Lines of work that show their steps, by the first of them.
    open_work: HashSet<(EntityId, usize)>,
    /// Long messages of mine that show whole.
    open_said: HashSet<(EntityId, usize)>,
    /// What the agent does, as said now; it changes once a second.
    act: Option<(SharedString, SharedString)>,
    _act: Task<()>,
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
    telling: Option<Telling>,
    changed_files: HashSet<At>,
    /// The past conversations of the provider it names.
    past: Option<(&'static str, Interest<Vec<Past>>)>,
    agents: Entity<Agents>,
    /// The message goes once the agent is installed, and whether past the running turn.
    unsent: Option<bool>,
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
        let Composer { draft, outgoing } = Self::take_up(&session, cx);
        let mut kept = kept::kept(&session, cx);
        let mut draft = draft;
        let files = match draft.is_empty() {
            true => {
                draft.text = InputContent::from(std::mem::take(&mut kept.text));
                draft.pasted = std::mem::take(&mut kept.pasted);
                std::mem::take(&mut kept.files)
            }
            false => vec![],
        };
        super::session::set_has_draft(&session, !draft.is_empty() || !files.is_empty(), cx);
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 10)
                .placeholder(placeholder(p.name))
        });
        input.update(cx, |s, cx| {
            s.set_value(draft.text, window, cx);
            s.focus(window, cx);
        });
        let scope = session.read(cx).scope().clone();
        let agents = Agents::in_scope(cx, &scope);
        if local {
            agents.update(cx, |a, cx| a.ensure_loaded(cx));
        }
        let mut subscriptions = vec![
            cx.observe(&Workspace::global(cx), |_, _, cx| cx.notify()),
            cx.observe_in(&session, window, |this, session, window, cx| {
                if !this.outgoing.is_empty() {
                    this.transcript = None;
                }
                let now = cx.background_executor().now();
                this.changed.get_or_insert(now);
                this.keep(cx);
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
            cx.observe_in(&agents, window, |this, _, window, cx| {
                this.send_unsent(window, cx);
                cx.notify();
            }),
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
        let list = ListState::new(0, ListAlignment::Top, px(200.));
        list.set_follow_mode(FollowMode::Tail);
        let me = cx.weak_entity();
        list.set_scroll_handler(move |event, _, cx| {
            me.update(cx, |this, cx| {
                if this.stick != event.is_following_tail {
                    this.stick = event.is_following_tail;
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
            panel_width: Pixels::ZERO,
            panel_height: Pixels::ZERO,
            transcript_height: Pixels::ZERO,
            list,
            stick: true,
            read: 0,
            changed: None,
            cut: kept.cut,
            found: None,
            suggest: None,
            open_work: HashSet::new(),
            open_said: HashSet::new(),
            act: None,
            _act: Task::ready(()),
            outputs: HashSet::new(),
            expanded_thoughts: HashSet::new(),
            expanded_asks: HashSet::new(),
            open_resolved_asks: HashSet::new(),
            trust_details_open: false,
            transcript: None,
            texts: Lru::new(TEXT_CACHE_CAP),
            picked: HashMap::new(),
            pages: HashMap::new(),
            telling: None,
            changed_files: HashSet::new(),
            past,
            agents,
            unsent: None,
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
        view.read = view.seen;
        if !files.is_empty() {
            view.attach(files, false, cx);
        }
        view
    }

    /// Takes over what was typed for `session` before, and leaves it behind on release.
    fn take_up(session: &Entity<Chat>, cx: &mut Context<Self>) -> Composer {
        if !session.read(cx).is_mirror() {
            super::session::track(session, cx);
            cx.on_release(|view: &mut Self, cx| {
                if let Some(edit) = view.queue_edit.take() {
                    view.session
                        .update(cx, |chat, cx| chat.requeue(edit.original, cx));
                }
                let chat = view.session.read(cx);
                if kernel::chat::by_id(chat.scope(), chat.id(), cx).is_none() {
                    kept::forget(&view.session.clone(), cx);
                }
            })
            .detach();
            return restored(session, cx);
        }
        let chat = session.read(cx);
        let key = (chat.scope().clone(), chat.id().to_owned());
        let saved = cx
            .default_global::<HostDrafts>()
            .0
            .remove(&key)
            .unwrap_or_else(|| restored(session, cx));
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

    /// Says what the agent does at once when it starts, then once a second.
    fn follow_act(&mut self, cx: &mut Context<Self>) {
        let act = self.act_now(cx);
        if act.is_some() == self.act.is_some() {
            return;
        }
        self.act = act;
        self._act = match self.act {
            Some(_) => cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    let said = this.update(cx, |this, cx| {
                        this.act = this.act_now(cx);
                        cx.notify();
                    });
                    if said.is_err() {
                        break;
                    }
                }
            }),
            None => Task::ready(()),
        };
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
        self.follow(window, cx);
        self.follow_act(cx);
        let transcript = self.transcript(cx);
        let row_count = transcript.rows.len();
        let had = self.list.item_count();
        match row_count.cmp(&had) {
            std::cmp::Ordering::Greater => self.list.splice(had..had, row_count - had),
            std::cmp::Ordering::Less => self.list.splice(row_count..had, 0),
            std::cmp::Ordering::Equal => {}
        }
        self.open_at_unread(cx);
        let me = cx.entity();
        let find = window.use_keyed_state("chat.find", cx, |window, cx| Find::new(&me, window, cx));
        let find_open = find.read(cx).is_open();
        self.found = (find.read(cx).found()).and_then(|(places, at)| places.get(at).copied());
        let panel_w = if self.panel_width > Pixels::ZERO {
            self.panel_width
        } else {
            window.viewport_size().width
        };
        let panel_h = if self.panel_height > Pixels::ZERO {
            self.panel_height
        } else {
            window.viewport_size().height
        };
        let inset = if panel_w < size::CONVERSATION {
            space::LG
        } else {
            size::INSET
        };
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
        let fresh = row_count == 0;
        let composer = self.foot(panel_h, inset, window, cx);
        let preparing = self.session.read(cx).preparing().cloned();
        let body = match (preparing, fresh) {
            (Some(preparing), _) => column()
                .gap_0()
                .size_full()
                .child(self.preparing(&preparing, inset, cx))
                .child(composer),
            (None, true) => self.welcome(composer, inset, cx),
            (None, false) => div()
                .flex()
                .flex_col()
                .size_full()
                .child(self.transcript_pane(transcript, inset, find_open, cx))
                .child(composer),
        };
        let body = findable(&find, body, None, None, window, cx);
        div()
            .id("chat")
            .test_support()
            .relative()
            .size_full()
            .on_drop(cx.listener(|this, p: &ExternalPaths, _, cx| {
                this.attach(p.paths().to_vec(), false, cx)
            }))
            .on_drop(
                cx.listener(|this, f: &DragFile, _, cx| this.attach(vec![f.0.clone()], true, cx)),
            )
            .child(measure_panel)
            .child(body)
            .into_any_element()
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

/// The composer refilled with the prompt the chat handed back, if any.
fn restored(session: &Entity<Chat>, cx: &mut App) -> Composer {
    let prompt = super::session::returned(session, cx).unwrap_or_default();
    Composer {
        draft: Draft {
            text: InputContent::from(prompt.text),
            attached: prompt.parts.into_iter().map(Attached::restored).collect(),
            ..Draft::default()
        },
        outgoing: Vec::new(),
    }
}
