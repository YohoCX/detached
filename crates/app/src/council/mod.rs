mod fix;
pub mod flow;
pub mod live;
mod outcome;
mod round;
mod stats;
mod task;
pub mod timeline;

pub use live::{Prefill, open_form};
pub(crate) use task::open as show_finding;
pub(crate) use task::round_doc;

use std::collections::{HashMap, HashSet};

use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, ClickEvent, Context, Entity, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};
use kernel::calls::ScopeId;
use kernel::council::Rounds;
use kernel::doc::{DiffDoc, Doc};
use kernel::resource::Interest;
use kernel::workspace::Workspace;

use crate::actions::{self, Group, Registration};
use crate::dock::{self, AppSpec, DocKind};
use crate::files::{DiffOptions, DiffView, Side};
use ui::key_hints::HintClick;
use ui::screen::{self, Row, Screen};
use ui::theme::{GAP, mono, space, text};
use ui::{self, Signal, theme};

pub const SCREEN_ID: &str = "council.screen";

pub fn register(cx: &mut App) -> Vec<Registration> {
    dock::register_app(
        cx,
        AppSpec {
            name: "council",
            id: "tab.council",
            title: "Council",
            action: Some("panel.council"),
            view: |_, cx| cx.new(List::new).into(),
            shown: None,
            repo: Some(|v, cx| v.clone().downcast::<List>().ok()?.read(cx).repo.clone()),
        },
    );
    dock::register_doc(cx, "council", round::CouncilDocs);
    dock::register_doc(cx, "council-task", task::TaskDocs);
    dock::register_doc(cx, "council-stats", stats::StatsDocs);
    crate::files::register_plan_council(
        |scope, repo, path, window, cx| {
            open_form(scope, repo, Prefill::Document(path), window, cx);
        },
        cx,
    );
    vec![actions::register(
        cx,
        "panel.council",
        "Council",
        Group::View,
        toggle_screen,
    )]
}

struct CouncilScreenState {
    scope: ScopeId,
    repos: Vec<String>,
    rounds: HashMap<String, Interest<Rounds>>,
    _subs: [Subscription; 2],
}

impl CouncilScreenState {
    fn new(cx: &mut Context<Self>) -> Self {
        let _subs = [
            Workspace::observe(cx, |this: &mut Self, cx| this.sync(cx)),
            kernel::council::live::observe_runs(cx),
        ];
        let mut this = Self {
            scope: Workspace::get(cx).scope().id().clone(),
            repos: Vec::new(),
            rounds: HashMap::new(),
            _subs,
        };
        this.sync(cx);
        this
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        let scope = w.scope().id().clone();
        let repos: Vec<String> = w.session_repos().iter().map(|r| r.path.clone()).collect();
        if scope != self.scope {
            self.scope = scope;
            self.rounds.clear();
        }
        let active: HashSet<&str> = repos.iter().map(String::as_str).collect();
        self.rounds.retain(|r, _| active.contains(r.as_str()));
        for repo in &repos {
            self.rounds
                .entry(repo.clone())
                .or_insert_with(|| Interest::shared_view(kernel::council::rounds(cx, repo), cx));
        }
        self.repos = repos;
        cx.notify();
    }

    fn refresh(&self, cx: &mut Context<Self>) {
        for r in self.rounds.values() {
            r.refresh(cx);
        }
    }

    fn tasks(
        &self,
        only_findings: bool,
        cx: &App,
    ) -> Vec<(String, String, Vec<detached_core::council::Run>)> {
        let mut out = Vec::new();
        for repo in &self.repos {
            let Some(rounds) = self
                .rounds
                .get(repo)
                .and_then(|r| r.read(cx).value.as_ref())
            else {
                continue;
            };
            let mut names: Vec<_> = rounds.runs.iter().map(|r| r.task.clone()).collect();
            names.sort();
            names.dedup();
            for task in names {
                let mut runs: Vec<_> = rounds
                    .runs
                    .iter()
                    .filter(|r| r.task == task)
                    .cloned()
                    .collect();
                runs.sort_by(|a, b| (b.started_at, &b.round).cmp(&(a.started_at, &a.round)));
                let Some(latest) = runs.first() else {
                    continue;
                };
                let counts = latest.counts();
                let degraded =
                    latest.participants.iter().any(|p| p.degraded) || !latest.warnings.is_empty();
                if only_findings && counts.critical + counts.major == 0 && !degraded {
                    continue;
                }
                out.push((repo.clone(), task, runs));
            }
        }
        out.sort_by_key(|(_, _, runs)| {
            std::cmp::Reverse(runs.first().map(|r| (r.started_at, r.round.clone())))
        });
        out
    }

