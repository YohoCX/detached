use std::time::Duration;

use detached_core::adapters::{self, Provider};
use detached_core::backend::{Cause, Failure, Limit};
use detached_core::chat_settings::Preset;
use detached_core::limits::{self, Snapshot};
use detached_core::logger::Level;
use gpui::{App, Context, Entity, Task};

use super::{End, Session, State, Wake};
use crate::calls::{Call, Reply, Scope, ScopeId, invalid};
use crate::resource::{self, On, Policy, Resource};
use crate::settings::Settings;
use crate::{blocking, clock};

pub fn get(cx: &mut App, scope: Scope) -> Entity<Resource<Snapshot>> {
    resource::named_for_view(
        cx,
        scope,
        "limits".into(),
        Policy {
            fresh_for: Some(Duration::from_secs(60)),
            poll: Some((Duration::from_secs(60), |_| true)),
        },
        vec![On::Limits],
        |scope, cx| {
            scope.query(cx, Call::ReadLimits, |reply| match reply {
                Reply::Limits(snapshot) => Ok(snapshot),
                _ => Err(invalid()),
            })
        },
    )
}

pub fn supported(provider: &Provider, scope: &ScopeId, cx: &App) -> bool {
    let config: adapters::Config = Settings::in_scope(cx, scope)
        .and_then(|settings| settings.block(adapters::BLOCK))
        .unwrap_or_default();
    config.shows(provider)
        && super::backend(config.backend(provider))
            .caps_for(provider)
            .limits
}

/// Whether a turn failed on a rate or usage limit.
pub(crate) fn limited(failure: &Failure) -> bool {
    matches!(
        failure.cause,
        Some(Cause::UsageLimitExceeded | Cause::OutOfExtraUsage | Cause::RateLimited { .. })
    ) || detached_core::backend::quota_limited(&failure.text)
}

/// When the limit that failed the last turn of `s` resets: as reported, else by the saved windows.
pub(crate) fn reset_after(s: &Session, failure: &Failure, cx: &App) -> Task<Option<u64>> {
    if let Some(Cause::RateLimited { resets }) = failure.cause {
        return Task::ready((resets > clock::now(cx)).then_some(resets));
    }
    let metrics = s.turn_metrics().or(s.last_run().map(|run| &run.metrics));
    let model = metrics.and_then(|m| m.model.as_deref());
    let model = model.or(s.option("model")).map(String::from);
    saved(s, model, limits::reset, cx)
}

/// What the saved windows of the account of `s` say about `model`.
fn saved<R: Send + 'static>(
    s: &Session,
    model: Option<String>,
    ask: fn(&[Limit], Option<&str>, u64) -> Option<R>,
    cx: &App,
) -> Task<Option<R>> {
    let (core, provider, account) = (
        crate::core(cx).clone(),
        s.spec.provider.id,
        s.account.clone(),
    );
    let now = clock::now(cx);
    blocking::run(cx, move || {
        let (saved, preset) = (
            Snapshot::load(&core).ok()?,
            Preset::read(&core.get_settings()),
        );
        let model = preset.resolve(provider, model.as_deref());
        // A conversation that does not run knows no account.
        let windows = match &account {
            Some(_) => saved.windows(provider, account.as_ref()),
            None => saved.current(provider),
        };
        ask(windows, model, now)
    })
}

impl Session {
    /// When the limit that stopped its last turn resets, in ms since the epoch.
    pub fn limited_until(&self) -> Option<u64> {
        self.out_until.or(self.resume_at)
    }

    /// An older host tells only of the waits, and knows no `try_now`.
    pub fn can_try_now(&self) -> bool {
        self.out_until.is_some()
    }

    pub fn waits_for_reset(&self) -> bool {
        self.resume_at.is_some()
    }

    /// Says until `at` that the limit is out, in every way of working.
    pub(crate) fn limit_out(&mut self, at: u64, cx: &mut Context<Self>) {
        self.out_until = Some(at);
        let reset = limits::reset_time(at);
        self.tell(Level::Warn, &format!("its limit is out until {reset}"));
        self.task(cx, async move |this, cx| {
            clock::until(at, cx).await;
            this.update(cx, |s, cx| {
                s.out_until.take_if(|until| *until == at);
                cx.notify();
            })
            .ok();
        });
    }

    /// Goes on with the turn that a limit or a failure stopped.
    pub fn try_now(&mut self, cx: &mut Context<Self>) {
        let waits = self.limited_until().is_some() || self.retry_at.is_some();
        if self.is_mirror() || !waits {
            return;
        }
        let wake = self.waits_for_reset() && self.resume_wakes
            || self.retry_at.is_some_and(|retry| retry.wake);
        match self.state {
            State::Idle => {
                self.forget_waits();
                self.take_up(wake, cx);
            }
            State::Ended(_) => {
                self.forget_waits();
                if wake {
                    self.wake_due.get_or_insert(Wake::Message);
                }
                (self.resume, self.restart_at) = (!wake, Some(cx.background_executor().now()));
                cx.notify();
            }
            State::Starting => {
                self.forget_waits();
                if wake {
                    self.wake_due.get_or_insert(Wake::Message);
                }
                self.resume = !wake;
                cx.notify();
            }
            State::Running => {}
        }
    }

