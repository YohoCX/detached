use std::collections::{HashMap, HashSet};

use detached_core::types::{Job, MergeRequest, MrState, Pipeline, PipelineStatus, Stage};
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder,
};
use kernel::doc::Doc;
use kernel::forge as kforge;
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::workspace::Workspace;

use super::{FAMILY, screen_repos, toggle_room};
use crate::{dock, forge};
use ui::key_hints::HintClick;
use ui::theme::{mono, room as room_size};
use ui::{self, Row, Screen, Signal, space, text, theme};

struct CiState {
    pipelines: HashMap<String, (Interest<Vec<Pipeline>>, Subscription)>,
    default_branches: HashMap<String, (Interest<Option<String>>, Subscription)>,
    mrs: HashMap<String, (String, Interest<Option<MergeRequest>>, Subscription)>,
    mr_pipelines: HashMap<String, (u64, Interest<Vec<Pipeline>>, Subscription)>,
    jobs: HashMap<(String, u64), Interest<Vec<Stage>>>,
    collapsed: HashSet<String>,
    show_all: bool,
    _workspace: Subscription,
}

impl CiState {
    fn new(cx: &mut Context<Self>) -> Self {
        let _workspace = Workspace::observe(cx, |this: &mut Self, cx| this.sync(cx));
        let mut this = Self {
            pipelines: HashMap::new(),
            default_branches: HashMap::new(),
            mrs: HashMap::new(),
            mr_pipelines: HashMap::new(),
            jobs: HashMap::new(),
            collapsed: HashSet::new(),
            show_all: false,
            _workspace,
        };
        this.sync(cx);
        this
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let repos = screen_repos(cx);
        let active: HashSet<&str> = repos.iter().map(|r| r.path.as_str()).collect();
        self.pipelines.retain(|p, _| active.contains(p.as_str()));
        self.default_branches
            .retain(|p, _| active.contains(p.as_str()));
        self.mrs.retain(|p, _| active.contains(p.as_str()));
        self.mr_pipelines.retain(|p, _| active.contains(p.as_str()));
        self.jobs.retain(|(p, _), _| active.contains(p.as_str()));
        let scope = Workspace::get(cx).scope().clone();
        for r in &repos {
            self.pipelines.entry(r.path.clone()).or_insert_with(|| {
                let res = kforge::pipelines(cx, scope.clone(), &r.path, None, true);
                let sub = cx.observe(&res, |this: &mut Self, _, cx| this.sync(cx));
                (Interest::shared_view(res, cx), sub)
            });
            self.default_branches
                .entry(r.path.clone())
                .or_insert_with(|| {
                    let res = kforge::default_branch(cx, scope.clone(), &r.path);
                    let sub = cx.observe(&res, |this: &mut Self, _, cx| this.sync(cx));
                    (Interest::shared_view(res, cx), sub)
                });
            let branch_key = Repo::get(cx, &r.path)
                .and_then(Repo::status)
                .and_then(|s| Some(format!("{}\0{}", s.branch.as_ref()?, s.upstream.as_ref()?)));
            match branch_key {
                Some(key) if self.mrs.get(&r.path).is_none_or(|(k, _, _)| k != &key) => {
                    let res = kforge::current_mr(cx, scope.clone(), &r.path, &key);
                    let sub = cx.observe(&res, |this: &mut Self, _, cx| this.sync(cx));
                    self.mrs
                        .insert(r.path.clone(), (key, Interest::shared_view(res, cx), sub));
                }
                None => {
                    self.mrs.remove(&r.path);
                }
                _ => {}
            }
            let mr_num = self.current_mr(&r.path, cx).map(|m| m.number);
            match mr_num {
                Some(num)
                    if self
                        .mr_pipelines
                        .get(&r.path)
                        .is_none_or(|(n, _, _)| *n != num) =>
                {
                    let res = kforge::pipelines(cx, scope.clone(), &r.path, Some(num), false);
                    let sub = cx.observe(&res, |this: &mut Self, _, cx| this.sync(cx));
                    self.mr_pipelines
                        .insert(r.path.clone(), (num, Interest::shared_view(res, cx), sub));
                }
                None => {
                    self.mr_pipelines.remove(&r.path);
                }
                _ => {}
            }
            let visible = self.visible_pipelines(&r.path, cx);
            for p in visible.iter().take(4) {
                self.jobs.entry((r.path.clone(), p.id)).or_insert_with(|| {
                    let res = kforge::jobs(cx, scope.clone(), &r.path, &p.project, p.id);
                    Interest::shared_view(res, cx)
                });
            }
        }
        cx.notify();
    }

