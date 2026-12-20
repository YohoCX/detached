use std::collections::{BTreeMap, BTreeSet, HashSet};

use detached_core::sessions::{Conflict, Overlap};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, Context, ElementId, Hsla, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use kernel::workspace::Workspace;

use super::Overview;
use ui::key_hints::HintClick;
use ui::theme::mono;
use ui::{self, space, text, theme, tree};

fn toggle(
    id: impl Into<ElementId>,
    label: String,
    open: bool,
    color: Hsla,
    flip: impl Fn(&mut Overview) + 'static,
    cx: &Context<Overview>,
) -> impl IntoElement {
    ui::pressable(id)
        .test_support()
        .role(Role::Button)
        .aria_label(SharedString::from(label.clone()))
        .aria_expanded(open)
        .gap(space::XS)
        .text_color(color)
        .on_hint_click(cx.listener(move |this, _, _, cx| {
            flip(this);
            cx.notify();
        }))
        .child(tree::chevron(open))
        .child(div().min_w_0().truncate().child(label))
}

fn conflict_count(o: &Overlap) -> usize {
    if o.conflicts.is_empty() {
        o.paths.len()
    } else {
        o.conflicts.iter().map(Conflict::hunks).sum()
    }
}

fn format_details(o: &Overlap) -> String {
    if o.conflicts.is_empty() {
        return o.paths.join("\n");
    }
    let mut lines = Vec::new();
    for c in &o.conflicts {
        if c.lines.is_empty() {
            lines.push(c.path.clone());
        } else {
            for &line in &c.lines {
                lines.push(format!("{}:{line}", c.path));
            }
        }
    }
    lines.join("\n")
}

fn merge_order_rows(
    overlaps: &[Overlap],
    w: &Workspace,
    cx: &Context<Overview>,
) -> Vec<AnyElement> {
    let t = theme(cx);
    let orders: BTreeMap<&str, &[String]> = overlaps
        .iter()
        .filter(|o| o.merge_order.len() >= 2)
        .map(|o| (o.repo.as_str(), o.merge_order.as_slice()))
        .collect();
    let multi_repo = orders.len() > 1;
    orders
        .into_iter()
        .enumerate()
        .map(|(ix, (repo, order))| {
            let text = if multi_repo {
                format!("Merge order · {}: {}", w.name_of(repo), order.join(" → "))
            } else {
                format!("Merge order: {}", order.join(" → "))
            };
            ui::page::labeled(("overview.mergeOrder", ix), text)
                .pt(space::XS)
                .text_size(text::label())
                .text_color(t.muted)
                .into_any_element()
        })
        .collect()
}

/// One summary line; open, a line per repo and session plus the suggested merge order.
pub(super) fn block(
    overlaps: &[Overlap],
    open: bool,
    open_files: &HashSet<(String, String)>,
    cx: &Context<Overview>,
) -> Option<AnyElement> {
    if overlaps.is_empty() {
        return None;
    }
    let t = theme(cx);
    let has_conflicts = overlaps.iter().any(|o| !o.conflicts.is_empty());
    let total: usize = overlaps.iter().map(conflict_count).sum();
    let sessions = overlaps.iter().map(|o| &o.session).collect::<BTreeSet<_>>();
    let summary = if has_conflicts {
        format!(
            "Merge conflicts · {} with {}",
            ui::fmt::count(total, "conflict", "conflicts"),
            ui::fmt::count(sessions.len(), "session", "sessions")
        )
    } else {
        format!(
            "Overlapping changes · {} with {}",
            ui::fmt::count(total, "file", "files"),
            ui::fmt::count(sessions.len(), "session", "sessions")
        )
    };
    let summary_color = if has_conflicts { t.conflict } else { t.warning };
    let w = Workspace::get(cx);
    let rows: Vec<_> = overlaps
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let key = (o.repo.clone(), o.session.clone());
            let shown = open_files.contains(&key);
            let (one, many, color) = if o.conflicts.is_empty() {
                ("file", "files", t.warning)
            } else {
                ("conflict", "conflicts", t.conflict)
            };
            let label = format!(
                "{} · {} · {}",
                w.name_of(&o.repo),
                o.session,
                ui::fmt::count(conflict_count(o), one, many)
            );
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(toggle(
                    ("overview.overlap", i),
                    label,
                    shown,
                    color,
                    move |this| {
                        if let Some(n) = this.named.as_mut()
                            && !n.overlap_files.remove(&key)
                        {
                            n.overlap_files.insert(key.clone());
                        }
                    },
                    cx,
                ))
                .when(shown, |d| {
                    d.child(
                        ui::page::labeled(("overview.overlapFiles", i), format_details(o))
                            .pl(space::LG)
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted),
                    )
                })
        })
        .collect();
    let order_rows = merge_order_rows(overlaps, w, cx);
    Some(
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(space::XS)
            .child(toggle(
                "overview.overlaps",
                summary,
                open,
                summary_color,
                |this| {
                    if let Some(n) = this.named.as_mut() {
                        n.overlaps_open = !n.overlaps_open;
                    }
                },
                cx,
            ))
            .when(open, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .pl(space::LG)
                        .children(rows)
                        .children(order_rows),
                )
            })
            .into_any_element(),
    )
}
