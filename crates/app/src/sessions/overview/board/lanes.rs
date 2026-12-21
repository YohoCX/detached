use detached_core::inbox::WorkerOutcome;
use gpui_kit::base::{ElementExt, TestSupportExt};
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, relative,
};
use kernel::workset::AssignmentKind;

use super::super::Overview;
use super::Snapshot;
use super::actions::{card_quick_look, open_card};
use crate::chat::board::{Card, CardKind, Lane};
use crate::{chat, util};
use ui::key_hints::HintClick;
use ui::theme::{mono, room as room_size};
use ui::{self, Signal, radius, space, text, theme, tree};

const LANES: [Lane; 4] = [Lane::Planned, Lane::Working, Lane::NeedsYou, Lane::Done];

pub(in super::super) fn board_view(
    snap: &Snapshot,
    selected: Option<(usize, usize)>,
    narrow: bool,
    stacked: bool,
    done_expanded: bool,
    cx: &Context<Overview>,
) -> AnyElement {
    let t = theme(cx);
    let now = util::now();
    let filter_bar = snap.filter.as_ref().map(|cid| {
        let name = chat::name_of(cid, cx);
        let label = format!("Conductor: {name}");
        div()
            .id("room.board.filter")
            .test_support()
            .aria_label(label.clone())
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(space::SM)
            .px(space::MD)
            .py(space::XS)
            .border_b_1()
            .border_color(t.line)
            .bg(t.card)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(text::label())
                    .text_color(t.fg)
                    .child(label),
            )
            .child(
                ui::quiet_button("room.board.filter.clear", "All conductors (Esc)", cx)
                    .test_support()
                    .h(room_size::chip())
                    .on_hint_click(cx.listener(|this, _, _, cx| {
                        if let Some(named) = this.named.as_mut() {
                            named.board.conductor_filter = None;
                            cx.notify();
                        }
                    })),
            )
    });

    let mut active_lanes = Vec::new();
    let mut empty_pills = Vec::new();
    for (li, lane) in LANES[..3].iter().enumerate() {
        if snap.lanes[li].is_empty() {
            empty_pills.push(render_empty_pill(*lane, cx));
        } else {
            active_lanes.push(render_lane(
                li + 1,
                *lane,
                &snap.lanes[li],
                selected,
                snap.multi_conductor,
                stacked,
                now,
                cx,
            ));
        }
    }
    if snap.done_total == 0 {
        empty_pills.push(render_empty_pill(Lane::Done, cx));
    }

    let empty_strip = (!empty_pills.is_empty()
        && (!stacked || (active_lanes.is_empty() && snap.done_total == 0)))
        .then(|| {
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .min_w_0()
                .items_center()
                .gap(space::XS)
                .children(empty_pills)
        });

    let done_section = (snap.done_total > 0).then(|| {
        render_done_section(
            &snap.lanes[3],
            snap.done_total,
            selected,
            snap.multi_conductor,
            stacked,
            done_expanded,
            active_lanes.is_empty(),
            now,
            cx,
        )
    });

    let lanes_container = if stacked {
        div()
            .id("room.board.stacked")
            .test_support()
            .flex()
            .flex_col()
            .min_w_0()
            .when(!narrow, |d| d.flex_1().min_h_0().overflow_y_scroll())
            .p(space::MD)
            .gap(space::MD)
            .children(empty_strip)
            .children(active_lanes)
            .children(done_section)
    } else {
        let has_active = !active_lanes.is_empty();
        div()
            .id("room.board.lanes")
            .test_support()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .p(space::MD)
            .gap(space::SM)
            .children(empty_strip)
            .when(has_active, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .gap(space::MD)
                        .children(active_lanes),
                )
            })
            .children(done_section)
    };

    let board_this = cx.weak_entity();
    div()
        .id("room.board")
        .test_support()
        .role(Role::Group)
        .aria_label("Workers board")
        .flex()
        .flex_col()
        .min_w_0()
        .when(!narrow, |d| d.flex_1().min_h_0())
        .when(narrow, |d| d.flex_none().w_full())
        .on_prepaint(move |bounds, window, cx| {
            let next_narrow = bounds.size.width < room_size::BOARD_LANES;
            window.defer(cx, move |_, cx| {
                let _ = board_this.update(cx, |this, cx| {
                    if let Some(named) = this.named.as_mut()
                        && named.board_narrow != next_narrow
                    {
                        named.board_narrow = next_narrow;
                        cx.notify();
                    }
                });
            });
        })
        .children(filter_bar)
        .child(lanes_container)
        .into_any_element()
}

