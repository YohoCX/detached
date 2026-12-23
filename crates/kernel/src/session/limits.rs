use std::time::Duration;

use detached_core::adapters::{self, Provider};
use detached_core::backend::{Cause, Failure};
use detached_core::chat_settings::Preset;
use detached_core::limits::{self, Snapshot};
use gpui::{App, Entity, Task};

use super::Session;
use crate::calls::{Call, Reply, Scope, ScopeId, invalid};
use crate::resource::{self, On, Policy, Resource};
use crate::settings::Settings;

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
    let now = detached_core::council::record::now().max(0) as u64;
    if let Some(Cause::RateLimited { resets }) = failure.cause {
        return Task::ready((resets > now).then_some(resets));
    }
    let (core, provider, account) = (
        crate::core(cx).clone(),
        s.spec.provider.id,
        s.account.clone(),
    );
    let metrics = s.turn_metrics().or(s.last_run().map(|run| &run.metrics));
    let model = metrics.and_then(|m| m.model.as_deref());
    let model = model.or(s.option("model")).map(String::from);
    crate::blocking::run(cx, move || {
        let (saved, preset) = (
            Snapshot::load(&core).ok()?,
            Preset::read(&core.get_settings()),
        );
        let model = preset.resolve(provider, model.as_deref());
        limits::reset(saved.windows(provider, account.as_ref()), model, now)
    })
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
