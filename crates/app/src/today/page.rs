//! The page: a title in words, the field, then what is not empty.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use detached_core::api::SessionBase;
use detached_core::sessions::acceptance::Row;
use detached_core::types::MrFilter;
use gpui_kit::{
    App, AppContext, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    ParentElement, Render, Styled, Subscription, Task, Window, div, prelude::FluentBuilder,
};
use kernel::forge::Listed;
use kernel::resource::Interest;
use kernel::waiting::Waiting;
use kernel::workset::acceptance;
use kernel::workspace::Workspace;
use kit::basis::{column, row, tiny};
use kit::patterns::page;
use kit::tokens::space;

use super::needs::{self, Need};
use super::start::Field;
use super::{away, reviews, work};
use crate::chat::AskPicks;
use crate::sessions::{self, NextStep};
use crate::{pages, repos};

const SECOND: Duration = Duration::from_secs(1);
const CALM: Duration = Duration::from_secs(20);

pub(super) struct Today {
    pub(super) field: Entity<Field>,
    pub(super) picks: AskPicks,
    /// The mission whose merge into several repositories was asked for once.
    pub(super) confirm: Option<String>,
    pub(super) reviews: HashMap<String, Interest<Listed>>,
    pub(super) previews: HashMap<String, Interest<Vec<Row>>>,
    /// By the mission's id.
    pub(super) steps: HashMap<String, NextStep>,
    runs: HashMap<(kernel::calls::ScopeId, String), Subscription>,
    /// The repositories that are up to date are unfolded.
    pub(super) shows_done: bool,
    bases: HashMap<String, Interest<SessionBase>>,
    tasks: Option<(
        kernel::calls::ScopeId,
        Interest<kernel::workset::tasks::Tasks>,
    )>,
    /// Runs while the page is on screen.
    shown: Option<Task<()>>,
    seen: bool,
    _watch: Vec<Subscription>,
}

