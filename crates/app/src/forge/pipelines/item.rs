use detached_core::types::{Job, JobAction, Pipeline, PipelineAction, PipelineStatus, Stage};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};
use kernel::doc::{Doc, DocRef, Location};
use kernel::nav;
use kernel::resource::Resource;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, row, small, tiny};
use kit::controls::{dot, icon_button, tag, tip};
use kit::patterns::{ListRow, list_row};
use kit::tokens::{ICON_SMALL, height, space};

use super::super::job_log::JobLog;
use super::super::mr::beside_chat;
use super::super::{name, now, pipeline_tone};
use super::keys::Held;
use super::{Pipelines, status_word};
use crate::util::{ago, when};

fn clock(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn status_label(p: &Pipeline) -> String {
    if p.status == PipelineStatus::Running
        && let Some(started) = p.started
    {
        return format!("Running {}", clock((now() - started).max(0) as u64));
    }
    status_word(&p.status).into()
}

fn pipeline_ref(ref_: &str) -> SharedString {
    if let Some(rest) = ref_.strip_prefix("refs/merge-requests/")
        && let Some((num, _)) = rest.split_once('/')
    {
        return format!("!{num}").into();
    }
    if let Some(rest) = ref_.strip_prefix("refs/pull/")
        && let Some((num, _)) = rest.split_once('/')
    {
        return format!("#{num}").into();
    }
    ref_.to_owned().into()
}

pub(in super::super) fn status_dot(status: &PipelineStatus) -> AnyElement {
    if *status == PipelineStatus::Skipped {
        return div().flex_none().size(ICON_SMALL).into_any_element();
    }
    let word = status_word(status);
    div()
        .id("status")
        .test_support()
        .aria_label(word)
        .flex_none()
        .child(dot(pipeline_tone(status), word))
        .into_any_element()
}

impl Pipelines {
    pub(super) fn row(
        &self,
        repo: &str,
        repo_name: Option<String>,
        row_id: ElementId,
        p: &Pipeline,
        cx: &Context<Self>,
    ) -> ListRow {
        let sha = kit::fmt::short_sha(&p.sha, 8).to_string();
        let end = p.finished.unwrap_or_else(now);
        let dur_text = p
            .started
            .map(|s| kit::fmt::took(Some((end - s).max(0) as u64)));
        let age_text = (p.created > 0).then(|| ago(p.created, now()));
        let mut meta = p.source.clone();
        if p.created > 0 {
            meta.push_str(&format!(" · {}", when(p.created)));
        }
        if let Some(d) = dur_text.as_deref() {
            meta.push_str(&format!(" · {d}"));
        }
        let status_text = status_label(p);
        let subject = self
            .subjects
            .get(&(repo.to_string(), p.sha.clone()))
            .and_then(|s| s.as_deref())
            .and_then(|s| s.lines().next())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let key = (repo.to_string(), p.id);
        let broken = self.failed_job(&key, cx);
        let line = match (&broken, &subject) {
            (Some(j), Some(s)) => Some(format!("{} failed · {s}", j.name)),
            (Some(j), None) => Some(format!("{} failed", j.name)),
            (None, subject) => subject.clone(),
        };
        let row_tip = match &subject {
            Some(s) => format!(
                "#{} {} · {status_text} · {sha} · {meta} · {s}",
                p.id, p.ref_
            ),
            None => format!("#{} {} · {status_text} · {sha} · {meta}", p.id, p.ref_),
        };
        let is_expanded = self.expanded.contains(&key);
        let age_tone = if is_expanded { Tone::Dim } else { Tone::Faint };
        let trailing = row()
            .flex_none()
            .gap(space::SM)
            .when_some(dur_text, |r, d| {
                r.child(div().flex_none().child(tiny(d).dim()))
            })
            .when_some(age_text, |r, a| {
                r.child(div().flex_none().child(tiny(a).tone(age_tone)))
            });

        let toggle_repo = repo.to_string();
        let p1 = p.clone();
        let mut item_row = list_row(row_id, pipeline_ref(&p.ref_))
            .leading(status_dot(&p.status))
            .tip(row_tip)
            .trailing(trailing)
            .picked(is_expanded)
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(&toggle_repo, &p1, cx)));
        if let Some(name) = repo_name {
            item_row = item_row.folder(format!("{name} · "));
        }
        if let Some(line) = line {
            item_row = item_row.under(line);
        }
        if let Some(j) = &broken {
            let open = self.opens(repo, p, j);
            let tip = format!("Open the log of {}", j.name);
            item_row = item_row.action(
                icon_button("pipeline.log", Icon::Terminal, tip)
                    .on_click(move |_, window, cx| open(window, cx)),
            );
        }
        if !self.read_only {
            item_row = self.pipeline_actions(item_row, repo, p, &key, cx);
        }
        item_row
    }

    /// The first job that made the run fail, once its jobs are read.
    pub(super) fn failed_job(&self, key: &(String, u64), cx: &App) -> Option<Job> {
        let stages = self.jobs.get(key)?.2.read(cx).value.as_ref()?;
        let mut jobs = stages.iter().flat_map(|stage| &stage.jobs);
        jobs.find(|j| j.status == PipelineStatus::Failed && !j.allow_failure)
            .cloned()
    }

    fn pipeline_actions(
        &self,
        mut item_row: ListRow,
        repo: &str,
        p: &Pipeline,
        key: &(String, u64),
        cx: &Context<Self>,
    ) -> ListRow {
        let manual_jobs: Vec<Job> = self
            .jobs
            .get(key)
            .and_then(|(_, _, j)| j.read(cx).value.as_ref())
            .into_iter()
            .flatten()
            .flat_map(|stage| stage.jobs.iter())
            .filter(|j| j.playable)
            .cloned()
            .collect();
        for j in manual_jobs {
            let (r, project, pid, jid) = (repo.to_string(), p.project.clone(), p.id, j.id);
            item_row = item_row.action(
                icon_button(
                    ("pipeline.play", j.id),
                    Icon::Play,
                    format!("Start {}", j.name),
                )
                .disabled(self.busy)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.job_action(r.clone(), pid, project.clone(), jid, JobAction::Play, cx);
                })),
            );
        }
        let github = self
            .hosts
            .get(repo)
            .and_then(|hosts| hosts.read(cx).value.as_ref())
            .is_some_and(|hosts| hosts.github.contains(&p.project.host));
        let act = |id: &'static str, icon: Icon, label: &'static str, a: PipelineAction| {
            let (r, project, n) = (repo.to_string(), p.project.clone(), p.id);
            icon_button(id, icon, label)
                .disabled(self.busy)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pipeline_action(r.clone(), project.clone(), n, a.clone(), cx);
                }))
        };
        if github && p.retryable && p.status == PipelineStatus::Failed {
            item_row = item_row.action(act(
                "retry-failed",
                Icon::Refresh,
                "Retry failed",
                PipelineAction::RetryFailed,
            ));
        }
        if p.retryable {
            item_row = item_row.action(act("retry", Icon::Refresh, "Retry", PipelineAction::Retry));
        }
        if p.cancellable {
            item_row = item_row.action(act("cancel", Icon::Stop, "Cancel", PipelineAction::Cancel));
        }
        item_row
    }

    /// Shows the log of the job `j`.
    pub(super) fn opens(
        &self,
        repo: &str,
        p: &Pipeline,
        j: &Job,
    ) -> impl Fn(&mut Window, &mut App) + 'static + use<> {
        let loc = Location {
            repo: repo.to_string(),
            rev: None,
            path: String::new(),
            line: None,
            doc: Some(DocRef::Job {
                repo: repo.to_string(),
                project: p.project.clone(),
                pipeline: Some(p.id),
                id: j.id,
                name: j.name.clone(),
            }),
        };
        let title: SharedString = j.name.clone().into();
        let scope = self.scope.id().clone();
        move |window, cx| {
            if Workspace::get(cx).scope().id() == &scope {
                if beside_chat(window, cx) {
                    nav::visit(cx, &loc);
                    crate::dock::open_beside(loc.clone().into(), true, window, cx);
                } else {
                    let doc: Doc = loc.clone().into();
                    let view = cx.new(|cx| JobLog::new(doc, cx)).into();
                    crate::pages::push_over(title.clone(), view, None, window, cx);
                }
            }
        }
    }

    fn job(
        &self,
        repo: &str,
        p: &Pipeline,
        j: &Job,
        inline_stage: Option<(usize, &Stage)>,
        cx: &Context<Self>,
    ) -> ListRow {
        let duration = kit::fmt::took(j.duration);
        let open = self.opens(repo, p, j);
        let inline_name = inline_stage.filter(|(_, g)| !g.name.eq_ignore_ascii_case(&j.name));
        let lead = row()
            .flex_none()
            .gap(space::SM)
            .child(status_dot(&j.status))
            .when_some(inline_name, |r, (i, g)| {
                r.child(
                    div()
                        .id(("stage", i))
                        .test_support()
                        .aria_label(g.name.clone())
                        .flex_none()
                        .child(tiny(format!("{} /", g.name)).dim()),
                )
            });
        let mut job_tip = match inline_name {
            Some((_, g)) => format!("{} / {} · {}", g.name, j.name, name(&j.status)),
            None => format!("{} · {}", j.name, name(&j.status)),
        };
        if !duration.is_empty() {
            job_tip.push_str(" · ");
            job_tip.push_str(&duration);
        }
        let trailing = row()
            .flex_none()
            .gap(space::SM)
            .when(j.allow_failure, |r| {
                r.child(tag("allowed to fail").tone(Tone::Waits))
            })
            .when(!duration.is_empty(), |r| {
                r.child(div().flex_none().child(tiny(duration).dim()))
            });
        let mut item_row = list_row(("job", j.id), j.name.clone())
            .leading(lead)
            .tip(job_tip)
            .trailing(trailing)
            .on_click(move |_, window, cx| open(window, cx));
        if !self.read_only {
            let act = |id: &'static str, icon: Icon, label: &'static str, a: JobAction| {
                let (r, project, pid, n) = (repo.to_string(), p.project.clone(), p.id, j.id);
                icon_button(id, icon, label)
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.job_action(r.clone(), pid, project.clone(), n, a.clone(), cx);
                    }))
            };
            if j.playable {
                item_row = item_row.action(act("play", Icon::Play, "Start", JobAction::Play));
            }
            if j.retryable {
                item_row = item_row.action(act("retry", Icon::Refresh, "Retry", JobAction::Retry));
            }
            if j.cancellable {
                item_row = item_row.action(act("cancel", Icon::Stop, "Cancel", JobAction::Cancel));
            }
        }
        item_row
    }

    pub(super) fn expanded(
        &self,
        repo: &str,
        jobs_id: ElementId,
        p: &Pipeline,
        jobs: &Resource<Vec<Stage>>,
        held: &Held,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let sub = || row().h(height::row()).px(space::SM).gap(space::SM);
        let error = jobs
            .error
            .as_ref()
            .filter(|_| self.scope.is_connected() || jobs.value.is_none());
        let rows: Vec<AnyElement> = match (&jobs.value, error) {
            (_, Some(e)) => vec![
                sub()
                    .child(
                        div()
                            .id(("jobs.error", p.id))
                            .flex_1()
                            .min_w_0()
                            .tooltip(tip(e.clone()))
                            .child(small(e.clone()).tone(Tone::Bad)),
                    )
                    .into_any_element(),
            ],
            (None, None) => vec![sub().child(small("Loading…").dim()).into_any_element()],
            (Some(stages), None) if stages.is_empty() => vec![
                sub()
                    .id(("jobs.empty", p.id))
                    .test_support()
                    .aria_label("No jobs yet")
                    .child(small("No jobs yet").dim())
                    .into_any_element(),
            ],
            (Some(stages), None) => stages
                .iter()
                .enumerate()
                .flat_map(|(i, g)| {
                    if let [only] = g.jobs.as_slice() {
                        let job = self.job(repo, p, only, Some((i, g)), cx);
                        return vec![held.row(job, repo, p.id, Some(only.id))];
                    }
                    let stage = sub()
                        .id(("stage", i))
                        .test_support()
                        .aria_label(g.name.clone())
                        .tooltip(tip(g.name.clone()))
                        .child(status_dot(&g.status))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(tiny(g.name.clone()).strong().dim()),
                        )
                        .when(g.jobs.is_empty(), |r| {
                            r.child(div().flex_none().child(tiny("0 jobs").faint()))
                        });
                    let mut out = Vec::with_capacity(1 + g.jobs.len());
                    out.push(stage.into_any_element());
                    out.extend(g.jobs.iter().map(|j| {
                        let job = self.job(repo, p, j, None, cx);
                        div()
                            .pl(space::MD)
                            .child(held.row(job, repo, p.id, Some(j.id)))
                            .into_any_element()
                    }));
                    out
                })
                .collect(),
        };
        column()
            .id(jobs_id)
            .w_full()
            .gap_0()
            .pl(space::LG)
            .pb(space::XS)
            .children(rows)
    }
}
