use detached_core::sessions::MAIN;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div,
};
use kernel::calls::{ChatAction, ScopeId};
use kernel::session::plan_loop::{self, StepState, StepView};
use kernel::workspace::Workspace;

use crate::{chat, util};
use ui::key_hints::HintClick;
use ui::{self, space, text};

enum Attention {
    Failed(Entity<chat::Chat>),
    Plan(Box<StepView>),
}

pub(crate) struct MissionAttention {
    pub scope: ScopeId,
    pub session: String,
    item: Attention,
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

    pub fn label(&self) -> (&'static str, ui::Signal) {
        match &self.item {
            Attention::Failed(_) => ("Chat failed", ui::Signal::Fail),
            Attention::Plan(_) => ("Mission attention", ui::Signal::Wait),
        }
    }

    pub fn row(&self, cx: &App) -> AnyElement {
        match &self.item {
            Attention::Plan(p) => plan_row(&self.scope, p, cx),
            Attention::Failed(entity) => failed_row(entity, cx),
        }
    }
}

pub(super) fn failed_row(entity: &Entity<chat::Chat>, cx: &App) -> AnyElement {
    let chat = entity.read(cx);
    let id = chat.scope().ui_key("needs.failed", &[chat.id()]);
    let title = format!(
        "Chat failed · {}",
        chat.topic(cx)
            .map_or_else(|| chat::chat_place(chat, cx), util::first_line)
    );
    let tip = title.clone();
    let open = entity.clone();
    let restart = entity.clone();
    ui::card(div(), cx)
        .id(SharedString::from(id.clone()))
        .test_support()
        .aria_label(title.clone())
        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
        .flex()
        .min_w_0()
        .overflow_hidden()
        .items_center()
        .gap(space::SM)
        .p(space::MD)
        .text_size(text::small())
        .child(div().flex_1().min_w_0().truncate().child(title))
        .child(
            ui::quiet_button(SharedString::from(format!("{id}.open")), "Open chat", cx)
                .test_support()
                .on_hint_click(move |_, w, cx| {
                    crate::shell::close_overlay(w, cx);
                    chat::show_chat(&open, cx);
                }),
        )
        .children(
            chat.current()
                .filter(|_| chat.can_restart(cx) && chat::connected(chat, cx))
                .map(|s| {
                    let entry = s.read(cx).entry_id().to_owned();
                    ui::quiet_button(SharedString::from(format!("{id}.restart")), "Restart", cx)
                        .test_support()
                        .on_hint_click(move |_, _, cx| {
                            chat::command(
                                &restart,
                                ChatAction::Restart {
                                    entry: entry.clone(),
                                },
                                cx,
                            )
                        })
                }),
        )
        .into_any_element()
}

fn plan_status(state: &StepState, now: i64) -> String {
    match state {
        StepState::Ready => "Queued".into(),
        StepState::Working => "Working".into(),
        StepState::Checking => "Checking".into(),
        StepState::Paused(reason) => format!("Paused · {reason}"),
        StepState::Sleeping(at) => {
            let reset = (at / 1000) as i64;
            let remaining = reset - now;
            if remaining <= 0 {
                "Quota reset due".into()
            } else {
                format!(
                    "Quota resets in {} · {}",
                    util::span(remaining),
                    util::when(reset)
                )
            }
        }
        StepState::Settled(_) => "Recorded".into(),
        StepState::Stopping => "Stopping".into(),
    }
}

pub(crate) fn plan_row(scope: &ScopeId, plan: &StepView, cx: &App) -> AnyElement {
    let id = scope.ui_key("room.plan", &[&plan.step.plan]);
    let item = util::short_text_paths(&plan.step.item, Some(&plan.repo), Some(64));
    let status = util::short_text_paths(
        &plan_status(&plan.state, util::now()),
        Some(&plan.repo),
        Some(64),
    );
    let label = format!(
        "Step {} of {} · {item} · {status}",
        plan.step.index, plan.total
    );
    let conductor = kernel::chat::all(scope, cx).find(|c| {
        let c = c.read(cx);
        c.owned_by(&scope.workspace, &plan.workset) && c.shows(&plan.conductor, cx)
    });
    let saved = if conductor.is_none() && Workspace::get(cx).scope().id() == scope {
        chat::chats_of(scope, &plan.workset, cx)
            .into_iter()
            .find(|row| row.key(cx) == plan.conductor)
    } else {
        None
    };
    let open = conductor.cloned();
    let open_button = ui::quiet_button(
        SharedString::from(format!("{id}.open")),
        "Open conductor",
        cx,
    )
    .test_support()
    .on_hint_click(move |_, window, cx| {
        crate::shell::close_overlay(window, cx);
        if let Some(chat) = &open {
            chat::show_chat(chat, cx);
        } else if let Some(row) = &saved {
            row.open(cx);
        } else {
            kernel::activity::say("The conductor conversation is unavailable", true, cx);
        }
    });
    let online = conductor.filter(|c| chat::connected(c.read(cx), cx));
    let resume = online
        .filter(|_| matches!(plan.state, StepState::Paused(_)))
        .map(|c| {
            let (c, plan_id) = (c.clone(), plan.step.plan.clone());
            ui::quiet_button(
                SharedString::from(format!("{id}.resume")),
                "Ask to resume",
                cx,
            )
            .test_support()
            .on_hint_click(move |_, _, cx| {
                if plan_loop::plans(c.read(cx).scope(), cx)
                    .any(|p| p.step.plan == plan_id && matches!(p.state, StepState::Paused(_)))
                {
                    chat::command(
                        &c,
                        ChatAction::Prompt {
                            receipt: detached_core::backend::random(),
                            prompt: format!("Resume the paused plan {plan_id} using resume_loop.")
                                .into(),
                        },
                        cx,
                    );
                }
            })
        });
    let stop = online.filter(|c| c.read(cx).can_stop(cx)).map(|c| {
        let c = c.clone();
        ui::quiet_button(SharedString::from(format!("{id}.stop")), "Stop group", cx)
            .test_support()
            .on_hint_click(move |_, window, cx| chat::stop(&c, window, cx))
    });
    ui::card(div(), cx)
        .id(SharedString::from(id))
        .test_support()
        .aria_label(label.clone())
        .flex()
        .flex_col()
        .gap(space::XS)
        .p(space::MD)
        .text_size(text::small())
        .child(label)
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(space::SM)
                .child(open_button)
                .children(resume)
                .children(stop),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleeping_plan_shows_countdown_and_local_reset_time() {
        let reset = 1_800_000_000;
        let sleeping = StepState::Sleeping(reset as u64 * 1000);
        assert_eq!(
            plan_status(&sleeping, reset - 180),
            format!("Quota resets in 3 min · {}", util::when(reset))
        );
        assert_eq!(plan_status(&sleeping, reset), "Quota reset due");
    }
}