fn lane_meta(lane: Lane) -> (&'static str, &'static str, Signal) {
    match lane {
        Lane::Planned => ("room.board.lane.planned", "Planned", Signal::Neutral),
        Lane::Working => ("room.board.lane.working", "Working", Signal::Pulse),
        Lane::NeedsYou => ("room.board.lane.needsYou", "Needs you", Signal::Wait),
        Lane::Done => ("room.board.lane.done", "Done", Signal::Ready),
    }
}

fn render_empty_pill(lane: Lane, cx: &App) -> AnyElement {
    let t = theme(cx);
    let (id, title, _) = lane_meta(lane);
    div()
        .id(id)
        .test_support()
        .aria_label(format!("{title} · 0"))
        .flex()
        .flex_none()
        .items_center()
        .gap(space::XS)
        .px(space::SM)
        .py(space::XXS)
        .rounded(radius::ITEM)
        .bg(t.card_inset)
        .child(ui::signal_dot(Signal::Neutral, cx))
        .child(
            div()
                .text_size(text::label())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.muted)
                .child(title.to_uppercase()),
        )
        .child(
            div()
                .font_family(mono(cx))
                .text_size(text::label())
                .text_color(t.muted)
                .child("0"),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_lane(
    lane_num: usize,
    lane: Lane,
    cards: &[Card],
    selected: Option<(usize, usize)>,
    multi_conductor: bool,
    stacked: bool,
    now: i64,
    cx: &Context<Overview>,
) -> AnyElement {
    let t = theme(cx);
    let (id, title, signal) = lane_meta(lane);
    let total = cards.len();

    let header = div()
        .flex()
        .flex_none()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap(space::XS)
        .px(space::XS)
        .child(
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(space::XS)
                .child(ui::signal_dot(signal, cx))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(text::label())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.muted)
                        .child(title.to_uppercase()),
                ),
        )
        .child(
            div()
                .flex_none()
                .font_family(mono(cx))
                .text_size(text::label())
                .text_color(t.muted)
                .child(total.to_string()),
        );

    let items: Vec<AnyElement> = cards
        .iter()
        .enumerate()
        .map(|(idx, card)| {
            render_card(
                lane_num,
                idx,
                card,
                selected == Some((lane_num, idx)),
                multi_conductor,
                false,
                now,
                cx,
            )
        })
        .collect();

    let body = div()
        .id(SharedString::from(format!("{id}.list")))
        .flex()
        .flex_col()
        .min_w_0()
        .gap(space::XS)
        .when(!stacked, |d| d.flex_1().min_h_0().overflow_y_scroll())
        .children(items);

    div()
        .id(id)
        .test_support()
        .aria_label(format!("{title} · {total}"))
        .flex()
        .flex_col()
        .min_w_0()
        .gap(space::XS)
        .when(!stacked, |d| {
            d.flex_1()
                .min_h_0()
                .p(space::SM)
                .rounded(radius::ITEM)
                .bg(t.card_inset)
        })
        .child(header)
        .child(body)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_done_section(
    cards: &[Card],
    total: usize,
    selected: Option<(usize, usize)>,
    multi_conductor: bool,
    stacked: bool,
    expanded: bool,
    fill: bool,
    now: i64,
    cx: &Context<Overview>,
) -> AnyElement {
    let t = theme(cx);
    let (id, title, signal) = lane_meta(Lane::Done);
    let label = format!("Done · {total} (o)");
    let toggle = ui::pressable("room.board.done.more")
        .test_support()
        .role(Role::Button)
        .aria_label(label.clone())
        .aria_expanded(expanded)
        .w_full()
        .min_w_0()
        .justify_between()
        .gap(space::XS)
        .px(space::SM)
        .py(space::XS)
        .rounded(radius::ITEM)
        .hover(|s| s.bg(t.hover))
        .on_hint_click(cx.listener(|this, _, _, cx| {
            if let Some(named) = this.named.as_mut() {
                named.board.done_expanded = !named.board.done_expanded;
                cx.notify();
            }
        }))
        .child(
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(space::XS)
                .child(tree::chevron(expanded))
                .child(ui::signal_dot(signal, cx))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(text::label())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.muted)
                        .child(title.to_uppercase()),
                ),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(space::XS)
                .font_family(mono(cx))
                .text_size(text::label())
                .text_color(t.muted)
                .child(format!("{total} · o")),
        );

    let items: Vec<AnyElement> = cards
        .iter()
        .enumerate()
        .map(|(idx, card)| {
            render_card(
                4,
                idx,
                card,
                selected == Some((4, idx)),
                multi_conductor,
                true,
                now,
                cx,
            )
        })
        .collect();

    div()
        .id(id)
        .test_support()
        .aria_label(format!("{title} · {total}"))
        .flex()
        .flex_col()
        .min_w_0()
        .gap(space::XS)
        .rounded(radius::ITEM)
        .bg(t.card_inset)
        .when(!expanded, |d| d.flex_none())
        .when(expanded && !stacked && fill, |d| d.flex_1().min_h_0())
        .when(expanded && !stacked && !fill, |d| {
            d.flex_initial().min_h_0().max_h(relative(0.45))
        })
        .child(toggle)
        .when(expanded, |d| {
            d.child(
                div()
                    .id(SharedString::from(format!("{id}.list")))
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap(space::XXS)
                    .px(space::XS)
                    .pb(space::XS)
                    .when(!stacked, |d| d.flex_1().min_h_0().overflow_y_scroll())
                    .children(items),
            )
        })
        .into_any_element()
}

