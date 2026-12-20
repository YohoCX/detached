//! Review detail header, repository table, availability summary and action controls.

use detached_core::sessions::Workset;
use detached_core::sessions::acceptance::{Action, Row};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Role, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use kernel::workspace::Workspace;

use super::super::{data, readiness};
use super::{COL_WEIGHTS, Current, Review, confirmation, hinted, repos, status_text};
use crate::{keymap, sessions};
use ui::key_hints::HintClick;
use ui::theme::mono;
use ui::{self, Signal, radius, space, text, theme};

impl Review {
    pub(super) fn details_header(&self, set: &Workset, queue_len: usize, cx: &App) -> Div {
        let t = theme(cx);
        let meta = data::session_signal(cx, Some(set));
        let overlap = self
            .overlaps
            .get(&set.id)
            .and_then(|o| o.loaded(cx))
            .and_then(|o| o.value.as_deref())
            .map(|o| match o {
                [] => "No file overlap with other sessions".to_owned(),
                o => o
                    .iter()
                    .map(|o| format!("Overlaps {} on {}", o.session, o.paths.join(", ")))
                    .collect::<Vec<_>>()
                    .join(" · "),
            });
        let sid = set.id.clone();
        let status = status_text(&meta);
        div()
            .flex()
            .flex_col()
            .gap(space::XS)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::MD)
                    .child(ui::signal_dot(meta.signal, cx))
                    .child(
                        div()
                            .id("review.title")
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(text::body())
                            .child(set.name.clone()),
                    )
                    .when(queue_len <= 1, |d| {
                        d.child(
                            ui::signal_pill(
                                ("review.status", 0usize),
                                meta.sub_right_signal.unwrap_or(Signal::Neutral),
                                status.clone(),
                                cx,
                            )
                            .test_support()
                            .aria_label(status),
                        )
                    })
                    .child(
                        ui::quiet_button("review.room", "Open room →", cx)
                            .test_support()
                            .on_hint_click(move |_, w, cx| sessions::select(&sid, w, cx)),
                    ),
            )
            .child(
                div()
                    .font_family(mono(cx))
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(
                        std::iter::once(meta.sub_left)
                            .chain(overlap)
                            .collect::<Vec<_>>()
                            .join(" · "),
                    ),
            )
    }

    pub(super) fn details_actions(
        &self,
        current: &Current,
        set: &Workset,
        queue_len: usize,
        rows: &[Row],
        cx: &Context<Self>,
    ) -> AnyElement {
        let online = current.online(cx);
        if let Some((action, selected)) = &self.confirm {
            return confirmation(
                action,
                selected,
                online,
                current.can_confirm(action, selected, cx),
                cx,
            )
            .into_any_element();
        }
        let loading = current.rows.read(cx).loading();
        let left = left_actions(queue_len, loading, cx);
        let right = right_actions(current, &set.name, rows, online, cx);
        div()
            .id("review.actions")
            .test_support()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(space::SM)
            .min_h(ui::theme::control::height())
            .min_w_0()
            .child(left)
            .child(right)
            .into_any_element()
    }

    pub(super) fn repo_table(
        &self,
        current: &Current,
        rows: &[Row],
        merge_known: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let allow_check =
            current.online(cx) && !current.run.read(cx).running && self.confirm.is_none();
        let header = [
            "Repository",
            "Base",
            "Commit / Ahead",
            "Gate",
            "Council",
            "Merge result",
        ];
        div()
            .id("review.table")
            .test_support()
            .flex()
            .flex_col()
            .px(space::LG)
            .rounded(radius::ITEM)
            .bg(t.card)
            .child(
                div()
                    .flex()
                    .gap(space::LG)
                    .py(space::MD)
                    .text_size(text::label())
                    .text_color(t.muted)
                    .children(
                        header.into_iter().zip(COL_WEIGHTS).map(|(h, w)| {
                            div().flex_1().flex_grow(w).min_w_0().truncate().child(h)
                        }),
                    ),
            )
            .children(
                rows.iter()
                    .enumerate()
                    .map(|(i, row)| Self::row(current, row, i, allow_check, merge_known, cx)),
            )
    }
}

pub(super) fn refresh_button(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    cx: &Context<Review>,
) -> impl IntoElement + use<> {
    let b = ui::quiet_button(id, label, cx)
        .role(Role::Button)
        .aria_label(label)
        .when(!enabled, |b| b.opacity(0.5).cursor_default())
        .when(enabled, |b| {
            b.tab_index(0).on_hint_click(cx.listener(|this, _, _, cx| {
                if let Some(current) = &this.current
                    && !current.rows.read(cx).loading()
                {
                    current.rows.refresh(cx);
                }
            }))
        });
    ui::disabled(b, !enabled).test_support()
}

