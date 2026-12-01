//! Event popover anchored to a right-rail event row (no scrim): compressed CI failures with
//! Full log toggle, Council finding with Fix/Defer, stale doc with Update/Ignore, or log details.

use detached_core::council::record::Disposition;
use detached_core::council::track;
use detached_core::types::{Job, PipelineStatus};
use gpui_kit::base::{SelectableText, TestSupportExt};
use gpui_kit::{
    AnyElement, App, AppContext, ClipboardItem, Context, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Pixels, Point, Render, StatefulInteractiveElement, Styled, Task,
    Window, div, prelude::FluentBuilder,
};
use kernel::activity::Activity;
use kernel::calls::{CouncilAction, CouncilRef};
use kernel::doc::Doc;
use kernel::waiting::{Entry, Kind as WaitingKind};
use kernel::workspace::Workspace;

use crate::shell::data::{self, CiFailureEvent, CouncilFindingEvent, RailEvent, RailEventKind};
use crate::shell::rails::section_label;
use crate::ui::key_hints::HintClick;
use crate::ui::overlay::{Kind, Layer};
use crate::ui::theme::{mono, segment};
use crate::ui::{self, space, text, theme};
use crate::{chat, council, dock, util};

pub(crate) const ID: &str = "popup.event";

enum CiLogState {
    Loading,
    Loaded {
        job: Option<Job>,
        compressed: String,
        full: String,
    },
    Error(String),
}

pub(crate) struct EventPopover {
    event: RailEvent,
    ci_log: Option<CiLogState>,
    show_full_log: bool,
    _load: Task<()>,
}

async fn ci_log(
    ci: CiFailureEvent,
    cx: &mut gpui_kit::AsyncApp,
) -> detached_core::error::Result<(Option<Job>, String)> {
    let project = &ci.pipeline.project;
    let stages = cx
        .update(|cx| {
            ci.scope
                .pipeline_jobs(cx, ci.repo.clone(), project.clone(), ci.pipeline.id)
        })
        .await?;
    let job = stages
        .into_iter()
        .flat_map(|s| s.jobs)
        .find(|j| j.status == PipelineStatus::Failed);
    let mut raw = String::new();
    if let Some(job) = &job {
        let mut offset = 0;
        loop {
            let chunk = cx
                .update(|cx| {
                    ci.scope
                        .job_log(cx, ci.repo.clone(), project.clone(), job.id, offset)
                })
                .await?;
            raw.push_str(&chunk.text);
            if !chunk.more {
                break;
            }
            offset = chunk.next;
        }
    }
    Ok((job, raw))
}