struct CardParts {
    glyph: &'static str,
    glyph_color: gpui_kit::Hsla,
    kind_badge: Option<String>,
    detail: String,
    age: Option<String>,
    tooltip: String,
    conductor_chip: Option<AnyElement>,
}

fn card_parts(
    card: &Card,
    multi_conductor: bool,
    one_line: bool,
    now: i64,
    cx: &Context<Overview>,
) -> CardParts {
    let t = theme(cx);
    let key = &card.key;
    let (glyph, glyph_color) = match card.lane {
        Lane::Planned => ("□", t.muted),
        Lane::Working => ("▣", t.accent),
        Lane::NeedsYou => ("▣", t.wait),
        Lane::Done => match card.outcome {
            Some(WorkerOutcome::Completed) => ("✓", t.ready),
            Some(WorkerOutcome::Failed) => ("✗", t.fail),
            _ => ("–", t.muted),
        },
    };
    let kind_badge = match &card.kind {
        CardKind::Loop { step, total } => Some(format!("Loop {step}/{total}")),
        CardKind::Council { active, total, .. } => Some(format!("Council {active}/{total}")),
        CardKind::Planned(AssignmentKind::Loop { steps }) => Some(format!("Loop · {steps} steps")),
        _ => None,
    };
    let detail_full = match card.lane {
        Lane::NeedsYou => card
            .ask
            .as_deref()
            .map(|a| format!("\"{a}\""))
            .unwrap_or_else(|| card.status.clone()),
        Lane::Working => card.step.clone().unwrap_or_else(|| card.status.clone()),
        Lane::Planned => card.status.clone(),
        Lane::Done => match card
            .report
            .as_deref()
            .and_then(|r| r.lines().map(str::trim).find(|l| !l.is_empty()))
        {
            Some(line) => format!("{} · {}", card.status, util::clip(line, 64)),
            None => card.status.clone(),
        },
    };
    let detail = card
        .detail_shown
        .clone()
        .unwrap_or_else(|| detail_full.clone());
    let age = card
        .started
        .map(|started_ms| util::age((now - started_ms / 1000).max(0)));

    let mut meta_parts = Vec::new();
    if let Some(badge) = &kind_badge {
        meta_parts.push(badge.clone());
    }
    if let Some(repo) = &card.repo {
        meta_parts.push(repo.clone());
    }
    if let Some(age) = &age {
        meta_parts.push(age.clone());
    }
    if card.tokens > 0 {
        meta_parts.push(format!("{} tokens", ui::fmt::tokens(card.tokens)));
    }
    if let Some(cid) = &card.conductor {
        meta_parts.push(format!("Conductor: {}", chat::name_of(cid, cx)));
    }
    let mut tip_lines = vec![card.title.clone()];
    if !detail_full.is_empty() {
        tip_lines.push(detail_full);
    }
    if !meta_parts.is_empty() {
        tip_lines.push(meta_parts.join(" · "));
    }
    let tooltip = tip_lines.join("\n");

    let conductor_chip = multi_conductor
        .then_some(card.conductor.as_ref())
        .flatten()
        .map(|cid| {
            let name = chat::name_of(cid, cx);
            let filter_id = cid.clone();
            ui::pressable_shrink(SharedString::from(format!(
                "room.board.card.conductor.{key}"
            )))
            .test_support()
            .role(Role::Button)
            .aria_label(name.clone())
            .max_w(relative(0.4))
            .px(space::XS)
            .py(space::XXS)
            .rounded(radius::BADGE)
            .bg(if one_line { t.card } else { t.card_inset })
            .text_size(text::label())
            .text_color(t.muted)
            .hover(|s| s.bg(t.hover).text_color(t.fg))
            .on_hint_click(cx.listener(move |this, _, window, cx| {
                if let Some(named) = this.named.as_mut() {
                    named.board.conductor_filter = Some(filter_id.clone());
                    window.focus(&this.focus, cx);
                    cx.notify();
                }
            }))
            .child(div().min_w_0().truncate().child(name))
            .into_any_element()
        });

    CardParts {
        glyph,
        glyph_color,
        kind_badge,
        detail,
        age,
        tooltip,
        conductor_chip,
    }
}

