//! Popup screens for Merge Requests (Leader M) and Pipelines (Leader G).

use std::collections::{HashMap, HashSet};

use detached_core::types::{MergeRequest, MrFilter, MrState, Pipeline, PipelineStatus, Stage};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder,
};
use kernel::calls::ScopeId;
use kernel::doc::{DocRef, Location};
use kernel::forge::{self, Listed};
use kernel::nav;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use ui::screen::{self, Row, Screen};
use ui::{self, Signal, space, text, theme, theme::mono};

use super::mr::{bare_title, location, number};
use super::{color, glyph, name, now, took, tooltip};
use crate::util::ago;
use crate::{actions, dock};

pub const MR_SCREEN_ID: &str = "mrs.screen";
pub const PIPELINES_SCREEN_ID: &str = "pipelines.screen";

const MR_SECTIONS: [(MrFilter, &str); 3] = [
    (MrFilter::Open, "Open"),
    (MrFilter::Mine, "Mine"),
    (MrFilter::ReviewRequested, "Review requested"),
];

fn pipeline_signal(status: Option<&PipelineStatus>) -> Signal {
    match status {
        Some(PipelineStatus::Success) => Signal::Ready,
        Some(PipelineStatus::Failed) => Signal::Fail,
        Some(PipelineStatus::Running | PipelineStatus::Pending | PipelineStatus::Manual) => {
            Signal::Wait
        }
        _ => Signal::Neutral,
    }
}

struct MrScreenState {
    scope: ScopeId,
    repos: Vec<String>,
    mrs: HashMap<(String, usize), Interest<Listed>>,
    jira: crate::jira::JiraKeyCache,
    _workspace: Subscription,
    _settings: Subscription,
}

impl MrScreenState {
    fn new(cx: &mut Context<Self>) -> Self {
        let _workspace = Workspace::observe(cx, |this: &mut Self, cx| this.sync(cx));
        let _settings = cx.observe(&Settings::global(cx), |this: &mut Self, _, cx| {
            let scope = Workspace::get(cx).scope().clone();
            this.jira.sync(&scope, cx);
            cx.notify();
        });
        let mut this = Self {
            scope: Workspace::get(cx).scope().id().clone(),
            repos: Vec::new(),
            mrs: HashMap::new(),
            jira: crate::jira::JiraKeyCache::default(),
            _workspace,
            _settings,
        };
        this.sync(cx);
        this
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let repos: Vec<String> = w.session_repos().iter().map(|r| r.path.clone()).collect();
        if scope.id() != &self.scope {
            self.scope = scope.id().clone();
            self.mrs.clear();
        }
        let active: HashSet<&str> = repos.iter().map(String::as_str).collect();
        self.mrs.retain(|(r, _), _| active.contains(r.as_str()));
        for repo in &repos {
            for (idx, (filter, _)) in MR_SECTIONS.iter().enumerate() {
                self.mrs.entry((repo.clone(), idx)).or_insert_with(|| {
                    Interest::view(forge::mrs(cx, scope.clone(), repo, filter.clone()), cx)
                });
            }
        }
        self.repos = repos;
        self.jira.sync(&scope, cx);
        cx.notify();
    }

    fn refresh(&self, cx: &mut Context<Self>) {
        for interest in self.mrs.values() {
            interest.refresh(cx);
        }
    }

    fn items(&self, section: usize, cx: &App) -> Vec<(String, MergeRequest)> {
        let mut out = Vec::new();
        for repo in &self.repos {
            if let Some(Listed::Mrs(list)) = self
                .mrs
                .get(&(repo.clone(), section))
                .and_then(|i| i.read(cx).value.as_ref())
            {
                for mr in list {
                    out.push((repo.clone(), mr.clone()));
                }
            }
        }
        out.sort_by_key(|(_, m)| std::cmp::Reverse(m.updated));
        out
    }

