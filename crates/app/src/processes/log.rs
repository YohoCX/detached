use std::ops::Range;

use gpui_kit::{
    AnyElement, ClipboardItem, Context, IntoElement, ListHorizontalSizingBehavior, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, UniformListScrollHandle, Window,
    prelude::FluentBuilder, uniform_list,
};
use kernel::proc::{self as procs, Proc};
use kernel::resource::Interest;
use kit::basis::{Icon, column, row, tiny};
use kit::controls::button;
use kit::patterns::banner;
use kit::tokens::{height, radius, space, text};
use kit::{Tone, colors, theme};

use super::{Processes, Row, tracked};

/// The lines of the log drawn.
const SHOWN: usize = 500;
/// Maximum visible lines before the log view scrolls internally.
const MAX_VISIBLE_LINES: usize = 14;

impl Processes {
    pub(super) fn sync_log(&mut self, entries: &[Row], cx: &mut Context<Self>) {
        let watched = self
            .scope
            .id()
            .is_local()
            .then(|| self.repo.as_deref().zip(self.selected.as_deref()))
            .flatten()
            .and_then(|(repo, name)| procs::get_in(cx, self.scope.id(), repo, name));
        match watched {
            Some(p) if self.watched_log.as_ref().map(|(id, _)| *id) != Some(p.entity_id()) => {
                self.watched_log = Some((p.entity_id(), cx.observe(&p, |_, _, cx| cx.notify())));
            }
            None => self.watched_log = None,
            _ => {}
        }
        let log = self
            .repo
            .as_ref()
            .zip(self.selected.as_ref())
            .filter(|(_, name)| {
                !self.scope.id().is_local() && entries.iter().any(|e| &e.name == *name)
            });
        match log {
            Some((repo, name)) if self.log.as_ref().is_none_or(|(old, _)| old != name) => {
                let log = procs::log_in(cx, self.scope.clone(), repo, name);
                self.log = Some((name.clone(), Interest::shared_view(log, cx)));
            }
            None => self.log = None,
            _ => {}
        }
        let log_target = self
            .repo
            .clone()
            .zip(self.selected.clone())
            .map(|(repo, name)| (self.scope.id().clone(), repo, name));
        if log_target != self.log_target {
            self.log_target = log_target;
            self.log_scroll = UniformListScrollHandle::new();
        }
    }

