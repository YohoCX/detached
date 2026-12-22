//! The same theme for the kit's components, which stand beside the old ones while screens move.

use gpui_kit::App;
use kit::theme::Colors;

use super::{Theme, mono, sans, text};

fn colors(t: &Theme) -> Colors {
    Colors {
        ground: t.ground,
        sheet: t.panel,
        raised: t.card,
        fill: t.card.blend(t.selected),
        picked: t.ground.blend(t.selected),
        ink: t.fg,
        dim: t.muted,
        faint: t.muted,
        main: t.primary,
        on_main: t.primary_fg,
        accent: t.primary,
        on_accent: t.primary_fg,
        waits: t.wait,
        runs: t.modified,
        good: t.success,
        bad: t.error,
        added: t.panel.blend(t.added_bg),
        removed: t.panel.blend(t.deleted_bg),
        keyword: t.syntax.keyword,
        string: t.syntax.string,
        number: t.syntax.number,
    }
}

pub(super) fn share(t: &Theme, cx: &mut App) {
    let theme = kit::Theme {
        colors: colors(t),
        font: sans(cx),
        mono: mono(cx),
        text: text::body().into(),
    };
    theme.share(cx);
}
