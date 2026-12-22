use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Subscription, Window, div,
};

use super::{Overview, session};
use ui::key_hints::HintClick;
use ui::space;

/// The mission beside its chat: the room without the workers board.
pub(crate) struct MissionPanel {
    room: Entity<Overview>,
    _room: Subscription,
}

impl MissionPanel {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let room = cx.new(Overview::new);
        let _room = cx.observe(&room, |_, _, cx| cx.notify());
        Self { room, _room }
    }
}

impl Render for MissionPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = self.room.update(cx, |room, cx| {
            let r = room.room(window, cx)?;
            Some((session::room_chips(&r.counts, cx), r.column))
        });
        let (chips, column) = room.unzip();
        div()
            .id("mission.panel")
            .test_support()
            .flex()
            .flex_col()
            .size_full()
            .overflow_y_scroll()
            .child(div().px(space::MD).children(chips))
            .children(column)
            .child(
                div().px(space::MD).pb(space::MD).child(
                    ui::quiet_button("mission.board", "Open the workers board", cx)
                        .test_support()
                        .on_hint_click(|_, w, cx| {
                            super::open_workers(None, None, w, cx);
                        }),
                ),
            )
    }
}
