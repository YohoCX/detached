use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use detached_core::sessions::NEW_MISSION;
use gpui_kit::base::{ObservedElement, TestSupportExt};
use gpui_kit::{
    App, Context, Div, FollowMode, InteractiveElement, IntoElement, ListOffset, ParentElement,
    Pixels, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, canvas, div, list,
    prelude::FluentBuilder, px,
};
use kernel::doc::Location;
use kit::Tone;
use kit::basis::{Icon, column, row, title};
use kit::controls::{Menu, button, item, menu};
use kit::patterns::happened;
use kit::tokens::{height, space, width};
use ui::theme::chat as size;

use super::ChatView;
use super::transcript::Transcript;
use crate::files;

/// A chat that changed so long ago and was not drawn since is not on screen.
const AWAY: Duration = Duration::from_secs(1);

impl ChatView {
    /// A chat without messages: the box in the middle, past conversations under it.
    pub(super) fn welcome(&self, foot: Div, inset: Pixels, cx: &mut Context<Self>) -> Div {
        let place = crate::chat::chat_place(self.session.read(cx), cx);
        let words = SharedString::from(match place.as_str() {
            "" | NEW_MISSION => "What should we work on?".to_owned(),
            place => format!("What should we work on in {place}?"),
        });
        let past = div().w_full().max_w(width::chat()).child(self.empty(cx));
        column()
            .gap_0()
            .size_full()
            .child(div().flex_1().min_h_0())
            .child(
                row()
                    .id("chat.welcome")
                    .test_support()
                    .aria_label(words.clone())
                    .flex_none()
                    .justify_center()
                    .px(inset)
                    .pb(space::SM)
                    .child(title(words)),
            )
            .child(foot)
            .child(
                div()
                    .id("chat.welcome.more")
                    .flex()
                    .flex_col()
                    .items_center()
                    .flex_grow(1.6)
                    .flex_basis(Pixels::ZERO)
                    .min_h_0()
                    .px(inset)
                    .overflow_y_scroll()
                    .child(past),
            )
    }

    pub(super) fn follow_end(&mut self) {
        self.stick = true;
        self.list.set_follow_mode(FollowMode::Tail);
    }

    /// Notes what was read, and where the list came to stand by itself.
    fn on_screen(&mut self, h: Pixels, cx: &mut Context<Self>) {
        self.changed = None;
        self.read = self.transcript.as_ref().map_or(0, |t| t.items.len());
        let stick = self.list.is_following_tail();
        if (self.transcript_height - h).abs() > px(0.5) || self.stick != stick {
            self.transcript_height = h;
            self.stick = stick;
            cx.notify();
        }
    }

    /// Back on screen after it was away: at the first line that came meanwhile.
    pub(super) fn open_at_unread(&mut self, cx: &App) {
        let now = cx.background_executor().now();
        let away = self.changed.is_some_and(|at| now - at > AWAY);
        let Some(transcript) = self.transcript.as_ref().filter(|_| away && self.stick) else {
            return;
        };
        let first = transcript.items.get(self.read);
        if let Some(row) = first.and_then(|at| self.row_at(at)) {
            self.list.scroll_to(ListOffset {
                item_ix: row,
                offset_in_item: Pixels::ZERO,
            });
        }
    }

