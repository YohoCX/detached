use std::sync::Arc;

use detached_core::backend::{self, Cause, Kind, Sandbox, Spec, Tool};
use detached_core::council::brief;
use detached_core::council::debate;
use detached_core::council::mode::{self, Stage};
use detached_core::council::record::Event;
use detached_core::council::run::Prepared;
use detached_core::host::{Act, Finding};
use detached_core::run_record::TurnRecord;
use gpui::{App, Context, Entity};

use super::{Council, Live, Phase, Status, write_pointer};
use crate::blocking;
use crate::host::{Identity, Scope};
use crate::session::{self, Answer, Item, Seat, Session, Told, limits};

const CONTINUE: &str = "You were interrupted. Go on where you left off: report what you have not \
    reported yet through the tools, then call `done`.";

impl Council {
    pub(super) fn open(&mut self, name: &str, cx: &mut Context<Self>) {
        let (Some(i), Some(p)) = (self.find(name), self.prepared.clone()) else {
            return;
        };
        let trusted = p.trust.trusted;
        let l = &self.live[i];
        let is_scout = l.role == debate::SCOUT_ROLE;
        let kind = match (trusted, l.stage) {
            (false, _) => Kind::Untrusted,
            (true, Stage::Find) if !is_scout => Kind::Chat,
            (true, _) => Kind::Verifier,
        };
        let (provider, model) = mode::provider(&l.model);
        let mut spec = Spec::new(provider, &l.cwd.display().to_string(), kind);
        (spec.model, spec.effort) = (model.map(String::from), Some(l.effort.clone()));
        spec.effort.take_if(|e| e.is_empty());
        spec.council = true;
        spec.mode = match (trusted, is_scout) {
            (_, true) => debate::scout_mode(provider).as_str(),
            (true, false) => detached_core::backend::Mode::Full.as_str(),
            (false, false) => detached_core::backend::Mode::Ask.as_str(),
        }
        .into();
        spec.sandbox = match kind {
            Kind::Untrusted if provider.shared_sandbox_tmp => Some(Sandbox {
                deny_read: p
                    .deny
                    .iter()
                    .cloned()
                    .chain(p.dir.as_ref().map(|d| d.join("tmp")))
                    .collect(),
                deny_write: vec![],
                tmp: p.dir.as_ref().map(|d| d.join("tmp").join(&l.name)),
            }),
            Kind::Untrusted => {
                let tmp = p.dir.as_ref().map(|d| d.join("tmp"));
                let peers = (self.live.iter())
                    .filter(|o| o.name != l.name)
                    .filter_map(|o| Some(tmp.as_ref()?.join(&o.name)));
                Some(Sandbox {
                    deny_read: p.deny.iter().cloned().chain(peers).collect(),
                    deny_write: vec![],
                    tmp: tmp.map(|t| t.join(&l.name)),
                })
            }
            Kind::Verifier if self.sandboxed => Some(Sandbox {
                deny_write: vec![p.pinned.clone(), p.common.clone()],
                ..Sandbox::default()
            }),
            _ => None,
        };
        let can: &'static [&'static str] = match l.stage {
            _ if is_scout => &["done"],
            Stage::Find if p.mode.ideas() => &["report_idea", "done"],
            Stage::Find => &["report_finding", "done"],
            Stage::Merge | Stage::Cluster => &["report_group", "done"],
            Stage::Synthesize if p.mode.debate() => &["report_synthesis", "done"],
            Stage::Synthesize => &["report_outcome", "done"],
            Stage::Rebut => &["done"],
            Stage::Rank => &["report_rank", "done"],
            Stage::Verify | Stage::Gate => &["report_verdict", "done"],
        };
        let scope = Scope {
            run: self.run.clone(),
            participant: l.name.clone(),
            finding: l.finding.clone(),
        };
        let seat = Seat {
            who: Identity::participant(&self.repo, scope, can),
            accept: (kind == Kind::Chat).then(|| self.repo.clone()),
        };
        let past = l.sid.clone().filter(|_| l.briefed && !l.restart);
        let started = Event::ParticipantStarted {
            participant: l.name.clone(),
            role: l.role.clone(),
            lenses: seat_lenses(&p, l, is_scout),
            stage: l.stage,
            model: l.model.clone(),
            effort: l.effort.clone(),
            actual: None,
            attempt: l.attempt,
            session: past.clone(),
        };
        let (guard, exit) = futures::channel::oneshot::channel();
        spec.exit_guard = Some(Arc::new(guard));
        self.exits.push(exit);
        let resumed = past.is_some();
        let s = Session::open_council(spec, past, seat, &self.scope, cx);
        let watched = name.to_string();
        let mut told = Told::default();
        let watch = cx.observe(&s, move |p, s, cx| {
            if told.news(s.read(cx)) {
                cx.notify();
            }
            p.watch(&watched, s, cx)
        });
        let now = Self::now(cx);
        let l = &mut self.live[i];
        (l.session, l._watch, l.status, l.last) = (Some(s), Some(watch), Status::Running, now);
        (l.read, l.prompted, l.counted, l.pulse) = (0, false, 0, (0, 0));
        l.briefed = resumed;
        if !resumed {
            l.sid = None;
        }
        l.recorded = None;
        l.reported = false;
        self.emit(started, cx);
    }

    /// What the participant's session did since it was last read.
    pub(super) fn watch(&mut self, name: &str, s: Entity<Session>, cx: &mut Context<Self>) {
        let Some(i) = self
            .find(name)
            .filter(|i| self.live[*i].session.as_ref() == Some(&s))
        else {
            return;
        };
        let read = self.live[i].read;
        let (state, id, record, failure, items, pulse, text) = {
            let s = s.read(cx);
            let new: Vec<Item> = s.items.iter().skip(read).cloned().collect();
            let text = s.items.iter().take(read).rev().find_map(|i| match i {
                Item::Text(t) => Some(t.clone()),
                _ => None,
            });
            let pulse = (s.items.len(), s.items.last().map_or(0, size));
            (
                s.state.clone(),
                s.id.clone(),
                s.last_run().cloned(),
                s.failure.clone(),
                new,
                pulse,
                text,
            )
        };
        let now = Self::now(cx);
        let l = &mut self.live[i];
        l.read += items.len();
        if pulse != l.pulse {
            (l.pulse, l.last) = (pulse, now);
        }
        if l.sid.is_none()
            && let Some(id) = id.clone()
        {
            l.sid = Some(id.clone());
            self.pointer(name, &id, cx);
        }
        let (ended, error) = self.read_items(name, &s, items, text, cx);
        let Some(i) = self.find(name) else { return };
        if self.live[i].status != Status::Running {
            return;
        }
        self.record_turn(i, record, cx);
        if ended {
            return self.turn_ended(name, failure, cx);
        }
        match state {
            session::State::Idle if !self.live[i].prompted && self.state.paused.is_none() => {
                let text = self.prompt_text(i, name);
                let l = &mut self.live[i];
                (l.prompted, l.restart, l.last) = (true, false, now);
                s.update(cx, |s, cx| s.prompt(text, cx));
            }
            session::State::Idle if self.live[i].prompted && failure.is_none() => {
                self.live[i].prompted = false;
                self.fail(name, prompt_cause(error, s.read(cx)), cx);
            }
            session::State::Ended(end) => {
                let cause = match end {
                    session::End::Crashed(e) => e,
                    session::End::Trust => "Its tree's agent settings changed.".into(),
                    session::End::Failed(e) => {
                        // A resume that cannot start starts over with the brief.
                        let l = &mut self.live[i];
                        l.restart |= l.briefed && !l.prompted && l.sid.is_some();
                        e
                    }
                    session::End::Closed | session::End::Hibernated => "Its session closed.".into(),
                };
                self.fail(name, cause, cx);
            }
            _ => {}
        }
    }

    fn read_items(
        &mut self,
        name: &str,
        s: &Entity<Session>,
        items: Vec<Item>,
        mut text: Option<String>,
        cx: &mut Context<Self>,
    ) -> (bool, Option<String>) {
        let (mut ended, mut error) = (false, None);
        for item in items {
            match item {
                Item::Act(a) => self.act(name, a, cx),
                Item::Text(said) => text = Some(said),
                Item::Ask {
                    id,
                    tool,
                    answer: Answer::Waiting,
                    ..
                } => {
                    let _ = s.update(cx, |s, cx| s.answer(&id, Answer::Rejected, cx));
                    let title = tool.title.unwrap_or_default();
                    let text = format!("Denied a permission request: {title}");
                    self.emit(
                        Event::Activity {
                            participant: name.into(),
                            text,
                        },
                        cx,
                    );
                }
                Item::Tool(t) => {
                    let title = t.title.clone().unwrap_or_default();
                    self.emit(
                        Event::ToolCall {
                            participant: name.into(),
                            title,
                        },
                        cx,
                    );
                    let text = last_sentence(text.as_deref().unwrap_or_default());
                    let mut all = self.state.participants.iter();
                    if !text.is_empty() && all.any(|p| p.name == name && p.activity != text) {
                        self.emit(
                            Event::Activity {
                                participant: name.into(),
                                text,
                            },
                            cx,
                        );
                    }
                }
                Item::Error(said) => error = Some(said),
                Item::End { .. } => ended = true,
                _ => {}
            }
        }
        (ended, error)
    }

    fn prompt_text(&mut self, i: usize, name: &str) -> String {
        let cause = self.live[i].retry_cause.take();
        let l = &self.live[i];
        if l.briefed {
            match cause.filter(|c| !c.is_empty()) {
                Some(cause) => format!("{CONTINUE} Previous attempt failed: {cause}"),
                None => CONTINUE.to_string(),
            }
        } else if l.restart {
            format!("{}\n\n{}", l.brief, self.reported_so_far(name))
        } else {
            l.brief.clone()
        }
    }

    /// The findings and ideas a restarted participant reported before, so it does not report them
    /// again.
    fn reported_so_far(&self, name: &str) -> String {
        let findings = (self.state.findings.iter())
            .filter(|f| f.participant == name)
            .map(|f| {
                format!(
                    "- {}:{} {}",
                    f.finding.file, f.finding.line, f.finding.title
                )
            });
        let ideas = (self.state.ideas.iter())
            .filter(|i| i.participant == name)
            .map(|i| format!("- {}", i.idea.title));
        let mine: Vec<String> = findings.chain(ideas).collect();
        match mine.is_empty() {
            true => String::new(),
            false => format!(
                "You reported these before you were interrupted; do not report them again:\n{}",
                mine.join("\n")
            ),
        }
    }

    fn turn_ended(
        &mut self,
        name: &str,
        failure: Option<backend::Failure>,
        cx: &mut Context<Self>,
    ) {
        let Some(i) = self.find(name) else { return };
        self.live[i].briefed = true;
        if self.live[i].reported
            && let Some(what) = self.missing(i)
        {
            return self.fail(name, format!("It called `done` without {what}."), cx);
        }
        if self.live[i].reported && self.saw_nothing(i, cx) {
            return self.fail(name, "Every command it ran was refused.".into(), cx);
        }
        if self.live[i].reported {
            if self.live[i].role == debate::SCOUT_ROLE {
                self.record_scout_fact(name, cx);
            }
            self.backoffs = 0;
            self.live[i].status = Status::Done;
            self.close(i, cx);
            return self.schedule(cx);
        }
        match failure {
            Some(f) if f.cause == Some(Cause::OutOfExtraUsage) => {
                self.live[i].prompted = false;
                let held =
                    self.state.paused.is_some() && self.until.is_none() && !self.offline_paused;
                if !held {
                    self.until = None;
                    self.offline_paused = false;
                    let (provider, _) = mode::provider(&self.live[i].model);
                    self.pause(provider.out_of_extra_usage(), cx);
                }
            }
            Some(f) if limits::limited(&f) => {
                let Some(s) = &self.live[i].session else {
                    return;
                };
                let resets = limits::reset_after(s.read(cx), &f, cx);
                let name = name.to_string();
                self.task(cx, async move |this, cx| {
                    let resets = resets.await;
                    this.update(cx, |p, cx| {
                        if p.phase != Phase::Running {
                            return;
                        }
                        p.back_off(resets, cx);
                        if let Some(i) = p.find(&name) {
                            p.live[i].prompted = false;
                        }
                    })
                    .ok();
                });
            }
            Some(f) => self.fail(name, format!("The turn failed: {}", f.text), cx),
            None => self.fail(name, session::NO_DONE.into(), cx),
        }
    }

    /// What the participant's stage needed from it before `done` and did not get.
    fn missing(&self, i: usize) -> Option<&'static str> {
        let l = &self.live[i];
        let debate = self.prepared.as_ref().is_some_and(|p| p.mode.debate());
        let judged = (l.finding.as_ref())
            .is_none_or(|f| self.state.found(f).is_some_and(|f| f.verdict.is_some()));
        let note = self
            .state
            .participants
            .iter()
            .find(|p| p.name == l.name)
            .and_then(|p| p.note.as_deref())
            .unwrap_or("");
        let unranked = || (self.state.clusters().iter()).any(|(c, _)| c.rank.is_none());
        match l.stage {
            _ if l.role == debate::SCOUT_ROLE && note.trim().is_empty() => Some("a scout answer"),
            _ if l.role == debate::SCOUT_ROLE => None,
            _ if !judged => Some("a verdict"),
            Stage::Synthesize if debate && self.state.synthesis.is_none() => Some("a synthesis"),
            Stage::Synthesize if !debate && self.state.outcome.is_none() => Some("an outcome"),
            Stage::Rebut => debate::validate_rebuttal(note),
            Stage::Rank if unranked() => Some("ranking every idea"),
            _ => None,
        }
    }

    /// A finder that found nothing because none of its commands was let through.
    fn saw_nothing(&self, i: usize, cx: &App) -> bool {
        let l = &self.live[i];
        let finds = l.stage == Stage::Find
            && l.role != debate::SCOUT_ROLE
            && (self.prepared.as_ref()).is_some_and(|p| !p.mode.sides());
        let session = l.session.as_ref();
        let ran = session.map_or(l.ran, |s| ran(s.read(cx), l.ran));
        finds && l.raised == 0 && ran == Some(false)
    }

    fn act(&mut self, name: &str, act: Act, cx: &mut Context<Self>) {
        let Some(i) = self.find(name) else { return };
        match act {
            Act::Done(d) => {
                self.live[i].reported = true;
                let e = Event::Reported {
                    participant: name.into(),
                    nothing_found: d.nothing_found,
                    note: d.note,
                };
                self.emit(e, cx);
            }
            Act::ReportFinding(f) => self.report_finding(i, name, f, cx),
            Act::ReportVerdict(verdict) => {
                let (model, earlier) = (self.live[i].model.clone(), self.live[i].earlier.clone());
                self.emit(
                    Event::Verdict {
                        participant: name.into(),
                        model,
                        verdict,
                        earlier,
                    },
                    cx,
                );
            }
            Act::ReportGroup(g) => self.emit(
                Event::Group {
                    participant: name.into(),
                    ids: g.ids,
                },
                cx,
            ),
            Act::ReportOutcome(outcome) => self.emit(
                Event::Outcome {
                    participant: name.into(),
                    outcome,
                },
                cx,
            ),
            Act::ReportSynthesis(synthesis) => self.emit(
                Event::Synthesis {
                    participant: name.into(),
                    synthesis,
                },
                cx,
            ),
            Act::ReportIdea(idea) => {
                self.live[i].raised += 1;
                let id = format!("{name}-{}", self.live[i].raised);
                let e = Event::Idea {
                    participant: name.into(),
                    id,
                    idea,
                };
                self.emit(e, cx);
            }
            Act::ReportRank(rank) => {
                let participant = name.into();
                self.emit(Event::Rank { participant, rank }, cx);
            }
            Act::Proc(_)
            | Act::Define(_)
            | Act::Env(_)
            | Act::Gate(_)
            | Act::Send(_)
            | Act::Watch(_)
            | Act::Council(_)
            | Act::FinishSession(_)
            | Act::Assemble(_)
            | Act::Work(_)
            | Act::Answer(_)
            | Act::Gone(_)
            | Act::ReportStep(_)
            | Act::AskLead(_)
            | Act::Track(_)
            | Act::Name(_)
            | Act::Title(_)
            | Act::Jira(_)
            | Act::Tracker(_)
            | Act::Forge(_) => {}
        }
    }

    fn report_finding(&mut self, i: usize, name: &str, mut f: Finding, cx: &mut Context<Self>) {
        f.file = brief::git_path(&f.file);
        let Some(p) = self.prepared.clone() else {
            return;
        };
        self.live[i].raised += 1;
        let id = format!("{name}-{}", self.live[i].raised);
        self.checking += 1;
        let (core, name) = (crate::core(cx).clone(), name.to_string());
        let check = blocking::run(cx, move || {
            let s = &p.subject;
            let repo = std::path::Path::new(&s.repo);
            let checked = brief::quote(
                &core.env(),
                repo,
                &s.head_sha,
                &f.file,
                f.line,
                f.end_line,
                &f.quote,
            );
            (f, checked.err())
        });
        self.task(cx, async move |this, cx| {
            let (finding, unverified) = check.await;
            this.update(cx, |p, cx| {
                p.checking -= 1;
                if p.phase != Phase::Running {
                    return;
                }
                let e = Event::Finding {
                    participant: name,
                    id,
                    finding,
                    unverified,
                };
                p.emit(e, cx);
                p.schedule(cx);
            })
            .ok();
        });
    }

    /// Writes where the participant's transcript is.
    fn pointer(&mut self, name: &str, id: &str, cx: &mut Context<Self>) {
        let Some(p) = self.prepared.clone() else {
            return;
        };
        let (file, text) = (
            p.record.dir.join("transcripts").join(name),
            format!("{id}\n"),
        );
        write_pointer(file, name.to_string(), text, cx);
    }

    fn record_turn(&mut self, i: usize, record: Option<TurnRecord>, cx: &mut Context<Self>) {
        let l = &mut self.live[i];
        let Some(record) = record.filter(|r| l.recorded.as_ref() != Some(&r.id)) else {
            return;
        };
        l.counted = l.counted.saturating_add(record.metrics.total_tokens());
        l.recorded = Some(record.id.clone());
        let event = Event::TurnFinished {
            participant: l.name.clone(),
            attempt: l.attempt,
            record,
        };
        self.emit(event, cx);
    }

    pub(super) fn close(&mut self, i: usize, cx: &mut Context<Self>) {
        let l = &mut self.live[i];
        l._watch = None;
        if let Some(s) = l.session.take() {
            l.briefed |= l.prompted;
            l.ran = ran(s.read(cx), l.ran);
            let record = s.update(cx, |s, cx| {
                s.end(cx);
                s.last_run().cloned()
            });
            self.record_turn(i, record, cx);
        }
    }
}