    fn find(&self, row_id: &str, cx: &App) -> Option<(String, MergeRequest)> {
        let mut parts = row_id.splitn(3, '\0');
        let section: usize = parts.next()?.parse().ok()?;
        let repo = parts.next()?;
        let num: u64 = parts.next()?.parse().ok()?;
        let Listed::Mrs(list) = self
            .mrs
            .get(&(repo.to_owned(), section))?
            .read(cx)
            .value
            .as_ref()?
        else {
            return None;
        };
        list.iter()
            .find(|m| m.number == num)
            .cloned()
            .map(|mr| (repo.to_owned(), mr))
    }

    fn rows(state: Entity<Self>, section: usize, cx: &App) -> Vec<Row> {
        let s = state.read(cx);
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let multi = s.repos.len() > 1;
        let now = now();
        s.items(section, cx)
            .into_iter()
            .map(|(repo, mr)| {
                let num = number(&mr);
                let title = bare_title(&mr).to_string();
                let mut detail = format!(
                    "{} → {} · {}",
                    mr.source_branch, mr.target_branch, mr.author
                );
                if multi {
                    detail = format!("{} · {detail}", w.name_of(&repo));
                }
                let open_repo = repo.clone();
                let open_num = mr.number;
                let mut row = Row::new(format!("{num} {title}"))
                    .id(format!("{section}\0{repo}\0{}", mr.number))
                    .detail(detail)
                    .search(format!(
                        "{num} {} {} {} {}",
                        mr.title, mr.author, mr.source_branch, mr.target_branch
                    ))
                    .open(move |window, cx| {
                        ui::overlay::close(window, cx);
                        let loc = location(open_repo.clone(), open_num);
                        nav::visit(cx, &loc);
                        dock::open_companion(loc.into(), true, window, cx);
                    });
                if mr.updated > 0 {
                    row = row.meta(ago(mr.updated, now));
                }
                if let Some(key) = s
                    .jira
                    .detect_key([mr.source_branch.as_str(), mr.title.as_str()], cx)
                {
                    let st = state.clone();
                    let scope = scope.clone();
                    row = row.badge(move |ix, window, cx| {
                        if !st.read(cx).jira.has_key(&key, cx) {
                            let st = st.clone();
                            let scope = scope.clone();
                            let key = key.clone();
                            window.defer(cx, move |_, cx| {
                                st.update(cx, |s, cx| {
                                    let _ = s.jira.ensure_key(&scope, &key, cx);
                                });
                            });
                        }
                        let chip = st.read(cx).jira.state(&key, cx);
                        crate::jira::issue_chip(
                            ("mrs.screen.jira", ix),
                            &key,
                            &chip,
                            scope.clone(),
                            window,
                            cx,
                        )
                        .into_any_element()
                    });
                }
                if mr.pipeline.is_some() {
                    row = row.signal(pipeline_signal(mr.pipeline.as_ref()));
                }
                row
            })
            .collect()
    }
}

fn mr_detail(
    state: &Entity<MrScreenState>,
    repo: &str,
    mr: &MergeRequest,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let t = theme(cx);
    let (repo_name, scope) = {
        let w = Workspace::get(cx);
        (w.name_of(repo).to_string(), w.scope().clone())
    };
    let jira_chip = state
        .read(cx)
        .jira
        .detect_key([mr.source_branch.as_str(), mr.title.as_str()], cx)
        .map(|key| {
            if !state.read(cx).jira.has_key(&key, cx) {
                let st = state.clone();
                let scope = scope.clone();
                let key = key.clone();
                window.defer(cx, move |_, cx| {
                    st.update(cx, |s, cx| {
                        let _ = s.jira.ensure_key(&scope, &key, cx);
                    });
                });
            }
            let chip = state.read(cx).jira.state(&key, cx);
            crate::jira::issue_chip("mrs.detail.jira", &key, &chip, scope, window, cx)
        });
    let state_text = match mr.state {
        MrState::Open if mr.draft => "Draft",
        MrState::Open => "Open",
        MrState::Merged => "Merged",
        MrState::Closed => "Closed",
    };
    div()
        .flex()
        .flex_col()
        .gap(space::MD)
        .child(
            div()
                .text_size(text::heading())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.fg)
                .child(format!("{} {}", number(mr), mr.title)),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(space::SM)
                .text_size(text::small())
                .text_color(t.muted)
                .child(repo_name)
                .child("·")
                .child(state_text)
                .child("·")
                .child(mr.author.clone())
                .when(mr.updated > 0, |d| {
                    d.child("·").child(ago(mr.updated, now()))
                }),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(space::SM)
                .child(
                    div()
                        .font_family(mono(cx))
                        .text_size(text::small())
                        .text_color(t.fg)
                        .child(format!("{} → {}", mr.source_branch, mr.target_branch)),
                )
                .children(jira_chip),
        )
        .when(!mr.approved_by.is_empty(), |d| {
            d.child(
                div()
                    .text_size(text::small())
                    .text_color(t.success)
                    .child(format!("Approved by {}", mr.approved_by.join(", "))),
            )
        })
        .when_some(mr.pipeline.as_ref(), |d, status| {
            d.child(
                div()
                    .text_size(text::small())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(color(status, cx))
                    .child(format!("{} CI {}", glyph(status), name(status))),
            )
        })
        .into_any_element()
}

