//! Kanban board columns, draggable cards, hover actions, context menu and transition picker.

use kernel::workspace;
use std::collections::{BTreeMap, HashMap};

use detached_core::tracker::{BoardData, Issue};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Pixels, Render, Role, SharedString, StatefulInteractiveElement, Styled, Window,
    div, point, prelude::FluentBuilder, px,
};
use kit::basis::{code, column, panel, raised, row, small, tiny};
use kit::controls::{button, context_menu, dot, tag};
use kit::frame::stretch;
use kit::tokens::{height, radius, space, width};
use kit::{Tone, colors};

use super::format::format_column_count;
use super::state::{LinkedInfo, PendingTransition, VisibleColumn};
use crate::jira::chip::{branch_link_chip, mr_link_chip};
use crate::jira::start_mission_for_issue;
use crate::jira::view::{JiraView, assignee_initials, issue_menu, tagged};

/// The columns' widths by their names.
const SIZES: &str = "size.jira.columns";
type Sizes = BTreeMap<String, f32>;

#[derive(Clone)]
struct CardDrag {
    key: String,
    summary: String,
}

struct CardDragPreview {
    key: String,
    summary: String,
}

impl Render for CardDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        panel(cx)
            .flex_row()
            .items_center()
            .gap(space::SM)
            .max_w(width::letters(34))
            .px(space::MD)
            .py(space::SM)
            .child(div().flex_none().child(code(self.key.clone()).dim()))
            .child(div().flex_1().min_w_0().child(small(self.summary.clone())))
    }
}

fn type_tone(issue_type: &str) -> Tone {
    match issue_type.to_ascii_lowercase().as_str() {
        "bug" => Tone::Bad,
        "story" => Tone::Good,
        "task" => Tone::Runs,
        _ => Tone::Dim,
    }
}

fn priority_tone(priority: &str) -> Tone {
    match priority.to_ascii_lowercase().as_str() {
        "highest" | "blocker" | "critical" => Tone::Bad,
        "high" => Tone::Waits,
        _ => Tone::Dim,
    }
}

struct CardContext<'a> {
    col_ix: usize,
    col_names: &'a [String],
    selected: bool,
    linked: Option<&'a LinkedInfo>,
}

impl JiraView {
    pub(super) fn render_columns(&self, data: &BoardData, cx: &mut Context<Self>) -> AnyElement {
        let cols = self.visible_columns(data, cx);
        let linked = self.linked_map(&data.issues, cx);
        let col_names: Vec<String> = data.columns.iter().map(|c| c.name.clone()).collect();
        let col_els = cols
            .into_iter()
            .enumerate()
            .map(|(col_ix, vc)| self.render_column(col_ix, vc, &col_names, &linked, cx))
            .collect::<Vec<_>>();
        let handle = self.board.columns.clone();
        let hidden = handle.max_offset().x + handle.offset().x;
        let more = (hidden > px(1.)).then(|| {
            div().absolute().right(space::SM).bottom(space::SM).child(
                button("jira.board.more", "More columns").on_click(cx.listener(
                    move |_, _, _, cx| {
                        let at = handle.offset();
                        let step = handle.bounds().size.width / 2.;
                        handle.set_offset(point(at.x - step.min(hidden), at.y));
                        cx.notify();
                    },
                )),
            )
        });
        let columns = tagged("jira.board.columns")
            .flex()
            .size_full()
            .overflow_x_scroll()
            .track_scroll(&self.board.columns)
            .restrict_scroll_to_axis()
            .gap(space::MD)
            .px(space::XL)
            .pb(space::XL)
            .children(col_els);
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(columns)
            .children(more)
            .into_any_element()
    }

    /// As wide as it takes for all `count` columns to be in sight, within bounds.
    fn usual_column(&self, count: usize) -> Pixels {
        let gaps = space::MD * count.saturating_sub(1) as f32 + space::XL * 2.;
        let share = (self.width - gaps) / count.max(1) as f32;
        share.clamp(width::letters(24), width::letters(34))
    }