    fn rows(&self, only_findings: bool, cx: &App) -> Vec<Row> {
        let w = Workspace::get(cx);
        let multi = self.repos.len() > 1;
        let now = crate::util::now();
        self.tasks(only_findings, cx)
            .into_iter()
            .map(|(repo, task, runs)| {
                let latest = &runs[0];
                let counts = latest.counts();
                let degraded =
                    latest.participants.iter().any(|p| p.degraded) || !latest.warnings.is_empty();
                let signal = if degraded {
                    Signal::Wait
                } else if counts.critical + counts.major > 0 {
                    Signal::Fail
                } else {
                    Signal::Ready
                };
                let n = runs.len();
                let mut detail = format!("{n} round{}", if n == 1 { "" } else { "s" });
                if counts.critical + counts.major + counts.minor > 0 {
                    detail.push_str(&format!(
                        " · {}C {}M {}m",
                        counts.critical, counts.major, counts.minor
                    ));
                }
                if multi {
                    detail = format!("{} · {detail}", w.name_of(&repo));
                }
                let meta = (latest.started_at > 0)
                    .then(|| crate::util::ago_text(latest.started_at / 1000, now));
                let open_doc = Doc::CouncilTask {
                    repo: repo.clone(),
                    task: task.clone(),
                };
                let drill_repo = repo.clone();
                let drill_task = task.clone();
                let drill_runs = runs.clone();
                let mut row = Row::new(task.clone())
                    .id(format!("{repo}\0{task}"))
                    .detail(detail)
                    .signal(signal)
                    .search(format!("{} {task}", w.name_of(&repo)))
                    .open(move |window, cx| {
                        ui::overlay::close(window, cx);
                        dock::open_doc(open_doc.clone(), true, window, cx);
                    })
                    .drill(move |_, _| {
                        council_rounds_screen(
                            drill_repo.clone(),
                            drill_task.clone(),
                            drill_runs.clone(),
                        )
                    });
                if let Some(meta) = meta {
                    row = row.meta(meta);
                }
                row
            })
            .collect()
    }