pub(super) fn toggle_mrs(window: &mut Window, cx: &mut App) {
    screen::toggle_with(
        MR_SCREEN_ID,
        |cx| {
            let state = cx.new(MrScreenState::new);
            let detail_state = state.clone();
            let refresh_state = state.clone();
            let mut screen = Screen::new(MR_SCREEN_ID, "Merge Requests")
                .action("panel.mergeRequests")
                .empty("No merge requests.")
                .open_label("Open MR");
            for (idx, (_, title)) in MR_SECTIONS.iter().enumerate() {
                let st = state.clone();
                screen = screen.section(*title, move |cx| MrScreenState::rows(st.clone(), idx, cx));
            }
            screen
                .detail(move |row, window, cx| {
                    if let Some((repo, mr)) = detail_state.read(cx).find(&row.id, cx) {
                        mr_detail(&detail_state, &repo, &mr, window, cx)
                    } else {
                        ui::placeholder("Select a merge request.", cx).into_any_element()
                    }
                })
                .screen_key("r", "Refresh", move |_, cx| {
                    refresh_state.update(cx, |s, cx| s.refresh(cx));
                })
                .screen_key("c", "Create MR", |window, cx| {
                    ui::overlay::close(window, cx);
                    actions::dispatch(window, cx, "mr.create");
                })
                .open_tab("Open as tab", |window, cx| {
                    ui::overlay::close(window, cx);
                    dock::open("mrs", window, cx);
                })
                .watch(&state)
        },
        window,
        cx,
    );
}

#[derive(Clone, Copy)]
enum PipeFilter {
    All,
    Running,
    Failed,
}

impl PipeFilter {
    fn matches(self, status: &PipelineStatus) -> bool {
        match self {
            Self::All => true,
            Self::Running => matches!(status, PipelineStatus::Running | PipelineStatus::Pending),
            Self::Failed => matches!(status, PipelineStatus::Failed),
        }
    }
}

struct PipelinesScreenState {
    scope: ScopeId,
    repos: Vec<String>,
    lists: HashMap<String, Interest<Vec<Pipeline>>>,
    jobs: HashMap<(String, u64), Interest<Vec<Stage>>>,
    _workspace: Subscription,
}

impl PipelinesScreenState {
    fn new(cx: &mut Context<Self>) -> Self {
        let _workspace = Workspace::observe(cx, |this: &mut Self, cx| this.sync(cx));
        let mut this = Self {
            scope: Workspace::get(cx).scope().id().clone(),
            repos: Vec::new(),
            lists: HashMap::new(),
            jobs: HashMap::new(),
            _workspace,
        };
        this.sync(cx);
        this
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let repos: Vec<String> = w.session_repos().iter().map(|r| r.path.clone()).collect();
        if scope.id() != &self.scope {
            self.scope = scope.id().clone();
            self.lists.clear();
            self.jobs.clear();
        }
        let active: HashSet<&str> = repos.iter().map(String::as_str).collect();
        self.lists.retain(|r, _| active.contains(r.as_str()));
        self.jobs.retain(|(r, _), _| active.contains(r.as_str()));
        for repo in &repos {
            self.lists.entry(repo.clone()).or_insert_with(|| {
                Interest::shared_view(forge::pipelines(cx, scope.clone(), repo, None, true), cx)
            });
        }
        self.repos = repos;
        cx.notify();
    }