    fn toggle_show_all(&mut self, cx: &mut Context<Self>) {
        self.show_all = !self.show_all;
        self.sync(cx);
    }

    fn toggle_repo(&mut self, repo: &str, cx: &mut Context<Self>) {
        if !self.collapsed.remove(repo) {
            self.collapsed.insert(repo.to_owned());
        }
        cx.notify();
    }

    fn ensure_jobs(&mut self, repo: &str, pipeline: &Pipeline, cx: &mut Context<Self>) {
        let key = (repo.to_owned(), pipeline.id);
        if self.jobs.contains_key(&key) {
            return;
        }
        let scope = Workspace::get(cx).scope().clone();
        let res = kforge::jobs(cx, scope, repo, &pipeline.project, pipeline.id);
        self.jobs.insert(key, Interest::shared_view(res, cx));
    }

    fn stages_for(&self, repo: &str, pipeline_id: u64, cx: &App) -> Vec<Stage> {
        self.jobs
            .get(&(repo.to_owned(), pipeline_id))
            .and_then(|i| i.loaded(cx))
            .filter(|r| r.error.is_none())
            .and_then(|r| r.value.clone())
            .unwrap_or_default()
    }

    fn default_branch<'a>(&self, repo: &str, cx: &'a App) -> Option<&'a str> {
        self.default_branches
            .get(repo)
            .and_then(|(i, _)| i.loaded(cx))
            .filter(|r| r.error.is_none())
            .and_then(|r| r.value.as_ref()?.as_deref())
    }

    fn current_mr<'a>(&self, repo: &str, cx: &'a App) -> Option<&'a MergeRequest> {
        self.mrs
            .get(repo)
            .and_then(|(_, i, _)| i.loaded(cx))
            .filter(|r| r.error.is_none())
            .and_then(|r| r.value.as_ref()?.as_ref())
            .filter(|m| m.state == MrState::Open)
    }

    fn all_pipelines<'a>(&self, repo: &str, cx: &'a App) -> &'a [Pipeline] {
        self.pipelines
            .get(repo)
            .and_then(|(i, _)| i.loaded(cx))
            .filter(|r| r.error.is_none())
            .and_then(|r| r.value.as_deref())
            .unwrap_or(&[])
    }

    fn mr_pipelines<'a>(&self, repo: &str, cx: &'a App) -> &'a [Pipeline] {
        self.mr_pipelines
            .get(repo)
            .and_then(|(_, i, _)| i.loaded(cx))
            .filter(|r| r.error.is_none())
            .and_then(|r| r.value.as_deref())
            .unwrap_or(&[])
    }

    fn visible_pipelines(&self, repo: &str, cx: &App) -> Vec<Pipeline> {
        let current_branch = Repo::get(cx, repo)
            .and_then(Repo::status)
            .and_then(|s| s.branch.as_deref());
        select_repo_pipelines(
            self.all_pipelines(repo, cx),
            self.mr_pipelines(repo, cx),
            self.default_branch(repo, cx),
            current_branch,
            self.current_mr(repo, cx),
            self.show_all,
        )
    }

    fn total_pipelines(&self, repo: &str, cx: &App) -> usize {
        select_repo_pipelines(
            self.all_pipelines(repo, cx),
            self.mr_pipelines(repo, cx),
            None,
            None,
            None,
            true,
        )
        .len()
    }

    fn rows(&self, state: &Entity<Self>, cx: &App) -> Vec<Row> {
        let repos = screen_repos(cx);
        let any_total = repos.iter().any(|r| self.total_pipelines(&r.path, cx) > 0);
        if !any_total {
            return Vec::new();
        }
        let mut rows = Vec::new();
        for repo in repos {
            let total = self.total_pipelines(&repo.path, cx);
            let pipes = self.visible_pipelines(&repo.path, cx);
            let expanded = !self.collapsed.contains(&repo.path);
            let count_meta = if !self.show_all && pipes.len() < total {
                format!("{} / {total}", pipes.len())
            } else {
                total.to_string()
            };
            let toggle_state = state.clone();
            let toggle_repo = repo.path.clone();
            let header_signal = pipes.first().map(|p| pipeline_signal(&p.status));
            let mut header = Row::new(repo.name.clone())
                .id(format!("repo\0{}", repo.path))
                .group(expanded)
                .meta(count_meta)
                .open(move |_, cx| {
                    toggle_state.update(cx, |s, cx| s.toggle_repo(&toggle_repo, cx));
                });
            if let Some(sig) = header_signal {
                header = header.signal(sig);
            }
            rows.push(header);
            if !expanded {
                continue;
            }
            for p in pipes {
                let stages = self.stages_for(&repo.path, p.id, cx);
                let primary_job = primary_job(&stages).cloned();
                let open_repo = repo.path.clone();
                let open_project = p.project.clone();
                let pid = p.id;
                let drill_stages = stages.clone();
                let drill_repo = repo.path.clone();
                let drill_project = p.project.clone();
                let mut row = Row::new(format!("#{} · {}", p.id, p.ref_))
                    .id(format!("pipeline\0{}\0{}", repo.path, p.id))
                    .detail(forge::name(&p.status))
                    .meta(p.source.clone())
                    .search(format!("{} {} {}", repo.name, p.ref_, p.id))
                    .signal(pipeline_signal(&p.status))
                    .open(move |window, cx| {
                        ui::overlay::close(window, cx);
                        if let Some(job) = &primary_job {
                            dock::open_doc(
                                Doc::Job {
                                    repo: open_repo.clone(),
                                    project: open_project.clone(),
                                    pipeline: Some(pid),
                                    id: job.id,
                                    name: job.name.clone(),
                                },
                                true,
                                window,
                                cx,
                            );
                        } else {
                            dock::open("pipelines", window, cx);
                        }
                    });
                if !drill_stages.is_empty() {
                    row = row.drill(move |_, _| {
                        jobs_drill_screen(
                            drill_repo.clone(),
                            drill_project.clone(),
                            pid,
                            drill_stages.clone(),
                        )
                    });
                }
                rows.push(row);
            }
        }
        rows
    }

    fn find_pipeline(&self, repo: &str, id: u64, cx: &App) -> Option<Pipeline> {
        self.all_pipelines(repo, cx)
            .iter()
            .chain(self.mr_pipelines(repo, cx))
            .find(|p| p.id == id)
            .cloned()
    }

    fn detail(&mut self, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let mut parts = row.id.split('\0');
        match parts.next() {
            Some("repo") => {
                let Some(repo) = parts.next() else {
                    return div().into_any_element();
                };
                let repo_name = Workspace::get(cx).name_of(repo).to_string();
                let branch = Repo::get(cx, repo)
                    .and_then(Repo::status)
                    .and_then(|s| s.branch.clone());
                let default_branch = self.default_branch(repo, cx).map(str::to_owned);
                let shown = self.visible_pipelines(repo, cx).len();
                let total = self.total_pipelines(repo, cx);
                let show_all = self.show_all;
                let mut meta = Vec::new();
                if let Some(b) = branch {
                    meta.push(format!("branch {b}"));
                }
                if let Some(d) = default_branch {
                    meta.push(format!("default {d}"));
                }
                meta.push(if show_all || shown == total {
                    format!("{total} pipelines")
                } else {
                    format!("{shown} of {total} pipelines shown")
                });
                div()
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .child(
                        div()
                            .text_size(text::title())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(repo_name),
                    )
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(meta.join(" · ")),
                    )
                    .into_any_element()
            }
            Some("pipeline") => {
                let (Some(repo), Some(pid)) = (
                    parts.next(),
                    parts.next().and_then(|s| s.parse::<u64>().ok()),
                ) else {
                    return div().into_any_element();
                };
                let Some(p) = self.find_pipeline(repo, pid, cx) else {
                    return div()
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child(row.label.clone())
                        .into_any_element();
                };
                self.ensure_jobs(repo, &p, cx);
                let stages = self.stages_for(repo, pid, cx);
                let repo_name = Workspace::get(cx).name_of(repo).to_string();
                let short_sha = ui::fmt::short_sha(&p.sha, 8).to_owned();
                let job_row = |stage_name: &str, inline_stage: bool, job: Job| {
                    let doc = Doc::Job {
                        repo: repo.to_owned(),
                        project: p.project.clone(),
                        pipeline: Some(pid),
                        id: job.id,
                        name: job.name.clone(),
                    };
                    let status = forge::name(&job.status);
                    let dur = forge::took(job.duration);
                    let tip = SharedString::from(if dur.is_empty() {
                        format!("{stage_name} / {} · {status}", job.name)
                    } else {
                        format!("{stage_name} / {} · {status} · {dur}", job.name)
                    });
                    let show_stage = inline_stage && !stage_name.eq_ignore_ascii_case(&job.name);
                    let show_status = job.status != PipelineStatus::Success;
                    let stage_label = stage_name.to_owned();
                    let status_color = if job.status == PipelineStatus::Failed {
                        t.fail
                    } else {
                        t.muted
                    };
                    ui::row(("room.ci.job", job.id), false, cx)
                        .test_support()
                        .role(Role::Button)
                        .aria_label(tip.clone())
                        .tooltip(ui::tooltip::for_text(tip))
                        .h(room_size::row())
                        .gap(space::SM)
                        .on_hint_click(move |_, window, cx| {
                            ui::overlay::close(window, cx);
                            dock::open_doc(doc.clone(), true, window, cx);
                        })
                        .child(ui::signal_dot(pipeline_signal(&job.status), cx))
                        .child(
                            div()
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(space::XS)
                                .overflow_hidden()
                                .when(show_stage, |d| {
                                    let prefix = SharedString::from(format!("{stage_label} /"));
                                    d.child(
                                        div()
                                            .flex_none()
                                            .text_size(text::small())
                                            .text_color(t.muted)
                                            .child(prefix.clone().test_text(prefix)),
                                    )
                                })
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(text::small())
                                        .text_color(t.fg)
                                        .child(job.name),
                                ),
                        )
                        .when(show_status, |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .text_size(text::label())
                                    .text_color(status_color)
                                    .child(status.clone().test_text(status)),
                            )
                        })
                        .when(!dur.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .font_family(mono(cx))
                                    .text_size(text::label())
                                    .text_color(t.muted)
                                    .child(dur),
                            )
                        })
                        .into_any_element()
                };
                let stage_els: Vec<AnyElement> = stages
                    .into_iter()
                    .map(|mut stage| {
                        if stage.jobs.len() == 1 {
                            let job = stage.jobs.remove(0);
                            return job_row(&stage.name, true, job);
                        }
                        let stage_name = stage.name;
                        let job_els: Vec<AnyElement> = stage
                            .jobs
                            .into_iter()
                            .map(|job| job_row(&stage_name, false, job))
                            .collect();
                        div()
                            .flex()
                            .flex_col()
                            .gap(space::XXS)
                            .pt(space::XS)
                            .child({
                                let heading = SharedString::from(stage_name.to_uppercase());
                                div()
                                    .px(space::SM)
                                    .text_size(text::label())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.muted)
                                    .child(heading.clone().test_text(heading))
                            })
                            .children(job_els)
                            .into_any_element()
                    })
                    .collect();
                div()
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .child(ui::signal_dot(pipeline_signal(&p.status), cx))
                            .child(
                                div()
                                    .text_size(text::title())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(format!("Pipeline #{}", p.id)),
                            ),
                    )
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(format!(
                                "{repo_name} · {} · {short_sha} · {}",
                                p.ref_,
                                forge::name(&p.status)
                            )),
                    )
                    .child(div().flex().flex_col().gap(space::XXS).children(stage_els))
                    .into_any_element()
            }
            _ => div().into_any_element(),
        }
    }
}

