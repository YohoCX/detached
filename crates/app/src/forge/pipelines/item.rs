use detached_core::types::{Job, JobAction, Pipeline, PipelineAction, PipelineStatus, Stage};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, Context, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Role, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};

use super::super::{color, glyph, name, now, took};
use super::{Pipelines, status, status_word};
use crate::util;
use kernel::doc::{DocRef, Location};
use kernel::nav;
use kernel::resource::Resource;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::{self, Icon, radius, text, theme};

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

impl Pipelines {
    pub(super) fn row(
        &self,
        repo: &str,
        repo_chip: Option<String>,
        row_id: ElementId,
        p: &Pipeline,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let sha = ui::fmt::short_sha(&p.sha, 8).to_string();
        let end = p.finished.unwrap_or_else(now);
        let dur_text = p.started.map(|s| took(Some((end - s).max(0) as u64)));
        let mut meta = p.source.clone();
        if p.created > 0 {
            meta.push_str(&format!(" · {}", util::when(p.created)));
        }
        if let Some(d) = dur_text.as_deref() {
            meta.push_str(&format!(" · {d}"));
        }
        let status_text = status_label(p);
        let subject = self
            .subjects
            .get(&(repo.to_string(), p.sha.clone()))
            .and_then(|s| s.clone());
        let failed = p.status == PipelineStatus::Failed;
        let github = self
            .hosts
            .get(repo)
            .and_then(|hosts| hosts.read(cx).value.as_ref())
            .is_some_and(|hosts| hosts.github.contains(&p.project.host));
        let retry_failed = github && p.retryable && failed;
        let button = |id: &'static str, label: &'static str, a: PipelineAction| {
            let (repo, project, n) = (repo.to_string(), p.project.clone(), p.id);
            let run = move |this: &mut Self, cx: &mut Context<Self>| {
                this.pipeline_action(repo.clone(), project.clone(), n, a.clone(), cx)
            };
            self.act_button(id, label, run, cx)
        };
        let key = (repo.to_string(), p.id);
        let is_expanded = self.expanded.contains(&key);
        let manual_jobs: Vec<Job> = self
            .jobs
            .get(&key)
            .and_then(|(_, _, j)| j.read(cx).value.as_ref())
            .into_iter()
            .flatten()
            .flat_map(|stage| stage.jobs.iter())
            .filter(|j| j.playable)
            .cloned()
            .collect();
        let play_buttons = (!self.read_only).then(|| {
            manual_jobs.into_iter().map(|j| {
                let (repo, project, pid, jid) = (repo.to_string(), p.project.clone(), p.id, j.id);
                let run = move |this: &mut Self, cx: &mut Context<Self>| {
                    this.job_action(repo.clone(), pid, project.clone(), jid, JobAction::Play, cx)
                };
                self.act_button(("pipeline.play", j.id), format!("▶ {}", j.name), run, cx)
            })
        });
        let subject_part = subject
            .as_deref()
            .map(|s| format!(" {s}"))
            .unwrap_or_default();
        let chip_part = repo_chip
            .as_deref()
            .map(|r| format!(" [{r}]"))
            .unwrap_or_default();
        let aria = format!(
            "{}#{} {} {status_text} {sha} {meta}{subject_part}{chip_part}",
            glyph(&p.status),
            p.id,
            p.ref_,
        );
        let row_tip = match &subject {
            Some(s) => format!(
                "#{} {} · {status_text} · {sha} · {meta} · {s}",
                p.id, p.ref_
            ),
            None => format!("#{} {} · {status_text} · {sha} · {meta}", p.id, p.ref_),
        };
        let toggle_repo = repo.to_string();
        let p1 = p.clone();
        div()
            .id(row_id)
            .test_support()
            .role(Role::ListItem)
            .aria_label(aria)
            .flex()
            .items_center()
            .min_w_0()
            .overflow_hidden()
            .gap(ui::space::XS)
            .px(ui::space::MD)
            .py(ui::space::XS)
            .border_b_1()
            .border_color(t.line.opacity(0.4))
            .hover(|s| s.bg(t.hover))
            .child(
                div()
                    .id("toggle")
                    .test_support()
                    .flex()
                    .items_center()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .gap(ui::space::SM)
                    .px(ui::space::XS)
                    .tooltip(ui::tooltip::for_text(row_tip))
                    .on_hint_click(
                        cx.listener(move |this, _, _, cx| this.toggle(&toggle_repo, &p1, cx)),
                    )
                    .child(match is_expanded {
                        true => Icon::Down.size(theme::control::SMALL_ICON),
                        false => Icon::Chevron.size(theme::control::SMALL_ICON),
                    })
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color(&p.status, cx))
                            .child(glyph(&p.status)),
                    )
                    .children(repo_chip.map(|r| ui::repo_chip(r, cx)))
                    .child(
                        div()
                            .flex_none()
                            .whitespace_nowrap()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("#{}", p.id)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .max_w(theme::forge::branch_max())
                            .truncate()
                            .child(p.ref_.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .children(subject),
                    )
                    .when_some(dur_text, |d, dur| {
                        d.child(
                            div()
                                .flex_none()
                                .font_family(theme::mono(cx))
                                .text_size(text::label())
                                .text_color(t.muted)
                                .child(dur),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(ui::space::XXS)
                    .children(play_buttons.into_iter().flatten())
                    .when(!self.read_only && retry_failed, |d| {
                        d.child(button(
                            "retry-failed",
                            "Retry Failed",
                            PipelineAction::RetryFailed,
                        ))
                    })
                    .when(!self.read_only && p.retryable, |d| {
                        d.child(button("retry", "Retry", PipelineAction::Retry))
                    })
                    .when(!self.read_only && p.cancellable, |d| {
                        d.child(button("cancel", "Cancel", PipelineAction::Cancel))
                    }),
            )
    }

    fn job(
        &self,
        repo: &str,
        p: &Pipeline,
        j: &Job,
        inline_stage: Option<(usize, &Stage)>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let duration = took(j.duration);
        let doc = DocRef::Job {
            repo: repo.to_string(),
            project: p.project.clone(),
            pipeline: Some(p.id),
            id: j.id,
            name: j.name.clone(),
        };
        let loc = Location {
            repo: repo.to_string(),
            rev: None,
            path: String::new(),
            line: None,
            doc: Some(doc),
        };
        let scope = self.scope.id().clone();
        let button = |id: &'static str, label: &'static str, a: JobAction| {
            let (repo, project, pid, n) = (repo.to_string(), p.project.clone(), p.id, j.id);
            let run = move |this: &mut Self, cx: &mut Context<Self>| {
                this.job_action(repo.clone(), pid, project.clone(), n, a.clone(), cx)
            };
            self.act_button(id, label, run, cx)
        };
        let indent = if inline_stage.is_some() {
            ui::space::XL
        } else {
            ui::space::XXL
        };
        let inline_name = inline_stage.filter(|(_, g)| !g.name.eq_ignore_ascii_case(&j.name));
        let stage_prefix = inline_name.map(|(i, g)| {
            div()
                .id(("stage", i))
                .test_support()
                .aria_label(format!("{}{}", glyph(&g.status), g.name))
                .flex_none()
                .text_size(text::small())
                .text_color(t.muted)
                .child(format!("{} /", g.name))
        });
        let mut job_tip = match inline_name {
            Some((_, g)) => format!("{} / {} · {}", g.name, j.name, name(&j.status)),
            None => format!("{} · {}", j.name, name(&j.status)),
        };
        if !duration.is_empty() {
            job_tip.push_str(" · ");
            job_tip.push_str(&duration);
        }
        div()
            .id(("job", j.id))
            .test_support()
            .role(Role::ListItem)
            .aria_label(format!("{}{} {duration}", glyph(&j.status), j.name))
            .flex()
            .items_center()
            .min_w_0()
            .overflow_hidden()
            .gap(ui::space::XXS)
            .h(ui::theme::control::height())
            .pl(indent)
            .pr(ui::space::MD)
            .hover(|s| s.bg(t.hover))
            .child(
                div()
                    .id("open")
                    .test_support()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .h_full()
                    .items_center()
                    .gap(ui::space::SM)
                    .px(ui::space::XS)
                    .tooltip(ui::tooltip::for_text(job_tip))
                    .on_hint_click(move |_, w, cx| {
                        if Workspace::get(cx).scope().id() == &scope {
                            nav::visit(cx, &loc);
                            crate::dock::open_companion(loc.clone().into(), true, w, cx);
                        }
                    })
                    .child(status(&j.status, cx))
                    .children(stage_prefix)
                    .child(div().min_w_0().truncate().child(j.name.clone()))
                    .when(j.allow_failure, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .px(ui::space::SM)
                                .border_1()
                                .border_color(t.line)
                                .rounded(radius::KBD)
                                .text_size(text::label())
                                .text_color(t.warning)
                                .whitespace_nowrap()
                                .child("allowed to fail"),
                        )
                    })
                    .child(ui::metric(duration, theme::forge::dur_min(), cx).text_color(t.muted)),
            )
            .when(!self.read_only && j.playable, |d| {
                d.child(button("play", "Play", JobAction::Play))
            })
            .when(!self.read_only && j.retryable, |d| {
                d.child(button("retry", "Retry", JobAction::Retry))
            })
            .when(!self.read_only && j.cancellable, |d| {
                d.child(button("cancel", "Cancel", JobAction::Cancel))
            })
    }

