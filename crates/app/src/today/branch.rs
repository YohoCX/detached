//! The branch a new mission starts on, and what that goes from in each repository.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use detached_core::said::Refusal;
use detached_core::sessions::{Beginning, Planned};
use detached_core::types::RepoInfo;
use gpui_kit::{
    App, AppContext, Context, Entity, Focusable, IntoElement, ParentElement, Render, Styled,
    Subscription, Task, Window, div,
};
use kernel::calls::ScopeId;
use kernel::resource::Interest;
use kernel::ui_state;
use kernel::workset;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, row, small, tiny};
use kit::controls::{Button, FieldEvent, FieldState, button};
use kit::patterns::{named, said, sheet};
use kit::tokens::{self, space};
use serde::{Deserialize, Serialize};

use super::start::{Field, key, takes};
use crate::repos::branch_button;
use crate::{sessions, window};

const SHEET: &str = "today.branch.sheet";
const DEBOUNCE: Duration = Duration::from_millis(200);

/// What the person chose; all else is as usual.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Own {
    branch: Option<String>,
    bases: BTreeMap<String, String>,
}

#[derive(Default)]
pub(super) struct Plan {
    pub(super) own: Own,
    asked: Option<(Beginning, Interest<Planned>)>,
    /// The last answer and what it is about.
    known: Option<(Beginning, Planned)>,
    waits: Option<Task<()>>,
}

impl Plan {
    pub(super) fn saved(scope: &ScopeId, cx: &App) -> Self {
        Self {
            own: ui_state::get(&key("branch", scope), cx).unwrap_or_default(),
            ..Self::default()
        }
    }

    pub(super) fn set_seen(&mut self, seen: bool, cx: &mut App) {
        if !seen {
            self.waits = None;
        }
        if let Some((_, plan)) = &mut self.asked {
            plan.hold(seen, cx);
        }
    }
}

impl Field {
    /// What it would start with, as `name`.
    pub(super) fn beginning(&self, name: String, cx: &App) -> Beginning {
        let mut bases = self.plan.own.bases.clone();
        bases.retain(|repo, _| self.picked.contains(repo) && !self.older(cx));
        Beginning {
            repos: self.picked.clone(),
            branch: self.plan.own.branch.clone(),
            name,
            bases,
        }
    }

    fn older(&self, cx: &App) -> bool {
        Workspace::get(cx).scope().is_older()
    }

    /// None leaves its name to the agent.
    pub(super) fn name_branch(&mut self, branch: Option<String>, cx: &mut Context<Self>) {
        let own = self.plan.own.clone();
        self.set_own(Own { branch, ..own }, cx);
    }

    /// Back to the usual name and places.
    pub(super) fn forget_branch(&mut self, cx: &mut Context<Self>) {
        self.set_own(Own::default(), cx);
    }

    fn set_own(&mut self, own: Own, cx: &mut Context<Self>) {
        let key = key("branch", &self.scope);
        match own == Own::default() {
            true => ui_state::remove(&key, cx),
            false => ui_state::set(&key, &own, cx),
        }
        self.plan.own = own;
        self.replan(cx);
    }

    /// Asks what a start would make now, once the typing rests.
    pub(super) fn replan(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if !self.seen {
            self.plan.waits = None;
            return;
        }
        let start = self.beginning(String::new(), cx);
        if start.repos.is_empty() || self.older(cx) {
            (self.plan.asked, self.plan.waits) = (None, None);
            return;
        }
        if self.plan.asked.as_ref().is_some_and(|(of, _)| *of == start) {
            self.plan.waits = None;
            return;
        }
        let rest = cx.background_executor().timer(DEBOUNCE);
        self.plan.waits = Some(kernel::spawn_entity(cx, async move |this, cx| {
            rest.await;
            _ = this.update(cx, |this, cx| {
                let scope = Workspace::get(cx).scope().clone();
                let plan = workset::planned(cx, scope, &start);
                let plan = Interest::observe_view(plan, false, Self::landed, cx);
                this.plan.asked = Some((start, plan));
                this.landed(cx);
            });
        }));
    }