    /// Whether it waits for the reset is up to the way of working.
    pub(crate) fn way_changed(&mut self, cx: &mut Context<Self>) {
        let waits = self.waits_for_reset();
        if self.unattended() {
            if let Some(at) = self.out_until.filter(|_| !waits && self.can_wait()) {
                self.wait_for_reset(at, false, cx);
            }
        } else {
            if waits {
                self.resume_at = None;
                self.resume_wakes = false;
                self.return_queue();
            }
            if self.restart_at_ms.take().is_some() {
                self.restart_at = None;
                self.resume = false;
            }
        }
        cx.notify();
    }

    /// Whether a wait that ends brings its agent back.
    pub(super) fn can_wait(&self) -> bool {
        match self.state {
            State::Idle | State::Ended(End::Hibernated) => true,
            State::Ended(_) => self.is_passive(),
            _ => false,
        }
    }

    /// With a model that no full limit counts, what the limit held goes on.
    pub(crate) fn model_picked(&mut self, model: &str, cx: &mut Context<Self>) {
        self._model_check = None;
        let Some(at) = self.limited_until() else {
            return;
        };
        let free = saved(
            self,
            Some(model.into()),
            |windows, model, now| (!limits::used_up(windows, model, now)).then_some(()),
            cx,
        );
        self._model_check = Some(crate::spawn_entity(cx, async move |this, cx| {
            if free.await.is_none() {
                return;
            }
            this.update(cx, |s, cx| {
                if s.limited_until() != Some(at) {
                    return;
                }
                match s.waits_for_reset() {
                    true => s.try_now(cx),
                    false => s.out_until = None,
                }
                cx.notify();
            })
            .ok();
        }));
    }
}

#[cfg(test)]
mod tests {
    use detached_core::adapters::CLAUDE;
    use detached_core::backend::Limit;
    use detached_core::limits;
    use gpui::TestAppContext;

    use super::*;
    use crate::remote::{LinkState, Remote};
    use crate::resource::Interest;
    use crate::{boot, wait_until};

    #[gpui::test]
    fn host_limits_reload_without_an_open_chat(cx: &mut TestAppContext) {
        let _client = boot(cx);
        let mut host = cx.new_app();
        let _host = boot(&mut host);
        let record = |core: &detached_core::state::AppState, used, read_at| {
            limits::record(
                core,
                CLAUDE.id,
                None,
                &[Limit {
                    name: "Week".into(),
                    used,
                    read_at,
                    resets: None,
                    of: vec![],
                    disabled: false,
                }],
            )
            .unwrap();
        };
        cx.read(|cx| record(crate::core(cx), 10., 1));
        host.read(|cx| record(crate::core(cx), 40., 1));
        let remote = host.read(|server| {
            cx.update(|cx| Remote::loopback("home".into(), String::new(), server, cx))
        });
        wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
        let (local, remote_quota) = cx.update(|cx| {
            let scope = remote.read(cx).scope().clone();
            let local = Interest::new(get(cx, Scope::local(String::new())), cx);
            (local, Interest::new(get(cx, scope), cx))
        });
        let read = |quota: &Interest<Snapshot>, cx: &App| {
            Some(
                quota
                    .read(cx)
                    .value
                    .as_ref()?
                    .current(CLAUDE.id)
                    .first()?
                    .used,
            )
        };
        wait_until(cx, |cx| {
            read(&local, cx) == Some(10.) && read(&remote_quota, cx) == Some(40.)
        });
        host.update(|cx| {
            record(crate::core(cx), 45., 2);
            crate::invalidate::limits_changed(cx);
        });
        wait_until(cx, |cx| read(&remote_quota, cx) == Some(45.));
        cx.read(|cx| assert_eq!(read(&local, cx), Some(10.)));
    }

    #[gpui::test]
    fn antigravity_supports_limits_while_codex_acp_stays_unsupported(cx: &mut TestAppContext) {
        use detached_core::adapters::{ANTIGRAVITY, BLOCK, CODEX, Config};
        let _boot = boot(cx);
        let scope = ScopeId::local(String::new());
        let task = cx.update(|cx| {
            let core = crate::core(cx).clone();
            crate::blocking::run(cx, move || {
                core.set_block(
                    BLOCK,
                    Config {
                        codex: true,
                        codex_acp: true,
                        antigravity: true,
                        ..Config::default()
                    },
                )
                .unwrap();
            })
        });
        cx.executor().allow_parking();
        cx.foreground_executor().block_test(task);
        wait_until(cx, |cx| supported(&ANTIGRAVITY, &scope, cx));
        cx.read(|cx| {
            assert!(supported(&ANTIGRAVITY, &scope, cx));
            assert!(!supported(&CODEX, &scope, cx));
            assert!(limited(&Failure {
                text: "RESOURCE_EXHAUSTED: try later".into(),
                cause: None,
            }));
            assert!(limited(&Failure {
                text: "Quota exceeded for model".into(),
                cause: None,
            }));
            assert!(limited(&Failure {
                text: "error: quota_exceeded".into(),
                cause: None,
            }));
            assert!(!limited(&Failure {
                text: "529 API Error: Overloaded".into(),
                cause: Some(Cause::Transient),
            }));
            assert!(limited(&Failure {
                text: "limit".into(),
                cause: Some(Cause::UsageLimitExceeded),
            }));
        });
    }
}
