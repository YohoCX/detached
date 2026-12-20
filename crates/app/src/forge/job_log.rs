use std::ops::Range;
use std::time::Duration;

use detached_core::types::{Job, JobLogChunk, PipelineStatus, Project, Step};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ListHorizontalSizingBehavior,
    ParentElement, Pixels, Render, Role, StatefulInteractiveElement, Styled, Task,
    UniformListScrollHandle, Window, div, prelude::FluentBuilder, px, rgb, uniform_list,
};

use super::ansi::{Color, LogParser, Span, visible};
use super::pipelines::status;
use super::{glyph, labeled, note};
use kernel::calls::Scope;
use kernel::doc::Doc;
use kernel::forge;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::theme::{Theme, mono};
use ui::{self, Icon, text, theme};

const MB: usize = 1 << 20;

/// A job's log, followed while the job runs.
pub struct JobLog {
    scope: Scope,
    repo: String,
    project: Project,
    pipeline: Option<u64>,
    id: u64,
    name: String,
    parser: LogParser,
    /// The indexes in `parser.lines` outside folded sections.
    rows: Vec<usize>,
    /// The longest of `rows`, which sets the list's width.
    widest: usize,
    /// Its status and steps, from Pipelines, read again as the log grows.
    job: Option<Job>,
    following: bool,
    retrying: bool,
    received: Option<i64>,
    next: u64,
    tail: String,
    cut: bool,
    error: Option<String>,
    scroll: UniformListScrollHandle,
    /// Keeps the bottom in view; a fold toggle lets go until the next scroll.
    stick: bool,
    /// The scroll offset last rendered: a scroll since then pins or unpins.
    offset: Pixels,
    _fetch: Task<()>,
}

impl JobLog {
    pub fn new(doc: Doc, cx: &mut Context<Self>) -> Self {
        let Doc::Job {
            repo,
            project,
            pipeline,
            id,
            name,
        } = doc
        else {
            unreachable!("the shell's pages are MRs and job logs")
        };
        let mut this = JobLog {
            scope: Workspace::get(cx).scope().clone(),
            repo,
            project,
            pipeline,
            id,
            name,
            parser: LogParser::default(),
            rows: vec![],
            widest: 0,
            job: None,
            following: true,
            retrying: false,
            received: None,
            next: 0,
            tail: String::new(),
            cut: false,
            error: None,
            scroll: UniformListScrollHandle::new(),
            stick: true,
            offset: px(0.),
            _fetch: Task::ready(()),
        };
        this.start(cx);
        this
    }

    pub(super) fn start(&mut self, cx: &mut Context<Self>) {
        (self.parser, self.rows, self.widest) = (LogParser::default(), vec![], 0);
        (self.following, self.cut, self.error) = (true, false, None);
        (self.scroll, self.stick, self.offset) = (UniformListScrollHandle::new(), true, px(0.));
        self.next = 0;
        self.tail.clear();
        self.received = None;
        self.fetch(true, cx);
    }

