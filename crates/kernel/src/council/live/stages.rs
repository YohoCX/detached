use std::sync::Arc;
use std::sync::atomic::Ordering;

use detached_core::backend;
use detached_core::council::brief;
use detached_core::council::mode::Stage;
use detached_core::council::record::{self, End, Event, Found, Idea, Of};
use detached_core::council::run::{self, Prepared, Start};
use detached_core::council::{track, tree};
use detached_core::error::{Error, Result};
use detached_core::sessions::{MAIN, Workset};
use gpui::{App, AppContext, Context, Entity};

use super::summary::summary;
use super::{Council, Councils, Live, Phase, Status, TICK, live, poke, prune, room};
use crate::blocking;
use crate::calls::ScopeId;
use crate::workspace::Workspace;

pub fn start(s: Start, cx: &mut App) -> Entity<Council> {
    start_in(Workspace::get(cx).local_id().clone(), s, cx)
}

fn session_for_repo(w: &Workspace, scope: &ScopeId, repo: &str) -> Option<String> {
    let key = w.path_key_in(scope, repo);
    let sessions = w.sessions_in(scope);
    let active = w.session_id_in(scope);
    let has_key = |set: &Workset| {
        set.visible()
            && set
                .members
                .iter()
                .any(|m| w.path_key_in(scope, &m.path) == key)
    };
    let is_main = || {
        w.repos_in(scope)
            .iter()
            .any(|r| r.worktree_of.is_none() && w.path_key_in(scope, &r.path) == key)
    };
    if active == MAIN {
        is_main().then(|| MAIN.to_owned()).or_else(|| {
            sessions
                .iter()
                .find(|set| has_key(set))
                .map(|set| set.id.clone())
        })
    } else {
        sessions
            .iter()
            .find(|set| set.id == active && has_key(set))
            .or_else(|| sessions.iter().find(|set| has_key(set)))
            .map(|set| set.id.clone())
            .or_else(|| is_main().then(|| MAIN.to_owned()))
    }
}

pub(crate) fn start_in(scope: ScopeId, mut s: Start, cx: &mut App) -> Entity<Council> {
    if s.session.is_none()
        && let Some(w) = Workspace::try_get(cx)
    {
        s.session = session_for_repo(w, &scope, &s.repo);
    }
    let run = run::id(&s.mode);
    let task = run::task_of(&s);
    let p = cx.new(|cx| {
        let mut p = Council::new(scope, s.clone(), task.clone(), run.clone(), cx);
        let core = crate::core(cx).clone();
        p.walled = (cx.global::<Councils>().wall)();
        let cancel = p.cancelled.clone();
        let prepared = blocking::run(cx, move || {
            let c = core.clone();
            let probe = Arc::new(move || backend::direct().probe(&c, None));
            run::prepare(&core, &s, &task, &run, probe, &cancel)
        });
        p.task(cx, async move |this, cx| {
            let prepared = prepared.await;
            this.update(cx, |p, cx| p.begin(prepared, cx)).ok();
        });
        p.task(cx, async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if !this.update(cx, |p, cx| p.tick(cx)).unwrap_or(false) {
                    return;
                }
            }
        });
        p
    });
    let watch = cx.observe(&p, |_, cx| {
        cx.global_mut::<Councils>();
    });
    p.update(cx, |p, _| p._observe = Some(watch));
    cx.global_mut::<Councils>().all.push(p.clone());
    p
}

impl Council {
    pub(super) fn begin(&mut self, prepared: Result<Prepared>, cx: &mut Context<Self>) {
        let cancelled = self.cancelled.load(Ordering::SeqCst);
        let p = match prepared {
            Ok(p) => Arc::new(p),
            Err(e) => {
                self.phase = Phase::Failed(match cancelled {
                    true => "Cancelled before it started".into(),
                    false => e.to_string(),
                });
                self.tell(cx);
                return cx.notify();
            }
        };
        (self.sandboxed, self.phase) = (p.sandboxed, Phase::Running);
        self.graph = p.mode.graph.clone();
        self.seats = p.mode.roster.iter().map(|s| s.role.clone()).collect();
        self.prepared = Some(p.clone());
        let mut limits = p.limits.clone();
        limits.extend(threat_lines(&p));
        let started = record::Started {
            subject: p.subject.clone(),
            mode: p.mode.name.clone(),
            trusted: p.trust.trusted,
            seats: p.mode.roster.clone(),
            prompts: p
                .finders
                .iter()
                .map(|f| (f.name.clone(), brief::hash(&p.brief(f))))
                .collect(),
            cli: None,
            schema: record::SCHEMA,
            limits,
            priors: p.priors.clone(),
            untrusted: self.start.untrusted,
            budget: self.start.budget,
            codex: self.start.codex,
            ask: self.start.ask.clone(),
            depth: self.start.depth,
            lenses: self.start.lenses.clone(),
            session: self.start.session.clone(),
        };
        self.record = Some(p.record.clone());
        self.emit(Event::RunStarted(Box::new(started)), cx);
        // Cancelled while it prepared: its trees go at once.
        if cancelled {
            return self.end(End::Cancelled, cx);
        }
        self.emit(Event::Stage { stage: Stage::Find }, cx);
        let now = Self::now(cx);
        for f in &p.finders {
            let brief = p.brief(f);
            self.live.push(live(
                &f.name,
                &f.role.name,
                Stage::Find,
                &f.seat.model(),
                &f.seat.effort,
                f.cwd.clone(),
                brief,
                (None, vec![]),
                now,
            ));
        }
        self.schedule(cx);
    }

