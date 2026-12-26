//! The words that come up under the pointer.

use gpui_kit::{
    AnyView, App, AppContext, Context, IntoElement, ParentElement, Pixels, Render, SharedString,
    Styled, TextStyle, Window, div, px,
};

use super::{panel, small};
use crate::theme::{colors, theme};
use crate::tokens::{TIP, radius, space, text};

struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Drawn outside the window's root, it has no font or color but its own, and it is laid out as
        // narrow as it can be, which for words is nothing.
        let mut style = window.text_style();
        style.font_family = theme(cx).font.clone();
        let wide = long(&self.0, text::small(), &style, window);
        panel(cx)
            .font_family(style.font_family)
            .text_color(colors(cx).t1)
            .px(space::WORDS)
            .py(space::XS)
            .rounded(radius::PANE)
            .child(
                div()
                    .w(wide.ceil().min(TIP))
                    .child(small(self.0.clone()).wraps()),
            )
    }
}

/// For `.tooltip(...)` of any element.
pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}

/// The width of the longest line of `text`.
pub(crate) fn long(text: &str, size: Pixels, style: &TextStyle, window: &Window) -> Pixels {
    let lines = text.split('\n').map(|line| {
        let run = style.to_run(line.len());
        let line = SharedString::from(line.to_owned());
        let shaped = (window.text_system()).shape_line(line, size, &[run], None);
        shaped.width()
    });
    lines.fold(px(0.), Pixels::max)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui_kit::TestAppContext;
    use gpui_kit::base::test_support::{TextSnapshot, texts};
    use gpui_kit::test::TestWindowExt;

    use crate::basis::Icon;
    use crate::controls::{button, icon_button, item, menu, menu_button};
    use crate::stage::{settle, stage};
    use crate::tokens::TIP;

    #[gpui_kit::test]
    fn all_of_it_is_in_sight(cx: &mut TestAppContext) {
        for words in ["Paused", "/one/long/path".repeat(12).as_str()] {
            let tip = words.to_owned();
            let mut cx = stage(cx, move |_, _| button("a", "Go").tip(tip.clone()));
            cx.update(|w, cx| w.hover("a", cx));
            cx.executor().advance_clock(Duration::from_secs(1));
            settle(&mut cx);
            let shown = cx.update(|w, cx| {
                w.render_frame(cx);
                let bounds = |t: &TextSnapshot| t.bounds().size.width;
                assert!(texts(w).iter().all(|t| bounds(t) <= TIP));
                texts(w)
                    .into_iter()
                    .any(|t| t.visible() && t.text() == words)
            });
            assert!(shown, "{words}");
        }
    }

    #[gpui_kit::test]
    fn a_press_before_the_tip_has_come_keeps_it_away(cx: &mut TestAppContext) {
        let mut cx = stage(cx, |_, _| button("a", "Go").tip("Goes"));
        for (press, shown) in [(true, false), (false, true)] {
            cx.update(|w, cx| w.hover("a", cx));
            if press {
                cx.update(|w, cx| w.click("a", cx));
            }
            cx.executor().advance_clock(Duration::from_secs(1));
            settle(&mut cx);
            cx.update(|w, cx| {
                w.render_frame(cx);
                let goes = |t: &TextSnapshot| t.visible() && t.text() == "Goes";
                assert_eq!(texts(w).iter().any(goes), shown);
            });
        }
    }

    #[gpui_kit::test]
    fn an_open_menu_has_no_tip_over_it(cx: &mut TestAppContext) {
        let mut cx = stage(cx, |_, _| {
            menu_button(icon_button("a", Icon::More, "More"), |_| {
                menu().item(item("b", "Rename"))
            })
        });
        cx.update(|w, cx| w.hover("a", cx));
        cx.update(|w, cx| w.click("a", cx));
        settle(&mut cx);
        cx.executor().advance_clock(Duration::from_secs(1));
        settle(&mut cx);
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("b").is_some());
            assert!(!texts(w).iter().any(|t| t.visible() && t.text() == "More"));
        });
    }
}
