use std::collections::HashMap;

use detached_core::error::Result;
use gpui::{AnyEntity, AnyWeakEntity, App, AppContext, Entity, Global, Task};

use crate::calls::{Scope, ScopeId};

use super::{Input, On, Policy, Resource};

type Apply = fn(AnyEntity, &Input<'_>, &mut App);
type Key = (Option<ScopeId>, String);

#[derive(Default)]
struct Resources(HashMap<Key, Entry>);

struct Entry {
    entity: AnyWeakEntity,
    apply: Apply,
    _retained: Option<AnyEntity>,
}

impl Global for Resources {}

/// The resource under `key` if something has already created it; never starts a load.
pub fn find<T: Send + 'static>(cx: &App, key: &str) -> Option<Entity<Resource<T>>> {
    cx.try_global::<Resources>()?
        .0
        .get(&(None, key.into()))
        .and_then(|entry| entry.entity.upgrade()?.downcast().ok())
}

pub fn find_named<T: Send + 'static>(
    cx: &App,
    scope: &ScopeId,
    key: &str,
) -> Option<Entity<Resource<T>>> {
    cx.try_global::<Resources>()?
        .0
        .get(&(Some(scope.clone()), key.into()))
        .and_then(|entry| entry.entity.upgrade()?.downcast().ok())
}

/// The resource under `key`, made by `make` the first time.
pub fn get<T: Send + 'static>(
    cx: &mut App,
    key: String,
    make: impl FnOnce() -> Resource<T>,
) -> Entity<Resource<T>> {
    get_key(cx, (None, key), true, make)
}

/// Shares a resource while a view holds an `Interest` in it.
pub fn get_for_view<T: Send + 'static>(
    cx: &mut App,
    key: String,
    make: impl FnOnce() -> Resource<T>,
) -> Entity<Resource<T>> {
    get_key(cx, (None, key), false, make)
}

/// Shares a resource and its named call loader within the captured workspace.
pub fn named<T: Send + 'static>(
    cx: &mut App,
    scope: Scope,
    key: String,
    policy: Policy<T>,
    on: Vec<On>,
    load: impl Fn(&Scope, &App) -> Task<Result<T>> + 'static,
) -> Entity<Resource<T>> {
    let key = (Some(scope.id().clone()), key);
    get_key(cx, key, true, || scoped(scope, policy, on, load))
}

/// Shares a named loader while a view holds the resource.
pub fn named_for_view<T: Send + 'static>(
    cx: &mut App,
    scope: Scope,
    key: String,
    policy: Policy<T>,
    on: Vec<On>,
    load: impl Fn(&Scope, &App) -> Task<Result<T>> + 'static,
) -> Entity<Resource<T>> {
    let key = (Some(scope.id().clone()), key);
    get_key(cx, key, false, || scoped(scope, policy, on, load))
}

fn scoped<T: Send + 'static>(
    scope: Scope,
    policy: Policy<T>,
    on: Vec<On>,
    load: impl Fn(&Scope, &App) -> Task<Result<T>> + 'static,
) -> Resource<T> {
    let task = move |scope: Option<&Scope>, cx: &App| load(scope.expect("named scope"), cx);
    let mut resource = Resource::with_task(policy, Box::new(task));
    resource.scope = Some(scope);
    resource.on = on;
    resource
}

fn get_key<T: Send + 'static>(
    cx: &mut App,
    key: Key,
    keep: bool,
    make: impl FnOnce() -> Resource<T>,
) -> Entity<Resource<T>> {
    if let Some(entity) = cx
        .default_global::<Resources>()
        .0
        .get(&key)
        .and_then(|entry| entry.entity.upgrade())
    {
        return entity.downcast().expect("one type per key");
    }
    let e = cx.new(|_| make());
    let apply: Apply = |e, input, cx| {
        if let Ok(e) = e.downcast::<Resource<T>>() {
            e.update(cx, |r, cx| r.input(input, cx));
        }
    };
    let entity = e.clone().into_any();
    let entry = Entry {
        entity: entity.downgrade(),
        apply,
        _retained: keep.then_some(entity),
    };
    if !keep {
        let (id, key) = (e.entity_id(), key.clone());
        cx.observe_release(&e, move |_, cx| {
            let entries = &mut cx.default_global::<Resources>().0;
            if entries
                .get(&key)
                .is_some_and(|entry| entry.entity.entity_id() == id)
            {
                entries.remove(&key);
            }
        })
        .detach();
    }
    cx.default_global::<Resources>().0.insert(key, entry);
    e
}