    fn fetch(&mut self, restart: bool, cx: &mut Context<Self>) {
        let mut offset = if restart { 0 } else { self.next };
        let mut replacing = restart && !self.rows.is_empty();
        let mut raw = if restart {
            String::new()
        } else {
            self.tail.clone()
        };
        self.retrying = self.error.is_some();
        if !replacing && self.error.is_none() {
            self.following = true;
        }
        let (scope, repo, project, id) = (
            self.scope.clone(),
            self.repo.clone(),
            self.project.clone(),
            self.id,
        );
        let pipeline = self.pipeline;
        let job = pipeline.and_then(|pipeline| {
            let jobs = forge::jobs(cx, scope.clone(), &repo, &project, pipeline);
            jobs.read(cx)
                .value
                .as_ref()?
                .iter()
                .flat_map(|stage| &stage.jobs)
                .find(|job| job.id == id)
                .cloned()
        });
        if job.is_some() {
            self.job = job;
        }
        cx.notify();
        self._fetch = kernel::spawn_entity(cx, async move |this, cx| {
            loop {
                if !scope.is_connected() {
                    let _ = this.update(cx, |this, cx| {
                        this.error = Some("Connection lost while reading the job log.".into());
                        this.retrying = true;
                        this.following = false;
                        cx.notify();
                    });
                    cx.background_executor().timer(Duration::from_secs(3)).await;
                    continue;
                }
                let log =
                    cx.update(|cx| scope.job_log(cx, repo.clone(), project.clone(), id, offset));
                let chunk = match log.await {
                    Ok(chunk) => chunk,
                    Err(e) => {
                        let _ = this.update(cx, |this, cx| {
                            this.error = Some(e.to_string());
                            this.following = false;
                            this.retrying = !scope.id().is_local();
                            cx.notify();
                        });
                        if scope.id().is_local() {
                            return;
                        }
                        cx.background_executor().timer(Duration::from_secs(3)).await;
                        continue;
                    }
                };
                offset = chunk.next;
                raw += &chunk.text;
                let cut = offset > 20 * MB as u64;
                if cut || !replacing {
                    let mut from = raw.len().saturating_sub(2 * MB);
                    while !raw.is_char_boundary(from) {
                        from += 1;
                    }
                    raw.drain(..from);
                }
                if (replacing || cut) && chunk.more {
                    continue;
                }
                let Ok(live) = this.update(cx, |this, cx| {
                    this.next = offset;
                    this.tail = raw.clone();
                    this.received = Some(super::now());
                    this.retrying = false;
                    if replacing && !cut {
                        let mut full = chunk.clone();
                        full.text = raw.clone();
                        this.parser = LogParser::default();
                        this.cut = false;
                        this.parse(&full, None, cx)
                    } else {
                        this.parse(&chunk, cut.then_some(raw.as_str()), cx)
                    }
                }) else {
                    return;
                };
                replacing = false;
                if chunk.more {
                    continue;
                }
                if let Some(pipeline) = pipeline.filter(|_| !live || chunk.complete) {
                    let jobs = cx.update(|cx| {
                        scope.pipeline_jobs(cx, repo.clone(), project.clone(), pipeline)
                    });
                    let stages = jobs.await;
                    let mut jobs = stages.into_iter().flatten().flat_map(|s| s.jobs);
                    if let Some(j) = jobs.find(|j| j.id == id) {
                        let set = |this: &mut Self, cx: &mut Context<Self>| {
                            this.job = Some(j);
                            cx.notify();
                        };
                        this.update(cx, set).ok();
                    }
                }
                if cut || chunk.complete {
                    return;
                }
                let github =
                    this.read_with(cx, |this, _| this.job.as_ref().is_some_and(|j| !j.live_log));
                let secs = match (github, offset < 2 * MB as u64) {
                    (Ok(true), _) => 5,
                    (_, true) => 3,
                    _ => 10,
                };
                cx.background_executor()
                    .timer(Duration::from_secs(secs))
                    .await;
            }
        });
    }

    // Past the display limit, keep only the final complete lines.
    fn parse(&mut self, chunk: &JobLogChunk, raw: Option<&str>, cx: &mut Context<Self>) -> bool {
        self.error = None;
        if let Some(raw) = raw {
            let from = raw.len().saturating_sub(MB);
            let line = raw.as_bytes()[from..].iter().position(|&b| b == b'\n');
            self.parser = LogParser::default();
            self.parser
                .push(&raw[line.map_or(0, |i| from + i + 1)..], true);
            (self.cut, self.following) = (true, false);
        } else {
            self.parser.push(&chunk.text, chunk.complete);
            self.following = !chunk.complete;
        }
        if raw.is_some() || !chunk.text.is_empty() || chunk.complete {
            self.show();
        }
        cx.notify();
        self.job.as_ref().is_some_and(|j| j.live_log)
    }

    fn show(&mut self) {
        self.rows = visible(&self.parser.lines);
        let lines = &self.parser.lines;
        let width = |i: usize| {
            lines[i].depth * 2 + lines[i].spans.iter().map(|s| s.text.len()).sum::<usize>()
        };
        let widest = self.rows.iter().enumerate().max_by_key(|(_, i)| width(**i));
        self.widest = widest.map_or(0, |(k, _)| k);
        if self.stick {
            self.scroll.scroll_to_bottom();
        }
    }

