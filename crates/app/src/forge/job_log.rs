use std::time::Duration;

use detached_core::types::{Job, JobLogChunk, PipelineStatus, Project, Step};
use gpui_kit::base::{ObservedElement, TestSupportExt};
use gpui_kit::{
    AnyElement, App, AsyncApp, Context, Div, FocusHandle, Focusable, FontWeight, Hsla,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Render, Role,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Task, UniformListScrollHandle,
    WeakEntity, Window, div, prelude::FluentBuilder, rgb,
};
use kernel::calls::{Scope, ScopeId};
use kernel::doc::Doc;
use kernel::forge::{self, active};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, row, scroll, small, target, tiny, unselecting};
use kit::code::log;
use kit::controls::{button, icon_button, tip};
use kit::patterns::{banner, empty};
use kit::theme::{Colors, colors};
use kit::tokens::{CHEVRON, height, space};

use super::ansi::{Color, LogParser, Span, failing, visible};
use super::api::mark;

const MB: usize = 1 << 20;

enum Source {
    Job {
        project: Project,
        pipeline: Option<u64>,
        id: u64,
    },
    Gate {
        id: String,
    },
}

/// A job's or repository check's log, followed while a job runs.
pub struct JobLog {
    scope: Scope,
    repo: String,
    source: Source,
    name: String,
    parser: LogParser,
    /// The indexes in `parser.lines` outside folded sections, or of what failed.
    rows: Vec<usize>,
    only_failures: bool,
    /// The longest of `rows`, which sets the list's width.
    widest: usize,
    /// Its status and steps, from Pipelines, read again as the log grows.
    job: Option<Job>,
    following: bool,
    retrying: bool,
    received: Option<i64>,
    next: u64,
    tail: String,
    complete: bool,
    cut: bool,
    error: Option<String>,
    scroll: UniformListScrollHandle,
    /// Keeps the bottom in view; a fold toggle lets go until the next scroll.
    stick: bool,
    /// The scroll offset last rendered: a scroll since then pins or unpins.
    offset: Pixels,
    focus: FocusHandle,
    seen: bool,
    _fetch: Task<()>,
}

impl JobLog {
    pub fn new(doc: Doc, cx: &mut Context<Self>) -> Self {
        let (repo, name, source) = match doc {
            Doc::Job {
                repo,
                project,
                pipeline,
                id,
                name,
            } => (
                repo,
                name,
                Source::Job {
                    project,
                    pipeline,
                    id,
                },
            ),
            Doc::CheckLog { repo, id, name } => (repo, name, Source::Gate { id }),
            _ => unreachable!("the shell's pages are MRs and job logs"),
        };
        let mut this = JobLog {
            scope: Workspace::get(cx).scope().clone(),
            repo,
            source,
            name,
            parser: LogParser::default(),
            rows: vec![],
            only_failures: false,
            widest: 0,
            job: None,
            following: true,
            retrying: false,
            received: None,
            next: 0,
            tail: String::new(),
            complete: false,
            cut: false,
            error: None,
            scroll: UniformListScrollHandle::new(),
            stick: true,
            offset: Pixels::ZERO,
            focus: cx.focus_handle().tab_stop(true),
            seen: true,
            _fetch: Task::ready(()),
        };
        this.start(cx);
        this
    }