    fn refresh(&self, cx: &mut Context<Self>) {
        for interest in self.lists.values() {
            interest.refresh(cx);
        }
        for interest in self.jobs.values() {
            interest.refresh(cx);
        }
    }

    fn ensure_jobs(&mut self, repo: &str, pipeline: &Pipeline, cx: &mut Context<Self>) {
        let key = (repo.to_owned(), pipeline.id);
        if self.jobs.contains_key(&key) {
            return;
        }
        let scope = Workspace::get(cx).scope().clone();
        let res = forge::jobs(cx, scope, repo, &pipeline.project, pipeline.id);
        self.jobs.insert(key, Interest::shared_view(res, cx));
    }

    fn items(&self, filter: PipeFilter, cx: &App) -> Vec<(String, Pipeline)> {
        let mut out = Vec::new();
        for repo in &self.repos {
            if let Some(list) = self.lists.get(repo).and_then(|i| i.read(cx).value.as_ref()) {
                for p in list {
                    if filter.matches(&p.status) {
                        out.push((repo.clone(), p.clone()));
                    }
                }
            }
        }
        out.sort_by_key(|(_, p)| std::cmp::Reverse(p.created));
        out
    }

    fn find(&self, row_id: &str, cx: &App) -> Option<(String, Pipeline)> {
        let (repo, id_str) = row_id.split_once('\0')?;
        let id: u64 = id_str.parse().ok()?;
        let list = self.lists.get(repo)?.read(cx).value.as_ref()?;
        list.iter()
            .find(|p| p.id == id)
            .cloned()
            .map(|p| (repo.to_owned(), p))
    }

    fn stages(&self, repo: &str, id: u64, cx: &App) -> Option<Vec<Stage>> {
        self.jobs
            .get(&(repo.to_owned(), id))
            .and_then(|i| i.read(cx).value.clone())
    }
}

fn pipeline_duration(p: &Pipeline) -> Option<u64> {
    p.finished
        .zip(p.started)
        .map(|(f, s)| (f - s).max(0) as u64)
}

fn open_job_log(
    repo: String,
    project: detached_core::types::Project,
    pipeline: u64,
    job: detached_core::types::Job,
    window: &mut Window,
    cx: &mut App,
) {
    ui::overlay::close(window, cx);
    let loc = Location {
        repo: repo.clone(),
        rev: None,
        path: String::new(),
        line: None,
        doc: Some(DocRef::Job {
            repo,
            project,
            pipeline: Some(pipeline),
            id: job.id,
            name: job.name,
        }),
    };
    nav::visit(cx, &loc);
    dock::open_companion(loc.into(), true, window, cx);
}

fn pipeline_jobs_screen(
    state: Entity<PipelinesScreenState>,
    repo: String,
    pipeline: Pipeline,
) -> Screen {
    let rows_state = state.clone();
    let repo_rows = repo.clone();
    let id = pipeline.id;
    let project = pipeline.project.clone();
    Screen::new(
        "pipelines.jobs",
        format!("#{} {}", pipeline.id, pipeline.ref_),
    )
    .picker()
    .list_first()
    .empty("Loading jobs…")
    .open_label("Open log")
    .section("Jobs", move |cx| {
        let Some(stages) = rows_state.read(cx).stages(&repo_rows, id, cx) else {
            return vec![];
        };
        let mut rows = Vec::new();
        for stage in stages {
            for job in stage.jobs {
                let r = repo_rows.clone();
                let p = project.clone();
                let j = job.clone();
                let mut row = Row::new(job.name.clone())
                    .detail(stage.name.clone())
                    .signal(pipeline_signal(Some(&job.status)))
                    .open(move |window, cx| {
                        open_job_log(r.clone(), p.clone(), id, j.clone(), window, cx)
                    });
                if job.duration.is_some() {
                    row = row.meta(took(job.duration));
                }
                rows.push(row);
            }
        }
        rows
    })
    .watch(&state)
}

