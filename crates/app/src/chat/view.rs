//! The chat page: what is set for the session, the conversation, and the box to write in.

mod outgoing;
mod queue;

use outgoing::{Outgoing, Status};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use detached_core::backend::{
    AgentChoice, Chip, Model, Part, Past, Piece, Prompt, Question, Setting, Tool, TurnConfig,
    effort_label, tool_label,
};
use gpui_kit::base::{Button, ObservedElement, TestSupportExt, TestTextExt};
use gpui_kit::component::input::{
    Enter, Escape, IndentInline, InputEvent, InputState, MoveDown, MoveUp, Textarea, TextareaState,
};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    Anchor, AnyElement, AnyView, App, AppContext, ClipboardEntry, ClipboardItem, Context, Div,
    Entity, EntityId, ExternalPaths, FocusHandle, FontWeight, Global, ImageFormat,
    InteractiveElement, IntoElement, KeyDownEvent, ListAlignment, ListState, MouseButton,
    ParentElement, Pixels, Render, Role, SharedString, Stateful, StatefulInteractiveElement,
    Styled, Subscription, Task, WeakEntity, Window, canvas, div, list, prelude::FluentBuilder, px,
    relative, transparent_black,
};

use detached_core::docs::Need;
use detached_core::git::snapshot::Skip;
use detached_core::host::Act;
use detached_core::limits::Snapshot;
use detached_core::run_record::{Estimate, MIN_ESTIMATE_RUNS, Scope, TurnRecord};
use detached_core::sessions::mission::Brief;
use detached_core::types::Side;

use super::Chat;
use crate::files::{self, DragFile, Links, RevealTarget, markdown_options_in};
use crate::shell::popups::{QuickLookItem, open_quick_look};
use crate::util::{age, folder_name, now, span, status_of};
use detached_core::adapters::{LoginStatus, Provider, RepoTrust};
use detached_core::chat_settings::Preset;
use kernel::activity::Activity;
use kernel::agents::Agents;
use kernel::blocking;
use kernel::calls::{
    AskAnswer, Attachment, ChatAction, ChatQuery, IMAGE_MAX, ScopeId, WriteOutcome,
};
use kernel::chat::cached_efforts;
use kernel::council::launch;
use kernel::doc::{DiffDoc, Doc, Location};
use kernel::inbox::{MessageAction, Messages};
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::session::{Answer, Back, Item, PromptState, RestoreAction, SendMode, State};
use kernel::settings::Settings;
use kernel::waiting::{Kind as WaitingKind, Waiting};
use kernel::workspace::Workspace;
use render::{Markdown, MarkdownMode};
use serde_json::Value;
use ui::key_hints::HintClick;
use ui::menu::ContextMenu;
use ui::theme::{chat as size, control};
use ui::{self, DrawnMenu, Icon, radius, space, text, theme};

/// How close to the end still counts as following it.
const SUGGESTIONS: u32 = 8;
/// Past conversations an empty chat offers.
const PAST: usize = 5;
/// Max cached `Markdown` entities per chat view; off-screen bubbles rebuild on scroll.
const TEXT_CACHE_CAP: usize = 48;

struct CachedText {
    source: SharedString,
    md: Entity<Markdown>,
    structure_rev: u64,
    last_item_rev: u64,
}

struct Lru<K, V> {
    entries: HashMap<K, (u64, V)>,
    tick: u64,
    cap: usize,
}

impl<K: Eq + std::hash::Hash + Clone, V> Lru<K, V> {
    fn new(cap: usize) -> Self {
        Self {
            entries: HashMap::new(),
            tick: 0,
            cap,
        }
    }

    fn get(&self, key: &K) -> Option<&V> {
        self.entries.get(key).map(|(_, v)| v)
    }

    fn touch_mut(&mut self, key: &K) -> Option<&mut V> {
        let entry = self.entries.get_mut(key)?;
        self.tick += 1;
        entry.0 = self.tick;
        Some(&mut entry.1)
    }

    fn insert(&mut self, key: K, value: V) {
        self.tick += 1;
        self.entries.insert(key, (self.tick, value));
        while self.entries.len() > self.cap {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.entries.remove(&oldest);
        }
    }

