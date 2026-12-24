//! What cannot be undone in History: each says first what goes and what stays.

use detached_core::backend::{Kind, Past, Spec};
use detached_core::error::Result;
use detached_core::git::worktree::Cleanup;
use detached_core::sessions::{Plan, Stage, Tree, Workset};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AsyncApp, Context, Div, FocusHandle, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Task, Window, div,
};
use kernel::calls::{EditSession, HistoryEdit, InspectWorktrees, RunWorkset, Scope};
use kernel::doc::Doc;
use kernel::session;
use kernel::workset::Change;
use kernel::workspace::Workspace;
use kit::basis::{column, small};
use kit::controls::button;
use kit::patterns::sheet;
use kit::tokens::space;

use super::missions::Entry;
use super::{Archive, reach};
use crate::sessions::away::close_shells;
use crate::sessions::provision;

pub(super) struct Sheet {
    title: SharedString,
    asks: Asks,
    cancel: FocusHandle,
    _task: Option<Task<()>>,
}

struct Trees {
    scope: Scope,
    id: String,
    name: String,
    rows: InspectWorktrees,
}

/// None while the machine is asked.
enum Asks {
    Delete(Option<Vec<(Scope, Plan)>>),
    Trees(Option<Vec<Trees>>),
    Erase(Scope, String),
    Clear(Scope, Vec<Past>),
}

impl Archive {
    fn ask(&mut self, title: String, asks: Asks, task: Option<Task<()>>, cx: &mut Context<Self>) {
        self.sheet = Some(Sheet {
            title: title.into(),
            asks,
            cancel: cx.focus_handle(),
            _task: task,
        });
        cx.notify();
    }

