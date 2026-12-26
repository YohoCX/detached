//! What the agents of a mission use, read while someone looks.

use detached_core::error::Result;
use gpui::{App, Entity};

use crate::calls::{Reply, Scope, ScopeId, WorksetReply};
use crate::council::{fixes, live, owner};
use crate::resource::{self, Policy, Resource};
use crate::session::resources::{self, Load};
use crate::session::{self, Session};

/// The mission's chats, their workers, its Councils and the repairs after them.
fn agents(scope: &ScopeId, id: &str, cx: &App) -> Vec<Entity<Session>> {
    let councils = live::all_in(scope, cx).into_iter().filter(|council| {
        let council = council.read(cx);
        owner::council_mission(scope, council, cx).0 == id
    });
    let seated = councils.flat_map(|council| {
        let seats = council.read(cx).live.iter();
        seats
            .filter_map(|seat| seat.session.clone())
            .collect::<Vec<_>>()
    });
    let fixers = fixes::all_in(scope, cx).filter_map(|fix| {
        let fix = fix.read(cx);
        let session = fix.session.clone()?;
        (owner::fix_mission(scope, fix, cx).0 == id).then_some(session)
    });
    let own = session::all(cx).filter(|session| super::owned(session, scope, id, cx));
    own.chain(seated).chain(fixers).collect()
}

pub(crate) fn read(
    cx: &App,
    scope: &ScopeId,
    id: &str,
) -> impl FnOnce() -> Result<Reply> + Send + use<> {
    let mission = (scope.workspace.clone(), id.to_owned());
    let load = resources::load(cx, mission, &agents(scope, id, cx));
    move || Ok(Reply::Workset(WorksetReply::Load(load())))
}

/// Read again and again while an interest is held.
pub fn get(cx: &mut App, scope: Scope, id: &str) -> Entity<Resource<Load>> {
    let policy = Policy {
        fresh_for: None,
        poll: Some((resources::INTERVAL, |_| true)),
    };
    let (key, id) = (format!("load\0{id}"), id.to_owned());
    resource::named_for_view(cx, scope, key, policy, vec![], move |scope, cx| {
        scope.mission_load(cx, id.clone())
    })
}