impl Today {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let watch = vec![
            Workspace::observe(cx, |this: &mut Self, cx| this.changed(cx)),
            repos::observe_sync(cx),
            cx.observe(&Waiting::global(cx), |_, _, cx| cx.notify()),
            cx.observe(&kernel::settings::Settings::global(cx), |_, _, cx| {
                cx.notify()
            }),
            cx.observe(&kernel::inbox::Messages::global(cx), |_, _, cx| cx.notify()),
            cx.observe_global::<kernel::chat::Chats>(|_, cx| cx.notify()),
            kernel::council::live::observe_all(cx, |_, cx| cx.notify()),
            kernel::council::fixes::observe_all(cx, |_, cx| cx.notify()),
            acceptance::observe_all(cx, |_, cx| cx.notify()),
            cx.observe_window_activation(window, |_, _, cx| cx.notify()),
        ];
        Self {
            field: cx.new(|cx| Field::new(window, cx)),
            picks: AskPicks::new(cx.focus_handle(), false),
            confirm: None,
            reviews: HashMap::new(),
            previews: HashMap::new(),
            steps: HashMap::new(),
            runs: HashMap::new(),
            shows_done: false,
            bases: HashMap::new(),
            tasks: None,
            shown: None,
            seen: true,
            _watch: watch,
        }
    }

    pub(super) fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        if self.seen == seen {
            return;
        }
        self.seen = seen;
        self.field.update(cx, |f, cx| f.set_seen(seen, cx));
        if !seen {
            self.shown = None;
            self.runs.clear();
        } else {
            self.follow(cx);
        }
        for r in self.reviews.values_mut() {
            r.hold(seen, cx);
        }
        for p in self.previews.values_mut() {
            p.hold(seen, cx);
        }
        for b in self.bases.values_mut() {
            b.hold(seen, cx);
        }
        for s in self.steps.values() {
            s.set_seen(seen, cx);
        }
        if let Some((_, tasks)) = &mut self.tasks {
            tasks.hold(seen, cx);
        }
        if seen {
            cx.notify();
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        if self.seen {
            self.follow(cx);
        }
        cx.notify();
    }

    /// Holds what the page shows from the forge and git, for the missions and repositories there
    /// are now.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        if !scope.is_connected() {
            return;
        }
        let main = w
            .repos()
            .iter()
            .filter(|r| r.worktree_of.is_none() && !r.read_only);
        let main: Vec<_> = main.map(|r| r.path.clone()).collect();
        let sets: Vec<_> = w
            .sessions()
            .iter()
            .filter(|s| s.visible())
            .cloned()
            .collect();
        if self.tasks.as_ref().is_none_or(|(id, _)| id != scope.id()) {
            let tasks = kernel::workset::tasks::get(cx, scope.clone());
            self.tasks = Some((
                scope.id().clone(),
                Interest::observe_view(tasks, false, |this, cx| this.changed(cx), cx),
            ));
        }
        self.reviews.retain(|repo, _| main.contains(repo));
        for repo in main {
            self.reviews.entry(repo).or_insert_with_key(|repo| {
                let filter = MrFilter::ReviewRequested;
                let list = kernel::forge::mrs(cx, scope.clone(), repo, filter);
                Interest::shared_view(list, cx)
            });
        }
        let members = sets.iter().flat_map(|s| &s.members);
        let members: Vec<_> = members.filter(|m| m.state.usable()).cloned().collect();
        self.bases
            .retain(|path, _| members.iter().any(|m| m.path == *path));
        for member in members {
            self.bases.entry(member.path.clone()).or_insert_with(|| {
                let base = kernel::workset::compare_base(cx, &member);
                Interest::observe_view(base, false, |this, cx| this.changed(cx), cx)
            });
        }
        let mut ahead = HashSet::new();
        let mut runs = HashSet::new();
        let sets = sets.iter().filter(|s| sessions::has_commits_ahead(s, cx));
        let sets: Vec<_> = sets.collect();
        self.steps
            .retain(|id, _| sets.iter().any(|set| set.id == *id));
        for set in sets {
            let step = self.steps.entry(set.id.clone());
            step.or_insert_with_key(|id| NextStep::of(id, cx));
            let key = format!("{}\0{:?}", set.id, set.members);
            self.previews.entry(key.clone()).or_insert_with(|| {
                Interest::shared_view(acceptance::preview(cx, scope.clone(), set), cx)
            });
            ahead.insert(key);
            let run_key = (scope.id().clone(), set.id.clone());
            self.runs.entry(run_key.clone()).or_insert_with(|| {
                let run = acceptance::run(cx, scope.id(), &set.id);
                cx.observe(&run, |_, _, cx| cx.notify())
            });
            runs.insert(run_key);
        }
        self.previews.retain(|key, _| ahead.contains(key));
        self.runs.retain(|key, _| runs.contains(key));
    }

    /// Keeps the page fresh while it is on screen.
    fn watch(&self, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let mut due = cx.background_executor().now();
            loop {
                let pause = this.update_in(cx, |this, window, cx| {
                    if !this.seen || !pages::is_open(pages::TODAY, window, cx) {
                        this.shown = None;
                        return None;
                    }
                    // The seconds of what works only draw; what changes is followed by itself.
                    let now = cx.background_executor().now();
                    if now >= due {
                        this.follow(cx);
                        due = now + CALM;
                    }
                    cx.notify();
                    let works = work::any_working(cx);
                    Some(if works { SECOND } else { CALM })
                });
                let Ok(Some(pause)) = pause else { return };
                cx.background_executor().timer(pause).await;
            }
        })
    }

    fn needs(&self, needs: &[Need], cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut cards = Vec::new();
        for (i, need) in needs.iter().enumerate() {
            let named = i == 0 || needs[i - 1].of != need.of || need.of.is_none();
            cards.extend(self.need(i, need, named, cx));
        }
        let head = row()
            .px(space::SM)
            .child(tiny("Needs you").faint())
            .child(tiny(needs.len().to_string()).faint());
        let list = column().track_focus(self.picks.focus());
        list.gap(space::SM).child(head).children(cards)
    }
}