    fn asked(&mut self, asks: Result<Asks>, cx: &mut Context<Self>) {
        match (asks, &mut self.sheet) {
            (Ok(asks), Some(sheet)) => sheet.asks = asks,
            (Err(e), sheet) => {
                *sheet = None;
                kernel::activity::say(e.to_string(), true, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn ask_delete(&mut self, entries: Vec<Entry>, cx: &mut Context<Self>) {
        let title = match &entries[..] {
            [one] => format!("Delete {}?", one.line.name),
            many => format!("Delete {} archived missions?", many.len()),
        };
        let mut places: Vec<(Scope, Vec<String>)> = vec![];
        for entry in entries {
            match places.iter_mut().find(|(s, _)| s.id() == &entry.scope) {
                Some((_, ids)) => ids.push(entry.line.id),
                None => {
                    let Some(scope) = reach(&entry.scope, cx) else {
                        return away(&entry, cx);
                    };
                    places.push((scope, vec![entry.line.id]));
                }
            }
        }
        let task = cx.spawn(async move |this, cx| {
            let mut plans = vec![];
            for (scope, ids) in places {
                match cx.update(|cx| scope.preview_delete(cx, ids)).await {
                    Ok(some) => plans.extend(some.into_iter().map(|p| (scope.clone(), p))),
                    Err(e) => {
                        _ = this.update(cx, |this, cx| this.asked(Err(e), cx));
                        return;
                    }
                }
            }
            _ = this.update(cx, |this, cx| this.asked(Ok(Asks::Delete(Some(plans))), cx));
        });
        self.ask(title, Asks::Delete(None), Some(task), cx);
    }

    pub(super) fn ask_trees(&mut self, entries: Vec<Entry>, cx: &mut Context<Self>) {
        let title = match &entries[..] {
            [one] => format!("Remove the worktrees of {}?", one.line.name),
            _ => "Remove the worktrees of archived missions?".into(),
        };
        let mut places = vec![];
        for entry in entries {
            match reach(&entry.scope, cx) {
                Some(scope) => places.push((scope, entry.line)),
                None => return away(&entry, cx),
            }
        }
        let task = cx.spawn(async move |this, cx| {
            let mut trees = vec![];
            for (scope, line) in places {
                let rows = cx.update(|cx| scope.inspect_worktrees(cx, line.id.clone()));
                match rows.await {
                    Ok(rows) if rows.is_empty() => {}
                    Ok(rows) => trees.push(Trees {
                        scope,
                        id: line.id,
                        name: line.name,
                        rows,
                    }),
                    Err(e) => {
                        _ = this.update(cx, |this, cx| this.asked(Err(e), cx));
                        return;
                    }
                }
            }
            _ = this.update(cx, |this, cx| this.asked(Ok(Asks::Trees(Some(trees))), cx));
        });
        self.ask(title, Asks::Trees(None), Some(task), cx);
    }

    pub(super) fn ask_erase(&mut self, entry: Entry, cx: &mut Context<Self>) {
        // The line is the machine's own, whatever workspace it was in.
        let shelf = self.shelves.iter();
        let shelf = shelf
            .map(|s| &s.machine.scope)
            .find(|s| s.id().machine == entry.scope.machine);
        if let Some(scope) = shelf.cloned() {
            let title = format!("Erase the line of {}?", entry.line.name);
            self.ask(title, Asks::Erase(scope, entry.line.id), None, cx);
        }
    }

    pub(super) fn ask_clear(&mut self, chats: Vec<Past>, cx: &mut Context<Self>) {
        let scope = Workspace::get(cx).scope().clone();
        let count = kit::fmt::count(chats.len(), "chat", "chats");
        self.ask(
            format!("Delete {count}?"),
            Asks::Clear(scope, chats),
            None,
            cx,
        );
    }

    /// One mission's worktrees, in the sheet that can force the changed ones when it is there.
    pub(super) fn remove_trees(&mut self, entry: Entry, _: &mut Window, cx: &mut Context<Self>) {
        match (reach(&entry.scope, cx), workset(&entry, cx)) {
            (Some(scope), Some(set)) => provision::cleanup(scope, set, cx),
            _ => self.ask_trees(vec![entry], cx),
        }
    }

    pub(super) fn bring_back(
        &mut self,
        entry: &Entry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(scope) = reach(&entry.scope, cx) else {
            return away(entry, cx);
        };
        if let Some(set) = workset(entry, cx) {
            return provision::resume(scope, set, window, cx);
        }
        let done = scope.edit_session(cx, EditSession::Resume(entry.line.id.clone()));
        let entry = entry.clone();
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let done = done.await;
            _ = this.update_in(cx, |this, window, cx| match done {
                Ok(_) => {
                    this.open = None;
                    cx.defer_in(window, move |_, window, cx| {
                        super::missions::enter(&entry, window, cx);
                    });
                }
                Err(e) => kernel::activity::say(e.to_string(), true, cx),
            });
        })
        .detach();
    }

    pub(super) fn sheet(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let shown = self.sheet.as_ref()?;
        let this = cx.weak_entity();
        let close = move |_: &mut Window, cx: &mut App| {
            _ = this.update(cx, |this, cx| {
                this.sheet = None;
                cx.notify();
            });
        };
        let act = shown.asks.act();
        let act = act.map(|(id, label)| {
            button(id, label)
                .bad()
                .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx)))
        });
        let sheet = sheet("history.sheet", shown.title.clone(), close.clone())
            .first(&shown.cancel)
            .children(said(shown.asks.words()))
            .act(
                button("history.sheet.cancel", "Cancel")
                    .track(&shown.cancel)
                    .on_click(move |_, window, cx| close(window, cx)),
            );
        let sheet = match act {
            Some(act) => sheet.act(act),
            None => sheet,
        };
        Some(sheet.into_any_element())
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sheet) = self.sheet.take() else {
            return;
        };
        match sheet.asks {
            Asks::Delete(Some(plans)) => {
                let mut places: Vec<(Scope, Vec<String>)> = vec![];
                for (scope, plan) in plans {
                    match places.iter_mut().find(|(s, _)| s.id() == scope.id()) {
                        Some((_, ids)) => ids.push(plan.id),
                        None => places.push((scope, vec![plan.id])),
                    }
                }
                for (scope, ids) in places {
                    let sets = Workspace::get(cx).sessions_in(scope.id()).iter();
                    let gone = sets.filter(|set| ids.contains(&set.id));
                    let trees: Vec<_> = gone.flat_map(|set| set.members.clone()).collect();
                    close_shells(&scope, &trees, window, cx);
                    let done = scope.edit_session(cx, EditSession::Delete(ids));
                    self.then_reload(done, cx);
                }
            }
            Asks::Trees(Some(trees)) => remove_clean(trees, cx),
            Asks::Erase(scope, id) => {
                self.open = None;
                let done = scope.edit_session(cx, EditSession::EraseLine(id));
                self.then_reload(done, cx);
            }
            Asks::Clear(scope, chats) => clear(scope, chats, window, cx),
            _ => {}
        }
        cx.notify();
    }

    fn then_reload(&self, done: Task<Result<Option<Workset>>>, cx: &mut Context<Self>) {
        kernel::spawn_entity(cx, async move |this, cx| {
            let done = done.await;
            _ = this.update(cx, |this, cx| {
                if let Err(e) = done {
                    kernel::activity::say(e.to_string(), true, cx);
                }
                this.reload(cx);
            });
        })
        .detach();
    }
}

