//! Deleting missions: once asked, with what goes and what stays.

use std::collections::BTreeSet;
use std::rc::Rc;

use detached_core::error::{Error, Result};
use detached_core::sessions::{Plan, Row, Tree, Workset};
use gpui_kit::{
    AnyView, App, AppContext, Context, Div, Entity, FocusHandle, IntoElement, ParentElement,
    Render, Styled, Task, WeakEntity, Window, div, prelude::FluentBuilder,
};
use kernel::calls::{EditSession, Scope};
use kernel::own::{owned, set_own};
use kernel::workset::{Except, blocker};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{column, small};
use kit::controls::button;
use kit::fmt::count;
use kit::patterns::{banner, said, sheet};
use kit::tokens::space;

use super::away::{at_work, close_shells};
use super::finish::drafts;
use crate::dock::{DocTab, forget_session};
use crate::settings;
use crate::util::names_in;

/// Deletes one mission for good; what is not saved in its tabs is kept as drafts first.
fn delete(scope: Scope, id: String, window: &mut Window, cx: &mut App) -> Task<Result<()>> {
    let ids = [id.clone()];
    let kept = drafts::keep(&unsaved(&scope, &ids, cx), cx);
    let unseen = drafts::unseen(scope.id(), &ids, cx);
    window.spawn(cx, async move |cx| {
        let mut files = BTreeSet::from_iter(kept.await?);
        files.extend(unseen.await.into_iter().map(|draft| draft.file));
        let done = cx.update(|_, cx| {
            let sets = Workspace::get(cx).sessions_in(scope.id()).iter();
            let sets = sets.filter(|set| set.id == id);
            let trees: Vec<_> = sets.flat_map(|set| set.members.clone()).collect();
            (
                trees,
                scope.edit_session(cx, EditSession::Delete(vec![id.clone()])),
            )
        });
        let (trees, done) = done.map_err(|_| Error::Cancelled)?;
        done.await?;
        // One that stays in History comes back with its tabs, as an archived one.
        let left = cx.update(|_, cx| scope.preview_delete(cx, vec![id.clone()]));
        let gone = left.map_err(|_| Error::Cancelled)?.await.is_err();
        // What was typed while the mission went.
        let late =
            cx.update(|_, cx| drafts::keep(&unsaved(&scope, std::slice::from_ref(&id), cx), cx));
        files.extend(late.map_err(|_| Error::Cancelled)?.await?);
        let _ = cx.update(|window, cx| {
            close_shells(&scope, &trees, window, cx);
            if gone {
                drafts::close_tabs(scope.id(), &id, |_| true, window, cx);
                if !scope.id().is_local() {
                    kernel::chat::forget_mission(scope.id(), &id, cx);
                }
            }
            forget_session(scope.id(), &id, cx);
            files
                .into_iter()
                .for_each(|file| drafts::say_kept(scope.id(), file, cx));
        });
        Ok(())
    })
}

fn unsaved(scope: &Scope, ids: &[String], cx: &App) -> Vec<Entity<DocTab>> {
    drafts::unsaved(scope.id(), |id| ids.iter().any(|i| i == id), cx)
}

/// A line for each file of the missions that is not saved.
fn unsaved_lines(scope: &Scope, ids: &[String], cx: &App) -> Task<Vec<String>> {
    let tabs = unsaved(scope, ids, cx).into_iter();
    let mut names: Vec<_> = tabs.map(|tab| tab.read(cx).title(cx).to_string()).collect();
    let unseen = drafts::unseen(scope.id(), ids, cx);
    cx.spawn(async move |_| {
        names.extend(unseen.await.iter().map(drafts::Unseen::name));
        let line = |name| format!("{name} is not saved: it is kept as a draft");
        names.into_iter().map(line).collect()
    })
}

/// Lines by the name they stand under.
type Words = Vec<(String, Vec<String>)>;

fn parts(words: Words) -> Vec<Div> {
    let mut n = 0usize;
    let part = |(name, lines): (String, Vec<String>)| {
        let lines = lines.into_iter().map(|line| {
            n += 1;
            said(("sessions.delete.line", n - 1), line, Tone::Dim)
        });
        column()
            .gap(space::XS)
            .children((!name.is_empty()).then(|| small(name).strong()))
            .children(lines.collect::<Vec<_>>())
    };
    let words = words.into_iter();
    let words = words.filter(|(name, lines)| !name.is_empty() || !lines.is_empty());
    words.map(part).collect()
}

