use std::ops::Range;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, Context, InteractiveElement, IntoElement, ListHorizontalSizingBehavior,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, UniformListScrollHandle,
    Window, div, prelude::FluentBuilder, uniform_list,
};
use kernel::proc::{self as procs, Proc};
use kernel::resource::Interest;

use super::{Processes, Row};
use ui::page::{button, labeled, muted, row};
use ui::{self, space, text, theme};

/// The lines of the log drawn.
const SHOWN: usize = 500;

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
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(space::SM)
            .when_some(failure, |d, failure| {
                d.child(
                    row()
                        .flex_wrap()
                        .child(labeled(
                            "processes.log.error",
                            format!("Could not read the host log: {failure}"),
                        ))
                        .child(button(
                            "processes.log.retry",
                            "Retry",
                            !loading,
                            cx,
                            |this, _, cx| {
                                if let Some((_, log)) = &this.log {
                                    log.refresh(cx);
                                }
                            },
                        )),
                )
            })
            .when(loading, |d| d.child(muted("Loading process log…", cx)))
            .when(line_count == 0 && !loading && failure.is_none(), |d| {
                d.child(muted("No process output yet.", cx))
            })
            .when(line_count > SHOWN, |d| {
                d.child(muted(
                    format!(
                        "Last {SHOWN} lines · {} earlier lines are available",
                        line_count - SHOWN,
                    ),
                    cx,
                ))
                .child(button(
                    "processes.log.older",
                    "Copy available log",
                    true,
                    cx,
                    |this, _, cx| {
                        let lines = if this.scope.id().is_local() {
                            this.repo
                                .as_ref()
                                .zip(this.selected.as_ref())
                                .and_then(|(repo, name)| {
                                    procs::get_in(cx, this.scope.id(), repo, name)
                                })
                                .map(|run| run.read(cx).log.iter().cloned().collect::<Vec<_>>())
                        } else {
                            this.log
                                .as_ref()
                                .and_then(|(_, r)| r.read(cx).value.clone())
                        };
                        if let Some(lines) = lines {
                            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                                lines.join("\n"),
                            ));
                        }
                    },
                ))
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
                    div()
                        .id(("processes.log.line", ix))
                        .test_support()
                        .h(theme::rail::meta_row())
                        .whitespace_nowrap()
                        .child(line)
                })
                .collect::<Vec<_>>()
        });
        let lines = uniform_list("processes.log.lines", count, row)
            .track_scroll(&self.log_scroll)
            .with_width_from_item(Some(widest))
            .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
            .size_full()
            .font_family(theme::mono(cx))
            .text_size(text::small())
            .line_height(theme::rail::meta_row());
        div()
            .id("processes.log")
            .test_support()
            .when_some(a11y_label, |d, label| d.aria_label(label))
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .p(space::SM)
            .rounded(ui::radius::ITEM)
            .bg(theme(cx).code)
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