fn away(entry: &Entry, cx: &mut App) {
    let words = format!(
        "Open the workspace of {} on {} first.",
        entry.line.name, entry.machine
    );
    kernel::activity::say(words, true, cx);
}

fn workset(entry: &Entry, cx: &App) -> Option<Workset> {
    let sets = Workspace::get(cx).sessions_in(&entry.scope).iter();
    sets.clone().find(|s| s.id == entry.line.id).cloned()
}

/// Whether a worktree of it is still there.
pub(super) fn has_trees(entry: &Entry, cx: &App) -> bool {
    let gone = |set: Workset| set.members.iter().all(|m| m.stage == Stage::Removed);
    !workset(entry, cx).is_some_and(gone)
}

/// Lines by the name they stand under.
type Words = Vec<(String, Vec<String>)>;

pub(in crate::sessions) fn said(words: Words) -> Vec<Div> {
    let mut n = 0usize;
    let part = |(name, lines): (String, Vec<String>)| {
        let lines = lines.into_iter().map(|line| {
            n += 1;
            div()
                .id(("history.sheet.line", n - 1))
                .test_support()
                .aria_label(line.clone())
                .child(small(line).dim().wraps())
        });
        column()
            .gap(space::XS)
            .children((!name.is_empty()).then(|| small(name).strong()))
            .children(lines.collect::<Vec<_>>())
    };
    words.into_iter().map(part).collect()
}

/// What goes and what stays of the missions deleted.
pub(in crate::sessions) fn deletion<'a>(plans: impl Iterator<Item = &'a Plan>) -> Words {
    let mut gone = false;
    let mut words: Words = plans
        .inspect(|plan| gone |= !plan.keeps_record())
        .map(|plan| (plan.name.clone(), plan_lines(plan)))
        .collect();
    // The title of the sheet names the only one.
    if let [(name, _)] = &mut words[..] {
        name.clear();
    }
    if gone {
        let line = "A line stays in History: name, dates, repositories, tokens and cost.";
        words.push((String::new(), vec![line.into()]));
    }
    words
}

impl Asks {
    fn act(&self) -> Option<(&'static str, String)> {
        match self {
            Asks::Delete(plans) => plans
                .as_ref()
                .is_some_and(|p| p.iter().any(|(_, plan)| goes(plan)))
                .then(|| ("history.sheet.delete", "Delete".into())),
            Asks::Trees(trees) => {
                let clean = trees.as_deref().map_or(0, clean);
                let count = kit::fmt::count(clean, "worktree", "worktrees");
                (clean > 0).then(|| ("history.sheet.remove", format!("Remove {count}")))
            }
            Asks::Erase(..) => Some(("history.sheet.erase", "Erase".into())),
            Asks::Clear(..) => Some(("history.sheet.clear", "Delete".into())),
        }
    }

    fn words(&self) -> Words {
        let say = |words: &str| vec![(String::new(), vec![words.to_owned()])];
        match self {
            Asks::Delete(None) | Asks::Trees(None) => say("Looking at the worktrees…"),
            Asks::Delete(Some(plans)) if plans.is_empty() => say("There is nothing to delete."),
            Asks::Delete(Some(plans)) => deletion(plans.iter().map(|(_, plan)| plan)),
            Asks::Trees(Some(trees)) if trees.is_empty() => say("There are no worktrees left."),
            Asks::Trees(Some(trees)) => trees
                .iter()
                .map(|t| (t.name.clone(), tree_lines(&t.rows)))
                .chain(say(match clean(trees) {
                    0 => "No worktree is clean, so none is removed.",
                    _ => "The missions, their chats and branches stay.",
                }))
                .collect(),
            Asks::Erase(..) => {
                say("Its turns stay in Usage, without a name. This cannot be undone.")
            }
            Asks::Clear(..) => say(
                "Chats that Detached started and nothing uses go for good, with what was said in them.",
            ),
        }
    }
}

/// Whether deleting it takes anything away.
pub(in crate::sessions) fn goes(plan: &Plan) -> bool {
    !plan.keeps_record() || plan.rows.iter().any(|r| r.tree == Tree::Clean)
}

fn clean(trees: &[Trees]) -> usize {
    let rows = trees.iter().flat_map(|t| &t.rows);
    rows.filter(|(_, r)| r.as_ref().is_ok_and(Cleanup::clean))
        .count()
}

