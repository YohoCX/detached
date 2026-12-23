//! Text by its role. One line cuts off with dots and gives way to its neighbors.

use gpui_kit::base::TestTextExt;
use gpui_kit::{
    App, Div, FontWeight, IntoElement, ParentElement, Pixels, RenderOnce, SharedString, Styled,
    Window, canvas, div, point, prelude::FluentBuilder, px,
};

use crate::theme::{Tone, theme};
use crate::tokens::{height, text as size};

#[derive(IntoElement)]
pub struct Text {
    text: SharedString,
    size: Pixels,
    weight: FontWeight,
    leading: Pixels,
    tone: Option<Tone>,
    mono: bool,
    wraps: bool,
    elides_middle: bool,
}

fn text(text: impl Into<SharedString>, size: Pixels, leading: Pixels) -> Text {
    Text {
        text: text.into(),
        size,
        weight: FontWeight::NORMAL,
        leading,
        tone: None,
        mono: false,
        wraps: false,
        elides_middle: false,
    }
}

/// The name of a page.
pub fn title(s: impl Into<SharedString>) -> Text {
    text(s, size::title(), size::title() * 1.3).strong()
}

/// A name over a page's part, a question, a chat.
pub fn heading(s: impl Into<SharedString>) -> Text {
    body(s).strong()
}

/// What is said in a chat.
pub fn body(s: impl Into<SharedString>) -> Text {
    text(s, size::body(), height::prose())
}

/// Ordinary words: rows, buttons, notes.
pub fn small(s: impl Into<SharedString>) -> Text {
    text(s, size::small(), height::words())
}

/// Small words: times, counts, names of groups.
pub fn tiny(s: impl Into<SharedString>) -> Text {
    text(s, size::tiny(), height::words())
}

/// A path, a command, a branch: read letter by letter.
pub fn code(s: impl Into<SharedString>) -> Text {
    Text {
        mono: true,
        ..text(s, size::code(), height::words())
    }
}

/// Lines added or removed.
pub(crate) fn count(s: impl Into<SharedString>) -> Text {
    Text {
        mono: true,
        ..text(s, size::count(), height::words())
    }
}

impl Text {
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = Some(tone);
        self
    }

    pub fn dim(self) -> Self {
        self.tone(Tone::Dim)
    }

    pub fn faint(self) -> Self {
        self.tone(Tone::Faint)
    }

    pub fn strong(mut self) -> Self {
        self.weight = FontWeight::MEDIUM;
        self
    }

    pub fn mono(mut self) -> Self {
        self.mono = true;
        self
    }

    pub fn wraps(mut self) -> Self {
        self.wraps = true;
        self
    }

    /// Loses its middle where it has no room, keeping both ends.
    pub(crate) fn elides_middle(mut self) -> Self {
        self.elides_middle = true;
        self
    }
}

impl RenderOnce for Text {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .min_w_0()
            .text_size(self.size)
            .line_height(self.leading)
            .font_weight(self.weight)
            .when_some(self.tone, |d, t| d.text_color(t.word(cx)))
            .when(self.mono, |d| d.font_family(theme(cx).mono.clone()))
            .when(!self.wraps, |d| d.truncate())
            .map(|d| match self.elides_middle {
                true => middle(d, self.text, self.size, self.leading),
                false => d.child(self.text.clone().test_text(self.text)),
            })
    }
}

/// Byte indices `(head_end, tail_start)` so `text[..head_end] + "…" + text[tail_start..]` fits `avail`.
fn middle_cut(text: &str, pts: &[(usize, f32)], avail: f32) -> (usize, usize) {
    let total = pts.last().map_or(0., |&(_, x)| x);
    let tail_budget = avail * 0.6;
    let char_tail = pts
        .iter()
        .find(|&&(_, x)| total - x <= tail_budget)
        .map_or(text.len(), |&(i, _)| i);
    // Prefer a path separator boundary near the tail when it keeps a meaningful suffix.
    let seg_tail = pts
        .iter()
        .find(|&&(i, x)| {
            i >= char_tail
                && i + 1 < text.len()
                && text.as_bytes()[i] == b'/'
                && total - x >= avail * 0.25
        })
        .map(|&(i, _)| i);
    let tail = seg_tail.unwrap_or(char_tail);
    let tail_x = pts
        .iter()
        .find(|&&(i, _)| i == tail)
        .map_or(total, |&(_, x)| x);
    let head_budget = (avail - (total - tail_x)).max(0.);
    let head = pts
        .iter()
        .take_while(|&&(i, x)| i < tail && x <= head_budget)
        .last()
        .map_or(0, |&(i, _)| i);
    (head, tail)
}

/// Draws `text` with its middle replaced by `…` when narrower than `bounds`.
fn middle(d: Div, text: SharedString, size: Pixels, leading: Pixels) -> Div {
    let whole = text.clone();
    let drawn = canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            let style = window.text_style();
            let line = |words: SharedString| {
                let run = style.to_run(words.len());
                (window.text_system()).shape_line(words, size, &[run], None)
            };
            let (all, dots) = (line(text.clone()), line("…".into()));
            let room = bounds.size.width;
            if room < dots.width() {
                return;
            }
            let cut = all.width() > room + px(1.);
            let shown = match cut {
                true => {
                    let avail = (room - dots.width()).as_f32().max(0.);
                    let mut pts: Vec<(usize, f32)> = text
                        .char_indices()
                        .map(|(i, _)| (i, all.x_for_index(i).as_f32()))
                        .collect();
                    pts.push((text.len(), all.width().as_f32()));
                    let (head, tail) = middle_cut(&text, &pts, avail);
                    if head == 0 && tail == text.len() {
                        dots
                    } else {
                        line(format!("{}…{}", &text[..head], &text[tail..]).into())
                    }
                }
                false => all,
            };
            let x = (bounds.right() - shown.width()).max(bounds.left());
            let align = gpui_kit::TextAlign::Left;
            let _ = shown.paint(point(x, bounds.top()), leading, align, None, window, cx);
        },
    );
    d.relative()
        .child(
            div()
                .truncate()
                .opacity(0.)
                .child(whole.clone().test_text(whole)),
        )
        .child(drawn.absolute().inset_0())
}

#[cfg(test)]
mod tests {
    use super::middle_cut;

    fn cut(path: &str, max_chars: usize) -> String {
        let mut pts: Vec<(usize, f32)> = path
            .char_indices()
            .enumerate()
            .map(|(n, (i, _))| (i, n as f32))
            .collect();
        pts.push((path.len(), path.chars().count() as f32));
        let (head, tail) = middle_cut(path, &pts, max_chars as f32);
        format!("{}…{}", &path[..head], &path[tail..])
    }

    #[test]
    fn middle_cut_keeps_both_ends_of_a_path() {
        let path = "crates/app/src/sessions/mission/";
        let out = cut(path, 18);
        assert!(out.starts_with("crates/"), "{out}");
        assert!(out.ends_with("/mission/"), "{out}");
        assert!(out.contains('…'), "{out}");
        assert!(out.chars().count() <= 19, "{out}");

        let tight = cut(path, 6);
        assert!(tight.starts_with("cr") && tight.ends_with("n/"), "{tight}");
        assert!(tight.chars().count() <= 7, "{tight}");
    }
}
