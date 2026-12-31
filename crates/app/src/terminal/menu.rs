//! The menu of the terminal's screen.

use gpui_kit::{ClipboardItem, Context, Pixels, Point, Window};
use kit::controls::{Item, item, menu, show_menu};

use super::{Session, links};

impl Session {
    pub(super) fn show_menu(&self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let act = |id, name, run: fn(&mut Self, &mut Window, &mut Context<Self>)| -> Item {
            let this = this.clone();
            item(id, name).on_click(move |window, cx| {
                this.update(cx, |this, cx| run(this, window, cx)).ok();
            })
        };
        let mut shown = menu();
        if let Some(link) = self.link_at(at) {
            let target = link.target.clone();
            let (away, cwd) = (self.away().cloned(), self.cwd.clone());
            shown = shown
                .item(
                    item("terminal.menu.open", "Open link")
                        .on_click(move |_, cx| links::open(&link, away.as_ref(), &cwd, cx)),
                )
                .item(
                    item("terminal.menu.link", "Copy link").on_click(move |_, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(target.clone()));
                    }),
                )
                .line();
        }
        let selected = super::lock(&self.term).selection_to_string();
        let nothing = selected.is_none_or(|text| text.is_empty());
        let copy = act("terminal.menu.copy", "Copy", |this, _, cx| {
            this.copy(cx);
        });
        let shown = shown
            .item(copy.grey(nothing.then_some("nothing is selected")))
            .item(
                act("terminal.menu.paste", "Paste", |this, _, cx| this.paste(cx))
                    .grey((!self.takes_input()).then_some("it takes no input now")),
            )
            .item(act("terminal.menu.all", "Select all", |this, _, cx| {
                this.select_all(cx);
            }))
            .line()
            .item(act("terminal.menu.find", "Find", Self::open_find));
        show_menu(shown, at, window, cx);
    }
}
