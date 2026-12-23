//! The Council tool: a repository's tasks and the start form.

use detached_core::council::Run;
use kit::basis::{scroll, small, tiny};
use kit::controls::{dot, icon_button};
use kit::patterns::{ListRow, banner, empty, list_row, section};

use super::*;
use crate::repos::{RepoScope, repo_menu};

pub(super) struct List {
    scope: Option<ScopeId>,
    repo_scope: RepoScope,
    pub(super) repo: Option<String>,
    rounds: Option<Interest<Rounds>>,
    form: Option<(Entity<live::Form>, Subscription)>,
    _workspace: Subscription,
}

impl List {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        let mut list = Self {
            scope: None,
            repo_scope: RepoScope::Follow,
            repo: None,
            rounds: None,
            form: None,
            _workspace: Workspace::observe(cx, |v: &mut Self, cx| {
                v.follow(cx);
                cx.notify();
            }),
        };
        list.follow(cx);
        list
    }

    fn set_repo_scope(&mut self, scope: RepoScope, cx: &mut Context<Self>) {
        crate::repos::apply_repo_scope(self, scope, |v| &mut v.repo_scope, Self::follow, cx);
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let workspace = Workspace::get(cx);
        let scope = workspace.scope().id().clone();
        if self.scope.as_ref() != Some(&scope) {
            self.repo_scope = RepoScope::Follow;
        }
        let repo = self.repo_scope.resolve(workspace).map(String::from);
        if self.scope.as_ref() == Some(&scope) && self.repo == repo {
            return;
        }
        self.rounds = repo
            .as_ref()
            .map(|r| Interest::view(kernel::council::rounds(cx, r), cx));
        self.scope = Some(scope);
        self.repo = repo;
        self.form = None;
    }

    /// Opens the start form on the current repo's branch, or closes it.
    fn toggle_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.form.take().is_some() {
            return cx.notify();
        }
        let Some(repo) = self.repo.clone() else {
            return;
        };
        let status = kernel::repo::Repo::get(cx, &repo).and_then(|r| r.status());
        let branch = status.and_then(|s| s.branch.clone()).unwrap_or_default();
        let form = cx.new(|cx| live::Form::new(repo, branch, window, cx));
        let watch = cx.observe(&form, |v: &mut Self, f, cx| {
            if f.read(cx).done {
                v.form = None;
            }
            cx.notify();
        });
        self.form = Some((form, watch));
        cx.notify();
    }
}

/// How the latest round of a task stands.
fn stands(run: &Run) -> (Tone, &'static str) {
    let counts = run.counts();
    if run.participants.iter().any(|p| p.degraded) || !run.warnings.is_empty() {
        (Tone::Waits, "Degraded: an agent failed or warned")
    } else if counts.critical + counts.major > 0 {
        (Tone::Bad, "Critical or major findings")
    } else {
        (Tone::Good, "No critical or major findings")
    }
}

impl List {
    /// The latest round of each task with how many there are, the newest first.
    fn tasks(rounds: &Rounds) -> Vec<(&Run, usize)> {
        let mut tasks: Vec<(&Run, usize)> = Vec::new();
        for run in &rounds.runs {
            match tasks.iter_mut().find(|(r, _)| r.task == run.task) {
                Some((last, n)) => {
                    *n += 1;
                    if (run.started_at, &run.round) > (last.started_at, &last.round) {
                        *last = run;
                    }
                }
                None => tasks.push((run, 1)),
            }
        }
        tasks.sort_by(|(a, _), (b, _)| {
            (b.started_at, &b.round, &a.task).cmp(&(a.started_at, &a.round, &b.task))
        });
        tasks
    }

    fn task_row(&self, run: &Run, n: usize, now: i64, cx: &App) -> ListRow {
        let repo = self.repo.clone().unwrap_or_default();
        let shown = match Workspace::get(cx).shown() {
            Some(Doc::CouncilTask { repo: r, task } | Doc::Council { repo: r, task, .. }) => {
                *r == repo && *task == run.task
            }
            _ => false,
        };
        let ago = match run.started_at {
            0 => String::new(),
            t => format!(" · {}", crate::util::ago_text(t / 1000, now)),
        };
        let facts = format!("{}{ago}", kit::fmt::count(n, "round", "rounds"));
        let (tone, state) = stands(run);
        let task = run.task.clone();
        list_row(
            SharedString::from(format!("council.task.{task}")),
            task.clone(),
        )
        .says(format!("{task} · {facts}"))
        .tip(format!("{task}\n{state}"))
        .leading(dot(tone, state))
        .aside(facts)
        .picked(shown)
        .on_click(move |_, _, cx| {
            let doc = Doc::CouncilTask {
                repo: repo.clone(),
                task: task.clone(),
            };
            Workspace::global(cx).update(cx, |w, cx| w.show(doc, cx));
        })
    }