    fn retain(&mut self, mut f: impl FnMut(&K, &mut V) -> bool) {
        self.entries.retain(|k, (_, v)| f(k, v));
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

struct RowCtx {
    pane_h: Pixels,
    focus: HashMap<String, FocusHandle>,
}

struct FocusSpec {
    key: String,
    tab: bool,
    reveal: Option<PathBuf>,
}

fn row_gap(prev: Option<&Item>, curr: Option<&Item>) -> Pixels {
    match (prev, curr) {
        (None, _) => Pixels::ZERO,
        (_, Some(Item::User(_)) | None) => space::LG,
        (Some(Item::Tool(_) | Item::Thought(_)), Some(Item::Tool(_) | Item::Thought(_)))
        | (_, Some(Item::End { .. } | Item::PastTurn(_) | Item::Changes { .. })) => space::XS,
        _ => space::MD,
    }
}

fn bind_focus(
    specs: Vec<FocusSpec>,
    local: bool,
    window: &mut Window,
    cx: &mut App,
) -> HashMap<String, FocusHandle> {
    let mut focus = HashMap::new();
    for spec in specs {
        let handle = keyed_focus(spec.key.clone(), spec.tab, window, cx);
        if local && let Some(path) = spec.reveal {
            files::bind_reveal(&handle, RevealTarget::Path(path), cx);
        } else {
            files::unbind_reveal(&handle, cx);
        }
        focus.insert(spec.key, handle);
    }
    focus
}

/// What the word at the cursor could become.
struct Suggest {
    /// Where the word starts.
    at: usize,
    word: String,
    /// Shown, and what replaces the word.
    items: Vec<(String, String)>,
    hi: usize,
}

/// What a pasted image may be: the formats an agent takes.
const IMAGES: [ImageFormat; 4] = [
    ImageFormat::Png,
    ImageFormat::Jpeg,
    ImageFormat::Gif,
    ImageFormat::Webp,
];

fn next_id() -> usize {
    static ID: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn keyed_focus(key: String, tab: bool, window: &mut Window, cx: &mut App) -> FocusHandle {
    window
        .use_keyed_state(SharedString::from(key), cx, move |_, cx| {
            let h = cx.focus_handle();
            if tab {
                h.tab_index(0).tab_stop(true)
            } else {
                h
            }
        })
        .read(cx)
        .clone()
}

/// A file or an image held beside the composer until Send.
struct Attached {
    id: usize,
    part: Part,
    source: Option<PathBuf>,
    size: usize,
    /// A file that is not under the session's repos.
    outside: bool,
    /// Still being read.
    reading: bool,
    /// Why Send refuses it.
    note: Option<String>,
}

impl Attached {
    fn restored(part: Part) -> Self {
        let (size, note) = match &part {
            Part::Image { data, .. } => (data.len(), Self::too_big(data.len())),
            Part::File { text, .. } => (text.as_ref().map_or(0, String::len), None),
        };
        let source = match &part {
            Part::File { path, .. } => Some(path.clone()),
            _ => None,
        };
        Attached {
            id: next_id(),
            part,
            source,
            size,
            outside: false,
            reading: false,
            note,
        }
    }

    fn too_big(size: usize) -> Option<String> {
        (size > IMAGE_MAX).then(|| "Over 5 MB: the agent refuses it".into())
    }

    /// The chip a file shows while it is read.
    fn reading(path: &Path) -> Self {
        let part = Part::File {
            path: path.into(),
            text: None,
        };
        Attached {
            reading: true,
            ..Self::restored(part)
        }
    }

    fn loaded(file: Attachment) -> Self {
        let (part, size, outside) = (file.part, file.size, file.outside);
        let note = matches!(part, Part::Image { .. })
            .then(|| Self::too_big(size))
            .flatten();
        Self {
            size,
            outside,
            note,
            ..Self::restored(part)
        }
    }
}

fn byte_size(n: usize) -> String {
    match n {
        0 => String::new(),
        1..1024 => format!("{n} B"),
        1024..1_048_576 => format!("{} KB", n / 1024),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.),
    }
}

/// An item by its session's place in the chat and its own in the session.
type At = (usize, usize);

#[derive(Default)]
struct Choice {
    options: Vec<usize>,
    other: Option<(Entity<InputState>, Subscription)>,
}

#[derive(Default)]
struct Draft {
    text: String,
    pasted: Vec<String>,
    attached: Vec<Attached>,
}

#[derive(Default)]
struct Composer {
    draft: Draft,
    outgoing: Vec<Entity<Outgoing>>,
}

#[derive(Default)]
struct HostDrafts(HashMap<(ScopeId, String), Composer>);

impl Global for HostDrafts {}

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

/// A row of the transcript, by its first item's index in the feed.
#[derive(Clone)]
enum Row {
    Divider(usize),
    Item(usize),
    Group(usize, usize),
    Docs(usize),
    /// A turn's changes and docs, with its end.
    Changes(usize),
    Queued(usize, String, Vec<Chip>),
    Outgoing(usize, Entity<Outgoing>),
}

#[derive(PartialEq, Eq)]
struct SessionStamp {
    id: EntityId,
    structure_rev: u64,
    len: usize,
    history: usize,
    starting: bool,
    running: bool,
    has_clear: bool,
    last_blank: bool,
}

fn session_stamp(session: &Entity<kernel::session::Session>, cx: &App) -> SessionStamp {
    let s = session.read(cx);
    let last_blank = matches!(
        s.items.last(),
        Some(Item::Text(t) | Item::Thought(t)) if t.trim_start().is_empty()
    );
    let has_clear = s
        .commands
        .as_deref()
        .is_some_and(|c| c.iter().any(|c| c.name == "clear"));
    SessionStamp {
        id: session.entity_id(),
        structure_rev: s.structure_rev(),
        len: s.items.len(),
        history: s.history,
        starting: s.state == State::Starting,
        running: s.state == State::Running,
        has_clear,
        last_blank,
    }
}

struct Transcript {
    stamp: Vec<SessionStamp>,
    earlier: Option<usize>,
    items: Vec<At>,
    rows: Vec<Row>,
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
            cx.observe_global::<super::Chats>(|_, cx| cx.notify()),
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

    fn clear_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pasted.clear();
        self.attached.clear();
        self.input.update(cx, |s, cx| s.set_value("", window, cx));
        self.composer_changed(cx);
        self.stick = true;
        self.list.scroll_to_end();
    }

    fn composer_empty(&self, cx: &App) -> bool {
        self.input.read(cx).value().trim().is_empty()
            && self.pasted.is_empty()
            && self.attached.is_empty()
    }

    fn can_stop_now(&self, cx: &App) -> bool {
        let chat = self.session.read(cx);
        chat.can_stop(cx) && super::connected(chat, cx)
    }

    /// Whether the open session's agent is known to take no images; before it opens, it is not.
    fn takes_no_images(&self, cx: &App) -> bool {
        let session = self.session.read(cx).current();
        session.is_some_and(|s| s.read(cx).version.is_some() && !s.read(cx).images)
    }

    /// Reads the files off the UI thread and holds them beside the composer.
    fn attach(&mut self, paths: Vec<PathBuf>, host_paths: bool, cx: &mut Context<Self>) {
        let chat = self.session.read(cx);
        let local_upload = chat.is_mirror() && !host_paths;
        let scope = if chat.is_mirror() && host_paths {
            let Some(scope) = super::route(chat.scope(), cx) else {
                super::say("Host workspace is unavailable", cx);
                return;
            };
            Some(scope)
        } else {
            None
        };
        let repos = chat_scoped_repos(chat, cx);
        let chips: Vec<_> = paths.iter().map(|p| Attached::reading(p)).collect();
        let ids: Vec<_> = chips.iter().map(|a| a.id).collect();
        self.attached.extend(chips);
        let job = if let Some(scope) = scope {
            scope.chat_attachments(cx, paths, repos)
        } else {
            blocking::run(cx, move || {
                Ok(paths
                    .iter()
                    .map(|p| Attachment::load(p, &repos).map_err(|e| e.to_string()))
                    .collect())
            })
        };
        kernel::spawn_entity(cx, async move |this, cx| {
            let found = match job.await {
                Ok(found) => found,
                Err(e) => (0..ids.len()).map(|_| Err(e.to_string())).collect(),
            };
            this.update(cx, |this, cx| {
                for (id, found) in ids.into_iter().zip(found) {
                    let loaded = |slot: &mut Attached| match found {
                        Ok(file) => {
                            let mut a = Attached::loaded(file);
                            if local_upload && let Part::File { path, text } = &mut a.part {
                                if text.is_none() {
                                    a.note =
                                        Some("Attach a text file or image from this device".into());
                                }
                                *path = path.file_name().map(PathBuf::from).unwrap_or_default();
                            }
                            *slot = Attached {
                                id,
                                source: slot.source.clone(),
                                ..a
                            };
                        }
                        Err(e) => (slot.reading, slot.note) = (false, Some(e)),
                    };
                    if let Some(slot) = this.attached.iter_mut().find(|a| a.id == id) {
                        loaded(slot);
                    } else if let Some((entry, index)) = this.outgoing.iter().find_map(|entry| {
                        let index = entry
                            .read(cx)
                            .draft
                            .attached
                            .iter()
                            .position(|a| a.id == id)?;
                        Some((entry, index))
                    }) {
                        entry.update(cx, |p, cx| {
                            loaded(&mut p.draft.attached[index]);
                            cx.notify();
                        });
                    }
                }
                this.composer_changed(cx);
            })
            .ok();
        })
        .detach();
    }

    fn unattach(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.attached.remove(i);
        self.focus(window, cx);
        self.composer_changed(cx);
    }

    pub(crate) fn attach_part(&mut self, part: Part, window: &mut Window, cx: &mut Context<Self>) {
        let mut chip = Attached::restored(part);
        chip.source = None;
        self.attached.push(chip);
        self.focus(window, cx);
        self.composer_changed(cx);
    }

    /// A paste of more than 20 lines or 2000 characters.
    fn is_long(text: &str) -> bool {
        text.lines().count() > 20 || text.chars().count() > 2000
    }

    /// Puts pasted text `i` back into the input at the cursor.
    fn expand(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.pasted.remove(i);
        self.input.update(cx, |s, cx| s.replace(text, window, cx));
        self.focus(window, cx);
        self.composer_changed(cx);
    }

    fn unpaste(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.pasted.remove(i);
        self.focus(window, cx);
        self.composer_changed(cx);
    }

    fn chips(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        const PREVIEW: usize = 12;
        let chips = self.pasted.iter().enumerate().map(|(i, text)| {
            let (open, remove) = (self.me.clone(), self.me.clone());
            let n = text.lines().count();
            let mut tip = text.lines().take(PREVIEW).collect::<Vec<_>>().join("\n");
            if n > PREVIEW {
                tip.push_str("\n…");
            }
            let label = format!(
                "Pasted text · {n} {}",
                if n == 1 { "line" } else { "lines" }
            );
            ui::chip(
                SharedString::from(format!("chat.paste.{i}")),
                label,
                Some(Icon::File),
                Some(tip.into()),
                move |window, cx| {
                    open.update(cx, |this, cx| this.expand(i, window, cx)).ok();
                },
                move |window, cx| {
                    remove
                        .update(cx, |this, cx| this.unpaste(i, window, cx))
                        .ok();
                },
                cx,
            )
        });
        let chips = chips.collect::<Vec<_>>();
        let no_images = self.takes_no_images(cx);
        let local = self.session.read(cx).scope().is_local();
        let first = self.session.read(cx).attachments(cx) + 1;
        let mut errors = Vec::new();
        let files: Vec<_> = self
            .attached
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let remove = self.me.clone();
                let remove_menu = self.me.clone();
                let source = a.source.clone();
                let reveal = local.then(|| source.clone()).flatten();
                let chip_focus =
                    keyed_focus(format!("chat.attached.focus.{}", a.id), false, window, cx);
                match &reveal {
                    Some(path) => {
                        files::bind_reveal(&chip_focus, RevealTarget::Path(path.clone()), cx)
                    }
                    None => files::unbind_reveal(&chip_focus, cx),
                }
                let name = a.part.chip().numbered(first + i);
                let open_name = name.clone();
                let (label, tip, bad) = match &a.part {
                    _ if a.reading => (format!("{name} · reading…"), "Reading".to_string(), false),
                    _ if a.note.is_some() => (name, a.note.clone().unwrap_or_default(), true),
                    Part::Image { .. } => match no_images {
                        true => (name, "This agent takes no images".to_string(), true),
                        false => (name, format!("Image, {}", byte_size(a.size)), false),
                    },
                    Part::File { text, .. } => {
                        let mut tip = match text {
                            Some(_) => "Sent with its contents".to_string(),
                            None => "Sent as a link".to_string(),
                        };
                        if a.outside {
                            tip.push_str(", outside the repo");
                        }
                        let label = match byte_size(a.size) {
                            s if s.is_empty() => name,
                            s => format!("{name} · {s}"),
                        };
                        (label, tip, false)
                    }
                };
                if bad {
                    errors.push(format!("{open_name}: {tip}"));
                }
                let detail = [
                    a.source.as_ref().map(|path| path.display().to_string()),
                    Some(tip),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("\n");
                let chip = ui::chip(
                    SharedString::from(format!("chat.attached.{i}")),
                    label,
                    Some(Icon::File),
                    Some(detail.clone().into()),
                    move |window, cx| {
                        let prompt = window.prompt(
                            gpui_kit::PromptLevel::Info,
                            &open_name,
                            Some(&detail),
                            &["Close"],
                            cx,
                        );
                        cx.spawn(async move |_| {
                            let _ = prompt.await;
                        })
                        .detach();
                    },
                    move |window, cx| {
                        remove
                            .update(cx, |this, cx| this.unattach(i, window, cx))
                            .ok();
                    },
                    cx,
                );
                div()
                    .id(("chat.attached.wrap", i))
                    .relative()
                    .flex_none()
                    .max_w_full()
                    .track_focus(&chip_focus)
                    .on_context_menu(move |_| {
                        let mut menu = ui::Menu::default();
                        if let Some(path) = &reveal {
                            menu = menu
                                .item(files::REVEAL_LABEL, files::reveal_menu_item(path.clone()));
                        }
                        if let Some(path) = &source {
                            let s = path.display().to_string();
                            menu = menu.item("Copy Path", ui::menu::copy_path(&s));
                        }
                        if reveal.is_some() || source.is_some() {
                            menu = menu.separator();
                        }
                        let remove = remove_menu.clone();
                        menu.item("Remove", move |window, cx| {
                            remove
                                .update(cx, |this, cx| this.unattach(i, window, cx))
                                .ok();
                        })
                    })
                    .child(chip)
            })
            .collect();
        let row = div()
            .flex()
            .flex_wrap()
            .min_w_0()
            .gap(size::GAP)
            .children(chips)
            .children(files);
        (!self.pasted.is_empty() || !self.attached.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .max_w_full()
                .gap(space::XXS)
                .child(row)
                .children(errors.into_iter().enumerate().map(|(i, err)| {
                    let tip = SharedString::from(err.clone());
                    div()
                        .id(("chat.attached.error", i))
                        .test_support()
                        .aria_label(tip.clone())
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                        .min_w_0()
                        .w_full()
                        .truncate()
                        .text_size(text::label())
                        .text_color(theme(cx).error)
                        .child(err.clone().test_text(err))
                }))
        })
    }

    fn composer_changed(&mut self, cx: &mut Context<Self>) {
        let input = self.input.read(cx);
        let has_draft =
            !input.value().is_empty() || !self.pasted.is_empty() || !self.attached.is_empty();
        super::session::set_has_draft(&self.session, has_draft, cx);
        self._files = None;
        if self.refresh_slash(cx) {
            cx.notify();
            return;
        }
        self.suggest = None;
        self.unlisted = false;
        let input = self.input.read(cx);
        let value = input.value();
        let before = &value[..input.cursor().min(value.len())];
        let at = before
            .char_indices()
            .rfind(|(_, c)| c.is_whitespace())
            .map_or(0, |(i, c)| i + c.len_utf8());
        let word = before[at..].to_string();
        if let Some(q) = word.strip_prefix('@') {
            let chat = self.session.read(cx);
            let Some(scope) = super::route(chat.scope(), cx) else {
                return;
            };
            let repos = chat_scoped_repos(chat, cx);
            let names: HashMap<String, String> = if repos.len() >= 2 {
                let w = Workspace::get(cx);
                repos
                    .iter()
                    .map(|r| (r.clone(), w.name_of(r).to_owned()))
                    .collect()
            } else {
                HashMap::new()
            };
            let found = scope.quick_open(cx, repos, None, q.to_string(), SUGGESTIONS);
            self._files = Some(cx.spawn(async move |this, cx| {
                let found = found.await.unwrap_or_default();
                let items = found
                    .into_iter()
                    .map(|m| {
                        let shown = match names.get(&m.repo) {
                            Some(name) => format!("{name}/{}", m.path),
                            None => m.path,
                        };
                        (shown.clone(), format!("@{shown} "))
                    })
                    .collect();
                this.update(cx, |this, cx| this.show(at, word, items, cx))
                    .ok();
            }));
        }
        cx.notify();
    }

    fn refresh_slash(&mut self, cx: &App) -> bool {
        let input = self.input.read(cx);
        let value = input.value();
        let word = &value[..input.cursor().min(value.len())];
        let Some(q) = word
            .strip_prefix('/')
            .filter(|q| !q.contains(char::is_whitespace))
        else {
            if self
                .suggest
                .as_ref()
                .is_some_and(|s| s.word.starts_with('/'))
            {
                self.suggest = None;
            }
            self.unlisted = false;
            return false;
        };
        let q = q.to_lowercase();
        let commands = self.session.read(cx).commands(cx);
        self.unlisted = commands.is_none();
        let mut items: Vec<_> = commands
            .into_iter()
            .flatten()
            .filter(|c| c.name.to_lowercase().contains(&q))
            .map(|c| {
                let hint = format!("{} {}", c.hint, c.description);
                (
                    format!("/{} {}", c.name, hint.trim()),
                    format!("/{} ", c.name),
                )
            })
            .collect();
        items.sort_by_key(|(_, name)| !name[1..].to_lowercase().starts_with(&q));
        items.truncate(SUGGESTIONS as usize);
        if self
            .suggest
            .as_ref()
            .is_none_or(|s| s.word != word || s.items != items)
        {
            self.suggest = (!items.is_empty()).then(|| Suggest {
                at: 0,
                word: word.to_string(),
                items,
                hi: 0,
            });
        }
        true
    }

    fn show(
        &mut self,
        at: usize,
        word: String,
        items: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        self.suggest = (!items.is_empty()).then_some(Suggest {
            at,
            word,
            items,
            hi: 0,
        });
        cx.notify();
    }

    fn accept(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.suggest.take() else {
            return;
        };
        let Some((_, with)) = s.items.get(i) else {
            return;
        };
        let range = s.at..s.at + s.word.len();
        self.input.update(cx, |input, cx| {
            input.set_selected_range(range, cx);
            input.replace(with.clone(), window, cx);
        });
        self.suggest = None;
        cx.notify();
    }

    /// Moves the highlighted suggestion, if any show.
    fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        if let Some(s) = &mut self.suggest {
            let n = s.items.len();
            s.hi = if down {
                (s.hi + 1) % n
            } else {
                (s.hi + n - 1) % n
            };
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn checkout_label(&self, window: &Window, cx: &App) -> Option<AnyElement> {
        let s = self.session.read(cx);
        let name = super::label(&s.repo, cx);
        if !crate::shell::is_chat_only(window, cx) {
            let w = Workspace::get(cx);
            let tab = super::tab_title(&s.repo, s.number, cx);
            if name == w.session_name() || name == tab.as_ref() {
                return None;
            }
        }
        let icon = if s.checkouts.iter().any(|r| r.path == s.repo) {
            Icon::Repo
        } else {
            Icon::Folder
        };
        let path = SharedString::from(s.repo.clone());
        Some(
            div()
                .id("chat.checkout")
                .test_support()
                .aria_label(name.clone())
                .aria_description(path.clone())
                .tooltip(move |window, cx| tooltip(path.clone(), window, cx))
                .flex()
                .flex_none()
                .min_w_0()
                .items_center()
                .gap(space::XS)
                .text_size(text::small())
                .text_color(theme(cx).muted)
                .child(icon.size(control::SMALL_ICON))
                .child(div().min_w_0().truncate().child(name))
                .into_any_element(),
        )
    }

    fn textarea(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let me = self.me.clone();
        div()
            .capture_action(cx.listener(|this, e: &Enter, window, cx| {
                if this.suggest.is_some() {
                    cx.stop_propagation();
                    let hi = this.suggest.as_ref().map_or(0, |s| s.hi);
                    this.accept(hi, window, cx);
                } else if !(e.shift || window.modifiers().shift) {
                    cx.stop_propagation();
                    this.send(window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                if let Some(hi) = this.suggest.as_ref().map(|s| s.hi) {
                    cx.stop_propagation();
                    this.accept(hi, window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                if this.suggest.take().is_some() || this.menu.take().is_some() {
                    cx.stop_propagation();
                    cx.notify();
                } else if this.queue_edit.is_none()
                    && !window.has_active_prompt()
                    && this.composer_empty(cx)
                    && this.can_stop_now(cx)
                {
                    cx.stop_propagation();
                    super::stop(&this.session, window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.step(false, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.step(true, cx)))
            .child(
                Textarea::new(&self.input)
                    .appearance(false)
                    .text_size(theme::doc::body())
                    .on_paste(move |item, _, cx| {
                        let (mut paths, mut images, mut skipped) = (vec![], vec![], false);
                        for entry in &item.entries {
                            match entry {
                                ClipboardEntry::ExternalPaths(p) => {
                                    paths.extend(p.paths().to_vec())
                                }
                                ClipboardEntry::Image(i) if IMAGES.contains(&i.format) => images
                                    .push(Part::Image {
                                        mime: i.format.mime_type().into(),
                                        data: i.bytes.clone(),
                                    }),
                                ClipboardEntry::Image(_) => skipped = true,
                                _ => {}
                            }
                        }
                        if !paths.is_empty() || !images.is_empty() {
                            return me
                                .update(cx, |this, cx| {
                                    this.attached
                                        .extend(images.into_iter().map(Attached::restored));
                                    if !paths.is_empty() {
                                        this.attach(paths, false, cx);
                                    }
                                    this.composer_changed(cx);
                                })
                                .is_ok();
                        }
                        if skipped {
                            let note = "This image format is not supported; paste a PNG";
                            Activity::global(cx).update(cx, |a, cx| a.say(note, false, cx));
                            return true;
                        }
                        let long = |t: &String| Self::is_long(t) && !t.trim().is_empty();
                        let Some(text) = item.text().filter(long) else {
                            return false;
                        };
                        me.update(cx, |this, cx| {
                            this.pasted.push(text);
                            this.composer_changed(cx);
                        })
                        .is_ok()
                    }),
            )
    }

    /// One row under the text: provider (before turn 1), Model, Effort, Permissions, More, compact context,
    /// low quota warnings, Workers (when a named session has workers), and Send/Stop.
    fn bar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let chat = self.session.read(cx);
        let terminal = chat.terminal;
        let s = chat.current().map(|s| s.read(cx));
        let p = chat.provider;
        let is_new = chat.is_new(cx);
        let pick = |setting: Setting| {
            let (session, me) = (self.session.clone(), self.me.clone());
            move |window: &mut Window, cx: &mut App| {
                super::command(&session, ChatAction::Setting(setting.clone()), cx);
                me.update(cx, |this, cx| this.focus(window, cx)).ok();
            }
        };
        // The session's own mode once it says one: a refused switch leaves it as it was.
        let mode_id = s
            .and_then(|s| s.option("mode"))
            .unwrap_or_else(|| chat.mode());
        let mode = p
            .mode(mode_id)
            .or_else(|| p.mode(chat.mode()))
            .unwrap_or(&p.modes[0]);
        let modes = (p.modes.iter()).fold(DrawnMenu::default(), |menu, m| {
            let id = m.mode.as_str();
            (menu.item(m.mode.label(), pick(Setting::Mode(id.into()))))
                .checked(m.mode == mode.mode)
                .detail(m.about)
        });
        // Before the session lists its models, the ones it listed last time.
        let preset = Settings::in_scope(cx, chat.scope())
            .map(Preset::read)
            .unwrap_or_default();
        let account = s
            .filter(|s| !matches!(s.state, State::Ended(_)))
            .and_then(|s| s.account.as_ref())
            .or_else(|| preset.providers.get(p.id)?.account.as_ref());
        let locked_provider = (!is_new).then(|| match account {
            Some(a) => match &a.email {
                Some(e) => format!("{} · {} · {e}", p.name, a.plan),
                None => format!("{} · {}", p.name, a.plan),
            },
            None => p.name.to_string(),
        });
        let models = match s.map(|s| &s.models[..]) {
            Some(m) if !m.is_empty() => m,
            _ => preset.models(p.id),
        };
        // Only annotate `(no auto)` when the provider reports per-model auto support.
        let tracks_auto = models.iter().any(|m| m.auto);
        let opened = s.filter(|s| s.version.is_some());
        let current = opened.map_or(chat.model.as_deref(), |s| s.option("model"));
        let model = current
            .filter(|m| *m != "default")
            .map_or("Default".into(), |m| model_label(m, models));
        let chosen = Model::find(models, current.unwrap_or("default"));
        let add_models = |menu: DrawnMenu| {
            models.iter().fold(menu, |menu, m| {
                let label = match m.auto || !tracks_auto {
                    true => m.label.clone(),
                    false => format!("{} (no auto)", m.label),
                };
                let setting = Setting::Model(m.value.clone());
                menu.item(label, pick(setting)).checked(chosen == Some(m))
            })
        };
        let efforts = if let Some(s) = opened {
            s.config
                .iter()
                .find(|c| c.id == "effort")
                .map_or(&[][..], |c| c.values.as_slice())
        } else {
            cached_efforts(&preset, p.id, current).unwrap_or_default()
        };
        let effort = opened.map_or(chat.effort.as_deref(), |s| {
            s.option("effort").filter(|e| !e.is_empty())
        });
        let add_efforts = |menu: DrawnMenu| {
            efforts.iter().fold(menu, |menu, e| {
                let setting = Setting::Effort(e.clone());
                menu.item(effort_label(e), pick(setting))
                    .checked(effort == Some(e.as_str()))
            })
        };
        let mcp_plugins: Vec<_> = if s.is_some_and(kernel::session::Session::is_worker) {
            vec![]
        } else {
            self.plugins
                .as_ref()
                .and_then(|r| r.read(cx).value.as_ref())
                .map(|all| {
                    all.iter()
                        .filter(|p| {
                            !p.shadowed
                                && p.state == detached_core::plugins::State::On
                                && p.manifest.mcp.is_some()
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        let add_plugins = |menu: DrawnMenu| {
            mcp_plugins.iter().fold(menu, |menu, plugin| {
                let id = plugin.manifest.id.clone();
                let label = if plugin.manifest.name.is_empty() {
                    id.clone()
                } else {
                    plugin.manifest.name.clone()
                };
                let checked = chat.plugin_enabled(&id);
                let (session, me) = (self.session.clone(), self.me.clone());
                menu.item(label, move |window, cx| {
                    super::command(&session, ChatAction::TogglePlugin(id.clone()), cx);
                    me.update(cx, |this, cx| this.focus(window, cx)).ok();
                })
                .checked(checked)
            })
        };
        let online = super::connected(chat, cx);
        let usage_vals = s.and_then(|s| s.usage.filter(|(_, max)| *max > 0));
        let limits = self
            .quota
            .as_ref()
            .and_then(|quota| quota.read(cx).value.as_ref())
            .map_or(&[][..], |snapshot| match opened {
                Some(s) if s.supports_limits() => snapshot.windows(p.id, s.account.as_ref()),
                Some(_) => &[],
                None if kernel::session::limits::supported(p, chat.scope(), cx) => {
                    snapshot.current(p.id)
                }
                None => &[],
            });
        let low_limit = |l: &&detached_core::backend::Limit| l.used.clamp(0., 100.) >= 90.;
        let has_week = limits.iter().any(|l| l.name == "Week" && low_limit(&l));
        let has_5h = limits.iter().any(|l| l.name == "5h" && low_limit(&l));
        let fallback_limit = (!has_week && !has_5h)
            .then(|| {
                limits
                    .iter()
                    .filter(low_limit)
                    .find(|l| l.name.eq_ignore_ascii_case(&model))
                    .or_else(|| limits.iter().find(low_limit))
                    .map(|l| l.name.as_str())
            })
            .flatten();
        let ws = Workspace::get(cx);
        let target = chat.owner().map_or_else(|| ws.session_id(), |(_, id)| id);
        let tab_only = ws
            .sessions_in(chat.scope())
            .iter()
            .any(|s| s.id == target && s.tab_only());
        let named_session = target != detached_core::sessions::MAIN && !tab_only;
        let worker_count = if named_session {
            super::board::cards(chat.scope(), target, cx).len()
        } else {
            0
        };
        let end_extra = size::end_item()
            * (usize::from(chat.can_stop(cx) && online)
                + usize::from(online && chat.can_restart(cx))
                + usize::from(terminal)) as f32;
        let w = (self.bar_width - end_extra).max(px(0.));
        let provider_w = if is_new { size::provider_min() } else { px(0.) };
        let show_inline = w >= size::inline() + provider_w;
        let mut used = size::bar_base()
            + provider_w
            + if efforts.is_empty() {
                px(0.)
            } else {
                size::effort_min()
            };
        let high_ctx = usage_vals.is_some_and(|(used, max)| used * 100 >= max * 85);
        let ctx_w = size::ctx_min() + size::GAP;
        let mut take = |ok: bool, need: Pixels| {
            if ok && used + need <= w {
                used += need;
                true
            } else {
                false
            }
        };
        let mut show_ctx = take(show_inline && high_ctx, ctx_w);
        let show_workers = take(
            show_inline && worker_count > 0,
            size::end_item() + size::GAP,
        );
        let show_plugins = take(show_inline && !mcp_plugins.is_empty(), size::effort_min());
        let show_week = take(
            show_inline && has_week && w >= size::week(),
            size::limit_week() + size::GAP,
        );
        let show_5h = take(
            show_inline && has_5h && (!has_week || show_week) && w >= size::five_hour(),
            size::limit_5h() + size::GAP,
        );
        let show_fallback = take(
            show_inline && fallback_limit.is_some() && w >= size::week(),
            size::limit_model() + size::GAP,
        );
        if !show_ctx {
            show_ctx = take(show_inline && usage_vals.is_some(), ctx_w);
        }
        let mut more = DrawnMenu::default();
        let mut inline = vec![];
        if !show_inline {
            more = add_models(more.section("Model"));
            if !efforts.is_empty() {
                more = add_efforts(more.section("Effort"));
            }
        } else {
            let menu = (!models.is_empty()).then(|| add_models(DrawnMenu::default()));
            inline.push(("chat.model", "Model", model, locked_provider.clone(), menu));
            if !efforts.is_empty() {
                let label = effort.map_or_else(|| "Default".into(), effort_label);
                let menu = Some(add_efforts(DrawnMenu::default()));
                inline.push(("chat.effort", "Effort", label, None, menu));
            }
        }
        if show_plugins {
            let enabled = mcp_plugins
                .iter()
                .filter(|p| chat.plugin_enabled(&p.manifest.id))
                .count();
            let label = if enabled == mcp_plugins.len() {
                enabled.to_string()
            } else {
                format!("{enabled}/{}", mcp_plugins.len())
            };
            let menu = Some(add_plugins(DrawnMenu::default()));
            inline.push(("chat.plugins", "Plugins", label, None, menu));
        } else if !mcp_plugins.is_empty() {
            more = add_plugins(more.section("Plugins"));
        }
        let modes = (
            "chat.mode",
            "Permissions",
            mode.mode.label().into(),
            Some(mode.about.to_owned()),
            Some(modes),
        );
        let ctx = usage_vals.filter(|_| show_ctx).map(|(used, max)| {
            let pct = (used * 100 / max) as f32;
            let short = format!("{pct:.0}%");
            let full =
                SharedString::from(format!("{} / {} ({pct:.0}%)", tokens(used), tokens(max)));
            let tip = SharedString::from(format!("Context: {full}"));
            div()
                .id("chat.ctx")
                .test_support()
                .aria_label(full)
                .aria_description(tip.clone())
                .tooltip(move |window, cx| tooltip(tip.clone(), window, cx))
                .flex()
                .flex_none()
                .items_center()
                .justify_end()
                .min_w(size::ctx_min())
                .h(size::control())
                .font_family(theme::mono(cx))
                .whitespace_nowrap()
                .text_color(if high_ctx { t.warning } else { t.muted })
                .child(short.clone().test_text(short))
        });
        let usage = s.and_then(|s| {
            let (used, max) = s.usage.filter(|(_, max)| *max > 0)?;
            let pct = (used * 100 / max) as f32;
            let label = format!("Context {pct:.0}%");
            let parts_desc: Vec<_> = (s.parts.iter())
                .map(|p| format!("{} {}", p.name, tokens(p.tokens)))
                .collect();
            let row = div()
                .id("chat.usage")
                .test_support()
                .aria_label(label)
                .aria_description(SharedString::from(parts_desc.join(", ")))
                .flex()
                .items_center()
                .justify_between()
                .gap(space::SM)
                .min_w_0()
                .child(div().flex_none().whitespace_nowrap().child("Context"))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(space::SM)
                        .child(
                            number(format!("{pct:.0}%"), pct >= 85., cx)
                                .flex_none()
                                .font_family(theme::mono(cx))
                                .whitespace_nowrap(),
                        )
                        .child(meter(pct, pct >= 85., cx)),
                );
            let counts = div()
                .min_w_0()
                .w_full()
                .truncate()
                .text_size(text::label())
                .font_family(theme::mono(cx))
                .child(format!("{} of {}", tokens(used), tokens(max)));
            let parts = s.parts.iter().enumerate().map(|(i, p)| {
                let count = tokens(p.tokens);
                let tip = SharedString::from(format!("{} {count}", p.name));
                div()
                    .id(("chat.usage.part", i))
                    .test_support()
                    .aria_label(tip.clone())
                    .tooltip(move |window, cx| tooltip(tip.clone(), window, cx))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(space::SM)
                    .min_w_0()
                    .w_full()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(p.name.clone().test_text(p.name.clone())),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font_family(theme::mono(cx))
                            .whitespace_nowrap()
                            .child(count.clone().test_text(count)),
                    )
            });
            Some(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .w_full()
                    .gap(space::XXS)
                    .child(row)
                    .child(counts)
                    .children(parts),
            )
        });
        let in_bar = |l: &&detached_core::backend::Limit| {
            low_limit(l)
                && match l.name.as_str() {
                    "Week" => show_week,
                    "5h" => show_5h,
                    name if show_fallback && fallback_limit == Some(name) => true,
                    _ => false,
                }
        };
        let windows = limits
            .iter()
            .filter(in_bar)
            .map(|l| ui::quota_meter(l, ui::QuotaLayout::Inline, cx))
            .collect::<Vec<_>>();
        let hidden_limit_warn = limits.iter().any(|l| !in_bar(&l) && low_limit(&l));
        let more_warn = (high_ctx && !show_ctx) || hidden_limit_warn;
        let limits = limits.iter().filter_map(|l| {
            let shown_inline = in_bar(&l);
            (!shown_inline || l.resets.is_some())
                .then(|| ui::quota_meter(l, ui::QuotaLayout::Menu { shown_inline }, cx))
        });
        let provider_info = locked_provider.map(|info| {
            let aria = account.map_or_else(|| p.name.to_owned(), |a| a.plan.clone());
            let tip = SharedString::from(info.clone());
            div()
                .id("chat.more.provider")
                .test_support()
                .aria_label(SharedString::from(aria))
                .aria_description(tip.clone())
                .tooltip(move |window, cx| tooltip(tip.clone(), window, cx))
                .min_w_0()
                .w_full()
                .truncate()
                .text_size(text::label())
                .text_color(t.muted)
                .child(info.clone().test_text(info))
        });
        let meters = div()
            .flex()
            .flex_col()
            .min_w_0()
            .w_full()
            .gap(size::GAP)
            .text_size(text::small())
            .text_color(t.muted)
            .children(provider_info)
            .children(usage)
            .children(limits);
        let more = self.messages(more, cx);
        let session = self.session.clone();
        let me = self.me.clone();
        let mut more = more
            .child(meters)
            .separator()
            .item("Save as default", move |window, cx| {
                super::command(&session, ChatAction::SaveDefaults, cx);
                me.update(cx, |this, cx| this.focus(window, cx)).ok();
            });
        if named_session && !show_workers {
            let chat = self.session.clone();
            let label = if worker_count > 0 {
                format!("Workers ({worker_count})")
            } else {
                "Workers".into()
            };
            more = more.item(label, move |window, cx| {
                crate::sessions::open_workers_for_chat(&chat, window, cx);
            });
        }
        if chat.can_continue_in_terminal(cx) {
            let chat = self.session.clone();
            more = more.item("Continue in terminal", move |window, cx| {
                super::session::continue_in_terminal(&chat, window, cx);
            });
        }
        let workers = show_workers.then(|| {
            let label = format!("Workers {worker_count}");
            ui::titled_action(
                ui::quiet_button("chat.workers.open", label.clone(), cx)
                    .h(size::control())
                    .px(size::CONTROL_PAD)
                    .text_size(text::small()),
                label,
                "chat.workers",
            )
            .test_support()
            .flex_none()
            .on_hint_click(cx.listener(|this, _, window, cx| {
                let chat = this.session.clone();
                crate::sessions::open_workers_for_chat(&chat, window, cx);
            }))
        });
        let empty = self.composer_empty(cx);
        let stop = (chat.can_stop(cx) && online).then(|| {
            ui::titled_action(ui::button("chat.stop", "Stop", cx), "Stop", "chat.stop")
                .test_support()
                .flex_none()
                .flex_row_reverse()
                .gap(space::SM)
                .child(Icon::Stop.size(px(12.)))
                .on_hint_click(cx.listener(|this, _, window, cx| {
                    super::stop(&this.session, window, cx);
                    this.focus(window, cx);
                }))
                .into_any_element()
        });
        let restart = (online && chat.can_restart(cx)).then(|| {
            let entry = chat
                .current()
                .map(|s| s.read(cx).entry_id().to_owned())
                .unwrap_or_default();
            ui::button("chat.restart", "Restart", cx)
                .role(Role::Button)
                .aria_label("Restart")
                .test_support()
                .flex_none()
                .on_hint_click(cx.listener(move |this, _, window, cx| {
                    super::command(
                        &this.session,
                        ChatAction::Restart {
                            entry: entry.clone(),
                        },
                        cx,
                    );
                    this.focus(window, cx);
                }))
        });
        let send_label = match s.map(kernel::session::Session::send_mode) {
            Some(SendMode::Steer) => "Steer",
            Some(SendMode::Queue) => "Queue",
            _ => "Send",
        };
        let send = {
            let send = ui::primary_button("chat.send", send_label, cx)
                .when(empty, |b| b.opacity(0.5))
                .flex_none()
                .min_w(size::send_min())
                .justify_center()
                .role(Role::Button)
                .aria_label(send_label)
                .flex_row_reverse()
                .gap(space::XS)
                .child(Icon::Up.size(px(12.)))
                .on_hint_click(cx.listener(|this, _, window, cx| {
                    this.send(window, cx);
                    this.focus(window, cx);
                }));
            let reading = self.attached.iter().any(|a| a.reading);
            ui::disabled(send, empty || terminal || reading || self.send_paused(cx))
                .test_support()
                .into_any_element()
        };
        let more_button = ui::titled(
            ui::icon_button("chat.more", Icon::More.size(px(14.)), cx)
                .relative()
                .when(more_warn, |b| {
                    b.child(
                        div()
                            .id("chat.more.alert")
                            .test_support()
                            .aria_label("Context or quota warning")
                            .absolute()
                            .top(space::XS)
                            .right(space::XS)
                            .child(ui::signal_dot(ui::Signal::Wait, cx)),
                    )
                }),
            "More",
        )
        .test_support();
        let provider = self.provider(&preset, window, cx);
        let pickers: Vec<_> = (inline.into_iter().chain([modes]))
            .map(|(id, title, value, tip, menu)| picker(id, title, value, tip, menu, window, cx))
            .collect();
        let more = (more.button("chat.more.menu", more_button, window, cx))
            .anchor(Anchor::BottomLeft)
            .flex_none();
        let pickers = div()
            .flex()
            .flex_initial()
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .gap(size::GAP)
            .children(provider)
            .children(pickers);
        let left = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(size::GAP)
            .child(pickers)
            .child(more);
        let end = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(size::GAP)
            .children(ctx)
            .children(windows)
            .children(workers)
            .children(stop)
            .children(restart)
            .when(terminal, |bar| {
                bar.child(div().flex_none().whitespace_nowrap().child("In terminal"))
            })
            .child(send);
        div()
            .flex()
            .items_center()
            .gap(size::GAP)
            .text_size(text::small())
            .when(online, |d| d.child(left))
            .when(!online, |d| {
                d.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child("Waiting for host"),
                )
            })
            .child(end)
    }

    fn provider(
        &self,
        preset: &Preset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = theme(cx);
        let chat = self.session.read(cx);
        if !chat.is_new(cx) {
            return None;
        }
        let p = chat.provider;
        let account = chat
            .current()
            .map(|s| s.read(cx))
            .filter(|s| !matches!(s.state, State::Ended(_)))
            .and_then(|s| s.account.as_ref())
            .or_else(|| preset.providers.get(p.id)?.account.as_ref());
        let name = div()
            .id("chat.name")
            .test_support()
            .aria_label(p.name)
            .child(p.name);
        let label = div()
            .id("chat.provider")
            .test_support()
            .flex()
            .flex_none()
            .when_some(account, |d, a| {
                let tip = SharedString::from(match &a.email {
                    Some(e) => format!("{} · {e}", a.plan),
                    None => a.plan.clone(),
                });
                d.aria_label(SharedString::from(a.plan.clone()))
                    .tooltip(move |window, cx| tooltip(tip.clone(), window, cx))
            })
            .child(name);
        if chat.is_mirror() {
            let config = kernel::chat::provider_config_in(chat.scope(), cx);
            let menu = detached_core::adapters::PROVIDERS
                .into_iter()
                .filter(|p| config.shows(p))
                .fold(DrawnMenu::default(), |menu, provider| {
                    let chat = self.session.clone();
                    menu.item(provider.name, move |_, cx| {
                        super::command(&chat, ChatAction::Provider(provider.id.into()), cx);
                    })
                    .checked(p.id == provider.id)
                });
            return Some(
                menu.button(
                    "chat.host.provider",
                    ui::icon_button("chat.provider.pick", label, cx),
                    window,
                    cx,
                )
                .anchor(Anchor::BottomLeft)
                .flex_none()
                .into_any_element(),
            );
        }
        let rows = provider_rows(cx);
        let manage = rows.len();
        let current = rows.iter().position(|(o, ..)| o.id == p.id);
        let initial = current.filter(|&i| rows[i].2).unwrap_or(manage);
        let selected = self.menu;
        let trigger = ui::icon_button("chat.provider.pick", label, cx)
            .role(Role::Button)
            .aria_label(SharedString::from(format!("Agent {}", p.name)))
            .aria_expanded(selected.is_some())
            .test_support()
            .text_color(t.fg)
            .track_focus(&self.provider_focus.clone().tab_stop(true))
            .child(Icon::Down.size(size::CHEVRON))
            .on_hint_click(cx.listener(move |this, _, window, cx| {
                if let Some(i) = selected {
                    this.choose_provider(i, window, cx);
                } else {
                    this.provider_focus.focus(window, cx);
                    this.menu = Some(initial);
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                let Some(i) = this.menu else {
                    return;
                };
                let down = match e.keystroke.key.as_str() {
                    "up" => false,
                    "down" => true,
                    _ => return,
                };
                let rows = provider_rows(cx);
                let n = rows.len() + 1;
                if let Some(next) = (1..=n)
                    .map(|step| {
                        if down {
                            (i + step) % n
                        } else {
                            (i + n - step) % n
                        }
                    })
                    .find(|&i| rows.get(i).is_none_or(|r| r.2))
                {
                    this.menu = Some(next);
                }
                cx.stop_propagation();
                cx.notify();
            }));
        let row = |i, label: &'static str, status: &'static str, enabled: bool, checked: bool| {
            let button = Button::new(("chat.agent", i))
                .role(Role::MenuItem)
                .accessibility_label(label)
                .aria_description(status)
                .aria_selected(checked)
                .focusable(false)
                .disabled(!enabled)
                .flex_none()
                .h(size::option())
                .px(theme::GAP)
                .gap(size::GAP)
                .justify_start()
                .whitespace_nowrap()
                .overflow_hidden()
                .rounded(radius::ITEM)
                .when(selected == Some(i) && enabled, |d| d.bg(t.popover_selected))
                .when(enabled, |d| d.hover(|s| s.bg(t.hover)))
                .when(!enabled, |d| d.text_color(t.muted))
                .child(
                    div()
                        .flex_none()
                        .w(size::CHECK)
                        .children(checked.then(|| Icon::Check.size(size::CHECK))),
                )
                .child(div().min_w_0().truncate().child(label))
                .child(div().flex_1())
                .child(
                    div()
                        .flex_none()
                        .text_color(t.muted)
                        .child(status.test_text(status)),
                );
            ui::key_hints::hint_button(
                button,
                label,
                enabled,
                cx.listener(move |this, _, window, cx| this.choose_provider(i, window, cx)),
            )
        };
        Some(
            ui::popup(
                "chat.provider.menu",
                trigger,
                selected.map(|_| {
                    div()
                        .id("chat.provider.options")
                        .test_support()
                        .role(Role::Menu)
                        .flex()
                        .flex_1()
                        .flex_col()
                        .min_h_0()
                        .overflow_y_scroll()
                        .px(size::GAP)
                        .min_w(size::menu())
                        .children(
                            rows.into_iter()
                                .enumerate()
                                .map(|(i, (o, status, enabled))| {
                                    row(i, o.name, status, enabled, Some(i) == current)
                                }),
                        )
                        .child(div().h(size::LINE).my(size::GAP).bg(t.line))
                        .child(row(manage, "Manage agents…", "", true, false))
                        .into_any_element()
                }),
                self.close_menu(),
                window,
                cx,
            )
            .anchor(Anchor::BottomLeft)
            .flex_none()
            .into_any_element(),
        )
    }

    fn close_menu(&self) -> impl Fn(&mut Window, &mut App) + use<> {
        let me = self.me.clone();
        move |_, cx| {
            me.update(cx, |this, cx| {
                this.menu = None;
                cx.notify();
            })
            .ok();
        }
    }

    fn choose_provider(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let rows = provider_rows(cx);
        match rows.get(i) {
            Some((p, _, true)) => {
                self.session.update(cx, |s, cx| s.set_provider(p, cx));
                self.focus(window, cx);
            }
            None => crate::settings::open(cx, "agents"),
            _ => return,
        }
        self.menu = None;
        cx.notify();
    }

    /// The groups this chat's agent can message, and whether new messages wake it, in `menu`.
    fn messages(&self, menu: DrawnMenu, cx: &App) -> DrawnMenu {
        let chat = self.session.read(cx);
        let menu = menu.section("Messages between agents");
        let Some(m) = Messages::in_scope(chat.scope(), cx) else {
            return menu;
        };
        let run = chat.current().map(|s| s.read(cx));
        let id = run.and_then(|s| s.id.as_deref());
        let mine = id.and_then(|id| m.group(id));
        let wake = id.is_some_and(|id| m.saved.wake.contains(id));
        let on = id.is_some() && super::connected(chat, cx);
        let entry = run.map(|s| s.entry_id().to_owned()).unwrap_or_default();
        let edit = |action: MessageAction| {
            let (entry, chat, me) = (entry.clone(), self.session.clone(), self.me.clone());
            move |window: &mut Window, cx: &mut App| {
                super::command(
                    &chat,
                    ChatAction::Messages {
                        entry: entry.clone(),
                        action: action.clone(),
                    },
                    cx,
                );
                me.update(cx, |this, cx| this.focus(window, cx)).ok();
            }
        };
        let mut menu = menu;
        for g in m.saved.groups.iter().filter(|g| Some(*g) != mine) {
            let label = format!("Join {} ({})", g.name, g.members.len());
            menu = menu.item_if(on, label, edit(MessageAction::Join(Some(g.name.clone()))));
        }
        let fresh = m.fresh_name();
        menu = menu.item_if(
            on,
            format!("New group: {fresh}"),
            edit(MessageAction::NewGroup),
        );
        if let Some(g) = mine {
            menu = menu.item_if(
                on,
                format!("Leave {}", g.name),
                edit(MessageAction::Join(None)),
            );
        }
        menu.item_if(
            on && chat.live(cx).is_some(),
            "Wake on messages",
            edit(MessageAction::Wake(!wake)),
        )
        .checked(wake)
    }

    fn markdown(&mut self, at: At, cx: &mut Context<Self>) {
        let mut update = None;
        let create = {
            let chat = self.session.read(cx);
            let Some(session) = chat.sessions.get(at.0) else {
                return;
            };
            let s = session.read(cx);
            let Some(Item::Text(text)) = s.items.get(at.1) else {
                return;
            };
            let key = (session.entity_id(), at.1);
            let s_rev = s.structure_rev();
            let l_rev = s.last_item_rev();
            let is_last = at.1 + 1 == s.items.len();
            if let Some(entry) = self.texts.touch_mut(&key) {
                let same = entry.structure_rev == s_rev
                    && (!is_last || entry.last_item_rev == l_rev)
                    && entry.source.len() == text.len();
                if same {
                    return;
                }
                #[cfg(test)]
                {
                    *self.markdown_checks.entry(at).or_default() += 1;
                }
                entry.structure_rev = s_rev;
                entry.last_item_rev = l_rev;
                if entry.source.as_str() == text {
                    return;
                }
                let source = SharedString::from(text.clone());
                entry.source = source.clone();
                update = Some((entry.md.clone(), source));
                None
            } else {
                Workspace::get(cx)
                    .scope_in(chat.scope())
                    .cloned()
                    .map(|scope| {
                        (
                            key,
                            scope,
                            chat.repo.clone(),
                            SharedString::from(text.clone()),
                            s_rev,
                            l_rev,
                        )
                    })
            }
        };
        if let Some((md, source)) = update {
            #[cfg(test)]
            {
                *self.markdown_updates.entry(at).or_default() += 1;
            }
            md.update(cx, |md, cx| md.set_text(source, cx));
            return;
        }
        let Some((key, scope, repo, source, s_rev, l_rev)) = create else {
            return;
        };
        let links = Links::Agent {
            folder: repo.into(),
            rev: None,
        };
        let opts = markdown_options_in(scope, links, MarkdownMode::Chat, true);
        let md = cx.new(|cx| Markdown::new(source.clone(), opts, cx));
        self.texts.insert(
            key,
            CachedText {
                source,
                md,
                structure_rev: s_rev,
                last_item_rev: l_rev,
            },
        );
    }

    fn transcript(&mut self, cx: &App) -> Rc<Transcript> {
        let chat = self.session.read(cx);
        if let Some(transcript) = &self.transcript
            && transcript.earlier == self.earlier
            && transcript.stamp.len() == chat.sessions.len()
            && transcript
                .stamp
                .iter()
                .zip(&chat.sessions)
                .all(|(want, s)| *want == session_stamp(s, cx))
        {
            return transcript.clone();
        }
        #[cfg(test)]
        {
            self.transcript_builds += 1;
        }
        let stamp = chat.sessions.iter().map(|s| session_stamp(s, cx)).collect();
        self.texts.retain(|(id, i), _| {
            chat.sessions
                .iter()
                .find(|s| s.entity_id() == *id)
                .is_some_and(|s| matches!(s.read(cx).items.get(*i), Some(Item::Text(_))))
        });
        self.expanded_thoughts.retain(|(id, i)| {
            chat.sessions
                .iter()
                .find(|s| s.entity_id() == *id)
                .is_some_and(|s| matches!(s.read(cx).items.get(*i), Some(Item::Thought(_))))
        });
        let feed: Vec<_> = chat.feed(cx).collect();
        let foldable = |at: At, it: &Item| match it {
            Item::Tool(t) => t.status.as_deref() != Some("denied"),
            Item::Thought(_) => !is_streaming_thought(chat, at, cx),
            _ => false,
        };
        let cut = chat.cleared(&feed, cx);
        let open = cut.is_some() && self.earlier == cut;
        let mut divider = cut.is_some();
        let mut out = vec![];
        let mut push = |i: usize, row: Row| {
            if Some(i) == cut && std::mem::take(&mut divider) {
                out.push(Row::Divider(i));
            }
            out.push(row);
        };
        let mut i = cut.filter(|_| !open).unwrap_or(0);
        while i < feed.len() {
            if matches!(feed[i].1, Item::Changes { .. } | Item::Docs { .. }) {
                let (from, session) = (i, feed[i].0.0);
                while let Some((_, item)) = feed.get(i).filter(|(at, _)| at.0 == session) {
                    match item {
                        Item::Changes { .. } => {}
                        Item::Docs { .. } => push(i, Row::Docs(i)),
                        _ => break,
                    }
                    i += 1;
                }
                if matches!(feed.get(i), Some((at, Item::End { .. })) if at.0 == session) {
                    i += 1;
                }
                push(from, Row::Changes(from));
                continue;
            }
            let run = feed[i..]
                .iter()
                .enumerate()
                .take_while(|&(off, (at, it))| {
                    (off == 0 || Some(i + off) != cut) && foldable(*at, it)
                })
                .count();
            let has_tool = feed[i..i + run]
                .iter()
                .any(|(_, it)| matches!(it, Item::Tool(_)));
            if run >= 2 && has_tool {
                push(i, Row::Group(i, run));
                i += run;
            } else {
                push(i, Row::Item(i));
                i += 1;
            }
        }
        if chat.is_mirror() {
            let mut index = feed.len();
            if let Some(session) = chat.current() {
                for (text, chips) in session.read(cx).queued() {
                    out.push(Row::Queued(index, text, chips));
                    index += 1;
                }
            }
            self.outgoing
                .retain(|entry| !entry.read(cx).in_transcript(chat, cx));
            for entry in &self.outgoing {
                if entry.read(cx).status(chat, cx) != Status::Queued {
                    out.push(Row::Outgoing(index, entry.clone()));
                    index += 1;
                }
            }
        }
        let transcript = Rc::new(Transcript {
            stamp,
            earlier: self.earlier,
            items: feed.into_iter().map(|(at, _)| at).collect(),
            rows: out,
        });
        self.transcript = Some(transcript.clone());
        transcript
    }

    fn collect_item_focus(&self, at: At, cx: &App, specs: &mut Vec<FocusSpec>) {
        let chat = self.session.read(cx);
        let Some(session) = chat.sessions.get(at.0) else {
            return;
        };
        let session_id = session.entity_id();
        let Some(item) = session.read(cx).items.get(at.1) else {
            return;
        };
        match item {
            Item::Tool(tool) if tool.status.as_deref() != Some("denied") => {
                if let Some(loc) = self.file_of(&kind(tool), &title(tool), tool, cx) {
                    specs.push(FocusSpec {
                        key: format!("chat.tool.focus.{session_id:?}.{}", at.1),
                        tab: true,
                        reveal: Some(PathBuf::from(ui::menu::checkout_path(&loc.repo, &loc.path))),
                    });
                }
            }
            Item::Ask { id, tool, .. } => {
                if let Some(loc) = self.file_of(&kind(tool), &title(tool), tool, cx) {
                    specs.push(FocusSpec {
                        key: format!("chat.ask.focus.{id}"),
                        tab: false,
                        reveal: Some(PathBuf::from(ui::menu::checkout_path(&loc.repo, &loc.path))),
                    });
                }
            }
            Item::Attached(chips) => {
                for (j, c) in chips.iter().enumerate() {
                    if let Some(saved) = &c.saved {
                        specs.push(FocusSpec {
                            key: format!("chat.attachment.focus.{session_id:?}.{}.{j}", at.1),
                            tab: true,
                            reveal: Some(saved.clone()),
                        });
                    }
                }
            }
            _ => {}
        }
    }

    fn prepare_item_focus(
        &self,
        at: At,
        window: &mut Window,
        cx: &mut App,
    ) -> HashMap<String, FocusHandle> {
        let text_reveal = {
            let chat = self.session.read(cx);
            chat.sessions.get(at.0).and_then(|session| {
                matches!(session.read(cx).items.get(at.1), Some(Item::Text(_))).then_some(())?;
                let entry = self.texts.get(&(session.entity_id(), at.1))?;
                Some((
                    entry.md.read(cx).focus_handle(cx),
                    entry.md.downgrade(),
                    PathBuf::from(&chat.repo),
                    chat.scope().is_local(),
                ))
            })
        };
        if let Some((md_focus, md, folder, local)) = text_reveal {
            if local {
                files::bind_reveal(&md_focus, RevealTarget::AgentLink { md, folder }, cx);
            } else {
                files::unbind_reveal(&md_focus, cx);
            }
            return HashMap::new();
        }
        let (local, specs) = {
            let mut specs = Vec::new();
            self.collect_item_focus(at, cx, &mut specs);
            (self.session.read(cx).scope().is_local(), specs)
        };
        bind_focus(specs, local, window, cx)
    }

    fn prepare_group_focus(
        &self,
        i: usize,
        n: usize,
        feed: &[At],
        window: &mut Window,
        cx: &mut App,
    ) -> HashMap<String, FocusHandle> {
        let (local, specs) = {
            let chat = self.session.read(cx);
            let mut specs = Vec::new();
            let mut key = None;
            let mut status = ToolState::Done;
            for j in i..i + n {
                let Some(&at) = feed.get(j) else { continue };
                let Some(Item::Tool(tool)) = chat
                    .sessions
                    .get(at.0)
                    .and_then(|s| s.read(cx).items.get(at.1))
                else {
                    continue;
                };
                if key.is_none() {
                    key = Some(tool.id.as_str());
                }
                status = status.max(self.tool_state(at, tool, cx));
            }
            let open =
                key.is_some_and(|k| self.toggled.contains(k) != (status >= ToolState::Failed));
            if open {
                for j in i..i + n {
                    if let Some(&at) = feed.get(j) {
                        self.collect_item_focus(at, cx, &mut specs);
                    }
                }
            }
            (chat.scope().is_local(), specs)
        };
        bind_focus(specs, local, window, cx)
    }

    fn prepare_changes_focus(
        &self,
        from: usize,
        feed: &[At],
        window: &mut Window,
        cx: &mut App,
    ) -> HashMap<String, FocusHandle> {
        let (local, specs) = {
            let chat = self.session.read(cx);
            let mut specs = Vec::new();
            if let Some(&first) = feed.get(from) {
                let session_ix = first.0;
                let mut j = from;
                while let Some(&at) = feed.get(j).filter(|at| at.0 == session_ix) {
                    let Some(session) = chat.sessions.get(at.0) else {
                        break;
                    };
                    let session_id = session.entity_id();
                    match session.read(cx).items.get(at.1) {
                        Some(Item::Changes { repo, files, .. }) => {
                            if self.changed_files.contains(&at) {
                                for (k, f) in files.iter().enumerate() {
                                    let reveal = (status_of(f) != ui::Status::Deleted).then(|| {
                                        PathBuf::from(ui::menu::checkout_path(repo, &f.path))
                                    });
                                    specs.push(FocusSpec {
                                        key: format!("chat.file.focus.{session_id:?}.{}.{k}", at.1),
                                        tab: true,
                                        reveal,
                                    });
                                }
                            }
                        }
                        Some(Item::Docs { .. }) => {}
                        _ => break,
                    }
                    j += 1;
                }
            }
            (chat.scope().is_local(), specs)
        };
        bind_focus(specs, local, window, cx)
    }

    fn transcript_row(
        &mut self,
        row: Row,
        feed: &[At],
        pane_h: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = match row {
            Row::Outgoing(i, entry) => return self.outgoing_row(i, &entry, cx),
            Row::Queued(i, text, chips) => {
                let names = chips.into_iter().map(|c| c.name).collect();
                return self.delivery_row(i, text, names, (Status::Queued, None), Vec::new(), cx);
            }
            Row::Divider(cut) => return self.divider(cut, cx),
            other => other,
        };
        let focus = match &row {
            Row::Item(i) => {
                if let Some(&at) = feed.get(*i) {
                    self.markdown(at, cx);
                    self.prepare_item_focus(at, window, cx)
                } else {
                    HashMap::new()
                }
            }
            Row::Group(i, n) => self.prepare_group_focus(*i, *n, feed, window, cx),
            Row::Changes(from) => self.prepare_changes_focus(*from, feed, window, cx),
            _ => HashMap::new(),
        };
        let ctx = RowCtx { pane_h, focus };
        let cx: &App = cx;
        let window: &Window = window;
        let chat = self.session.read(cx);
        let peek = |j: usize| {
            let &at = feed.get(j)?;
            Some((at, chat.sessions.get(at.0)?.read(cx).items.get(at.1)?))
        };
        let (i, el) = match row {
            Row::Item(i) => {
                let Some((at, item)) = peek(i) else {
                    return div().into_any_element();
                };
                let el = self.item(i, (at, item), false, &ctx, window, cx);
                let (session, index) = at;
                let state = chat
                    .is_mirror()
                    .then(|| chat.sessions[session].read(cx).prompt_state_at(index))
                    .flatten();
                let el = match state {
                    Some(state) => div()
                        .flex()
                        .flex_col()
                        .child(el)
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .child(Status::from(state).label(i, cx)),
                        )
                        .into_any_element(),
                    None => el,
                };
                (i, el)
            }
            Row::Group(i, n) => {
                let entries: Vec<_> = (i..i + n).filter_map(|j| peek(j).map(|e| (j, e))).collect();
                (i, self.group(&entries, &ctx, window, cx))
            }
            Row::Docs(i) => match peek(i) {
                Some((_, Item::Docs { repo, needs })) => (i, self.docs(i, repo, needs, cx)),
                _ => return div().into_any_element(),
            },
            Row::Changes(from) => match self.changes_row(from, feed, &ctx, window, cx) {
                Some(el) => (from, el),
                None => return div().into_any_element(),
            },
            Row::Outgoing(..) | Row::Queued(..) | Row::Divider(..) => unreachable!(),
        };
        let gap = row_gap(
            i.checked_sub(1).and_then(peek).map(|(_, it)| it),
            peek(i).map(|(_, it)| it),
        );
        let el = div().flex().flex_col().pt(gap).child(el);
        match i >= self.seen {
            true => ui::appear(("chat.in", i), el, 4., ui::motion::BASE).into_any_element(),
            false => el.into_any_element(),
        }
    }

    fn changes_row(
        &self,
        from: usize,
        feed: &[At],
        ctx: &RowCtx,
        window: &Window,
        cx: &App,
    ) -> Option<AnyElement> {
        let &(session, _) = feed.get(from)?;
        let chat = self.session.read(cx);
        let peek = |j: usize| {
            let &at = feed.get(j)?;
            Some((at, chat.sessions.get(at.0)?.read(cx).items.get(at.1)?))
        };
        let muted = theme(cx).muted;
        let mut i = from;
        let mut changes = Vec::new();
        while let Some((at, item)) = peek(i).filter(|(at, _)| at.0 == session) {
            match item {
                Item::Changes { .. } => changes.push(self.changes(i, at, item, ctx, cx)),
                Item::Docs { .. } => {}
                _ => break,
            }
            i += 1;
        }
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .min_w_0()
            .gap(size::GAP);
        let mut separator = false;
        if let Some((at, item @ Item::End { .. })) = peek(i).filter(|(at, _)| at.0 == session) {
            row = row.child(self.item(i, (at, item), false, ctx, window, cx));
            separator = true;
        }
        let mut details = Vec::new();
        for (summary, detail) in changes {
            row = row
                .when(separator, |row| {
                    row.child(div().text_color(muted).child("·"))
                })
                .child(summary);
            separator = true;
            details.extend(detail);
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(space::XS)
                .child(row)
                .children(details)
                .into_any_element(),
        )
    }

    /// "Context cleared" over the last `/clear`, folding what came before it.
    fn divider(&self, cut: usize, cx: &App) -> AnyElement {
        let open = self.earlier == Some(cut);
        let t = theme(cx);
        let me = self.me.clone();
        let action = if open { "Hide earlier" } else { "Show earlier" };
        let rule = || div().flex_1().h(px(1.)).bg(t.line);
        ui::pressable("chat.earlier")
            .test_support()
            .role(Role::Button)
            .aria_label(action)
            .flex()
            .items_center()
            .gap(space::MD)
            .when(open, |d| d.pt(space::XXL))
            .text_size(text::label())
            .text_color(t.muted)
            .cursor_pointer()
            .hover(|s| s.text_color(t.fg))
            .on_hint_click(move |_, _, cx| {
                _ = me.update(cx, |v, cx| {
                    v.earlier = (!open).then_some(cut);
                    v.transcript = None;
                    cx.notify();
                })
            })
            .child(rule())
            .child(format!("Context cleared · {action}"))
            .child(rule())
            .into_any_element()
    }

    /// Interleaved tools and thoughts: collapsed once done, open while running or failed.
    fn group(
        &self,
        entries: &[(usize, (At, &Item))],
        ctx: &RowCtx,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let Some(&(first, _)) = entries.first() else {
            return div().into_any_element();
        };
        let Some(key) = entries.iter().find_map(|(_, (_, item))| match item {
            Item::Tool(tool) => Some(tool.id.clone()),
            _ => None,
        }) else {
            return div().into_any_element();
        };
        let t = theme(cx);
        let mut status = ToolState::Done;
        let mut counts: Vec<(String, usize)> = vec![];
        let mut actions = 0usize;
        let mut thoughts = 0usize;
        for &(_, (at, item)) in entries {
            match item {
                Item::Tool(tool) => {
                    actions += 1;
                    status = status.max(self.tool_state(at, tool, cx));
                    let name = kind(tool);
                    match counts.iter_mut().find(|(n, _)| *n == name) {
                        Some((_, c)) => *c += 1,
                        None => counts.push((name, 1)),
                    }
                }
                Item::Thought(_) => thoughts += 1,
                _ => {}
            }
        }
        let open = self.toggled.contains(&key) != (status >= ToolState::Failed);
        let names = counts
            .iter()
            .map(|(n, c)| match c {
                1 => n.to_string(),
                c => format!("{n} ×{c}"),
            })
            .collect::<Vec<_>>()
            .join(", ");
        let action_word = if actions == 1 { "action" } else { "actions" };
        let summary = match thoughts {
            0 => format!("{actions} {action_word} · {names}"),
            1 => format!("{actions} {action_word} · {names} · 1 thought"),
            n => format!("{actions} {action_word} · {names} · {n} thoughts"),
        };
        let header = ui::pressable(("chat.group", first))
            .test_support()
            .role(Role::Button)
            .aria_label(SharedString::from(summary.clone()))
            .aria_description(status.label())
            .min_w_0()
            .overflow_hidden()
            .h(size::status())
            .gap(space::SM)
            .px(space::MD)
            .rounded(radius::WIDGET)
            .text_size(text::small())
            .text_color(t.muted)
            .cursor_pointer()
            .hover(|s| s.bg(t.hover).text_color(t.fg))
            .on_hint_click({
                let me = self.me.clone();
                move |_, _, cx| {
                    me.update(cx, |this, cx| {
                        if !this.toggled.remove(&key) {
                            this.toggled.insert(key.clone());
                        }
                        cx.notify();
                    })
                    .ok();
                }
            })
            .child(status.icon(cx))
            .child(div().flex_1().min_w_0().truncate().child(summary))
            .child(ui::icon_slot(
                if open { Icon::Down } else { Icon::Chevron }.size(control::SMALL_ICON),
            ));
        let lines = open.then(|| {
            let children: Vec<_> = entries
                .iter()
                .map(|&(i, (at, item))| self.item(i, (at, item), true, ctx, window, cx))
                .collect();
            div()
                .flex()
                .flex_col()
                .gap(space::XXS)
                .ml(space::MD)
                .pl(space::SM)
                .border_l_1()
                .border_color(t.line)
                .children(children)
        });
        div()
            .flex()
            .flex_col()
            .gap(space::XS)
            .child(header)
            .children(lines)
            .into_any_element()
    }

    fn tool_state(&self, (k, i): At, tool: &Tool, cx: &App) -> ToolState {
        let s = self.session.read(cx).sessions[k].read(cx);
        match tool.status.as_deref() {
            Some("completed") => ToolState::Done,
            Some("failed") => ToolState::Failed,
            _ if i >= s.history && s.state == State::Running => ToolState::Running,
            _ => ToolState::Unknown,
        }
    }

    fn row(&self, i: usize, label: impl Into<SharedString>) -> ObservedElement<Stateful<Div>> {
        div()
            .id(("chat.item", i))
            .test_support()
            .aria_label(label)
            .w_full()
            .min_w_0()
    }

    fn user_bubble(&self, i: usize, label: String, cx: &App) -> ObservedElement<Stateful<Div>> {
        let t = theme(cx);
        self.row(i, label)
            .w_auto()
            .max_w(relative(0.85))
            .px(space::LG)
            .py(space::MD)
            .rounded(radius::FIELD)
            .bg(t.user_bg)
            .text_color(t.fg)
            .text_size(theme::doc::body())
            .line_height(relative(theme::doc::LINE_HEIGHT))
    }

    fn user(&self, i: usize, text: String, cx: &App) -> AnyElement {
        div()
            .flex()
            .justify_end()
            .child(self.user_bubble(i, format!("You: {text}"), cx).child(text))
            .into_any_element()
    }

    fn item(
        &self,
        i: usize,
        (at, item): (At, &Item),
        grouped: bool,
        ctx: &RowCtx,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let t = theme(cx);
        let first_line = |text: String| match text.split_once('\n') {
            Some((first, _)) => format!("{}…", first.trim_end()),
            None => text,
        };
        let mono_font = theme::mono(cx);
        let line = |label: String, icon: AnyElement, name: String, detail: String| {
            let detail = SharedString::from(detail);
            let name = SharedString::from(name);
            let name_tip = name.clone();
            self.row(i, label)
                .flex()
                .items_center()
                .overflow_hidden()
                .h(size::status())
                .gap(space::SM)
                .when(!grouped, |d| d.px(space::MD))
                .rounded(radius::WIDGET)
                .text_size(text::small())
                .text_color(t.muted)
                .child(icon)
                .child(
                    div()
                        .id(("chat.tool.name", i))
                        .test_support()
                        .flex_shrink(1.)
                        .max_w(size::tool_name_max())
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .tooltip(move |window, cx| Tooltip::new(name_tip.clone()).build(window, cx))
                        .child(name),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(mono_font.clone())
                        .child(detail.clone().test_text(detail)),
                )
        };
        let session = self.session.read(cx).sessions[at.0].entity_id();
        let local = self.session.read(cx).scope().is_local();
        match item {
            Item::User(text) => self.user(i, text.clone(), cx),
            Item::Text(text) => {
                let (label, md, body) = match self.texts.get(&(session, at.1)) {
                    Some(entry) => (
                        entry.source.clone(),
                        Some(entry.md.clone()),
                        entry.md.clone().into_any_element(),
                    ),
                    None => {
                        let source = SharedString::from(text.clone());
                        let body = div().max_w(size::PROSE).child(source.clone());
                        (source, None, body.into_any_element())
                    }
                };
                let folder = PathBuf::from(&self.session.read(cx).repo);
                let scope_id = self.session.read(cx).scope().clone();
                let mut row = self
                    .row(i, label)
                    .text_size(theme::doc::body())
                    .line_height(relative(theme::doc::LINE_HEIGHT))
                    .text_color(t.fg)
                    .child(body);
                if let Some(md) = md {
                    let bounds =
                        Rc::new(std::cell::Cell::new(gpui_kit::Bounds::<Pixels>::default()));
                    let record = bounds.clone();
                    row = row
                        .relative()
                        .on_key_down(move |e, window, cx| {
                            if ui::menu::is_trigger(e)
                                && let Some(url) = files::first_agent_file_link(md.read(cx).links())
                                && let Some(scope) = Workspace::get(cx).scope_in(&scope_id).cloned()
                                && let Some(menu) = files::agent_link_menu(
                                    scope,
                                    folder.clone(),
                                    None,
                                    true,
                                    url.to_owned(),
                                    cx,
                                )
                            {
                                let b = bounds.get();
                                menu.show(
                                    gpui_kit::point(b.left() + space::MD, b.bottom()),
                                    window,
                                    cx,
                                );
                                cx.stop_propagation();
                            }
                        })
                        .child(
                            canvas(move |b, _, _| record.set(b), |_, _, _, _| {})
                                .absolute()
                                .inset_0(),
                        );
                }
                row.into_any_element()
            }
            Item::Thought(text) => {
                let chat = self.session.read(cx);
                let streaming = is_streaming_thought(chat, at, cx);
                let thought_key = (session, at.1);
                let expanded = self.expanded_thoughts.contains(&thought_key);
                let preview = first_line(text.trim().to_owned());
                let me = self.me.clone();
                let header = ui::pressable(("chat.thought", i))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(if streaming { "Thinking" } else { "Thought" })
                    .aria_expanded(expanded)
                    .min_w_0()
                    .overflow_hidden()
                    .h(size::status())
                    .gap(space::SM)
                    .when(!grouped, |d| d.px(space::MD))
                    .rounded(radius::WIDGET)
                    .text_size(text::small())
                    .text_color(t.muted)
                    .cursor_pointer()
                    .hover(|s| s.bg(t.hover).text_color(t.fg))
                    .on_hint_click(move |_, _, cx| {
                        me.update(cx, |this, cx| {
                            if !this.expanded_thoughts.remove(&thought_key) {
                                this.expanded_thoughts.insert(thought_key);
                            }
                            cx.notify();
                        })
                        .ok();
                    })
                    .child(ui::icon_slot(
                        if expanded { Icon::Down } else { Icon::Chevron }.size(control::SMALL_ICON),
                    ))
                    .child(
                        div()
                            .id(("chat.thought.label", i))
                            .test_support()
                            .flex_none()
                            .min_w(size::thought_label_min())
                            .font_weight(FontWeight::MEDIUM)
                            .child(if streaming { "Thinking…" } else { "Thought" }),
                    )
                    .when(!expanded && !streaming && !preview.is_empty(), |d| {
                        d.child(div().flex_1().min_w_0().truncate().italic().child(preview))
                    });
                let body = if expanded {
                    Some(text.clone())
                } else if streaming {
                    Some(thought_tail(text, 4))
                } else {
                    None
                }
                .filter(|b| !b.trim().is_empty());
                let line_h = theme::scale(px(18.));
                self.row(i, format!("Thinking: {text}"))
                    .flex()
                    .flex_col()
                    .gap(space::XS)
                    .child(header)
                    .children(body.map(|body| {
                        div()
                            .id(("chat.thought.body", i))
                            .test_support()
                            .aria_label(SharedString::from(body.clone()))
                            .ml(space::MD)
                            .pl(space::SM)
                            .border_l_1()
                            .border_color(t.line)
                            .text_size(text::small())
                            .line_height(line_h)
                            .text_color(t.muted)
                            .italic()
                            .whitespace_normal()
                            .when(!expanded && streaming, |d| {
                                d.max_h(line_h * 4.).overflow_hidden()
                            })
                            .child(body)
                    }))
                    .into_any_element()
            }
            Item::Tool(tool) if tool.status.as_deref() == Some("denied") => {
                let icon = ui::icon_slot(Icon::Close.size(control::SMALL_ICON)).into_any_element();
                let name = kind(tool);
                let output = output(tool);
                let reason = output
                    .lines()
                    .map(str::trim)
                    .find(|s| !s.is_empty())
                    .unwrap_or_default();
                let label = format!("Blocked {name}: {reason}");
                line(label, icon, format!("Blocked {name}"), reason.into()).into_any_element()
            }
            Item::Tool(tool) => {
                let (name, raw_detail, output) = (kind(tool), title(tool), output(tool));
                let file = self.file_of(&name, &raw_detail, tool, cx);
                let line_detail = first_line(raw_detail);
                let checkout = file
                    .as_ref()
                    .map(|loc| loc.repo.as_str())
                    .unwrap_or_else(|| self.session.read(cx).repo.as_str());
                let (full_detail, shown_detail) = if is_command_tool(tool) {
                    (line_detail.clone(), line_detail)
                } else {
                    let full = crate::util::short_text_paths(&line_detail, Some(checkout), None);
                    let shown = if full.chars().count() > 72 {
                        crate::util::short_text_paths(&line_detail, Some(checkout), Some(72))
                    } else {
                        full.clone()
                    };
                    (full, shown)
                };
                let status = self.tool_state(at, tool, cx);
                let label = format!("{name} {full_detail} {}", status.label());
                let shown = self.outputs.contains(&tool.id);
                let key = tool.id.clone();
                let stats = tool.lines.map(|(add, del)| {
                    div()
                        .flex()
                        .flex_none()
                        .gap(space::XS)
                        .font_family(theme::mono(cx))
                        .child(div().text_color(t.success).child(format!("+{add}")))
                        .child(div().text_color(t.error).child(format!("−{del}")))
                });
                let row_focus = file.as_ref().and_then(|_| {
                    ctx.focus
                        .get(&format!("chat.tool.focus.{session:?}.{}", at.1))
                        .cloned()
                });
                let row_focused = row_focus.as_ref().is_some_and(|f| f.is_focused(window));
                let open = file.clone().map(|loc| {
                    ui::quiet_button(("chat.tool.open", i), "Open", cx)
                        .test_support()
                        .role(Role::Button)
                        .aria_label("Open")
                        .flex_none()
                        .h(theme::scale(px(20.)))
                        .px(space::SM)
                        .text_size(text::label())
                        .when(!row_focused, |b| b.invisible())
                        .group_hover(ui::HOVER, |s| s.visible())
                        .on_hint_click(move |_, _, cx| {
                            cx.stop_propagation();
                            kernel::nav::open(cx, loc.clone());
                        })
                });
                let mut head = line(label, status.icon(cx), name, shown_detail)
                    .group(ui::HOVER)
                    .children(stats)
                    .when_some(row_focus.clone(), |d, focus| {
                        d.relative()
                            .track_focus(&focus)
                            .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
                            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                if !window.default_prevented() {
                                    window.focus(&focus, cx);
                                }
                            })
                    })
                    .when(!output.is_empty(), |d| {
                        let me = self.me.clone();
                        d.child(ui::icon_slot(
                            if shown { Icon::Down } else { Icon::Chevron }
                                .size(control::SMALL_ICON),
                        ))
                        .cursor_pointer()
                        .role(Role::Button)
                        .hover(|s| s.text_color(t.fg))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .on_hint_click(move |_, _, cx| {
                            me.update(cx, |this, cx| {
                                if !this.outputs.remove(&key) {
                                    this.outputs.insert(key.clone());
                                }
                                cx.notify();
                            })
                            .ok();
                        })
                    })
                    .children(open);
                if let Some(loc) = file {
                    let abs = ui::menu::checkout_path(&loc.repo, &loc.path);
                    let path = PathBuf::from(&abs);
                    head = head.on_context_menu(move |_| {
                        let mut menu = ui::Menu::default().item("Open", {
                            let loc = loc.clone();
                            move |_, cx| kernel::nav::open(cx, loc.clone())
                        });
                        if local {
                            menu = menu
                                .item(files::REVEAL_LABEL, files::reveal_menu_item(path.clone()));
                        }
                        menu.separator()
                            .item("Copy Path", ui::menu::copy_path(&abs))
                    });
                }
                let out = (shown && !output.is_empty()).then(|| {
                    div()
                        .id(("chat.output", i))
                        .test_support()
                        .aria_label(SharedString::from(output.clone()))
                        .max_h(px(240.))
                        .overflow_y_scroll()
                        .ml(space::XXL)
                        .px(space::LG)
                        .py(space::MD)
                        .rounded(radius::ITEM)
                        .border_1()
                        .border_color(t.line)
                        .bg(t.code_block_bg)
                        .text_size(theme::doc::code())
                        .line_height(theme::scale(px(20.)))
                        .font_family(theme::mono(cx))
                        .whitespace_normal()
                        .child(output)
                });
                div()
                    .flex()
                    .flex_col()
                    .gap(space::XS)
                    .child(head)
                    .children(out)
                    .into_any_element()
            }
            Item::End {
                stop,
                ms,
                config,
                record,
            } => self.end(
                i,
                at,
                super::done(*stop),
                Some(*ms),
                config,
                record.as_deref(),
                cx,
            ),
            Item::PastTurn(config) => self.end(i, at, true, None, config, None, cx),
            Item::Ask {
                id,
                tool,
                answer,
                always,
                questions,
            } => self.ask(
                (i, id),
                tool,
                *answer,
                always.as_deref(),
                questions,
                ctx,
                window,
                cx,
            ),
            Item::Changes { .. } | Item::Docs { .. } => unreachable!(),
            Item::Note(text) => self
                .row(i, text.clone())
                .text_size(text::small())
                .text_color(t.muted)
                .child(text.clone())
                .into_any_element(),
            Item::Error(text) => self
                .row(i, text.clone())
                .text_size(text::small())
                .text_color(t.error)
                .child(text.clone())
                .into_any_element(),
            Item::Attached(chips) => {
                let names: Vec<_> = chips.iter().map(|c| c.name.as_str()).collect();
                let looks: Rc<Vec<_>> = Rc::new(
                    (chips.iter())
                        .filter_map(|c| {
                            Some(QuickLookItem::Loose {
                                name: c.name.clone(),
                                path: c.saved.as_ref()?.display().to_string(),
                            })
                        })
                        .collect(),
                );
                let mut look_index = 0;
                let links: Vec<_> = chips
                    .iter()
                    .enumerate()
                    .map(|(j, c)| {
                        let name = SharedString::from(c.name.clone());
                        let tip = name.clone();
                        match &c.saved {
                            None => div()
                                .id(SharedString::from(format!("chat.attachment.{i}.{j}")))
                                .min_w_0()
                                .max_w_full()
                                .truncate()
                                .tooltip(move |window, cx| {
                                    Tooltip::new(tip.clone()).build(window, cx)
                                })
                                .child(name)
                                .into_any_element(),
                            Some(saved) => {
                                let (k, looks) = (look_index, looks.clone());
                                let menu_looks = looks.clone();
                                look_index += 1;
                                let saved = saved.clone();
                                let saved_str = saved.display().to_string();
                                let att_focus = ctx
                                    .focus
                                    .get(&format!("chat.attachment.focus.{session:?}.{}.{j}", at.1))
                                    .cloned();
                                ui::pressable_shrink(SharedString::from(format!(
                                    "chat.attachment.{}",
                                    c.name
                                )))
                                .test_support()
                                .relative()
                                .when_some(att_focus, |d, f| {
                                    d.track_focus(&f)
                                        .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
                                })
                                .role(Role::Button)
                                .aria_label(name.clone())
                                .max_w_full()
                                .cursor_pointer()
                                .text_color(t.accent)
                                .hover(|s| s.underline())
                                .tooltip(move |window, cx| {
                                    Tooltip::new(tip.clone()).build(window, cx)
                                })
                                .child(div().min_w_0().truncate().child(name))
                                .on_hint_click(move |_, window, cx| {
                                    open_quick_look(looks.to_vec(), k, None, window, cx)
                                })
                                .on_context_menu(move |_| {
                                    let mut menu = ui::Menu::default().item("Quick Look", {
                                        let looks = menu_looks.clone();
                                        move |window, cx| {
                                            open_quick_look(looks.to_vec(), k, None, window, cx)
                                        }
                                    });
                                    if local {
                                        menu = menu.item(
                                            files::REVEAL_LABEL,
                                            files::reveal_menu_item(saved.clone()),
                                        );
                                    }
                                    menu.separator()
                                        .item("Copy Path", ui::menu::copy_path(&saved_str))
                                })
                                .into_any_element()
                            }
                        }
                    })
                    .collect();
                self.row(i, format!("Attached: {}", names.join(", ")))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(space::SM)
                    .gap_y(space::XXS)
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(div().flex_none().child("Attached:"))
                    .children(links)
                    .into_any_element()
            }
            Item::Woken => self
                .row(i, "Woken by new messages")
                .text_size(text::small())
                .text_color(t.muted)
                .child("Woken by new messages")
                .into_any_element(),
            Item::Act(act) => {
                let text = match act {
                    Act::Proc(p) => format!(
                        "{:?} the process {} in {}",
                        p.op,
                        p.name,
                        p.repo.as_deref().unwrap_or_default()
                    ),
                    Act::Define(d) => format!(
                        "Defined the process {} in {}",
                        d.name,
                        d.repo.as_deref().unwrap_or_default()
                    ),
                    Act::Gate(g) => format!("Checked {}", g.repo.as_deref().unwrap_or_default()),
                    Act::Work(work) => {
                        format!(
                            "Started a worker in {}",
                            work.repo.as_deref().unwrap_or_default()
                        )
                    }
                    Act::Loop(plan) => format!("Started a plan loop on {}", plan.branch),
                    Act::Track(_) => "Updated the task list".into(),
                    Act::Name(n) => format!("Named the mission {}", n.name),
                    Act::Title(t) => format!("Titled the chat {}", t.title),
                    Act::Jira(j) | Act::Tracker(j) => match j {
                        detached_core::host::JiraAct::Transition { key, to } => {
                            format!("Moved {key} to {to}")
                        }
                        detached_core::host::JiraAct::Comment { key, .. } => {
                            format!("Commented on {key}")
                        }
                        detached_core::host::JiraAct::Assign { key, assignee } => match assignee {
                            detached_core::jira::Assignee::Me => format!("Assigned {key} to me"),
                            detached_core::jira::Assignee::None => format!("Unassigned {key}"),
                        },
                        detached_core::host::JiraAct::Create {
                            project,
                            issue_type,
                            summary,
                            ..
                        } => format!("Created {issue_type} in {project}: {summary}"),
                    },
                    Act::ReportStep(report) => {
                        format!("Reported step at {}\n{}", report.sha, report.summary)
                    }
                    Act::Send(m) => format!("To {}: {}", super::name_of(&m.to, cx), m.text),
                    Act::Watch(w) => match &w.process {
                        Some(p) => format!(
                            "Watching the process {p} in {}",
                            w.repo.as_deref().unwrap_or_default()
                        ),
                        None => format!(
                            "Watching the pipeline in {}",
                            w.repo.as_deref().unwrap_or_default()
                        ),
                    },
                    Act::Forge(f) => {
                        let target = if let Some(mr) = f.mr {
                            format!(" MR #{mr}")
                        } else if let Some(issue) = f.issue {
                            format!(" issue #{issue}")
                        } else if let Some(job) = f.job {
                            format!(" job #{job}")
                        } else if let Some(pipeline) = f.pipeline {
                            format!(" pipeline #{pipeline}")
                        } else {
                            String::new()
                        };
                        format!(
                            "Forge {}{target} in {}",
                            f.op.as_str(),
                            f.repo.as_deref().unwrap_or_default()
                        )
                    }
                    act => format!("{act:?}"),
                };
                self.row(i, text.clone())
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(text)
                    .into_any_element()
            }
        }
    }

    /// The file a file tool worked on, resolved across all repos in the session.
    fn file_of(&self, name: &str, detail: &str, tool: &Tool, cx: &App) -> Option<Location> {
        let chat = self.session.read(cx);
        if (chat.is_mirror() && !super::connected(chat, cx))
            || !matches!(
                name,
                "Read" | "Edit" | "MultiEdit" | "Write" | "NotebookEdit"
            )
        {
            return None;
        }
        let (raw, allow_relative) = match tool.input.as_ref() {
            Some(v) => {
                if let Some(p) = [
                    "file_path",
                    "notebook_path",
                    "Path",
                    "path",
                    "TargetFile",
                    "AbsolutePath",
                ]
                .into_iter()
                .find_map(|k| v[k].as_str().filter(|s| !s.is_empty()))
                {
                    (p, true)
                } else if let Some(changes) = v.as_array().or_else(|| v["changes"].as_array()) {
                    let [only] = changes.as_slice() else {
                        return None;
                    };
                    (only["path"].as_str().filter(|s| !s.is_empty())?, true)
                } else {
                    (detail, false)
                }
            }
            None => (detail, false),
        };
        if raw.is_empty() {
            return None;
        }
        let repos = chat_repos(chat, cx);
        resolve_file(&repos, &chat.repo, raw, allow_relative)
    }

    /// Compact turn footer with full metadata in its tooltip and a hover copy button.
    #[allow(clippy::too_many_arguments)]
    fn end(
        &self,
        i: usize,
        at: At,
        ok: bool,
        ms: Option<u64>,
        config: &TurnConfig,
        record: Option<&TurnRecord>,
        cx: &App,
    ) -> AnyElement {
        let t = theme(cx);
        let chat = self.session.read(cx);
        let s = chat.sessions[at.0].read(cx);
        let items = &s.items[..at.1];
        let from = items
            .iter()
            .rposition(|it| matches!(it, Item::User(_)))
            .map_or(0, |u| u + 1);
        let answer = items[from..]
            .iter()
            .filter_map(|it| match it {
                Item::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        let cur = chat.current().map(|s| s.read(cx));
        let opened = cur.filter(|s| s.version.is_some());
        let active_models = match cur.map(|s| &s.models[..]) {
            Some(m) if !m.is_empty() => m,
            _ => &s.models[..],
        };
        let labels = |c: &TurnConfig, m: &[Model]| {
            turn_labels(c, if m.is_empty() { active_models } else { m })
        };
        let (turn_model, turn_effort) = labels(config, &s.models);
        let prev = items
            .iter()
            .rev()
            .find_map(|it| match it {
                Item::End { config, .. } | Item::PastTurn(config) => {
                    Some(labels(config, &s.models))
                }
                _ => None,
            })
            .or_else(|| {
                chat.sessions[..at.0].iter().rev().find_map(|prev_s| {
                    let prev_s = prev_s.read(cx);
                    prev_s.items.iter().rev().find_map(|it| match it {
                        Item::End { config, .. } | Item::PastTurn(config) => {
                            Some(labels(config, &prev_s.models))
                        }
                        _ => None,
                    })
                })
            });
        let active_model = opened
            .map_or(chat.model.as_deref(), |s| s.option("model"))
            .filter(|m| *m != "default")
            .map(|m| model_label(m, active_models));
        let active_effort = opened
            .map_or(chat.effort.as_deref(), |s| {
                s.option("effort").filter(|e| !e.is_empty())
            })
            .map(effort_label);
        let show =
            |turn: &Option<String>, prev: Option<&Option<String>>, active: &Option<String>| {
                turn.is_some()
                    && match prev {
                        Some(prev) => turn != prev,
                        None => active.is_some() && turn != active,
                    }
            };
        let mut full = vec![];
        let mut compact = vec![];
        if let Some(model) = &turn_model {
            full.push(model.clone());
            if show(&turn_model, prev.as_ref().map(|(m, _)| m), &active_model) {
                compact.push(model.clone());
            }
        }
        if let Some(effort) = &turn_effort {
            full.push(effort.clone());
            if show(&turn_effort, prev.as_ref().map(|(_, e)| e), &active_effort) {
                compact.push(effort.clone());
            }
        }
        if let Some(ms) = ms {
            let dur = seconds(ms);
            full.push(match ok {
                true => format!("Done in {dur}"),
                false => format!("Stopped after {dur}"),
            });
            if !ok {
                compact.push("Stopped".into());
            }
            compact.push(dur);
        }
        if let Some(total) = record
            .filter(|r| r.metrics.tokens.is_some())
            .map(|r| r.metrics.total_tokens())
            .filter(|&n| n > 0)
        {
            let count = tokens(total);
            full.push(format!("{count} tokens"));
            compact.push(count);
        }
        let tip = SharedString::from(full.join(" · "));
        let label = if compact.is_empty() {
            tip.clone()
        } else {
            SharedString::from(compact.join(" · "))
        };
        let copy = (!answer.is_empty()).then(|| {
            ui::titled(
                ui::icon_button(("chat.copy", i), Icon::Copy.size(control::SMALL_ICON), cx)
                    .h(size::status())
                    .min_w(size::status()),
                "Copy the answer",
            )
            .test_support()
            .invisible()
            .group_hover(ui::HOVER, |s| s.visible())
            .on_hint_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(answer.clone()))
            })
        });
        let label_tip = tip.clone();
        div()
            .id(("chat.item", i))
            .test_support()
            .aria_label(tip.clone())
            .group(ui::HOVER)
            .flex()
            .min_w_0()
            .max_w_full()
            .min_h(size::status())
            .items_center()
            .gap(space::XS)
            .text_size(text::small())
            .text_color(t.muted)
            .child(
                div()
                    .id(("chat.end.label", i))
                    .test_support()
                    .aria_label(label.clone())
                    .aria_description(tip)
                    .min_w_0()
                    .truncate()
                    .tooltip(move |window, cx| Tooltip::new(label_tip.clone()).build(window, cx))
                    .child(label),
            )
            .children(copy)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn ask(
        &self,
        (i, id): (usize, &str),
        tool: &Tool,
        answer: Answer,
        always: Option<&str>,
        questions: &[Question],
        ctx: &RowCtx,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let pane_h = ctx.pane_h;
        let t = theme(cx);
        let asking = questions.is_empty();
        let state = match answer {
            Answer::Waiting => "waiting",
            Answer::Once if !asking => "answered",
            Answer::Once => "allowed",
            Answer::Always => "always allowed",
            Answer::Rejected => "denied",
            Answer::Gone => "no answer",
            Answer::Auto => "allowed automatically",
        };
        let council = tool.kind.as_deref() == Some(launch::KIND);
        let assembly = tool.kind.as_deref() == Some(kernel::workset::assembly::KIND);
        let work = tool.kind.as_deref() == Some(kernel::session::work::KIND);
        let plan = tool.kind.as_deref() == Some(kernel::session::plan_loop::KIND);
        let define = tool.kind.as_deref() == Some(kernel::proc::DEFINE);
        let finish_session = tool.kind.as_deref() == Some(kernel::finish::KIND);
        let jira = tool.kind.as_deref() == Some(kernel::jira::ACT_KIND);
        let forge = tool.kind.as_deref() == Some(kernel::forge::ACT_KIND);
        let resume_plan = plan
            && tool
                .input
                .as_ref()
                .is_some_and(|i| i["resume_reason"].is_string());
        let blocked = tool.input.as_ref().and_then(|i| i["blocked"].as_bool()) == Some(true);
        let brief = tool
            .input
            .as_ref()
            .filter(|_| tool.kind.as_deref() == Some("mission"))
            .and_then(|i| serde_json::from_value::<Brief>(i["brief"].clone()).ok());
        let state = match (council, assembly, jira, answer) {
            (true, _, _, Answer::Once) => "started",
            (true, _, _, Answer::Always) => {
                "started; agents start a Council without asking from now on"
            }
            (true, _, _, Answer::Rejected)
            | (_, true, _, Answer::Rejected)
            | (_, _, true, Answer::Rejected) => "declined",
            _ => state,
        };
        let session_repo = self.session.read(cx).repo.clone();
        let name = self.session.read(cx).provider.name;
        let tool_title = tool_title_in(tool, Some(&session_repo), None).unwrap_or_default();
        let title = match (council, assembly, asking) {
            (true, _, _) => "Start Council".into(),
            (_, true, _) => "Assemble session".into(),
            _ if work => "Start worker".into(),
            _ if define => "Define process".into(),
            _ if finish_session => "Finish session".into(),
            _ if jira => {
                let tracker = tool
                    .input
                    .as_ref()
                    .and_then(|i| i["tracker"].as_str())
                    .unwrap_or("Jira");
                format!("Update {tracker}")
            }
            _ if forge => tool
                .title
                .as_deref()
                .filter(|t| !t.is_empty())
                .map_or_else(|| "Run forge action".into(), capitalize),
            _ if resume_plan => "Continue plan loop".into(),
            _ if plan => "Start plan loop".into(),
            _ if brief.is_some() => "Approve mission scope".into(),
            (_, _, true) => format!("Allow {}", kind(tool)),
            _ if questions.len() > 1 => "Questions".into(),
            _ => "Question".into(),
        };
        let repo = tool
            .input
            .as_ref()
            .and_then(|input| input["repo"].as_str())
            .filter(|_| define || forge);
        let (place, place_path) = match repo {
            Some(path) => (folder_name(path).to_string(), path.to_owned()),
            None => self.ask_place(cx),
        };
        let state = if define {
            let receipt = tool.output.as_ref();
            let source = match answer {
                Answer::Once | Answer::Always => "Allowed by the owner".into(),
                Answer::Rejected => "Declined by the owner".into(),
                Answer::Auto => receipt.and_then(|r| r["mode"].as_str()).map_or_else(
                    || state.to_string(),
                    |mode| format!("Allowed by {mode} mode"),
                ),
                _ => state.to_string(),
            };
            let at = receipt
                .and_then(|r| r["at"].as_i64())
                .map(crate::util::when);
            let outcome = receipt.and_then(|r| r["result"].as_str());
            [Some(source.as_str()), at.as_deref(), outcome]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ")
        } else {
            state.to_string()
        };
        let said = if council {
            let checkout = super::chat_place(self.session.read(cx), cx);
            council_lines(tool, Some(&checkout))
        } else if assembly {
            assembly_lines(tool)
        } else {
            vec![]
        };
        let detail_lines: String = said.iter().map(|l| format!(" {l}")).collect();
        let detail = if tool_title.is_empty() && asking {
            tool.input
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_default()
        } else {
            tool_title.clone()
        };
        let open = answer == Answer::Waiting;
        let resolved_open = !open && self.open_resolved_asks.contains(id);
        let ask_file = self.file_of(&kind(tool), &self::title(tool), tool, cx);
        let local = self.session.read(cx).scope().is_local();
        let ask_focus = ask_file
            .as_ref()
            .and_then(|_| ctx.focus.get(&format!("chat.ask.focus.{id}")).cloned());
        let attach_file_menu = |mut el: ObservedElement<Stateful<Div>>| {
            if let Some(loc) = ask_file {
                let abs = ui::menu::checkout_path(&loc.repo, &loc.path);
                let path = PathBuf::from(&abs);
                el = el
                    .relative()
                    .when_some(ask_focus, |d, f| d.track_focus(&f))
                    .on_context_menu(move |_| {
                        let mut menu = ui::Menu::default().item("Open", {
                            let loc = loc.clone();
                            move |_, cx| kernel::nav::open(cx, loc.clone())
                        });
                        if local {
                            menu = menu
                                .item(files::REVEAL_LABEL, files::reveal_menu_item(path.clone()));
                        }
                        menu.separator()
                            .item("Copy Path", ui::menu::copy_path(&abs))
                    });
            }
            el.into_any_element()
        };
        let item_aria = SharedString::from(format!("{title}: {detail}{detail_lines} {state}"));
        let resolved_toggle = (!open).then(|| {
            let summary = resolved_ask_summary(
                answer,
                tool,
                &tool_title,
                questions.len(),
                brief.is_some(),
                resume_plan,
            );
            let (icon_color, icon) = match answer {
                Answer::Once | Answer::Always | Answer::Auto => (t.success, Icon::Check),
                Answer::Rejected => (t.muted, Icon::Close),
                _ => (t.muted, Icon::Minus),
            };
            let tip = format!("{summary} · {place} · {state}");
            let tip_for_tt = tip.clone();
            let (me, ask_id) = (self.me.clone(), id.to_string());
            ui::pressable(("chat.ask.toggle", i))
                .test_support()
                .role(Role::Button)
                .aria_label(SharedString::from(summary.clone()))
                .aria_description(SharedString::from(tip))
                .aria_expanded(resolved_open)
                .flex()
                .items_center()
                .overflow_hidden()
                .h(size::status())
                .gap(space::SM)
                .px(space::MD)
                .rounded(radius::WIDGET)
                .text_size(text::small())
                .text_color(t.muted)
                .cursor_pointer()
                .hover(|s| s.bg(t.hover).text_color(t.fg))
                .tooltip(move |window, cx| Tooltip::new(tip_for_tt.clone()).build(window, cx))
                .on_hint_click(move |_, _, cx| {
                    me.update(cx, |this, cx| {
                        if !this.open_resolved_asks.remove(&ask_id) {
                            this.open_resolved_asks.insert(ask_id.clone());
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .child(ui::icon_slot(
                    div()
                        .text_color(icon_color)
                        .child(icon.size(control::SMALL_ICON)),
                ))
                .child(
                    div()
                        .id(("chat.ask.title", i))
                        .test_support()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(summary),
                )
                .child(ui::icon_slot(
                    if resolved_open {
                        Icon::Down
                    } else {
                        Icon::Chevron
                    }
                    .size(control::SMALL_ICON),
                ))
        });
        if !open && !resolved_open {
            let row = div()
                .id(("chat.item", i))
                .test_support()
                .aria_label(item_aria)
                .w_full()
                .min_w_0()
                .children(resolved_toggle);
            return attach_file_menu(row);
        }
        let place_tip = place_path.clone();
        let place_row = div()
            .id(("chat.ask.place", i))
            .test_support()
            .aria_label(SharedString::from(place.clone()))
            .aria_description(SharedString::from(place_path))
            .flex_initial()
            .min_w_0()
            .when(open, |d| d.max_w(relative(0.5)))
            .truncate()
            .text_size(text::small())
            .font_weight(FontWeight::NORMAL)
            .text_color(t.muted)
            .tooltip(move |window, cx| Tooltip::new(place_tip.clone()).build(window, cx))
            .child(place);
        let lines = said
            .into_iter()
            .map(|l| div().text_size(text::small()).text_color(t.muted).child(l));
        let diff = (asking && !council && !assembly)
            .then(|| ask_diff_in(tool, Some(&session_repo)))
            .flatten();
        let body = (asking && !council && !assembly && brief.is_none() && diff.is_none())
            .then(|| ask_input(tool))
            .flatten();
        let diff_has_file_header = diff.as_ref().and_then(|d| d.first()).is_some_and(|(k, s)| {
            *k == DiffLine::Header && (s.starts_with("---") || s.starts_with("+++"))
        });
        let header_detail = (!forge
            && !tool_title.is_empty()
            && !diff_has_file_header
            && Some(tool_title.as_str()) != body.as_ref().map(|(s, _)| s.as_str()))
        .then(|| {
            div()
                .id(("chat.ask.detail", i))
                .test_support()
                .aria_label(SharedString::from(tool_title.clone()))
                .text_size(text::small())
                .font_family(theme::mono(cx))
                .whitespace_normal()
                .child(tool_title)
        });
        let expanded = self.expanded_asks.contains(id);
        let input_max_h = if pane_h > Pixels::ZERO {
            (pane_h - size::ask_chrome())
                .max(size::control())
                .min(size::ask_input_max())
        } else {
            size::ask_input_max()
        };
        let more = |label: String| {
            let (me, ask_id) = (self.me.clone(), id.to_string());
            div().flex().child(
                ui::quiet_button(("chat.ask.more", i), label.clone(), cx)
                    .role(Role::Button)
                    .aria_label(SharedString::from(label))
                    .aria_expanded(expanded)
                    .test_support()
                    .on_hint_click(move |_, _, cx| {
                        me.update(cx, |this, cx| {
                            if !this.expanded_asks.remove(&ask_id) {
                                this.expanded_asks.insert(ask_id.clone());
                            }
                            cx.notify();
                        })
                        .ok();
                    }),
            )
        };
        let input_block = if let Some(lines) = diff {
            let (shown, toggle) = match fold_diff(&lines) {
                Some((preview, more)) => (
                    if expanded { lines } else { preview },
                    Some(if expanded { "Show less".into() } else { more }),
                ),
                None => (lines, None),
            };
            Some((
                diff_text(&shown),
                render_diff(&shown, cx).into_any_element(),
                toggle,
            ))
        } else {
            body.map(|(full_text, full)| {
                let (shown, toggle) = match (!full).then(|| fold_input(&full_text)).flatten() {
                    Some((preview, more)) => (
                        if expanded { full_text } else { preview },
                        Some(if expanded { "Show less".into() } else { more }),
                    ),
                    None => (full_text, None),
                };
                let el = div()
                    .whitespace_normal()
                    .child(shown.clone())
                    .into_any_element();
                (shown, el, toggle)
            })
        }
        .map(|(aria, content, toggle)| {
            let code = div()
                .id(("chat.ask.input", i))
                .test_support()
                .aria_label(SharedString::from(aria))
                .max_h(input_max_h)
                .overflow_y_scroll()
                .px(space::MD)
                .py(space::SM)
                .rounded(radius::ITEM)
                .bg(t.code_block_bg)
                .text_size(theme::doc::code())
                .line_height(theme::scale(px(18.)))
                .font_family(theme::mono(cx))
                .child(content);
            div()
                .flex()
                .flex_col()
                .gap(space::XS)
                .child(code)
                .children(toggle.map(&more))
        });
        let mission_block = brief.map(|brief| {
            let layout = mission_layout(&brief);
            let toggle = (!layout.secondary.is_empty())
                .then(|| more(if expanded { "Show less" } else { "Show more" }.into()));
            let mut aria_parts: Vec<String> = layout
                .primary
                .iter()
                .map(|(k, v)| format!("{k}: {v}"))
                .collect();
            for w in &layout.workers {
                aria_parts.push(format!("Worker: {}", w.label));
            }
            for p in &layout.loops {
                aria_parts.push(format!("Plan loop: {}", p.label));
            }
            if expanded {
                for (k, v) in &layout.secondary {
                    aria_parts.push(format!("{k}: {v}"));
                }
            }
            let aria = aria_parts.join("\n");
            let kv = |(k, v): (String, String)| {
                div()
                    .flex()
                    .items_start()
                    .gap(space::SM)
                    .min_w_0()
                    .child(
                        div()
                            .flex_none()
                            .w(size::mission_key())
                            .text_size(text::small())
                            .text_color(t.muted)
                            .font_weight(FontWeight::MEDIUM)
                            .child(k),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(text::small())
                            .whitespace_normal()
                            .child(v),
                    )
            };
            let item_group = |kind_id: &'static str,
                              label: &'static str,
                              items: Vec<MissionItem>| {
                (!items.is_empty()).then(|| {
                    div()
                        .flex()
                        .items_start()
                        .gap(space::SM)
                        .min_w_0()
                        .child(
                            div()
                                .flex_none()
                                .w(size::mission_key())
                                .text_size(text::small())
                                .text_color(t.muted)
                                .font_weight(FontWeight::MEDIUM)
                                .child(label),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_1()
                                .flex_col()
                                .gap(space::XXS)
                                .min_w_0()
                                .children(items.into_iter().enumerate().map(|(idx, item)| {
                                    let row_id = SharedString::from(format!("{kind_id}.{i}.{idx}"));
                                    let tip = item.tip.clone();
                                    div()
                                        .id(row_id)
                                        .test_support()
                                        .aria_label(SharedString::from(item.label.clone()))
                                        .when_some(tip, |d, tip| {
                                            let tt = tip.clone();
                                            d.aria_description(SharedString::from(tip)).tooltip(
                                                move |window, cx| {
                                                    Tooltip::new(tt.clone()).build(window, cx)
                                                },
                                            )
                                        })
                                        .min_w_0()
                                        .truncate()
                                        .text_size(text::small())
                                        .child(item.label)
                                })),
                        )
                })
            };
            let workers_label = if layout.workers.len() == 1 {
                "Worker"
            } else {
                "Workers"
            };
            let loops_label = if layout.loops.len() == 1 {
                "Plan loop"
            } else {
                "Plan loops"
            };
            let primary_rows = layout.primary.into_iter().map(&kv);
            let workers_row = item_group("chat.ask.worker", workers_label, layout.workers);
            let loops_row = item_group("chat.ask.loop", loops_label, layout.loops);
            let secondary_rows = if expanded {
                layout.secondary.into_iter().map(&kv).collect()
            } else {
                Vec::new()
            };
            div()
                .flex()
                .flex_col()
                .gap(space::XS)
                .child(
                    div()
                        .id(("chat.ask.input", i))
                        .test_support()
                        .aria_label(SharedString::from(aria))
                        .max_h(input_max_h)
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(space::XS)
                        .children(primary_rows)
                        .children(workers_row)
                        .children(loops_row)
                        .children(secondary_rows),
                )
                .children(toggle)
        });
        let always_note = open.then_some(always).flatten().map(|rule| {
            let text = format!("Always allows {rule}.");
            div()
                .id(("chat.ask.always", i))
                .test_support()
                .aria_label(SharedString::from(text.clone()))
                .text_size(text::small())
                .text_color(t.muted)
                .child(text)
        });
        let choices = self.picked.get(id);
        let button = |btn: &'static str, label: &'static str, primary: bool, answer: Answer| {
            let (session, ask_id) = (self.session.clone(), id.to_string());
            let b = match primary {
                true => ui::primary_button((btn, i), label, cx),
                false => ui::button((btn, i), label, cx),
            };
            b.role(Role::Button)
                .aria_label(label)
                .test_support()
                .on_hint_click(move |_, _, cx| {
                    Self::reply(&session, &ask_id, AskAnswer::Permission(answer), cx);
                })
        };
        let interactive = open && super::connected(self.session.read(cx), cx);
        let complete = interactive && self.answers(id, questions, cx).is_some();
        let last = questions.len().saturating_sub(1);
        let paged = open && last > 0;
        let page = self.pages.get(id).copied().unwrap_or(0).min(last);
        let answered = |q: usize| {
            choices.and_then(|c| c.get(q)).is_some_and(|c| {
                let typed = c.other.as_ref().map(|(input, _)| input.read(cx).value());
                !c.options.is_empty() || typed.is_some_and(|t| !t.trim().is_empty())
            })
        };
        let next = (page + 1..=last).chain(0..page).find(|&q| !answered(q));
        let answered_count = (0..questions.len()).filter(|q| answered(*q)).count();
        let skip = if paged { "Skip all" } else { "Skip" };
        let turn = |q: usize| {
            let (me, ask_id) = (self.me.clone(), id.to_string());
            move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
                me.update(cx, |v, cx| {
                    v.pages.insert(ask_id.clone(), q);
                    v.ask_needs_answer = None;
                    cx.notify();
                })
                .ok();
            }
        };
        let tabs = paged.then(|| {
            div()
                .flex()
                .flex_wrap()
                .gap(space::XS)
                .children(questions.iter().enumerate().map(|(q, question)| {
                    let label = match question.header.is_empty() {
                        true => format!("{}", q + 1),
                        false => question.header.clone(),
                    };
                    let id = SharedString::from(format!("chat.page.{i}.{q}"));
                    ui::pill_capped(id, label.clone(), size::page_tab_max())
                        .px(space::MD)
                        .rounded(radius::ITEM)
                        .border_color(transparent_black())
                        .text_color(t.muted)
                        .hover(|s| s.bg(t.hover).text_color(t.fg))
                        .role(Role::Tab)
                        .aria_label(SharedString::from(label))
                        .aria_toggled((q == page).into())
                        .test_support()
                        .gap(space::XS)
                        .when(q == page, |b| b.bg(t.active_bg).text_color(t.fg))
                        .when(answered(q), |b| {
                            b.child(ui::icon_slot(Icon::Check.size(control::SMALL_ICON)))
                        })
                        .on_hint_click(turn(q))
                }))
        });
        let rows = questions.iter().enumerate();
        let rows = rows
            .filter(|&(q, _)| !paged || q == page)
            .map(|(q, question)| {
                let choice = choices.and_then(|choices| choices.get(q));
                let input = choice
                    .and_then(|c| c.other.as_ref())
                    .map(|(input, _)| input);
                let options = question.options.iter().enumerate().map(|(o, c)| {
                    let on = choice.is_some_and(|c| c.options.contains(&o));
                    let (me, multi, ask_id) = (self.me.clone(), question.multi, id.to_string());
                    ui::option_chip(
                        SharedString::from(format!("chat.option.{i}.{q}.{o}")),
                        c,
                        on,
                        multi,
                        None,
                        cx,
                    )
                    .test_support()
                    .when(interactive, |b| {
                        b.on_hint_click(move |_, _, cx| {
                            me.update(cx, |v, cx| {
                                v.pick(&ask_id, q, o, multi, cx);
                                if let Some(next) = next.filter(|_| !multi) {
                                    v.pages.insert(ask_id.clone(), next);
                                }
                            })
                            .ok();
                        })
                    })
                });
                let (me, ask_id) = (self.me.clone(), id.to_string());
                let listed = question.options.iter().any(|o| !o.description.is_empty());
                let other = interactive.then(|| {
                    let multi = question.multi;
                    let button = Button::new(SharedString::from(format!("chat.other.{i}.{q}")))
                        .accessibility_label("Other…")
                        .aria_expanded(input.is_some())
                        .justify_start()
                        .px(space::MD)
                        .map(|b| match listed {
                            true => b.w_full().py(space::SM).rounded(radius::ITEM),
                            false => b.py(space::XS).rounded(radius::PILL),
                        })
                        .text_size(text::small())
                        .bg(t.card_inset)
                        .when(input.is_some(), |d| {
                            d.bg(t.active_bg).shadow(vec![ui::marker(cx)])
                        })
                        .hover(|s| s.bg(t.hover))
                        .child("Other…");
                    ui::key_hints::hint_button(button, "Other…", true, move |_, window, cx| {
                        me.update(cx, |this, cx| {
                            this.edit_other(&ask_id, q, multi, window, cx)
                        })
                        .ok();
                    })
                });
                let field = input.filter(|_| open).map(|input| {
                    let (me, input_state, ask_id) =
                        (self.me.clone(), input.clone(), id.to_string());
                    div()
                        .id(SharedString::from(format!("chat.other.input.{i}.{q}")))
                        .test_support()
                        .capture_action(move |_: &Enter, window, cx| {
                            cx.stop_propagation();
                            if !input_state.read(cx).value().trim().is_empty() {
                                me.update(cx, |this, cx| match next {
                                    Some(q) => {
                                        this.pages.insert(ask_id.clone(), q);
                                        cx.notify();
                                    }
                                    None => this.submit_questions(&ask_id, window, cx),
                                })
                                .ok();
                            }
                        })
                        .child(ui::input(input, cx).aria_label("Your answer"))
                });
                let answered = input
                    .filter(|_| answer == Answer::Once)
                    .map(|input| input.read(cx).value())
                    .filter(|value| !value.trim().is_empty())
                    .map(|value| {
                        div()
                            .text_color(t.muted)
                            .child(format!("Other: {}", value.trim()))
                    });
                div()
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .when(!paged && !question.header.is_empty(), |d| {
                        d.child(
                            div()
                                .id(SharedString::from(format!("chat.question.header.{i}.{q}")))
                                .test_support()
                                .min_w_0()
                                .truncate()
                                .text_size(text::small())
                                .text_color(t.muted)
                                .child(question.header.clone()),
                        )
                    })
                    .child(div().child(question.question.clone()))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(space::SM)
                            .children(options)
                            .children(other),
                    )
                    .children(field)
                    .children(answered)
            });
        let rows: Vec<_> = rows.collect();
        let buttons = interactive.then(|| {
            let b = div().flex().flex_wrap().justify_end().gap(space::MD);
            match asking {
                true if resume_plan => b
                    .child(button(
                        "chat.loop.decline",
                        "Decline",
                        false,
                        Answer::Rejected,
                    ))
                    .child(button(
                        "chat.loop.resume",
                        "Continue plan loop",
                        true,
                        Answer::Once,
                    )),
                true if plan => b
                    .child(button(
                        "chat.loop.decline",
                        "Decline",
                        false,
                        Answer::Rejected,
                    ))
                    .child(button(
                        "chat.loop.start",
                        "Start plan loop",
                        true,
                        Answer::Once,
                    )),
                true if work => b
                    .child(button(
                        "chat.work.decline",
                        "Decline",
                        false,
                        Answer::Rejected,
                    ))
                    .child(button(
                        "chat.work.start",
                        "Start worker",
                        true,
                        Answer::Once,
                    )),
                true if assembly => b
                    .child(button(
                        "chat.assemble.decline",
                        "Decline",
                        false,
                        Answer::Rejected,
                    ))
                    .child(button("chat.assemble", "Add worktrees", true, Answer::Once)),
                true if jira => b
                    .child(button(
                        "chat.jira.decline",
                        "Decline",
                        false,
                        Answer::Rejected,
                    ))
                    .child(button("chat.jira.approve", "Approve", true, Answer::Once)),
                true if council && blocked => b.child(button(
                    "chat.council.decline",
                    "Decline",
                    false,
                    Answer::Rejected,
                )),
                true if council => {
                    let always = button("chat.council.always", "Always", false, Answer::Always);
                    b.child(button(
                        "chat.council.decline",
                        "Decline",
                        false,
                        Answer::Rejected,
                    ))
                    .child(always)
                    .child(button(
                        "chat.council.start",
                        "Start",
                        true,
                        Answer::Once,
                    ))
                }
                true => b
                    .child(button("chat.deny", "Deny", false, Answer::Rejected))
                    .when(always.is_some(), |b| {
                        b.child(button("chat.always", "Always allow", false, Answer::Always))
                    })
                    .child(button("chat.allow", "Allow once", true, Answer::Once)),
                false if paged && !complete => {
                    let (me, ask_id) = (self.me.clone(), id.to_string());
                    let multi = questions.get(page).is_some_and(|q| q.multi);
                    b.child(button("chat.deny", skip, false, Answer::Rejected))
                        .child(
                            ui::primary_button(("chat.next", i), "Next", cx)
                                .min_w(size::ask_action_min())
                                .justify_center()
                                .role(Role::Button)
                                .aria_label("Next")
                                .test_support()
                                .tab_index(0)
                                .on_hint_click(move |_, window, cx| {
                                    me.update(cx, |v, cx| {
                                        if let Some(next) = next {
                                            v.pages.insert(ask_id.clone(), next);
                                            v.ask_needs_answer = None;
                                            cx.notify();
                                        } else {
                                            v.ask_needs_answer = Some(ask_id.clone());
                                            v.edit_other(&ask_id, page, multi, window, cx);
                                        }
                                    })
                                    .ok();
                                }),
                        )
                }
                false => {
                    let (me, ask_id) = (self.me.clone(), id.to_string());
                    let submit = ui::primary_button(("chat.allow", i), "Send answer", cx)
                        .min_w(size::ask_action_min())
                        .justify_center()
                        .role(Role::Button)
                        .aria_label("Send answer")
                        .when(complete, |b| {
                            b.on_hint_click(move |_, window, cx| {
                                me.update(cx, |this, cx| {
                                    this.submit_questions(&ask_id, window, cx)
                                })
                                .ok();
                            })
                        })
                        .when(!complete, |b| b.opacity(0.5).cursor_default());
                    b.child(button("chat.deny", skip, false, Answer::Rejected))
                        .child(ui::disabled(submit, !complete).test_support())
                }
            }
        });
        let hint = (paged && interactive)
            .then(|| {
                if !answered(page) && self.ask_needs_answer.as_deref() == Some(id) {
                    Some((
                        t.warning,
                        SharedString::from("Choose an option or enter an answer to continue."),
                    ))
                } else if answered_count > 0 {
                    let unit = if answered_count == 1 {
                        "answer"
                    } else {
                        "answers"
                    };
                    Some((
                        t.muted,
                        SharedString::from(format!(
                            "Skip all discards {answered_count} entered {unit}."
                        )),
                    ))
                } else {
                    None
                }
            })
            .flatten()
            .map(|(color, text)| {
                let tip = text.clone();
                div()
                    .id(("chat.ask.hint", i))
                    .test_support()
                    .aria_label(text.clone())
                    .h(size::ask_hint())
                    .flex()
                    .items_center()
                    .min_w_0()
                    .truncate()
                    .text_size(text::small())
                    .text_color(color)
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .child(text)
            });
        let max_h = if pane_h > Pixels::ZERO {
            pane_h
        } else {
            window.viewport_size().height * 0.55
        };
        let progress = paged.then(|| {
            let text = format!("{answered_count}/{}", questions.len());
            div()
                .id(("chat.ask.progress", i))
                .test_support()
                .aria_label(SharedString::from(text.clone()))
                .flex_none()
                .text_size(text::small())
                .font_weight(FontWeight::NORMAL)
                .text_color(t.muted)
                .child(text)
        });
        let mut place_row = Some(place_row);
        let title_tip = format!("Requested by {name}");
        let header = open.then(|| {
            let tt = title_tip.clone();
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(space::SM)
                .min_w_0()
                .px(space::LG)
                .pt(space::MD)
                .pb(space::SM)
                .font_weight(FontWeight::SEMIBOLD)
                .child(ui::signal_dot(ui::Signal::Wait, cx))
                .child(
                    div()
                        .id(("chat.ask.title", i))
                        .test_support()
                        .aria_label(SharedString::from(title.clone()))
                        .aria_description(SharedString::from(title_tip))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .tooltip(move |window, cx| Tooltip::new(tt.clone()).build(window, cx))
                        .child(title.clone()),
                )
                .children(progress)
                .children(place_row.take())
        });
        let body = div()
            .flex()
            .flex_col()
            .gap(space::MD)
            .px(space::LG)
            .when(!open, |d| d.pt(space::MD))
            .pb(space::MD)
            .children(place_row.take())
            .children(header_detail)
            .children(input_block)
            .children(mission_block)
            .children(lines)
            .children(tabs)
            .when(!rows.is_empty(), |d| {
                d.child(div().flex().flex_col().gap(space::LG).children(rows))
            })
            .children(always_note);
        let footer = (buttons.is_some() || !open).then(|| {
            let actions = buttons.map(|buttons| {
                let row = div().flex().items_center().gap(space::MD).min_w_0();
                match hint {
                    Some(hint) => row.child(hint.flex_1()).child(buttons.flex_none()),
                    None => row.justify_end().child(buttons),
                }
            });
            div()
                .flex()
                .flex_col()
                .gap(space::SM)
                .px(space::LG)
                .py(space::SM)
                .children(actions)
                .when(!open, |b| {
                    b.child(
                        div()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child(state.clone()),
                    )
                })
                .into_any_element()
        });
        if open {
            let card = div()
                .id(("chat.item", i))
                .test_support()
                .aria_label(item_aria)
                .flex()
                .flex_col()
                .max_h(max_h)
                .overflow_hidden()
                .rounded(radius::FIELD)
                .bg(t.card)
                .children(header)
                .child(ui::pinned(body, footer, cx));
            attach_file_menu(card)
        } else {
            let details = div()
                .flex()
                .flex_col()
                .max_h(max_h)
                .overflow_hidden()
                .rounded(radius::FIELD)
                .bg(t.card)
                .child(ui::pinned(body, footer, cx));
            let row = div()
                .id(("chat.item", i))
                .test_support()
                .aria_label(item_aria)
                .flex()
                .flex_col()
                .gap(space::XS)
                .w_full()
                .min_w_0()
                .children(resolved_toggle)
                .child(details);
            attach_file_menu(row)
        }
    }

    fn ask_place(&self, cx: &App) -> (String, String) {
        let chat = self.session.read(cx);
        let workspace = chat
            .owner
            .as_ref()
            .and_then(|(id, _)| {
                Settings::in_scope(cx, chat.scope())?
                    .workspaces
                    .iter()
                    .find(|w| w.id == *id)
            })
            .map(|w| w.name.as_str())
            .or_else(|| Workspace::get(cx).name(cx));
        let checkout = super::chat_place(chat, cx);
        let branch = Repo::get_in(cx, chat.scope(), &chat.repo)
            .and_then(Repo::status)
            .and_then(|s| {
                s.branch
                    .clone()
                    .or_else(|| s.head.as_deref().map(|h| h.chars().take(7).collect()))
            });
        let checkout = match branch {
            Some(branch) => format!("{checkout} ({branch})"),
            None => checkout,
        };
        let label = match workspace {
            Some(ws) if !ws.is_empty() => format!("{ws} · {checkout}"),
            _ => checkout,
        };
        (label, chat.repo.clone())
    }

    fn choice(&mut self, key: &str, q: usize) -> &mut Choice {
        let choices = self.picked.entry(key.to_string()).or_default();
        if choices.len() <= q {
            choices.resize_with(q + 1, Choice::default);
        }
        &mut choices[q]
    }

    fn pick(&mut self, key: &str, q: usize, o: usize, multi: bool, cx: &mut Context<Self>) {
        let choice = self.choice(key, q);
        match choice.options.iter().position(|x| *x == o) {
            Some(at) if multi => _ = choice.options.remove(at),
            _ if multi => choice.options.push(o),
            _ => {
                choice.options = vec![o];
                choice.other = None;
            }
        }
        cx.notify();
    }

    fn edit_other(
        &mut self,
        key: &str,
        q: usize,
        multi: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let choice = self.choice(key, q);
        if !multi {
            choice.options.clear();
        }
        let (input, _) = choice.other.get_or_insert_with(|| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Type your answer…"));
            let changed = cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            (input, changed)
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn answers(
        &self,
        key: &str,
        questions: &[Question],
        cx: &App,
    ) -> Option<BTreeMap<String, String>> {
        let choices = self.picked.get(key)?;
        questions
            .iter()
            .enumerate()
            .map(|(q, question)| {
                let choice = choices.get(q)?;
                let typed = choice
                    .other
                    .as_ref()
                    .map(|(input, _)| input.read(cx).value());
                let labels: Vec<_> = choice
                    .options
                    .iter()
                    .map(|&o| question.options[o].label.as_str())
                    .chain(
                        typed
                            .as_deref()
                            .map(str::trim)
                            .filter(|text| !text.is_empty()),
                    )
                    .collect();
                (!labels.is_empty()).then(|| (question.question.clone(), labels.join(", ")))
            })
            .collect()
    }

    fn submit_questions(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let answers = {
            let app: &App = cx;
            self.session.read(app).sessions.iter().rev().find_map(|s| {
                s.read(app).items.iter().rev().find_map(|i| match i {
                    Item::Ask {
                        id: ask_id,
                        questions,
                        answer: Answer::Waiting,
                        ..
                    } if ask_id == id => self.answers(id, questions, app),
                    _ => None,
                })
            })
        };
        if let Some(answers) = answers {
            Self::reply(&self.session, id, AskAnswer::Questions(answers), cx);
            self.focus(window, cx);
        }
    }

    fn reply(chat: &Entity<Chat>, id: &str, answer: AskAnswer, cx: &mut App) {
        let scope = chat.read(cx).scope();
        let run = Waiting::get(cx)
            .ask_in(scope, id)
            .and_then(|e| match &e.kind {
                WaitingKind::Ask { session, .. } => session.upgrade(),
                _ => None,
            });
        if let Some(run) = run.filter(|s| chat.read(cx).sessions.contains(s)) {
            super::answer(&run, id.into(), answer, cx);
        } else {
            super::say("The ask is no longer waiting.", cx);
        }
    }

    /// The docs whose covered files the turn changed, each opening on a click, and a button that
    /// asks the session to update them.
    fn docs(&self, i: usize, repo: &str, needs: &[Need], cx: &App) -> AnyElement {
        let t = theme(cx);
        let label = needs.iter().map(|n| format!("`{}` {}", n.doc, n.section));
        let label = format!("Docs may need: {}", label.collect::<Vec<_>>().join(", "));
        let local = !self.session.read(cx).is_mirror();
        let docs = needs.iter().enumerate().map(|(j, n)| {
            let loc = Location {
                repo: repo.into(),
                rev: None,
                path: n.doc.clone(),
                line: None,
                doc: None,
            };
            let text = SharedString::from(format!("{} {}", n.doc, n.section));
            let tip = text.clone();
            div()
                .id(SharedString::from(format!("chat.docs.{i}.{j}")))
                .min_w_0()
                .max_w_full()
                .truncate()
                .font_family(theme::mono(cx))
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .when(local, |d| {
                    d.cursor_pointer()
                        .hover(|s| s.text_color(t.fg))
                        .on_hint_click(move |_, _, cx| kernel::nav::open(cx, loc.clone()))
                })
                .child(text)
        });
        let prompt = kernel::docs::prompt(repo, needs);
        let chat = self.session.clone();
        let busy = chat.read(cx).busy(cx);
        let ask = local.then(|| {
            let b = ui::button(("chat.docs.ask", i), "Ask to update them", cx)
                .role(Role::Button)
                .when(!busy, |b| {
                    b.on_hint_click(move |_, _, cx| {
                        chat.update(cx, |c, cx| c.send(prompt.clone(), cx));
                    })
                })
                .when(busy, |b| b.opacity(0.5).cursor_default());
            ui::disabled(b, busy).test_support()
        });
        self.row(i, label)
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space::SM)
            .text_size(text::small())
            .text_color(t.muted)
            .child("Docs may need:")
            .children(docs)
            .children(ask)
            .into_any_element()
    }

    fn changes(
        &self,
        i: usize,
        at: At,
        item: &Item,
        ctx: &RowCtx,
        cx: &App,
    ) -> (AnyElement, Option<AnyElement>) {
        let Item::Changes {
            id: change,
            repo,
            start,
            end,
            files,
            back,
        } = item
        else {
            unreachable!()
        };
        let t = theme(cx);
        let chat = self.session.read(cx);
        let busy = chat.busy(cx);
        let online = super::connected(chat, cx);
        let scope = chat.scope().clone();
        let local = scope.is_local();
        let session = chat.sessions[at.0].entity_id();
        let entry = chat.sessions[at.0].read(cx).entry_id().to_owned();
        let workset = chat
            .owner()
            .map_or(detached_core::sessions::MAIN, |(_, id)| id)
            .to_owned();
        let n = files.len();
        let mut title = match n {
            1 => "1 file changed".to_string(),
            _ => format!("{n} files changed"),
        };
        if chat.repo != *repo {
            title += &format!(" in {}", Workspace::get(cx).name_of(repo));
        }
        let expanded = self.changed_files.contains(&at);
        let mono = theme::mono(cx);
        let expanded_rows: Vec<_> = if expanded {
            files
                .iter()
                .enumerate()
                .map(|(j, f)| {
                    let st = status_of(f);
                    let doc = Doc::Diff(DiffDoc {
                        repo: repo.to_string(),
                        path: f.path.clone(),
                        orig_path: f.orig_path.clone(),
                        left: Side::Rev { rev: start.into() },
                        right: Side::Rev { rev: end.into() },
                    });
                    let rel = f.path.clone();
                    let abs = ui::menu::checkout_path(repo, &f.path);
                    let abs_path = PathBuf::from(&abs);
                    let row_focus = ctx
                        .focus
                        .get(&format!("chat.file.focus.{session:?}.{}.{j}", at.1))
                        .cloned();
                    let open_doc = {
                        let (scope, workset, doc) = (scope.clone(), workset.clone(), doc.clone());
                        Rc::new(move |w: &mut Window, cx: &mut App| {
                            if Workspace::get(cx).scope().id() == &scope
                                && Workspace::get(cx).session_id() == workset
                            {
                                crate::dock::open_beside(doc.clone(), false, false, w, cx);
                                if Workspace::get(cx).shown() == Some(&doc) {
                                    let (tabs, active) = crate::dock::focused_tabs(cx);
                                    if let Some((tab, _)) = tabs.get(active) {
                                        crate::dock::select_tab(*tab, w, cx);
                                    }
                                }
                            }
                        })
                    };
                    let menu_open = open_doc.clone();
                    let dir = f.path.rsplit_once('/').map(|(dir, _)| dir.to_string());
                    let path_tip = SharedString::from(f.path.clone());
                    ui::row(SharedString::from(format!("chat.file.{i}.{j}")), false, cx)
                        .test_support()
                        .relative()
                        .when_some(row_focus, |d, f| {
                            let click_focus = f.clone();
                            d.track_focus(&f)
                                .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
                                .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                                    if !w.default_prevented() {
                                        w.focus(&click_focus, cx);
                                    }
                                })
                        })
                        .aria_label(path_tip.clone())
                        .tooltip(move |window, cx| Tooltip::new(path_tip.clone()).build(window, cx))
                        .h(size::status())
                        .gap(space::SM)
                        .on_hint_click(move |_, w, cx| open_doc(w, cx))
                        .on_context_menu(move |_| {
                            let mut menu = ui::Menu::default().item("Show Diff", {
                                let open = menu_open.clone();
                                move |w, cx| open(w, cx)
                            });
                            if local && st != ui::Status::Deleted {
                                menu = menu.item(
                                    files::REVEAL_LABEL,
                                    files::reveal_menu_item(abs_path.clone()),
                                );
                            }
                            menu.separator()
                                .item("Copy Relative Path", ui::menu::copy_path(&rel))
                                .item("Copy Absolute Path", ui::menu::copy_path(&abs))
                        })
                        .child(ui::status(st, cx))
                        .child(
                            div()
                                .id(SharedString::from(format!("chat.file.name.{i}.{j}")))
                                .test_support()
                                .flex_shrink(1.)
                                .when(dir.is_some(), |d| d.max_w(relative(0.65)))
                                .min_w_0()
                                .truncate()
                                .font_family(mono.clone())
                                .text_color(t.fg)
                                .child(folder_name(&f.path).to_string()),
                        )
                        .children(dir.map(|d| {
                            div()
                                .id(SharedString::from(format!("chat.file.dir.{i}.{j}")))
                                .test_support()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(d)
                        }))
                })
                .collect()
        } else {
            Vec::new()
        };
        let button = |id: &'static str, label: String, action: RestoreAction| {
            let (session, entry, change) = (self.session.clone(), entry.clone(), change.clone());
            let button = match id {
                "chat.back.confirm" => ui::primary_button((id, i), label, cx),
                "chat.back.cancel" => ui::button((id, i), label, cx),
                _ => ui::icon_button((id, i), label, cx),
            }
            .h(size::status())
            .role(Role::Button)
            .when(!busy, |b| {
                b.on_hint_click(move |_, _, cx| {
                    super::command(
                        &session,
                        ChatAction::Restore {
                            entry: entry.clone(),
                            change: change.clone(),
                            action: action.clone(),
                        },
                        cx,
                    );
                })
            })
            .when(busy, |b| b.opacity(0.5).cursor_default());
            ui::disabled(button, busy).test_support()
        };
        let restore = |label: &'static str| {
            online
                .then(|| button("chat.back", label.into(), RestoreAction::Plan).into_any_element())
        };
        let (state, action, detail) = match back {
            Back::Idle => ("", restore("Restore…"), None),
            Back::Failed(e) => (
                "failed",
                restore("Restore…"),
                Some(format!("Cannot go back: {e}").into_any_element()),
            ),
            Back::Working => (
                "working",
                Some(ui::icon_slot(ui::spinner(t.accent)).into_any_element()),
                None,
            ),
            Back::Planned { id, plan } => {
                let todo: Vec<&str> = (plan.changes.iter())
                    .filter(|c| c.skip.is_none())
                    .map(|c| c.path.as_str())
                    .collect();
                let mut said = todo[..todo.len().min(3)].join(", ");
                if todo.len() > 3 {
                    said += &format!(" +{} more", todo.len() - 3);
                }
                let kept = plan.changes.iter().filter_map(|c| {
                    let why = match c.skip {
                        Some(Skip::Edited) => "kept: changed since the turn",
                        Some(Skip::Ignored) => "kept: ignored now, no copy to undo with",
                        Some(Skip::Submodule) => "kept: a submodule",
                        None if c.edited && !c.remove => {
                            "restored, over changes made since the turn"
                        }
                        None => return None,
                    };
                    Some(div().child(format!("{}: {why}", c.path)))
                });
                let confirm = (!todo.is_empty()).then(|| {
                    let label = match todo.len() {
                        1 => "Restore 1 file".to_string(),
                        n => format!("Restore {n} files"),
                    };
                    button(
                        "chat.back.confirm",
                        label,
                        RestoreAction::Confirm(id.clone()),
                    )
                });
                let ask = online.then(|| {
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(size::GAP)
                        .pt(space::XS)
                        .child(div().text_color(t.fg).child("Restore files?"))
                        .child(button(
                            "chat.back.cancel",
                            "Cancel".into(),
                            RestoreAction::Cancel(id.clone()),
                        ))
                        .children(confirm)
                });
                let plan = div()
                    .id(("chat.back.plan", i))
                    .test_support()
                    .role(Role::Group)
                    .aria_label("Confirm restore")
                    .flex()
                    .flex_col()
                    .gap(space::XXS)
                    .when(!said.is_empty(), |d| d.child(said))
                    .children(kept)
                    .child("Ignored files and submodules are not covered. You can undo this.")
                    .children(ask);
                ("planned", None, Some(plan.into_any_element()))
            }
            Back::Done { .. } => ("restored", restore("Undo restore…"), None),
        };
        let me = self.me.clone();
        let count = ui::titled(
            ui::icon_button(
                ("chat.files", i),
                div().min_w_0().truncate().child(title.clone()),
                cx,
            )
            .flex_initial()
            .min_w_0()
            .overflow_hidden()
            .h(size::status()),
            format!("{title} — Edits anyone made in this folder during the turn show here too."),
        )
        .aria_label(SharedString::from(title.clone()))
        .aria_expanded(expanded)
        .test_support()
        .on_hint_click(move |_, _, cx| {
            me.update(cx, |this, cx| {
                if !this.changed_files.remove(&at) {
                    this.changed_files.insert(at);
                }
                cx.notify();
            })
            .ok();
        });
        let summary = div()
            .id(("chat.item", i))
            .test_support()
            .aria_label(SharedString::from(
                format!("{title} {state}").trim_end().to_string(),
            ))
            .flex()
            .min_w_0()
            .max_w_full()
            .items_center()
            .text_size(text::small())
            .text_color(t.muted)
            .child(count)
            .when(matches!(back, Back::Done { .. }), |d| {
                d.child(div().flex_none().child("· Restored"))
            })
            .when(action.is_some(), |d| d.child(div().flex_none().child("·")))
            .children(action);
        let below = (expanded || detail.is_some()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(space::XXS)
                .text_size(text::small())
                .text_color(t.muted)
                .when(expanded, |b| b.children(expanded_rows))
                .children(detail)
                .into_any_element()
        });
        (summary.into_any_element(), below)
    }

    /// The repo's own settings, until the user trusts them or puts it off.
    fn review(&self, max_h: Pixels, shrink: bool, cx: &App) -> Option<AnyElement> {
        let t = theme(cx);
        let chat = self.session.read(cx);
        let p = chat.review.as_ref()?;
        let until = match chat.provider.repo_trust {
            RepoTrust::IsolateUntrusted => "Until you trust them, sessions here load only your own settings, so the repo's CLAUDE.md and .claude are skipped too.".to_string(),
            RepoTrust::RequireTrust => format!("{} loads them itself, so it runs here only once you trust them.", chat.provider.name),
        };
        let scope_note = "Trusting covers these files as they are; a change asks again. It also trusts future versions of the scripts they run.";
        let full_policy = format!("{until} {scope_note}");
        let brief_policy = match chat.provider.repo_trust {
            RepoTrust::IsolateUntrusted => "Skipped until trusted · changes ask again".to_string(),
            RepoTrust::RequireTrust => format!(
                "{} waits until trusted · changes ask again",
                chat.provider.name
            ),
        };
        let review = |accept| {
            let (chat, fingerprint) = (self.session.clone(), p.fingerprint.clone());
            move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
                super::command(
                    &chat,
                    ChatAction::Trust {
                        fingerprint: fingerprint.clone(),
                        accept,
                    },
                    cx,
                );
            }
        };
        let actions = super::connected(chat, cx).then(|| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(space::XS)
                .child(
                    ui::button("chat.trust.later", "Not now", cx)
                        .test_support()
                        .on_hint_click(review(false)),
                )
                .child(
                    ui::primary_button("chat.trust.accept", "Trust", cx)
                        .test_support()
                        .on_hint_click(review(true)),
                )
        });
        let header = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(space::SM)
            .min_w_0()
            .px(space::MD)
            .pt(space::SM)
            .pb(space::XS)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .gap(space::SM)
                    .min_w_0()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(ui::signal_dot(ui::Signal::Wait, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child("Repo agent settings"),
                    ),
            )
            .children(actions);
        let items_max =
            size::TRUST_ITEMS_MAX.min((max_h - size::control() * 3.).max(size::control()));
        let items = (!p.items.is_empty()).then(|| {
            let wrap = p.items.len() <= 3;
            div()
                .id("chat.trust.items")
                .test_support()
                .flex()
                .map(|d| match wrap {
                    true => d.flex_wrap().gap_x(space::SM).gap_y(space::XXS),
                    false => d
                        .flex_col()
                        .gap(space::XXS)
                        .max_h(items_max)
                        .overflow_y_scroll(),
                })
                .children(p.items.iter().map(|i| {
                    div()
                        .min_w_0()
                        .text_size(text::small())
                        .font_family(theme::mono(cx))
                        .when(wrap, |d| {
                            d.px(space::SM)
                                .py(space::XXS)
                                .rounded(radius::BADGE)
                                .bg(t.card_inset)
                                .whitespace_normal()
                        })
                        .child(i.clone())
                }))
        });
        let details_open = self.trust_details_open;
        let me = self.me.clone();
        let tip = full_policy.clone();
        let policy = ui::pressable("chat.trust.policy")
            .test_support()
            .role(Role::Button)
            .aria_label(SharedString::from(brief_policy.clone()))
            .aria_description(SharedString::from(full_policy.clone()))
            .aria_expanded(details_open)
            .flex()
            .flex_none()
            .items_center()
            .gap(space::XS)
            .min_w_0()
            .text_size(text::small())
            .text_color(t.muted)
            .cursor_pointer()
            .hover(|s| s.text_color(t.fg))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_hint_click(move |_, _, cx| {
                me.update(cx, |this, cx| {
                    this.trust_details_open = !this.trust_details_open;
                    cx.notify();
                })
                .ok();
            })
            .child(div().flex_1().min_w_0().truncate().child(brief_policy))
            .child(ui::icon_slot(
                if details_open {
                    Icon::Down
                } else {
                    Icon::Chevron
                }
                .size(control::SMALL_ICON),
            ));
        let body = div()
            .id("chat.trust.body")
            .flex()
            .flex_initial()
            .flex_col()
            .gap(space::XS)
            .min_h_0()
            .overflow_y_scroll()
            .px(space::MD)
            .pb(space::SM)
            .children(items)
            .child(policy)
            .when(details_open, |d| {
                d.child(
                    div()
                        .id("chat.trust.details")
                        .test_support()
                        .aria_label(SharedString::from(full_policy.clone()))
                        .text_size(text::small())
                        .text_color(t.muted)
                        .whitespace_normal()
                        .child(full_policy),
                )
            });
        let card = div()
            .id("chat.trust")
            .test_support()
            .aria_label(SharedString::from(format!(
                "Review: {}",
                p.items.join("; ")
            )))
            .flex()
            .map(|d| if shrink { d.flex_1() } else { d.flex_none() })
            .flex_col()
            .min_h_0()
            .max_h(max_h)
            .overflow_hidden()
            .rounded(radius::FIELD)
            .bg(t.card)
            .child(header)
            .child(body);
        Some(card.into_any_element())
    }

    /// Shortcuts and recent conversations above the composer in an empty chat.
    fn empty(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let s = self.session.read(cx);
        let enabled = kernel::chat::provider_config_in(s.scope(), cx).shows(s.provider);
        if !enabled && s.current().is_none() {
            let provider = s.provider;
            let scope = super::route(s.scope(), cx).filter(|scope| scope.is_connected());
            return div()
                .id("chat.empty")
                .test_support()
                .flex()
                .flex_col()
                .items_start()
                .gap(space::SM)
                .child(format!("{} is disabled on this device.", provider.name))
                .map(|p| match scope {
                    Some(scope) => p.child(
                        ui::button(
                            "chat.configureProvider",
                            format!("Configure {}", provider.name),
                            cx,
                        )
                        .test_support()
                        .role(Role::Button)
                        .tab_index(0)
                        .on_hint_click(move |_, window, cx| {
                            crate::settings::open_agent(scope.clone(), provider.id, window, cx)
                        }),
                    ),
                    None => p.child("Reconnect to the host to configure this provider."),
                })
                .into_any_element();
        }
        let past = self
            .past
            .iter()
            .flat_map(|(_, p)| p.read(cx).value.iter().flatten());
        let mut past: Vec<&Past> = past
            .filter(|p| enabled && p.owned && !p.archived())
            .collect();
        past.sort_by_key(|p| std::cmp::Reverse(p.modified));
        let rows: Vec<_> = past
            .into_iter()
            .take(PAST)
            .enumerate()
            .map(|(i, p)| {
                let (cwd, id, provider) = (s.repo.clone(), p.id.clone(), s.provider);
                ui::row(("chat.past", i), false, cx)
                    .test_support()
                    .aria_label(SharedString::from(p.title.clone()))
                    .h(theme::scale(px(28.)))
                    .on_hint_click(cx.listener(move |this, _, window, cx| {
                        let chat = this.session.read(cx);
                        if chat.is_mirror()
                            || !Path::new(&cwd).is_dir()
                            || super::session::has_draft(&this.session, cx)
                            || !chat.is_new(cx)
                            || super::open(cx)
                                .iter()
                                .any(|(.., s)| s.read(cx).shows(&id, cx))
                        {
                            super::resume(cwd.clone(), provider, id.clone(), cx);
                        } else if super::provider_config(cx).shows(provider) {
                            let id = id.clone();
                            this.session
                                .update(cx, |s, cx| s.open_past(provider, id, cx));
                            this.focus(window, cx);
                        }
                    }))
                    .child(div().flex_1().min_w_0().truncate().child(p.title.clone()))
                    .child(
                        div()
                            .flex_none()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child(age(now() - p.modified as i64 / 1000)),
                    )
            })
            .collect();
        let hint = |key: &'static str, what: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(space::XS)
                .child(ui::kbd(key, cx))
                .child(what)
        };
        let recent = (!rows.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .w_full()
                .pt(space::XL)
                .child(
                    div()
                        .px(space::MD)
                        .pb(space::XS)
                        .text_size(text::label())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.muted)
                        .child("Recent conversations"),
                )
                .children(rows)
        });
        div()
            .id("chat.empty")
            .test_support()
            .flex()
            .flex_col()
            .gap(space::MD)
            .w_full()
            .children(recent)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(space::LG)
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(hint("/", "commands"))
                    .child(hint("@", "files"))
                    .child(hint("Enter", "sends"))
                    .child(hint("Shift Enter", "new line")),
            )
            .into_any_element()
    }

    fn footer(&self, cx: &App) -> Option<AnyElement> {
        let t = theme(cx);
        let chat = self.session.read(cx);
        let s = chat.current().map(|s| s.read(cx))?;
        if s.tasks.is_empty() {
            return None;
        }
        let stops = super::connected(chat, cx) && !s.lacks.contains(&Piece::StopTask);
        let tasks = s.tasks.iter().enumerate().map(|(i, task)| {
            let (chat, entry, id) = (
                self.session.clone(),
                s.entry_id().to_owned(),
                task.id.clone(),
            );
            div()
                .id(("chat.task", i))
                .test_support()
                .aria_label(SharedString::from(format!(
                    "Background: {}",
                    task.description
                )))
                .flex()
                .items_center()
                .gap(space::MD)
                .h(size::control())
                .overflow_hidden()
                .text_size(text::small())
                .child(ui::icon_slot(ui::spinner(t.muted)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(t.muted)
                        .child(task.description.clone()),
                )
                .when(stops, |d| {
                    d.child(
                        ui::button(("chat.task.stop", i), "Stop", cx)
                            .test_support()
                            .on_hint_click(move |_, _, cx| {
                                super::command(
                                    &chat,
                                    ChatAction::StopTask {
                                        entry: entry.clone(),
                                        task: id.clone(),
                                    },
                                    cx,
                                );
                            }),
                    )
                })
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap(space::SM)
                .children(tasks)
                .into_any_element(),
        )
    }

    fn working_overlay(&self, cx: &App) -> Option<AnyElement> {
        let t = theme(cx);
        let chat = self.session.read(cx);
        let s = chat.current().map(|s| s.read(cx))?;
        if !s.busy() {
            return None;
        }
        let status = if s.is_waiting() {
            "Waiting for your response".into()
        } else if s.state == State::Starting {
            "Starting agent".into()
        } else {
            s.items
                .iter()
                .skip(s.history)
                .rev()
                .take_while(|item| !matches!(item, Item::End { .. }))
                .find_map(|item| match item {
                    Item::Tool(tool)
                        if matches!(tool.status.as_deref(), Some("pending" | "in_progress")) =>
                    {
                        let summary = tool_summary_in(tool, Some(&s.spec.repo), Some(96));
                        (!summary.is_empty()).then_some(summary)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| "Working".into())
        };
        let icon = if s.is_waiting() {
            Icon::Question.size(control::SMALL_ICON).into_any_element()
        } else {
            ui::spinner(t.accent).into_any_element()
        };
        let status = SharedString::from(status);
        let pill = div()
            .id("chat.working")
            .test_support()
            .aria_label(status.clone())
            .flex()
            .items_center()
            .min_w_0()
            .max_w_full()
            .overflow_hidden()
            .gap(space::SM)
            .h(size::status())
            .px(space::MD)
            .rounded(radius::PILL)
            .bg(t.popover_bg)
            .border_1()
            .border_color(t.panel_edge)
            .shadow(t.shadow.clone())
            .text_size(text::small())
            .text_color(t.muted)
            .child(ui::icon_slot(icon))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(status.clone().test_text(status)),
            );
        Some(pill.into_any_element())
    }

    fn suggestions(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.unlisted {
            let text = "Commands show once the session has started.";
            let hint = div()
                .id("chat.unlisted")
                .test_support()
                .aria_label(text)
                .px(space::MD)
                .py(space::XS)
                .text_color(theme(cx).muted)
                .child(text);
            return Some(hint.into_any_element());
        }
        let s = self.suggest.as_ref()?;
        let rows = s.items.iter().enumerate().map(|(i, (label, _))| {
            ui::row(("chat.suggest", i), i == s.hi, cx)
                .test_support()
                .aria_label(SharedString::from(label.clone()))
                .on_hint_click(cx.listener(move |this, _, window, cx| this.accept(i, window, cx)))
                .child(div().min_w_0().truncate().child(label.clone()))
        });
        Some(div().flex().flex_col().children(rows).into_any_element())
    }
}

fn is_streaming_thought(chat: &Chat, at: At, cx: &App) -> bool {
    let s = chat.sessions[at.0].read(cx);
    at.0 + 1 == chat.sessions.len()
        && at.1 + 1 == s.items.len()
        && at.1 >= s.history
        && s.state == State::Running
}

fn turn_labels(config: &TurnConfig, models: &[Model]) -> (Option<String>, Option<String>) {
    let model = config.model.as_deref().map(|m| model_label(m, models));
    let effort = config.effort.as_deref().map(effort_label);
    (model, effort)
}

fn model_label(id: &str, models: &[Model]) -> String {
    Model::find(models, id).map_or_else(|| friendly_model_id(id), |m| m.label.clone())
}

fn friendly_model_id(id: &str) -> String {
    if id.contains('-') && !id.starts_with("claude-") {
        return id.to_string();
    }
    let (id, wide) = match id.strip_suffix("[1m]") {
        Some(id) => (id, " (1M)"),
        None => (id, ""),
    };
    let mut parts = id.trim_start_matches("claude-").split('-');
    let mut name = parts.next().unwrap_or_default().chars();
    let Some(first) = name.next() else {
        return id.to_string();
    };
    let version: Vec<_> = parts.take_while(|p| p.len() <= 2).collect();
    let mut name = first.to_uppercase().to_string() + name.as_str();
    if !version.is_empty() {
        name = format!("{name} {}", version.join("."));
    }
    name + wide
}

fn kind(t: &Tool) -> String {
    t.kind
        .as_deref()
        .map(tool_label)
        .unwrap_or_default()
        .to_string()
}

fn is_command_tool(t: &Tool) -> bool {
    matches!(t.kind.as_deref(), Some("Bash" | "execute"))
}

fn title(t: &Tool) -> String {
    t.title.clone().unwrap_or_default()
}

pub(crate) fn tool_title_in(
    t: &Tool,
    checkout: Option<&str>,
    max_chars: Option<usize>,
) -> Option<String> {
    let raw = t
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    Some(if is_command_tool(t) {
        raw.to_owned()
    } else {
        crate::util::short_text_paths(raw, checkout, max_chars)
    })
}

/// A tool call in one line, its kind and target: `Write notes.txt`.
pub(crate) fn tool_summary_in(
    t: &Tool,
    checkout: Option<&str>,
    max_chars: Option<usize>,
) -> String {
    let k = kind(t);
    let first = title(t).lines().next().unwrap_or_default().to_owned();
    let target = if is_command_tool(t) {
        first
    } else {
        let budget = max_chars.map(|m| {
            let overhead = if k.is_empty() {
                0
            } else {
                k.chars().count() + 1
            };
            m.saturating_sub(overhead).max(12)
        });
        crate::util::short_text_paths(&first, checkout, budget)
    };
    let joined = format!("{k} {target}").trim().to_string();
    match max_chars {
        Some(max) => crate::util::clip(&joined, max),
        None => joined,
    }
}

const ASK_FOLD_LINES: usize = 6;
const ASK_FOLD_CHARS: usize = 480;

/// The ask's whole input for the card, and whether it is never folded (shell commands).
pub(crate) fn ask_input(tool: &Tool) -> Option<(String, bool)> {
    let input = tool.input.as_ref().filter(|v| !v.is_null())?;
    let work = tool.kind.as_deref() == Some(kernel::session::work::KIND);
    if tool.kind.as_deref() == Some(kernel::session::plan_loop::KIND) {
        if let Some(reason) = input["resume_reason"].as_str() {
            let plan = format_field("Plan", &input["plan"]);
            return Some((format!("{plan}\n{reason}"), true));
        }
        let mut lines = ["checkout", "stage_branch", "head"]
            .map(|key| format_field(key, &input[key]))
            .to_vec();
        if let Some(budget) = input["budget"].as_u64() {
            lines.push(format!("Token budget {budget}"));
        }
        for (i, step) in input["steps"].as_array().into_iter().flatten().enumerate() {
            lines.push(format!(
                "\n{}. {}",
                i + 1,
                step["item"].as_str().unwrap_or_default()
            ));
            lines.push(format_field("Check", &step["check"]));
            if let Some(paths) = step["paths"].as_array().filter(|paths| !paths.is_empty()) {
                let paths = paths
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ");
                lines.push(format!("Paths {paths}"));
            }
        }
        return Some((lines.join("\n"), true));
    }
    if tool.kind.as_deref() == Some(kernel::workset::assembly::KIND) {
        return Some((assembly_lines(tool).join("\n"), true));
    }
    if tool.kind.as_deref() == Some(kernel::finish::KIND)
        && let Some(lines) = input.get("actions").and_then(Value::as_array)
    {
        let text: Vec<_> = lines.iter().filter_map(Value::as_str).collect();
        return (!text.is_empty()).then(|| (text.join("\n"), true));
    }
    if tool.kind.as_deref() == Some(kernel::jira::ACT_KIND) {
        return jira_ask_input(input).map(|text| (text, true));
    }
    if work && input.get("scope").is_some() {
        let mut lines = estimate_lines(input);
        lines.extend(
            ["checkout", "brief"]
                .into_iter()
                .map(|key| format_field(key, &input[key])),
        );
        return Some((lines.join("\n"), true));
    }
    let bash = matches!(tool.kind.as_deref(), Some("Bash" | "execute"));
    if bash
        && let Some(obj) = input.as_object()
        && let Some(cmd) = obj.get("command").and_then(Value::as_str)
    {
        let mut text = cmd.to_string();
        for (k, v) in obj {
            if k != "command" {
                text.push('\n');
                text.push_str(&format_field(k, v));
            }
        }
        return (!text.is_empty()).then_some((text, true));
    }
    let text = match input {
        Value::String(s) => s.clone(),
        Value::Object(obj) if !obj.is_empty() => obj
            .iter()
            .map(|(k, v)| format_field(k, v))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => serde_json::to_string_pretty(input).unwrap_or_else(|_| input.to_string()),
    };
    let define = tool.kind.as_deref() == Some(kernel::proc::DEFINE);
    let forge = tool.kind.as_deref() == Some(kernel::forge::ACT_KIND);
    (!text.is_empty()).then_some((text, bash || work || define || forge))
}

fn jira_ask_input(input: &Value) -> Option<String> {
    let op = input["op"].as_str()?;
    let mut lines = Vec::new();
    match op {
        "transition" => {
            let key = input["key"].as_str().unwrap_or_default();
            let from = input["from"].as_str().unwrap_or_default();
            let to = input["to"].as_str().unwrap_or_default();
            lines.push(format!("Transition {key}: {from} -> {to}"));
            if let Some(summary) = input["summary"].as_str().filter(|s| !s.is_empty()) {
                lines.push(format!("Summary: {summary}"));
            }
        }
        "comment" => {
            let key = input["key"].as_str().unwrap_or_default();
            lines.push(format!("Comment on {key}"));
            if let Some(summary) = input["summary"].as_str().filter(|s| !s.is_empty()) {
                lines.push(format!("Summary: {summary}"));
            }
            if let Some(body) = input["body"].as_str().filter(|s| !s.is_empty()) {
                lines.push(String::new());
                lines.push(body.to_string());
            }
        }
        "assign" => {
            let key = input["key"].as_str().unwrap_or_default();
            let who = input["assignee"].as_str().unwrap_or("none");
            lines.push(if who == "me" {
                format!("Assign {key} to me")
            } else {
                format!("Unassign {key}")
            });
            if let Some(summary) = input["summary"].as_str().filter(|s| !s.is_empty()) {
                lines.push(format!("Summary: {summary}"));
            }
        }
        "create" => {
            let project = input["project"].as_str().unwrap_or_default();
            let kind = input["type"].as_str().unwrap_or_default();
            lines.push(format!("Create {kind} in {project}"));
            if let Some(summary) = input["summary"].as_str().filter(|s| !s.is_empty()) {
                lines.push(format!("Summary: {summary}"));
            }
            if let Some(desc) = input["description"].as_str().filter(|s| !s.is_empty()) {
                lines.push(String::new());
                lines.push(desc.to_string());
            }
        }
        _ => return None,
    }
    Some(lines.join("\n"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DiffLine {
    Header,
    Context,
    Added,
    Removed,
}

#[cfg(test)]
pub(crate) fn ask_diff(tool: &Tool) -> Option<Vec<(DiffLine, String)>> {
    ask_diff_in(tool, None)
}

pub(crate) fn ask_diff_in(tool: &Tool, checkout: Option<&str>) -> Option<Vec<(DiffLine, String)>> {
    let input = tool.input.as_ref().filter(|v| !v.is_null())?;
    let kind = tool.kind.as_deref()?;
    if !matches!(kind, "Edit" | "MultiEdit" | "Write" | "edit") {
        return None;
    }
    let path = input["file_path"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| tool.title.as_deref().filter(|s| !s.is_empty()))
        .map(|p| crate::util::short_path(p, checkout));
    let path = path.as_deref();
    let mut out = Vec::new();
    match kind {
        "Write" => {
            let content = input["content"].as_str()?;
            if let Some(p) = path {
                out.push((DiffLine::Header, format!("+++ {p}")));
            }
            for line in content.lines() {
                out.push((DiffLine::Added, line.to_string()));
            }
        }
        "MultiEdit" => {
            let edits = input["edits"].as_array().filter(|a| !a.is_empty())?;
            if let Some(p) = path {
                out.push((DiffLine::Header, format!("--- {p}")));
            }
            for (idx, edit) in edits.iter().enumerate() {
                if idx > 0 {
                    out.push((DiffLine::Header, "@@".into()));
                }
                let old = edit["old_string"].as_str().unwrap_or_default();
                let new = edit["new_string"].as_str().unwrap_or_default();
                diff_hunk(old, new, &mut out);
            }
        }
        _ => {
            if let (Some(old), Some(new)) =
                (input["old_string"].as_str(), input["new_string"].as_str())
            {
                if let Some(p) = path {
                    let note = if input["replace_all"].as_bool() == Some(true) {
                        format!("--- {p} (replace all)")
                    } else {
                        format!("--- {p}")
                    };
                    out.push((DiffLine::Header, note));
                }
                diff_hunk(old, new, &mut out);
            } else if let Some(changes) = input["changes"].as_array().or_else(|| input.as_array()) {
                for change in changes {
                    let Some(patch) = change["diff"].as_str().filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    if let Some(p) = change["path"].as_str().filter(|s| !s.is_empty())
                        && !patch.starts_with("--- ")
                        && !patch.starts_with("+++ ")
                    {
                        let p = crate::util::short_path(p, checkout);
                        out.push((DiffLine::Header, format!("--- {p}")));
                    }
                    parse_unified_diff(patch, &mut out);
                }
            } else {
                let patch = input["patch"].as_str().or_else(|| input["diff"].as_str())?;
                parse_unified_diff(patch, &mut out);
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

fn parse_unified_diff(patch: &str, out: &mut Vec<(DiffLine, String)>) {
    for line in patch.lines() {
        if line.starts_with("+++") || line.starts_with("---") || line.starts_with("@@") {
            out.push((DiffLine::Header, line.to_string()));
        } else if let Some(rest) = line.strip_prefix('+') {
            out.push((DiffLine::Added, rest.to_string()));
        } else if let Some(rest) = line.strip_prefix('-') {
            out.push((DiffLine::Removed, rest.to_string()));
        } else {
            let rest = line.strip_prefix(' ').unwrap_or(line);
            out.push((DiffLine::Context, rest.to_string()));
        }
    }
}

fn fold_diff(lines: &[(DiffLine, String)]) -> Option<(Vec<(DiffLine, String)>, String)> {
    let mut preview = Vec::new();
    let mut left = ASK_FOLD_CHARS;
    let mut cut_chars = false;
    for (kind, text) in lines.iter().take(ASK_FOLD_LINES) {
        if let Some((cut, _)) = text.char_indices().nth(left) {
            preview.push((*kind, format!("{}…", &text[..cut])));
            cut_chars = true;
            break;
        }
        left -= text.chars().count();
        preview.push((*kind, text.clone()));
    }
    if lines.len() > ASK_FOLD_LINES {
        Some((preview, format!("Show all {} lines", lines.len())))
    } else if cut_chars {
        Some((preview, "Show full diff".into()))
    } else {
        None
    }
}

fn diff_hunk(old: &str, new: &str, out: &mut Vec<(DiffLine, String)>) {
    let old: Vec<&str> = old.lines().collect();
    let new: Vec<&str> = new.lines().collect();
    let mut pre = 0;
    while pre < old.len() && pre < new.len() && old[pre] == new[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < old.len() - pre
        && suf < new.len() - pre
        && old[old.len() - 1 - suf] == new[new.len() - 1 - suf]
    {
        suf += 1;
    }
    for &l in &old[pre.saturating_sub(2)..pre] {
        out.push((DiffLine::Context, l.to_string()));
    }
    let a = &old[pre..old.len() - suf];
    let b = &new[pre..new.len() - suf];
    if a.len() * b.len() <= 20_000 && !a.is_empty() && !b.is_empty() {
        let (n, m) = (a.len(), b.len());
        let mut dp = vec![0u16; (n + 1) * (m + 1)];
        let w = m + 1;
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                dp[i * w + j] = if a[i] == b[j] {
                    dp[(i + 1) * w + j + 1] + 1
                } else {
                    dp[(i + 1) * w + j].max(dp[i * w + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if a[i] == b[j] {
                out.push((DiffLine::Context, a[i].to_string()));
                i += 1;
                j += 1;
            } else if dp[(i + 1) * w + j] >= dp[i * w + j + 1] {
                out.push((DiffLine::Removed, a[i].to_string()));
                i += 1;
            } else {
                out.push((DiffLine::Added, b[j].to_string()));
                j += 1;
            }
        }
        for &l in &a[i..] {
            out.push((DiffLine::Removed, l.to_string()));
        }
        for &l in &b[j..] {
            out.push((DiffLine::Added, l.to_string()));
        }
    } else {
        for &l in a {
            out.push((DiffLine::Removed, l.to_string()));
        }
        for &l in b {
            out.push((DiffLine::Added, l.to_string()));
        }
    }
    let tail = old.len() - suf;
    for &l in &old[tail..(tail + 2).min(old.len())] {
        out.push((DiffLine::Context, l.to_string()));
    }
}

pub(crate) fn diff_text(lines: &[(DiffLine, String)]) -> String {
    lines
        .iter()
        .map(|(kind, text)| match kind {
            DiffLine::Header => text.clone(),
            DiffLine::Context => format!(" {text}"),
            DiffLine::Added => format!("+{text}"),
            DiffLine::Removed => format!("-{text}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn render_diff(lines: &[(DiffLine, String)], cx: &App) -> Div {
    let t = theme(cx);
    div()
        .flex()
        .flex_col()
        .w_full()
        .children(lines.iter().map(|(kind, text)| {
            match kind {
                DiffLine::Header => div()
                    .w_full()
                    .px(space::XS)
                    .text_color(t.muted)
                    .whitespace_normal()
                    .child(text.clone()),
                DiffLine::Context => div()
                    .w_full()
                    .px(space::XS)
                    .text_color(t.fg)
                    .whitespace_normal()
                    .child(format!(" {text}")),
                DiffLine::Added => div()
                    .flex()
                    .w_full()
                    .px(space::XS)
                    .bg(t.added_bg)
                    .child(div().flex_none().text_color(t.added).child("+"))
                    .child(
                        div()
                            .min_w_0()
                            .text_color(t.fg)
                            .whitespace_normal()
                            .child(text.clone()),
                    ),
                DiffLine::Removed => div()
                    .flex()
                    .w_full()
                    .px(space::XS)
                    .bg(t.deleted_bg)
                    .child(div().flex_none().text_color(t.deleted).child("-"))
                    .child(
                        div()
                            .min_w_0()
                            .text_color(t.fg)
                            .whitespace_normal()
                            .child(text.clone()),
                    ),
            }
        }))
}

fn thought_tail(text: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n")
}

fn chat_repos(chat: &Chat, cx: &App) -> Vec<String> {
    let mut repos = Vec::new();
    let mut push = |p: String| {
        if !repos.iter().any(|r| r == &p) {
            repos.push(p);
        }
    };
    for r in &chat.checkouts {
        push(r.path.clone());
    }
    if let Some(s) = chat.current() {
        for r in s.read(cx).repos(cx) {
            push(r);
        }
    }
    let w = Workspace::get(cx);
    if w.scope().id() == chat.scope()
        && chat
            .owner()
            .is_none_or(|(ws, id)| w.id() == Some(ws) && w.session_id() == id)
    {
        for r in w.session_repos() {
            push(r.path.clone());
        }
    }
    push(chat.repo.clone());
    repos
}

fn chat_scoped_repos(chat: &Chat, cx: &App) -> Vec<String> {
    let mut all = Vec::new();
    let mut push = |p: String| {
        if !all.iter().any(|r| r == &p) {
            all.push(p);
        }
    };
    let w = Workspace::get(cx);
    let live = w.scope().id() == chat.scope()
        && chat
            .owner()
            .is_none_or(|(ws, id)| w.id() == Some(ws) && w.session_id() == id);
    if live {
        for r in w.session_repos() {
            push(r.path.clone());
        }
    } else if let Some(s) = chat.current() {
        let repos = s.read(cx).repos(cx);
        return if repos.is_empty() {
            vec![chat.repo.clone()]
        } else {
            repos
        };
    } else {
        for r in &chat.checkouts {
            push(r.path.clone());
        }
    }
    drop(push);
    let session_chat = chat.all_repos
        || chat.current().map_or_else(
            || {
                chat.owner().is_some_and(|(ws, id)| {
                    id != detached_core::sessions::MAIN
                        && (detached_core::sessions::chat_owner(kernel::core(cx), &chat.repo)
                            == Some((ws, id))
                            || (chat.is_mirror() && !all.iter().any(|r| r == &chat.repo)))
                })
            },
            |s| {
                let spec = &s.read(cx).spec;
                spec.session_chat || !spec.session_repos.is_empty()
            },
        );
    if session_chat {
        return if all.is_empty() {
            vec![chat.repo.clone()]
        } else {
            all
        };
    }
    if all.iter().any(|r| r == &chat.repo) {
        return vec![chat.repo.clone()];
    }
    let folder = Path::new(&chat.repo);
    let inside: Vec<String> = all
        .into_iter()
        .filter(|r| Path::new(r).starts_with(folder))
        .collect();
    if inside.is_empty() {
        vec![chat.repo.clone()]
    } else {
        inside
    }
}

fn resolve_file(
    repos: &[String],
    default_repo: &str,
    raw: &str,
    allow_relative: bool,
) -> Option<Location> {
    let p = Path::new(raw);
    let candidate = if p.is_absolute() {
        p.to_path_buf()
    } else if !allow_relative
        || p.components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return None;
    } else {
        Path::new(default_repo).join(p)
    };
    let best = repos
        .iter()
        .filter_map(|repo| {
            let rel = candidate.strip_prefix(Path::new(repo)).ok()?;
            let path = rel.to_str()?.trim_start_matches(['/', '\\']);
            (!path.is_empty()).then(|| (repo.len(), repo.clone(), path.replace('\\', "/")))
        })
        .max_by_key(|(len, ..)| *len);
    let (_, repo, path) = best?;
    Some(Location {
        repo,
        rev: None,
        path,
        line: None,
        doc: None,
    })
}

fn assembly_lines(tool: &Tool) -> Vec<String> {
    let Some(input) = &tool.input else {
        return vec![];
    };
    let mut lines = estimate_lines(input);
    lines.extend(
        input["worktrees"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|line| line.as_str().map(str::to_string)),
    );
    lines
}

fn estimate_lines(input: &Value) -> Vec<String> {
    let Ok(scope) = serde_json::from_value::<Scope>(input["scope"].clone()) else {
        return vec![];
    };
    let count = |n, unit| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    let context = if scope.fits_context {
        "fits one context"
    } else {
        "needs multiple contexts"
    };
    let mut scope_parts = vec![
        "Scope".to_string(),
        count(scope.items, "item"),
        format!("~{}", count(scope.files, "file")),
        count(scope.repos, "repo"),
    ];
    if scope.owner_decisions > 0 {
        scope_parts.push(count(scope.owner_decisions, "owner decision"));
    }
    scope_parts.push(context.into());
    let mut lines = vec![scope_parts.join(" · ")];
    if let Some(Ok(estimate)) = input
        .get("estimate")
        .map(|e| serde_json::from_value::<Estimate>(e.clone()))
    {
        match estimate {
            Estimate {
                duration_ms: Some(ms),
                samples,
                limit_share,
            } => {
                let duration = span((ms / 1000) as i64);
                let mut parts = vec![format!(
                    "Estimated agent time · {duration} · {samples} comparable runs"
                )];
                parts.extend(
                    limit_share.into_iter().map(|(window, percent)| {
                        format!("About {percent:.2}% of the {window} limit")
                    }),
                );
                lines.push(parts.join(" · "));
            }
            Estimate { samples, .. } if samples > 0 => {
                lines.push(format!(
                    "{samples} of {MIN_ESTIMATE_RUNS} comparable runs for an estimate"
                ));
            }
            _ => {}
        }
    }
    lines
}

fn format_field(k: &str, v: &Value) -> String {
    match v {
        Value::String(s) if s.contains('\n') => format!("{k}:\n{s}"),
        Value::String(s) => format!("{k}: {s}"),
        Value::Object(_) | Value::Array(_) => format!(
            "{k}: {}",
            serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string())
        ),
        _ => format!("{k}: {v}"),
    }
}

#[derive(Debug, PartialEq, Eq)]
struct MissionItem {
    label: String,
    tip: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
struct MissionLayout {
    primary: Vec<(String, String)>,
    workers: Vec<MissionItem>,
    loops: Vec<MissionItem>,
    secondary: Vec<(String, String)>,
}

fn mission_layout(b: &Brief) -> MissionLayout {
    let count = |n: usize, unit| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    let agent = |a: &AgentChoice| {
        [&a.provider, &a.model, &a.effort]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" ")
    };
    let workers = b
        .workers
        .iter()
        .map(|w| {
            let first = w.brief.lines().next().unwrap_or_default();
            let label = match w.repo.as_deref() {
                Some(repo) => format!("{} — {first}", folder_name(repo)),
                None => first.to_string(),
            };
            let mut details = Vec::new();
            if !w.brief.is_empty() {
                details.push(w.brief.clone());
            }
            let a = agent(&w.agent);
            if !a.is_empty() {
                details.push(format!("Agent: {a}"));
            }
            if let Some(repo) = w.repo.as_deref().filter(|r| !r.is_empty()) {
                details.push(repo.to_string());
            }
            MissionItem {
                label,
                tip: (!details.is_empty()).then(|| details.join(" · ")),
            }
        })
        .collect();
    let loops = b
        .loops
        .iter()
        .map(|p| {
            let label = format!(
                "{} · {} — {}",
                folder_name(&p.repo),
                p.branch,
                count(p.steps.len(), "step")
            );
            let mut details = vec![label.clone()];
            if let Some(budget) = p.budget {
                details.push(format!("Budget: {budget} tokens"));
            }
            let a = agent(&p.agent);
            if !a.is_empty() {
                details.push(format!("Agent: {a}"));
            }
            if p.repo != folder_name(&p.repo) {
                details.push(p.repo.clone());
            }
            MissionItem {
                label,
                tip: Some(details.join(" · ")),
            }
        })
        .collect();
    let primary = if b.goal.trim().is_empty() {
        Vec::new()
    } else {
        vec![("Goal".into(), b.goal.clone())]
    };
    let decisions = b
        .decisions
        .iter()
        .map(|d| format!("• {d}"))
        .collect::<Vec<_>>()
        .join("\n");
    let secondary = [
        ("Limits".into(), b.limits.clone()),
        ("Done when".into(), b.acceptance.clone()),
        ("Checked by".into(), b.verification.clone()),
        ("Playbook".into(), b.playbook.clone().unwrap_or_default()),
        ("Decisions".into(), decisions),
    ]
    .into_iter()
    .filter(|(_, value)| !value.trim().is_empty())
    .collect();
    MissionLayout {
        primary,
        workers,
        loops,
        secondary,
    }
}

fn resolved_ask_summary(
    answer: Answer,
    tool: &Tool,
    tool_title: &str,
    questions: usize,
    is_mission: bool,
    resume_plan: bool,
) -> String {
    let first = tool_title
        .split_once('\n')
        .map_or(tool_title, |(line, _)| line.trim_end());
    let with_detail = |base: &str| {
        if first.is_empty() {
            base.to_string()
        } else {
            format!("{base}: {first}")
        }
    };
    let pick = |ok: &'static str, rejected: &'static str, gone: &'static str| match answer {
        Answer::Once | Answer::Always | Answer::Auto => ok,
        Answer::Rejected => rejected,
        _ => gone,
    };
    if questions > 0 {
        let unit = if questions == 1 {
            "question"
        } else {
            "questions"
        };
        return format!(
            "{} {questions} {unit}",
            pick("Answered", "Skipped", "No answer ·")
        );
    }
    if is_mission {
        return pick(
            "Approved mission scope",
            "Declined mission scope",
            "No answer · mission scope",
        )
        .into();
    }
    match tool.kind.as_deref() {
        Some(launch::KIND) => with_detail(pick(
            "Started Council",
            "Declined Council",
            "No answer · Council",
        )),
        Some(kernel::workset::assembly::KIND) => pick(
            "Assembled session",
            "Declined session assembly",
            "No answer · assemble session",
        )
        .into(),
        Some(kernel::session::work::KIND) => {
            pick("Started worker", "Declined worker", "No answer · worker").into()
        }
        Some(kernel::proc::DEFINE) => with_detail(match answer {
            Answer::Auto => "Auto-defined process",
            _ => pick(
                "Defined process",
                "Declined process",
                "No answer · define process",
            ),
        }),
        Some(kernel::finish::KIND) => pick(
            "Finished session",
            "Declined finishing session",
            "No answer · finish session",
        )
        .into(),
        Some(kernel::jira::ACT_KIND) => {
            let tracker = tool
                .input
                .as_ref()
                .and_then(|i| i["tracker"].as_str())
                .unwrap_or("Jira");
            let base = match answer {
                Answer::Once | Answer::Always | Answer::Auto => format!("Updated {tracker}"),
                Answer::Rejected => format!("Declined {tracker}"),
                _ => format!("No answer · {tracker}"),
            };
            with_detail(&base)
        }
        Some(kernel::session::plan_loop::KIND) => pick(
            if resume_plan {
                "Continued plan loop"
            } else {
                "Started plan loop"
            },
            "Declined plan loop",
            "No answer · plan loop",
        )
        .into(),
        _ => {
            let verb = match answer {
                Answer::Once => "Allowed",
                Answer::Always => "Always allowed",
                Answer::Auto => "Auto-allowed",
                Answer::Rejected => "Denied",
                _ => "No answer",
            };
            with_detail(&format!("{verb} {}", kind(tool)))
        }
    }
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    chars
        .next()
        .map_or(String::new(), |f| f.to_uppercase().chain(chars).collect())
}

/// Folds long non-command ask inputs into a preview and expand label.
fn fold_input(text: &str) -> Option<(String, String)> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() > ASK_FOLD_LINES {
        let preview = lines[..ASK_FOLD_LINES].join("\n");
        let preview = match preview.char_indices().nth(ASK_FOLD_CHARS) {
            Some((cut, _)) => format!("{}…", &preview[..cut]),
            None => preview,
        };
        return Some((preview, format!("Show all {} lines", lines.len())));
    }
    if let Some((cut, _)) = text.char_indices().nth(ASK_FOLD_CHARS) {
        return Some((format!("{}…", &text[..cut]), "Show full input".into()));
    }
    None
}

/// The end of what a call printed, or why it was denied.
fn output(t: &Tool) -> String {
    t.output_text()
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ToolState {
    Done,
    Unknown,
    Failed,
    Running,
}

impl ToolState {
    fn label(self) -> &'static str {
        match self {
            Self::Done => "ok",
            Self::Unknown => "outcome unknown",
            Self::Failed => "failed",
            Self::Running => "running",
        }
    }

    fn icon(self, cx: &App) -> AnyElement {
        let t = theme(cx);
        let (color, icon) = match self {
            Self::Done => (t.success, Icon::Check),
            Self::Unknown => (t.muted, Icon::Minus),
            Self::Failed => (t.error, Icon::Close),
            Self::Running => return ui::icon_slot(ui::spinner(t.accent)).into_any_element(),
        };
        ui::icon_slot(
            div()
                .text_color(color)
                .child(icon.size(control::SMALL_ICON)),
        )
        .into_any_element()
    }
}

fn council_lines(t: &Tool, shown_repo: Option<&str>) -> Vec<String> {
    let get = |k: &str| t.input.as_ref().and_then(|i| i.get(k));
    let text = |k: &str| get(k).and_then(|v| v.as_str()).unwrap_or_default();
    let mut lines = Vec::new();
    let repo = text("repo");
    if !repo.is_empty() && shown_repo != Some(repo) {
        lines.push(format!("Repo: {repo}"));
    }
    let subject = text("subject");
    if !subject.is_empty() {
        lines.push(subject.into());
    }
    lines.extend(
        get("budget")
            .and_then(|b| b.as_u64())
            .map(|b| format!("Budget: {} tokens, then it pauses and asks", tokens(b))),
    );
    lines.extend(
        get("estimate")
            .and_then(|e| e.as_u64())
            .map(|e| format!("About {} tokens, from earlier runs", tokens(e))),
    );
    let why = text("why");
    lines.push(match get("trusted").and_then(|w| w.as_bool()) {
        Some(true) => format!("Trusted: {why}"),
        _ => format!("Untrusted: {why}. It runs sandboxed and read-only."),
    });
    let on = |k: &str| get(k).and_then(|w| w.as_bool()) == Some(true);
    if on("blocked") {
        lines.push(
            "Its agent settings are not accepted: accept them in the Council form first.".into(),
        );
    } else if on("unaccepted") {
        lines.push(
            "Its agent settings are not accepted: Claude stands in where Codex would load them."
                .into(),
        );
    }
    lines
}

fn tokens(n: u64) -> String {
    match n {
        0..1000 => n.to_string(),
        _ => format!("{:.1}k", n as f64 / 1000.),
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

fn tooltip(tip: SharedString, window: &mut Window, cx: &mut App) -> AnyView {
    Tooltip::element(move |_, _| tip.clone().test_text(tip.clone())).build(window, cx)
}

/// A picker in the bar: its value only, with its title and details in `aria_label` and hover tooltip.
fn picker(
    id: &'static str,
    title: &'static str,
    value: String,
    tip: Option<String>,
    menu: Option<DrawnMenu>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let t = theme(cx);
    // Only a model's name is long enough to need cutting.
    let shrink = id == "chat.model";
    let hover: SharedString = match tip {
        Some(detail) => format!("{title}: {value} · {detail}").into(),
        None => format!("{title}: {value}").into(),
    };
    let value_el = div()
        .min_w_0()
        .truncate()
        .text_color(t.fg)
        .child(value.clone().test_text(value.clone()));
    let trigger = ui::icon_button(id, value_el, cx)
        .role(Role::Button)
        .aria_label(title)
        .aria_description(SharedString::from(value))
        .tooltip(move |window, cx| tooltip(hover.clone(), window, cx))
        .h(size::control())
        .px(size::CONTROL_PAD)
        .whitespace_nowrap()
        .when(shrink, |b| {
            b.flex_shrink(1.)
                .min_w_0()
                .overflow_hidden()
                .max_w(size::model_max())
        })
        .children(menu.is_some().then(|| Icon::Down.size(size::CHEVRON)));
    match menu {
        Some(menu) => (menu.button(
            SharedString::from(format!("{id}.menu")),
            trigger.test_support(),
            window,
            cx,
        ))
        .anchor(Anchor::BottomLeft)
        .map(|m| match shrink {
            true => m.flex_shrink(1.).min_w_0(),
            false => m.flex_none(),
        })
        .into_any_element(),
        None => ui::disabled(trigger, true)
            .test_support()
            .into_any_element(),
    }
}

fn provider_rows(cx: &App) -> Vec<(&'static Provider, &'static str, bool)> {
    let agents = Agents::global(cx);
    let a = agents.read(cx);
    let config = super::provider_config(cx);
    a.rows
        .iter()
        .map(|r| {
            let p = r.provider;
            let login = r.cli.as_ref().map(|c| c.login);
            let (status, enabled) = match login {
                _ if !config.shows(p) => ("Off", false),
                _ if !a.loaded() => ("Checking…", false),
                None => ("CLI not found", false),
                _ if config.adapter(p).is_some() && r.installed.current.is_none() => {
                    ("No adapter", false)
                }
                Some(LoginStatus::LoggedOut) => ("Not logged in", false),
                Some(LoginStatus::LoggedIn) => ("Logged in", true),
                Some(LoginStatus::Unknown) => ("Login status unknown", true),
            };
            (p, status, enabled)
        })
        .collect()
}

fn placeholder(name: &str) -> String {
    format!("Message {name}…")
}

fn seconds(ms: u64) -> String {
    match ms {
        0..60_000 => format!("{:.1} s", ms as f64 / 1000.),
        _ => format!("{} min {} s", ms / 60_000, ms % 60_000 / 1000),
    }
}

/// A meter's number: `fg`, or `warning` when it runs low.
fn number(n: String, low: bool, cx: &App) -> Div {
    let t = theme(cx);
    div()
        .text_color(if low { t.warning } else { t.fg })
        .child(n)
}

/// A 48px bar `fill` percent full, in `warning` when it runs low: low is a caution, not a failure.
fn meter(fill: f32, low: bool, cx: &App) -> Div {
    let t = theme(cx);
    div()
        .flex_none()
        .w(px(48.))
        .h(px(4.))
        .rounded_full()
        .bg(t.line)
        .child(
            div()
                .id("chat.meter.fill")
                .test_support()
                .h_full()
                .rounded_full()
                .bg(if low { t.warning } else { t.accent })
                .w(relative(fill.clamp(0., 100.) / 100.)),
        )
}

#[cfg(test)]
mod tests {
    use detached_core::backend::Tool;
    use serde_json::json;

    use super::{ask_input, fold_input, friendly_model_id};

    #[test]
    fn a_model_id_reads_as_its_family_and_version() {
        assert_eq!(friendly_model_id("claude-opus-4-5-20251101"), "Opus 4.5");
        assert_eq!(
            friendly_model_id("claude-sonnet-4-5-20250929[1m]"),
            "Sonnet 4.5 (1M)"
        );
        assert_eq!(friendly_model_id("claude-fable-5-1"), "Fable 5.1");
        assert_eq!(friendly_model_id("good"), "Good");
    }

    #[test]
    fn ask_input_shows_bash_in_full_and_formats_other_tools() {
        let long = "x".repeat(250);
        let bash = Tool {
            kind: Some("Bash".into()),
            title: Some(long[..200].into()),
            input: Some(json!({"command": format!("{long}\nrm -rf /"), "timeout": 5000})),
            ..Tool::default()
        };
        assert_eq!(
            ask_input(&bash),
            Some((format!("{long}\nrm -rf /\ntimeout: 5000"), true))
        );

        let write = Tool {
            kind: Some("Write".into()),
            title: Some("notes.txt".into()),
            input: Some(json!({"file_path": "notes.txt", "content": "a\nb"})),
            ..Tool::default()
        };
        let (text, full) = ask_input(&write).unwrap();
        assert!(!full);
        assert!(text.contains("file_path: notes.txt"), "{text}");
        assert!(text.contains("content:\na\nb"), "{text}");

        let bare = Tool {
            kind: Some("edit".into()),
            title: Some("Write notes.txt".into()),
            input: None,
            ..Tool::default()
        };
        assert_eq!(ask_input(&bare), None);
    }

    #[test]
    fn a_mission_brief_reads_as_compact_rows_with_hover_metadata() {
        let brief = serde_json::from_value(json!({
            "goal": "Ship it",
            "limits": "",
            "acceptance": "Tests pass",
            "verification": "CI",
            "decisions": ["Keep the API"],
            "workers": [
                {"repo": "/src/app", "brief": "Fix the bug\nmore", "agent": {"model": "opus"}},
                {"brief": "Write a thorough single-line brief without extra metadata"}
            ],
            "loops": [
                {"repo": "/src/api", "branch": "loop", "steps": [], "budget": 900},
                {"repo": "web", "branch": "feat/very-long-branch-name", "steps": []}
            ]
        }))
        .unwrap();
        let layout = super::mission_layout(&brief);
        let s = |label: &str, value: &str| (label.to_string(), value.to_string());
        assert_eq!(layout.primary, [s("Goal", "Ship it")]);
        assert_eq!(
            layout.workers,
            [
                super::MissionItem {
                    label: "app — Fix the bug".into(),
                    tip: Some("Fix the bug\nmore · Agent: opus · /src/app".into()),
                },
                super::MissionItem {
                    label: "Write a thorough single-line brief without extra metadata".into(),
                    tip: Some("Write a thorough single-line brief without extra metadata".into()),
                },
            ]
        );
        assert_eq!(
            layout.loops,
            [
                super::MissionItem {
                    label: "api · loop — 0 steps".into(),
                    tip: Some("api · loop — 0 steps · Budget: 900 tokens · /src/api".into()),
                },
                super::MissionItem {
                    label: "web · feat/very-long-branch-name — 0 steps".into(),
                    tip: Some("web · feat/very-long-branch-name — 0 steps".into()),
                },
            ]
        );
        assert_eq!(
            layout.secondary,
            [
                s("Done when", "Tests pass"),
                s("Checked by", "CI"),
                s("Decisions", "• Keep the API"),
            ]
        );
    }

    #[test]
    fn estimate_and_council_lines_omit_zero_and_unavailable_fields() {
        let input = json!({
            "scope": {"items": 2, "files": 4, "repos": 1, "owner_decisions": 0, "fits_context": true},
            "estimate": {"duration_ms": null, "samples": 0, "limit_share": {}}
        });
        assert_eq!(
            super::estimate_lines(&input),
            ["Scope · 2 items · ~4 files · 1 repo · fits one context"]
        );

        let no_limit = json!({
            "scope": {"items": 1, "files": 1, "repos": 1, "owner_decisions": 0, "fits_context": true},
            "estimate": {"duration_ms": 60_000, "samples": 5, "limit_share": {}}
        });
        assert_eq!(
            super::estimate_lines(&no_limit),
            [
                "Scope · 1 item · ~1 file · 1 repo · fits one context",
                "Estimated agent time · 1 min · 5 comparable runs"
            ]
        );

        let council = Tool {
            kind: Some(kernel::council::launch::KIND.into()),
            input: Some(json!({
                "repo": "solo",
                "subject": "Question: Why?",
                "budget": 5000,
                "estimate": null,
                "trusted": true,
                "why": "marked"
            })),
            ..Tool::default()
        };
        let same_place = super::council_lines(&council, Some("solo"));
        assert!(!same_place.iter().any(|l| l.starts_with("Repo:")));
        assert!(!same_place.iter().any(|l| l.contains("No estimate")));
        assert!(same_place.iter().any(|l| l == "Question: Why?"));

        for other in ["api", "my-solo", "solo-tools · web (feat/solo)"] {
            let lines = super::council_lines(&council, Some(other));
            assert!(
                lines.iter().any(|l| l == "Repo: solo"),
                "non-exact checkout {other:?} keeps Repo line: {lines:?}"
            );
        }
    }

    #[test]
    fn resolved_ask_summary_covers_tools_missions_and_questions() {
        use kernel::session::Answer;

        let bash = Tool {
            kind: Some("Bash".into()),
            ..Tool::default()
        };
        assert_eq!(
            super::resolved_ask_summary(
                Answer::Once,
                &bash,
                "cargo test\necho ok",
                0,
                false,
                false
            ),
            "Allowed Run: cargo test"
        );
        assert_eq!(
            super::resolved_ask_summary(Answer::Once, &Tool::default(), "", 0, true, false),
            "Approved mission scope"
        );
        assert_eq!(
            super::resolved_ask_summary(Answer::Once, &Tool::default(), "", 3, false, false),
            "Answered 3 questions"
        );
        assert_eq!(
            super::resolved_ask_summary(Answer::Rejected, &Tool::default(), "", 1, false, false),
            "Skipped 1 question"
        );
    }

    #[test]
    fn fold_input_folds_after_six_lines_or_long_single_line() {
        assert_eq!(fold_input("a\nb\nc\nd\ne\nf"), None);
        assert_eq!(
            fold_input("1\n2\n3\n4\n5\n6\n7\n8"),
            Some(("1\n2\n3\n4\n5\n6".into(), "Show all 8 lines".into()))
        );
        let wide = "a".repeat(500);
        let (preview, label) = fold_input(&wide).unwrap();
        assert_eq!(preview, format!("{}…", "a".repeat(480)));
        assert_eq!(label, "Show full input");
    }

    #[test]
    fn ask_diff_builds_unified_diff_for_edit_multiedit_and_write() {
        use super::{DiffLine, ask_diff, diff_text};

        let edit = Tool {
            kind: Some("Edit".into()),
            title: Some("src/lib.rs".into()),
            input: Some(json!({
                "file_path": "src/lib.rs",
                "old_string": "a\nb\nc",
                "new_string": "a\nB\nc",
                "replace_all": true
            })),
            ..Tool::default()
        };
        let lines = ask_diff(&edit).unwrap();
        assert_eq!(
            lines,
            vec![
                (DiffLine::Header, "--- src/lib.rs (replace all)".into()),
                (DiffLine::Context, "a".into()),
                (DiffLine::Removed, "b".into()),
                (DiffLine::Added, "B".into()),
                (DiffLine::Context, "c".into()),
            ]
        );
        assert_eq!(
            diff_text(&lines),
            "--- src/lib.rs (replace all)\n a\n-b\n+B\n c"
        );

        let multi = Tool {
            kind: Some("MultiEdit".into()),
            input: Some(json!({
                "file_path": "a.rs",
                "edits": [
                    {"old_string": "x", "new_string": "y"},
                    {"old_string": "p", "new_string": "q"}
                ]
            })),
            ..Tool::default()
        };
        assert_eq!(
            diff_text(&ask_diff(&multi).unwrap()),
            "--- a.rs\n-x\n+y\n@@\n-p\n+q"
        );

        let write = Tool {
            kind: Some("Write".into()),
            input: Some(json!({"file_path": "notes.txt", "content": "one\ntwo"})),
            ..Tool::default()
        };
        assert_eq!(
            diff_text(&ask_diff(&write).unwrap()),
            "+++ notes.txt\n+one\n+two"
        );

        let changes = Tool {
            kind: Some("edit".into()),
            title: Some("a.rs, b.rs".into()),
            input: Some(json!({
                "changes": [
                    {"path": "a.rs", "diff": "@@ -1 +1 @@\n-old\n+new"},
                    {"path": "b.rs", "diff": "--- b.rs\n+++ b.rs\n@@ -1 +1 @@\n-x\n+y"}
                ]
            })),
            ..Tool::default()
        };
        assert_eq!(
            diff_text(&ask_diff(&changes).unwrap()),
            "--- a.rs\n@@ -1 +1 @@\n-old\n+new\n--- b.rs\n+++ b.rs\n@@ -1 +1 @@\n-x\n+y"
        );

        let bash = Tool {
            kind: Some("Bash".into()),
            input: Some(json!({"command": "ls"})),
            ..Tool::default()
        };
        assert!(ask_diff(&bash).is_none());
    }

    #[test]
    fn fold_diff_folds_by_lines_and_char_budget() {
        use super::{DiffLine, diff_text, fold_diff};

        let short = vec![
            (DiffLine::Header, "+++ a.rs".into()),
            (DiffLine::Added, "ok".into()),
        ];
        assert!(fold_diff(&short).is_none());

        let wide = vec![
            (DiffLine::Header, "+++ min.js".into()),
            (DiffLine::Added, "x".repeat(500)),
        ];
        let (preview, label) = fold_diff(&wide).unwrap();
        assert_eq!(label, "Show full diff");
        assert!(diff_text(&preview).ends_with('…'));

        let many: Vec<_> = (1..=8)
            .map(|n| (DiffLine::Added, format!("line {n}")))
            .collect();
        let (preview, label) = fold_diff(&many).unwrap();
        assert_eq!(preview.len(), 6);
        assert_eq!(label, "Show all 8 lines");
    }

    #[test]
    fn resolve_file_matches_longest_session_repo_and_relative_paths() {
        use super::resolve_file;

        let at = |p: &str| match cfg!(windows) {
            true => format!("C:{}", p.replace('/', "\\")),
            false => p.to_string(),
        };
        let repos = vec![at("/ws"), at("/ws/api"), at("/ws/api-v2")];
        let loc =
            resolve_file(&repos, &at("/ws/api"), &at("/ws/api-v2/src/main.rs"), false).unwrap();
        assert_eq!(loc.repo, at("/ws/api-v2"));
        assert_eq!(loc.path, "src/main.rs");

        let rel = resolve_file(&repos, &at("/ws"), "api/README.md", true).unwrap();
        assert_eq!(rel.repo, at("/ws/api"));
        assert_eq!(rel.path, "README.md");

        let local = resolve_file(&repos, &at("/ws/api"), "lib.rs", true).unwrap();
        assert_eq!(local.repo, at("/ws/api"));
        assert_eq!(local.path, "lib.rs");

        let api = at("/ws/api");
        assert!(resolve_file(&repos, &api, "a.rs, b.rs", false).is_none());
        assert!(resolve_file(&repos, &api, "Edit notes.txt", false).is_none());
        assert!(resolve_file(&repos, &api, &at("/etc/hosts"), true).is_none());
        assert!(resolve_file(&repos, &api, "../api-v2/src/main.rs", true).is_none());
    }

    #[test]
    fn tool_summary_clips_long_non_paths_and_ask_diff_shortens_change_paths() {
        use super::{ask_diff_in, diff_text, tool_summary_in, tool_title_in};

        let search = Tool {
            kind: Some("WebSearch".into()),
            title: Some("rust gpui ".repeat(20)),
            ..Tool::default()
        };
        let clipped = tool_summary_in(&search, Some("/Users/me/repo"), Some(64));
        assert!(clipped.ends_with('…'), "{clipped}");
        assert!(clipped.chars().count() <= 65, "{clipped}");

        let cmd = Tool {
            kind: Some("Bash".into()),
            title: Some("./gradlew test".into()),
            ..Tool::default()
        };
        assert_eq!(
            tool_title_in(&cmd, Some("/Users/me/repo"), Some(52)).as_deref(),
            Some("./gradlew test")
        );

        let changes = Tool {
            kind: Some("edit".into()),
            input: Some(json!({
                "changes": [
                    {
                        "path": "/Users/me/repo/src/lib.rs",
                        "diff": "@@ -1 +1 @@\n-old\n+new"
                    }
                ]
            })),
            ..Tool::default()
        };
        assert_eq!(
            diff_text(&ask_diff_in(&changes, Some("/Users/me/repo")).unwrap()),
            "--- src/lib.rs\n@@ -1 +1 @@\n-old\n+new"
        );
    }

    #[test]
    fn lru_evicts_least_recently_used_entry_and_respects_retain() {
        use super::Lru;

        let mut cache = Lru::new(3);
        cache.insert(1, "a");
        cache.insert(2, "b");
        cache.insert(3, "c");
        assert_eq!(cache.len(), 3);

        // Refresh key 1 so key 2 becomes the least recently used.
        assert_eq!(cache.touch_mut(&1), Some(&mut "a"));
        cache.insert(4, "d");
        assert_eq!(cache.len(), 3);
        assert_eq!(cache.get(&2), None);
        assert_eq!(cache.get(&1), Some(&"a"));
        assert_eq!(cache.get(&3), Some(&"c"));
        assert_eq!(cache.get(&4), Some(&"d"));

        // Updating an existing key refreshes it without evicting another entry.
        cache.insert(3, "c2");
        assert_eq!(cache.len(), 3);
        assert_eq!(cache.get(&3), Some(&"c2"));
        cache.insert(5, "e");
        assert_eq!(cache.len(), 3);
        assert_eq!(cache.get(&1), None);
        assert_eq!(cache.get(&3), Some(&"c2"));

        cache.retain(|k, _| *k >= 4);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.get(&3), None);
        assert_eq!(cache.get(&4), Some(&"d"));
        assert_eq!(cache.get(&5), Some(&"e"));
    }

    #[gpui_kit::test]
    fn streaming_tail_text_reuses_transcript_and_earlier_markdown_rows(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use std::collections::BTreeMap;
        use std::sync::Arc;

        use detached_core::adapters::CLAUDE;
        use detached_core::backend::{Kind, Spec, Update};
        use detached_core::git::testutil::Sandbox;
        use detached_core::sessions::MAIN;
        use gpui_kit::test::TestWindowExt;
        use gpui_kit::{AppContext, WindowBounds, WindowOptions, px, size as win_size};
        use kernel::session::Session;
        use kernel::ui_state;

        use super::ChatView;

        let Sandbox { dir, state } = Sandbox::new();
        let repo = dir.path().display().to_string();
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            crate::actions::init(cx);
            ui_state::init(dir.path(), cx);
            crate::keymap::bind(&BTreeMap::new(), cx);
            kernel::init(Arc::new(state), cx);
            crate::register(cx);
        });

        let (chat, session) = cx.update(|cx| {
            let chat = kernel::chat::local(String::new(), MAIN.into(), repo.clone(), 0, vec![], cx);
            let session = Session::test_session(Spec::new(&CLAUDE, &repo, Kind::Chat), cx);
            session.update(cx, |s, cx| {
                s.record_test_update(Update::Text("First answer.".into()), cx);
                s.record_test_update(Update::User("Follow up".into()), cx);
                s.record_test_update(Update::Text("Streaming".into()), cx);
            });
            chat.update(cx, |c, cx| c.attach_worker(session.clone(), cx));
            (chat, session)
        });
        let session_id = session.entity_id();

        let options = cx.update(|cx| WindowOptions {
            window_bounds: Some(WindowBounds::centered(win_size(px(800.), px(600.)), cx)),
            ..WindowOptions::default()
        });
        let (window, view) = cx
            .update(|cx| {
                gpui_kit::open_window(options, cx, |window, cx| {
                    cx.new(|cx| ChatView::new(chat.clone(), window, cx))
                })
            })
            .unwrap();
        let render = |cx: &mut gpui_kit::TestAppContext| {
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| w.render_frame(cx))
                .unwrap();
            cx.run_until_parked();
        };
        let counts = |cx: &mut gpui_kit::TestAppContext, at| {
            cx.read(|cx| {
                let v = view.read(cx);
                (
                    v.transcript_builds,
                    v.markdown_checks.get(&at).copied().unwrap_or(0),
                    v.markdown_updates.get(&at).copied().unwrap_or(0),
                )
            })
        };

        render(cx);
        let (builds_before, _, _) = counts(cx, (0, 0));
        assert!(builds_before >= 1);
        assert!(cx.read(|cx| view.read(cx).texts.get(&(session_id, 0)).is_some()));
        assert!(cx.read(|cx| view.read(cx).texts.get(&(session_id, 2)).is_some()));

        for delta in [" token 1", " token 2", " token 3"] {
            session.update(cx, |s, cx| {
                s.record_test_update(Update::Text(delta.into()), cx);
            });
            render(cx);
        }
        assert_eq!(counts(cx, (0, 0)), (builds_before, 0, 0));
        assert_eq!(counts(cx, (0, 2)).2, 3);
        assert_eq!(
            cx.read(|cx| view
                .read(cx)
                .texts
                .get(&(session_id, 2))
                .unwrap()
                .source
                .to_string()),
            "Streaming token 1 token 2 token 3"
        );

        session.update(cx, |s, cx| {
            s.record_test_update(Update::User("Next turn".into()), cx);
        });
        render(cx);
        assert_eq!(counts(cx, (0, 0)).0, builds_before + 1);
        assert_eq!(counts(cx, (0, 0)).2, 0);
        assert_eq!(counts(cx, (0, 2)).2, 3);
    }
}