impl EventPopover {
    fn new(event: RailEvent, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            event,
            ci_log: None,
            show_full_log: false,
            _load: Task::ready(()),
        };
        if let RailEventKind::CiFailure(ci) = &this.event.kind {
            this.load_ci_log(ci.clone(), cx);
        }
        this
    }

    fn load_ci_log(&mut self, ci: CiFailureEvent, cx: &mut Context<Self>) {
        self.ci_log = Some(CiLogState::Loading);
        self._load = cx.spawn(async move |this, cx| {
            let res = ci_log(ci, cx).await;
            this.update(cx, |v, cx| {
                v.ci_log = Some(match res {
                    Ok((job, raw)) => {
                        let compressed = if raw.trim().is_empty() {
                            "No failure log output available.".into()
                        } else {
                            data::compress_ci_log(&raw)
                        };
                        CiLogState::Loaded {
                            job,
                            compressed,
                            full: raw,
                        }
                    }
                    Err(e) => CiLogState::Error(e.to_string()),
                });
                cx.notify();
            })
            .ok();
        });
    }

    fn header_title(&self) -> String {
        match &self.event.kind {
            RailEventKind::CiFailure(ci) => format!("CI failed · #{}", ci.pipeline.id),
            RailEventKind::CouncilFinding(c) => {
                format!(
                    "Council finding {} · {}:{}",
                    c.finding.id, c.finding.file, c.finding.line
                )
            }
            RailEventKind::StaleDoc(_) => self.event.label.clone(),
            RailEventKind::Log(_) => "Event".into(),
        }
    }

    fn render_header(&self, cx: &App) -> AnyElement {
        let t = theme(cx);
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(space::MD)
            .child(ui::signal_dot(self.event.signal, cx))
            .child(
                div()
                    .id("event.popover.title")
                    .test_support()
                    .aria_label(self.header_title())
                    .min_w_0()
                    .truncate()
                    .text_size(text::title())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.fg)
                    .child(self.header_title()),
            )
            .into_any_element()
    }

    fn render_ci(&self, ci: &CiFailureEvent, cx: &mut Context<Self>) -> (AnyElement, AnyElement) {
        let t = theme(cx);
        let age = util::age(util::now() - self.event.at);
        let job_name = match &self.ci_log {
            Some(CiLogState::Loaded { job: Some(j), .. }) => format!(" · {}", j.name),
            _ => String::new(),
        };
        let meta = format!(
            "{} · {} · {}{} · {age}",
            ci.session_label, ci.repo_name, ci.pipeline.ref_, job_name
        );

        let content: AnyElement = match &self.ci_log {
            None | Some(CiLogState::Loading) => div()
                .id("event.popover.ciLoading")
                .test_support()
                .text_size(text::small())
                .text_color(t.muted)
                .child("Loading failure log…")
                .into_any_element(),
            Some(CiLogState::Error(e)) => div()
                .text_size(text::small())
                .text_color(t.fail)
                .child(e.clone())
                .into_any_element(),
            Some(CiLogState::Loaded {
                compressed, full, ..
            }) => div()
                .flex()
                .flex_col()
                .gap(space::SM)
                .child(section_label("Compressed failures", cx))
                .child(
                    ui::card_inset(div(), cx)
                        .id("event.popover.ciCompressed")
                        .test_support()
                        .aria_label(compressed.clone())
                        .max_h(space::PAGE * 5.)
                        .overflow_y_scroll()
                        .p(space::MD)
                        .font_family(mono(cx))
                        .text_size(text::label())
                        .text_color(t.fg)
                        .child(SelectableText::new(
                            "event.ci.compressed",
                            compressed.clone(),
                        )),
                )
                .when(self.show_full_log && !full.is_empty(), |d| {
                    d.child(section_label("Full log", cx)).child(
                        ui::card_inset(div(), cx)
                            .id("event.popover.ciFullLog")
                            .test_support()
                            .aria_label(full.clone())
                            .max_h(space::PAGE * 6.)
                            .overflow_y_scroll()
                            .p(space::MD)
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(SelectableText::new("event.ci.full", full.clone())),
                    )
                })
                .into_any_element(),
        };

        let body = div()
            .flex()
            .flex_col()
            .gap(space::MD)
            .child(
                div()
                    .font_family(mono(cx))
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(meta),
            )
            .child(
                ui::card(div(), cx)
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .p(space::LG)
                    .child(content),
            )
            .into_any_element();

        let job_doc = match &self.ci_log {
            Some(CiLogState::Loaded { job: Some(j), .. }) => Some(Doc::Job {
                repo: ci.repo.clone(),
                project: ci.pipeline.project.clone(),
                pipeline: Some(ci.pipeline.id),
                id: j.id,
                name: j.name.clone(),
            }),
            _ => None,
        };
        let url = match &self.ci_log {
            Some(CiLogState::Loaded { job: Some(j), .. }) if !j.web_url.is_empty() => {
                j.web_url.clone()
            }
            _ => ci.pipeline.web_url.clone(),
        };
        let prompt_summary = match &self.ci_log {
            Some(CiLogState::Loaded { compressed, .. }) => compressed.clone(),
            _ => format!(
                "Pipeline #{} failed on {}",
                ci.pipeline.id, ci.pipeline.ref_
            ),
        };
        let scope = ci.scope.id().clone();
        let can_send = ci.scope.is_connected();
        let send_repo = ci.repo.clone();
        let pid = ci.pipeline.id;
        let toggle_label = if self.show_full_log {
            "Hide log"
        } else {
            "Full log"
        };
        let foot = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(space::SM)
            .child(
                ui::quiet_button("event.popover.fullLog", toggle_label, cx)
                    .test_support()
                    .h(segment::height())
                    .on_hint_click(cx.listener(|this, _, _, cx| {
                        this.show_full_log = !this.show_full_log;
                        cx.notify();
                    })),
            )
            .when(!url.is_empty(), |f| {
                f.child(
                    ui::quiet_button("event.popover.ciBrowser", "Browser", cx)
                        .test_support()
                        .h(segment::height())
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                )
            })
            .when_some(job_doc, |f, doc| {
                let scope = scope.clone();
                f.child(
                    ui::quiet_button("event.popover.openJob", "Open tab", cx)
                        .test_support()
                        .h(segment::height())
                        .on_hint_click(move |_, w, cx| {
                            if Workspace::get(cx).scope().id() != &scope {
                                return;
                            }
                            crate::shell::close_overlay(w, cx);
                            crate::shell::enter_session(w, cx);
                            dock::open_doc(doc.clone(), true, w, cx);
                        }),
                )
            })
            .when(can_send, |foot| {
                foot.child(
                    ui::primary_button("event.popover.ciSend", "Send to chat", cx)
                        .test_support()
                        .h(segment::height())
                        .px(space::LG)
                        .on_hint_click(move |_, w, cx| {
                            if Workspace::get(cx).scope().id() != &scope {
                                return;
                            }
                            let prompt = format!(
                                "Investigate CI failure in pipeline #{pid}:\n```\n{prompt_summary}\n```"
                            );
                            crate::shell::close_overlay(w, cx);
                            crate::shell::enter_session(w, cx);
                            chat::ask(send_repo.clone(), prompt, cx);
                        }),
                )
            })
            .into_any_element();

        (body, foot)
    }

    fn render_council(&self, c: &CouncilFindingEvent, cx: &App) -> (AnyElement, AnyElement) {
        let t = theme(cx);
        let badge = if c.verified { " · verified" } else { "" };
        let meta = format!(
            "{} · {} · {} / {}{badge}",
            c.session_label, c.repo_name, c.task, c.round
        );
        let body = div()
            .flex()
            .flex_col()
            .gap(space::MD)
            .child(
                div()
                    .font_family(mono(cx))
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(meta),
            )
            .child(
                ui::card(div(), cx)
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .p(space::LG)
                    .child(
                        div()
                            .text_size(text::body())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(c.finding.title.clone()),
                    )
                    .when(!c.finding.body.is_empty(), |card| {
                        card.child(
                            div()
                                .text_size(text::small())
                                .text_color(t.muted)
                                .child(c.finding.body.clone()),
                        )
                    })
                    .when(!c.finding.fix.is_empty(), |card| {
                        card.child(
                            ui::card_inset(div(), cx)
                                .p(space::MD)
                                .font_family(mono(cx))
                                .text_size(text::label())
                                .text_color(t.fg)
                                .child(c.finding.fix.clone()),
                        )
                    }),
            )
            .into_any_element();

        let run = CouncilRef {
            repo: c.repo.clone(),
            task: c.task.clone(),
            run: c.round.clone(),
        };
        let finding = c.finding.clone();
        let scope = c.scope.clone();
        let fix_scope = scope.id().clone();
        let (f_repo, f_task, f_round, f_id) = (
            c.repo.clone(),
            c.task.clone(),
            c.round.clone(),
            c.finding.id.clone(),
        );
        let foot = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(space::SM)
            .child(
                ui::quiet_button("event.popover.defer", "Defer", cx)
                    .test_support()
                    .h(segment::height())
                    .on_hint_click(move |_, w, cx| {
                        let row = track::techdebt(&finding, &run.run);
                        cx.write_to_clipboard(ClipboardItem::new_string(row));
                        let task = scope.council_action(
                            cx,
                            run.clone(),
                            CouncilAction::Dispose {
                                finding: finding.id.clone(),
                                disposition: Disposition::Deferred,
                                reason: None,
                            },
                        );
                        cx.spawn(async move |cx| {
                            let res = task.await;
                            cx.update(|cx| match res {
                                Ok(()) => Activity::global(cx).update(cx, |a, cx| {
                                    a.say("Finding deferred; TECHDEBT row copied", false, cx)
                                }),
                                Err(e) => Activity::global(cx)
                                    .update(cx, |a, cx| a.say(e.to_string(), true, cx)),
                            });
                        })
                        .detach();
                        crate::shell::close_overlay(w, cx);
                    }),
            )
            .child(
                ui::primary_button("event.popover.fix", "Fix", cx)
                    .test_support()
                    .h(segment::height())
                    .px(space::LG)
                    .on_hint_click(move |_, w, cx| {
                        if Workspace::get(cx).scope().id() != &fix_scope {
                            return;
                        }
                        crate::shell::close_overlay(w, cx);
                        crate::shell::enter_session(w, cx);
                        council::show_finding(&f_repo, &f_task, &f_round, Some(&f_id), cx);
                    }),
            )
            .into_any_element();

        (body, foot)
    }

    fn render_stale_doc(&self, entry: &Entry, cx: &App) -> (AnyElement, AnyElement) {
        let t = theme(cx);
        let WaitingKind::Doc { path, details, .. } = &entry.kind else {
            return (
                ui::placeholder("This document is up to date.", cx).into_any_element(),
                div().into_any_element(),
            );
        };
        let body = ui::card(div(), cx)
            .id("event.popover.docDetails")
            .test_support()
            .aria_label(data::stale_detail(details))
            .flex()
            .flex_col()
            .gap(space::SM)
            .p(space::LG)
            .child(data::stale_detail(details))
            .when(!details.covers.is_empty(), |card| {
                card.child(
                    ui::card_inset(div(), cx)
                        .px(space::MD)
                        .py(space::SM)
                        .font_family(mono(cx))
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(details.covers.join(" · ")),
                )
            })
            .into_any_element();
        let (repo, path) = (crate::waiting::repo_key(entry), path.clone());
        let update = entry.clone();
        let foot = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(space::SM)
            .child(
                ui::quiet_button("event.popover.ignore", "Ignore", cx)
                    .test_support()
                    .h(segment::height())
                    .on_hint_click(move |_, w, cx| {
                        crate::shell::ignore_stale_doc(repo.clone(), path.clone(), w, cx);
                        crate::shell::close_overlay(w, cx);
                    }),
            )
            .child(
                ui::primary_button("event.popover.update", "Update doc", cx)
                    .test_support()
                    .h(segment::height())
                    .px(space::LG)
                    .on_hint_click(move |_, w, cx| {
                        crate::shell::close_overlay(w, cx);
                        data::update_stale_doc(&update, cx);
                    }),
            )
            .into_any_element();

        (body, foot)
    }

    fn render_log(&self, logged: &kernel::activity::Logged, cx: &App) -> (AnyElement, AnyElement) {
        let t = theme(cx);
        let age = util::age(util::now() - logged.at);
        let body = div()
            .flex()
            .flex_col()
            .gap(space::MD)
            .child(
                div()
                    .font_family(mono(cx))
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(format!("{:?} · {age}", logged.level)),
            )
            .child(
                ui::card(div(), cx)
                    .id("popover.log")
                    .p(space::LG)
                    .max_h(space::PAGE * 6.)
                    .overflow_y_scroll()
                    .text_size(text::small())
                    .text_color(t.fg)
                    .child(SelectableText::new("event.log.text", logged.text.clone())),
            )
            .into_any_element();

        let text = logged.text.clone();
        let foot = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(space::SM)
            .child(
                ui::quiet_button("event.popover.copy", "Copy", cx)
                    .test_support()
                    .h(segment::height())
                    .on_hint_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    }),
            )
            .child(
                ui::primary_button("event.popover.openEvents", "Open Events", cx)
                    .test_support()
                    .h(segment::height())
                    .px(space::LG)
                    .on_hint_click(|_, w, cx| {
                        crate::shell::close_overlay(w, cx);
                        crate::shell::enter_session(w, cx);
                        dock::open("events", w, cx);
                    }),
            )
            .into_any_element();

        (body, foot)
    }
}

