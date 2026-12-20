use std::path::Path;

use detached_core::council::track::Fate;
use detached_core::council::{Finding, Run};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, Context, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};
use ui::Edge;
use ui::key_hints::HintClick;
use ui::theme::{GAP, space, text};
use ui::{self, theme};

use super::super::severity;
use super::{FindingsFilter, RunView};

fn short_location(file: &str, line: u32) -> String {
    let name = Path::new(file)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(file);
    if line > 0 {
        format!("{name}:{line}")
    } else {
        name.to_string()
    }
}

fn finding_row_marks(
    f: &Finding,
    full_loc: String,
    said: String,
    fate: Option<&Fate>,
    verdict: &str,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let show_mark = verdict != "unverified" || !matches!(fate, None | Some(Fate::Open));
    let short_mark = match fate {
        Some(Fate::Fixed) => "fixed",
        Some(Fate::FixReady) => "fix ready",
        Some(Fate::Dismissed(_)) => "dismissed",
        Some(Fate::Deferred) => "deferred",
        None | Some(Fate::Open) => verdict,
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .min_h(theme::council::status_button())
        .max_w(theme::control::repo_chip_max())
        .overflow_hidden()
        .gap(space::XS)
        .text_size(text::small())
        .text_color(t.muted)
        .when(!f.file.is_empty(), |d| {
            d.child(
                div()
                    .id(SharedString::from(format!("council.location.{}", f.id)))
                    .test_support()
                    .aria_label(full_loc)
                    .min_w_0()
                    .truncate()
                    .font_family(theme::mono(cx))
                    .child(short_location(&f.file, f.line)),
            )
        })
        .when(show_mark, |d| {
            d.child(
                div()
                    .id(SharedString::from(format!("council.mark.{}", f.id)))
                    .test_support()
                    .aria_label(said)
                    .flex_none()
                    .max_w(theme::rail::SUB_RIGHT_NARROW_MAX)
                    .min_w_0()
                    .truncate()
                    .child(short_mark.to_string()),
            )
        })
        .into_any_element()
}

impl RunView {
    fn finding_row_actions(
        &self,
        f: &Finding,
        fate: Option<&Fate>,
        row_trigger: Option<&FocusHandle>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let small = |id: SharedString, icon: ui::Icon, title: &'static str| {
            ui::titled(
                ui::icon_button(id, icon.size(theme::control::SMALL_ICON), cx)
                    .h(theme::council::status_button())
                    .min_w(theme::council::status_button())
                    .px(space::XXS),
                title,
            )
            .test_support()
        };
        let mut actions = div().flex().gap(space::XS);
        if !f.file.is_empty() {
            let finding = f.clone();
            let id = SharedString::from(format!("council.row.open.{}", f.id));
            actions = actions.child(small(id, ui::Icon::File, "Open").on_hint_click(cx.listener(
                move |v, _, window, cx| {
                    cx.stop_propagation();
                    v.select(&finding, cx);
                    v.open_finding_file(&finding, window, cx);
                },
            )));
        }
        if self.can_fix(&f.id, cx) {
            let finding = f.clone();
            let id = SharedString::from(format!("council.row.fix.{}", f.id));
            actions = actions.child(
                small(id, ui::Icon::Edit, "Fix…")
                    .when_some(row_trigger, |b, trigger| b.track_focus(trigger))
                    .on_hint_click(cx.listener(move |v, _, window, cx| {
                        cx.stop_propagation();
                        v.select(&finding, cx);
                        v.open_fix(true, window, cx);
                    })),
            );
        }
        if !self.read_only && matches!(fate, Some(Fate::Open | Fate::FixReady)) {
            let finding = f.clone();
            let id = SharedString::from(format!("council.row.dismiss.{}", f.id));
            actions = actions.child(small(id, ui::Icon::Close, "Dismiss…").on_hint_click(
                cx.listener(move |v, _, window, cx| {
                    cx.stop_propagation();
                    v.select(&finding, cx);
                    v.ask_reason(finding.id.clone(), window, cx);
                }),
            ));
        }
        actions.into_any_element()
    }

    fn finding_row(&self, f: &Finding, window: &Window, cx: &Context<Self>) -> AnyElement {
        let t = theme(cx);
        let on = self.selected.as_ref() == Some(&f.id);
        let fate = self.mark(&f.id, cx).map(|(_, fate)| fate);
        let ids = [&*self.repo, &self.task, &self.round, &f.id];
        let running = kernel::council::fixes::find_in(self.scope.id(), &ids.into(), cx)
            .is_some_and(|x| {
                use kernel::council::fixes::Phase;
                matches!(
                    x.read(cx).phase,
                    Phase::Making | Phase::Working | Phase::Checking
                )
            });
        let verdict = f.verdict.as_deref().unwrap_or("unverified");
        let said = match &fate {
            Some(fate) => format!("{verdict} · {}", fate.text()),
            None => verdict.to_string(),
        };
        let full_loc = if f.file.is_empty() {
            String::new()
        } else if f.line > 0 {
            format!("{}:{}", f.file, f.line)
        } else {
            f.file.clone()
        };
        let tip = SharedString::from(if full_loc.is_empty() {
            format!("{}\n{} · {said}", f.title, f.severity)
        } else {
            format!("{}\n{full_loc} · {} · {said}", f.title, f.severity)
        });
        let row_trigger = self
            .fixes
            .get(&f.id)
            .map(|(card, _)| &card.read(cx).row_trigger);
        let actions = self.finding_row_actions(f, fate.as_ref(), row_trigger, cx);
        let ground = if on {
            t.active_bg
        } else {
            t.panel_bg.blend(t.hover)
        };
        let marks = finding_row_marks(f, full_loc, said, fate.as_ref(), verdict, cx);
        let finding = f.clone();
        ui::row(
            SharedString::from(format!("council.finding.{}", f.id)),
            on,
            cx,
        )
        .test_support()
        .aria_selected(on)
        .aria_label(format!("{} · {verdict} · {}", f.severity, f.title))
        .aria_description(tip.clone())
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .group(ui::HOVER)
        .w_full()
        .flex_none()
        .h(theme::room::row())
        .gap(space::SM)
        .px(space::MD)
        .py(space::XS)
        .when(
            matches!(fate, Some(Fate::Dismissed(_) | Fate::Deferred)),
            |r| r.opacity(0.55),
        )
        .child(ui::dot(severity(&f.severity, cx)))
        .child(
            div()
                .id("title")
                .test_support()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .child(f.title.clone()),
        )
        .when(running, |d| d.child(ui::spinner(t.accent)))
        .child(ui::hover_slot_pinned(
            marks,
            actions,
            ground,
            row_trigger.is_some_and(|trigger| trigger.is_focused(window)),
        ))
        .on_hint_click(cx.listener(move |v, _, window, cx| {
            window.focus(&v.findings_focus, cx);
            v.select(&finding, cx);
        }))
        .into_any_element()
    }

    fn findings_list(&self, run: &Run, window: &Window, cx: &Context<Self>) -> AnyElement {
        let t = theme(cx);
        let filtered: Vec<&Finding> = run
            .findings
            .iter()
            .filter(|f| self.matches_filter(f, cx))
            .collect();
        let view = cx.entity().downgrade();
        let filter_bar = div()
            .flex()
            .flex_none()
            .items_center()
            .px(space::SM)
            .pb(space::XS)
            .child(ui::segmented(
                "council.findings.filter",
                &[
                    (FindingsFilter::All, "All"),
                    (FindingsFilter::Open, "Open"),
                    (FindingsFilter::Verified, "Verified"),
                ],
                self.filter,
                move |filter, window, cx| {
                    let _ = view.update(cx, |v, cx| v.set_filter(filter, window, cx));
                },
                cx,
            ));
        let mut first_group = true;
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(filter_bar)
            .child(
                div()
                    .id("council.findings.list")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .pr(space::SM)
                    .overflow_y_scroll()
                    .children(["critical", "major", "minor"].into_iter().map(|s| {
                        let has = filtered.iter().any(|f| f.severity == s);
                        let top = if has && first_group {
                            first_group = false;
                            space::XS
                        } else {
                            space::SM
                        };
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .overflow_hidden()
                            .when(has, |d| {
                                d.child(
                                    div()
                                        .px(space::MD)
                                        .pt(top)
                                        .pb(space::XXS)
                                        .text_size(text::label())
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme(cx).muted)
                                        .child(s.to_uppercase()),
                                )
                            })
                            .children(
                                filtered
                                    .iter()
                                    .copied()
                                    .filter(|f| f.severity == s)
                                    .map(|f| self.finding_row(f, window, cx)),
                            )
                    }))
                    .when(filtered.is_empty() && !run.findings.is_empty(), |d| {
                        d.child(
                            div()
                                .id("council.findings.empty")
                                .test_support()
                                .px(space::MD)
                                .py(space::SM)
                                .text_size(text::small())
                                .text_color(t.muted)
                                .child("No matching findings"),
                        )
                    })
                    .when(!run.set_aside.is_empty(), |d| {
                        d.child(
                            ui::row("council.setAside", self.show_aside, cx)
                                .test_support()
                                .min_w_0()
                                .overflow_hidden()
                                .child(
                                    div()
                                        .truncate()
                                        .child(format!("Set aside ({})", run.set_aside.len())),
                                )
                                .on_hint_click(cx.listener(|v, _, _, cx| {
                                    v.show_aside = !v.show_aside;
                                    cx.notify();
                                })),
                        )
                    })
                    .when(self.show_aside, |d| {
                        d.children(
                            run.set_aside
                                .iter()
                                .map(|f| self.finding_row(f, window, cx)),
                        )
                    }),
            )
            .into_any_element()
    }

    fn finding_detail_meta(&self, f: &Finding, cx: &Context<Self>) -> AnyElement {
        let t = theme(cx);
        let verdict = f.verdict.as_deref().unwrap_or("unverified");
        let where_text = SharedString::from(format!("{}:{}", f.file, f.line));
        let open_finding = f.clone();
        let location_tip: SharedString = if f.file.is_empty() {
            where_text.clone()
        } else {
            format!("Open {where_text}").into()
        };
        div()
            .id("council.detail.meta")
            .test_support()
            .flex()
            .flex_none()
            .w_full()
            .items_center()
            .gap(space::XS)
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(text::small())
            .text_color(t.muted)
            .child(
                div()
                    .flex_none()
                    .child(format!("{} · {verdict} ·", f.severity)),
            )
            .child(
                div()
                    .id("council.detail.location")
                    .test_support()
                    .min_w_0()
                    .truncate()
                    .font_family(theme::mono(cx))
                    .when(!f.file.is_empty(), |d| {
                        d.cursor_pointer()
                            .text_color(t.accent)
                            .hover(|s| s.underline())
                            .on_hint_click(cx.listener(move |v, _, window, cx| {
                                v.open_finding_file(&open_finding, window, cx);
                            }))
                    })
                    .tooltip(move |window, cx| Tooltip::new(location_tip.clone()).build(window, cx))
                    .child(where_text),
            )
            .when(!f.sources.is_empty(), |d| {
                let from = SharedString::from(format!("· {}", f.sources.join(", ")));
                let tip = from.clone();
                d.child(
                    div()
                        .id("council.detail.sources")
                        .test_support()
                        .max_w(theme::council::sources_max())
                        .min_w_0()
                        .truncate()
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                        .child(from),
                )
            })
            .into_any_element()
    }

    fn findings_detail(&self, has_fix_form: bool, cx: &Context<Self>) -> AnyElement {
        div()
            .id("council.findings.detail")
            .test_support()
            .flex()
            .flex_col()
            .size_full()
            .px(GAP)
            .overflow_y_scroll()
            .gap(GAP)
            .when_some(self.selected_data.as_ref(), |d, f| {
                d.child(
                    div()
                        .flex_none()
                        .min_w_0()
                        .text_size(text::heading())
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(f.title.clone()),
                )
                .child(self.finding_detail_meta(f, cx))
                .children(self.actions(f, cx))
                .when(!has_fix_form, |d| {
                    d.children(self.fixes.get(&f.id).map(|(c, _)| c.clone()))
                })
            })
            .when_some(self.markdown.clone(), |d, m| {
                d.child(
                    div()
                        .flex_none()
                        .w_full()
                        .min_w_0()
                        .overflow_hidden()
                        .child(m),
                )
            })
            .into_any_element()
    }

    fn findings_diff(&self, run: &Run, cx: &Context<Self>) -> Option<AnyElement> {
        let diff = self.diff.clone()?;
        let range_note = run.reviewed_range.as_ref().map_or_else(
            || "Archive has no pinned revisions. Diff: HEAD → working tree.".into(),
            |(a, b)| format!("Reviewed range: {a}..{b}"),
        );
        let line = theme(cx).line;
        Some(
            ui::pane("council.findings.diff", Edge::Top, 360., 120., 1400.)
                .named("Finding diff divider")
                .max_h(gpui_kit::relative(0.45))
                .flex()
                .flex_col()
                .gap(space::SM)
                .pt(GAP)
                .px(GAP)
                .border_t_1()
                .border_color(line)
                .child(
                    div()
                        .id("council.diff.range")
                        .test_support()
                        .aria_label(range_note.clone())
                        .flex_none()
                        .min_w_0()
                        .truncate()
                        .text_size(text::small())
                        .text_color(theme(cx).muted)
                        .child(range_note),
                )
                .child(
                    div()
                        .id("council.diff")
                        .test_support()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .overflow_hidden()
                        .child(diff),
                )
                .into_any_element(),
        )
    }

    pub(super) fn findings(&self, run: &Run, window: &Window, cx: &Context<Self>) -> AnyElement {
        let fix_form = self
            .selected_data
            .as_ref()
            .and_then(|f| self.fixes.get(&f.id))
            .map(|(c, _)| c.clone())
            .filter(|c| !c.read(cx).idle());
        let line = theme(cx).line;
        div()
            .id("council.findings")
            .test_support()
            .track_focus(&self.findings_focus)
            .on_key_down(cx.listener(|v, e: &KeyDownEvent, window, cx| {
                let m = &e.keystroke.modifiers;
                if m.control || m.alt || m.platform || !crate::keymap::navigating(window) {
                    return;
                }
                match e.keystroke.key.as_str() {
                    "j" | "down" => {
                        v.step_finding(1, cx);
                        cx.stop_propagation();
                    }
                    "k" | "up" => {
                        v.step_finding(-1, cx);
                        cx.stop_propagation();
                    }
                    "enter" if v.findings_focus.is_focused(window) => {
                        if let Some(f) = v.selected_data.clone() {
                            v.open_finding_file(&f, window, cx);
                            cx.stop_propagation();
                        }
                    }
                    _ => {}
                }
            }))
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .child(
                ui::pane("council.findings.list", Edge::Right, 320., 200., 700.)
                    .named("Findings list divider")
                    .max_w(gpui_kit::relative(0.45))
                    .h_full()
                    .border_r_1()
                    .border_color(line)
                    .child(self.findings_list(run, window, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .h_full()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .child(self.findings_detail(fix_form.is_some(), cx)),
                    )
                    .when_some(fix_form, |d, form| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_none()
                                .min_h_0()
                                .max_h(gpui_kit::relative(0.55))
                                .overflow_hidden()
                                .px(GAP)
                                .pb(GAP)
                                .child(form),
                        )
                    })
                    .children(self.findings_diff(run, cx)),
            )
            .into_any_element()
    }
}
