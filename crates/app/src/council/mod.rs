mod api;
mod fix;
pub mod flow;
pub mod live;
mod outcome;
mod round;
mod stats;
mod task;
pub mod timeline;

pub use api::*;

use gpui_kit::base::TestSupportExt;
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

use crate::dock::{self, DocKind};
use crate::files::{DiffOptions, DiffView, Side};
use crate::panel::{self, Shelf, ToolSpec};
use ui::key_hints::HintClick;
use ui::theme::{GAP, mono, space, text};
use ui::{self, theme};

pub fn register(cx: &mut App) {
    panel::register_tool(
        cx,
        ToolSpec {
            name: "council",
            id: "tab.council",
            title: "Council",
            icon: kit::basis::Icon::Conductor,
            shelf: Shelf::Add(40),
            action: None,
            badge: None,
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
        crate::repos::apply_repo_scope(self, scope, |v| &mut v.repo_scope, Self::follow, cx);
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
                            .tooltip(ui::tooltip::for_text(state)),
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