    fn render_column(
        &self,
        col_ix: usize,
        vc: VisibleColumn<'_>,
        col_names: &[String],
        linked: &HashMap<String, LinkedInfo>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let drop_bg = colors(cx).sel;
        let selected = self.selected_key.as_deref();
        let over_wip = vc
            .column
            .max
            .is_some_and(|max| vc.total_count > max as usize);
        let count_text = format_column_count(
            vc.issues.len(),
            vc.total_count,
            vc.column.min,
            vc.column.max,
        );
        let count_aria = if over_wip {
            format!("{} {} (over WIP limit)", vc.column.name, count_text)
        } else {
            format!("{} {}", vc.column.name, count_text)
        };
        let count_el: AnyElement = if over_wip {
            tag(count_text).tone(Tone::Waits).into_any_element()
        } else {
            tiny(count_text).faint().into_any_element()
        };
        let cards: Vec<AnyElement> = vc
            .issues
            .into_iter()
            .map(|issue| {
                let ctx = CardContext {
                    col_ix,
                    col_names,
                    selected: selected == Some(issue.key.as_str()),
                    linked: linked.get(&issue.key),
                };
                self.render_card(&issue, &ctx, cx)
            })
            .collect();

        let name = vc.column.name.clone();
        let sizes: Sizes = workspace::kept(SIZES, cx).unwrap_or_default();
        let (least, most) = (width::letters(20), width::letters(100));
        let usual = self.usual_column(col_names.len());
        let size = sizes.get(&name).map_or(usual, |w| px(*w));
        let all = tagged(("jira.board.col", col_ix))
            .aria_label(vc.column.name.clone())
            .w_full()
            .flex()
            .flex_col()
            .h_full()
            .min_h_0()
            .rounded(radius::CARD)
            .drag_over::<CardDrag>(move |d, _, _, _| d.bg(drop_bg))
            .on_drop(cx.listener(move |this, drag: &CardDrag, window, cx| {
                this.move_card_to_column(&drag.key, col_ix, window, cx);
            }))
            .child(
                row()
                    .flex_none()
                    .justify_between()
                    .px(space::SM)
                    .py(space::XS)
                    .child(
                        div()
                            .min_w_0()
                            .child(tiny(vc.column.name.clone()).strong().dim()),
                    )
                    .child(
                        tagged(("jira.board.col.count", col_ix))
                            .aria_label(count_aria)
                            .flex_none()
                            .child(count_el),
                    ),
            )
            .child(
                div()
                    .id(("jira.board.col.list", col_ix))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .gap(space::SM)
                    .p(space::XS)
                    .children(cards),
            );
        let id = ("jira.board.col.size", col_ix);
        stretch(id, size.clamp(least, most), all, move |to, _, cx| {
            let mut sizes: Sizes = workspace::kept(SIZES, cx).unwrap_or_default();
            sizes.insert(name.clone(), f32::from(to.min(most)));
            workspace::keep(SIZES, sizes, cx);
            cx.refresh_windows();
        })
        .least(Pixels::ZERO, least)
        .usual(usual)
        .into_any_element()
    }

    fn card_top_row(issue: &Issue, cx: &App) -> AnyElement {
        row()
            .gap(space::XS)
            .child(div().flex_none().child(code(issue.key.clone()).dim()))
            .when_some(issue.parent_key.clone(), |d, parent| d.child(tag(parent)))
            .when_some(issue.assignee.as_deref(), |d, name| {
                let id = SharedString::from(format!("jira.board.assignee.{}", issue.key));
                d.child(
                    div()
                        .ml_auto()
                        .child(assignee_initials(id.into(), name, cx)),
                )
            })
            .into_any_element()
    }

    fn card_links(issue: &Issue, linked: Option<&LinkedInfo>, cx: &App) -> Option<AnyElement> {
        let l = linked?;
        if l.branch.is_none() && l.mr.is_none() {
            return None;
        }
        let branch_chip = l.branch.as_ref().map(|(repo, branch)| {
            let id = SharedString::from(format!("jira.board.branch.{}", issue.key));
            branch_link_chip(id, branch, repo, cx)
        });
        let mr_chip = l.mr.as_ref().map(|(repo, num, label, title)| {
            let id = SharedString::from(format!("jira.board.mr.{}", issue.key));
            mr_link_chip(id, repo.clone(), *num, label.clone(), title.clone(), cx)
        });
        Some(
            row()
                .flex_wrap()
                .gap(space::XS)
                .children(branch_chip)
                .children(mr_chip)
                .into_any_element(),
        )
    }