    /// Starts queued participants while the cap has room, and moves on once a stage is over.
    pub(crate) fn schedule(&mut self, cx: &mut Context<Self>) {
        if self.phase != Phase::Running || self.state.paused.is_some() || self.offline.is_some() {
            return;
        }
        // Checked before anyone else starts: a finished turn may have spent the budget.
        if let Some(b) = self.budget.filter(|b| self.tokens(cx) >= *b) {
            self.budget = None;
            let reason = format!("The budget of {b} tokens is reached: resume to go on");
            return self.pause(reason, cx);
        }
        let mine = self.live.iter().filter(|l| l.session.is_some()).count();
        let mut room = room(cx, cx.entity_id(), mine);
        let queued: Vec<String> = (self.live.iter())
            .filter(|l| l.status == Status::Queued && l.session.is_none())
            .map(|l| l.name.clone())
            .collect();
        for name in queued {
            if room == 0 {
                break;
            }
            self.open(&name, cx);
            room -= 1;
        }
        let stage = self.stage();
        let over =
            |l: &Live| l.stage != stage || matches!(l.status, Status::Done | Status::Degraded);
        if self.checking == 0 && self.live.iter().all(over) {
            self.advance(cx);
        }
    }

    /// The next stage of the mode, or the run's end.
    fn advance(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.prepared.clone() else {
            return;
        };
        let stage = self.stage();
        if stage == Stage::Verify && p.trust.trusted && self.before.is_some() {
            return self.check_tree(cx);
        }
        self.at += 1;
        let Some(next) = p.mode.graph.get(self.at).copied() else {
            return self.end(End::Done { gate: None }, cx);
        };
        self.emit(Event::Stage { stage: next }, cx);
        match next {
            Stage::Find => {}
            Stage::Merge => {
                let heads: Vec<&Found> = self.state.heads().collect();
                if heads.len() < 2 {
                    return self.schedule(cx);
                }
                let brief = brief::merge(&p.merge, &p.data["ask"], &heads);
                let model = p.mode.merge.clone().unwrap_or_else(|| "sonnet".into());
                self.add(
                    &p,
                    "merge",
                    "merge",
                    next,
                    &model,
                    brief,
                    (None, vec![]),
                    cx,
                );
            }
            Stage::Verify => self.verify(&p, cx),
            Stage::Rebut => {
                // Each finder, whether it reported, and its output: its case and findings.
                let sides: Vec<_> = (p.finders.iter())
                    .map(|f| {
                        let p = self.state.participants.iter().find(|p| p.name == f.name);
                        let done = p.is_some_and(|p| p.status == record::Status::Done);
                        let mine = self
                            .state
                            .findings
                            .iter()
                            .filter(|x| x.participant == f.name);
                        let case = p.and_then(|p| p.note.clone());
                        (
                            f,
                            done,
                            (f.name.clone(), case, mine.collect::<Vec<&Found>>()),
                        )
                    })
                    .collect();
                let add: Vec<_> = (sides.iter())
                    .filter(|(_, done, _)| *done)
                    .map(|(f, ..)| {
                        let others: Vec<_> = (sides.iter())
                            .filter(|(o, ..)| o.name != f.name)
                            .map(|(.., out)| out.clone())
                            .collect();
                        let brief = brief::rebut(&p.rebuttal, &f.role, &p.data, &others);
                        let name = format!("{}{}", record::REBUT, f.name);
                        (name, f.role.name.clone(), f.seat.model(), brief)
                    })
                    .collect();
                for (name, role, model, brief) in add {
                    self.add(&p, &name, &role, next, &model, brief, (None, vec![]), cx);
                }
                self.schedule(cx);
            }
            Stage::Cluster => {
                let all: Vec<&Idea> = self.state.ideas.iter().collect();
                if all.len() >= 2 {
                    let brief = brief::cluster(&p.cluster, &p.data, &all);
                    let model = p.mode.cluster.clone().unwrap_or_else(|| "sonnet".into());
                    let role = p.cluster.name.clone();
                    self.add(
                        &p,
                        "cluster",
                        &role,
                        next,
                        &model,
                        brief,
                        (None, vec![]),
                        cx,
                    );
                }
                self.schedule(cx);
            }
            Stage::Rank => {
                let clusters = self.state.clusters();
                if !clusters.is_empty() {
                    let brief = brief::rank(&p.ranker, &p.data, &clusters);
                    let model = p.mode.rank.clone().unwrap_or_else(|| "opus".into());
                    let role = p.ranker.name.clone();
                    self.add(&p, "rank", &role, next, &model, brief, (None, vec![]), cx);
                }
                self.schedule(cx);
            }
            Stage::Synthesize => {
                let found: Vec<&Found> = self.state.heads().collect();
                let (cases, rebuttals) = (self.state.cases(), self.state.rebuttals());
                let brief = brief::synthesize(&p.synthesizer, &p.data, &found, &cases, &rebuttals);
                let model = p.mode.synthesizer.clone().unwrap_or_else(|| "opus".into());
                let role = p.synthesizer.name.clone();
                self.add(
                    &p,
                    "synthesize",
                    &role,
                    next,
                    &model,
                    brief,
                    (None, vec![]),
                    cx,
                );
                self.schedule(cx);
            }
            Stage::Gate => {
                let gate = self.state.gate(&p.mode.block);
                self.end(End::Done { gate: Some(gate) }, cx);
            }
        }
    }