/// What goes and what stays of the missions deleted.
fn deletion(plans: &[(Scope, Plan)], cx: &App) -> Words {
    let mut gone = false;
    let mut words: Words = (plans.iter())
        .inspect(|(_, plan)| gone |= !plan.keeps_record())
        .map(|(scope, plan)| (plan.name.clone(), plan_lines(scope, plan, cx)))
        .collect();
    // The title of the sheet names the only one.
    if let [(name, _)] = &mut words[..] {
        name.clear();
    }
    if gone {
        let line = "A line stays in History: name, dates, repositories, tokens, cost and the note of its finish.";
        words.push((String::new(), vec![line.into()]));
    }
    words
}

/// Whether deleting it takes anything away.
fn goes(plan: &Plan) -> bool {
    !plan.keeps_record() || plan.rows.iter().any(|r| r.tree == Tree::Clean)
}

fn worktree(row: &Row) -> String {
    let counted = || count(row.ignored, "ignored path", "ignored paths");
    let goes = (row.goes.clone()).or_else(|| (row.ignored > 0).then(counted));
    goes.map_or("worktree".into(), |goes| format!("worktree with {goes}"))
}

/// What goes that no worktree and no branch of the mission holds.
fn beside(plan: &Plan) -> Vec<String> {
    let mut lines = vec![];
    if plan.tasks > 0 {
        let trees = count(
            plan.tasks,
            "worktree of a task goes",
            "worktrees of tasks go",
        );
        lines.push(format!(
            "{trees}; what was not brought in stays on a branch detached-task/{}/…",
            plan.id
        ));
    }
    if let [first, more @ ..] = &plan.files[..] {
        lines.push(match more.len() {
            0 => format!("{first}, which its agent wrote, goes too"),
            n => format!(
                "{first} and {}, which its agent wrote, go too",
                count(n, "more file", "more files")
            ),
        });
    }
    lines
}

fn plan_lines(scope: &Scope, plan: &Plan, cx: &App) -> Vec<String> {
    let names = names_in(scope.id(), plan.rows.iter().map(|r| r.repo.as_str()), cx);
    let line = |r: &Row| {
        let repo = &names[&r.repo];
        let tree = worktree(r);
        let what = match (&r.tree, &r.branch) {
            (Tree::Kept(why), _) => format!("stays with its branch, {why}"),
            (Tree::Clean, Some(b)) if r.pushed => {
                format!("the {tree} and the branch {b} go, the server has it")
            }
            (Tree::Clean, Some(b)) if r.merged => {
                format!("the {tree} and the merged branch {b} go")
            }
            (Tree::Clean, Some(b)) => {
                format!("the {tree} goes, the branch {b} stays because it is not merged")
            }
            (Tree::Clean, None) => format!("the {tree} goes"),
            (Tree::Gone, Some(b)) if r.pushed => format!("the branch {b} goes, the server has it"),
            (Tree::Gone, Some(b)) if r.merged => format!("the merged branch {b} goes"),
            (Tree::Gone, Some(b)) => format!("the branch {b} stays because it is not merged"),
            (Tree::Gone, None) => "nothing is left of it".into(),
        };
        format!("{repo}: {what}")
    };
    let end = match plan.keeps_record() {
        true => "The mission and its chats stay in History while a worktree is there.",
        false => "The mission and its chats go for good.",
    };
    let lines = plan.rows.iter().map(line);
    let beside = beside(plan).into_iter().filter(|_| !plan.keeps_record());
    lines.chain(beside).chain([end.to_owned()]).collect()
}

/// Its workspace, its id and its name.
pub(super) type Mission = (Scope, String, String);

fn set_of<'a>((scope, id, _): &Mission, cx: &'a App) -> Option<&'a Workset> {
    let mut sets = Workspace::get(cx).sessions_in(scope.id()).iter();
    sets.find(|set| set.id == *id)
}