    pub(super) fn transcript_pane(
        &self,
        transcript: Rc<Transcript>,
        inset: Pixels,
        find_open: bool,
        cx: &mut Context<Self>,
    ) -> ObservedElement<Stateful<Div>> {
        let row_count = transcript.rows.len();
        let list_h = self.list.viewport_bounds().size.height;
        let end_room = match self.queue_removed.is_empty() {
            true => space::LG,
            false => size::status() * 2. + space::LG,
        };
        let ask_pane_h = if list_h > Pixels::ZERO {
            list_h - end_room
        } else {
            (self.transcript_height - size::PAD - size::GAP - end_room).max(Pixels::ZERO)
        };
        let me = self.me.clone();
        let rows = list(self.list.clone(), move |ix, window, cx| {
            let row = transcript.rows.get(ix).cloned();
            let last = ix + 1 == row_count;
            let drawn = row.zip(me.upgrade()).map(|(row, me)| {
                me.update(cx, |v, cx| {
                    let el = v.transcript_row(row, &transcript.items, ask_pane_h, window, cx);
                    (el, last.then(|| v.last_line(cx)).flatten())
                })
            });
            let (el, working) = drawn.unzip();
            div()
                .w_full()
                .flex()
                .justify_center()
                .px(inset)
                .when(last, |d| d.pb(end_room))
                .child(
                    div()
                        .w_full()
                        .max_w(width::chat())
                        .min_w_0()
                        .children(el)
                        .children(working.flatten()),
                )
                .into_any_element()
        });
        let overlays = self.transcript_overlays(inset, cx);
        let me_transcript = self.me.clone();
        let measure_transcript = canvas(
            move |bounds, _, cx| {
                let h = bounds.size.height;
                me_transcript
                    .update(cx, |this, cx| this.on_screen(h, cx))
                    .ok();
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        div()
            .id("chat.items")
            .test_support()
            .relative()
            .flex()
            .flex_col()
            .items_center()
            .flex_1()
            .min_h_0()
            .pt(size::PAD)
            .when(find_open, |d| {
                d.pt(size::PAD + height::control() + space::LG)
            })
            .pb(size::GAP)
            .child(rows.size_full())
            // After the list, which by then knows where it stands.
            .child(measure_transcript)
            .children(overlays)
    }

    fn transcript_overlays(&self, inset: Pixels, cx: &mut Context<Self>) -> Option<Div> {
        let latest = (!self.stick).then(|| self.latest_pill(cx));
        let removed = self.queue_removed_toasts(cx);
        (latest.is_some() || removed.is_some()).then(|| {
            div()
                .absolute()
                .bottom(space::MD)
                .left_0()
                .right_0()
                .px(inset)
                .flex()
                .flex_col()
                .items_center()
                .gap(space::XS)
                .children(latest)
                .children(removed)
        })
    }

    fn latest_pill(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        button("chat.latest", "Latest")
            .icon(Icon::Next)
            .on_click(cx.listener(|this, _, _, cx| {
                this.follow_end();
                cx.notify();
            }))
    }

    /// Under the talk: what waits for a word on the repo, what runs beside the turn, the box.
    pub(super) fn foot(
        &mut self,
        panel_h: Pixels,
        inset: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let review = self.review(panel_h * 0.4, cx);
        let tasks = self.footer(cx);
        let message = self.message_box(window, cx);
        let stopped = self.session.read(cx).can_restart(cx).then(|| {
            let again =
                button("chat.restart", "Restart").on_click(cx.listener(|this, _, window, cx| {
                    crate::chat::restart(&this.session, cx);
                    this.focus(window, cx);
                }));
            happened("chat.stopped", "The agent stopped")
                .tone(Tone::Bad)
                .action(again)
        });
        div()
            .flex()
            .flex_none()
            .justify_center()
            .px(inset)
            .pt(space::SM)
            .pb(space::LG)
            .child(
                column()
                    .flex_1()
                    .max_w(width::input())
                    .children(review)
                    .children(tasks)
                    .children(stopped)
                    .child(message),
            )
    }
}

pub(in crate::chat::view) fn file_menu(loc: &Location, local: bool) -> Menu {
    let path = PathBuf::from(ui::menu::checkout_path(&loc.repo, &loc.path));
    let loc = loc.clone();
    let open = item("chat.file.open", "Open").on_click(move |_, cx| {
        kernel::nav::open(cx, loc.clone());
    });
    path_items(menu().item(open), &path, local)
}

/// What is done with a path on the disk, after the items of `menu`.
pub(in crate::chat::view) fn path_items(menu: Menu, path: &Path, local: bool) -> Menu {
    let menu = match local {
        true => menu.item(
            item("chat.file.reveal", files::REVEAL_LABEL)
                .on_click(files::reveal_menu_item(path.to_owned())),
        ),
        false => menu,
    };
    let copy = ui::menu::copy_path(&path.display().to_string());
    menu.line()
        .item(item("chat.file.copy", "Copy path").on_click(copy))
}