    fn landed(&mut self, cx: &mut Context<Self>) {
        let asked = self.plan.asked.as_ref();
        let read = asked.and_then(|(of, plan)| Some((of, plan.loaded(cx)?.value.as_ref()?)));
        if let Some((of, plan)) = read {
            self.plan.known = Some((of.clone(), plan.clone()));
            cx.notify();
        }
        let (field, window) = (cx.weak_entity(), self.window);
        cx.defer(move |cx| {
            let go_on = |_, window: &mut Window, cx: &mut App| {
                field.update(cx, |field, cx| field.go_on(window, cx)).ok()
            };
            _ = window.update(cx, go_on);
        });
    }

    /// Whether a start need not wait to hear if it can go from what the person chose. All that is
    /// usual goes at once.
    pub(super) fn planned(&self, cx: &App) -> bool {
        let start = self.beginning(String::new(), cx);
        let usual = start.branch.is_none() && start.bases.is_empty();
        let failed = self.plan.asked.as_ref().is_some_and(|(of, plan)| {
            *of == start && plan.loaded(cx).is_some_and(|plan| plan.error.is_some())
        });
        usual || start.repos.is_empty() || self.older(cx) || failed || self.known(cx).is_some()
    }

    /// The last answer, while it is still about what is chosen.
    fn known(&self, cx: &App) -> Option<&Planned> {
        let (of, plan) = self.plan.known.as_ref()?;
        (*of == self.beginning(String::new(), cx)).then_some(plan)
    }

    /// Why it cannot start with what was chosen, and the repository whose worktree recipe waits for trust.
    pub(super) fn wrong(&self, cx: &App) -> Option<(&str, Option<&str>)> {
        let (of, plan) = self.plan.known.as_ref()?;
        if *of != self.beginning(String::new(), cx) {
            return None;
        }
        if let Err(why) = &plan.branch {
            return Some((why.as_str(), None));
        }
        of.repos.iter().zip(&plan.from).find_map(|(repo, from)| {
            let Err(why) = from else {
                return None;
            };
            let trust = matches!(Refusal::from(why.as_str()), Refusal::NotAccepted(_))
                .then_some(repo.as_str());
            Some((why.as_str(), trust))
        })
    }

    /// `New branch from main`.
    fn words(&self, cx: &App) -> String {
        let name = self.plan.own.branch.clone();
        let name = name.unwrap_or_else(|| "New branch".into());
        let from = self.known(cx).into_iter().flat_map(|plan| &plan.from);
        let from: BTreeSet<_> = from.flatten().flatten().collect();
        match &from.into_iter().collect::<Vec<_>>()[..] {
            [] => name,
            [from] => format!("{name} from {from}"),
            [a, b] => format!("{name} from {a} and {b}"),
            many => format!("{name} from {} branches", many.len()),
        }
    }

    pub(super) fn branch_unused(&self) -> bool {
        self.picked.is_empty() && self.plan.own.branch.is_some()
    }

    pub(super) fn branch_line(&self, off: bool, cx: &Context<Self>) -> Button {
        let line = |words: String| {
            let line = button("today.branch", words).quiet().icon(Icon::Branch);
            line.shrinks(tokens::sheet::NARROW)
        };
        if self.older(cx) {
            return match &self.plan.own.branch {
                Some(branch) => line(branch.clone())
                    .tip("Start with a branch of its own instead")
                    .on_click(cx.listener(|this, _, _, cx| this.forget_branch(cx))),
                None => line("New branch".into())
                    .disabled(true)
                    .tip("Update Detached on that machine to choose the branch here"),
            };
        }
        let none = self.picked.is_empty();
        let field = cx.entity();
        line(self.words(cx))
            .disabled(off || none)
            .tip(match none {
                true => "Choose a repository first",
                false => "Change the branch or what it goes from",
            })
            .on_click(move |_, window, cx| {
                let view = cx.new(|cx| Sheet::new(field.clone(), window, cx));
                window::float(SHEET, view, window, cx);
            })
    }
}

