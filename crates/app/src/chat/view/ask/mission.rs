use detached_core::sessions::mission::Brief;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use kit::basis::{column, row, small};
use kit::controls::tip;
use kit::tokens::{space, width};

use super::super::ChatView;
use super::super::format::{MissionItem, mission_layout};
use super::shown::exactly;

/// The letters of the longest name of a line.
const NAME: usize = 11;

impl ChatView {
    pub(super) fn ask_mission(&self, (i, id): (usize, &str), brief: &Brief) -> AnyElement {
        let open = self.expanded_asks.contains(id);
        let layout = mission_layout(brief);
        let more = (!layout.secondary.is_empty()).then(|| self.ask_more((i, id), open));
        let rest = if open { layout.secondary } else { vec![] };
        let said = |(k, v): &(String, String)| format!("{k}: {v}");
        let named = |name: &str, items: &[MissionItem]| -> Vec<String> {
            items
                .iter()
                .map(|w| format!("{name}: {}", w.label))
                .collect()
        };
        let mut text: Vec<_> = layout.primary.iter().map(said).collect();
        text.extend(named("Worker", &layout.workers));
        text.extend(named("Plan loop", &layout.loops));
        text.extend(rest.iter().map(said));
        let line = |(k, v): (String, String)| named_line(k, small(v).wraps().into_any_element());
        let rows = column()
            .gap(space::XS)
            .children(layout.primary.into_iter().map(line))
            .children(items(i, "chat.ask.worker", "Workers", layout.workers))
            .children(items(i, "chat.ask.loop", "Plans", layout.loops))
            .children(rest.into_iter().map(line));
        column()
            .gap(space::XS)
            .child(exactly(i, text.join("\n"), rows.into_any_element()))
            .children(more)
            .into_any_element()
    }
}

fn named_line(name: impl Into<SharedString>, said: AnyElement) -> impl IntoElement {
    row()
        .items_start()
        .child(
            div()
                .flex_none()
                .w(width::letters(NAME))
                .child(small(name).dim()),
        )
        .child(div().flex_1().min_w_0().child(said))
}

fn items(
    i: usize,
    id: &'static str,
    name: &'static str,
    items: Vec<MissionItem>,
) -> Option<impl IntoElement> {
    let lines = items.into_iter().enumerate().map(|(n, item)| {
        div()
            .id(SharedString::from(format!("{id}.{i}.{n}")))
            .test_support()
            .aria_label(SharedString::from(item.label.clone()))
            .when_some(item.tip, |d, t| {
                d.aria_description(SharedString::from(t.clone()))
                    .tooltip(tip(t))
            })
            .min_w_0()
            .child(small(item.label))
    });
    let lines: Vec<_> = lines.collect();
    (!lines.is_empty())
        .then(|| named_line(name, column().gap_0().children(lines).into_any_element()))
}