/// The missions by the workspace they are in.
fn places(missions: &[Mission]) -> Vec<(Scope, Vec<String>)> {
    let mut places: Vec<(Scope, Vec<String>)> = vec![];
    for (scope, id, _) in missions {
        match places.iter_mut().find(|(s, _)| s.id() == scope.id()) {
            Some((_, ids)) => ids.push(id.clone()),
            None => places.push((scope.clone(), vec![id.clone()])),
        }
    }
    places
}

#[derive(Default)]
struct Delete(Option<Ask>);

struct Ask {
    missions: Vec<Mission>,
    skipped: Vec<String>,
    /// None while the machines are asked.
    plans: Option<Vec<(Scope, Plan)>>,
    /// They could not be asked.
    failed: bool,
    unsaved: Vec<String>,
    error: Option<String>,
    busy: bool,
    cancel: FocusHandle,
    after: Rc<dyn Fn(&mut App)>,
    _task: Task<()>,
}

impl Ask {
    fn at_work(&self, cx: &App) -> Option<String> {
        let mut missions = self.missions.iter();
        missions.find_map(|m| at_work(&m.0, set_of(m, cx)?, cx))
    }
}

pub(super) fn overlay(_: &mut Window, cx: &mut App) -> AnyView {
    let view = cx.new(|_| Delete::default());
    set_own(view.downgrade(), cx);
    view.into()
}

/// Asks whether the missions go; `after` runs once they are gone, or some of them.
pub(super) fn ask(
    missions: Vec<Mission>,
    skipped: Vec<String>,
    after: impl Fn(&mut App) + 'static,
    cx: &mut App,
) {
    if let Some(view) = owned::<WeakEntity<Delete>>(cx).and_then(WeakEntity::upgrade) {
        view.update(cx, |view, cx| {
            view.ask(missions, skipped, Rc::new(after), cx)
        });
    }
}

impl Delete {
    fn ask(
        &mut self,
        missions: Vec<Mission>,
        skipped: Vec<String>,
        after: Rc<dyn Fn(&mut App)>,
        cx: &mut Context<Self>,
    ) {
        if self.0.as_ref().is_some_and(|ask| ask.busy) {
            return;
        }
        let places = places(&missions);
        let task = cx.spawn(async move |this, cx| {
            let (mut plans, mut unsaved, mut error) = (vec![], vec![], None);
            for (scope, ids) in places {
                let lines = cx.update(|cx| unsaved_lines(&scope, &ids, cx));
                unsaved.extend(lines.await);
                match cx.update(|cx| scope.preview_delete(cx, ids)).await {
                    Ok(some) => plans.extend(some.into_iter().map(|plan| (scope.clone(), plan))),
                    Err(e) => error = Some(e.to_string()),
                }
            }
            _ = this.update(cx, |this, cx| {
                let Some(ask) = &mut this.0 else { return };
                ask.unsaved = unsaved;
                match error {
                    None => ask.plans = Some(plans),
                    Some(e) => (ask.failed, ask.error) = (true, Some(e)),
                }
                cx.notify();
            });
        });
        let mut ask = Ask {
            missions,
            skipped,
            plans: None,
            failed: false,
            unsaved: vec![],
            error: None,
            busy: false,
            cancel: cx.focus_handle(),
            after,
            _task: task,
        };
        ask.error = ask.at_work(cx);
        self.0 = Some(ask);
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.0.as_ref().is_some_and(|ask| !ask.busy) {
            self.0 = None;
            cx.notify();
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ask) = &mut self.0 else { return };
        ask.error = ask.at_work(cx);
        cx.notify();
        if ask.error.is_some() {
            return;
        }
        ask.busy = true;
        let missions = ask.missions.clone();
        let after = ask.after.clone();
        ask._task = crate::spawn_entity_in(window, cx, async move |this, cx| {
            let mut failed = vec![];
            for (i, (scope, id, name)) in missions.iter().enumerate() {
                let done = cx.update(|window, cx| delete(scope.clone(), id.clone(), window, cx));
                let result = match done {
                    Ok(task) => task.await,
                    Err(_) => Err(Error::Cancelled),
                };
                match result {
                    Ok(()) => {}
                    Err(Error::Cancelled) => {
                        for (_, _, left) in &missions[i..] {
                            failed.push((left.clone(), "Stopped before it was deleted.".into()));
                        }
                        break;
                    }
                    Err(e) => failed.push((name.clone(), e.to_string())),
                }
            }
            _ = this.update(cx, |this, cx| {
                match (&failed[..], &mut this.0) {
                    ([(_, e)], Some(ask)) if ask.missions.len() == 1 => {
                        ask.busy = false;
                        ask.error = Some(e.clone());
                    }
                    // Some of them are gone, and the sheet still lists them all.
                    ([_, ..], _) => {
                        this.0 = None;
                        let words: Vec<_> = failed
                            .iter()
                            .map(|(name, why)| format!("{name}: {why}"))
                            .collect();
                        kernel::activity::say(words.join("\n"), true, cx);
                    }
                    _ => this.0 = None,
                }
                after(cx);
                cx.notify();
            });
        });
    }
}

