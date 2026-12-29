mod item;
mod said;
mod status;
mod work;

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use detached_core::backend::Tool;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, EntityId, FocusHandle, IntoElement,
    ParentElement, Pixels, SharedString, Styled, Window, div,
};
use kernel::session::{Item, Session, State};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::appear;
use kit::markdown::Markdown;
use kit::tokens::{radius, space};

pub(super) use item::chat_scoped_repos;
use said::Ended;
pub(crate) use said::last_words;
pub(crate) use work::doing_now;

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
    /// The row goes on right now.
    pub(super) live: bool,
}

pub(super) struct FocusSpec {
    pub(super) key: String,
    pub(super) tab: bool,
    pub(super) reveal: Option<PathBuf>,
}

/// A turn that the app stopped to go on at once: the line after it says both.
fn goes_on(feed: &[(At, &Item)]) -> bool {
    let [(_, end), (_, next @ Item::User(_)), ..] = feed else {
        return false;
    };
    next.own_line().is_some() && Ended::of(end).is_some_and(|end| !end.ok)
}

/// Before a row; the line under an answer leaves room of its own.
fn row_gap(prev: Option<&Item>, curr: Option<&Item>) -> Pixels {
    match (prev, curr) {
        (None, _) => Pixels::ZERO,
        (Some(Item::End { .. } | Item::PastTurn(_)), _) => space::SM,
        (_, Some(Item::End { .. } | Item::PastTurn(_))) => Pixels::ZERO,
        (Some(Item::User(_)), Some(Item::Attached(_))) => space::XS,
        _ => space::LG,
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
    /// The last words of a turn and its end.
    Answer(usize, usize),
    /// Steps of work, by the first and how many.
    Work(usize, usize),
    Docs(usize),
    /// What a turn changed.
    Changes(usize),
    Outgoing(usize, Entity<Outgoing>),
}

impl Row {
    /// Whether it is work up to the end of a feed `len` long, which says what the agent does.
    fn goes_on(&self, len: usize) -> bool {
        matches!(self, Self::Work(i, n) if i + n == len)
    }

    pub(super) fn first(&self) -> usize {
        match self {
            Self::Divider(i) | Self::Item(i) | Self::Docs(i) | Self::Changes(i) => *i,
            Self::Answer(i, _) | Self::Work(i, _) => *i,
            Self::Outgoing(i, _) => *i,
        }
    }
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

fn session_stamp(
    chat: &kernel::chat::Chat,
    session: &Entity<kernel::session::Session>,
    cx: &App,
) -> SessionStamp {
    let s = session.read(cx);
    let last_blank = matches!(
        s.items.last(),
        Some(Item::Text(t) | Item::Thought(t)) if t.trim_start().is_empty()
    );
    SessionStamp {
        id: session.entity_id(),
        structure_rev: s.structure_rev(),
        len: s.items.len(),
        history: s.history,
        starting: s.state == State::Starting,
        running: s.state == State::Running,
        has_clear: chat.lists_clear(s, cx),
        last_blank,
    }
}

pub(super) struct Transcript {
    stamp: Vec<SessionStamp>,
    earlier: Option<usize>,
    pub(super) items: Vec<At>,
    pub(super) rows: Vec<Row>,
    /// What each row is of, whatever came before it.
    keys: Vec<(u8, EntityId, usize)>,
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
}

fn is_work(it: &Item) -> bool {
    match it {
        Item::Tool(t) => t.status.as_deref() != Some("denied") && work::council_doc(t).is_none(),
        Item::Thought(_) => true,
        _ => false,
    }
}

fn group_rows(feed: &[(At, &Item)], cut: Option<usize>, earlier: Option<usize>) -> Vec<Row> {
    // The end of the turn whose last words are at `i`: only what it changed stands between.
    let end_of = |i: usize| {
        let ((session, _), Item::Text(_)) = feed[i] else {
            return None;
        };
        let after = feed[i + 1..].iter();
        let between = |(at, it): &&(At, &Item)| {
            at.0 == session && matches!(it, Item::Changes { .. } | Item::Docs { .. })
        };
        let j = i + 1 + after.take_while(between).count();
        let (at, end) = feed.get(j)?;
        (at.0 == session && Ended::of(end).is_some() && !goes_on(&feed[j..])).then_some(j)
    };
    let mut ended = None;
    let open = cut.is_some() && earlier == cut;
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
            push(from, Row::Changes(from));
            while let Some((_, item)) = feed.get(i).filter(|(at, _)| at.0 == session) {
                match item {
                    Item::Changes { .. } => {}
                    Item::Docs { .. } => push(i, Row::Docs(i)),
                    _ => break,
                }
                i += 1;
            }
            continue;
        }
        if ended == Some(i) || goes_on(&feed[i..]) {
            i += 1;
            continue;
        }
        if let Some(end) = end_of(i) {
            ended = Some(end);
            push(i, Row::Answer(i, end));
            i += 1;
            continue;
        }
        let run = feed[i..]
            .iter()
            .enumerate()
            .take_while(|&(off, (_, it))| (off == 0 || Some(i + off) != cut) && is_work(it))
            .count();
        if run > 0 {
            push(i, Row::Work(i, run));
            i += run;
        } else {
            push(i, Row::Item(i));
            i += 1;
        }
    }
    out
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
        let opts = markdown_options_in(scope, links, true);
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

    pub(super) fn row_ready(&self, ix: usize, cx: &App) -> bool {
        let Some(transcript) = self.placed.as_ref() else {
            return true;
        };
        let Some(&(k, i)) = transcript.rows.get(ix).and_then(|row| match row {
            Row::Item(i) | Row::Answer(i, _) => transcript.items.get(*i),
            _ => None,
        }) else {
            return true;
        };
        let Some(session) = self.session.read(cx).sessions.get(k) else {
            return true;
        };
        self.texts
            .get(&(session.entity_id(), i))
            .is_none_or(|entry| entry.md.read(cx).is_ready(cx))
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
                .all(|(want, s)| *want == session_stamp(chat, s, cx))
        {
            return transcript.clone();
        }
        #[cfg(test)]
        {
            self.transcript_builds += 1;
        }
        let stamp = chat
            .sessions
            .iter()
            .map(|s| session_stamp(chat, s, cx))
            .collect();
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
        let cut = chat.cleared(&feed, cx);
        let mut out = group_rows(&feed, cut, self.earlier);
        if chat.is_mirror() {
            self.outgoing
                .retain(|entry| !entry.read(cx).in_transcript(chat, cx));
            let on_way = self.on_way(cx).into_iter().enumerate();
            out.extend(on_way.map(|(i, entry)| Row::Outgoing(feed.len() + i, entry)));
        }
        let key = |row: &Row| {
            let kind = match row {
                Row::Outgoing(_, entry) => return (0, entry.entity_id(), 0),
                Row::Divider(_) => 1,
                Row::Changes(_) => 2,
                Row::Docs(_) => 3,
                Row::Item(_) | Row::Answer(..) | Row::Work(..) => 4,
            };
            let (session, n) = feed[row.first()].0;
            (kind, chat.sessions[session].entity_id(), n)
        };
        let transcript = Rc::new(Transcript {
            keys: out.iter().map(key).collect(),
            stamp,
            earlier: self.earlier,
            items: feed.into_iter().map(|(at, _)| at).collect(),
            rows: out,
        });
        self.transcript = Some(transcript.clone());
        transcript
    }

    /// Tells the list only of the rows that came or went: the others keep their heights and place.
    pub(super) fn place_rows(&mut self, now: &Rc<Transcript>) {
        let before = self.placed.replace(now.clone());
        let old = before.as_ref().map_or(&[][..], |t| &t.keys);
        let new = &now.keys[..];
        if old == new {
            return;
        }
        let start = old.iter().zip(new).take_while(|(a, b)| a == b).count();
        let ends = old[start..].iter().rev().zip(new[start..].iter().rev());
        let end = ends.take_while(|(a, b)| a == b).count();
        self.list
            .splice(start..old.len() - end, new.len() - start - end);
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
                if let Some(loc) = self.file_of(tool, cx) {
                    specs.push(FocusSpec {
                        key: format!("chat.tool.focus.{session_id:?}.{}", at.1),
                        tab: false,
                        reveal: Some(PathBuf::from(crate::util::checkout_path(
                            &loc.repo, &loc.path,
                        ))),
                    });
                }
            }
            Item::Ask { id, tool, .. } => {
                if let Some(loc) = self.file_of(tool, cx) {
                    specs.push(FocusSpec {
                        key: format!("chat.ask.focus.{id}"),
                        tab: false,
                        reveal: Some(PathBuf::from(crate::util::checkout_path(
                            &loc.repo, &loc.path,
                        ))),
                    });
                }
            }
            Item::Attached(chips) => {
                for (j, c) in chips.iter().enumerate() {
                    if let Some(saved) = &c.saved {
                        specs.push(FocusSpec {
                            key: format!("chat.attachment.focus.{session_id:?}.{}.{j}", at.1),
                            tab: false,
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

    /// Key of a work group: its first step not held by an ask.
    pub(super) fn work_key(
        &self,
        i: usize,
        n: usize,
        feed: &[At],
        cx: &App,
    ) -> Option<(EntityId, usize)> {
        let chat = self.session.read(cx);
        (i..i + n).find_map(|j| {
            let &at = feed.get(j)?;
            let session = chat.sessions.get(at.0)?;
            let item = session.read(cx).items.get(at.1)?;
            (!self.held_by_ask(at, item, cx)).then(|| (session.entity_id(), at.1))
        })
    }

    fn prepare_work_focus(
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
            if self
                .work_key(i, n, feed, cx)
                .is_some_and(|key| self.open_work.contains(&key))
            {
                for &at in feed.iter().skip(i).take(n) {
                    self.collect_item_focus(at, cx, &mut specs);
                }
            }
            (chat.scope().is_local(), specs)
        };
        bind_focus(specs, local, window, cx)
    }

    pub(super) fn transcript_row(
        &mut self,
        (row, last): (Row, bool),
        feed: &[At],
        pane_h: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = match row {
            Row::Outgoing(i, entry) => return self.outgoing_row(i, &entry, cx),
            Row::Divider(cut) => return self.divider(cut),
            other => other,
        };
        let focus = match &row {
            Row::Item(i) | Row::Answer(i, _) => {
                if let Some(&at) = feed.get(*i) {
                    self.markdown(at, cx);
                    self.prepare_item_focus(at, window, cx)
                } else {
                    HashMap::new()
                }
            }
            Row::Work(i, n) => self.prepare_work_focus(*i, *n, feed, window, cx),
            Row::Changes(from) => self.prepare_changes_focus(*from, feed, window, cx),
            _ => HashMap::new(),
        };
        let ctx = RowCtx {
            pane_h,
            focus,
            live: last && row.goes_on(feed.len()),
        };
        let cx: &App = cx;
        let chat = self.session.read(cx);
        let peek = |j: usize| {
            let &at = feed.get(j)?;
            Some((at, chat.sessions.get(at.0)?.read(cx).items.get(at.1)?))
        };
        let (i, el) = match row {
            Row::Item(i) => {
                let Some((at, item)) = peek(i).filter(|(at, item)| !self.ask_later(*at, item, cx))
                else {
                    return div().into_any_element();
                };
                let el = self.marked(at, self.item(i, (at, item), &ctx, cx), cx);
                let el = match item {
                    Item::End { .. } | Item::PastTurn(_) => self.answered(None, el),
                    _ => el,
                };
                let (session, index) = at;
                let state = chat
                    .is_mirror()
                    .then(|| chat.sessions[session].read(cx).prompt_state_at(index))
                    .flatten();
                let el = match state.and_then(|state| Status::from(state).label(i)) {
                    Some(label) => div()
                        .flex()
                        .flex_col()
                        .child(el)
                        .child(div().flex().justify_end().child(label))
                        .into_any_element(),
                    None => el,
                };
                (i, el)
            }
            Row::Answer(i, end) => {
                let said = |j| peek(j).map(|e| self.marked(e.0, self.item(j, e, &ctx, cx), cx));
                let Some(end) = said(end) else {
                    return div().into_any_element();
                };
                (i, self.answered(said(i), end))
            }
            Row::Work(i, n) => {
                let Some(key) = self.work_key(i, n, feed, cx) else {
                    return div().into_any_element();
                };
                let entries: Vec<_> = (i..i + n)
                    .filter_map(|j| peek(j).map(|e| (j, e)))
                    .filter(|(_, (at, item))| !self.held_by_ask(*at, item, cx))
                    .collect();
                (i, self.work_row(key, &entries, &ctx, cx))
            }
            Row::Docs(i) => match peek(i) {
                Some((_, Item::Docs { repo, needs })) => (i, self.docs(i, repo, needs, cx)),
                _ => return div().into_any_element(),
            },
            Row::Changes(from) => match self.changes_row(from, feed, &ctx, cx) {
                Some(el) => (from, el),
                None => return div().into_any_element(),
            },
            Row::Outgoing(..) | Row::Divider(..) => unreachable!(),
        };
        let gap = row_gap(
            i.checked_sub(1).and_then(peek).map(|(_, it)| it),
            peek(i).map(|(_, it)| it),
        );
        let el = div().flex().flex_col().pt(gap).child(el);
        match i >= self.seen {
            true => appear(("chat.in", i), el, space::XS).into_any_element(),
            false => el.into_any_element(),
        }
    }

    /// `el` over a mark when its item is the one found.
    fn marked(&self, at: At, el: AnyElement, cx: &App) -> AnyElement {
        if self.found != Some(at) {
            return el;
        }
        let color = kit::find::mark(Tone::Waits.color(cx), false);
        div()
            .rounded(radius::ROW)
            .bg(color)
            .child(el)
            .into_any_element()
    }

    /// Under the last row: what the agent does, unless that row is its work and says so itself.
    pub(super) fn last_line(&self, cx: &App) -> Option<AnyElement> {
        let transcript = self.transcript.as_ref()?;
        let said = (transcript.rows.last()).is_some_and(|row| row.goes_on(transcript.items.len()));
        (!said).then(|| self.working_line(cx)).flatten()
    }

    fn tool_state(&self, (k, i): At, tool: &Tool, cx: &App) -> ToolState {
        step_state(self.session.read(cx).sessions[k].read(cx), i, tool)
    }
}

fn step_state(s: &Session, i: usize, tool: &Tool) -> ToolState {
    match tool.status.as_deref() {
        Some("completed") => ToolState::Done,
        Some("failed") => ToolState::Failed,
        _ if i >= s.history && s.state == State::Running => ToolState::Running,
        _ => ToolState::Unknown,
    }
}
