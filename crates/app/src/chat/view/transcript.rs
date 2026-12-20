mod item;
mod status;

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use detached_core::backend::Tool;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, EntityId, FocusHandle, IntoElement,
    ParentElement, Pixels, SharedString, Styled, Window, div,
};
use kernel::session::{Item, State};
use kernel::workspace::Workspace;
use render::{Markdown, MarkdownMode};
use ui::theme::control;
use ui::{self, Icon, space, theme};

pub(super) use item::chat_scoped_repos;

use super::format::{is_streaming_thought, kind, title};
use super::outgoing::{Outgoing, Status};
use super::{At, ChatView};
use crate::files::{self, Links, RevealTarget, markdown_options_in};

/// Max cached `Markdown` entities per chat view; off-screen bubbles rebuild on scroll.
pub(super) const TEXT_CACHE_CAP: usize = 48;

pub(super) struct CachedText {
    pub(super) source: SharedString,
    pub(super) md: Entity<Markdown>,
    structure_rev: u64,
    last_item_rev: u64,
}

pub(super) struct Lru<K, V> {
    entries: HashMap<K, (u64, V)>,
    tick: u64,
    cap: usize,
}

impl<K: Eq + std::hash::Hash + Clone, V> Lru<K, V> {
    pub(super) fn new(cap: usize) -> Self {
        Self {
            entries: HashMap::new(),
            tick: 0,
            cap,
        }
    }

    pub(super) fn get(&self, key: &K) -> Option<&V> {
        self.entries.get(key).map(|(_, v)| v)
    }

    pub(super) fn touch_mut(&mut self, key: &K) -> Option<&mut V> {
        let entry = self.entries.get_mut(key)?;
        self.tick += 1;
        entry.0 = self.tick;
        Some(&mut entry.1)
    }

    pub(super) fn insert(&mut self, key: K, value: V) {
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

    pub(super) fn retain(&mut self, mut f: impl FnMut(&K, &mut V) -> bool) {
        self.entries.retain(|k, (_, v)| f(k, v));
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }
}

pub(super) struct RowCtx {
    pub(super) pane_h: Pixels,
    pub(super) focus: HashMap<String, FocusHandle>,
}

pub(super) struct FocusSpec {
    pub(super) key: String,
    pub(super) tab: bool,
    pub(super) reveal: Option<PathBuf>,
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

pub(super) fn keyed_focus(
    key: String,
    tab: bool,
    window: &mut Window,
    cx: &mut App,
) -> FocusHandle {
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

pub(super) fn bind_focus(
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

/// A row of the transcript, by its first item's index in the feed.
#[derive(Clone)]
pub(super) enum Row {
    Divider(usize),
    Item(usize),
    Group(usize, usize),
    Docs(usize),
    /// A turn's changes and docs, with its end.
    Changes(usize),
    Queued(usize, String, Vec<detached_core::backend::Chip>),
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

pub(super) struct Transcript {
    stamp: Vec<SessionStamp>,
    earlier: Option<usize>,
    pub(super) items: Vec<At>,
    pub(super) rows: Vec<Row>,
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

impl ChatView {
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

    pub(super) fn transcript(&mut self, cx: &App) -> Rc<Transcript> {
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

    pub(super) fn transcript_row(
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

    fn tool_state(&self, (k, i): At, tool: &Tool, cx: &App) -> ToolState {
        let s = self.session.read(cx).sessions[k].read(cx);
        match tool.status.as_deref() {
            Some("completed") => ToolState::Done,
            Some("failed") => ToolState::Failed,
            _ if i >= s.history && s.state == State::Running => ToolState::Running,
            _ => ToolState::Unknown,
        }
    }
}
