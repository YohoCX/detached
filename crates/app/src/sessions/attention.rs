use detached_core::sessions::MAIN;
use gpui_kit::{App, Entity};
use kernel::calls::ScopeId;
use kernel::session::plan_loop::{self, StepState, StepView};
use kernel::workspace::Workspace;

use crate::chat;

pub(crate) enum Attention {
    Failed(Entity<chat::Chat>),
    Plan(Box<StepView>),
}

pub(crate) struct MissionAttention {
    pub scope: ScopeId,
    pub session: String,
    pub item: Attention,
}

pub(crate) fn pending(cx: &App) -> Vec<MissionAttention> {
    let w = Workspace::get(cx);
    let mut scopes: Vec<_> = kernel::settings::Settings::get(cx)
        .workspaces
        .iter()
        .map(|ws| ScopeId::local(ws.id.clone()))
        .collect();
    scopes.push(w.scope().id().clone());
    scopes.extend(
        kernel::remote::Remote::all(cx)
            .iter()
            .map(|r| r.read(cx).scope().id().clone()),
    );
    let mut seen = std::collections::HashSet::new();
    let mut rows = Vec::new();
    for scope in scopes.into_iter().filter(|id| seen.insert(id.clone())) {
        for c in kernel::chat::all(&scope, cx) {
            let chat = c.read(cx);
            if chat.state(cx) == chat::State::Failed {
                rows.push(MissionAttention {
                    scope: scope.clone(),
                    session: chat.owner().map_or(MAIN, |(_, id)| id).into(),
                    item: Attention::Failed(c.clone()),
                });
            }
        }
        for p in plan_loop::plans(&scope, cx)
            .filter(|p| matches!(p.state, StepState::Paused(_) | StepState::Sleeping(_)))
        {
            rows.push(MissionAttention {
                scope: scope.clone(),
                session: p.workset.clone(),
                item: Attention::Plan(Box::new(p.clone())),
            });
        }
    }
    rows.sort_by_cached_key(|r| {
        (
            r.scope.ui_key("", &[&r.session]),
            matches!(&r.item, Attention::Failed(_)),
            match &r.item {
                Attention::Failed(c) => c.read(cx).id().to_owned(),
                Attention::Plan(p) => p.step.plan.clone(),
            },
        )
    });
    rows
}

pub(crate) fn mission_name(scope: &ScopeId, id: &str, cx: &App) -> String {
    let workspace = kernel::settings::Settings::in_scope(cx, scope)
        .and_then(|s| s.workspaces.iter().find(|w| w.id == scope.workspace))
        .map_or("Workspace", |w| w.name.as_str());
    let name = Workspace::get(cx)
        .sessions_in(scope)
        .iter()
        .find(|s| s.id == id)
        .map_or(
            if id == MAIN {
                "Main checkouts"
            } else {
                "Session"
            },
            |s| s.name.as_str(),
        );
    if !scope.is_local() {
        return format!(
            "{} › {workspace} › {name}",
            crate::waiting::machine_name(Some(scope), cx)
        );
    }
    format!("{workspace} › {name}")
}

impl MissionAttention {
    pub fn key(&self, cx: &App) -> String {
        match &self.item {
            Attention::Failed(c) => self.scope.ui_key("needs.failed", &[c.read(cx).id()]),
            Attention::Plan(p) => self.scope.ui_key("room.plan", &[&p.step.plan]),
        }
    }
}