    pub(super) fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        if self.seen == seen {
            return;
        }
        self.seen = seen;
        if !seen {
            self._fetch = Task::ready(());
        } else if self.retrying || (self.following && !self.cut) {
            self.fetch(false, cx);
        }
    }

    pub(super) fn reopen(&mut self, cx: &mut Context<Self>) {
        if self.error.is_some() {
            self.fetch(false, cx);
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        (self.parser, self.rows, self.widest) = (LogParser::default(), vec![], 0);
        (self.following, self.complete, self.cut, self.error) = (true, false, false, None);
        self.only_failures = false;
        (self.scroll, self.stick, self.offset) =
            (UniformListScrollHandle::new(), true, Pixels::ZERO);
        self.next = 0;
        self.tail.clear();
        self.received = None;
        self.fetch(true, cx);
    }

    /// The job as the list of its pipeline has it.
    fn known_job(&self, cx: &mut App) -> Option<Job> {
        let Source::Job {
            project,
            pipeline,
            id,
        } = &self.source
        else {
            return None;
        };
        let scope = self.scope.clone();
        let jobs = forge::jobs(cx, scope, &self.repo, project, (*pipeline)?);
        let stages = jobs.read(cx).value.as_ref()?;
        let mut all = stages.iter().flat_map(|stage| &stage.jobs);
        all.find(|job| job.id == *id).cloned()
    }

    fn apply_chunk(
        &mut self,
        chunk: &JobLogChunk,
        offset: u64,
        raw: &str,
        replacing: bool,
        cut: bool,
        cx: &mut Context<Self>,
    ) {
        self.next = offset;
        self.tail = raw.to_owned();
        self.received = Some(super::now());
        self.retrying = false;
        if replacing && !cut {
            let mut full = chunk.clone();
            full.text = raw.to_owned();
            self.parser = LogParser::default();
            self.cut = false;
            self.parse(&full, None, cx);
        } else {
            self.parse(chunk, cut.then_some(raw), cx);
        }
    }

    fn fetch(&mut self, restart: bool, cx: &mut Context<Self>) {
        let Source::Job {
            project,
            pipeline,
            id,
        } = &self.source
        else {
            return self.fetch_gate(restart, cx);
        };
        let (scope, repo, project, id, pipeline) = (
            self.scope.clone(),
            self.repo.clone(),
            project.clone(),
            *id,
            *pipeline,
        );
        let (mut offset, mut raw) = if restart {
            (0, String::new())
        } else {
            (self.next, self.tail.clone())
        };
        let mut replacing = restart && !self.rows.is_empty();
        let mut done = !restart && self.complete;
        self.retrying = self.error.is_some();
        if !replacing && self.error.is_none() && !done {
            self.following = true;
        }
        if let Some(job) = self.known_job(cx) {
            self.job = Some(job);
        }
        cx.notify();
        self._fetch = kernel::spawn_entity(cx, async move |this, cx| {
            let mut backoff = 3u64;
            loop {
                if !scope.is_connected() {
                    let _ = this.update(cx, |this, cx| {
                        this.error = Some("Connection lost while reading the job log.".into());
                        (this.retrying, this.following) = (true, false);
                        cx.notify();
                    });
                    wait_backoff(cx, &mut backoff).await;
                    continue;
                }
                if !done {
                    let log = cx
                        .update(|cx| scope.job_log(cx, repo.clone(), project.clone(), id, offset));
                    let chunk = match log.await {
                        Ok(chunk) => chunk,
                        Err(e) => {
                            if record_error(&this, scope.id(), &e, cx) {
                                return;
                            }
                            wait_backoff(cx, &mut backoff).await;
                            continue;
                        }
                    };
                    offset = chunk.next;
                    raw += &chunk.text;
                    let cut = offset > 20 * MB as u64;
                    if cut || !replacing {
                        trim_tail(&mut raw);
                    }
                    if (replacing || cut) && chunk.more {
                        backoff = 3;
                        continue;
                    }
                    let Ok(()) = this.update(cx, |this, cx| {
                        this.apply_chunk(&chunk, offset, &raw, replacing, cut, cx);
                    }) else {
                        return;
                    };
                    replacing = false;
                    if chunk.more {
                        backoff = 3;
                        continue;
                    }
                    done = cut || chunk.complete;
                }
                let Ok((live, need_job, missing)) = this.read_with(cx, |this, _| {
                    (
                        this.job.as_ref().is_some_and(|j| j.live_log),
                        this.job.as_ref().is_none_or(|j| active(&j.status)),
                        this.job.is_none(),
                    )
                }) else {
                    return;
                };
                if let Some(pipeline) = pipeline.filter(|_| (!live && !done) || (done && need_job))
                    && let Some(stop) = refresh_job(
                        &this,
                        (&scope, &repo, &project),
                        (pipeline, id),
                        (done, missing),
                        cx,
                    )
                    .await
                {
                    if stop {
                        return;
                    }
                    wait_backoff(cx, &mut backoff).await;
                    continue;
                }
                backoff = 3;
                if done {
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

    fn fetch_gate(&mut self, restart: bool, cx: &mut Context<Self>) {
        let Source::Gate { id } = &self.source else {
            return;
        };
        let id = id.clone();
        let (mut offset, mut raw) = if restart {
            (0, String::new())
        } else {
            (self.next, self.tail.clone())
        };
        self.retrying = false;
        self.following = true;
        let (scope, repo) = (self.scope.clone(), self.repo.clone());
        cx.notify();
        self._fetch = kernel::spawn_entity(cx, async move |this, cx| {
            loop {
                let page = cx.update(|cx| scope.gate_log(cx, repo.clone(), id.clone(), offset));
                let page = match page.await {
                    Ok(page) => page,
                    Err(e) => {
                        let _ = this.update(cx, |this, cx| {
                            this.error = Some(e.to_string());
                            this.following = false;
                            cx.notify();
                        });
                        return;
                    }
                };
                let next = page.next_offset.unwrap_or(offset + page.text.len() as u64);
                let more = page.next_offset.is_some_and(|n| n > offset);
                offset = next;
                raw += &page.text;
                let cut = offset > 20 * MB as u64;
                if cut {
                    trim_tail(&mut raw);
                }
                if cut && more {
                    continue;
                }
                let chunk = JobLogChunk {
                    text: page.text,
                    next: offset,
                    complete: !more,
                    more,
                };
                if this
                    .update(cx, |this, cx| {
                        this.apply_chunk(&chunk, offset, &raw, false, cut, cx);
                    })
                    .is_err()
                {
                    return;
                }
                if !more {
                    return;
                }
            }
        });
    }

    // Past the display limit, keep only the final complete lines.
    fn parse(&mut self, chunk: &JobLogChunk, raw: Option<&str>, cx: &mut Context<Self>) {
        self.error = None;
        if let Some(raw) = raw {
            let from = raw.len().saturating_sub(MB);
            let line = raw.as_bytes()[from..].iter().position(|&b| b == b'\n');
            self.parser = LogParser::default();
            self.parser
                .push(&raw[line.map_or(0, |i| from + i + 1)..], true);
            (self.cut, self.following, self.complete) = (true, false, true);
        } else {
            self.parser.push(&chunk.text, chunk.complete);
            (self.following, self.complete) = (!chunk.complete, chunk.complete);
        }
        if raw.is_some() || !chunk.text.is_empty() || chunk.complete {
            self.show();
        }
        cx.notify();
    }

    fn show(&mut self) {
        let lines = &self.parser.lines;
        self.rows = match self.only_failures {
            true => failing(lines),
            false => visible(lines),
        };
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
        let at = match &self.source {
            Source::Job { project, id, .. } => format!("{} #{id}", project.path),
            Source::Gate { .. } => Workspace::get(cx).name_of(&self.repo).to_owned(),
        };
        let live = self.job.as_ref().is_none_or(|job| job.live_log);
        let news = match (self.retrying, self.following) {
            (true, _) => {
                let words = match self.scope.id().is_local() {
                    true => "Retrying…",
                    false => "Retrying on the host…",
                };
                Some(said("job.retrying", words))
            }
            (_, true) if live => Some(said("job.following", "Following live output…")),
            (_, true) => Some(said("job.following", "Refreshing job steps…")),
            _ => None,
        };
        let cut = self.cut.then(|| {
            let stamp = self.received.map(crate::util::when).unwrap_or_default();
            let words = format!("Log snapshot · last 1 MB · {stamp}");
            said("job.cut", words).child(
                icon_button("job.refresh", Icon::Refresh, "Refresh log")
                    .on_click(cx.listener(|this, _, _, cx| this.fetch(true, cx))),
            )
        });
        let job = self.job.as_ref();
        let open = job.filter(|job| !job.web_url.is_empty()).map(|job| {
            let url = job.web_url.clone();
            let label = match self.cut && live && active(&job.status) {
                true => "Open live log",
                false => "Open in browser",
            };
            button("job.open", label).on_click(move |_, _, cx| crate::util::open_link(&url, cx))
        });
        let show_failures = matches!(self.source, Source::Gate { .. })
            || job.is_some_and(|job| job.status == PipelineStatus::Failed);
        let failures = show_failures.then(|| {
            button("job.failures", "Only failures")
                .quiet()
                .toggles(self.only_failures)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.only_failures = !this.only_failures;
                    this.show();
                    cx.notify();
                }))
        });
        let name = self.name.clone();
        row()
            .id("job.header")
            .test_support()
            .flex_none()
            .h(height::head())
            .px(space::LG)
            .child(
                row()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .children(job.map(|job| mark(&job.status, cx)))
                    .child(
                        div()
                            .id("job.name")
                            .test_support()
                            .aria_label(name.clone())
                            .min_w_0()
                            .tooltip(tip(name.clone()))
                            .child(small(name).strong()),
                    )
                    .child(said("job.at", at.clone()).tooltip(tip(at))),
            )
            .child(
                row()
                    .flex_none()
                    .children(news)
                    .children(cut)
                    .children(failures)
                    .children(open),
            )
    }

    fn line(&self, i: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
        let c = colors(cx);
        let line = &self.parser.lines[i];
        let text: String = line.spans.iter().map(|s| s.text.as_str()).collect();
        let spans = line.spans.iter().enumerate().map(|(k, s)| span(k, s, c));
        div()
            .id(("line", i))
            .test_support()
            .aria_label(text.clone())
            .relative()
            .flex()
            .items_center()
            .h(height::line())
            .pl(space::LG * (line.depth + 1))
            .when_some(line.head.filter(|_| !self.only_failures), |d, head| {
                let chevron = if head.open { Icon::Down } else { Icon::Chevron };
                d.role(Role::Button)
                    .aria_expanded(head.open)
                    .cursor_pointer()
                    .hover(|s| s.bg(c.hov))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(i, cx)))
                    .child(target(None, Some(text.into())))
                    .child(
                        div()
                            .flex_none()
                            .w(space::LG)
                            .ml(-space::LG)
                            .text_color(c.t3)
                            .child(chevron.size(CHEVRON)),
                    )
            })
            .children(spans)
    }

    fn lines(&self, cx: &mut Context<Self>) -> AnyElement {
        let line = cx.processor(|this, k: usize, _, cx| this.line(this.rows[k], cx));
        let size = (self.rows.len(), self.widest);
        log("job.lines", size, &self.scroll, line, cx).into_any_element()
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.modifiers.modified() || !self.focus.is_focused(window) {
            return;
        }
        let scroll = self.scroll.0.borrow().base_handle.clone();
        let (mut at, max) = (scroll.offset(), scroll.max_offset());
        let (max_x, max_y) = (max.x.max(Pixels::ZERO), max.y.max(Pixels::ZERO));
        let step = height::line();
        let page = (scroll.bounds().size.height * 0.9).max(step);
        let side = step * 3.;
        let key = e.keystroke.key.as_str();
        match key {
            "up" => at.y = (at.y + step).min(Pixels::ZERO),
            "down" => at.y = (at.y - step).max(-max_y),
            "pageup" => at.y = (at.y + page).min(Pixels::ZERO),
            "pagedown" => at.y = (at.y - page).max(-max_y),
            "home" => at.y = Pixels::ZERO,
            "end" => at.y = -max_y,
            "left" if at.x < Pixels::ZERO => at.x = (at.x + side).min(Pixels::ZERO),
            "right" => at.x = (at.x - side).max(-max_x),
            _ => return,
        }
        if !matches!(key, "left" | "right") {
            self.scroll.0.borrow_mut().deferred_scroll_to_item = None;
            (self.offset, self.stick) = (at.y, -at.y >= max_y - space::XS);
        }
        scroll.set_offset(at);
        cx.stop_propagation();
        cx.notify();
    }

    fn steps(&self, steps: &[Step], cx: &App) -> AnyElement {
        let note = "GitHub serves the log once the job has finished.";
        let step = |(i, s): (usize, &Step)| {
            row()
                .id(("step", i))
                .test_support()
                .aria_label(s.name.clone())
                .child(mark(&s.status, cx))
                .child(small(s.name.clone()))
        };
        let steps = column()
            .id("job.steps")
            .test_support()
            .aria_label(note)
            .px(space::LG)
            .child(small(note).dim().wraps())
            .children(steps.iter().enumerate().map(step));
        scroll("job.body", steps).into_any_element()
    }
}

