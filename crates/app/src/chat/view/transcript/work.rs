//! The work of an agent between its words: one line, its steps when it is open, a step's output.

use std::collections::HashSet;

use detached_core::backend::{Tool, ToolKind};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use kernel::doc::Doc;
use kernel::session::{Answer, Item, Session, State};
use kit::Tone;
use kit::basis::{Icon, column, row, small, spinner, spinner_in};
use kit::code::card;
use kit::controls::{button, context_menu, copy, counts};
use kit::fmt::took_ms;
use kit::patterns::{happened, list_row, work};
use kit::tokens::{CHEVRON, ICON, height, space, text};

use super::super::format::{kind, output, title};
use super::super::layout::file_menu;
use super::super::{At, ChatView};
use super::{RowCtx, ToolState, step_state};
use crate::util::{clip, count_label};

/// The lines of an output that show; the rest scrolls in its place.
const OUTPUT: f32 = 20.;
/// The letters of a step that show.
const STEP: usize = 72;

/// An item with its place in the feed.
pub(super) type Entry<'a> = (usize, (At, &'a Item));

/// What a run of steps came to.
#[derive(Default)]
struct Sum<'a> {
    files: HashSet<&'a str>,
    commands: usize,
    searches: usize,
    rest: usize,
    failed: usize,
}

impl<'a> Sum<'a> {
    fn add(&mut self, tool: &'a Tool, state: ToolState) {
        match (tool.file_path(), tool.tool_kind()) {
            (Some((path, _)), _) => _ = self.files.insert(path),
            (_, Some(ToolKind::Execute)) => self.commands += 1,
            (_, Some(ToolKind::Search)) => self.searches += 1,
            _ => self.rest += 1,
        }
        self.failed += usize::from(state == ToolState::Failed);
    }

    fn words(&self) -> String {
        let count = |n, one, many| (n > 0).then(|| count_label(n, one, many));
        [
            count(self.files.len(), "file", "files"),
            count(self.commands, "command", "commands"),
            count(self.searches, "search", "searches"),
            count(self.rest, "step", "steps"),
            (self.failed > 0).then(|| format!("{} failed", self.failed)),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ")
    }
}

/// The Council document started or reused by a `council` tool call, with its title.
pub(super) fn council_doc(tool: &Tool) -> Option<(Doc, String)> {
    let is_council = tool.kind.as_deref() == Some(kernel::council::launch::KIND)
        || tool
            .input
            .as_ref()
            .and_then(|v| v.get("action").and_then(|a| a.as_str()))
            == Some("council");
    if !is_council {
        return None;
    }
    let out = output(tool);
    let v: serde_json::Value = serde_json::from_str(out.trim()).ok()?;
    let repo = v.get("repo")?.as_str()?.to_owned();
    let task = v.get("task")?.as_str()?.to_owned();
    let round = v.get("run")?.as_str()?.to_owned();
    let title = v
        .get("started")
        .and_then(|s| s.as_str())
        .map(str::to_owned)
        .unwrap_or_else(|| "Council".into());
    Some((Doc::Council { repo, task, round }, title))
}

/// `tool` as something that goes on.
fn doing(tool: &Tool) -> String {
    if let Some(own) = tool.own() {
        return format!("{} {}", own.doing, own.what);
    }
    let word = match tool.tool_kind() {
        Some(ToolKind::Execute) => "Running",
        Some(ToolKind::Read) => "Reading",
        Some(ToolKind::Write) => "Writing",
        Some(ToolKind::Delete) => "Deleting",
        Some(ToolKind::Move) => "Moving",
        Some(ToolKind::Search) => "Searching",
        Some(ToolKind::Fetch) => "Fetching",
        Some(ToolKind::Plan) => "Planning",
        Some(ToolKind::Think) => return "Thinking".into(),
        Some(kind) if kind.edits() => "Editing",
        _ => "Using",
    };
    let what = title(tool);
    match what.lines().next().unwrap_or_default() {
        "" => format!("{word} {}", kind(tool)),
        what => format!("{word} {what}"),
    }
}

/// The step the agent is at, when it is the last thing in the chat.
fn at_step(s: &Session) -> Option<&Tool> {
    let last = s.items.len().checked_sub(1)?;
    match &s.items[last] {
        Item::Tool(tool) if step_state(s, last, tool) == ToolState::Running => Some(tool),
        _ => None,
    }
}

/// What the agent of `s` does this moment; None when it is free or waits for a word.
pub(crate) fn doing_now(s: &Session) -> Option<String> {
    // Between tries of a failed turn nothing goes on.
    let rests = s.waits_to_retry() || s.waits_for_reset();
    if !s.busy() || s.is_waiting() && !s.stopping() || rests {
        return None;
    }
    if s.stopping() {
        return Some("Stopping…".into());
    }
    if matches!(s.state, State::Starting | State::Ended(_)) {
        return Some(format!("Starting {}", s.spec.provider.short_name));
    }
    let step = at_step(s).map(|tool| {
        let act = crate::util::short_text_paths(&doing(tool), Some(&s.spec.repo), None);
        clip(&act, STEP)
    });
    step.or_else(|| {
        Some(match s.items.last()? {
            Item::Text(text) if !text.trim().is_empty() => "Writing".into(),
            _ => "Thinking".into(),
        })
    })
}

impl ChatView {
    /// Whether the step waits for the owner or was refused: its ask says so for it.
    pub(in crate::chat::view) fn held_by_ask(&self, at: At, item: &Item, cx: &App) -> bool {
        let Item::Tool(step) = item else { return false };
        let items = &self.session.read(cx).sessions[at.0].read(cx).items;
        let turn = items[at.1 + 1..].iter();
        let mut turn = turn.take_while(|it| !matches!(it, Item::End { .. }));
        turn.any(|it| {
            matches!(it, Item::Ask { tool, answer: Answer::Waiting | Answer::Rejected, .. }
                if tool.id == step.id)
        })
    }