/// Changes the name of the branch and what it goes from.
struct Sheet {
    field: Entity<Field>,
    name: Entity<FieldState>,
    _watch: [Subscription; 2],
}

impl Sheet {
    fn new(field: Entity<Field>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let of = field.read(cx);
        let now = of.plan.own.branch.clone().unwrap_or_default();
        let name = cx.new(|cx| {
            FieldState::new(window, cx)
                .placeholder("The agent names it")
                .default_value(now)
        });
        let typed = cx.subscribe_in(&name, window, |this, name, event, window, cx| {
            match event {
                FieldEvent::Change => {}
                FieldEvent::PressEnter { .. } if this.field.read(cx).wrong(cx).is_none() => {
                    return window::sink(window, cx);
                }
                _ => return,
            }
            let name = name.read(cx).value().trim().to_owned();
            this.field.update(cx, |field, cx| {
                let branch = (!name.is_empty()).then_some(name);
                field.name_branch(branch, cx);
            });
        });
        Self {
            _watch: [typed, cx.observe(&field, |_, _, cx| cx.notify())],
            field,
            name,
        }
    }

    fn repository(
        &self,
        at: usize,
        repo: &RepoInfo,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let field = self.field.read(cx);
        let base = field.plan.own.bases.get(&repo.path).cloned();
        let place = field.picked.iter().position(|path| *path == repo.path);
        let from = field.known(cx).and_then(|plan| plan.from.get(place?));
        let words = match (from, &base) {
            (Some(Ok(Some(from))), _) => from.clone(),
            (_, Some(base)) => sessions::short(base).to_owned(),
            _ => "As in settings".into(),
        };
        let there = matches!(from, Some(Ok(None)));
        let (repo, of) = (repo.clone(), self.field.clone());
        let name = small(repo.name.clone());
        let pick = branch_button(("today.base", at), &words).on_click(move |_, window, cx| {
            let (of, path) = (of.clone(), repo.path.clone());
            let on_pick = move |base: String, _: &mut Window, cx: &mut App| {
                of.update(cx, |field, cx| {
                    let mut own = field.plan.own.clone();
                    match base.is_empty() {
                        true => own.bases.remove(&path),
                        false => own.bases.insert(path.clone(), base),
                    };
                    field.set_own(own, cx);
                });
            };
            let scope = Workspace::get(cx).scope().clone();
            sessions::pick_base(
                &scope,
                &repo,
                base.as_deref().unwrap_or(""),
                on_pick,
                window,
                cx,
            );
        });
        let why = from.and_then(|from| from.as_ref().err()).cloned();
        let line = row()
            .gap(space::SM)
            .child(div().flex_1().min_w_0().child(name))
            .child(match there {
                true => tiny("The branch is there already").dim().into_any_element(),
                false => pick.into_any_element(),
            });
        column()
            .gap(space::XS)
            .child(line)
            .children(why.map(|why| said(("today.base.wrong", at), why, Tone::Bad)))
    }
}

impl Render for Sheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let field = self.field.read(cx);
        let wrong = field.known(cx).and_then(|plan| plan.branch.clone().err());
        let takes = takes(&field.scope, cx).into_iter();
        let picked: Vec<_> = takes.filter(|r| field.picked.contains(&r.path)).collect();
        let rows = picked.iter().enumerate();
        let rows: Vec<_> = rows
            .map(|(at, repo)| self.repository(at, repo, cx))
            .collect();
        let name = column()
            .gap(space::XS)
            .child(named("today.branch.name", "Branch", &self.name))
            .children(wrong.map(|why| said("today.branch.wrong", why, Tone::Bad)));
        let from = column()
            .gap(space::XS)
            .child(tiny("Goes from").dim())
            .children(rows);
        sheet(SHEET, "Branch of the new mission", |w, cx| {
            window::sink(w, cx)
        })
        .first(&self.name.focus_handle(cx))
        .child(name)
        .child(from)
        .act(
            button("today.branch.done", "Done")
                .main()
                .on_click(|_, window, cx| {
                    window::sink(window, cx);
                }),
        )
    }
}
