//! The same theme for the kit's components, which stand beside the old ones while screens move.

use gpui_kit::App;
use kit::theme::Colors;

use super::{Theme, mono, sans, text};

pub fn colors(t: &Theme) -> Colors {
    Colors {
        bg: t.ground,
        pane: t.panel,
        // The old card is a tone on a light sheet, the kit's is the sheet's white with an edge.
        card: if t.fg.l > 0.5 { t.card } else { t.popup },
        code: t.code,
        bub: t.bubble,
        input: t.popup,
        popover: t.popup,
        t1: t.fg,
        t2: t.muted,
        t3: t.faint,
        line: t.line,
        ring: t.ring,
        lift: t.lift,
        lift2: t.lift_hover,
        hov: t.hover,
        sel: t.selected,
        at: t.tag,
        pri: t.primary,
        pri2: t.primary_hover,
        onpri: t.primary_fg,
        good: t.success,
        bad: t.error,
        wait: t.wait_dot,
        run: t.run_dot,
        wait_word: t.wait,
        run_word: t.run,
        kw: t.syntax.keyword,
        ty: t.syntax.type_,
        func: t.syntax.function,
        string: t.syntax.string,
        number: t.syntax.number,
        tog: t.primary,
        knob: t.primary_fg,
        off: t.switch_off,
        grounded: false,
    }
}

/// `t` is the theme on a solid sheet; the kit has its own colors for a ground.
pub(super) fn share(t: &Theme, over_ground: bool, cx: &mut App) {
    let solid = colors(t);
    let theme = kit::Theme {
        colors: if over_ground {
            solid.over_ground()
        } else {
            solid
        },
        ansi: t.ansi,
        lanes: t.lanes,
        font: sans(cx),
        mono: mono(cx),
        text: text::body().into(),
    };
    theme.share(cx);
}
