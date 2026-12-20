use std::time::Duration;

use detached_core::adapters::Provider;
use detached_core::backend::{self, Probe};
use detached_core::council::mode;
use detached_core::council::record::{self, End, Event};
use gpui::{Context, Entity};

use super::participant::in_tool;
use super::reach::{offline_since, probe_providers};
use super::{Council, Councils, Phase, Status, TICK, limits};
use crate::blocking;
use crate::session::{self, Session};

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
                self.emit(
                    Event::Paused {
                        reason: offline_since(record::now()),
                    },
                    cx,
                );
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
            this.update(cx, |p, cx| match probe {
                Ok(Probe::Passed) => {}
                _ if p.prepared.as_ref().is_some_and(|p| p.trust.trusted) => {
                    p.sandboxed = false;
                    p.state.notes.push(
                        "The sandbox failed: verifiers go on without it, under the state check"
                            .into(),
                    );
                    cx.notify();
                }
                _ => p.end(
                    End::Failed {
                        reason: "The sandbox failed, so the untrusted run stopped".into(),
                    },
                    cx,
                ),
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
                "Council {} ({}) paused: {reason}. The owner must resume it in Council.",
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
    pub fn resume(&mut self, cx: &mut Context<Self>) {
        if !self.scope.is_local()
            || self.phase != Phase::Running
            || self.state.paused.is_none()
            || self.offline.is_some()
        {
            return;
        }
        self.until = None;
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
        for (name, s) in idle {
            self.watch(&name, s, cx);
        }
        self.schedule(cx);
    }

    pub(super) fn back_off(&mut self, resets: Option<u64>, cx: &mut Context<Self>) {
        if self.state.paused.is_some() && self.until.is_none() {
            return;
        }
        let now = Self::now(cx);
        let wall = (cx.global::<Councils>().wall)();
        if let Some((mono, at)) = resets
            .and_then(|at| i64::try_from(at).ok())
            .and_then(|at| at.checked_sub(wall).filter(|&ms| ms > 0).map(|ms| (ms, at)))
            .and_then(|(ms, at)| Some((now.checked_add(Duration::from_millis(ms as u64))?, at)))
        {
            self.until = Some(
                self.until
                    .map_or((mono, at), |(m, w)| (m.max(mono), w.max(at))),
            );
            return self.pause("Rate limited: waiting for the reset".into(), cx);
        }
        // Concurrent 429s share the active back-off window instead of stepping it multiple times.
        if self.until.is_some() {
            return;
        }
        let Some(secs) = BACKOFF.get(self.backoffs) else {
            self.until = None;
            return self.pause(
                "Rate limited after three back-offs: resume when you want it to go on".into(),
                cx,
            );
        };
        self.backoffs += 1;
        let mono = now + Duration::from_secs(*secs);
        let at = wall.saturating_add(i64::try_from(secs.saturating_mul(1000)).unwrap_or(i64::MAX));
        self.until = Some((mono, at));
        self.pause(
            format!("Rate limited: backing off {} minutes", secs / 60),
            cx,
        );
    }

    /// Retries a degraded participant while its stage runs.
    pub fn retry(&mut self, name: &str, cx: &mut Context<Self>) {
        if !self.scope.is_local() {
            return;
        }
        let stage = self.stage();
        if let Some(l) = self
            .live
            .iter_mut()
            .find(|l| l.name == name && l.status == Status::Degraded && l.stage == stage)
        {
            (l.status, l.attempt) = (Status::Queued, 1);
            cx.notify();
            self.schedule(cx);
        }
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
        let wall = (cx.global::<Councils>().wall)();
        let gap = i64::try_from(stall.saturating_add(TICK).as_millis()).unwrap_or(i64::MAX);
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
                        if p.offline.take().is_some() {
                            p.offline_providers.clear();
                            p.resume(cx);
                        }
                    })
                    .ok();
                }
            });
        }
        if self
            .until
            .is_some_and(|(mono, at)| now >= mono || wall >= at)
        {
            self.resume(cx);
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
                format!("Stalled: no update for {}", clock(quiet)),
                cx,
            );
        }
        self.schedule(cx);
        true
    }
}

fn clock(d: Duration) -> String {
    format!("{}:{:02}", d.as_secs() / 60, d.as_secs() % 60)
}
