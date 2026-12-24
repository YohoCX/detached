//! Between Read and Edit. Markdown is read as it looks, in place of its source.

use gpui_kit::{App, AppContext, Entity, Window};
use kernel::calls::Scope;
use kernel::ui_state;
use kit::markdown::Markdown;

use super::api::{Links, markdown_options_in};
use super::code::Code;

const READS_MARKDOWN: &str = "viewer.mdPreview";

/// Whether Markdown opens in Edit, as the person last left it.
pub(super) fn edits_markdown(cx: &App) -> bool {
    ui_state::get(READS_MARKDOWN, cx) == Some(false)
}

/// What the text of `code` looks like, `of` its place.
pub(super) fn rendered(
    code: &Entity<Code>,
    of: (Scope, Links),
    focus: bool,
    window: &mut Window,
    cx: &mut App,
) -> Entity<Markdown> {
    let text = code.read(cx).text(cx);
    let options = markdown_options_in(of.0, of.1, false);
    let shown = cx.new(|cx| Markdown::new(text, options, cx));
    if focus {
        shown.read(cx).focus_handle(cx).focus(window, cx);
    }
    shown
}

/// Goes to Edit or to Read, at the line in sight. `markdown` is its place when the file is one, and
/// `preview` what shows it.
pub(super) fn switch(
    code: &Entity<Code>,
    preview: &mut Option<Entity<Markdown>>,
    edit: bool,
    markdown: Option<(Scope, Links)>,
    window: &mut Window,
    cx: &mut App,
) {
    if markdown.is_some() {
        ui_state::set(READS_MARKDOWN, !edit, cx);
    }
    let left = preview.take();
    let read_to = match &left {
        Some(shown) => shown.read(cx).line(cx),
        None => code.read(cx).card_line(cx),
    };
    code.update(cx, |c, cx| {
        c.set_edit(edit, cx);
        if let Some(line) = read_to {
            c.reveal(line, 1, false, window, cx);
        } else if edit && left.is_none() {
            c.bring_caret(cx);
        }
    });
    match markdown.filter(|_| !edit) {
        Some(of) => {
            let shown = rendered(code, of, true, window, cx);
            let line = code.read(cx).line_in_sight(cx);
            shown.update(cx, |m, cx| m.show_line(line, cx));
            *preview = Some(shown);
        }
        None => code.update(cx, |c, cx| c.focus(window, cx)),
    }
}