pub(super) fn merge_availability(
    current: &Current,
    merge_rows: Option<&[Row]>,
    online: bool,
    running: bool,
    cx: &App,
) -> String {
    let loaded = current.rows.loaded(cx);
    if !online {
        "Reconnect to check merge availability".into()
    } else if running {
        "Acceptance in progress".into()
    } else if let Some(error) = loaded.and_then(|r| r.error.as_ref()) {
        format!("Merge availability unknown · {error}")
    } else if let Some(rows) = merge_rows {
        readiness::summary(rows)
    } else if current.rows.read(cx).loading() {
        "Checking merge availability…".into()
    } else {
        "Merge availability unknown · Refresh to check again".into()
    }
}

pub(super) fn availability_bar(
    availability: String,
    show_refreshing: bool,
    cx: &App,
) -> impl IntoElement + use<> {
    let t = theme(cx);
    let avail_tip = availability.clone();
    div()
        .id("review.availability")
        .test_support()
        .aria_label(availability.clone())
        .flex()
        .items_center()
        .gap(space::SM)
        .min_w_0()
        .overflow_hidden()
        .text_size(text::small())
        .tooltip(move |w, cx| Tooltip::new(avail_tip.clone()).build(w, cx))
        .child(div().min_w_0().truncate().child(availability))
        .when(show_refreshing, |d| {
            d.child(
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .text_color(t.muted)
                    .child("· Refreshing…"),
            )
        })
}

fn left_actions(queue_len: usize, loading: bool, cx: &Context<Review>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(space::SM)
        .when(queue_len > 1, |d| {
            d.child(hinted(
                "review.skip",
                "Move to end of queue",
                cx.listener(|this, _, _, cx| this.skip(cx)),
                cx,
            ))
        })
        .child(hinted(
            "review.rework",
            "Rework via Diff Notes",
            cx.listener(|this, _, w, cx| this.rework(w, cx)),
            cx,
        ))
        .child(refresh_button("review.refresh", "Refresh", !loading, cx))
}

fn right_actions(
    current: &Current,
    set_name: &str,
    rows: &[Row],
    online: bool,
    cx: &Context<Review>,
) -> Div {
    let t = theme(cx);
    let running = current.run.read(cx).running;
    let loaded = current.rows.loaded(cx);
    let merge_targets: Vec<_> = current
        .merge_rows(cx)
        .into_iter()
        .flatten()
        .filter(|r| readiness::can_merge(r))
        .collect();
    let merge = merge_targets.len();
    let merge_label = format!("Accept & merge ({})", repos(merge));
    let merge_aria = match merge_targets.as_slice() {
        [row] if rows.len() > 1 => format!(
            "Accept & merge {} · {} excluded",
            Workspace::get(cx).name_of(&row.repo),
            rows.len() - 1,
        ),
        _ => merge_label.clone(),
    };
    // The table can show cached rows while the selected session's load is pending.
    let action_rows = loaded.and_then(|r| r.value.as_deref()).unwrap_or_default();
    let rebase = action_rows.iter().filter(|r| r.can_rebase()).count();
    let publish = action_rows.iter().filter(|r| r.can_publish()).count();

    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap(space::SM)
        .when(running, |d| {
            d.child(div().text_color(t.muted).child("Working…"))
        })
        .when(online && !running && publish > 0, |d| {
            let title = set_name.to_owned();
            d.child(
                ui::button(
                    "review.publish",
                    format!("Push & MR set ({})…", repos(publish)),
                    cx,
                )
                .test_support()
                .on_hint_click(cx.listener(move |this, _, _, cx| {
                    let title = title.clone();
                    this.request(Action::Publish { title }, cx);
                })),
            )
        })
        .when(online && !running && rebase > 0, |d| {
            d.child(
                ui::button(
                    "review.rebase",
                    format!("Rebase & accept ({})…", repos(rebase)),
                    cx,
                )
                .test_support()
                .on_hint_click(cx.listener(|this, _, _, cx| this.request(Action::Rebase, cx))),
            )
        })
        .when(online && !running && merge > 0, |d| {
            let chord = keymap::chord_for("review.merge", cx);
            let tip = (merge_aria != merge_label).then(|| merge_aria.clone());
            d.child(
                ui::primary_button("review.merge", merge_label.clone(), cx)
                    .test_support()
                    .role(Role::Button)
                    .aria_label(merge_aria)
                    .gap(space::SM)
                    .when_some(tip, |b, tip| {
                        b.tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                    })
                    .when(!chord.is_empty(), |b| {
                        b.child(
                            ui::kbd(chord.clone(), cx)
                                .id("review.merge.hint")
                                .test_support()
                                .aria_label(chord),
                        )
                    })
                    .on_hint_click(cx.listener(|this, _, _, cx| this.merge(cx))),
            )
        })
}
