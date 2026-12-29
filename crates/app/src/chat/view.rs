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
use std::time::Duration;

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
use kit::input::{InputEvent, TextareaState};

pub(crate) use ask::{AskPicks, ask_card, entry_online, entry_summary};
pub(crate) use format::{tool_summary_in, tool_title_in};
pub(super) use kept::{is_written, written};
pub(super) use late::{Late, is_settled};
pub(super) use outgoing::Outgoing;
pub(crate) use transcript::{doing_now, last_words};

use super::Chat;
use super::state::{Attached, Composer, HostDrafts};
use crate::files::DragFile;
use crate::util::Chosen;
use ask::{Choice, Telling};
use composer::{Suggest, placeholder};
use transcript::{CachedText, Lru, TEXT_CACHE_CAP, Transcript};

/// An item by its session's place in the chat and its own in the session.
type At = (usize, usize);

/// Where reading stopped when the chat left sight: item count and any trailing text's length.
struct UnreadAt {
    items: usize,
    last: Option<(EntityId, At, usize)>,
}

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
    /// The transcript whose rows the list has.
    placed: Option<Rc<Transcript>>,
    /// Whether the transcript follows the bottom.
    stick: bool,
    /// Whether this view is currently on screen, and where reading stopped when it left.
    visible: bool,
    unread: Option<UnreadAt>,
    kept: kept::Kept,
    /// The item that was found, marked.
    found: Option<At>,
    finding: bool,
    suggest: Option<Suggest>,
    dismissed_suggest: Option<String>,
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
    waiting_ask: Chosen<String>,
    waiting_picks: AskPicks,
    telling: Option<Telling>,
    changed_files: HashSet<At>,
    /// The past conversations of the provider it names.
    past: Option<(&'static str, Interest<Vec<Past>>)>,
    agents: Entity<Agents>,
    /// The message goes once the agent is installed, and whether past the running turn.
    unsent: Option<bool>,
    /// Asks for the chat again when its machine began anew; one writes on meanwhile.
    late: Option<Entity<Late>>,
    /// The next view has what was written.
    handed_on: bool,
    quota: Option<Interest<Snapshot>>,
    /// The provider the box's placeholder names.
    named: &'static str,
    me: WeakEntity<ChatView>,
    /// The conversation whose words were put by from here, or looked for already.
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
        let left = Self::take_up(&session, cx);
        let (outgoing, unsent) = (left.outgoing, left.unsent);
        let (draft, kept, files) = kept::written_before(left.draft, &session, cx);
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
        let keys = gpui_kit::Focusable::focus_handle(input.read(cx), cx);
        let subscriptions = Self::subscriptions(&session, &agents, &input, local, window, cx);
        if local {
            session.update(cx, |s, cx| s.check_trust(cx));
        }
        let past = Self::history(&session, cx).map(|past| (p.id, Interest::view(past, cx)));
        let quota = super::route(session.read(cx).scope(), cx)
            .map(|scope| Interest::shared_view(kernel::session::limits::get(cx, scope), cx));
        let mut view = ChatView {
            session,
            input,
            pasted: draft.pasted,
            attached: draft.attached,
            outgoing,
            panel: Size::default(),
            transcript_height: Pixels::ZERO,
            list: Self::list(cx),
            placed: None,
            stick: true,
            visible: true,
            unread: None,
            kept,
            found: None,
            finding: false,
            suggest: None,
            dismissed_suggest: None,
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
            waiting_ask: Chosen::default(),
            waiting_picks: AskPicks::new(keys, true),
            telling: None,
            changed_files: HashSet::new(),
            past,
            agents,
            unsent,
            late: None,
            handed_on: false,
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
        view.read_on(cx);
        view.hold_again(files, cx);
        if view.unsent.is_some() {
            cx.notify();
        }
        if let Some(prompt) = view.session.update(cx, |chat, cx| chat.take_returned(cx)) {
            view.put_back(prompt, window, cx);
        }
        view
    }

    fn list(cx: &Context<Self>) -> ListState {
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
        let ready = cx.weak_entity();
        list.set_item_measurement_readiness(move |ix, cx| {
            ready
                .upgrade()
                .is_none_or(|view| view.read(cx).row_ready(ix, cx))
        });
        list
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
                this.take_kept_draft(window, cx);
                this.follow_edited(window, cx);
                this.keep_telling(window, cx);
                this.keep(cx);
                this.take_down(window, cx);
                if let Some(prompt) = session.update(cx, |chat, cx| chat.take_returned(cx)) {
                    this.put_back(prompt, window, cx);
                } else {
                    this.refresh_slash(window, cx);
                }
                this.send_unsent(window, cx);
                cx.notify();
            }),
            cx.observe(&Messages::global(cx), |_, _, cx| cx.notify()),
            cx.observe_global::<Chats>(|_, cx| cx.notify()),
            // What was sent before it could go is tried at each change here.
            cx.observe_in(&cx.entity(), window, |this, _, window, cx| {
                this.send_unsent(window, cx)
            }),
            kernel::council::live::observe_runs(cx),
            cx.observe_in(agents, window, |this, _, window, cx| {
                this.send_unsent(window, cx);
                cx.notify();
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active()
                    && this
                        .agents
                        .read(cx)
                        .logged_out(this.session.read(cx).agent())
                    && let Some(scope) = super::route(this.session.read(cx).scope(), cx)
                {
                    crate::util::notice_failure(
                        scope.edit_agents(cx, kernel::agents::Edit::Scan),
                        cx,
                    );
                }
            }),
            cx.observe_in(
                &Settings::global(cx),
                window,
                |this: &mut ChatView, _, window, cx| {
                    this.refresh_slash(window, cx);
                    cx.notify();
                },
            ),
            cx.observe(input, |this, _, cx| {
                if this.drop_stale_suggest(cx) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(
                input,
                window,
                |this, _, e: &InputEvent, window, cx| match e {
                    InputEvent::Change => this.composer_changed(window, cx),
                    InputEvent::Blur => {
                        this.drop_suggest();
                        cx.notify();
                    }
                    InputEvent::Focus => cx.notify(),
                    _ => {}
                },
            ),
        ];
        if !local && let Some(settings) = Settings::entity_in(cx, session.read(cx).scope()) {
            subscriptions.push(cx.observe_in(
                &settings,
                window,
                |this: &mut ChatView, _, window, cx| {
                    this.refresh_slash(window, cx);
                    cx.notify();
                },
            ));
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
        let views = super::open_views(cx).into_iter();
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
        cx.on_release(|view: &mut Self, cx| view.hand_on(cx))
            .detach();
        saved
    }

    /// Leaves what is written to the next view of this chat of another machine, once.
    pub(super) fn hand_on(&mut self, cx: &mut App) {
        if std::mem::replace(&mut self.handed_on, true) {
            return;
        }
        self.leave_edited(cx);
        let draft = self.take_draft(cx);
        if draft.is_empty() && self.outgoing.is_empty() {
            return;
        }
        let composer = Composer {
            draft,
            outgoing: std::mem::take(&mut self.outgoing),
            unsent: self.unsent,
        };
        let key = HostDrafts::key(self.session.read(cx));
        cx.default_global::<HostDrafts>().0.insert(key, composer);
    }

    /// Whether the chat went with the app of its machine; it may have come again as another.
    pub(super) fn is_gone(&self, cx: &App) -> bool {
        let chat = self.session.read(cx);
        chat.is_mirror()
            && kernel::chat::by_id(chat.scope(), chat.id(), cx).as_ref() != Some(&self.session)
    }

    /// Asks the machine for a chat that went; one writes on meanwhile.
    fn follow_gone(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.late.is_some() || !self.is_gone(cx) {
            return;
        }
        let chat = self.session.read(cx);
        if chat.scope() != Workspace::get(cx).scope().id() {
            return;
        }
        let (repo, n) = (chat.repo.clone(), chat.number);
        let late = cx.new(|cx| Late::new(repo, n, cx));
        cx.observe(&late, |_, _, cx| {
            cx.defer(super::unmount_outdated);
        })
        .detach();
        self.late = Some(late);
        // One goes on where the next view will have the keyboard.
        cx.defer_in(window, |this, window, cx| {
            if !super::focus_blocked(cx) {
                this.focus(window, cx);
            }
        });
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

    pub(super) fn all_repos(&self, cx: &App) -> bool {
        self.session.read(cx).all_repos
    }

    pub(super) fn input_focus(&self, cx: &App) -> FocusHandle {
        gpui_kit::Focusable::focus_handle(self.input.read(cx), cx)
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| s.focus(window, cx));
    }
}

