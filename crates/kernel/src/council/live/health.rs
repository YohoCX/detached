use std::time::Duration;

use detached_core::adapters::Provider;
use detached_core::backend::{self, Probe};
use detached_core::council::debate::{SCOUT_ROLE, rebut_side};
use detached_core::council::mode::{self, Stage};
use detached_core::council::record::{self, End, Event};
use detached_core::utc::span;
use gpui::{Context, Entity};

use super::participant::in_tool;
use super::reach::{offline_since, probe_providers};
use super::{Council, Councils, Live, Phase, Status, TICK, limits};
use crate::session::{self, Session};
use crate::{blocking, clock};

const REPROBE: Duration = Duration::from_secs(30);
const ATTEMPTS: u32 = 3;
/// Back-off after a rate limit with no reset time, then the owner is asked.
const BACKOFF: [u64; 3] = [5 * 60, 15 * 60, 30 * 60];

impl Council {
    /// A failed attempt: retried unless the network is down, degraded after the third.
    pub(super) fn fail(&mut self, name: &str, cause: String, cx: &mut Context<Self>) {
        let Some(i) = self.find(name) else { return };
        if self.live[i].status != Status::Running {
            return;
        }
        self.close(i, cx);
        self.live[i].status = Status::Retrying;
        cx.notify();
        if self.sandboxed && cause.contains("sandbox") {
            self.reprobe(cx);
        }
        let (provider, _) = mode::provider(&self.live[i].model);
        let reach = cx.global::<Councils>().reach.clone();
        let up = blocking::run(cx, move || reach(provider));
        let name = name.to_string();
        self.task(cx, async move |this, cx| {
            let up = up.await;
            this.update(cx, |p, cx| p.failed(&name, provider, cause, up, cx))
                .ok();
        });
    }

    fn failed(
        &mut self,
        name: &str,
        provider: &'static Provider,
        cause: String,
        up: bool,
        cx: &mut Context<Self>,
    ) {
        if self.phase != Phase::Running {
            return;
        }
        let Some(i) = self.find(name) else { return };
        if !up {
            self.live[i].status = Status::Queued;
            if !self.offline_providers.iter().any(|p| p.id == provider.id) {
                self.offline_providers.push(provider);
            }
            cx.notify();
            if self.offline.is_none() {
                self.offline = Some(record::now());
                self.probed = Self::now(cx);
                if self.state.paused.is_none() {
                    self.offline_paused = true;
                    self.emit(
                        Event::Paused {
                            reason: offline_since(record::now()),
                        },
                        cx,
                    );
                }
            }
            return;
        }
        let l = &mut self.live[i];
        l.retry_cause = Some(cause.clone());
        if l.attempt >= ATTEMPTS {
            l.status = Status::Degraded;
            self.emit(
                Event::Degraded {
                    participant: name.into(),
                    cause,
                },
                cx,
            );
        } else {
            (l.attempt, l.status) = (l.attempt + 1, Status::Queued);
            let attempt = l.attempt;
            self.emit(
                Event::Attempt {
                    participant: name.into(),
                    attempt,
                    cause,
                },
                cx,
            );
        }
        self.schedule(cx);
    }

    /// Runs the probe again after a sandboxed session failed on its sandbox: verifiers fall back to
    /// the state check, an untrusted run cannot go on.
    fn reprobe(&mut self, cx: &mut Context<Self>) {
        let core = crate::core(cx).clone();
        let probe = blocking::run(cx, move || backend::direct().reprobe(&core, None));
        self.task(cx, async move |this, cx| {
            let probe = probe.await;
            this.update(cx, |p, cx| {
                if p.phase != Phase::Running {
                    return;
                }
                match probe {
                    Ok(Probe::Passed) => {}
                    _ if p.prepared.as_ref().is_some_and(|p| p.trust.trusted) => {
                        p.sandboxed = false;
                        p.emit(
                            Event::Note {
                                text: "The sandbox failed: verifiers go on without it, under the \
                                    state check"
                                    .into(),
                            },
                            cx,
                        );
                    }
                    _ => p.end(
                        End::Failed {
                            reason: "The sandbox failed, so the read-only run stopped".into(),
                        },
                        cx,
                    ),
                }
            })
            .ok();
        });
    }

    pub(super) fn pause(&mut self, reason: String, cx: &mut Context<Self>) {
        if self.state.paused.as_deref() != Some(reason.as_str()) {
            self.emit(
                Event::Paused {
                    reason: reason.clone(),
                },
                cx,
            );
        }
        if self.until.is_none() && self.offline.is_none() && !self.told_paused {
            self.told_paused = true;
            self.pauses += 1;
            let text = format!(
                "Council {} ({}) paused: {reason}. It goes on once the owner presses Go on.",
                self.run,
                self.title()
            );
            let id = format!("council:{}:paused:{}", self.run, self.pauses);
            for to in &self.askers {
                crate::inbox::council_msg(cx, to, id.clone(), text.clone());
            }
        }
    }

