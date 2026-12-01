use std::time::Duration;

use detached_core::adapters::{self, Provider};
use detached_core::limits::Snapshot;
use gpui::{App, Entity};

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
    config.shows(provider) && super::backend(config.backend(provider)).caps().limits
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
}
