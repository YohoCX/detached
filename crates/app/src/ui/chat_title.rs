use gpui_kit::{App, Div, FontWeight, ParentElement, Styled, StyledText, div};

use super::highlighted;

pub(crate) fn chat_title(title: &str, hits: &[usize], cx: &App) -> Div {
    title_line(title_text(title, hits, cx))
}

fn title_line(text: StyledText) -> Div {
    div()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis_middle()
        .font_weight(FontWeight::MEDIUM)
        .child(text)
}

// A whole prompt can be one line. Keep text shaping bounded even before layout.
fn title_text(title: &str, hits: &[usize], cx: &App) -> StyledText {
    const EDGE: usize = 128;
    let len = title.chars().count();
    if len <= 2 * EDGE {
        return highlighted(title.to_owned(), hits, cx);
    }
    let start = len - EDGE;
    let head: String = title.chars().take(EDGE).collect();
    let tail: String = title.chars().skip(start).collect();
    let hits: Vec<_> = hits
        .iter()
        .copied()
        .filter_map(|i| match i {
            i if i < EDGE => Some(i),
            i if (start..len).contains(&i) => Some(EDGE + 1 + (i - start)),
            _ => None,
        })
        .collect();
    highlighted(format!("{head}…{tail}"), &hits, cx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{TestAppContext, px, size};

    #[gpui_kit::test]
    fn shaped_titles_keep_their_ends_at_room_and_palette_widths(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let view = cx.add_empty_window();
        let prefix = "Общая тема ".repeat(40);
        for width in [px(320.), px(600.)] {
            for ending in ["Alpha", "Bravo"] {
                let title = format!("{prefix}{ending}");
                let name = view.update(|_, cx| title_text(&title, &[prefix.chars().count()], cx));
                let layout = name.layout().clone();
                view.draw(Default::default(), size(width, px(30.)), |_, _| {
                    title_line(name).w(width)
                });
                let shown = layout.text();
                assert!(shown.starts_with("Общая") && shown.contains('…'), "{shown}");
                assert!(shown.chars().count() < 256, "{shown}");
                assert!(shown.ends_with(ending), "{shown}");
            }
        }
    }
}