impl Focusable for Today {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.read(cx).text.focus_handle(cx)
    }
}

impl Render for Today {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.seen && self.shown.is_none() {
            self.shown = Some(self.watch(window, cx));
        }
        let needs = needs::needs(cx);
        self.picks.retain_waiting(cx);
        let cards = (!needs.is_empty()).then(|| self.needs(&needs, cx));
        let ready = self.ready(cx);
        let working = work::working(cx);
        let reviews = reviews::section_of(&self.reviews, cx);
        let away = away::section_of(cx);
        let repositories = self.repositories(cx);
        page("today", needs::title(&needs))
            .child(div().pb(space::SM).child(self.field.clone()))
            .children(cards)
            .children(ready)
            .children(working)
            .children(reviews)
            .children(away)
            .children(repositories)
            .map(|page| div().size_full().child(page))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use detached_core::git::testutil::Sandbox;
    use detached_core::sessions;
    use gpui_kit::TestAppContext;

    use super::*;

    #[gpui_kit::test]
    fn today_redraws_when_a_missions_acceptance_run_changes(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        sb.state
            .add_folder(Some(ws.clone()), repo.display().to_string())
            .unwrap();
        let tree = sb.path("retry");
        let checkout = tree.display().to_string();
        sb.git(&repo, &["worktree", "add", "-qb", "retry", &checkout]);
        sb.commit(&tree, "work.txt", "done\n", "Work");
        let set = sessions::adopt(&sb.state, &ws, "Retry payments", &[checkout]).unwrap();
        let Sandbox { dir: _dir, state } = sb;

        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            crate::actions::init(cx);
            kernel::ui_state::install(Default::default(), cx);
            cx.set_global(kernel::plugins::CatalogSource {
                url: String::new(),
                key: String::new(),
            });
            kernel::init(Arc::new(state), cx);
            crate::register(cx);
        });
        kernel::wait_until(cx, |cx| {
            kernel::settings::Settings::global(cx)
                .read(cx)
                .revision()
                .is_some()
                && !kernel::invalidate::rescanning(cx)
        });

        let (base, cx) = cx.add_window_view(|window, cx| {
            let today = cx.new(|cx| Today::new(window, cx));
            gpui_kit::base::Root::new(today, window, cx)
        });
        let today = cx.update(|_, cx| base.read(cx).view().clone().downcast::<Today>().unwrap());
        let started = Instant::now();
        loop {
            today.update(cx, |t, cx| t.follow(cx));
            cx.run_until_parked();
            if cx.read(|cx| today.read(cx).steps.contains_key(&set.id)) {
                break;
            }
            assert!(
                started.elapsed() < detached_core::testutil::scaled(Duration::from_secs(30)),
                "timed out waiting for Today to track mission"
            );
            let tick = cx.executor().timer(Duration::from_millis(10));
            cx.foreground_executor().block_test(tick);
        }

        let hits = Rc::new(Cell::new(0usize));
        let count = hits.clone();
        let _obs = cx.update(|_, cx| cx.observe(&today, move |_, _| count.set(count.get() + 1)));
        let scope = cx.read(|cx| Workspace::get(cx).local_id().clone());

        for running in [true, false] {
            hits.set(0);
            cx.update(|_, cx| {
                acceptance::run(cx, &scope, &set.id).update(cx, |run, cx| {
                    run.running = running;
                    cx.notify();
                });
            });
            cx.run_until_parked();
            assert!(
                hits.get() > 0,
                "Today did not redraw when acceptance run changed (running={running})"
            );
        }
        cx.update(|_, cx| kernel::end(cx));
    }
}