impl Render for Delete {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.0.as_ref().map(|ask| {
            let this = cx.weak_entity();
            let title = match &ask.missions[..] {
                [(.., name)] => format!("Delete {name}?"),
                many => format!(
                    "Delete {}?",
                    count(many.len(), "archived mission", "archived missions")
                ),
            };
            let works = |m: &Mission| {
                let holds = |set, except| blocker(m.0.id(), set, None, except, cx);
                set_of(m, cx)
                    .is_some_and(|set| holds(set, Except::Nothing) != holds(set, Except::Agents))
            };
            let works = ask.error.is_none() && ask.missions.iter().any(works);
            let stop = match ask.busy {
                true => "Stopping the agent…",
                false => "An agent still works in it and is stopped first.",
            };
            let say = |line: &str| (String::new(), vec![line.to_owned()]);
            let words = ask.plans.as_ref().map(|plans| {
                let mut words = vec![(String::new(), ask.unsaved.clone())];
                match plans.is_empty() {
                    true => words.push(say("There is nothing to delete.")),
                    false => words.extend(deletion(plans, cx)),
                }
                if !ask.skipped.is_empty() {
                    words.push(("Stays where it is".into(), ask.skipped.clone()));
                }
                words.extend(works.then(|| say(stop)));
                parts(words)
            });
            let looking = words.is_none() && !ask.failed;
            let goes = ask
                .plans
                .as_ref()
                .map(|plans| plans.iter().any(|(_, p)| goes(p)));
            let act = match goes {
                Some(false) => {
                    let (missions, skipped) = (ask.missions.clone(), ask.skipped.clone());
                    button("sessions.delete.trees", "Remove worktrees…").on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.close(cx);
                            settings::remove_worktrees_of(
                                missions.clone(),
                                skipped.clone(),
                                window,
                                cx,
                            );
                        },
                    ))
                }
                _ => button("sessions.delete.confirm", "Delete")
                    .bad()
                    .disabled(ask.busy)
                    .grey(goes.is_none().then_some(match ask.failed {
                        true => "What goes with them could not be read",
                        false => "Still reading what goes with them",
                    }))
                    .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx))),
            };
            let none = ask.plans.as_ref().is_some_and(Vec::is_empty);
            let again = ask.failed.then(|| {
                let (missions, skipped, after) =
                    (ask.missions.clone(), ask.skipped.clone(), ask.after.clone());
                button("sessions.delete.again", "Try again").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.ask(missions.clone(), skipped.clone(), after.clone(), cx)
                    },
                ))
            });
            sheet("sessions.delete", title, move |_, cx| {
                _ = this.update(cx, |this, cx| this.close(cx));
            })
            .first(&ask.cancel)
            .children(looking.then(|| small("Looking at the worktrees…").dim()))
            .children(words.into_iter().flatten())
            .children(
                ask.error
                    .clone()
                    .map(|why| banner("sessions.delete.error", why).tone(Tone::Bad)),
            )
            .act(
                button("sessions.delete.cancel", "Cancel")
                    .track(&ask.cancel)
                    .disabled(ask.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            )
            .when_some(again, |sheet, again| sheet.act(again))
            .when(!none, |sheet| sheet.act(act))
        });
        div().children(shown)
    }
}
