//! Exactly what would be done: a command, a change of a file, the terms of a proposal.

use detached_core::backend::Tool;
use detached_core::sessions::mission::Brief;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div,
};
use kit::basis::{code, column, small};
use kit::controls::button;
use kit::tokens::{height, radius, space};

use super::super::ChatView;
use super::super::format::{
    DiffLine, ask_diff_in, ask_input, assembly_lines, council_lines, diff_text, fold_diff,
    fold_input, render_diff,
};
use super::Asked;
use super::kinds::Kind;

/// The lines of it that show; the rest scrolls in its place.
pub(super) const LINES: f32 = 20.;

impl ChatView {
    /// The terms of a proposal that has them in lines.
    pub(super) fn ask_lines(&self, tool: &Tool, kind: &Kind, cx: &App) -> Vec<String> {
        match kind {
            Kind::Council => {
                let checkout = crate::chat::chat_place(self.session.read(cx), cx);
                council_lines(tool, Some(&checkout))
            }
            Kind::Worktrees => assembly_lines(tool),
            _ => vec![],
        }
    }

    pub(super) fn ask_parts(
        &self,
        i: usize,
        asked: Asked<'_>,
        kind: &Kind,
        title: &str,
        cx: &App,
    ) -> Vec<AnyElement> {
        let brief = asked.tool.input.as_ref().filter(|_| *kind == Kind::Mission);
        let brief = brief.and_then(|i| serde_json::from_value::<Brief>(i["brief"].clone()).ok());
        if let Some(brief) = brief {
            return vec![self.ask_mission((i, asked.id), &brief)];
        }
        let lines = self.ask_lines(asked.tool, kind, cx);
        if !lines.is_empty() {
            let lines = lines.into_iter().map(|l| small(l).dim().wraps());
            return vec![column().gap(space::XS).children(lines).into_any_element()];
        }
        let repo = &self.session.read(cx).repo;
        if let Some(diff) = ask_diff_in(asked.tool, Some(repo)) {
            let named = diff.first().is_some_and(|(k, s)| {
                *k == DiffLine::Header && (s.starts_with("---") || s.starts_with("+++"))
            });
            let head = (!named && !title.is_empty()).then(|| detail(i, title));
            let diff = self.ask_diff((i, asked.id), diff, cx);
            return head.into_iter().chain(diff).collect();
        }
        let input = ask_input(asked.tool);
        // The title of a long command is its beginning.
        let said = input
            .as_ref()
            .is_some_and(|(text, _)| text.starts_with(title));
        let head = !said && !kind.is_prose() && *kind != Kind::Forge && !title.is_empty();
        let head = head.then(|| detail(i, title));
        let input = input.into_iter().flat_map(|(text, whole)| {
            let folded = (!whole).then(|| fold_input(&text)).flatten();
            let open = self.expanded_asks.contains(asked.id);
            let more = folded.is_some().then(|| self.ask_more((i, asked.id), open));
            let text = match folded {
                Some((short, _)) if !open => short,
                _ => text,
            };
            let said = match kind.is_prose() {
                true => small(text.clone()),
                false => code(text.clone()),
            };
            let said = said.dim().wraps().into_any_element();
            [Some(exactly(i, text, said)), more].into_iter().flatten()
        });
        head.into_iter().chain(input).collect()
    }

    fn ask_diff(
        &self,
        (i, id): (usize, &str),
        lines: Vec<(DiffLine, String)>,
        cx: &App,
    ) -> Vec<AnyElement> {
        let folded = fold_diff(&lines);
        let open = self.expanded_asks.contains(id);
        let more = folded.is_some().then(|| self.ask_more((i, id), open));
        let lines = match folded {
            Some((short, _)) if !open => short,
            _ => lines,
        };
        let c = kit::colors(cx);
        let drawn = div()
            .p(space::SM)
            .rounded(radius::ROW)
            .bg(c.code)
            .font_family(kit::theme(cx).mono.clone())
            .text_size(kit::tokens::text::code())
            .line_height(height::line())
            .child(render_diff(&lines, cx))
            .into_any_element();
        let drawn = exactly(i, diff_text(&lines), drawn);
        [Some(drawn), more].into_iter().flatten().collect()
    }

    pub(super) fn ask_more(&self, (i, id): (usize, &str), open: bool) -> AnyElement {
        let (me, id) = (self.me.clone(), id.to_owned());
        let more = button(
            ("chat.ask.more", i),
            if open { "Show less" } else { "Show all" },
        );
        let more = more.quiet().on_click(move |_, _, cx| {
            me.update(cx, |this, cx| {
                if !this.expanded_asks.remove(&id) {
                    this.expanded_asks.insert(id.clone());
                }
                cx.notify();
            })
            .ok();
        });
        div()
            .flex()
            .ml(-space::WORDS)
            .child(more)
            .into_any_element()
    }
}

/// What a tool works on, over what it would do with it.
fn detail(i: usize, title: &str) -> AnyElement {
    div()
        .id(("chat.ask.detail", i))
        .test_support()
        .aria_label(SharedString::from(title.to_owned()))
        .child(code(title.to_owned()).wraps())
        .into_any_element()
}

/// `drawn`, which shows `text`, in as much room as there may be for it.
pub(super) fn exactly(i: usize, text: String, drawn: AnyElement) -> AnyElement {
    div()
        .id(("chat.ask.input", i))
        .test_support()
        .aria_label(SharedString::from(text))
        .w_full()
        .max_h(height::line() * LINES)
        .overflow_y_scroll()
        .child(drawn)
        .into_any_element()
}