impl Render for EventPopover {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let (body, foot) = match &self.event.kind {
            RailEventKind::CiFailure(ci) => self.render_ci(ci, cx),
            RailEventKind::CouncilFinding(c) => self.render_council(c, cx),
            RailEventKind::StaleDoc(d) => self.render_stale_doc(d, cx),
            RailEventKind::Log(l) => self.render_log(l, cx),
        };
        div()
            .id("event.popover")
            .test_support()
            .aria_label(self.header_title())
            .flex()
            .flex_col()
            .min_h_0()
            .child(
                div()
                    .id("event.popover.scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(space::LG)
                    .child(body),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_end()
                    .px(space::LG)
                    .py(space::MD)
                    .border_t_1()
                    .border_color(t.line)
                    .bg(t.card)
                    .child(foot),
            )
            .into_any_element()
    }
}

pub(crate) fn open(
    event: RailEvent,
    at: Point<Pixels>,
    rail_strip: Pixels,
    window: &mut Window,
    cx: &mut App,
) {
    let same = crate::shell::overlay_active(window, cx).as_deref() == Some(ID)
        && crate::shell::anchored_event(window, cx).as_deref() == Some(event.id.as_str());
    if same {
        crate::shell::close_overlay(window, cx);
        return;
    }
    let event_id = event.id.clone();
    let replacing = crate::shell::overlay_active(window, cx).as_deref() == Some(ID);
    crate::shell::set_anchored_event(Some(event_id.clone()), window, cx);
    let view = cx.new(|cx| EventPopover::new(event, cx));
    let header_view = view.clone();
    let body_view = view.clone();
    let layer = Layer::new(ID, "Event", Kind::popover(at), move |_, _| {
        body_view.clone().into_any_element()
    })
    .backdrop_right(rail_strip)
    .watch(&view)
    .header(move |_, cx| header_view.read(cx).render_header(cx))
    .on_close(move |w, cx| {
        if crate::shell::anchored_event(w, cx).as_deref() == Some(event_id.as_str()) {
            crate::shell::set_anchored_event(None, w, cx);
        }
    });
    if replacing {
        crate::shell::replace_overlay(layer, window, cx);
    } else {
        crate::shell::open_overlay(layer, window, cx);
    }
}