    /// What the agent does this moment and for how long; None when it is free or waits for a word.
    pub(in crate::chat::view) fn act_now(&self, cx: &App) -> Option<(SharedString, SharedString)> {
        let chat = self.session.read(cx);
        let s = chat.current()?.read(cx);
        let act = doing_now(s)?;
        let began = at_step(s).and_then(|tool| s.tool_time(&tool.id));
        let began = began.map(|(from, _)| from).or(s.turn_began_ms());
        let passed = began.map(|from| detached_core::os::now_ms() as i64 - from);
        let passed = passed.filter(|ms| *ms >= 1000);
        let passed = passed.map(|ms| took_ms(ms as u64).into());
        Some((act.into(), passed.unwrap_or_default()))
    }

    /// The steps `entries` as one line, which opens to them.
    pub(super) fn work_row(&self, entries: &[Entry<'_>], ctx: &RowCtx, cx: &App) -> AnyElement {
        let Some(&(first, (at, _))) = entries.first() else {
            return div().into_any_element();
        };
        let session = &self.session.read(cx).sessions[at.0];
        let key = (session.entity_id(), at.1);
        let open = self.open_work.contains(&key);
        let live = self.act.clone().filter(|_| ctx.live);
        let (words, note) = match live.clone() {
            Some(act) => act,
            None => self.work_done(entries, cx),
        };
        let me = self.me.clone();
        let line = work(("chat.group", first), words.clone(), note)
            .open(open)
            .runs(live.is_some())
            .on_click(move |_, _, cx| {
                me.update(cx, |this, cx| {
                    if !this.open_work.remove(&key) {
                        this.open_work.insert(key);
                    }
                    cx.notify();
                })
                .ok();
            });
        let steps = open.then(|| {
            let steps = entries
                .iter()
                .map(|&(i, (at, item))| self.marked(at, self.item(i, (at, item), ctx, cx), cx));
            column()
                .w_full()
                .gap_0()
                .pl(CHEVRON)
                .pt(space::XS)
                .children(steps)
        });
        let line = match live {
            Some(_) => working(words).child(line).into_any_element(),
            None => line.into_any_element(),
        };
        column()
            .gap_0()
            .items_start()
            .child(line)
            .children(steps.map(IntoElement::into_any_element))
            .into_any_element()
    }

    fn work_done(&self, entries: &[Entry<'_>], cx: &App) -> (SharedString, SharedString) {
        let mut sum = Sum::default();
        let mut time: Option<(i64, i64)> = None;
        for &(_, (at, item)) in entries {
            let Item::Tool(tool) = item else { continue };
            sum.add(tool, self.tool_state(at, tool, cx));
            let ran = self.session.read(cx).sessions[at.0]
                .read(cx)
                .tool_time(&tool.id);
            time = match (time, ran) {
                (Some(all), Some(one)) => Some((all.0.min(one.0), all.1.max(one.1))),
                (all, one) => all.or(one),
            };
        }
        let ms = time.map(|(from, to)| (to - from).max(0) as u64);
        let ms = ms.or_else(|| self.only_work_ms(entries, cx));
        let thought = |(_, (_, it)): &Entry<'_>| matches!(it, Item::Thought(_));
        let did = match entries.iter().all(thought) {
            true => "Thought",
            false => "Worked",
        };
        let words = match ms.filter(|ms| *ms >= 1000) {
            Some(ms) => format!("{did} for {}", took_ms(ms)),
            None => did.into(),
        };
        (words.into(), sum.words().into())
    }

    /// How long the turn took, when `entries` are all the work there was in it.
    fn only_work_ms(&self, entries: &[Entry<'_>], cx: &App) -> Option<u64> {
        let &(_, (from, _)) = entries.first()?;
        let &(_, (to, _)) = entries.last()?;
        let items = &self.session.read(cx).sessions[from.0].read(cx).items;
        let is_work = |it: &&Item| matches!(it, Item::Tool(_) | Item::Thought(_));
        let mut before = items[..from.1].iter().rev();
        let alone = !before
            .by_ref()
            .take_while(|it| !matches!(it, Item::User(_)))
            .any(|it| is_work(&it));
        let mut after = items[to.1 + 1..].iter();
        let end = after.find(|it| is_work(it) || matches!(it, Item::End { .. }))?;
        match end {
            Item::End { ms, .. } if alone => Some(*ms),
            _ => None,
        }
    }

    /// What the agent does, under its words when it does not add to a line of work.
    pub(super) fn working_line(&self, cx: &App) -> Option<AnyElement> {
        let (words, note) = self.act.clone()?;
        let line = row()
            .gap(space::SM)
            .h(height::prose())
            .child(spinner_in(CHEVRON, Tone::Runs.color(cx)))
            .child(small(words.clone()).dim())
            .child(small(note).faint());
        Some(working(words).pt(space::LG).child(line).into_any_element())
    }

    pub(super) fn thought_step(&self, i: usize, at: At, text: &str, cx: &App) -> AnyElement {
        let key = (self.session.read(cx).sessions[at.0].entity_id(), at.1);
        let open = self.expanded_thoughts.contains(&key);
        let me = self.me.clone();
        let first = text.trim().lines().next().filter(|_| !open);
        let head = list_row(("chat.thought", i), first.unwrap_or("Thought").to_owned())
            .beside_text()
            .leading(mark(ToolState::Done, cx))
            .on_click(move |_, _, cx| {
                me.update(cx, |this, cx| {
                    if !this.expanded_thoughts.remove(&key) {
                        this.expanded_thoughts.insert(key);
                    }
                    cx.notify();
                })
                .ok();
            });
        let body = open.then(|| {
            div()
                .id(("chat.thought.body", i))
                .test_support()
                .aria_label(SharedString::from(text.to_owned()))
                .px(space::SM)
                .pb(space::SM)
                .child(small(text.trim().to_owned()).dim().wraps())
        });
        self.row(i, format!("Thinking: {text}"))
            .child(head)
            .children(body)
            .into_any_element()
    }

    pub(super) fn denied_step(&self, i: usize, tool: &Tool) -> AnyElement {
        let output = output(tool);
        let lines = output.lines().map(str::trim);
        let reason = lines
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or_default();
        happened(
            ("chat.item", i),
            format!("Blocked {}: {reason}", kind(tool)),
        )
        .into_any_element()
    }

    pub(super) fn tool_step(
        &self,
        i: usize,
        at: At,
        tool: &Tool,
        ctx: &RowCtx,
        cx: &App,
    ) -> AnyElement {
        let chat = self.session.read(cx);
        let state = self.tool_state(at, tool, cx);
        if let Some((doc, label)) = council_doc(tool) {
            let line = match label == "Council" {
                true => "Council".into(),
                false => format!("Council · {label}"),
            };
            let head = list_row(("chat.step", i), line.clone())
                .beside_text()
                .leading(mark(state, cx))
                .on_click(move |_, window, cx| crate::panel::open_doc(doc.clone(), window, cx));
            return self
                .row(i, format!("{line} {}", state.label()))
                .child(head)
                .into_any_element();
        }
        let local = chat.scope().is_local();
        let (name, raw, output) = (kind(tool), title(tool), output(tool));
        let file = self.file_of(tool, cx);
        // Some agents say the kind in the title too.
        let named = format!("{name} ");
        let what = raw.strip_prefix(&named).unwrap_or(&raw);
        let first = match what.split_once('\n') {
            Some((first, _)) => format!("{}…", first.trim_end()),
            None => what.to_owned(),
        };
        let checkout = file.as_ref().map_or(chat.repo.as_str(), |loc| &loc.repo);
        let short = |max| match tool.is_command() {
            true => first.clone(),
            false => crate::util::short_text_paths(&first, Some(checkout), max),
        };
        let full = short(None);
        let shown = match full.chars().count() > STEP {
            true => short(Some(STEP)),
            false => full.clone(),
        };
        let open = self.outputs.contains(&tool.id) && !output.is_empty();
        let mut head = list_row(("chat.step", i), format!("{name} {shown}"))
            .beside_text()
            .leading(mark(state, cx))
            .when_some(tool.lines, |r, (added, removed)| {
                r.trailing(counts(added, removed))
            });
        if matches!(state, ToolState::Failed | ToolState::Unknown) {
            head = head.aside(state.label());
        }
        if !output.is_empty() {
            let (me, key) = (self.me.clone(), tool.id.clone());
            head = head.on_click(move |_, _, cx| {
                me.update(cx, |this, cx| {
                    if !this.outputs.remove(&key) {
                        this.outputs.insert(key.clone());
                    }
                    cx.notify();
                })
                .ok();
            });
        }
        if let Some(loc) = file.clone() {
            head = head.action(button(("chat.tool.open", i), "Open").quiet().on_click(
                move |_, _, cx| {
                    cx.stop_propagation();
                    kernel::nav::open(cx, loc.clone());
                },
            ));
        }
        let head = match file {
            Some(loc) => context_menu(("chat.step.menu", i), head, move |_| file_menu(&loc, local))
                .w_full()
                .into_any_element(),
            None => head.into_any_element(),
        };
        let focus = format!(
            "chat.tool.focus.{:?}.{}",
            chat.sessions[at.0].entity_id(),
            at.1
        );
        // The title is only its first line.
        let command = tool.command().map(|c| c.command);
        let command = command.or_else(|| tool.is_command().then_some(raw));
        self.row(i, format!("{name} {full} {}", state.label()))
            .when_some(ctx.focus.get(&focus), |d, focus| d.track_focus(focus))
            .child(head)
            .children(open.then(|| output_card(i, command, output, cx)))
            .into_any_element()
    }
}

fn working(
    words: SharedString,
) -> gpui_kit::base::ObservedElement<gpui_kit::Stateful<gpui_kit::Div>> {
    div()
        .id("chat.working")
        .test_support()
        .w_full()
        .aria_label(words)
}

fn mark(state: ToolState, cx: &App) -> AnyElement {
    let icon = |icon: Icon, tone: Tone| div().text_color(tone.color(cx)).child(icon);
    match state {
        ToolState::Done => icon(Icon::Check, Tone::Faint).into_any_element(),
        ToolState::Failed => icon(Icon::Close, Tone::Bad).into_any_element(),
        ToolState::Unknown => icon(Icon::Minus, Tone::Faint).into_any_element(),
        ToolState::Running => row()
            .justify_center()
            .size(ICON)
            .child(spinner(Tone::Runs.color(cx)))
            .into_any_element(),
    }
}

/// The whole command and what it said, as it was typed and printed.
fn output_card(i: usize, command: Option<String>, output: String, cx: &App) -> AnyElement {
    let said = |id: &'static str, text: String, tone: Tone| {
        let text = SharedString::from(text);
        div()
            .id((id, i))
            .test_support()
            .aria_label(text.clone())
            .text_color(tone.color(cx))
            .child(text)
    };
    let command = command.map(|c| {
        let copies = copy(("chat.command.copy", i), "Copy the command", c.clone());
        row()
            .items_start()
            .child(
                said("chat.command", c, Tone::Ink)
                    .flex_1()
                    .min_w_0()
                    .py(space::XS),
            )
            .child(copies)
    });
    card(("chat.output.card", i), "Output")
        .copy(output.clone())
        .child(
            column()
                .id(("chat.output.scroll", i))
                .max_h(height::line() * OUTPUT)
                .overflow_y_scroll()
                .gap(space::XS)
                .pl(space::CARD)
                .pr(space::XS)
                .pb(space::CARD)
                .font_family(kit::theme(cx).mono.clone())
                .text_size(text::code())
                .line_height(height::line())
                .whitespace_normal()
                .children(command)
                .child(said("chat.output", output, Tone::Dim)),
        )
        .into_any_element()
}
