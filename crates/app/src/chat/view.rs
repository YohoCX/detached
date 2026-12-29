//! The chat page: what is set for the session, the conversation, and the box to write in.

mod ask;
mod changes;
mod composer;
mod find;
mod format;
mod kept;
mod late;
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

use detached_core::backend::Past;
use detached_core::limits::Snapshot;
use gpui_kit::base::TestSupportExt;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, AppContext, Context, Entity, EntityId, ExternalPaths, FocusHandle, FollowMode,
    InteractiveElement, IntoElement, ListAlignment, ListState, ParentElement, Pixels, Render,
    SharedString, Size, Styled, Subscription, Task, WeakEntity, Window, canvas, div, px,
};
use kernel::agents::Agents;
use kernel::calls::ChatQuery;
use kernel::chat::{Chats, DRAFT, forget_kept};
use kernel::inbox::Messages;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::basis::column;
use kit::controls::fill;
use kit::find::{Find, findable};
use kit::input::InputContent;
use kit::input::{InputEvent, TextareaState};

pub(crate) use ask::{AskPicks, ask_card, entry_online, entry_summary};
pub(crate) use format::{tool_summary_in, tool_title_in};
pub(super) use kept::written;
pub(super) use late::{Late, is_settled};
pub(super) use outgoing::Outgoing;
pub(crate) use transcript::{doing_now, last_words};

