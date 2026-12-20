use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use detached_core::council::brief::{self, RebutContext};
use detached_core::council::debate::{self, Fact, SCOUT_ROLE};
use detached_core::council::mode::Stage;
use detached_core::council::record::{self, Event, Found};
use detached_core::council::run::{self, Prepared};
use gpui::Context;

use super::{Council, live};
use crate::blocking;

#[derive(Default)]
pub(super) struct Runtime {
    pub(super) rebut_round: u32,
    pub(super) scouts: HashMap<String, (String, String)>,
    pub(super) asked: HashSet<String>,
    pub(super) next_scout: usize,
}

impl Council {
    /// Spawns read-only scouts for any unanswered `SCOUT:` questions from `stage`.
    pub(super) fn spawn_scouts(
        &mut self,
        p: &Arc<Prepared>,
        stage: Stage,
        cx: &mut Context<Self>,
    ) -> bool {
        if !p.mode.debate() {
            return false;
        }
        let mut pending: Vec<(String, String, String)> = Vec::new();
        for part in self.state.participants.iter().filter(|x| {
            x.stage == stage && x.role != SCOUT_ROLE && x.status == record::Status::Done
        }) {
            let Some(note) = part.note.as_deref() else {
                continue;
            };
            for question in debate::extract_scouts(note) {
                let key = debate::normalize_question(&question);
                if key.is_empty()
                    || self.debate.asked.contains(&key)
                    || self
                        .state
                        .facts
                        .iter()
                        .any(|f| debate::normalize_question(&f.question) == key)
                {
                    continue;
                }
                self.debate.asked.insert(key);
                self.debate.next_scout += 1;
                let name = format!("scout-{}", self.debate.next_scout);
                let asked_by = match stage {
                    Stage::Rebut => debate::rebut_side(&part.name).0.to_string(),
                    _ => part.name.clone(),
                };
                pending.push((name, question, asked_by));
            }
        }
        if pending.is_empty() {
            return false;
        }
        let now = Self::now(cx);
        for (name, question, asked_by) in pending {
            let text = brief::scout(&p.scout, &p.data, &question);
            self.debate
                .scouts
                .insert(name.clone(), (question, asked_by));
            let (p2, n, brief_text) = (p.clone(), name.clone(), text.clone());
            blocking::run(cx, move || {
                _ = p2.tmp(&n);
                _ = run::brief_file(&p2, &n, &brief_text);
            })
            .detach();
            self.live.push(live(
                &name,
                SCOUT_ROLE,
                stage,
                &p.scout_model,
                "low",
                p.pinned.clone(),
                text,
                (None, vec![]),
                now,
            ));
        }
        self.schedule(cx);
        true
    }

    pub(super) fn record_scout_fact(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some((question, asked_by)) = self.debate.scouts.get(name).cloned() else {
            return;
        };
        let Some((note, model)) = self
            .state
            .participants
            .iter()
            .find(|p| p.name == name)
            .and_then(|p| Some((p.note.clone()?, p.model.clone())))
        else {
            return;
        };
        let answer = debate::cap_tokens(&note, debate::SCOUT_MAX_TOKENS);
        self.emit(
            Event::Fact(Fact {
                question,
                answer,
                asked_by,
                model,
            }),
            cx,
        );
    }

    pub(super) fn start_rebut_round(
        &mut self,
        p: &Arc<Prepared>,
        round: u32,
        cx: &mut Context<Self>,
    ) {
        self.debate.rebut_round = round;
        let sides: Vec<_> = (p.finders.iter())
            .map(|f| {
                let st = self.state.participants.iter().find(|x| x.name == f.name);
                let done = st.is_some_and(|x| x.status == record::Status::Done);
                let mine = self
                    .state
                    .findings
                    .iter()
                    .filter(|x| x.participant == f.name);
                let case = st.and_then(|x| x.note.clone());
                (
                    f,
                    done,
                    (f.name.clone(), case, mine.collect::<Vec<&Found>>()),
                )
            })
            .collect();
        let prior = if round > 1 {
            self.state.rebuttals()
        } else {
            vec![]
        };
        let add: Vec<_> = (sides.iter())
            .filter(|(_, done, _)| *done)
            .map(|(f, ..)| {
                let others: Vec<_> = (sides.iter())
                    .filter(|(o, ..)| o.name != f.name)
                    .map(|(.., out)| out.clone())
                    .collect();
                let ctx = RebutContext {
                    subject: &p.data,
                    others: &others,
                    round,
                    prior: &prior,
                    facts: &self.state.facts,
                };
                let brief = brief::rebut(&p.rebuttal, &f.role, &ctx);
                let name = debate::rebut_name(round, &f.name);
                (name, f.role.name.clone(), f.seat.model(), brief)
            })
            .collect();
        for (name, role, model, brief) in add {
            self.add(
                p,
                &name,
                &role,
                Stage::Rebut,
                &model,
                brief,
                (None, vec![]),
                cx,
            );
        }
        self.schedule(cx);
    }

    /// Starts the next rebuttal round if new objections appeared and not all sides agreed.
    pub(super) fn maybe_next_rebut_round(
        &mut self,
        p: &Arc<Prepared>,
        cx: &mut Context<Self>,
    ) -> bool {
        let round = self.debate.rebut_round;
        if round == 0 || round >= debate::MAX_REBUT_ROUNDS {
            return false;
        }
        let notes: Vec<&str> = self
            .state
            .participants
            .iter()
            .filter(|x| {
                x.stage == Stage::Rebut
                    && x.role != SCOUT_ROLE
                    && x.status == record::Status::Done
                    && debate::rebut_side(&x.name).1 == round
            })
            .filter_map(|x| x.note.as_deref())
            .collect();
        if !debate::should_continue_rebut(round, &notes) {
            return false;
        }
        self.start_rebut_round(p, round + 1, cx);
        true
    }

    pub(super) fn start_synthesize(&mut self, p: &Arc<Prepared>, cx: &mut Context<Self>) {
        let found: Vec<&Found> = self.state.heads().collect();
        let (cases, rebuttals) = (self.state.cases(), self.state.rebuttals());
        let changes = debate::mind_changes(&self.state);
        let brief = brief::synthesize(
            &p.synthesizer,
            &p.data,
            &found,
            &cases,
            &rebuttals,
            &self.state.facts,
            &changes,
        );
        let model = p.mode.synthesizer.clone().unwrap_or_else(|| "opus".into());
        let role = p.synthesizer.name.clone();
        self.add(
            p,
            "synthesize",
            &role,
            Stage::Synthesize,
            &model,
            brief,
            (None, vec![]),
            cx,
        );
        self.schedule(cx);
    }
}
