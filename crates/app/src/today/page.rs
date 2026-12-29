//! The page: a title in words, the field, then what is not empty.

use std::collections::HashMap;
use std::time::Duration;

use detached_core::api::SessionBase;
use detached_core::types::MrFilter;
use gpui_kit::{
    App, AppContext, Context, Entity, FocusHandle, Focusable, IntoElement, ParentElement, Render,
    Styled, Subscription, Task, Window, div, prelude::FluentBuilder,
};
use kernel::forge::Listed;
use kernel::resource::Interest;
use kernel::waiting::Waiting;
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

const CALM: Duration = Duration::from_secs(20);

#[cfg(test)]
thread_local! {
    static FOLLOWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(super) struct Today {
    pub(super) field: Entity<Field>,
    pub(super) picks: AskPicks,
    /// The mission whose merge into several repositories was asked for once.
    pub(super) confirm: Option<String>,
    pub(super) reviews: HashMap<String, Interest<Listed>>,
    /// By the mission's id.
    pub(super) steps: HashMap<String, NextStep>,
    /// The repositories that are up to date are unfolded.
    pub(super) shows_done: bool,
    working: Entity<work::Working>,
    bases: HashMap<String, Interest<SessionBase>>,
    tasks: Option<(
        kernel::calls::ScopeId,
        Interest<kernel::workset::tasks::Tasks>,
    )>,
    /// Runs while the page is on screen.
    shown: Option<Task<()>>,
    _watch: Vec<Subscription>,
}

impl Today {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let watch = vec![
            Workspace::observe(cx, |this: &mut Self, cx| this.changed(cx)),
            repos::observe_sync(cx),
            cx.observe(&Waiting::global(cx), |this, _, cx| this.redraw(cx)),
            cx.observe(&kernel::settings::Settings::global(cx), |_, _, cx| {
                cx.notify()
            }),
            cx.observe(&kernel::inbox::Messages::global(cx), |this, _, cx| {
                this.redraw(cx)
            }),
            cx.observe_global::<kernel::chat::Chats>(|this, cx| this.redraw(cx)),
            kernel::council::live::observe_all(cx, |this, cx| this.redraw(cx)),
            kernel::council::fixes::observe_all(cx, |this, cx| this.redraw(cx)),
            cx.observe_window_activation(window, |_, window, cx| {
                away::activated(window.is_window_active(), cx);
                cx.notify();
            }),
        ];
        away::activated(true, cx);
        Self {
            field: cx.new(|cx| Field::new(window, cx)),
            picks: AskPicks::default(),
            confirm: None,
            reviews: HashMap::new(),
            steps: HashMap::new(),
            shows_done: false,
            working: cx.new(|_| work::Working::new()),
            bases: HashMap::new(),
            tasks: None,
            shown: None,
            _watch: watch,
        }
    }

    fn redraw(&mut self, cx: &mut Context<Self>) {
        self.working.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        if self.shown.is_some() {
            self.follow(cx);
        }
        self.redraw(cx);
    }

    /// Holds what the page shows from the forge and git, for the missions and repositories there
    /// are now.
    fn follow(&mut self, cx: &mut Context<Self>) {
        #[cfg(test)]
        FOLLOWS.with(|n| n.set(n.get() + 1));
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
        let sets = sets.iter().filter(|s| sessions::has_commits_ahead(s, cx));
        let sets: Vec<_> = sets.collect();
        self.steps
            .retain(|id, _| sets.iter().any(|set| set.id == *id));
        for set in sets {
            let step = self.steps.entry(set.id.clone());
            step.or_insert_with_key(|id| NextStep::of(id, cx));
        }
    }

    /// Keeps the page fresh, and lets go of all it holds once another one is open.
    fn watch(&self, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let mut first = true;
            loop {
                let keep = this.update_in(cx, |this, window, cx| {
                    if !pages::is_open(pages::TODAY, window, cx) {
                        this.reviews.clear();
                        this.steps.clear();
                        this.bases.clear();
                        this.tasks = None;
                        this.shown = None;
                        return false;
                    }
                    if std::mem::take(&mut first) {
                        this.follow(cx);
                    }
                    cx.notify();
                    true
                });
                if !matches!(keep, Ok(true)) {
                    return;
                }
                cx.background_executor().timer(CALM).await;
            }
        })
    }

    fn needs(
        &self,
        needs: &[Need],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut cards = Vec::new();
        for (i, need) in needs.iter().enumerate() {
            let named = i == 0 || needs[i - 1].of != need.of || need.of.is_none();
            cards.extend(self.need(i, need, named, window, cx));
        }
        let head = row()
            .px(space::SM)
            .child(tiny("Needs you").faint())
            .child(tiny(needs.len().to_string()).faint());
        column().gap(space::SM).child(head).children(cards)
    }
}

