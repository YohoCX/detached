use gpui_kit::{Pixels, px};

use super::{BASE_FONT_SIZE, scale};

pub mod space {
    use gpui_kit::{Pixels, px};

    pub const XXS: Pixels = px(2.);
    pub const XS: Pixels = px(4.);
    pub const SM: Pixels = px(6.);
    pub const MD: Pixels = px(8.);
    pub const LG: Pixels = px(12.);
    pub const XL: Pixels = px(16.);
    pub const XXL: Pixels = px(24.);
    pub const PAGE: Pixels = px(32.);
}

/// The gap between panes and around the window.
pub const GAP: Pixels = px(10.);

/// A tab's title is cut past this, so a long one leaves its close button in the zone.
pub const TAB_TITLE: Pixels = px(240.);

pub mod control {
    use gpui_kit::{Pixels, px};

    pub fn height() -> Pixels {
        super::scale(px(28.))
    }

    pub const GAP: Pixels = px(6.);
    pub const ICON: Pixels = px(14.);
    pub const SMALL_ICON: Pixels = px(12.);
    pub const CHEVRON: Pixels = px(12.);
    pub const TEXT_PAD: Pixels = px(12.);
    pub fn repo_picker_max() -> Pixels {
        super::scale(px(160.))
    }

    pub fn repo_chip_max() -> Pixels {
        super::scale(px(120.))
    }

    pub fn branch_max() -> Pixels {
        super::scale(px(220.))
    }

    pub fn signal_pill_max() -> Pixels {
        super::scale(px(220.))
    }

    pub fn machine_pill_max() -> Pixels {
        super::scale(px(160.))
    }

    pub fn menu_hint_max() -> Pixels {
        super::scale(px(160.))
    }

    pub fn tag_max() -> Pixels {
        super::scale(px(160.))
    }

    pub fn workspace_max() -> Pixels {
        super::scale(px(180.))
    }

    pub fn host_max() -> Pixels {
        super::scale(px(200.))
    }

    pub fn tab_min() -> Pixels {
        super::scale(px(80.))
    }

    pub fn action_button_max() -> Pixels {
        super::scale(px(260.))
    }

    pub fn modal_button_max() -> Pixels {
        super::scale(px(320.))
    }
}

pub mod segment {
    use gpui_kit::{Pixels, px};

    pub fn height() -> Pixels {
        super::control::height()
    }

    /// Between the segments, which stand on no track.
    pub const INSET: Pixels = px(2.);
    pub const PAD: Pixels = px(11.);
    pub const GAP: Pixels = px(6.);
    pub const ICON: Pixels = px(14.);
    pub const TIP_RISE: Pixels = px(-40.);
}

pub mod quota {
    use gpui_kit::{Pixels, px};

    pub const HEIGHT: Pixels = px(4.);
    pub const WIDTH: Pixels = px(48.);

    pub fn inline_metric() -> Pixels {
        super::scale(px(72.))
    }

    pub fn inline_name_max() -> Pixels {
        super::scale(px(120.))
    }
}

pub mod rail {
    use gpui_kit::{Pixels, px};

    pub const WIDTH: Pixels = px(44.);
    pub const LEFT: f32 = 220.;
    pub const LEFT_MIN: f32 = 188.;
    pub const LEFT_MAX: f32 = 960.;
    pub const RIGHT: f32 = 340.;
    pub const RIGHT_MIN: f32 = 260.;
    pub const RIGHT_MAX: f32 = 480.;
    pub fn titlebar() -> Pixels {
        super::scale(px(38.))
    }

    pub const TITLEBAR_MAC_PL: Pixels = px(88.);
    pub fn row() -> Pixels {
        super::scale(px(30.))
    }

    pub fn meta_row() -> Pixels {
        super::scale(px(20.))
    }

    pub const SLIM_ICON: Pixels = px(30.);
    pub const DISPATCH: Pixels = px(600.);
    pub fn time() -> Pixels {
        super::scale(px(34.))
    }
    pub fn needs_count() -> Pixels {
        super::scale(px(28.))
    }
    pub fn sub_right_max() -> Pixels {
        super::scale(px(96.))
    }
    pub const SUB_RIGHT_NARROW_MAX: Pixels = px(64.);
    pub const NARROW: Pixels = px(1100.);
    pub const TWO_COL: Pixels = px(640.);
    pub const PAD: Pixels = px(8.);
    pub const GAP: Pixels = px(4.);
    pub fn control() -> Pixels {
        super::control::height()
    }

    pub const ICON: Pixels = super::control::ICON;
}

pub mod screen {
    use gpui_kit::{Pixels, px};

