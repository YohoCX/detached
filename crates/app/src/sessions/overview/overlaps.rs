use std::collections::{BTreeSet, HashSet};

use detached_core::sessions::Overlap;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, Context, ElementId, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use kernel::workspace::Workspace;

use super::Overview;
use crate::ui::key_hints::HintClick;
use crate::ui::{self, space, text, theme, tree};

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn toggle(
    id: impl Into<ElementId>,
    label: String,
    open: bool,
    flip: impl Fn(&mut Overview) + 'static,
    cx: &Context<Overview>,
) -> impl IntoElement {
    let t = theme(cx);
    ui::pressable(id)
        .test_support()
        .role(Role::Button)
        .aria_label(SharedString::from(label.clone()))
        .aria_expanded(open)
        .gap(space::XS)
        .text_color(t.warning)
        .on_hint_click(cx.listener(move |this, _, _, cx| {
            flip(this);
            cx.notify();
        }))
        .child(tree::chevron(open))
        .child(div().min_w_0().truncate().child(label))
}

/// One summary line; open, a line per repo and session; a line's click lists its files.
pub(super) fn block(
    overlaps: &[Overlap],
    open: bool,
    open_files: &HashSet<(String, String)>,
    cx: &Context<Overview>,
) -> Option<AnyElement> {
    if overlaps.is_empty() {
        return None;
    }
    let files: usize = overlaps.iter().map(|o| o.paths.len()).sum();
    let sessions = overlaps.iter().map(|o| &o.session).collect::<BTreeSet<_>>();
    let summary = format!(
        "Overlapping changes · {} with {}",
        plural(files, "file", "files"),
        plural(sessions.len(), "session", "sessions")
    );
    let w = Workspace::get(cx);
    let rows = overlaps.iter().enumerate().map(|(i, o)| {
        let key = (o.repo.clone(), o.session.clone());
        let shown = open_files.contains(&key);
        let label = format!(
            "{} · {} · {}",
            w.name_of(&o.repo),
            o.session,
            plural(o.paths.len(), "file", "files")
        );
        div()
            .flex()
            .flex_col()
            .child(toggle(
                ("overview.overlap", i),
                label,
                shown,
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
                    ui::page::labeled(("overview.overlapFiles", i), o.paths.join("\n"))
                        .pl(space::LG)
                        .text_size(text::label())
                        .text_color(theme(cx).muted),
                )
            })
    });
    Some(
        div()
            .flex()
            .flex_col()
            .gap(space::XS)
            .child(toggle(
                "overview.overlaps",
                summary,
                open,
                |this| {
                    if let Some(n) = this.named.as_mut() {
                        n.overlaps_open = !n.overlaps_open;
                    }
                },
                cx,
            ))
            .when(open, |d| {
                d.child(div().flex().flex_col().pl(space::LG).children(rows))
            })
            .into_any_element(),
    )
}