    pub(super) fn process_log(
        &self,
        run: Option<&Proc>,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let remote = self.log.as_ref().map(|(_, log)| log.read(cx));
        let line_count = if self.scope.id().is_local() {
            run.map_or(0, |p| p.log.len())
        } else {
            remote
                .and_then(|log| log.value.as_ref())
                .map_or(0, Vec::len)
        };
        let shown_count = line_count.min(SHOWN);
        let start = line_count - shown_count;
        let a11y = window.is_a11y_active() || cx.is_test();
        let (widest, a11y_label) = if shown_count == 0 {
            (0, None)
        } else if self.scope.id().is_local() {
            run.map_or((0, None), |p| log_meta(p.log.iter().skip(start), a11y))
        } else {
            remote
                .and_then(|log| log.value.as_ref())
                .map_or((0, None), |lines| log_meta(lines[start..].iter(), a11y))
        };
        let loading = !self.scope.id().is_local() && remote.is_none_or(|r| r.loading());
        let failure = remote.and_then(|r| r.error.as_ref());
        let retry_this = cx.weak_entity();
        let copy_this = cx.weak_entity();
        column()
            .w_full()
            .gap(space::SM)
            .when_some(failure, |d, failure| {
                let retry = button("processes.log.retry", "Retry")
                    .disabled(loading)
                    .on_click(move |_, _, cx| {
                        retry_this
                            .update(cx, |this, cx| {
                                if let Some((_, log)) = &this.log {
                                    log.refresh(cx);
                                }
                            })
                            .ok();
                    });
                d.child(
                    banner(
                        "processes.log.error",
                        format!("Could not read the host log: {failure}"),
                    )
                    .tone(Tone::Bad)
                    .button(retry),
                )
            })
            .when(loading, |d| d.child(tiny("Loading process log…").dim()))
            .when(line_count == 0 && !loading && failure.is_none(), |d| {
                d.child(tiny("No process output yet.").dim())
            })
            .when(line_count > SHOWN, |d| {
                let note = format!(
                    "Last {SHOWN} lines · {} earlier lines are available",
                    line_count - SHOWN,
                );
                let copy_btn = button("processes.log.older", "Copy available log")
                    .quiet()
                    .icon(Icon::Copy)
                    .on_click(move |_, _, cx| {
                        copy_this
                            .update(cx, |this, cx| {
                                let lines = if this.scope.id().is_local() {
                                    this.repo
                                        .as_ref()
                                        .zip(this.selected.as_ref())
                                        .and_then(|(repo, name)| {
                                            procs::get_in(cx, this.scope.id(), repo, name)
                                        })
                                        .map(|run| {
                                            run.read(cx).log.iter().cloned().collect::<Vec<_>>()
                                        })
                                } else {
                                    this.log
                                        .as_ref()
                                        .and_then(|(_, r)| r.read(cx).value.clone())
                                };
                                if let Some(lines) = lines {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        lines.join("\n"),
                                    ));
                                }
                            })
                            .ok();
                    });
                d.child(
                    row()
                        .flex_wrap()
                        .justify_between()
                        .child(tiny(note).dim())
                        .child(copy_btn),
                )
            })
            .when(shown_count > 0, |d| {
                d.child(self.log_view(shown_count, widest, a11y_label, cx))
            })
            .into_any_element()
    }

    fn log_view(
        &self,
        count: usize,
        widest: usize,
        a11y_label: Option<SharedString>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let row = cx.processor(|this, range: Range<usize>, _, cx| {
            let local_log = this
                .scope
                .id()
                .is_local()
                .then(|| {
                    this.repo
                        .as_ref()
                        .zip(this.selected.as_ref())
                        .and_then(|(repo, name)| procs::get_in(cx, this.scope.id(), repo, name))
                })
                .flatten()
                .map(|p| p.read(cx));
            let remote_log = (!this.scope.id().is_local())
                .then(|| {
                    this.log
                        .as_ref()
                        .and_then(|(_, r)| r.read(cx).value.as_ref())
                })
                .flatten();
            range
                .map(|ix| {
                    let line = if let Some(p) = local_log {
                        let start = p.log.len().saturating_sub(SHOWN);
                        p.log.get(start + ix).cloned().unwrap_or_default()
                    } else if let Some(lines) = remote_log {
                        let start = lines.len().saturating_sub(SHOWN);
                        lines.get(start + ix).cloned().unwrap_or_default()
                    } else {
                        String::new()
                    };
                    tracked(("processes.log.line", ix))
                        .h(height::line())
                        .whitespace_nowrap()
                        .child(line)
                })
                .collect::<Vec<_>>()
        });
        let lines = uniform_list("processes.log.lines", count, row)
            .track_scroll(&self.log_scroll)
            .with_width_from_item(Some(widest))
            .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
            .flex_1()
            .w_full()
            .min_h_0()
            .font_family(theme(cx).mono.clone())
            .text_size(text::code())
            .line_height(height::line());
        let c = colors(cx);
        // Fixed height keeps uniform_list from collapsing inside the scrolling page.
        let box_height = height::line() * count.clamp(1, MAX_VISIBLE_LINES) as f32 + space::SM * 2.;
        tracked("processes.log")
            .when_some(a11y_label, |d, label| d.aria_label(label))
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .h(box_height)
            .p(space::SM)
            .rounded(radius::ROW)
            .bg(c.code)
            .text_color(c.t1)
            .overflow_hidden()
            .child(lines)
    }
}

/// The widest visible line index and, when a11y asks for it, the joined log text.
fn log_meta<'a>(
    lines: impl Iterator<Item = &'a String>,
    a11y: bool,
) -> (usize, Option<SharedString>) {
    let mut widest = (0usize, 0usize);
    let mut joined = a11y.then(String::new);
    for (i, line) in lines.enumerate() {
        if line.len() > widest.1 {
            widest = (i, line.len());
        }
        if let Some(buf) = &mut joined {
            if i > 0 {
                buf.push('\n');
            }
            buf.push_str(line);
        }
    }
    (widest.0, joined.map(SharedString::from))
}