    /// Goes on after a pause: idle participants get their prompt again.
    pub fn resume(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.scope.is_local()
            || self.phase != Phase::Running
            || self.state.paused.is_none()
            || self.offline.is_some()
        {
            return false;
        }
        self.until = None;
        self.offline_paused = false;
        self.told_paused = false;
        self.emit(Event::Resumed, cx);
        let now = Self::now(cx);
        for l in &mut self.live {
            if l.status == Status::Running && !l.prompted {
                l.last = now;
            }
        }
        let idle: Vec<(String, Entity<Session>)> = (self.live.iter())
            .filter(|l| l.status == Status::Running)
            .filter_map(|l| Some((l.name.clone(), l.session.clone()?)))
            .collect();
        let mut room = session::room(cx);
        for (name, s) in idle {
            if s.read(cx).state == session::State::Idle {
                if room == 0 {
                    if let Some(i) = self.find(&name) {
                        self.close(i, cx);
                        self.live[i].status = Status::Queued;
                    }
                    continue;
                }
                room -= 1;
            }
            self.watch(&name, s, cx);
        }
        self.schedule(cx);
        true
    }

    pub(super) fn back_off(&mut self, resets: Option<u64>, cx: &mut Context<Self>) {
        let held = self.state.paused.is_some() && self.until.is_none();
        if held || self.phase != Phase::Running {
            return;
        }
        let now = clock::now(cx);
        if let Some(at) = resets.filter(|at| *at > now) {
            self.wait_until(at.max(self.until.unwrap_or(0)), cx);
            return self.pause("Rate limited: waiting for the reset".into(), cx);
        }
        // Concurrent 429s share the active back-off window instead of stepping it multiple times.
        if self.until.is_some() {
            return;
        }
        let Some(secs) = BACKOFF.get(self.backoffs) else {
            self.until = None;
            return self.pause("Still rate limited after three waits".into(), cx);
        };
        self.backoffs += 1;
        self.wait_until(now + secs * 1000, cx);
        self.pause(
            format!("Rate limited: backing off {}", span(*secs as i64)),
            cx,
        );
    }

    fn wait_until(&mut self, at: u64, cx: &mut Context<Self>) {
        self.until = Some(at);
        self.task(cx, async move |this, cx| {
            clock::until(at, cx).await;
            this.update(cx, |p, cx| {
                if p.until == Some(at) {
                    p.resume(cx);
                }
            })
            .ok();
        });
    }

    /// Whether `l` can still be retried in the active stage and rebuttal round.
    pub fn can_retry(&self, l: &Live) -> bool {
        if self.phase != Phase::Running || l.status != Status::Degraded {
            return false;
        }
        if self.live.last().is_none_or(|last| last.stage != l.stage) {
            return false;
        }
        if l.stage != Stage::Rebut || l.role == SCOUT_ROLE {
            return true;
        }
        let round = self
            .live
            .iter()
            .filter(|x| x.stage == Stage::Rebut && x.role != SCOUT_ROLE)
            .map(|x| rebut_side(&x.name).1)
            .max()
            .unwrap_or(1);
        rebut_side(&l.name).1 == round
    }

    /// Retries a degraded participant while its stage and rebuttal round run.
    pub fn retry(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        if !self.scope.is_local() {
            return false;
        }
        let Some(i) = self
            .live
            .iter()
            .position(|l| l.name == name && self.can_retry(l))
        else {
            return false;
        };
        (self.live[i].status, self.live[i].attempt) = (Status::Queued, 1);
        cx.notify();
        self.schedule(cx);
        true
    }

    pub(super) fn tick(&mut self, cx: &mut Context<Self>) -> bool {
        if matches!(self.phase, Phase::Ended | Phase::Failed(_)) {
            return false;
        }
        let now = Self::now(cx);
        let limits = limits(cx);
        let (stall, tool) = (
            Duration::from_secs(limits.stall),
            Duration::from_secs(limits.tool),
        );
        // A wall-clock gap longer than a stall is a sleep: the clocks start again.
        let wall = clock::now(cx);
        let gap = stall.saturating_add(TICK).as_millis() as u64;
        if wall.saturating_sub(self.walled) > gap {
            self.live.iter_mut().for_each(|l| l.last = now);
            cx.notify();
        }
        self.walled = wall;
        if self.offline.is_some() && now.saturating_duration_since(self.probed) >= REPROBE {
            self.probed = now;
            let providers = probe_providers(&self.offline_providers, &self.live);
            let reach = cx.global::<Councils>().reach.clone();
            let up = blocking::run(cx, move || providers.iter().all(|p| reach(p)));
            self.task(cx, async move |this, cx| {
                if up.await {
                    this.update(cx, |p, cx| {
                        if p.phase != Phase::Running || p.offline.take().is_none() {
                            return;
                        }
                        p.offline_providers.clear();
                        let own = std::mem::take(&mut p.offline_paused);
                        let expired = p.until.is_some_and(|at| at <= clock::now(cx));
                        if own || expired {
                            p.resume(cx);
                        } else {
                            cx.notify();
                        }
                    })
                    .ok();
                }
            });
        }
        let paused = self.state.paused.is_some();
        let stalled: Vec<(String, Duration)> = (self.live.iter())
            .filter(|l| l.status == Status::Running && !paused)
            .filter_map(|l| {
                let s = l.session.as_ref()?.read(cx);
                let waiting = match s.state {
                    session::State::Running => l.prompted,
                    session::State::Starting => true,
                    session::State::Idle => !l.prompted,
                    session::State::Ended(_) => false,
                };
                let limit = if l.prompted && in_tool(&s.items) {
                    tool
                } else {
                    stall
                };
                let quiet = now.saturating_duration_since(l.last);
                (waiting && quiet > limit).then(|| (l.name.clone(), quiet))
            })
            .collect();
        for (name, quiet) in stalled {
            self.fail(
                &name,
                format!("Stalled: no update for {}", span(quiet.as_secs() as i64)),
                cx,
            );
        }
        self.schedule(cx);
        true
    }
}