impl Focusable for JobLog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for JobLog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (at, max) = {
            let s = self.scroll.0.borrow();
            (s.base_handle.offset().y, s.base_handle.max_offset().y)
        };
        if at != self.offset {
            (self.offset, self.stick) = (at, -at >= max - space::XS);
        }
        let error = self.error.clone().map(|error| {
            let retry = button("job.retry", "Try again")
                .on_click(cx.listener(|this, _, _, cx| this.fetch(this.cut && !this.complete, cx)));
            let act = super::error_action("job.accounts", &error, retry);
            let banner = banner("job.error", error).tone(Tone::Bad).button(act);
            div().flex_none().px(space::LG).pb(space::SM).child(banner)
        });
        let github = self.job.as_ref().filter(|j| self.following && !j.live_log);
        let body = match github.filter(|_| error.is_none()) {
            Some(job) => Some(self.steps(&job.steps, cx)),
            None if !self.rows.is_empty() => Some(self.lines(cx)),
            None if error.is_some() => None,
            None => {
                let words = match self.following {
                    true => "Waiting for output…",
                    false => "Empty log",
                };
                Some(empty(words).id("job.empty").into_any_element())
            }
        };
        column()
            .size_full()
            .gap_0()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .child(self.header(cx))
            .children(error)
            .children(body)
    }
}