    fn render_card(
        &self,
        issue: &Issue,
        ctx: &CardContext<'_>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = colors(cx);
        let selected = ctx.selected;
        let card_id = SharedString::from(format!("jira.board.card.{}", issue.key));
        let menu_id = SharedString::from(format!("jira.board.card.menu.{}", issue.key));
        let aria = format!("{} {} ({})", issue.key, issue.summary, issue.status);
        let key_click = issue.key.clone();
        let drag = CardDrag {
            key: issue.key.clone(),
            summary: issue.summary.clone(),
        };
        let col_targets: Vec<(usize, String)> = ctx
            .col_names
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != ctx.col_ix)
            .map(|(i, n)| (i, n.clone()))
            .collect();
        let (issue_menu_data, issue_mission) = (issue.clone(), issue.clone());
        let view_for_menu = cx.entity();

        let hover_mission = div()
            .absolute()
            .top(space::XS)
            .right(space::XS)
            .opacity(0.)
            .group_hover("card", |s| s.opacity(1.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                button(
                    SharedString::from(format!("jira.board.mission.{}", issue.key)),
                    "Start a mission",
                )
                .main()
                .on_click(move |_, w, cx| start_mission_for_issue(issue_mission.clone(), w, cx)),
            );

        let meta = row()
            .flex_wrap()
            .gap(space::SM)
            .when(!issue.issue_type.is_empty(), |d| {
                d.child(dot(type_tone(&issue.issue_type), issue.issue_type.clone()).worded())
            })
            .when_some(issue.priority.clone(), |d, p| {
                let tone = priority_tone(&p);
                d.child(tiny(p).tone(tone))
            });

        let card = raised(cx)
            .id(card_id)
            .test_support()
            .role(Role::ListItem)
            .aria_label(aria)
            .aria_selected(selected)
            .group("card")
            .relative()
            .flex_none()
            .w_full()
            .min_w_0()
            .p(space::MD)
            .gap(space::XS)
            .when(selected, |d| d.bg(c.sel))
            .cursor_pointer()
            .hover(move |s| s.bg(if selected { c.sel } else { c.lift2 }))
            .on_drag(drag, |drag, _, _, cx| {
                cx.new(|_| CardDragPreview {
                    key: drag.key.clone(),
                    summary: drag.summary.clone(),
                })
            })
            .on_click(cx.listener(move |this, _, w, cx| {
                this.board.focus.focus(w, cx);
                this.select_board_card(key_click.clone(), cx);
                this.board_open_selected(w, cx);
            }))
            .child(Self::card_top_row(issue, cx))
            .child(
                div()
                    .min_w_0()
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(small(issue.summary.clone()).strong().wraps()),
            )
            .child(meta)
            .children(Self::card_links(issue, ctx.linked, cx))
            .child(hover_mission);

        context_menu(menu_id, card, move |_| {
            issue_menu(&issue_menu_data, &col_targets, Some(view_for_menu.clone()))
        })
        .w_full()
        .into_any_element()
    }

    pub(super) fn render_transition_picker(
        &self,
        pending: PendingTransition,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = colors(cx);
        let key = pending.key.clone();
        let items = pending
            .transitions
            .into_iter()
            .enumerate()
            .map(|(i, tr)| {
                let k = key.clone();
                let label = tr.name.clone();
                let sel = c.sel;
                tagged(("jira.board.transitionChoice", i))
                    .role(Role::MenuItem)
                    .aria_label(label.clone())
                    .flex()
                    .items_center()
                    .w_full()
                    .h(height::menu_row())
                    .px(space::SM)
                    .rounded(radius::ROW)
                    .cursor_pointer()
                    .hover(move |s| s.bg(sel))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.apply_board_transition(k.clone(), tr.clone(), cx);
                        this.board.focus.focus(w, cx);
                    }))
                    .child(small(label))
            })
            .collect::<Vec<_>>();

        let face = panel(cx)
            .min_w(width::letters(34))
            .p(space::SM)
            .gap(space::XS)
            .child(
                div().px(space::SM).py(space::XS).child(
                    tiny(format!("Move {} to {}", pending.key, pending.column_name))
                        .strong()
                        .dim(),
                ),
            )
            .children(items);

        tagged("jira.board.transitionBackdrop")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(c.veil())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.board.pending_choice = None;
                    cx.notify();
                }),
            )
            .child(
                tagged("jira.board.transitionMenu")
                    .role(Role::Menu)
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(column().gap_0().child(face)),
            )
            .into_any_element()
    }
}
