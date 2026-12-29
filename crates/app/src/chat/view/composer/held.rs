//! The files and the long pastes that go with the message.

use std::path::PathBuf;

use detached_core::backend::Part;
use gpui_kit::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div,
};
use kit::Tone;
use kit::basis::{column, small};
use kit::controls::{context_menu, item, menu};
use kit::fmt::human_bytes;
use kit::patterns::held;
use kit::tokens::{height, space};

use super::super::ChatView;
use super::super::transcript::keyed_focus;
use crate::chat::state::Attached;
use crate::files::{self, RevealTarget};

/// How many lines of a paste its tip shows.
const PREVIEW: usize = 12;

struct About {
    label: String,
    tip: String,
    bad: bool,
}

fn about(a: &Attached, name: &str, no_images: bool) -> About {
    let size = match a.size {
        0 => String::new(),
        n => format!(", {}", human_bytes(n as u64)),
    };
    let (label, tip, bad) = match &a.part {
        _ if a.reading => (format!("{name}, reading"), "Reading".to_string(), false),
        _ if a.note.is_some() => (name.into(), a.note.clone().unwrap_or_default(), true),
        Part::Image { .. } if no_images => (name.into(), "This agent takes no images".into(), true),
        Part::Image { .. } => (name.into(), format!("Image{size}"), false),
        Part::File { text, .. } => {
            let how = match text {
                Some(_) => "Sent with its contents",
                None => "Sent as a link",
            };
            let outside = if a.outside { ", outside the repo" } else { "" };
            (name.into(), format!("{how}{outside}{size}"), false)
        }
    };
    About { label, tip, bad }
}

impl ChatView {
    /// Tags over the text, and what is wrong with one under them.
    pub(super) fn held(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.pasted.is_empty() && self.attached.is_empty() {
            return None;
        }
        let pasted = self.pasted.iter().enumerate().map(|(i, text)| {
            let mut tip = text.lines().take(PREVIEW).collect::<Vec<_>>().join("\n");
            if text.lines().count() > PREVIEW {
                tip.push_str("\n…");
            }
            let lines = kit::fmt::count(text.lines().count(), "line", "lines");
            held(
                SharedString::from(format!("chat.paste.{i}")),
                format!("Pasted, {lines}"),
            )
            .tip(tip)
            .on_click(cx.listener(move |this, _, window, cx| this.expand(i, window, cx)))
            .on_remove(
                SharedString::from(format!("chat.paste.{i}.remove")),
                cx.listener(move |this, _, window, cx| {
                    if i < this.pasted.len() {
                        this.pasted.remove(i);
                        this.focus(window, cx);
                        this.composer_changed(cx);
                    }
                }),
            )
            .into_any_element()
        });
        let pasted: Vec<_> = pasted.collect();
        let no_images = self.takes_no_images(cx);
        let first = self.session.read(cx).attachments(cx) + 1;
        let mut faults = Vec::new();
        let files: Vec<_> = (0..self.attached.len())
            .map(|i| {
                let a = &self.attached[i];
                let name = a.part.chip().numbered(first + i);
                let about = about(a, &name, no_images);
                if about.bad {
                    faults.push(format!("{name}: {}", about.tip));
                }
                self.held_file(i, about, window, cx)
            })
            .collect();
        let tags = div()
            .id("chat.composer.held")
            .flex()
            .flex_wrap()
            .min_w_0()
            .max_h((self.panel.height * 0.2).max(height::message() * 1.5))
            .overflow_y_scroll()
            .gap(space::XS)
            .children(pasted)
            .children(files);
        let faults = faults.into_iter().enumerate().map(|(i, fault)| {
            div()
                .id(("chat.attached.error", i))
                .child(small(fault).tone(Tone::Bad).wraps())
        });
        Some(
            column()
                .gap(space::XS)
                .child(tags)
                .children(faults)
                .into_any_element(),
        )
    }

    fn held_file(
        &self,
        i: usize,
        about: About,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let a = &self.attached[i];
        let id = a.id;
        let source = a.source.clone();
        let reveal = source
            .clone()
            .filter(|_| self.session.read(cx).scope().is_local());
        let focus = keyed_focus(format!("chat.attached.focus.{id}"), false, window, cx);
        match &reveal {
            Some(path) => files::bind_reveal(&focus, RevealTarget::Path(path.clone()), cx),
            None => files::unbind_reveal(&focus, cx),
        }
        let tip = match &source {
            Some(path) => format!("{}\n{}", path.display(), about.tip),
            None => about.tip,
        };
        let file = held(
            SharedString::from(format!("chat.attached.{i}")),
            about.label,
        )
        .tone(if about.bad { Tone::Bad } else { Tone::Ink })
        .tip(tip)
        .on_remove(
            SharedString::from(format!("chat.attached.{i}.remove")),
            cx.listener(move |this, _, window, cx| this.unattach(id, window, cx)),
        );
        let me = self.me.clone();
        let menu = move |_: &mut gpui_kit::App| file_menu(id, &reveal, &source, me.clone());
        context_menu(
            ("chat.attached.wrap", i),
            div().track_focus(&focus).child(file),
            menu,
        )
        .into_any_element()
    }
}

fn file_menu(
    id: usize,
    reveal: &Option<PathBuf>,
    source: &Option<PathBuf>,
    me: gpui_kit::WeakEntity<ChatView>,
) -> kit::controls::Menu {
    let mut rows = menu();
    if let Some(path) = reveal {
        let act = files::reveal_menu_item(path.clone());
        rows = rows.item(item("reveal", files::REVEAL_LABEL).on_click(act));
    }
    if let Some(path) = source {
        let copy = crate::util::copy_path(&path.display().to_string());
        rows = rows.item(item("copy", "Copy path").on_click(copy)).line();
    }
    rows.item(item("remove", "Remove").on_click(move |window, cx| {
        me.update(cx, |this, cx| this.unattach(id, window, cx)).ok();
    }))
}