fn trim_tail(raw: &mut String) {
    let mut from = raw.len().saturating_sub(2 * MB);
    while !raw.is_char_boundary(from) {
        from += 1;
    }
    raw.drain(..from);
}

/// Refreshes job metadata; returns `Some(permanent)` when the caller should stop or back off.
async fn refresh_job(
    this: &WeakEntity<JobLog>,
    (scope, repo, project): (&Scope, &str, &Project),
    (pipeline, id): (u64, u64),
    (done, missing): (bool, bool),
    cx: &mut AsyncApp,
) -> Option<bool> {
    let jobs = cx.update(|cx| scope.pipeline_jobs(cx, repo.to_owned(), project.clone(), pipeline));
    match jobs.await {
        Ok(stages) => {
            let found = stages.into_iter().flat_map(|s| s.jobs).find(|j| j.id == id);
            let _ = this.update(cx, |this, cx| {
                if let Some(j) = found {
                    this.job = Some(j);
                }
                this.error = None;
                this.retrying = false;
                this.following = !done;
                cx.notify();
            });
            None
        }
        Err(e) if done || missing => Some(record_error(this, scope.id(), &e, cx)),
        Err(_) => None,
    }
}

fn record_error(
    this: &WeakEntity<JobLog>,
    scope: &ScopeId,
    err: &detached_core::error::Error,
    cx: &mut AsyncApp,
) -> bool {
    let stop = permanent(err);
    let _ = this.update(cx, |this, cx| {
        let msg = err.to_string();
        super::note_login(scope, &msg, cx);
        this.error = Some(msg);
        (this.following, this.retrying) = (false, !stop);
        cx.notify();
    });
    stop
}

