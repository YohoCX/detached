//! The same theme for the kit's components, which stand beside the old ones while screens move.

use gpui_kit::App;
use kit::theme::{Colors, colors_of};

use super::{Theme, mono, sans, text};

/// What the old theme has no color for comes from `look`.
fn colors(t: &Theme, look: Colors) -> Colors {
    Colors {
        bg: t.ground,
        pane: t.panel,
        card: t.card,
        code: t.card,
        bub: t.card.blend(t.selected),
        input: t.card,
        popover: t.card,
        t1: t.fg,
        t2: t.muted,
        t3: t.muted,
        sel: t.selected,
        pri: t.primary,
        pri2: t.primary,
        onpri: t.primary_fg,
        good: t.success,
        bad: t.error,
        wait: t.wait,
        run: t.modified,
        wait_word: t.wait,
        run_word: t.modified,
        kw: t.syntax.keyword,
        ty: t.syntax.type_,
        func: t.syntax.function,
        string: t.syntax.string,
        number: t.syntax.number,
        tog: t.primary,
        knob: t.primary_fg,
        ..look
    }
}

pub(super) fn share(t: &Theme, cx: &mut App) {
    let Some(look) = colors_of("Graphite", t.ground.l < 0.5) else {
        return;
    };
    let theme = kit::Theme {
        colors: colors(t, look),
        font: sans(cx),
        mono: mono(cx),
        text: text::body().into(),
    };
    theme.share(cx);
}