fn worktree(ignored: usize) -> String {
    match ignored {
        0 => "worktree".into(),
        n => format!(
            "worktree with {}",
            kit::fmt::count(n, "ignored path", "ignored paths")
        ),
    }
}

fn tree_lines(rows: &InspectWorktrees) -> Vec<String> {
    let line = |(member, result): &(detached_core::sessions::Member, _)| {
        let result: &std::result::Result<Cleanup, String> = result;
        let repo = crate::util::folder_name(&member.repo);
        match result {
            Ok(c) if c.clean() => format!("{repo}: the {} goes", worktree(c.ignored.len())),
            Ok(c) => format!("{repo}: stays, {}", provision::cleanup_text(c)),
            Err(e) => format!("{repo}: stays, {e}"),
        }
    };
    rows.iter().map(line).collect()
}

fn plan_lines(plan: &Plan) -> Vec<String> {
    let line = |r: &detached_core::sessions::Row| {
        let repo = crate::util::folder_name(&r.repo);
        let tree = worktree(r.ignored);
        let what = match (&r.tree, &r.branch) {
            (Tree::Kept(why), _) => format!("stays with its branch, {why}"),
            (Tree::Clean, Some(b)) if r.merged => {
                format!("the {tree} and the merged branch {b} go")
            }
            (Tree::Clean, Some(b)) => {
                format!("the {tree} goes, the branch {b} stays because it is not merged")
            }
            (Tree::Clean, None) => format!("the {tree} goes"),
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
    lines.chain([end.to_owned()]).collect()
}

fn remove_clean(trees: Vec<Trees>, cx: &mut App) {
    kernel::spawn(cx, async move |cx| {
        for Trees {
            scope, id, rows, ..
        } in trees
        {
            let errors = remove_trees(&scope, id, rows, cx).await;
            cx.update(|cx| {
                for e in errors {
                    kernel::activity::say(e, true, cx);
                }
            });
        }
    })
    .detach();
}

/// Removes the worktrees without changes and says what went wrong.
pub(in crate::sessions) async fn remove_trees(
    scope: &Scope,
    id: String,
    rows: InspectWorktrees,
    cx: &mut AsyncApp,
) -> Vec<String> {
    let clean =
        |(m, r): (_, std::result::Result<Cleanup, String>)| r.is_ok_and(|c| c.clean()).then_some(m);
    let expected: Vec<_> = rows.into_iter().filter_map(clean).collect();
    if expected.is_empty() {
        return vec![];
    }
    let repos: Vec<_> = expected.iter().map(|m| m.repo.clone()).collect();
    let run = RunWorkset::Change {
        id,
        repos: repos.clone(),
        action: Change::Remove {
            force: false,
            drop_member: false,
            expected,
        },
    };
    let tag = detached_core::backend::random();
    match cx.update(|cx| scope.run_workset(cx, tag, run)).await {
        Ok(done) => {
            let members = done.set.members.into_iter();
            let failed = members.filter(|m| repos.contains(&m.repo));
            let failed = failed.filter_map(|m| m.error);
            done.error.into_iter().chain(failed).collect()
        }
        Err(e) => vec![e.to_string()],
    }
}

fn clear(scope: Scope, chats: Vec<Past>, window: &mut Window, cx: &mut Context<Archive>) {
    crate::spawn_entity_in(window, cx, async move |this, cx| {
        for past in chats {
            let (repo, id) = (past.cwd.clone().unwrap_or_default(), past.id.clone());
            let done = this.update(cx, |_, cx| {
                if scope.id().is_local() {
                    // The folder may be gone, and the scope's edit looks for the chat in it.
                    let agent = crate::chat::provider(&past.provider);
                    return session::delete(Spec::new(agent, &repo, Kind::Chat), id, cx);
                }
                let edit = HistoryEdit {
                    provider: past.provider.clone(),
                    repo,
                    id,
                    archived: None,
                };
                scope.edit_chat_history(cx, edit)
            });
            let Ok(done) = done else { break };
            let done = done.await;
            _ = this.update_in(cx, |_, window, cx| match done {
                Ok(()) if scope.id().is_local() => {
                    crate::chat::forget(&past.id, cx);
                    let gone = |doc: &Doc| {
                        matches!(doc, Doc::PastChat { provider, id, .. }
                            if *provider == past.provider && *id == past.id)
                    };
                    crate::dock::close_docs(gone, window, cx);
                }
                Ok(()) => {}
                Err(e) => kernel::activity::say(e.to_string(), true, cx),
            });
        }
    })
    .detach();
}