    pub fn row() -> Pixels {
        super::scale(px(34.))
    }

    pub fn filter_w() -> Pixels {
        super::scale(px(220.))
    }

    pub const LIST_FRAC: f32 = 0.44;
}

pub mod status {
    use gpui_kit::{Pixels, px};

    pub fn max() -> Pixels {
        super::scale(px(360.))
    }

    pub fn op_max() -> Pixels {
        super::scale(px(280.))
    }

    pub fn repo_max() -> Pixels {
        super::scale(px(120.))
    }

    pub fn unread_min() -> Pixels {
        super::scale(px(18.))
    }

    pub fn percent_min() -> Pixels {
        super::scale(px(34.))
    }
}

pub mod popup {
    use gpui_kit::{Pixels, px};

    pub fn log_toggle_min() -> Pixels {
        super::scale(px(76.))
    }
}

pub mod tour {
    use gpui_kit::{Pixels, px};

    pub fn card_width() -> Pixels {
        super::scale(px(320.))
    }

    pub fn card_min_width() -> Pixels {
        super::scale(px(220.))
    }

    pub fn card_est_height() -> Pixels {
        super::scale(px(176.))
    }

    pub const RING: Pixels = px(2.);
}

pub mod radius {
    use gpui_kit::{Pixels, px};

    pub const PILL: Pixels = px(999.);
    pub const DIALOG: Pixels = px(16.);
    pub const PALETTE: Pixels = px(16.);
    pub const GLASS: Pixels = px(16.);
    pub const MENU: Pixels = px(16.);
    pub const PANEL: Pixels = px(14.);
    pub const FIELD: Pixels = px(14.);
    pub const COMPOSER: Pixels = px(22.);
    pub const WIDGET: Pixels = px(14.);
    pub const ITEM: Pixels = px(8.);
    pub const ICON_BUTTON: Pixels = PILL;
    pub const SEGMENT: Pixels = PILL;
    pub const KBD: Pixels = px(6.);
    pub const LETTER: Pixels = px(5.);
    pub const BADGE: Pixels = px(6.);
}

pub mod text {
    use gpui_kit::{Pixels, px};

    pub fn body() -> Pixels {
        super::scale(super::BASE_FONT_SIZE)
    }

    /// Status bar, notices, mono text.
    pub fn small() -> Pixels {
        super::scale(px(12.))
    }

    /// Section labels and key hints.
    pub fn label() -> Pixels {
        super::scale(px(12.))
    }

    pub fn title() -> Pixels {
        super::scale(px(14.))
    }

    /// Change status letters.
    pub fn letter() -> Pixels {
        super::scale(px(11.))
    }

    /// A dialog's title.
    pub fn heading() -> Pixels {
        super::scale(px(15.))
    }

    /// A Settings page's title.
    pub fn page() -> Pixels {
        super::scale(px(18.))
    }
}

/// A markdown file's column.
pub mod doc {
    use gpui_kit::{Pixels, px};

    pub const WIDTH: Pixels = px(880.);
    pub const PAD_TOP: Pixels = px(24.);
    pub const PAD_X: Pixels = px(32.);
    pub const PAD_BOTTOM: Pixels = px(48.);
    pub fn body() -> Pixels {
        super::scale(px(14.))
    }

    pub const LINE_HEIGHT: f32 = 1.6;
    pub fn h1() -> Pixels {
        super::scale(px(26.))
    }

    pub fn h2() -> Pixels {
        super::scale(px(20.))
    }

    pub fn h3() -> Pixels {
        super::scale(px(16.))
    }

    pub fn code() -> Pixels {
        super::scale(px(12.5))
    }
}

pub mod graph {
    use gpui_kit::{Pixels, px};
    pub fn history_row() -> Pixels {
        super::scale(px(40.))
    }
    pub const HISTORY_RAIL: Pixels = px(20.);
    pub const RAIL: Pixels = px(2.);
    pub const DOT: Pixels = px(8.);
    pub fn row() -> Pixels {
        super::scale(px(64.))
    }
    pub const FLOW_COLUMN: f32 = 240.;
    pub const FLOW_GUTTER: f32 = 64.;
    pub fn flow_header() -> f32 {
        super::scale(px(40.)).into()
    }
    pub fn flow_card() -> f32 {
        super::scale(px(56.)).into()
    }
    pub const TIMELINE_NAME: f32 = 140.;
    pub fn timeline_line() -> f32 {
        super::scale(px(22.)).into()
    }
    pub fn timeline_mark() -> Pixels {
        super::scale(px(14.))
    }
    pub const TIMELINE_TICK: f32 = 64.;
    pub const CHART: Pixels = px(150.);
}