    fn toggle(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(h) = &mut self.parser.lines[i].head {
            h.open = !h.open;
        }
        self.stick = false;
        self.show();
        cx.notify();
    }

    fn header(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let at = format!("{} #{}", self.project.path, self.id);
        let name = self.name.clone();
        let (name_tip, at_tip) = (name.clone(), at.clone());
        let url = self
            .job
            .as_ref()
            .map(|j| j.web_url.clone())
            .filter(|u| !u.is_empty());
        div()
            .id("job.header")
            .test_support()
            .flex()
            .flex_none()
            .items_center()
            .gap(ui::space::MD)
            .h(theme::forge::bar())
            .px(ui::space::XL)
            .border_b_1()
            .border_color(t.line)
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .items_center()
                    .gap(ui::space::MD)
                    .children(self.job.as_ref().map(|j| status(&j.status, cx)))
                    .child(
                        div()
                            .id("job.name")
                            .test_support()
                            .aria_label(name.clone())
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .tooltip(move |w, cx| Tooltip::new(name_tip.clone()).build(w, cx))
                            .child(name),
                    )
                    .child(
                        labeled("job.at", at)
                            .min_w_0()
                            .truncate()
                            .text_color(t.muted)
                            .tooltip(move |w, cx| Tooltip::new(at_tip.clone()).build(w, cx)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(ui::space::MD)
                    .when(self.following, |d| {
                        let label = if self.job.as_ref().is_some_and(|job| !job.live_log) {
                            "Refreshing job steps…"
                        } else {
                            "Following live output…"
                        };
                        d.child(labeled("job.following", label).text_color(t.muted))
                    })
                    .when(self.cut, |d| {
                        let stamp = self.received.map(crate::util::when).unwrap_or_default();
                        d.child(
                            labeled("job.cut", format!("Log snapshot · last 1 MB · {stamp}"))
                                .text_color(t.warning),
                        )
                        .child(
                            ui::quiet_button("job.refresh", "Refresh log", cx)
                                .test_support()
                                .tab_index(0)
                                .on_hint_click(cx.listener(|this, _, _, cx| this.fetch(true, cx))),
                        )
                    })
                    .when_some(url, |d, url| {
                        let live = self.cut
                            && self.job.as_ref().is_some_and(|job| {
                                job.live_log
                                    && matches!(
                                        job.status,
                                        PipelineStatus::Pending | PipelineStatus::Running
                                    )
                            });
                        let label = if live {
                            "Open live log"
                        } else {
                            "Open in Browser"
                        };
                        d.child(
                            ui::button("job.open", label, cx)
                                .test_support()
                                .role(Role::Button)
                                .aria_label(label)
                                .on_hint_click(move |_, _, cx| crate::util::open_link(&url, cx)),
                        )
                    }),
            )
    }

    fn line(&self, i: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let l = &self.parser.lines[i];
        let text: String = l.spans.iter().map(|s| s.text.as_str()).collect();
        let spans = l.spans.iter().enumerate().map(|(k, s)| span(k, s, &t));
        div()
            .id(("line", i))
            .test_support()
            .aria_label(text)
            .flex()
            .items_center()
            .h(theme::scale(px(18.)))
            .pl(ui::space::LG + ui::space::XL * l.depth)
            .pr(ui::space::LG)
            .when_some(l.head, |d, h| {
                let chevron = if h.open { Icon::Down } else { Icon::Chevron };
                d.aria_expanded(h.open)
                    .cursor_pointer()
                    .hover(|s| s.bg(t.hover))
                    .on_hint_click(cx.listener(move |this, _, _, cx| this.toggle(i, cx)))
                    .child(
                        div()
                            .flex_none()
                            .w(ui::theme::control::ICON)
                            .ml(-ui::theme::control::ICON)
                            .text_color(t.muted)
                            .child(chevron.size(px(11.))),
                    )
            })
            .children(spans)
    }

    fn lines(&self, cx: &mut Context<Self>) -> AnyElement {
        let row = cx.processor(|this, range: Range<usize>, _, cx| {
            range
                .map(|k| this.line(this.rows[k], cx))
                .collect::<Vec<_>>()
        });
        uniform_list("job.lines", self.rows.len(), row)
            .track_scroll(&self.scroll)
            .with_width_from_item(Some(self.widest))
            .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
            .flex_1()
            .bg(theme(cx).code)
            .font_family(mono(cx))
            .text_size(text::small())
            .line_height(theme::scale(px(18.)))
            .whitespace_nowrap()
            .into_any_element()
    }

    fn steps(&self, steps: &[Step], cx: &Context<Self>) -> AnyElement {
        let note = "GitHub serves the log once the job has finished.";
        let step = |(i, s): (usize, &Step)| {
            div()
                .id(("step", i))
                .test_support()
                .aria_label(format!("{}{}", glyph(&s.status), s.name))
                .flex()
                .gap(ui::space::MD)
                .child(status(&s.status, cx))
                .child(s.name.clone())
        };
        div()
            .id("job.steps")
            .test_support()
            .aria_label(note)
            .flex()
            .flex_col()
            .gap(ui::space::SM)
            .px(ui::space::XL)
            .py(ui::space::LG)
            .child(div().text_color(theme(cx).muted).child(note))
            .children(steps.iter().enumerate().map(step))
            .into_any_element()
    }
}

impl Render for JobLog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (at, max) = {
            let s = self.scroll.0.borrow();
            (s.base_handle.offset().y, s.base_handle.max_offset().y)
        };
        if at != self.offset {
            (self.offset, self.stick) = (at, -at >= max - px(4.));
        }
        let t = theme(cx);
        let github = self.job.as_ref().filter(|j| self.following && !j.live_log);
        let body = if let Some(j) = github.filter(|_| self.error.is_none()) {
            self.steps(&j.steps, cx)
        } else if self.rows.is_empty() {
            let empty = if self.following {
                "Waiting for output…"
            } else {
                "Empty log"
            };
            if self.error.is_some() {
                gpui_kit::Empty.into_any_element()
            } else {
                note("job.empty", empty, t.muted)
            }
        } else {
            self.lines(cx)
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.header(cx))
            .when_some(self.error.as_ref(), |d, error| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(ui::space::SM)
                        .child(note("job.error", error.clone(), t.error))
                        .when(self.retrying, |d| {
                            d.child(
                                labeled("job.retrying", "Retrying on the host…")
                                    .text_color(t.muted),
                            )
                        })
                        .child(
                            ui::quiet_button("job.retry", "Retry", cx)
                                .test_support()
                                .tab_index(0)
                                .on_hint_click(
                                    cx.listener(|this, _, _, cx| this.fetch(this.cut, cx)),
                                ),
                        ),
                )
            })
            .child(body)
    }
}

/// A span's text in its style; a link opens in the browser. Its color is its description.
fn span(k: usize, s: &Span, t: &Theme) -> impl IntoElement + use<> {
    let st = &s.style;
    let hsla = |c: Color| match c {
        Color::Ansi(n) => t.ansi[n as usize],
        Color::Rgb(r, g, b) => rgb(u32::from_be_bytes([0, r, g, b])).into(),
    };
    let href = st.href.clone();
    div()
        .id(k)
        .test_support()
        .aria_label(s.text.clone())
        .when_some(st.fg, |d, c| {
            d.aria_description(c.to_string()).text_color(hsla(c))
        })
        .when_some(st.bg, |d, c| d.bg(hsla(c)))
        .when(st.bold, |d| d.font_weight(FontWeight::BOLD))
        .when(st.dim, |d| d.opacity(0.6))
        .when(st.italic, |d| d.italic())
        .when(st.underline, |d| d.underline())
        .when_some(href, |d, href| {
            d.underline()
                .when(st.fg.is_none(), |d| d.text_color(t.accent))
                .cursor_pointer()
                .on_hint_click(move |_, _, cx| {
                    cx.stop_propagation();
                    crate::util::open_link(&href, cx);
                })
        })
        .child(s.text.clone())
}
