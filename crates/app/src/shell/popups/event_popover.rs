//! Event popover anchored to a right-rail event row (no scrim): compressed CI failures with
//! Full log toggle, Council finding with Fix/Defer, stale doc with Update/Ignore, or log details.

use detached_core::api;
use detached_core::council::record::Disposition;
use detached_core::council::track;
use detached_core::docs::Need;
use detached_core::types::{Job, PipelineStatus};
use gpui_kit::base::{SelectableText, TestSupportExt};
use gpui_kit::{
    AnyElement, App, AppContext, ClipboardItem, Context, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Pixels, Point, Render, StatefulInteractiveElement, Styled, Task,
    Window, div, prelude::FluentBuilder,
};
use kernel::activity::Activity;
use kernel::blocking;
use kernel::council::live;
use kernel::doc::Doc;

use crate::shell::data::{self, CiFailureEvent, CouncilFindingEvent, RailEvent, RailEventKind};
use crate::shell::rails::section_label;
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
        let core = kernel::core(cx).clone();
        let job = blocking::run(cx, move || {
            let stages = api::pipeline_jobs(&core, &ci.repo, &ci.pipeline.project, ci.pipeline.id)?;
            let failed = stages
                .into_iter()
                .flat_map(|s| s.jobs)
                .find(|j| j.status == PipelineStatus::Failed);
            let Some(job) = failed else {
                return Ok((None, String::new()));
            };
            let chunk = api::job_log(&core, &ci.repo, &ci.pipeline.project, job.id, 0)?;
            Ok::<_, detached_core::error::Error>((Some(job), chunk.text))
        });
        self._load = cx.spawn(async move |this, cx| {
            let res = job.await;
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
                format!("Council finding {} · {}:{}", c.finding.id, c.finding.file, c.finding.line)
            }
            RailEventKind::StaleDoc(d) => format!("Stale doc · {}", d.path),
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
                    .text_size(text::TITLE)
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
                .text_size(text::SMALL)
                .text_color(t.muted)
                .child("Loading failure log…")
                .into_any_element(),
            Some(CiLogState::Error(e)) => div()
                .text_size(text::SMALL)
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
                        .text_size(text::LABEL)
                        .text_color(t.fg)
                        .child(SelectableText::new("event.ci.compressed", compressed.clone())),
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
                            .text_size(text::LABEL)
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
                    .text_size(text::LABEL)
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
                id: j.id,
                name: j.name.clone(),
            }),
            _ => None,
        };
        let prompt_summary = match &self.ci_log {
            Some(CiLogState::Loaded { compressed, .. }) => compressed.clone(),
            _ => format!("Pipeline #{} failed on {}", ci.pipeline.id, ci.pipeline.ref_),
        };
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
                    .h(segment::HEIGHT)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_full_log = !this.show_full_log;
                        cx.notify();
                    })),
            )
            .when_some(job_doc, |f, doc| {
                f.child(
                    ui::quiet_button("event.popover.openJob", "Open tab", cx)
                        .test_support()
                        .h(segment::HEIGHT)
                        .on_click(move |_, w, cx| {
                            crate::shell::close_overlay(w, cx);
                            crate::shell::enter_session(w, cx);
                            dock::open_doc(doc.clone(), true, w, cx);
                        }),
                )
            })
            .child(
                ui::primary_button("event.popover.ciSend", "Send to chat", cx)
                    .test_support()
                    .h(segment::HEIGHT)
                    .px(space::LG)
                    .on_click(move |_, w, cx| {
                        let prompt = format!(
                            "Investigate CI failure in pipeline #{pid}:\n```\n{prompt_summary}\n```"
                        );
                        crate::shell::close_overlay(w, cx);
                        crate::shell::enter_session(w, cx);
                        chat::ask(send_repo.clone(), prompt, cx);
                    }),
            )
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
                    .text_size(text::LABEL)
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
                            .text_size(text::BODY)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(c.finding.title.clone()),
                    )
                    .when(!c.finding.body.is_empty(), |card| {
                        card.child(
                            div()
                                .text_size(text::SMALL)
                                .text_color(t.muted)
                                .child(c.finding.body.clone()),
                        )
                    })
                    .when(!c.finding.fix.is_empty(), |card| {
                        card.child(
                            ui::card_inset(div(), cx)
                                .p(space::MD)
                                .font_family(mono(cx))
                                .text_size(text::LABEL)
                                .text_color(t.fg)
                                .child(c.finding.fix.clone()),
                        )
                    }),
            )
            .into_any_element();

        let (d_repo, d_task, d_round, d_finding) = (
            c.repo.clone(),
            c.task.clone(),
            c.round.clone(),
            c.finding.clone(),
        );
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
                    .h(segment::HEIGHT)
                    .on_click(move |_, w, cx| {
                        let row = track::techdebt(&d_finding, &d_round);
                        cx.write_to_clipboard(ClipboardItem::new_string(row));
                        let ids = [
                            d_repo.as_str(),
                            d_task.as_str(),
                            d_round.as_str(),
                            d_finding.id.as_str(),
                        ];
                        let task = live::dispose(ids, Disposition::Deferred, None, cx);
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
                    .h(segment::HEIGHT)
                    .px(space::LG)
                    .on_click(move |_, w, cx| {
                        crate::shell::close_overlay(w, cx);
                        crate::shell::enter_session(w, cx);
                        council::show_finding(&f_repo, &f_task, &f_round, Some(&f_id), cx);
                    }),
            )
            .into_any_element();

        (body, foot)
    }

    fn render_stale_doc(&self, doc: &data::StaleDoc, cx: &App) -> (AnyElement, AnyElement) {
        let t = theme(cx);
        let s = if doc.newer_count == 1 { "" } else { "s" };
        let meta = format!(
            "{} · {} · {} newer commit{s}",
            doc.session_label, doc.repo_name, doc.newer_count
        );
        let detail = if doc.latest_subject.is_empty() {
            format!("Covered files changed in {} newer commit{s}.", doc.newer_count)
        } else {
            format!(
                "Covered files changed in {} newer commit{s} (latest: {}).",
                doc.newer_count, doc.latest_subject
            )
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(space::MD)
            .child(
                div()
                    .font_family(mono(cx))
                    .text_size(text::LABEL)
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
                            .text_size(text::SMALL)
                            .text_color(t.fg)
                            .child(detail),
                    )
                    .when(!doc.covers.is_empty(), |card| {
                        card.child(
                            ui::card_inset(div(), cx)
                                .px(space::MD)
                                .py(space::SM)
                                .font_family(mono(cx))
                                .text_size(text::LABEL)
                                .text_color(t.muted)
                                .child(doc.covers.join(" · ")),
                        )
                    }),
            )
            .into_any_element();

        let (ig_repo, ig_path) = (doc.repo.clone(), doc.path.clone());
        let (up_repo, up_name, up_path, up_covers) = (
            doc.repo.clone(),
            doc.repo_name.clone(),
            doc.path.clone(),
            doc.covers.clone(),
        );
        let foot = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(space::SM)
            .child(
                ui::quiet_button("event.popover.ignore", "Ignore", cx)
                    .test_support()
                    .h(segment::HEIGHT)
                    .on_click(move |_, w, cx| {
                        crate::shell::ignore_stale_doc(ig_repo.clone(), ig_path.clone(), w, cx);
                        crate::shell::close_overlay(w, cx);
                    }),
            )
            .child(
                ui::primary_button("event.popover.update", "Update doc", cx)
                    .test_support()
                    .h(segment::HEIGHT)
                    .px(space::LG)
                    .on_click(move |_, w, cx| {
                        let need = Need {
                            doc: up_path.clone(),
                            section: "all sections",
                            files: up_covers.clone(),
                        };
                        let prompt = kernel::docs::prompt(&up_name, &[need]);
                        crate::shell::close_overlay(w, cx);
                        crate::shell::enter_session(w, cx);
                        chat::ask(up_repo.clone(), prompt, cx);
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
                    .text_size(text::LABEL)
                    .text_color(t.muted)
                    .child(format!("{:?} · {age}", logged.level)),
            )
            .child(
                ui::card(div(), cx)
                    .p(space::LG)
                    .max_h(space::PAGE * 6.)
                    .overflow_y_scroll()
                    .text_size(text::SMALL)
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
                    .h(segment::HEIGHT)
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    }),
            )
            .child(
                ui::primary_button("event.popover.openEvents", "Open Events", cx)
                    .test_support()
                    .h(segment::HEIGHT)
                    .px(space::LG)
                    .on_click(|_, w, cx| {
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
