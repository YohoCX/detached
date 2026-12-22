//! A round: its run, the picked finding and what goes with it.

mod actions;
mod docs;
mod findings;
mod head;
mod view;

pub(super) use docs::CouncilDocs;

use std::collections::HashMap;

use super::*;
use crate::files::{Links, markdown_options_in};
use detached_core::council::record::State;
use detached_core::council::track::{Fate, Track};
use detached_core::council::{Finding, Run};
use gpui_kit::component::input::InputState;
use gpui_kit::{AnyElement, FocusHandle};
use kernel::calls::Scope;
use kernel::council::live;
use kit::markdown::Markdown;

#[derive(Clone, Copy, PartialEq, Eq)]
enum FindingsFilter {
    All,
    Open,
    Verified,
}

type LiveRun = (
    Entity<live::Council>,
    Subscription,
    gpui_kit::Task<()>,
    Entity<()>,
);

pub(super) struct RunView {
    scope: Scope,
    _runs: Subscription,
    read_only: bool,
    live: Option<LiveRun>,
    confirm: Option<String>,
    reason: Option<(String, Entity<InputState>)>,
    fixes: HashMap<String, (Entity<super::fix::FixCard>, Subscription)>,
    pub(super) timeline_events: bool,
    timeline_toggle: FocusHandle,
    findings_focus: FocusHandle,
    filter: FindingsFilter,
    flow_focus: HashMap<usize, FocusHandle>,
    pub(super) flow_selection: Option<usize>,
    pub repo: String,
    task: String,
    round: String,
    rounds: Interest<Rounds>,
    diff: Option<Entity<DiffView>>,
    show_aside: bool,
    pub mode: usize,
    selected: Option<String>,
    selected_data: Option<Finding>,
    range: Option<(String, String)>,
    markdown: Option<Entity<Markdown>>,
}

impl RunView {
    fn attach_live(p: Entity<live::Council>, cx: &mut Context<Self>) -> LiveRun {
        let watch = cx.observe(&p, |_, _, cx| cx.notify());
        let hold = live::hold(&p, cx);
        (p, watch, super::live::ticking(cx), hold)
    }

    pub(super) fn flow_focus(&mut self, node: usize, cx: &App) -> gpui_kit::FocusHandle {
        self.flow_focus
            .entry(node)
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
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
        self.mode == 2
            && self.run(cx).is_some_and(|run| {
                !run.findings.is_empty()
                    || !run.set_aside.is_empty()
                    || !self.record(cx).is_some_and(super::outcome::has)
            })
    }

    fn matches_filter(&self, f: &Finding, cx: &App) -> bool {
        match self.filter {
            FindingsFilter::All => true,
            FindingsFilter::Open => self
                .mark(&f.id, cx)
                .is_none_or(|(_, fate)| matches!(fate, Fate::Open | Fate::FixReady)),
            FindingsFilter::Verified => {
                matches!(f.verdict.as_deref(), Some("confirmed" | "refined"))
            }
        }
    }

    fn visible_findings(&self, run: &Run, cx: &App) -> Vec<Finding> {
        let mut out: Vec<_> = ["critical", "major", "minor"]
            .into_iter()
            .flat_map(|s| {
                run.findings
                    .iter()
                    .filter(move |f| f.severity == s && self.matches_filter(f, cx))
            })
            .cloned()
            .collect();
        if self.show_aside {
            out.extend(run.set_aside.iter().cloned());
        }
        out
    }

    fn step_finding(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(run) = self.run(cx) else { return };
        let items = self.visible_findings(&run, cx);
        if items.is_empty() {
            return;
        }
        let next = match self
            .selected
            .as_deref()
            .and_then(|id| items.iter().position(|f| f.id == id))
        {
            Some(i) => (i as isize + delta).clamp(0, items.len() as isize - 1) as usize,
            None if delta > 0 => 0,
            None => items.len() - 1,
        };
        self.select(&items[next], cx);
    }

    fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.selected_data = None;
        self.markdown = None;
        self.diff = None;
        let key = selection_key(self.scope.id(), &self.repo, &self.task, &self.round);
        kernel::ui_state::set(&key, Option::<String>::None, cx);
    }

    fn set_filter(&mut self, filter: FindingsFilter, window: &mut Window, cx: &mut Context<Self>) {
        self.filter = filter;
        window.focus(&self.findings_focus, cx);
        if let Some(run) = self.run(cx) {
            let items = self.visible_findings(&run, cx);
            if !self
                .selected
                .as_deref()
                .is_some_and(|id| items.iter().any(|f| f.id == id))
            {
                match items.first() {
                    Some(f) => self.select(f, cx),
                    None => self.clear_selection(cx),
                }
            }
        }
        cx.notify();
    }

    fn sync_selection(&mut self, cx: &mut Context<Self>) {
        let key = selection_key(self.scope.id(), &self.repo, &self.task, &self.round);
        let id: Option<String> = kernel::ui_state::get(&key, cx);
        if let Some(id) = id {
            // The run as the view draws it: a live run's state leads its record's reload.
            let run = self.run(cx);
            let run = run.as_ref();
            let range = run.and_then(|r| r.reviewed_range.clone());
            let f = run
                .and_then(|r| {
                    r.findings
                        .iter()
                        .chain(&r.set_aside)
                        .chain(&r.stages.merged)
                        .chain(&r.stages.raw)
                        .find(|f| f.id == id)
                })
                .cloned();
            match f {
                Some(f) if self.selected_data.as_ref() != Some(&f) || self.range != range => {
                    let mode = self.mode;
                    self.select(&f, cx);
                    self.mode = mode;
                    kernel::ui_state::set("council.mode", mode, cx);
                }
                None if run.is_some() => self.clear_selection(cx),
                _ => {}
            }
        }
    }

    pub fn select(&mut self, f: &Finding, cx: &mut Context<Self>) {
        self.flow_selection = None;
        let run = self.run(cx);
        let run = run.as_ref();
        let range = run.and_then(|r| r.reviewed_range.clone());
        if run.is_some_and(|r| r.set_aside.iter().any(|a| a.id == f.id)) {
            self.show_aside = true;
        }
        if !self.read_only && self.record(cx).is_some() && !self.fixes.contains_key(&f.id) {
            let ids = [&*self.repo, &self.task, &self.round, &f.id];
            let card = cx.new(|cx| {
                super::fix::FixCard::new(
                    self.scope.clone(),
                    ids,
                    self.rounds.resource().clone(),
                    cx,
                )
            });
            let watch = cx.observe(&card, |_, _, cx| cx.notify());
            self.fixes.insert(f.id.clone(), (card, watch));
        }
        self.selected = Some(f.id.clone());
        self.selected_data = Some(f.clone());
        self.mode = 2;
        kernel::ui_state::set("council.mode", self.mode, cx);
        kernel::ui_state::set(
            &selection_key(self.scope.id(), &self.repo, &self.task, &self.round),
            &f.id,
            cx,
        );
        let links = Links::Agent {
            folder: self.repo.clone().into(),
            rev: range.as_ref().map(|(_, head)| head.clone()),
        };
        let body = format!(
            "{}\n\n{}",
            f.body,
            if f.fix.is_empty() {
                String::new()
            } else {
                format!("### Suggested fix\n\n{}", f.fix)
            }
        );
        let scope = self.scope.clone();
        let opts = markdown_options_in(scope, links, false);
        self.markdown = Some(cx.new(|cx| Markdown::new(body, opts, cx)));
        self.range = range.clone();
        let (left, right) = range.map_or((Side::Head, Side::Worktree), |(a, b)| {
            (Side::Rev { rev: a }, Side::Rev { rev: b })
        });
        let doc = DiffDoc {
            repo: self.repo.clone(),
            path: f.file.clone(),
            orig_path: None,
            left,
            right,
        };
        self.diff = Some(cx.new(|cx| {
            let mut d = DiffView::new(doc, DiffOptions::default(), cx);
            d.reveal_line(f.line, cx);
            d
        }));
        cx.notify();
    }
}