pub(crate) fn input(cx: &mut App, input: Input<'_>) {
    let all: Vec<_> = cx.try_global::<Resources>().map_or(vec![], |r| {
        r.0.iter()
            .filter(|((scope, _), _)| match &input {
                Input::Scoped(id, _) | Input::Revoked(id) => scope.as_ref() == Some(id),
                Input::Machine(machine, _) => {
                    scope.as_ref().is_some_and(|id| &id.machine == *machine)
                }
                Input::Reconnected(route) => scope.as_ref() == Some(route.id()),
                Input::Activated => true,
                Input::Reset(On::MrRemote(_)) | Input::On(On::ChatHistory | On::Turns) => {
                    scope.as_ref().is_none_or(ScopeId::is_local)
                }
                Input::On(_) | Input::Reset(_) => scope.is_none(),
            })
            .filter_map(|(_, entry)| Some((entry.entity.upgrade()?, entry.apply)))
            .collect()
    });
    for (e, apply) in all {
        apply(e, &input, cx);
    }
    if let Input::Revoked(id) = input
        && cx.has_global::<Resources>()
    {
        cx.global_mut::<Resources>()
            .0
            .retain(|(scope, _), _| scope.as_ref() != Some(id));
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::super::Interest;
    use super::*;

    #[gpui::test]
    fn view_scoped_get_and_named_evict_when_last_interest_drops(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let policy = Policy {
            fresh_for: None,
            poll: None,
        };
        let scope = Scope::local("ws".into());
        let named_res = cx.update(|cx| {
            named_for_view(
                cx,
                scope.clone(),
                "item:1".into(),
                policy,
                vec![],
                |_, _| Task::ready(Ok(1usize)),
            )
        });
        let first = cx.update(|cx| Interest::new(named_res.clone(), cx));
        let second = cx.update(|cx| Interest::new(named_res.clone(), cx));
        let weak_named = named_res.downgrade();
        drop(named_res);
        assert!(cx.read(|cx| find_named::<usize>(cx, scope.id(), "item:1").is_some()));
        drop(first);
        cx.update(|_| {});
        assert!(weak_named.upgrade().is_some());
        assert!(cx.read(|cx| find_named::<usize>(cx, scope.id(), "item:1").is_some()));
        drop(second);
        cx.update(|_| {});
        assert!(weak_named.upgrade().is_none());
        assert!(cx.read(|cx| find_named::<usize>(cx, scope.id(), "item:1").is_none()));

        let unscoped = cx.update(|cx| {
            get_for_view(cx, "docs:repo".into(), || {
                Resource::from_task(
                    Policy {
                        fresh_for: None,
                        poll: None,
                    },
                    |_| Task::ready(Ok(2usize)),
                )
            })
        });
        let held = cx.update(|cx| Interest::new(unscoped.clone(), cx));
        let weak_unscoped = unscoped.downgrade();
        drop(unscoped);
        assert!(cx.read(|cx| find::<usize>(cx, "docs:repo").is_some()));
        drop(held);
        cx.update(|_| {});
        assert!(weak_unscoped.upgrade().is_none());
        assert!(cx.read(|cx| find::<usize>(cx, "docs:repo").is_none()));
    }

    #[gpui::test]
    fn revoking_a_scope_drops_its_retained_resources(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let remote = Scope::local("remote-ws".into());
        let local = Scope::local("local-ws".into());
        let make = |scope: Scope, cx: &mut App| {
            named(
                cx,
                scope,
                "retained".into(),
                Policy {
                    fresh_for: None,
                    poll: None,
                },
                vec![],
                |_, _| Task::ready(Ok(1usize)),
            )
        };
        let remote_res = cx.update(|cx| make(remote.clone(), cx));
        let local_res = cx.update(|cx| make(local.clone(), cx));
        let weak = remote_res.downgrade();
        drop(remote_res);
        assert!(cx.read(|cx| find_named::<usize>(cx, remote.id(), "retained").is_some()));
        cx.update(|cx| input(cx, Input::Revoked(remote.id())));
        assert!(weak.upgrade().is_none());
        assert!(cx.read(|cx| find_named::<usize>(cx, remote.id(), "retained").is_none()));
        assert_eq!(
            cx.read(|cx| find_named::<usize>(cx, local.id(), "retained")),
            Some(local_res)
        );
    }
}