/// Whether another view is to stand in the place of `view`, as its chat of another machine has come
/// or was refused.
pub(super) fn outdated(view: &gpui_kit::AnyView, cx: &App) -> bool {
    if let Ok(late) = view.clone().downcast::<Late>() {
        return late.read(cx).has_come(cx);
    }
    let Ok(view) = view.clone().downcast::<ChatView>() else {
        return false;
    };
    let view = view.read(cx);
    let refused = (view.late.as_ref()).is_some_and(|late| late.read(cx).is_refused());
    let (scope, mission, repo, n) = HostDrafts::key(view.session.read(cx));
    let come = || kernel::chat::find(&scope, &mission, &repo, n, cx).is_some();
    view.is_gone(cx) && (refused || come())
}

/// What is written in the views that are outdated goes to the next ones, which may be made before
/// these are released.
pub(super) fn hand_on_outdated(cx: &mut App) {
    for (_, view) in super::open_views(cx) {
        if outdated(&view, cx)
            && let Ok(view) = view.downcast::<ChatView>()
        {
            view.update(cx, |view, cx| view.hand_on(cx));
        }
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
        self.follow_gone(window, cx);
        self.follow(window, cx);
        self.follow_act(cx);
        if self.lost_field(window, cx) {
            self.focus(window, cx);
        }
        self.waiting_picks.digits = self.takes_digits(window, cx);
        self.waiting_picks.retain_waiting(cx);
        let transcript = self.transcript(cx);
        let row_count = transcript.rows.len();
        self.place_rows(&transcript);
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
        if !only_foot && preparing.is_none() {
            self.open_at_unread(cx);
        }
        self.finding = find_open && !only_foot;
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
