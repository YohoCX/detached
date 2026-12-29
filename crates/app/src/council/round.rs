//! A round: its run, the picked finding and what goes with it.

mod actions;
mod docs;
mod findings;
mod head;
mod view;

pub(super) use docs::CouncilDocs;

use std::collections::HashMap;

use detached_core::council::record::{End, Ending, State};
use detached_core::council::track::{Fate, Track};
use detached_core::council::{Finding, Run};
use gpui_kit::{AnyElement, FocusHandle, Pixels, ScrollHandle, Task};
use kernel::calls::Scope;
use kernel::council::live;
use kernel::doc::{DiffDoc, Location};
use kit::controls::FieldState;
use kit::diff::{Line, Side as LineSide};
use kit::markdown::Markdown;

use super::fix::FixCard;
use super::*;
use crate::files::{Links, Patch, Side, markdown_options_in};

const MODE: &str = "council.mode";
/// What the round shows, by the number kept in `MODE`.
const FLOW: usize = 0;
const TIMELINE: usize = 1;
const FINDINGS: usize = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Open,
    Verified,
}

type LiveRun = (Entity<live::Council>, Subscription, Task<()>, Entity<()>);

/// Why a finding is dismissed, while it is written.
struct Reason {
    finding: String,
    words: Entity<FieldState>,
    _events: Subscription,
}

pub(super) struct RunView {
    scope: Scope,
    read_only: bool,
    live: Option<LiveRun>,
    reason: Option<Reason>,
    fixes: HashMap<String, (Entity<FixCard>, Subscription)>,
    pub(super) timeline_events: bool,
    focus: FocusHandle,
    filter: Filter,
    pub(super) flow_selection: Option<usize>,
    repo: String,
    task: String,
    round: String,
    rounds: Interest<Rounds>,
    patch: Entity<Patch>,
    show_aside: bool,
    /// What the owner chose for the list of participants.
    who_folded: Option<bool>,
    mode: usize,
    selected: Option<String>,
    /// The owner folded the open finding.
    folded: bool,
    selected_data: Option<Finding>,
    range: Option<(String, String)>,
    markdown: Option<Entity<Markdown>>,
    scroll: ScrollHandle,
    /// Of the finding beside the list.
    beside: ScrollHandle,
    /// The picked finding comes to the top with the next frame.
    bring: bool,
    /// What waits was told that this run is read.
    read: bool,
    width: Pixels,
    _subscriptions: [Subscription; 3],
}

impl RunView {
    fn new(
        repo: String,
        task: String,
        round: String,
        read_only: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let scope = Workspace::get(cx).scope().clone();
        let live = (!read_only)
            .then(|| live::find_in(scope.id(), cx, &repo, &task, &round))
            .flatten();
        let patch = cx.new(|cx| Patch::new(scope.clone(), cx));
        Self {
            read_only,
            scope,
            live: live.map(|p| Self::attach_live(p, cx)),
            reason: None,
            fixes: HashMap::new(),
            timeline_events: false,
            focus: cx.focus_handle().tab_stop(true),
            filter: Filter::All,
            flow_selection: None,
            rounds: Interest::view(kernel::council::rounds_view(cx, &repo, read_only), cx),
            mode: kernel::ui_state::get(MODE, cx).unwrap_or(FINDINGS),
            repo,
            task,
            round,
            show_aside: false,
            who_folded: None,
            selected: None,
            folded: false,
            selected_data: None,
            range: None,
            markdown: None,
            scroll: ScrollHandle::new(),
            beside: ScrollHandle::new(),
            bring: false,
            read: false,
            width: Pixels::ZERO,
            _subscriptions: [
                live::observe_runs(cx),
                kernel::council::fixes::observe_runs(cx),
                cx.observe(&patch, |_, _, cx| cx.notify()),
            ],
            patch,
        }
    }

    fn attach_live(p: Entity<live::Council>, cx: &mut Context<Self>) -> LiveRun {
        let watch = cx.observe(&p, |_, _, cx| cx.notify());
        let hold = live::hold(&p, cx);
        (p, watch, super::live::ticking(cx), hold)
    }

    /// The run: as the live council has it, else as its record or archive reads, with the findings a
    /// dismissal covers set aside.
    fn run(&self, cx: &App) -> Option<Run> {
        let mut run = match &self.live {
            Some((p, ..)) => p.read(cx).state.run(&self.task, &self.round),
            None => {
                let rounds = self.rounds.read(cx).value.as_ref()?;
                let one = |r: &&Run| r.task == self.task && r.round == self.round;
                rounds.runs.iter().find(one)?.clone()
            }
        };
        if let Some(t) = self.track(cx) {
            t.apply(&mut run);
        }
        Some(run)
    }