use super::Chat;
use super::state::{Attached, Composer, HostDrafts};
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
    panel: Size<Pixels>,
    transcript_height: Pixels,
    /// Lays out only the rows on screen, so a long chat costs a keystroke no more than a short one.
    list: ListState,
    /// Whether the transcript follows the bottom.
    stick: bool,
    /// How many items there were when it was last on screen, and when it changed after that.
    read: usize,
    changed: Option<Instant>,
    kept: kept::Kept,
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
    /// Reads the files of a message that is said again.
    _again: Task<()>,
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
    waiting_ask: Option<String>,
    waiting_picks: AskPicks,
    telling: Option<Telling>,
    changed_files: HashSet<At>,
    /// The past conversations of the provider it names.
    past: Option<(&'static str, Interest<Vec<Past>>)>,
    agents: Entity<Agents>,
    /// The message goes once the agent is installed, and whether past the running turn.
    unsent: Option<bool>,
    quota: Option<Interest<Snapshot>>,
    /// The provider the box's placeholder names.
    named: &'static str,
    me: WeakEntity<ChatView>,
    /// The conversation that went from here to History with its words.
    left: Option<String>,
    unlisted: bool,
    /// Entries before this one were there on open and do not animate in.
    seen: usize,
    /// The `/clear` whose earlier entries show.
    earlier: Option<usize>,
    _files: Option<Task<()>>,
    queue_edit: Option<queue::Editing>,
    queue_removed: Vec<queue::Removed>,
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
        let kept = kept::Kept::of(&session, cx);
        let mut draft = draft;
        let files = match draft.is_empty() {
            true => {
                draft.text = InputContent::from(kept.text.clone());
                draft.pasted = kept.pasted.clone();
                kept.files.clone()
            }
            false => vec![],
        };
        super::session::set_has_draft(&session, !draft.is_empty() || !files.is_empty(), cx);
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 10)
                .placeholder(placeholder(p.short_name))
        });
        input.update(cx, |s, cx| {
            fill(s, draft.text, window, cx);
            // The keys stay with a list or a search that stands over the mission.
            if !super::focus_blocked(cx) {
                s.focus(window, cx);
            }
        });
        let scope = session.read(cx).scope().clone();
        let agents = Agents::in_scope(cx, &scope);
        if local {
            agents.update(cx, |a, cx| a.ensure_loaded(cx));
        }
        let subscriptions = Self::subscriptions(&session, &agents, &input, local, window, cx);
        if local {
            session.update(cx, |s, cx| s.check_trust(cx));
        }
        let past = Self::history(&session, cx).map(|past| (p.id, Interest::view(past, cx)));
        let quota = super::route(session.read(cx).scope(), cx)
            .map(|scope| Interest::shared_view(kernel::session::limits::get(cx, scope), cx));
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
            panel: Size::default(),
            transcript_height: Pixels::ZERO,
            list,
            stick: true,
            read: 0,
            changed: None,
            kept,
            found: None,
            suggest: None,
            open_work: HashSet::new(),
            open_said: HashSet::new(),
            act: None,
            _act: Task::ready(()),
            _again: Task::ready(()),
            outputs: HashSet::new(),
            expanded_thoughts: HashSet::new(),
            expanded_asks: HashSet::new(),
            open_resolved_asks: HashSet::new(),
            trust_details_open: false,
            transcript: None,
            texts: Lru::new(TEXT_CACHE_CAP),
            picked: HashMap::new(),
            pages: HashMap::new(),
            waiting_ask: None,
            waiting_picks: AskPicks::with_digits(),
            telling: None,
            changed_files: HashSet::new(),
            past,
            agents,
            unsent: None,
            quota,
            named: p.id,
            me: cx.weak_entity(),
            unlisted: false,
            left: None,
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
        if view.outgoing.is_empty() {
            view.send_again(view.kept.sent.clone(), cx);
        }
        for entry in &view.outgoing {
            entry.update(cx, |sent, _| sent.can_be_lost());
            Self::observe_outgoing(entry, cx);
        }
        view.seen = view.transcript(cx).items.len();
        view.read = view.seen;
        view.hold_again(files, cx);
        if let Some(prompt) = view.session.update(cx, |chat, cx| chat.take_returned(cx)) {
            view.put_back(prompt, window, cx);
        }
        view
    }

    fn subscriptions(
        session: &Entity<Chat>,
        agents: &Entity<Agents>,
        input: &Entity<TextareaState>,
        local: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Subscription> {
        let mut subscriptions = vec![
            cx.observe(&Workspace::global(cx), |_, _, cx| cx.notify()),
            cx.observe(&kernel::waiting::Waiting::global(cx), |_, _, cx| {
                cx.notify()
            }),
            cx.observe_in(session, window, |this, session, window, cx| {
                if !this.outgoing.is_empty() {
                    this.transcript = None;
                }
                let now = cx.background_executor().now();
                this.changed.get_or_insert(now);
                this.follow_edited(window, cx);
                this.keep(cx);
                this.take_down(window, cx);
                if let Some(prompt) = session.update(cx, |chat, cx| chat.take_returned(cx)) {
                    this.put_back(prompt, window, cx);
                } else {
                    this.refresh_slash(cx);
                }
                this.send_unsent(window, cx);
                cx.notify();
            }),
            cx.observe(&Messages::global(cx), |_, _, cx| cx.notify()),
            cx.observe_global::<Chats>(|_, cx| cx.notify()),
            kernel::council::live::observe_runs(cx),
            cx.observe_in(agents, window, |this, _, window, cx| {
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
            cx.subscribe(input, |this, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    this.composer_changed(cx);
                }
            }),
        ];
        if !local && let Some(settings) = Settings::entity_in(cx, session.read(cx).scope()) {
            subscriptions.push(cx.observe(&settings, |_, _, cx| cx.notify()));
        }
        subscriptions
    }

    /// What was written over the `chat` of another machine, which ended, goes with its conversation.
    pub(super) fn leave(chat: &Entity<Chat>, said: Option<&str>, w: &mut Window, cx: &mut App) {
        chat.update(cx, |chat, cx| match said {
            Some(id) => chat.put_by(id, cx),
            None => forget_kept(&chat.ui_key(DRAFT), cx),
        });
        let key = HostDrafts::key(chat.read(cx));
        cx.default_global::<HostDrafts>().0.remove(&key);
        let views = crate::dock::open_views(cx).into_iter();
        for view in views.filter_map(|(_, view)| view.downcast::<Self>().ok()) {
            if view.read(cx).shows(chat) {
                view.update(cx, |view, cx| {
                    view.left = said.map(str::to_owned);
                    view.kept = Default::default();
                    view.outgoing.clear();
                    view.clear_composer(w, cx);
                });
            }
        }
    }

    /// Takes over what was typed for `session` before, and leaves it behind on release.
    fn take_up(session: &Entity<Chat>, cx: &mut Context<Self>) -> Composer {
        if !session.read(cx).is_mirror() {
            super::session::track(session, cx);
            cx.on_release(|view: &mut Self, cx| {
                let chat = view.session.read(cx);
                let closed = kernel::chat::by_id(chat.scope(), chat.id(), cx).is_none();
                if !closed {
                    view.leave_edited(cx);
                } else if !chat.put_away(cx) {
                    forget_kept(&chat.ui_key(DRAFT), cx);
                }
            })
            .detach();
            return Composer::default();
        }
        let key = HostDrafts::key(session.read(cx));
        let saved = cx
            .default_global::<HostDrafts>()
            .0
            .remove(&key)
            .unwrap_or_default();
        cx.on_release(move |view: &mut Self, cx| {
            view.leave_edited(cx);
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
            let text = placeholder(p.short_name);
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
            if self.stopping(cx) {
                self.act = act;
            }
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

/// Whether `view` stands for a chat of another machine that has gone, or that has come since.
pub(super) fn outdated(view: &gpui_kit::AnyView, cx: &App) -> bool {
    if let Ok(late) = view.clone().downcast::<Late>() {
        return late.read(cx).has_come(cx);
    }
    let Ok(view) = view.clone().downcast::<ChatView>() else {
        return false;
    };
    let chat = view.read(cx).session.read(cx);
    chat.is_mirror() && kernel::chat::by_id(chat.scope(), chat.id(), cx).is_none()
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
            return div().into_any_element();
        }
        self.follow(window, cx);
        self.follow_act(cx);
        self.waiting_picks.retain_waiting(cx);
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
        let panel_h = match self.panel.height {
            Pixels::ZERO => window.viewport_size().height,
            height => height,
        };
        let me_panel = self.me.clone();
        let measure_panel = canvas(
            move |bounds, _, cx| {
                me_panel
                    .update(cx, |this, cx| {
                        // A new width wraps the talk anew, which moves its end.
                        let moved = bounds.size - this.panel;
                        if moved.width.abs().max(moved.height.abs()) > px(0.5) {
                            this.panel = bounds.size;
                            cx.notify();
                        }
                    })
                    .ok();
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let fresh = row_count == 0 && self.session.read(cx).queued(cx).is_empty();
        let composer = self.foot(panel_h, window, cx);
        let preparing = self.session.read(cx).preparing().cloned();
        // The terminal has the room of the talk.
        let only_foot = crate::terminal::is_expanded(cx);
        let body = match (preparing, fresh) {
            _ if only_foot => div().child(composer),
            (Some(preparing), _) => column()
                .gap_0()
                .size_full()
                .child(self.preparing(&preparing, cx))
                .child(composer),
            (None, true) => self.welcome(composer, cx),
            (None, false) => div()
                .flex()
                .flex_col()
                .size_full()
                .child(self.transcript_pane(transcript, find_open, cx))
                .child(composer),
        };
        let body = match only_foot {
            true => body.into_any_element(),
            false => findable(&find, body, None, None, window, cx).into_any_element(),
        };
        div()
            .id("chat")
            .test_support()
            .capture_key_down(cx.listener(Self::digit))
            .relative()
            .w_full()
            .when(!only_foot, |d| d.h_full().child(measure_panel))
            .on_drop(cx.listener(|this, p: &ExternalPaths, _, cx| {
                this.attach(p.paths().to_vec(), false, cx)
            }))
            .on_drop(
                cx.listener(|this, f: &DragFile, _, cx| this.attach(vec![f.0.clone()], true, cx)),
            )
            .child(body)
            .into_any_element()
    }
}