fn pipeline_rows(state: Entity<PipelinesScreenState>, filter: PipeFilter, cx: &App) -> Vec<Row> {
    let w = Workspace::get(cx);
    let multi = state.read(cx).repos.len() > 1;
    let now = now();
    state
        .read(cx)
        .items(filter, cx)
        .into_iter()
        .map(|(repo, p)| {
            let mut detail = name(&p.status).to_string();
            if let Some(dur) = pipeline_duration(&p) {
                detail.push_str(&format!(" · {}", took(Some(dur))));
            }
            if multi {
                detail = format!("{} · {detail}", w.name_of(&repo));
            }
            let open_state = state.clone();
            let open_repo = repo.clone();
            let open_p = p.clone();
            let drill_state = state.clone();
            let drill_repo = repo.clone();
            let drill_p = p.clone();
            let mut row = Row::new(format!("#{} {}", p.id, p.ref_))
                .id(format!("{repo}\0{}", p.id))
                .detail(detail)
                .signal(pipeline_signal(Some(&p.status)))
                .search(format!(
                    "#{} {} {} {}",
                    p.id,
                    p.ref_,
                    p.sha,
                    name(&p.status)
                ))
                .open(move |window, cx| {
                    let job = open_state
                        .read(cx)
                        .stages(&open_repo, open_p.id, cx)
                        .and_then(|stages| {
                            stages
                                .iter()
                                .flat_map(|s| s.jobs.iter())
                                .find(|j| j.status == PipelineStatus::Failed)
                                .or_else(|| stages.iter().flat_map(|s| s.jobs.iter()).next())
                                .cloned()
                        });
                    if let Some(job) = job {
                        open_job_log(
                            open_repo.clone(),
                            open_p.project.clone(),
                            open_p.id,
                            job,
                            window,
                            cx,
                        );
                    } else {
                        ui::overlay::close(window, cx);
                        dock::open("pipelines", window, cx);
                    }
                })
                .drill(move |_, cx| {
                    drill_state.update(cx, |s, cx| s.ensure_jobs(&drill_repo, &drill_p, cx));
                    pipeline_jobs_screen(drill_state.clone(), drill_repo.clone(), drill_p.clone())
                });
            if p.created > 0 {
                row = row.meta(ago(p.created, now));
            }
            row
        })
        .collect()
}