    /// The task's threads, when its runs are live ones.
    fn track<'a>(&self, cx: &'a App) -> Option<&'a Track> {
        let rounds = self.rounds.read(cx).value.as_ref()?;
        rounds.tasks.get(&self.task)?.track.as_ref()
    }

    /// The run's record as it replays.
    fn record<'a>(&self, cx: &'a App) -> Option<&'a State> {
        if let Some((p, ..)) = &self.live {
            return Some(&p.read(cx).state);
        }
        let rounds = self.rounds.read(cx).value.as_ref()?;
        rounds.records.get(&(self.task.clone(), self.round.clone()))
    }

    pub(super) fn is_running(&self, cx: &App) -> bool {
        self.live.as_ref().is_some_and(|(p, ..)| {
            !matches!(
                p.read(cx).phase,
                live::Phase::Ended | live::Phase::Failed(_)
            )
        })
    }

    /// Why no finding stands here.
    fn nothing(&self, cx: &App) -> &'static str {
        if self.is_running(cx) {
            return "Nothing found yet.";
        }
        let Some(record) = self.record(cx) else {
            return "Nothing found in this round.";
        };
        let done = matches!(record.ended, Some(End::Done { .. }));
        match record.ending() {
            Some(Ending::Failed) if done => "Nothing was checked.",
            Some(Ending::Incomplete) => "Nothing found, but not every reviewer reported.",
            _ if done => "Nothing found in this round.",
            _ => "The round did not finish. Nothing was found before that.",
        }
    }

    /// "new · open": the finding's mark in this round and where its thread stands.
    fn mark(&self, id: &str, cx: &App) -> Option<(String, Fate)> {
        let (thread, mark) = self.track(cx)?.of(&self.round, id)?;
        let mut text = format!("{} · {}", mark.text(), thread.fate.text());
        let rounds = self.rounds.read(cx).value.as_ref();
        if thread.fate == Fate::FixReady
            && rounds
                .and_then(|r| r.tasks.get(&self.task))
                .is_some_and(|t| t.due)
        {
            text.push_str(" · re-check due");
        }
        if let Some(why) = &thread.past {
            text.push_str(&format!(" · dismissed nearby before: {why}"));
        }
        Some((text, thread.fate.clone()))
    }

    fn shows_findings(&self, cx: &App) -> bool {
        self.mode == FINDINGS
            && self.run(cx).is_some_and(|run| {
                !run.findings.is_empty()
                    || !run.set_aside.is_empty()
                    || !self.record(cx).is_some_and(super::outcome::has)
            })
    }

    fn set_mode(&mut self, mode: usize, cx: &mut Context<Self>) {
        self.mode = mode;
        kernel::ui_state::set(MODE, mode, cx);
        cx.notify();
    }

    fn matches_filter(&self, f: &Finding, cx: &App) -> bool {
        match self.filter {
            Filter::All => true,
            Filter::Open => self
                .mark(&f.id, cx)
                .is_none_or(|(_, fate)| matches!(fate, Fate::Open | Fate::FixReady)),
            Filter::Verified => matches!(f.verdict.as_deref(), Some("confirmed" | "refined")),
        }
    }

    /// The findings in sight, the worst first.
    fn visible_findings(&self, run: &Run, cx: &App) -> Vec<Finding> {
        let of = |s: &'static str| {
            let all = run.findings.iter().filter(move |f| f.severity == s);
            all.filter(|f| self.matches_filter(f, cx))
        };
        let aside = run.set_aside.iter().filter(|_| self.show_aside);
        let all = finding::SEVERITIES.into_iter().flat_map(of);
        all.chain(aside).cloned().collect()
    }

    fn step_finding(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(run) = self.run(cx) else { return };
        let items = self.visible_findings(&run, cx);
        let at = self.selected.as_deref();
        let at = at.and_then(|id| items.iter().position(|f| f.id == id));
        let next = match at {
            Some(i) => i.saturating_add_signed(delta).min(items.len() - 1),
            None if delta > 0 => 0,
            None => items.len().saturating_sub(1),
        };
        if let Some(f) = items.get(next) {
            self.select(f, cx);
        }
    }

    fn selection_key(&self) -> String {
        selection_key(self.scope.id(), &self.repo, &self.task, &self.round)
    }

    fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.selected_data = None;
        self.markdown = None;
        self.patch.update(cx, |p, cx| p.show(None, None, cx));
        kernel::ui_state::set(&self.selection_key(), Option::<String>::None, cx);
    }

    fn set_filter(&mut self, filter: Filter, window: &mut Window, cx: &mut Context<Self>) {
        self.filter = filter;
        window.focus(&self.focus, cx);
        if let Some(run) = self.run(cx) {
            let items = self.visible_findings(&run, cx);
            let picked = self.selected.as_deref();
            if !picked.is_some_and(|id| items.iter().any(|f| f.id == id)) {
                match items.first() {
                    Some(f) => self.select(f, cx),
                    None => self.clear_selection(cx),
                }
            }
        }
        cx.notify();
    }

    /// Follows the finding another view picked, and what a reload changed in it.
    fn sync_selection(&mut self, cx: &mut Context<Self>) {
        let Some(id) = kernel::ui_state::get::<String>(&self.selection_key(), cx) else {
            return;
        };
        let Some(run) = self.run(cx) else { return };
        let all = run.findings.iter().chain(&run.set_aside);
        let mut all = all.chain(&run.stages.merged).chain(&run.stages.raw);
        match all.find(|f| f.id == id) {
            Some(f)
                if self.selected_data.as_ref() != Some(f) || self.range != run.reviewed_range =>
            {
                let (mode, was) = (self.mode, (self.bring, self.folded));
                let same = self.selected.as_ref() == Some(&id);
                self.select(f, cx);
                if same {
                    (self.bring, self.folded) = was;
                }
                self.set_mode(mode, cx);
            }
            None => self.clear_selection(cx),
            _ => {}
        }
    }

    pub(super) fn select(&mut self, f: &Finding, cx: &mut Context<Self>) {
        self.flow_selection = None;
        (self.bring, self.folded) = (true, false);
        if self.selected.as_ref() != Some(&f.id) {
            self.beside = ScrollHandle::new();
        }
        let run = self.run(cx);
        let range = run.as_ref().and_then(|r| r.reviewed_range.clone());
        if run.is_some_and(|r| r.set_aside.iter().any(|a| a.id == f.id)) {
            self.show_aside = true;
        }
        if !self.read_only && self.record(cx).is_some() && !self.fixes.contains_key(&f.id) {
            let ids = [&*self.repo, &self.task, &self.round, &f.id];
            let (scope, rounds) = (self.scope.clone(), self.rounds.resource().clone());
            let card = cx.new(|cx| FixCard::new(scope, ids, rounds, self.focus.clone(), cx));
            let watch = cx.observe(&card, |_, _, cx| cx.notify());
            self.fixes.insert(f.id.clone(), (card, watch));
        }
        self.selected = Some(f.id.clone());
        self.selected_data = Some(f.clone());
        self.set_mode(FINDINGS, cx);
        kernel::ui_state::set(&self.selection_key(), &f.id, cx);
        let links = Links::Agent {
            folder: self.repo.clone().into(),
            rev: range.as_ref().map(|(_, head)| head.clone()),
        };
        let mut body = f.body.clone();
        if !f.said.is_empty() {
            body.push_str("\n\n### The verifier\n\n");
            body.push_str(&f.said);
        }
        if !f.fix.is_empty() {
            body.push_str("\n\n### Suggested fix\n\n");
            body.push_str(&f.fix);
        }
        let options = markdown_options_in(self.scope.clone(), links, false);
        self.markdown = Some(cx.new(|cx| Markdown::new(body, options, cx)));
        self.range = range.clone();
        let (left, right) = range.map_or((Side::Head, Side::Worktree), |(a, b)| {
            (Side::Rev { rev: a }, Side::Rev { rev: b })
        });
        let doc = (!f.file.is_empty()).then(|| DiffDoc {
            repo: self.repo.clone(),
            path: f.file.clone(),
            orig_path: None,
            left,
            right,
        });
        let at = (f.line > 0).then(|| Line::new(LineSide::New, f.line as usize));
        self.patch.update(cx, |p, cx| p.show(doc, at, cx));
        cx.notify();
    }

    fn open_finding_file(&self, f: &Finding, window: &mut Window, cx: &mut App) {
        if f.file.is_empty() {
            return;
        }
        let reviewed = self.range.as_ref().map(|(_, head)| head.clone());
        let doc = Doc::File(Location {
            repo: self.repo.clone(),
            rev: reviewed.filter(|_| self.read_only),
            path: f.file.clone(),
            line: (f.line > 0).then_some(f.line),
            doc: None,
        });
        self.show(doc, window, cx);
    }

    fn show(&self, doc: Doc, window: &mut Window, cx: &mut App) {
        if self.read_only {
            dock::open_archived(doc, window, cx);
        } else if Workspace::get(cx).scope().id() == self.scope.id() {
            Workspace::global(cx).update(cx, |w, cx| w.show(doc, cx));
        }
    }
}