fn is_main_ref(ref_: &str, default_branch: Option<&str>) -> bool {
    matches!(ref_, "main" | "master" | "dev" | "develop")
        || default_branch.is_some_and(|d| ref_ == d)
}

fn is_current_mr_ref(ref_: &str, mr: Option<&MergeRequest>) -> bool {
    let Some(mr) = mr else {
        return false;
    };
    let n = mr.number;
    ref_ == format!("refs/merge-requests/{n}/head")
        || ref_ == format!("refs/merge-requests/{n}/merge")
        || ref_ == format!("refs/pull/{n}/head")
        || ref_ == format!("refs/pull/{n}/merge")
}

fn select_repo_pipelines(
    all: &[Pipeline],
    mr_only: &[Pipeline],
    default_branch: Option<&str>,
    current_branch: Option<&str>,
    current_mr: Option<&MergeRequest>,
    show_all: bool,
) -> Vec<Pipeline> {
    let mut merged: Vec<Pipeline> = Vec::with_capacity(all.len() + mr_only.len());
    let mut seen_ids = HashSet::new();
    let mut mr_ids = HashSet::new();
    for p in mr_only {
        let key = (p.project.host.clone(), p.project.path.clone(), p.id);
        mr_ids.insert(key.clone());
        if seen_ids.insert(key) {
            merged.push(p.clone());
        }
    }
    for p in all {
        let key = (p.project.host.clone(), p.project.path.clone(), p.id);
        if seen_ids.insert(key) {
            merged.push(p.clone());
        }
    }
    merged.sort_by_key(|p| std::cmp::Reverse((p.created, p.id)));
    if show_all {
        return merged;
    }
    let mut seen_refs: HashSet<(String, Option<u64>)> = HashSet::new();
    merged
        .into_iter()
        .filter(|p| {
            let key = (p.project.host.clone(), p.project.path.clone(), p.id);
            let allowed = is_main_ref(&p.ref_, default_branch)
                || current_branch.is_some_and(|b| p.ref_ == b)
                || is_current_mr_ref(&p.ref_, current_mr)
                || mr_ids.contains(&key);
            allowed && seen_refs.insert((p.ref_.clone(), p.workflow_id))
        })
        .collect()
}

