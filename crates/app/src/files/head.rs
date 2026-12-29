//! What stands over an open file and in place of its text.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder,
};
use kernel::resource::Resource;
use kit::Tone;
use kit::basis::{row, small};
use kit::controls::{Segmented, button, segmented, tag, tip};
use kit::markdown::Markdown;
use kit::patterns::{Banner, banner, empty};
use kit::tokens::{height, space};

use super::content::TabContent;
use super::goto::GotoLine;
use crate::util::{base_name, dir_name};

/// Where the file is, dim, and optionally its name; what is put in after them stands at the right.
pub(super) fn head(path: &str, place: Option<&str>, read_only: bool, show_name: bool) -> Div {
    let name: SharedString = base_name(path).to_owned().into();
    let folder = dir_name(path);
    let place = [place.unwrap_or_default(), folder].join(" / ");
    let place = place.trim_matches([' ', '/']).to_owned();
    let words = row()
        .id("viewer.header")
        .test_support()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .gap(space::XS)
        .tooltip(tip(path.to_owned()))
        .when(!place.is_empty(), |d| {
            let shown = if show_name {
                format!("{place} /")
            } else {
                place.clone()
            };
            d.child(
                div()
                    .id("viewer.place")
                    .test_support()
                    .aria_label(place)
                    .min_w_0()
                    // The name gives way last.
                    .flex_shrink(100.)
                    .child(small(shown).faint().elides_middle()),
            )
        })
        .when(show_name, |d| {
            d.child(
                div()
                    .id("viewer.name")
                    .test_support()
                    .aria_label(name.clone())
                    .min_w_0()
                    .child(small(name).strong()),
            )
        })
        .when(read_only, |d| {
            d.child(
                div()
                    .id("viewer.readOnly")
                    .test_support()
                    .aria_label("Read only")
                    .flex_none()
                    .child(tag("Read only")),
            )
        });
    row()
        .flex_none()
        .w_full()
        .min_w_0()
        .min_h(height::control())
        .gap(space::SM)
        .px(space::XS)
        .child(words)
}

/// Between reading a file and its source or editing it.
pub(super) fn reading(
    source: bool,
    editable: bool,
    edit: impl Fn(bool, &mut Window, &mut gpui_kit::App) + 'static,
) -> Segmented {
    let second = if editable { "Edit" } else { "Source" };
    segmented("viewer.md", "How the file is shown", ["Read", second])
        .picked(usize::from(source))
        .on_pick(move |n, window, cx| edit(n == 1, window, cx))
}

pub(super) fn failed(error: String, resource: Entity<Resource<TabContent>>) -> Banner {
    let again = button("file.retry", "Read it again")
        .on_click(move |_, _, cx| resource.update(cx, |r, cx| r.refresh(cx)));
    banner("file.failed", error).tone(Tone::Bad).button(again)
}

pub(super) fn conflicts(deleted: bool) -> Banner {
    let words = match deleted {
        true => "One side changed this file and the other deleted it.",
        false => "This file has merge conflicts.",
    };
    banner("viewer.conflict", words).tone(Tone::Waits)
}

/// Why there is no text to show.
pub(super) fn instead(words: SharedString) -> AnyElement {
    div()
        .id("file.placeholder")
        .test_support()
        .aria_label(words.clone())
        .size_full()
        .child(empty(words))
        .into_any_element()
}

pub(super) fn loading() -> AnyElement {
    div()
        .id("file.loading")
        .test_support()
        .child(empty("Reading the file…"))
        .into_any_element()
}

/// Replaces a file's body with non-text content, dropping text overlays.
pub(super) fn show_body<B, V: 'static>(
    slot: &mut B,
    body: B,
    goto: &mut Option<(Entity<GotoLine>, Subscription)>,
    preview: &mut Option<Entity<Markdown>>,
    cx: &mut Context<V>,
) {
    *slot = body;
    *goto = None;
    *preview = None;
    cx.notify();
}