impl Focusable for Today {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.read(cx).text.focus_handle(cx)
    }
}

impl Render for Today {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.shown.is_none() {
            self.shown = Some(self.watch(window, cx));
        }
        let needs = needs::needs(cx);
        self.picks.retain_waiting(window, cx);
        let cards = (!needs.is_empty()).then(|| self.needs(&needs, window, cx));
        let ready = self.ready(cx);
        let working = work::any_working(cx).then(|| self.working.clone());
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
    use std::collections::BTreeMap;
    use std::rc::Rc;
    use std::sync::Arc;

    use detached_core::adapters::PROVIDERS;
    use detached_core::backend::{Kind, Spec};
    use detached_core::git::testutil::Sandbox;
    use detached_core::sessions::MAIN;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, WindowOptions};
    use kernel::session::{Session, State as RunState};
    use kernel::ui_state;

    use super::*;

    #[gpui_kit::test]
    fn working_ticks_redraw_home_without_running_follow(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let folder = sb.path("ws");
        std::fs::create_dir(&folder).unwrap();
        let repo = folder.display().to_string();
        detached_core::api::add_folder(&sb.state, None, repo.clone()).unwrap();
        let Sandbox { dir, state } = sb;
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            crate::actions::init(cx);
            ui_state::init(dir.path(), cx);
            crate::keymap::bind(&BTreeMap::new(), cx);
            kernel::init(Arc::new(state), cx);
            crate::register(cx);
            crate::appearance::init(cx);
        });
        kernel::wait_until(cx, |cx| {
            kernel::settings::Settings::ready(cx)
                && !Workspace::get(cx).local_id().workspace.is_empty()
        });
        let today_notifies = Rc::new(Cell::new(0usize));
        let working_notifies = Rc::new(Cell::new(0usize));
        let seen_today = today_notifies.clone();
        let seen_working = working_notifies.clone();
        let (window, today, _obs) = cx.update(|cx| {
            let ws = Workspace::get(cx).local_id().workspace.clone();
            let chat = kernel::chat::local(ws, MAIN.into(), repo.clone(), 0, vec![], cx);
            let session = Session::test_session(Spec::new(PROVIDERS[0], &repo, Kind::Chat), cx);
            session.update(cx, |s, _| s.state = RunState::Running);
            chat.update(cx, |c, cx| c.attach_worker(session, cx));
            let (window, today) = gpui_kit::open_window(WindowOptions::default(), cx, |w, cx| {
                cx.new(|cx| Today::new(w, cx))
            })
            .unwrap();
            let working = today.read(cx).working.clone();
            let obs = (
                cx.observe(&today, move |_, _| seen_today.set(seen_today.get() + 1)),
                cx.observe(&working, move |_, _| {
                    seen_working.set(seen_working.get() + 1)
                }),
            );
            (window, today, obs)
        });

        FOLLOWS.with(|n| n.set(0));
        cx.update_window(window, |_, w, cx| w.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
        assert!(cx.read(work::any_working));
        assert!(FOLLOWS.with(|n| n.get()) >= 1);

        FOLLOWS.with(|n| n.set(0));
        today_notifies.set(0);
        working_notifies.set(0);
        for _ in 0..5 {
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
        }
        assert!(
            working_notifies.get() >= 5,
            "working seconds must still tick"
        );
        assert_eq!(
            today_notifies.get(),
            0,
            "1-second ticks must not re-render whole Home"
        );
        assert_eq!(
            FOLLOWS.with(|n| n.get()),
            0,
            "1-second ticks must not re-run Today::follow"
        );
        let _ = today;
    }
}