fn jobs_drill_screen(
    repo: String,
    project: detached_core::types::Project,
    pipeline: u64,
    stages: Vec<Stage>,
) -> Screen {
    Screen::new("room.ci.jobs", format!("Pipeline #{pipeline} jobs"))
        .open_label("Open log")
        .section("Jobs", move |_| {
            let mut rows = Vec::new();
            for stage in &stages {
                for job in &stage.jobs {
                    let doc = Doc::Job {
                        repo: repo.clone(),
                        project: project.clone(),
                        pipeline: Some(pipeline),
                        id: job.id,
                        name: job.name.clone(),
                    };
                    rows.push(
                        Row::new(job.name.clone())
                            .id(job.id.to_string())
                            .detail(stage.name.clone())
                            .meta(forge::name(&job.status))
                            .signal(pipeline_signal(&job.status))
                            .open(move |window, cx| {
                                ui::overlay::close(window, cx);
                                dock::open_doc(doc.clone(), true, window, cx);
                            }),
                    );
                }
            }
            rows
        })
}

fn primary_job(stages: &[Stage]) -> Option<&Job> {
    stages
        .iter()
        .flat_map(|s| &s.jobs)
        .find(|j| j.status == PipelineStatus::Failed)
        .or_else(|| {
            stages
                .iter()
                .flat_map(|s| &s.jobs)
                .find(|j| matches!(j.status, PipelineStatus::Running | PipelineStatus::Pending))
        })
        .or_else(|| stages.iter().flat_map(|s| &s.jobs).next())
}