    /// One verifier per standing finding whose quote holds, on a model other than its sources'.
    fn verify(&mut self, p: &Arc<Prepared>, cx: &mut Context<Self>) {
        // A trusted run's pinned tree is read before its first verifier starts.
        if p.trust.trusted && self.before.is_none() {
            let (core, pinned, prep) = (crate::core(cx).clone(), p.pinned.clone(), p.clone());
            let before = blocking::run(cx, move || tree::state(&core.env(), &pinned));
            self.checking += 1;
            self.task(cx, async move |this, cx| {
                let before = before.await;
                this.update(cx, |p, cx| {
                    p.checking -= 1;
                    match before {
                        Ok(b) => {
                            p.before = Some(b);
                            p.verify(&prep, cx);
                        }
                        Err(e) => {
                            let reason = format!("The pinned tree cannot be read: {e}");
                            p.end(End::Failed { reason }, cx);
                        }
                    }
                })
                .ok();
            });
            return;
        }
        let (mut add, mut notes) = (vec![], vec![]);
        for f in self.state.heads().filter(|f| f.unverified.is_none()) {
            let sources = self.state.sources(&f.id);
            let (model, note) = record::verifier(&p.mode.verifiers, &sources);
            notes.extend(note);
            let near = track::beside(&p.priors, &f.finding);
            let earlier: Vec<_> = near.iter().map(|e| &e.finding).collect();
            let brief = brief::verify(&p.verifier, &p.data, f, &earlier);
            let ids = (
                Some(f.id.clone()),
                near.iter().map(|e| e.key.clone()).collect(),
            );
            add.push((format!("verify-{}", f.id), model, brief, ids));
        }
        for n in notes {
            if !self.state.notes.iter().any(|x| x == n) {
                self.state.notes.push(n.into());
            }
        }
        for (name, model, brief, ids) in add {
            self.add(p, &name, "verifier", Stage::Verify, &model, brief, ids, cx);
        }
        self.schedule(cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        p: &Arc<Prepared>,
        name: &str,
        role: &str,
        stage: Stage,
        model: &str,
        brief: String,
        ids: (Option<String>, Vec<String>),
        cx: &mut Context<Self>,
    ) {
        let (p2, n, text) = (p.clone(), name.to_string(), brief.clone());
        blocking::run(cx, move || {
            _ = p2.tmp(&n);
            _ = run::brief_file(&p2, &n, &text);
        })
        .detach();
        let now = Self::now(cx);
        self.live.push(live(
            name,
            role,
            stage,
            model,
            self.start.depth.effort(),
            p.pinned.clone(),
            brief,
            ids,
            now,
        ));
    }

    /// Verify's state check on a trusted run: a changed pinned tree drops the stage's verdicts, and
    /// the stage runs once more on a rebuilt tree; a second change fails it.
    fn check_tree(&mut self, cx: &mut Context<Self>) {
        let (Some(p), Some(before)) = (self.prepared.clone(), self.before.take()) else {
            return;
        };
        let (core, run) = (crate::core(cx).clone(), self.run.clone());
        // Held until the check is in, so no tick moves the run on meanwhile.
        self.checking += 1;
        let checked = blocking::run(cx, move || {
            let now = tree::state(&core.env(), &p.pinned)?;
            if now == before {
                return Ok(false);
            }
            run::repin(&core, &p, &run)?;
            Ok::<_, Error>(true)
        });
        self.task(cx, async move |this, cx| {
            let changed = checked.await;
            this.update(cx, |p, cx| {
                p.checking -= 1;
                p.checked(changed, cx)
            })
            .ok();
        });
    }

    /// The state check's answer: on, once more on a rebuilt tree, or "verify failed".
    fn checked(&mut self, changed: Result<bool>, cx: &mut Context<Self>) {
        if self.phase != Phase::Running {
            return;
        }
        match changed {
            Ok(false) => self.advance(cx),
            Ok(true) if self.drops == 0 => {
                self.drops += 1;
                let reason = "A verifier changed the pinned tree, so this stage's verdicts are \
                    dropped and it runs again";
                self.emit(
                    Event::Dropped {
                        reason: reason.into(),
                    },
                    cx,
                );
                self.live.retain(|l| l.stage != Stage::Verify);
                if let Some(prep) = self.prepared.clone() {
                    self.verify(&prep, cx);
                }
            }
            Ok(true) => {
                let reason = "verify failed: a verifier changed the pinned tree again".into();
                self.end(End::Failed { reason }, cx)
            }
            Err(e) => self.end(
                End::Failed {
                    reason: e.to_string(),
                },
                cx,
            ),
        }
    }

    /// Cancels each participant, closes its session and ends the run with what it had.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.scope.is_local() {
            return;
        }
        if self.phase == Phase::Preparing {
            self.cancelled.store(true, Ordering::SeqCst);
            return cx.notify();
        }
        self.end(End::Cancelled, cx);
    }

    pub(super) fn end(&mut self, end: End, cx: &mut Context<Self>) {
        if !matches!(self.phase, Phase::Running) {
            return;
        }
        self.phase = Phase::Ending;
        cx.notify();
        for i in 0..self.live.len() {
            self.close(i, cx);
        }
        let Some(p) = self.prepared.clone() else {
            return;
        };
        let (core, run) = (crate::core(cx).clone(), self.run.clone());
        let exits = std::mem::take(&mut self.exits);
        self.task(cx, async move |this, cx| {
            for exit in exits {
                let _ = exit.await;
            }
            let kept = cx
                .update(|cx| blocking::run(cx, move || run::teardown(&core, &p, &run)))
                .await;
            let drained = this
                .update(cx, |p, cx| {
                    for k in kept {
                        p.emit(k, cx);
                    }
                    p.emit(Event::RunEnded(end), cx);
                    p.wait_flushed()
                })
                .ok()
                .flatten();
            if let Some(drained) = drained {
                let _ = drained.await;
            }
            this.update(cx, |p, cx| {
                p.phase = Phase::Ended;
                p.tell(cx);
                if p.scope.is_local() {
                    crate::hooks::council_finished(
                        &p.scope.workspace,
                        &p.repo,
                        &p.run,
                        &p.title(),
                        &p.state,
                        cx,
                    );
                }
                // Dropped last, after the record's writes: it holds the untrusted root's lock.
                p.prepared = None;
                cx.notify();
            })
            .ok();
            // Outside the update: the others' scheduling reads this council.
            cx.update(|cx| {
                prune(cx);
                poke(cx, this.entity_id());
            });
        });
    }

    /// The run's summary, into each asker's inbox.
    fn tell(&self, cx: &mut Context<Self>) {
        let failed = match &self.phase {
            Phase::Failed(why) => Some(why.as_str()),
            _ => None,
        };
        let text = summary(&self.run, &self.title(), &self.state, failed, true);
        for to in &self.askers {
            crate::inbox::council(cx, to, &self.run, text.clone());
        }
    }
}

/// Threat-model lines that do not hold for this run.
fn threat_lines(p: &Prepared) -> Vec<String> {
    let mut lines = match (p.trust.trusted, cfg!(windows)) {
        (true, _) => vec![format!(
            "Trusted ({}): participants run unsandboxed in orchestrator mode",
            p.trust.why
        )],
        (false, true) => vec!["Windows without WSL: lines 2–4 and 12 do not hold".into()],
        (false, false) => vec![],
    };
    if matches!(p.subject.of, Of::Mr { .. } | Of::Issue { .. }) {
        lines.push(
            "Line 5 is a mitigation: the thread is quoted as data below the instructions, and no \
             model is proven to ignore orders in it"
                .into(),
        );
    }
    lines
}