    fn tasks_by_day(&self, rounds: &Rounds, cx: &App) -> impl IntoElement + use<> {
        let now = crate::util::now();
        let tasks = Self::tasks(rounds);
        let days = ["Today", "Yesterday", "Earlier"].map(|name| {
            let of = tasks
                .iter()
                .filter(|(run, _)| day(run.started_at, now) == name);
            let rows: Vec<_> = of.map(|(run, n)| self.task_row(run, *n, now, cx)).collect();
            let id = SharedString::from(format!("council.day.{name}"));
            (!rows.is_empty()).then(|| section(id, name).rows(rows))
        });
        let faults = rounds.errors.iter().map(|e| {
            div()
                .px(space::SM)
                .child(tiny(e.clone()).tone(Tone::Bad).wraps())
        });
        column()
            .gap(space::MD)
            .children(days.into_iter().flatten())
            .children(faults)
    }

    fn head(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity();
        let pick = move |next, _: &mut Window, cx: &mut App| {
            view.update(cx, |v, cx| v.set_repo_scope(next, cx));
        };
        let repo = repo_menu("council.repo", &self.repo_scope, false, pick, cx);
        let name = match repo {
            Some(repo) => repo.into_any_element(),
            None => small("Council").strong().into_any_element(),
        };
        let reads = |r: &str| Workspace::get(cx).is_read_only(r);
        let new = (!self.repo.as_deref().is_some_and(reads)).then(|| {
            let shown = self.form.is_some();
            let new = button("council.new", if shown { "Cancel" } else { "Start" });
            let new = if shown { new } else { new.main() };
            new.tip("Start a Council on this repository")
                .disabled(self.repo.is_none())
                .on_click(cx.listener(|v, _, window, cx| v.toggle_form(window, cx)))
        });
        let stats = icon_button("council.list.stats", Icon::Chart, "Statistics of roles").on_click(
            cx.listener(|v, _, window, cx| {
                if let Some(repo) = &v.repo {
                    crate::usage::open_council(repo.clone(), window, cx);
                }
            }),
        );
        let refresh = icon_button("council.refresh", Icon::Refresh, "Refresh rounds").on_click(
            cx.listener(|v, _, _, cx| {
                if let Some(r) = &v.rounds {
                    r.refresh(cx);
                }
            }),
        );
        row()
            .id("council.list.header")
            .test_support()
            .flex_none()
            .min_w_0()
            .overflow_hidden()
            .justify_between()
            .gap(space::XS)
            .pl(space::MD)
            .pr(space::SM)
            .py(space::XS)
            .child(div().min_w_0().overflow_hidden().child(name))
            .child(
                row()
                    .flex_none()
                    .gap(space::XS)
                    .child(refresh)
                    .child(stats)
                    .children(new),
            )
    }

    fn body(&self, cx: &Context<Self>) -> AnyElement {
        let Some(interest) = &self.rounds else {
            return empty("Pick a repository.").into_any_element();
        };
        let resource = interest.read(cx);
        match (&resource.value, &resource.error) {
            (Some(rounds), _) if !rounds.runs.is_empty() || !rounds.errors.is_empty() => {
                self.tasks_by_day(rounds, cx).into_any_element()
            }
            (Some(_), _) => {
                empty("Several agents look at a branch, a merge request or a question and check each other's findings.")
                    .into_any_element()
            }
            (None, Some(error)) => empty(error.clone()).into_any_element(),
            (None, None) => empty("Loading rounds…").into_any_element(),
        }
    }
}

impl Render for List {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let stale = self.rounds.as_ref().and_then(|rounds| {
            let resource = rounds.read(cx);
            resource.error.clone().filter(|_| resource.value.is_some())
        });
        let list = column()
            .id("council.list")
            .test_support()
            .size_full()
            .min_h_0()
            .gap(space::XS)
            .child(self.head(cx))
            .children(stale.map(|e| {
                div()
                    .px(space::SM)
                    .child(banner("council.list.stale", e).tone(Tone::Bad))
            }));
        match &self.form {
            Some((form, _)) => list.child(form.clone()),
            None => {
                let body = self.body(cx);
                list.child(scroll("council.rounds", div().px(space::XS).child(body)))
            }
        }
    }
}

/// "Today", "Yesterday" or "Earlier" for a run started at `ms`, in local time.
fn day(ms: i64, now: i64) -> &'static str {
    let date = |t: i64| {
        let tm = detached_core::os::local(t);
        (tm.tm_year, tm.tm_yday)
    };
    match ms / 1000 {
        0 => "Earlier",
        t if date(t) == date(now) => "Today",
        t if date(t) == date(now - 86_400) => "Yesterday",
        _ => "Earlier",
    }
}