    fn detail(&self, row_id: &str, cx: &App) -> AnyElement {
        let Some((repo, task)) = row_id.split_once('\0') else {
            return ui::placeholder("Select a task.", cx).into_any_element();
        };
        let Some((_, _, runs)) = self
            .tasks(false, cx)
            .into_iter()
            .find(|(r, t, _)| r == repo && t == task)
        else {
            return ui::placeholder("No rounds.", cx).into_any_element();
        };
        let t = theme(cx);
        let w = Workspace::get(cx);
        let latest = &runs[0];
        let counts = latest.counts();
        div()
            .flex()
            .flex_col()
            .gap(space::MD)
            .child(
                div()
                    .text_size(text::heading())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.fg)
                    .child(task.to_string()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(w.name_of(repo).to_string())
                    .child("·")
                    .child(format!(
                        "{} round{}",
                        runs.len(),
                        if runs.len() == 1 { "" } else { "s" }
                    ))
                    .child(count_badges(counts, cx)),
            )
            .children(latest.warnings.iter().map(|warn| {
                div()
                    .text_size(text::small())
                    .text_color(t.warning)
                    .child(warn.clone())
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space::XS)
                    .children(runs.iter().map(|run| {
                        let c = run.counts();
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .text_size(text::small())
                            .child(
                                div()
                                    .font_family(mono(cx))
                                    .text_color(t.fg)
                                    .child(run.round.clone()),
                            )
                            .child(count_badges(c, cx))
                    })),
            )
            .into_any_element()
    }
}

fn council_rounds_screen(
    repo: String,
    task: String,
    runs: Vec<detached_core::council::Run>,
) -> Screen {
    Screen::new("council.rounds", task.clone())
        .picker()
        .list_first()
        .open_label("Open round")
        .section("Rounds", move |_| {
            runs.iter()
                .map(|run| {
                    let c = run.counts();
                    let doc = Doc::Council {
                        repo: repo.clone(),
                        task: task.clone(),
                        round: run.round.clone(),
                    };
                    Row::new(run.round.clone())
                        .detail(format!("{}C {}M {}m", c.critical, c.major, c.minor))
                        .open(move |window, cx| {
                            ui::overlay::close(window, cx);
                            dock::open_doc(doc.clone(), true, window, cx);
                        })
                })
                .collect()
        })
}

pub fn toggle_screen(window: &mut Window, cx: &mut App) {
    screen::toggle_with(
        SCREEN_ID,
        |cx| {
            let state = cx.new(CouncilScreenState::new);
            let all_state = state.clone();
            let find_state = state.clone();
            let detail_state = state.clone();
            let refresh_state = state.clone();
            let stats_state = state.clone();
            Screen::new(SCREEN_ID, "Council")
                .action("panel.council")
                .empty("No imported rounds.")
                .open_label("Open task")
                .section("Tasks", move |cx| all_state.read(cx).rows(false, cx))
                .section("Findings", move |cx| find_state.read(cx).rows(true, cx))
                .detail(move |row, _, cx| detail_state.read(cx).detail(&row.id, cx))
                .screen_key("r", "Refresh", move |_, cx| {
                    refresh_state.update(cx, |s, cx| s.refresh(cx));
                })
                .screen_key("s", "Stats", move |window, cx| {
                    if let Some(repo) = stats_state.read(cx).repos.first().cloned() {
                        ui::overlay::close(window, cx);
                        stats::open(&repo, cx);
                    }
                })
                .open_tab("Open as tab", |window, cx| {
                    ui::overlay::close(window, cx);
                    dock::open("council", window, cx);
                })
                .watch(&state)
        },
        window,
        cx,
    );
}

struct List {
    scope: Option<ScopeId>,
    repo_scope: crate::repos::RepoScope,
    repo: Option<String>,
    rounds: Option<Interest<Rounds>>,
    form: Option<(Entity<live::Form>, Subscription)>,
    _workspace: Subscription,
}

impl List {
    fn new(cx: &mut Context<Self>) -> Self {
        let mut list = Self {
            scope: None,
            repo_scope: crate::repos::RepoScope::Follow,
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

    fn set_repo_scope(&mut self, scope: crate::repos::RepoScope, cx: &mut Context<Self>) {
        if self.repo_scope != scope {
            self.repo_scope = scope;
            self.follow(cx);
            cx.notify();
        }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let workspace = Workspace::get(cx);
        let scope = workspace.scope().id().clone();
        if self.scope.as_ref() != Some(&scope) {
            self.repo_scope = crate::repos::RepoScope::Follow;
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

impl Render for List {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let mut rows = vec![];
        let mut error = None;
        let mut message = "Select a repository".to_string();
        if let Some(interest) = &self.rounds {
            let resource = interest.read(cx);
            error = resource.error.clone().filter(|_| resource.value.is_some());
            message = resource.error.clone().unwrap_or_else(|| {
                if resource.loading() {
                    "Loading rounds…"
                } else {
                    "No imported rounds"
                }
                .into()
            });
            if let Some(rounds) = &resource.value {
                let mut tasks: Vec<_> = rounds.runs.iter().map(|r| r.task.clone()).collect();
                tasks.sort();
                tasks.dedup();
                tasks.sort_by_key(|task| {
                    std::cmp::Reverse(
                        rounds
                            .runs
                            .iter()
                            .filter(|r| &r.task == task)
                            .map(|r| (r.started_at, r.round.clone()))
                            .max(),
                    )
                });
                let now = crate::util::now();
                let shown = match Workspace::get(cx).shown() {
                    Some(Doc::CouncilTask { repo, task } | Doc::Council { repo, task, .. })
                        if self.repo.as_deref() == Some(repo.as_str()) =>
                    {
                        Some(task)
                    }
                    _ => None,
                };
                let mut shown_day = "";
                for task in tasks {
                    let mut runs: Vec<_> = rounds.runs.iter().filter(|r| r.task == task).collect();
                    runs.sort_by(|a, b| (b.started_at, &b.round).cmp(&(a.started_at, &a.round)));
                    let Some(run) = runs.first() else { continue };
                    let doc = Doc::CouncilTask {
                        repo: self.repo.clone().unwrap_or_default(),
                        task: task.clone(),
                    };
                    let counts = run.counts();
                    let (color, state) = if run.participants.iter().any(|p| p.degraded)
                        || !run.warnings.is_empty()
                    {
                        (t.warning, "Degraded: an agent failed or warned")
                    } else if counts.critical + counts.major > 0 {
                        (t.error, "Critical or major findings")
                    } else {
                        (t.success, "No critical or major findings")
                    };
                    let ago = match run.started_at {
                        0 => String::new(),
                        t => format!(" · {}", crate::util::ago_text(t / 1000, now)),
                    };
                    let n = runs.len();
                    let label = format!("{task} · {n} rounds{ago}");
                    let count = format!("{n} round{}", if n == 1 { "" } else { "s" });
                    let group = day(run.started_at, now);
                    if group != shown_day {
                        shown_day = group;
                        rows.push(
                            div()
                                .px(space::MD)
                                .pt(space::MD)
                                .pb(space::XS)
                                .text_size(text::label())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.muted)
                                .child(group.to_uppercase())
                                .into_any_element(),
                        );
                    }
                    let row = ui::row(
                        SharedString::from(format!("council.task.{task}")),
                        shown == Some(&task),
                        cx,
                    )
                    .test_support()
                    .aria_label(label)
                    .h(theme::scale(px(28.)))
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        ui::dot(color)
                            .id("state")
                            .tooltip(move |window, cx| Tooltip::new(state).build(window, cx)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(task.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child(format!("{count}{ago}")),
                    )
                    .on_hint_click(move |_, _, cx| {
                        Workspace::global(cx).update(cx, |w, cx| w.show(doc.clone(), cx));
                    });
                    let id = format!("council.in.{task}");
                    rows.push(ui::appear(id, row, 2., ui::motion::FAST).into_any_element());
                }
                rows.extend(rounds.errors.iter().map(|e| {
                    div()
                        .px(space::MD)
                        .text_size(text::small())
                        .text_color(t.error)
                        .child(e.clone())
                        .into_any_element()
                }));
            }
        }
        let picker = crate::repos::repo_picker(
            "council.repo",
            &self.repo_scope,
            false,
            {
                let entity = cx.entity();
                move |next, _, cx| {
                    entity.update(cx, |this, cx| this.set_repo_scope(next, cx));
                }
            },
            window,
            cx,
        );
        div()
            .id("council.list")
            .test_support()
            .flex()
            .flex_col()
            .size_full()
            .child(
                ui::band(div(), cx)
                    .id("council.list.header")
                    .test_support()
                    .flex()
                    .flex_none()
                    .min_w_0()
                    .overflow_hidden()
                    .items_center()
                    .gap(space::XS)
                    .h(theme::council::header_min())
                    .px(space::MD)
                    .mb(space::XS)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(text::title())
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Council"),
                    )
                    .children(picker)
                    .when(
                        !self
                            .repo
                            .as_deref()
                            .is_some_and(|r| Workspace::get(cx).is_read_only(r)),
                        |h| {
                            h.child(
                                ui::titled(
                                    ui::icon_button("council.new", ui::Icon::Plus, cx),
                                    "New run",
                                )
                                .test_support()
                                .on_hint_click(
                                    cx.listener(|v, _, window, cx| v.toggle_form(window, cx)),
                                ),
                            )
                        },
                    )
                    .child(
                        ui::titled(
                            ui::icon_button("council.list.stats", ui::Icon::Chart, cx),
                            "Stats",
                        )
                        .test_support()
                        .on_hint_click(cx.listener(|v, _, _, cx| {
                            if let Some(repo) = &v.repo {
                                stats::open(repo, cx);
                            }
                        })),
                    )
                    .child(
                        ui::titled(
                            ui::icon_button("council.refresh", ui::Icon::Refresh, cx),
                            "Refresh rounds",
                        )
                        .test_support()
                        .on_hint_click(cx.listener(|v, _, _, cx| {
                            if let Some(r) = &v.rounds {
                                r.refresh(cx);
                            }
                        })),
                    ),
            )
            .when_some(error, |d, e| {
                d.child(
                    div()
                        .id("council.list.stale")
                        .test_support()
                        .aria_label(e.clone())
                        .px(GAP)
                        .text_size(text::small())
                        .text_color(t.error)
                        .child(e),
                )
            })
            .when_some(self.form.as_ref().map(|f| f.0.clone()), |d, f| d.child(f))
            .child(
                div()
                    .id("council.rounds")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(space::XS)
                    .pb(space::SM)
                    .when(rows.is_empty(), |d| {
                        d.child(div().px(space::SM).text_color(t.muted).child(message))
                    })
                    .children(rows),
            )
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

fn count_badges(c: detached_core::council::Counts, cx: &App) -> impl IntoElement {
    div().flex().gap(GAP).children(
        [
            (c.critical, "C", theme(cx).error),
            (c.major, "M", theme(cx).warning),
            (c.minor, "m", theme(cx).accent),
        ]
        .into_iter()
        .filter(|(n, _, _)| *n > 0)
        .map(|(n, label, color)| ui::badge(format!("{n}{label}"), color, cx)),
    )
}

/// The second click of a confirm in place: `Cancel`, then `label` as the danger button `id`.
fn confirm(
    id: impl Into<gpui_kit::ElementId>,
    label: &'static str,
    cancel: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    sure: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> gpui_kit::Div {
    div()
        .flex()
        .gap(space::SM)
        .child(
            ui::button("council.confirm.cancel", "Cancel", cx)
                .test_support()
                .on_hint_click(cancel),
        )
        .child(
            ui::danger_button(id, label, cx)
                .test_support()
                .on_hint_click(sure),
        )
}

fn severity(s: &str, cx: &App) -> gpui_kit::Hsla {
    match s {
        "critical" => theme(cx).error,
        "major" => theme(cx).warning,
        _ => theme(cx).accent,
    }
}

fn selection_key(scope: &kernel::calls::ScopeId, repo: &str, task: &str, round: &str) -> String {
    if scope.is_local() {
        format!("council.selection.{repo}.{task}.{round}")
    } else {
        scope.ui_key("council.selection", &[repo, task, round])
    }
}