async fn wait_backoff(cx: &AsyncApp, backoff: &mut u64) {
    cx.background_executor()
        .timer(Duration::from_secs(*backoff))
        .await;
    *backoff = (*backoff * 2).min(30);
}

/// Permanent forge errors that retrying cannot fix (auth, permission, gone).
fn permanent(error: &detached_core::error::Error) -> bool {
    if matches!(
        error,
        detached_core::error::Error::Refused(detached_core::said::Refusal::Login(_))
    ) {
        return true;
    }
    let text = error.to_string();
    let text = text
        .strip_prefix("job log: ")
        .or_else(|| text.strip_prefix("pipeline jobs: "))
        .unwrap_or(&text);
    ["401", "403", "404"].iter().any(|code| {
        text.strip_prefix(code)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', ':']))
    })
}

/// Small words with a name of their own.
fn said(id: &'static str, words: impl Into<SharedString>) -> ObservedElement<Stateful<Div>> {
    let words = words.into();
    row()
        .id(id)
        .test_support()
        .aria_label(words.clone())
        .min_w_0()
        .child(tiny(words).dim())
}

/// One of a terminal's 16 colors, by what the theme has for it.
fn ansi(n: u8, c: Colors) -> Hsla {
    match n % 8 {
        0 => c.t3,
        1 => c.bad,
        2 => c.good,
        3 => c.wait_word,
        4 => c.run_word,
        5 => c.kw,
        6 => c.ty,
        _ => c.t1,
    }
}

/// A span's text in its style; a link opens in the browser. Its color is its description.
fn span(k: usize, s: &Span, c: Colors) -> impl IntoElement + use<> {
    let st = &s.style;
    let hsla = |color: Color| match color {
        Color::Ansi(n) => ansi(n, c),
        Color::Rgb(r, g, b) => rgb(u32::from_be_bytes([0, r, g, b])).into(),
    };
    let href = st.href.clone();
    div()
        .id(k)
        .test_support()
        .aria_label(s.text.clone())
        .relative()
        .when_some(st.fg, |d, color| {
            d.aria_description(color.to_string())
                .text_color(hsla(color))
        })
        .when_some(st.bg, |d, color| d.bg(hsla(color).opacity(0.3)))
        .when(st.bold, |d| d.font_weight(FontWeight::BOLD))
        .when(st.dim, |d| d.opacity(0.6))
        .when(st.italic, |d| d.italic())
        .when(st.underline, |d| d.underline())
        .when_some(href, |d, href| {
            unselecting(d.underline())
                .when(st.fg.is_none(), |d| d.text_color(c.run_word))
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    crate::util::open_link(&href, cx);
                })
                .child(target(None, Some(s.text.clone().into())))
        })
        .child(s.text.clone())
}