#[allow(clippy::too_many_arguments)]
fn render_card(
    lane_num: usize,
    idx: usize,
    card: &Card,
    is_selected: bool,
    multi_conductor: bool,
    one_line: bool,
    now: i64,
    cx: &Context<Overview>,
) -> AnyElement {
    let t = theme(cx);
    let key = card.key.clone();
    let parts = card_parts(card, multi_conductor, one_line, now, cx);
    let tip = SharedString::from(parts.tooltip);
    let click_key = key.clone();
    let click_chat = card.conversation.clone();
    let click_kind = card.kind.clone();
    let click_ql = card.report.is_some().then(|| card_quick_look(card, cx));

    let glyph = div()
        .flex_none()
        .text_size(text::small())
        .text_color(parts.glyph_color)
        .child(parts.glyph);
    let title = div()
        .id(SharedString::from(format!("room.board.card.title.{key}")))
        .test_support()
        .flex_1()
        .min_w_0()
        .truncate()
        .text_size(text::small())
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.fg)
        .child(card.title.clone());
    let status = div()
        .id(SharedString::from(format!("room.board.card.status.{key}")))
        .test_support()
        .min_w_0()
        .truncate()
        .text_size(text::label())
        .text_color(if card.lane == Lane::NeedsYou {
            t.wait
        } else {
            t.muted
        })
        .when(one_line, |d| d.flex_initial().max_w(relative(0.4)))
        .when(!one_line, |d| d.flex_1())
        .child(parts.detail.clone());
    let age = parts.age.map(|age| {
        div()
            .flex_none()
            .font_family(mono(cx))
            .text_size(text::label())
            .text_color(t.muted)
            .child(age)
    });

    let base = if one_line {
        div().rounded(radius::ITEM).items_center().gap(space::SM)
    } else {
        ui::card(div(), cx)
            .flex_col()
            .overflow_hidden()
            .gap(space::XXS)
    };
    let hover_bg = if one_line { t.hover } else { t.card_hover };

    let el = base
        .id(SharedString::from(format!("room.board.card.{key}")))
        .test_support()
        .role(Role::Button)
        .tab_index(0)
        .aria_label(card.title.clone())
        .aria_description(parts.detail)
        .aria_selected(is_selected)
        .tooltip(ui::tooltip::for_text(tip))
        .flex()
        .flex_none()
        .w_full()
        .min_w_0()
        .px(space::SM)
        .py(space::XS)
        .cursor_pointer()
        .when(is_selected, |d| {
            d.bg(t.selected).shadow(vec![ui::marker(cx)])
        })
        .when(!is_selected, |d| d.hover(move |s| s.bg(hover_bg)))
        .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
        .on_hint_click(cx.listener(move |this, _, window, cx| {
            if let Some(named) = this.named.as_mut() {
                named.board.lane = lane_num;
                named.board.index = idx;
                named.board.selected = Some(click_key.clone());
                window.focus(&this.focus, cx);
                cx.notify();
            }
            open_card(
                click_chat.as_ref(),
                &click_kind,
                click_ql.as_ref(),
                window,
                cx,
            );
        }));
    let el = if one_line {
        el.child(glyph)
            .child(title)
            .child(status)
            .children(age)
            .children(parts.conductor_chip)
    } else {
        el.child(
            div()
                .flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(space::XS)
                .child(glyph)
                .child(title)
                .when_some(parts.kind_badge, |d, badge| {
                    d.child(
                        div()
                            .flex_none()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(badge),
                    )
                })
                .children(age),
        )
        .child(
            div()
                .flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap(space::XS)
                .child(status)
                .children(parts.conductor_chip),
        )
    };
    el.into_any_element()
}
