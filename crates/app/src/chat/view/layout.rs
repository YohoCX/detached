use std::path::{Path, PathBuf};
use std::rc::Rc;

use detached_core::sessions::NEW_MISSION;
use gpui_kit::base::{ObservedElement, TestSupportExt};
use gpui_kit::{
    App, Context, Div, EntityId, FollowMode, InteractiveElement, IntoElement, ListOffset,
    ParentElement, Pixels, SharedString, Stateful, StatefulInteractiveElement, Styled, Window,
    canvas, div, list, prelude::FluentBuilder, px,
};
use kernel::doc::Location;
use kernel::session::Item;
use kit::basis::{Icon, column, row, title};
use kit::controls::{Menu, button, item, menu};
use kit::tokens::{height, space, width};

use super::transcript::Transcript;
use super::{At, ChatView, UnreadAt};
use crate::files;

impl ChatView {
    /// A chat without messages: the box in the middle, past conversations under it.
    pub(super) fn welcome(&self, foot: Div, cx: &mut Context<Self>) -> Div {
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
                    .px(space::MD)
                    .pb(space::SM)
                    .child(div().min_w_0().max_w(width::chat()).child(title(words))),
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
                    .px(space::MD)
                    .overflow_y_scroll()
                    .child(past),
            )
    }

    pub(super) fn follow_end(&mut self) {
        self.stick = true;
        self.list.set_follow_mode(FollowMode::Tail);
    }

    pub(in crate::chat) fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if !visible {
            self.unread = self.stick.then(|| self.unread_anchor(cx)).flatten();
        } else if self.unread.is_some() {
            cx.notify();
        }
    }

    fn unread_anchor(&self, cx: &App) -> Option<UnreadAt> {
        let placed = self.placed.as_ref()?;
        let chat = self.session.read(cx);
        let last = placed.items.last().and_then(|&(k, i)| {
            let session = chat.sessions.get(k)?;
            let Item::Text(text) = session.read(cx).items.get(i)? else {
                return None;
            };
            let id = session.entity_id();
            let len = self
                .texts
                .get(&(id, i))
                .map_or(text.len(), |c| c.source.len());
            Some((id, (k, i), len))
        });
        Some(UnreadAt {
            items: placed.items.len(),
            last,
        })
    }

    fn text_len(&self, id: EntityId, at: At, cx: &App) -> Option<usize> {
        let session = self.session.read(cx).sessions.get(at.0)?;
        if session.entity_id() != id {
            return None;
        }
        match session.read(cx).items.get(at.1) {
            Some(Item::Text(text)) => Some(text.len()),
            _ => None,
        }
    }

    /// Notes where the list came to stand by itself.
    fn on_screen(&mut self, h: Pixels, cx: &mut Context<Self>) {
        let stick = self.list.is_following_tail();
        if (self.transcript_height - h).abs() > px(0.5) || self.stick != stick {
            self.transcript_height = h;
            self.stick = stick;
            cx.notify();
        }
    }

    /// Back on screen after it was away: at the first line that came meanwhile.
    pub(super) fn open_at_unread(&mut self, cx: &App) {
        if !self.visible {
            return;
        }
        let Some(anchor) = self.unread.take() else {
            return;
        };
        let Some(transcript) = self.transcript.as_ref().filter(|_| self.stick) else {
            return;
        };
        let grew = anchor
            .last
            .filter(|&(id, at, len)| self.text_len(id, at, cx).is_some_and(|now| now > len))
            .map(|(_, at, _)| at);
        let row = grew.and_then(|at| self.row_at(&at)).or_else(|| {
            let prev = anchor
                .items
                .checked_sub(1)
                .and_then(|i| transcript.items.get(i))
                .and_then(|at| self.row_at(at));
            transcript
                .items
                .get(anchor.items..)?
                .iter()
                .filter_map(|at| self.row_at(at))
                .find(|&row| Some(row) != prev)
        });
        if let Some(row) = row {
            self.list.scroll_to(ListOffset {
                item_ix: row,
                offset_in_item: Pixels::ZERO,
            });
        }
    }

    pub(super) fn transcript_pane(
        &self,
        transcript: Rc<Transcript>,
        find_open: bool,
        cx: &mut Context<Self>,
    ) -> ObservedElement<Stateful<Div>> {
        let row_count = transcript.rows.len();
        let list_h = self.list.viewport_bounds().size.height;
        let end_room = match self.queue_removed.is_empty() {
            true => space::LG,
            false => height::message() * 2. + space::LG,
        };
        let ask_pane_h = if list_h > Pixels::ZERO {
            list_h - end_room
        } else {
            (self.transcript_height - space::SM - space::ICON - end_room).max(Pixels::ZERO)
        };
        let me = self.me.clone();
        let rows = list(self.list.clone(), move |ix, window, cx| {
            let row = transcript.rows.get(ix).cloned();
            let last = ix + 1 == row_count;
            let drawn = row.zip(me.upgrade()).map(|(row, me)| {
                me.update(cx, |v, cx| {
                    let row = (row, last);
                    let el = v.transcript_row(row, &transcript.items, ask_pane_h, window, cx);
                    (el, last.then(|| v.last_line(cx)).flatten())
                })
            });
            let (el, working) = drawn.unzip();
            div()
                .w_full()
                .flex()
                .justify_center()
                .px(space::MD + (width::input() - width::chat()) / 2.)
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
        let overlays = self.transcript_overlays(cx);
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
            .pt(space::LG)
            .when(find_open, |d| {
                d.pt(space::SM + height::control() + space::LG)
            })
            .pb(space::ICON)
            .child(rows.size_full())
            // After the list, which by then knows where it stands.
            .child(measure_transcript)
            .children(overlays)
    }

    fn transcript_overlays(&self, cx: &mut Context<Self>) -> Option<Div> {
        let latest = (!self.stick).then(|| self.latest_pill(cx));
        let removed = self.queue_removed_toasts(cx);
        (latest.is_some() || removed.is_some()).then(|| {
            div()
                .absolute()
                .bottom(space::MD)
                .left_0()
                .right_0()
                .px(space::MD)
                .flex()
                .flex_col()
                .items_center()
                .gap(space::XS)
                // A press on it does not reach the text under it.
                .children(latest.map(|latest| {
                    let ground = kit::colors(cx).popover;
                    div().occlude().rounded_full().bg(ground).child(latest)
                }))
                .children(removed)
        })
    }

    fn latest_pill(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        button("chat.latest", "Latest")
            .icon(Icon::Next)
            .on_click(cx.listener(|this, _, window, cx| {
                this.follow_end();
                this.focus(window, cx);
                cx.notify();
            }))
    }

    /// Under the talk: what waits for a word on the repo, what runs beside the turn, the box.
    pub(super) fn foot(
        &mut self,
        panel_h: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let review = self.review(panel_h * 0.3, cx);
        let tasks = self.footer(cx);
        let message = self.message_box(window, cx);
        let standing = self.standing(cx);
        let waiting = self.waiting_card(panel_h * 0.4, cx);
        div()
            .flex()
            .flex_none()
            .justify_center()
            .px(space::MD)
            .pt(space::SM)
            .pb(space::LG)
            .child(
                column()
                    .flex_1()
                    .max_w(width::input())
                    .relative()
                    .child(kit::basis::anchor("chat.foot"))
                    .children(review)
                    .children(tasks)
                    .children(standing)
                    .children(waiting)
                    .child(message),
            )
    }
}

pub(in crate::chat::view) fn file_menu(loc: &Location, local: bool) -> Menu {
    let path = PathBuf::from(crate::util::checkout_path(&loc.repo, &loc.path));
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
    let copy = crate::util::copy_path(&path.display().to_string());
    menu.line()
        .item(item("chat.file.copy", "Copy path").on_click(copy))
}