pub(super) fn toggle_pipelines(window: &mut Window, cx: &mut App) {
    screen::toggle_with(
        PIPELINES_SCREEN_ID,
        |cx| {
            let state = cx.new(PipelinesScreenState::new);
            let all_state = state.clone();
            let run_state = state.clone();
            let fail_state = state.clone();
            let detail_state = state.clone();
            let refresh_state = state.clone();
            Screen::new(PIPELINES_SCREEN_ID, "Pipelines")
                .action("panel.pipelines")
                .empty("No pipelines.")
                .open_label("Open")
                .section("All", move |cx| {
                    pipeline_rows(all_state.clone(), PipeFilter::All, cx)
                })
                .section("Running", move |cx| {
                    pipeline_rows(run_state.clone(), PipeFilter::Running, cx)
                })
                .section("Failed", move |cx| {
                    pipeline_rows(fail_state.clone(), PipeFilter::Failed, cx)
                })
                .detail(move |row, _, cx| {
                    let Some((repo, p)) = detail_state.read(cx).find(&row.id, cx) else {
                        return ui::placeholder("Select a pipeline.", cx).into_any_element();
                    };
                    detail_state.update(cx, |s, cx| s.ensure_jobs(&repo, &p, cx));
                    let stages = detail_state.read(cx).stages(&repo, p.id, cx);
                    let t = theme(cx);
                    let w = Workspace::get(cx);
                    let sha = p.sha.get(..8).unwrap_or(&p.sha).to_string();
                    div()
                        .flex()
                        .flex_col()
                        .gap(space::MD)
                        .child(
                            div()
                                .text_size(text::heading())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.fg)
                                .child(format!("#{} {}", p.id, p.ref_)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(space::SM)
                                .text_size(text::small())
                                .text_color(t.muted)
                                .child(
                                    div()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(color(&p.status, cx))
                                        .child(format!("{} {}", glyph(&p.status), name(&p.status))),
                                )
                                .child("·")
                                .child(w.name_of(&repo).to_string())
                                .child("·")
                                .child(div().font_family(mono(cx)).child(sha))
                                .when_some(pipeline_duration(&p), |d, dur| {
                                    d.child("·").child(took(Some(dur)))
                                }),
                        )
                        .map(|d| match stages {
                            None => d.child(ui::loading(cx)),
                            Some(stages) if stages.is_empty() => d.child(
                                div()
                                    .text_size(text::small())
                                    .text_color(t.muted)
                                    .child("No jobs."),
                            ),
                            Some(stages) => {
                                d.children(stages.into_iter().enumerate().map(|(idx, stage)| {
                                    let job_row =
                                        |prefix: Option<&str>, job: detached_core::types::Job| {
                                            let tip = match prefix {
                                                Some(s) => format!(
                                                    "{s} / {} · {}",
                                                    job.name,
                                                    name(&job.status)
                                                ),
                                                None => {
                                                    format!("{} · {}", job.name, name(&job.status))
                                                }
                                            };
                                            div()
                                                .id(("pipelines.screen.job", job.id))
                                                .test_support()
                                                .aria_label(tip.clone())
                                                .flex()
                                                .items_center()
                                                .min_w_0()
                                                .gap(space::SM)
                                                .text_size(text::small())
                                                .tooltip(move |w, cx| tooltip(tip.clone(), w, cx))
                                                .child(ui::signal_dot(
                                                    pipeline_signal(Some(&job.status)),
                                                    cx,
                                                ))
                                                .when_some(prefix, |r, s| {
                                                    r.child(
                                                        div()
                                                            .flex_none()
                                                            .text_color(t.muted)
                                                            .child(format!("{s} /")),
                                                    )
                                                })
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_color(t.fg)
                                                        .child(job.name),
                                                )
                                                .when(job.duration.is_some(), |r| {
                                                    r.child(
                                                        div()
                                                            .flex_none()
                                                            .font_family(mono(cx))
                                                            .text_size(text::label())
                                                            .text_color(t.muted)
                                                            .child(took(job.duration)),
                                                    )
                                                })
                                        };
                                    let mut jobs = stage.jobs;
                                    if jobs.len() == 1
                                        && let Some(job) = jobs.pop()
                                    {
                                        let prefix = (!stage.name.eq_ignore_ascii_case(&job.name))
                                            .then_some(stage.name.as_str());
                                        return job_row(prefix, job).into_any_element();
                                    }
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(space::XS)
                                        .child(
                                            div()
                                                .id(("pipelines.screen.stage", idx))
                                                .test_support()
                                                .aria_label(stage.name.clone())
                                                .text_size(text::label())
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.muted)
                                                .child(stage.name),
                                        )
                                        .children(
                                            jobs.into_iter()
                                                .map(|job| job_row(None, job).pl(space::MD)),
                                        )
                                        .into_any_element()
                                }))
                            }
                        })
                        .into_any_element()
                })
                .screen_key("r", "Refresh", move |_, cx| {
                    refresh_state.update(cx, |s, cx| s.refresh(cx));
                })
                .screen_key("n", "Run pipeline", |window, cx| {
                    ui::overlay::close(window, cx);
                    actions::dispatch(window, cx, "pipeline.run");
                })
                .open_tab("Open as tab", |window, cx| {
                    ui::overlay::close(window, cx);
                    dock::open("pipelines", window, cx);
                })
                .watch(&state)
        },
        window,
        cx,
    );
}