fn seat_lenses(p: &Prepared, l: &Live, is_scout: bool) -> Vec<String> {
    match (is_scout, l.stage) {
        (true, _) => p.scout.lenses.clone(),
        (false, Stage::Find) => p
            .finders
            .iter()
            .find(|f| f.name == l.name)
            .map_or_else(Vec::new, |f| f.role.lenses.clone()),
        (false, Stage::Merge) => p.merge.lenses.clone(),
        (false, Stage::Verify | Stage::Gate) => p.verifier.lenses.clone(),
        (false, Stage::Rebut) => p.rebuttal.lenses.clone(),
        (false, Stage::Synthesize) => p.synthesizer.lenses.clone(),
        (false, Stage::Cluster) => p.cluster.lenses.clone(),
        (false, Stage::Rank) => p.ranker.lenses.clone(),
    }
}

/// Whether a command was let through since `s` opened or `before`; None when it ran none.
fn ran(s: &Session, before: Option<bool>) -> Option<bool> {
    let items = s.items.iter().skip(s.history);
    let refused = |t: &Tool| {
        t.status.as_deref() == Some("denied")
            || items.clone().any(|i| {
                matches!(i, Item::Ask { tool, answer: Answer::Rejected, .. } if tool.id == t.id)
            })
    };
    let commands = items.clone().filter_map(|i| match i {
        Item::Tool(t) if t.is_command() => Some(!refused(t)),
        _ => None,
    });
    commands.chain(before).reduce(|a, b| a || b)
}

/// A tool call is still out in the running turn.
pub(super) fn in_tool(items: &[Item]) -> bool {
    let turn = items
        .iter()
        .rposition(|i| matches!(i, Item::User(_)))
        .unwrap_or(0);
    items[turn..].iter().any(|i| matches!(i, Item::Tool(Tool { status, .. }) if status.as_deref().is_none_or(|s| s == "pending" || s == "in_progress")))
}

/// How big an item is, so a growing text counts as a sign of life.
fn size(i: &Item) -> usize {
    match i {
        Item::Text(t) | Item::Thought(t) => t.len(),
        Item::Tool(t) => t.status.as_deref().map_or(1, str::len) + 1,
        _ => 1,
    }
}

fn prompt_cause(error: Option<String>, s: &Session) -> String {
    error
        .or_else(|| s.failure_reason())
        .unwrap_or_else(|| "The prompt did not reach the agent.".into())
}

pub(crate) fn last_sentence(text: &str) -> String {
    let t = text.trim();
    let end = t.char_indices().last().map_or(0, |(i, _)| i);
    let cut = t[..end].rfind(['.', '!', '?', '\n']).map_or(0, |i| i + 1);
    t[cut..].trim().chars().take(160).collect()
}