    pub(super) fn expanded(
        &self,
        repo: &str,
        jobs_id: ElementId,
        p: &Pipeline,
        jobs: &Resource<Vec<Stage>>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let sub = || {
            div()
                .flex()
                .items_center()
                .min_w_0()
                .overflow_hidden()
                .gap(ui::space::SM)
                .h(theme::forge::sub_row())
                .pl(ui::space::XL)
                .pr(ui::space::MD)
                .text_size(text::small())
        };
        let error = jobs
            .error
            .as_ref()
            .filter(|_| self.scope.is_connected() || jobs.value.is_none());
        let rows: Vec<AnyElement> = match (&jobs.value, error) {
            (_, Some(e)) => {
                let tip = e.clone();
                vec![
                    sub()
                        .text_color(t.error)
                        .child(
                            div()
                                .id(("jobs.error", p.id))
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .tooltip(ui::tooltip::for_text(tip))
                                .child(e.clone()),
                        )
                        .into_any_element(),
                ]
            }
            (None, None) => vec![
                sub()
                    .text_color(t.muted)
                    .child("Loading…")
                    .into_any_element(),
            ],
            (Some(stages), None) if stages.is_empty() => vec![
                sub()
                    .id(("jobs.empty", p.id))
                    .test_support()
                    .aria_label("No jobs yet")
                    .text_color(t.muted)
                    .child("No jobs yet")
                    .into_any_element(),
            ],
            (Some(stages), None) => stages
                .iter()
                .enumerate()
                .flat_map(|(i, g)| {
                    if let [only] = g.jobs.as_slice() {
                        return vec![self.job(repo, p, only, Some((i, g)), cx).into_any_element()];
                    }
                    let tip = g.name.clone();
                    let stage = sub()
                        .id(("stage", i))
                        .test_support()
                        .aria_label(format!("{}{}", glyph(&g.status), g.name))
                        .text_color(t.muted)
                        .font_weight(FontWeight::SEMIBOLD)
                        .tooltip(ui::tooltip::for_text(tip))
                        .child(
                            div()
                                .flex_none()
                                .text_color(color(&g.status, cx))
                                .child(glyph(&g.status)),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(g.name.clone()))
                        .when(g.jobs.is_empty(), |d| {
                            d.child(div().flex_none().whitespace_nowrap().child("0 jobs"))
                        });
                    let mut out = Vec::with_capacity(1 + g.jobs.len());
                    out.push(stage.into_any_element());
                    out.extend(
                        g.jobs
                            .iter()
                            .map(|j| self.job(repo, p, j, None, cx).into_any_element()),
                    );
                    out
                })
                .collect(),
        };
        div().id(jobs_id).children(rows)
    }
}