fn pipeline_signal(s: &PipelineStatus) -> Signal {
    match s {
        PipelineStatus::Success => Signal::Ready,
        PipelineStatus::Failed => Signal::Fail,
        PipelineStatus::Running | PipelineStatus::Pending => Signal::Pulse,
        _ => Signal::Neutral,
    }
}

pub(crate) fn toggle_ci(window: &mut Window, cx: &mut App) {
    toggle_room(
        "room.ci",
        |cx| {
            let state = cx.new(CiState::new);
            let rows_state = state.clone();
            let detail_state = state.clone();
            let header_state = state.clone();
            let key_state = state.clone();
            Screen::new("room.ci", "CI")
                .action("room.ci")
                .family(FAMILY)
                .empty("No pipelines.")
                .header_extra(move |refocus, _, cx| {
                    let show_all = header_state.read(cx).show_all;
                    let toggle = header_state.clone();
                    let refocus = refocus.clone();
                    let btn = if show_all {
                        ui::button("room.ci.showAll", "Show all pipelines", cx)
                    } else {
                        ui::quiet_button("room.ci.showAll", "Show all pipelines", cx)
                    };
                    btn.test_support()
                        .relative()
                        .role(Role::Button)
                        .aria_label("Show all pipelines")
                        .aria_selected(show_all)
                        .child(ui::anchor("room.ci.showAll"))
                        .on_hint_click(move |_, window, cx| {
                            toggle.update(cx, |s, cx| s.toggle_show_all(cx));
                            window.focus(&refocus, cx);
                        })
                        .into_any_element()
                })
                .section("Pipelines", move |cx| {
                    rows_state.read(cx).rows(&rows_state, cx)
                })
                .detail(move |row, _, cx| detail_state.update(cx, |s, cx| s.detail(row, cx)))
                .screen_key("a", "Show all pipelines", move |_, cx| {
                    key_state.update(cx, |s, cx| s.toggle_show_all(cx));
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

#[cfg(test)]
mod tests {
    use detached_core::types::{
        MergeRequest, MrState, Pipeline, PipelineStatus, Project, Provider,
    };

    use super::select_repo_pipelines;

    fn pipe(id: u64, ref_: &str, created: i64, workflow_id: Option<u64>) -> Pipeline {
        Pipeline {
            id,
            workflow_id,
            project: Project {
                host: "forge.example".into(),
                path: "group/app".into(),
            },
            status: PipelineStatus::Success,
            ref_: ref_.into(),
            sha: "abc12345".into(),
            source: "push".into(),
            created,
            started: None,
            finished: None,
            web_url: String::new(),
            cancellable: false,
            retryable: false,
        }
    }

    fn open_mr(number: u64) -> MergeRequest {
        let project = Project {
            host: "forge.example".into(),
            path: "group/app".into(),
        };
        MergeRequest {
            provider: Provider::Gitlab,
            number,
            title: "MR".into(),
            description: String::new(),
            state: MrState::Open,
            draft: false,
            author: "dev".into(),
            source_project: project.clone(),
            source_branch: "feat".into(),
            target_project: project,
            target_branch: "main".into(),
            base_sha: String::new(),
            start_sha: String::new(),
            head_sha: String::new(),
            labels: vec![],
            reviewers: vec![],
            approved_by: vec![],
            approved: false,
            approvals_required: None,
            has_conflicts: false,
            blocking: None,
            merge_methods: vec![],
            can_delete_source_branch: false,
            auto_merge: false,
            pipeline: None,
            web_url: String::new(),
            project_url: String::new(),
            updated: 0,
        }
    }

    #[test]
    fn select_repo_pipelines_keeps_main_current_and_mr_newest_per_ref_until_show_all() {
        let all = vec![
            pipe(1, "main", 10, None),
            pipe(2, "main", 20, None),
            pipe(3, "dev", 15, None),
            pipe(4, "trunk", 18, None),
            pipe(5, "feat", 12, None),
            pipe(6, "refs/merge-requests/40/head", 25, None),
            pipe(7, "refs/merge-requests/99/head", 30, None),
            pipe(8, "other-branch", 28, None),
        ];
        let mr = open_mr(40);
        let filtered: Vec<u64> =
            select_repo_pipelines(&all, &[], Some("trunk"), Some("feat"), Some(&mr), false)
                .into_iter()
                .map(|p| p.id)
                .collect();
        assert_eq!(filtered, vec![6, 2, 4, 3, 5]);

        let shown_all: Vec<u64> =
            select_repo_pipelines(&all, &[], Some("trunk"), Some("feat"), Some(&mr), true)
                .into_iter()
                .map(|p| p.id)
                .collect();
        assert_eq!(shown_all, vec![7, 8, 6, 2, 4, 3, 5, 1]);
    }
}
