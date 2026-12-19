//! Colors from theme files, the bundled ones and the user's `themes/*.json`, light or dark as the
//! mode says. A file only needs the tokens it changes; the rest come from `extends`.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::SystemTime;

use detached_core::plugins::{Plugin, State as PluginState};
use detached_core::settings::DEFAULT_TEXT_SIZE;
use gpui_kit::component::highlighter::ThemeStyle;
use gpui_kit::component::{Theme as Kit, ThemeMode};
use gpui_kit::{App, BoxShadow, Global, Hsla, Pixels, SharedString, Task, Window, px, rgba};
use kernel::activity::Activity;
use kernel::blocking;
use kernel::invalidate;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::ui_state;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::util::Status;

pub const DEFAULT: &str = "Stillness";
const BASE_FONT_SIZE: Pixels = px(13.);
const BUNDLED: [&str; 6] = [
    include_str!("../../app/themes/stillness.json"),
    include_str!("../../app/themes/indigo.json"),
    include_str!("../../app/themes/slate.json"),
    include_str!("../../app/themes/fleet.json"),
    include_str!("../../app/themes/classic.json"),
    include_str!("../../app/themes/catppuccin.json"),
];
const FONTS: [&[u8]; 7] = [
    include_bytes!("../../app/fonts/Inter-Regular.ttf"),
    include_bytes!("../../app/fonts/Inter-Medium.ttf"),
    include_bytes!("../../app/fonts/Inter-SemiBold.ttf"),
    include_bytes!("../../app/fonts/Inter-Bold.ttf"),
    include_bytes!("../../app/fonts/Inter-ExtraBold.ttf"),
    include_bytes!("../../app/fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../../app/fonts/JetBrainsMono-Bold.ttf"),
];
const NERD_FONT: &[u8] = include_bytes!("../../app/fonts/SymbolsNerdFontMono-Regular.ttf");

struct NerdFontLoaded;

impl Global for NerdFontLoaded {}

/// Registers the bundled Nerd Font glyphs once per app, on first use.
pub fn ensure_nerd_font(cx: &mut App) {
    if cx.has_global::<NerdFontLoaded>() {
        return;
    }
    cx.set_global(NerdFontLoaded);
    if let Err(e) = cx.text_system().add_fonts(vec![Cow::Borrowed(NERD_FONT)]) {
        eprintln!("detached: the bundled nerd font did not load: {e}");
    }
}
const KEY: &str = "theme.name";
const MODE: &str = "theme.mode";

thread_local! {
    static TEXT_SIZE: Cell<i32> = const { Cell::new(DEFAULT_TEXT_SIZE) };
}

pub fn scale(size: Pixels) -> Pixels {
    size * (TEXT_SIZE.get() as f32 / 100.)
}

struct StartupTextSize(i32);

impl Global for StartupTextSize {}

pub fn seed_text_size(percent: i32, cx: &mut App) {
    cx.set_global(StartupTextSize(percent));
}

pub fn change_text_size(change: fn(i32) -> i32, cx: &mut App) {
    let previous = cx.global_mut::<Active>().text_save.take();
    let core = kernel::core(cx).clone();
    let save = kernel::spawn(cx, async move |cx| {
        if let Some(previous) = previous {
            previous.await;
        }
        let saved = cx.update(|cx| blocking::run(cx, move || core.change_text_size(change)));
        if let Err(error) = saved.await {
            cx.update(|cx| {
                Activity::global(cx).update(cx, |a, cx| a.say(error.to_string(), true, cx));
            });
        }
    });
    cx.global_mut::<Active>().text_save = Some(save);
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Syntax {
    pub keyword: Hsla,
    pub string: Hsla,
    pub type_: Hsla,
    pub function: Hsla,
    pub number: Hsla,
    pub comment: Hsla,
    pub constant: Hsla,
}

macro_rules! tokens {
    ($($color:ident),* ; $($shadow:ident),* ; $($list:ident: $n:literal),* ; $($derived:ident),*) => {
        #[derive(Clone)]
        pub struct Theme {
            $(pub $color: Hsla,)*
            $(pub $shadow: Vec<BoxShadow>,)*
            $(pub $list: [Hsla; $n],)*
            pub syntax: Syntax,
            $(pub $derived: Hsla,)*
        }

        fn parse(m: &Map<String, Value>) -> Result<Theme, String> {
            Ok(Theme {
                $($color: color(m, stringify!($color))?,)*
                $($shadow: shadows(m, stringify!($shadow))?,)*
                $($list: colors(m, stringify!($list))?,)*
                syntax: syntax(m)?,
                $($derived: Hsla::default(),)*
            })
        }
    };
}

tokens!(
    ground, panel, panel_line, code, card, card_hover, card_inset, fg, muted, line, accent,
    accent_fg, primary, primary_fg, hover, selected, selected_ring, selected_inactive, hit, popup,
    scrim, input, error, warning, success, wait, wait_dot, wait_bg, ready, ready_dot, ready_bg,
    fail, fail_dot, fail_bg, added, added_bg, modified, deleted, deleted_bg, conflict, untracked,
    line_highlight, text_selection;
    panel_shadow, shadow;
    ansi: 16, lanes: 8;
    window_bg, panel_bg, header_bg, popover_bg, popover_selected, segment_bg, panel_edge, active_bg,
    tab_active, tab_unfocused, user_bg, code_block_bg
);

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
    pub const CHEVRON: Pixels = px(10.);
    pub const TEXT_PAD: Pixels = px(14.);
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
        super::scale(px(24.))
    }

    pub const INSET: Pixels = px(2.);
    pub const PAD: Pixels = px(10.);
    pub const GAP: Pixels = px(4.);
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

    pub const TITLEBAR_MAC_PL: Pixels = px(80.);
    pub fn row() -> Pixels {
        super::scale(px(29.))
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
    pub fn resource_line() -> Pixels {
        super::scale(px(16.))
    }
    pub const NARROW: Pixels = px(1100.);
    pub const TWO_COL: Pixels = px(640.);
    pub const PAD: Pixels = px(8.);
    pub const GAP: Pixels = px(4.);
    pub fn control() -> Pixels {
        super::control::height()
    }

    pub const ICON: Pixels = super::control::ICON;
}

pub mod room {
    use gpui_kit::{Pixels, px};

    pub const LEFT: Pixels = px(320.);
    pub const TWO_COL: Pixels = px(760.);
    pub const BOARD_LANES: Pixels = px(520.);
    pub const PROGRESS_H: Pixels = px(4.);
    pub const PROGRESS_W: Pixels = px(64.);
    pub fn band() -> Pixels {
        super::scale(px(36.))
    }

    pub fn row() -> Pixels {
        super::scale(px(28.))
    }

    pub fn chip() -> Pixels {
        super::scale(px(22.))
    }

    pub fn sha() -> Pixels {
        super::scale(px(62.))
    }

    pub fn notes_choose_max() -> Pixels {
        super::scale(px(220.))
    }

    pub fn dur_min() -> Pixels {
        super::scale(px(48.))
    }

    pub fn commit_repo_max() -> Pixels {
        super::scale(px(110.))
    }

    pub fn restore_slot() -> Pixels {
        super::scale(px(108.))
    }

    pub fn checkout_actions() -> Pixels {
        super::scale(px(96.))
    }

    pub const DIFF_MIN: Pixels = px(280.);
}

pub mod review {
    use gpui_kit::{Pixels, px};

    pub const QUEUE: Pixels = px(280.);

    pub fn detail_min() -> Pixels {
        super::scale(px(640.))
    }

    pub fn summary_line() -> Pixels {
        super::scale(px(16.))
    }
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

pub mod council {
    use gpui_kit::{Pixels, px};

    pub fn header_min() -> Pixels {
        super::scale(px(44.))
    }

    pub fn title_max() -> Pixels {
        super::scale(px(200.))
    }

    pub fn sources_max() -> Pixels {
        super::scale(px(160.))
    }

    pub fn participant_name_min() -> Pixels {
        super::scale(px(64.))
    }

    pub fn participant_line() -> Pixels {
        super::scale(px(18.))
    }

    pub fn status_max() -> Pixels {
        super::scale(px(360.))
    }

    pub fn status_button() -> Pixels {
        super::scale(px(20.))
    }

    pub fn tokens_min() -> Pixels {
        super::scale(px(52.))
    }

    pub fn stats_toggle_min() -> Pixels {
        super::scale(px(112.))
    }
}

pub mod forge {
    use gpui_kit::{Pixels, px};

    pub const MR_FORM: Pixels = px(440.);

    pub fn bar() -> Pixels {
        super::scale(px(44.))
    }

    pub fn meta_row() -> Pixels {
        super::scale(px(20.))
    }

    pub fn author_max() -> Pixels {
        super::scale(px(140.))
    }

    pub fn fact_label() -> Pixels {
        super::scale(px(80.))
    }

    pub fn dur_min() -> Pixels {
        super::scale(px(48.))
    }

    pub fn sub_row() -> Pixels {
        super::scale(px(24.))
    }

    pub fn workflow_max() -> Pixels {
        super::scale(px(200.))
    }

    pub fn run_branch() -> Pixels {
        super::scale(px(160.))
    }

    pub fn run_var() -> Pixels {
        super::scale(px(120.))
    }

    pub fn mr_filter() -> Pixels {
        super::scale(px(148.))
    }

    pub fn mr_footer() -> Pixels {
        super::scale(px(24.))
    }

    pub fn cancel_min() -> Pixels {
        super::scale(px(124.))
    }

    pub fn projects_col() -> Pixels {
        super::scale(px(196.))
    }

    pub fn act_button() -> Pixels {
        super::scale(px(22.))
    }

    pub fn branch_max() -> Pixels {
        super::scale(px(160.))
    }

    pub fn branch_menu_max() -> Pixels {
        super::scale(px(220.))
    }

    pub fn run_project_max() -> Pixels {
        super::scale(px(160.))
    }
}

pub mod jira {
    use gpui_kit::{Pixels, px};

    /// Status accent strip width on board cards.
    pub const ACCENT_BAR: Pixels = px(3.);

    pub fn column_w() -> Pixels {
        super::scale(px(268.))
    }

    pub fn detail_w() -> Pixels {
        super::scale(px(420.))
    }

    pub fn filter_w() -> Pixels {
        super::scale(px(200.))
    }

    pub fn avatar() -> Pixels {
        super::scale(px(20.))
    }

    pub fn person_label() -> Pixels {
        super::scale(px(92.))
    }
}

pub mod usage {
    use gpui_kit::{Pixels, px};

    pub const CHART_H: Pixels = px(112.);
    pub const BAR_MIN_W: Pixels = px(4.);
    pub const BAR_MAX_W: Pixels = px(28.);
    pub const DOT: Pixels = px(8.);

    pub fn row() -> Pixels {
        super::scale(px(26.))
    }

    pub fn col_num() -> Pixels {
        super::scale(px(74.))
    }

    pub fn col_turns() -> Pixels {
        super::scale(px(54.))
    }

    pub fn col_time() -> Pixels {
        super::scale(px(68.))
    }

    pub fn col_cost() -> Pixels {
        super::scale(px(124.))
    }

    pub fn date_w() -> Pixels {
        super::scale(px(110.))
    }

    pub fn price_w() -> Pixels {
        super::scale(px(80.))
    }
}

pub mod history {
    use gpui_kit::{Pixels, px};

    pub const FILTER_MIN: Pixels = px(72.);
    pub const BRANCH_MIN: Pixels = px(120.);

    pub fn bar() -> Pixels {
        super::scale(px(34.))
    }

    pub fn refs_max() -> Pixels {
        super::scale(px(180.))
    }

    pub fn branch_max() -> Pixels {
        super::scale(px(240.))
    }

    pub fn status_min() -> Pixels {
        super::scale(px(96.))
    }
}

pub mod files {
    use gpui_kit::{Pixels, px};

    pub const RULE_INPUT_MIN: Pixels = px(120.);

    pub fn diff_count_min() -> Pixels {
        super::scale(px(80.))
    }

    pub fn rule_button_min() -> Pixels {
        super::scale(px(112.))
    }

    pub fn hidden_input_max() -> Pixels {
        super::scale(px(320.))
    }

    pub fn changes_inline_min() -> Pixels {
        super::scale(px(520.))
    }
}

pub mod repos {
    use gpui_kit::{Pixels, px};

    pub const STATUS_MAX_FRAC: f32 = 0.4;

    pub fn row() -> Pixels {
        super::scale(px(24.))
    }

    pub fn toolbar() -> Pixels {
        super::scale(px(34.))
    }

    pub fn author_max() -> Pixels {
        super::scale(px(120.))
    }

    pub fn latency_min() -> Pixels {
        super::scale(px(48.))
    }
}

pub mod status {
    use gpui_kit::{Pixels, px};

    pub fn op_max() -> Pixels {
        super::scale(px(320.))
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

pub mod search {
    use gpui_kit::{Pixels, px};

    pub const FIND_MAX_HEIGHT: Pixels = px(680.);
    pub const FIND_HEIGHT_FRAC: f32 = 0.85;

    pub fn palette_query() -> Pixels {
        super::scale(px(34.))
    }

    pub fn find_input() -> Pixels {
        super::scale(px(32.))
    }

    pub fn find_glob_w() -> Pixels {
        super::scale(px(280.))
    }

    pub fn find_scope_max() -> Pixels {
        super::scale(px(220.))
    }

    pub fn find_count_max() -> Pixels {
        super::scale(px(160.))
    }
}

pub mod processes {
    use gpui_kit::{Pixels, px};

    pub fn name_max() -> Pixels {
        super::scale(px(180.))
    }
}

pub mod remote {
    use gpui_kit::{Pixels, px};

    pub fn copy_min() -> Pixels {
        super::scale(px(68.))
    }

    pub fn copy_code_min() -> Pixels {
        super::scale(px(104.))
    }

    pub fn copy_key_min() -> Pixels {
        super::scale(px(84.))
    }

    pub fn why_min() -> Pixels {
        super::scale(px(58.))
    }
}

pub mod keymap {
    use gpui_kit::{Pixels, px};

    pub fn id_max() -> Pixels {
        super::scale(px(180.))
    }
}

pub mod settings {
    use gpui_kit::{Pixels, px};

    pub const CONTENT_MAX: Pixels = px(760.);
    pub const ROW_MIN_H: Pixels = px(36.);

    pub fn git_binary_input() -> Pixels {
        super::scale(px(280.))
    }

    pub fn auto_fetch_input() -> Pixels {
        super::scale(px(88.))
    }

    pub fn limit_input() -> Pixels {
        super::scale(px(72.))
    }

    pub fn cli_install_min() -> Pixels {
        super::scale(px(136.))
    }

    pub fn text_size_min() -> Pixels {
        super::scale(px(44.))
    }

    pub fn custom_path_min() -> Pixels {
        super::scale(px(120.))
    }

    pub fn custom_path_max() -> Pixels {
        super::scale(px(280.))
    }

    pub fn worktree_branch_input() -> Pixels {
        super::scale(px(320.))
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

pub mod chat {
    use gpui_kit::{Pixels, px};

    pub const INSET: Pixels = px(20.);
    pub const CONVERSATION: Pixels = px(820.);
    pub const PROSE: Pixels = px(760.);
    pub fn inline() -> Pixels {
        super::scale(px(420.))
    }

    pub fn week() -> Pixels {
        super::scale(px(500.))
    }

    pub fn five_hour() -> Pixels {
        super::scale(px(600.))
    }

    pub fn menu() -> Pixels {
        super::scale(px(280.))
    }
    pub fn option() -> Pixels {
        super::scale(px(32.))
    }

    pub fn control() -> Pixels {
        super::scale(px(28.))
    }

    pub fn status() -> Pixels {
        super::scale(px(24.))
    }

    pub fn model_max() -> Pixels {
        super::scale(px(200.))
    }

    pub fn end_item() -> Pixels {
        super::scale(px(84.))
    }

    pub fn send_min() -> Pixels {
        super::scale(px(84.))
    }

    pub fn ctx_min() -> Pixels {
        super::scale(px(40.))
    }

    pub fn bar_base() -> Pixels {
        super::scale(px(330.))
    }

    pub fn provider_min() -> Pixels {
        super::scale(px(110.))
    }

    pub fn effort_min() -> Pixels {
        super::scale(px(76.))
    }

    pub fn limit_week() -> Pixels {
        super::scale(px(110.))
    }

    pub fn limit_5h() -> Pixels {
        super::scale(px(94.))
    }

    pub fn limit_model() -> Pixels {
        super::scale(px(200.))
    }

    pub fn latest_min() -> Pixels {
        super::scale(px(120.))
    }

    pub const TRUST_ITEMS_MAX: Pixels = px(84.);

    pub fn ask_input_max() -> Pixels {
        super::scale(px(320.))
    }

    pub fn ask_chrome() -> Pixels {
        super::scale(px(190.))
    }

    pub fn page_tab_max() -> Pixels {
        super::scale(px(160.))
    }

    pub fn ask_action_min() -> Pixels {
        super::scale(px(108.))
    }

    pub fn ask_hint() -> Pixels {
        super::scale(px(18.))
    }

    pub fn tool_name_max() -> Pixels {
        super::scale(px(180.))
    }

    pub fn thought_label_min() -> Pixels {
        super::scale(px(68.))
    }

    pub fn state_min() -> Pixels {
        super::scale(px(48.))
    }

    pub fn age_min() -> Pixels {
        super::scale(px(28.))
    }

    pub fn mission_key() -> Pixels {
        super::scale(px(84.))
    }

    pub const PAD: Pixels = px(8.);
    pub const CONTROL_PAD: Pixels = px(8.);
    pub const GAP: Pixels = px(6.);
    pub const CHECK: Pixels = px(14.);
    pub const CHEVRON: Pixels = px(10.);
    pub const LINE: Pixels = px(1.);
}

pub mod radius {
    use gpui_kit::{Pixels, px};

    pub const PILL: Pixels = px(999.);
    pub const DIALOG: Pixels = px(20.);
    pub const PALETTE: Pixels = px(18.);
    pub const GLASS: Pixels = px(16.);
    pub const MENU: Pixels = px(12.);
    pub const PANEL: Pixels = px(12.);
    pub const FIELD: Pixels = px(12.);
    pub const WIDGET: Pixels = px(10.);
    pub const ITEM: Pixels = px(8.);
    pub const ICON_BUTTON: Pixels = px(8.);
    pub const SEGMENT: Pixels = px(7.);
    pub const KBD: Pixels = px(6.);
    pub const LETTER: Pixels = px(5.);
    pub const BADGE: Pixels = px(4.);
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
        super::scale(px(11.))
    }

    pub fn title() -> Pixels {
        super::scale(px(14.))
    }

    /// Change status letters.
    pub fn letter() -> Pixels {
        super::scale(px(10.))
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

fn hex(s: &str) -> Option<Hsla> {
    let h = s.strip_prefix('#')?;
    let n = u32::from_str_radix(h, 16).ok()?;
    let n = match h.len() {
        6 => (n << 8) | 0xff,
        8 => n,
        _ => return None,
    };
    Some(rgba(n).into())
}

fn color(m: &Map<String, Value>, key: &str) -> Result<Hsla, String> {
    let v = m.get(key).ok_or(format!("{key} is missing"))?;
    v.as_str()
        .and_then(hex)
        .ok_or(format!("{key}: {v} is not #rrggbb or #rrggbbaa"))
}

fn colors<const N: usize>(m: &Map<String, Value>, key: &str) -> Result<[Hsla; N], String> {
    let v = m
        .get(key)
        .and_then(Value::as_array)
        .ok_or(format!("{key} is not a list"))?;
    let all: Option<Vec<Hsla>> = v.iter().map(|c| c.as_str().and_then(hex)).collect();
    let all = all.ok_or(format!("{key}: a color is not #rrggbb or #rrggbbaa"))?;
    all.try_into()
        .map_err(|_| format!("{key} needs {N} colors"))
}

fn shadows(m: &Map<String, Value>, key: &str) -> Result<Vec<BoxShadow>, String> {
    let v = m
        .get(key)
        .and_then(Value::as_array)
        .ok_or(format!("{key} is not a list"))?;
    v.iter()
        .map(|s| {
            let n = |k: &str| s[k].as_f64().unwrap_or(0.) as f32;
            let color = s["color"].as_str().and_then(hex);
            let color = color.ok_or(format!(
                "{key}: a shadow's color is not #rrggbb or #rrggbbaa"
            ))?;
            let shadow = BoxShadow::new(px(n("x")), px(n("y")), color)
                .blur_radius(px(n("blur")))
                .spread_radius(px(n("spread")));
            Ok(if s["inset"].as_bool() == Some(true) {
                shadow.inset()
            } else {
                shadow
            })
        })
        .collect()
}

fn syntax(m: &Map<String, Value>) -> Result<Syntax, String> {
    let s = m
        .get("syntax")
        .and_then(Value::as_object)
        .ok_or("syntax is not an object")?;
    let c = |k| color(s, k).map_err(|e| format!("syntax.{e}"));
    Ok(Syntax {
        keyword: c("keyword")?,
        string: c("string")?,
        type_: c("type")?,
        function: c("function")?,
        number: c("number")?,
        comment: c("comment")?,
        constant: c("constant")?,
    })
}

/// A theme file's light and dark tokens over those of the theme it extends.
fn pair(v: &Value, bases: &BTreeMap<String, Value>) -> Result<(Theme, Theme), String> {
    // Existing custom themes keep Fleet as their base.
    let base = v["extends"].as_str().unwrap_or("Fleet");
    let base = bases
        .get(base)
        .ok_or(format!("extends {base}, which is not a bundled theme"))?;
    let side = |mode: &str| {
        let mut m = base[mode].as_object().cloned().unwrap_or_default();
        if let Some(own) = v[mode].as_object() {
            for (k, val) in own {
                if k == "syntax"
                    && let (Some(base_syn), Some(own_syn)) = (
                        m.get_mut("syntax").and_then(Value::as_object_mut),
                        val.as_object(),
                    )
                {
                    base_syn.extend(own_syn.clone());
                } else {
                    m.insert(k.clone(), val.clone());
                }
            }
        }
        parse(&m)
            .map(|t| t.derive(mode == "dark"))
            .map_err(|e| format!("{mode}.{e}"))
    };
    Ok((side("light")?, side("dark")?))
}

fn bundled_cache() -> &'static (Vec<String>, BTreeMap<String, Value>) {
    static CACHE: LazyLock<(Vec<String>, BTreeMap<String, Value>)> = LazyLock::new(|| {
        let mut names = Vec::with_capacity(BUNDLED.len());
        let mut by_name = BTreeMap::new();
        for raw in BUNDLED {
            if let Ok(v) = serde_json::from_str::<Value>(raw) {
                let name = v["name"].as_str().unwrap_or_default().to_string();
                if !name.is_empty() {
                    names.push(name.clone());
                }
                by_name.insert(name, v);
            }
        }
        (names, by_name)
    });
    &CACHE
}

fn bundled() -> &'static BTreeMap<String, Value> {
    &bundled_cache().1
}

fn bundled_names() -> &'static [String] {
    &bundled_cache().0
}

fn plugin_themes(plugins: &[Plugin]) -> impl Iterator<Item = (&str, PathBuf)> {
    plugins
        .iter()
        .filter(|p| p.state == PluginState::On)
        .flat_map(|p| {
            p.manifest
                .themes
                .iter()
                .map(|file| (p.hash.as_str(), p.dir.join(file)))
        })
}

/// When each user theme file last changed.
type Stamp = Vec<(PathBuf, Option<SystemTime>, u64)>;

fn stamp(dir: &Path) -> Stamp {
    let mut files: Stamp = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .map(|p| {
            let m = p.metadata().ok();
            let len = m.as_ref().map_or(0, |m| m.len());
            (p, m.and_then(|m| m.modified().ok()), len)
        })
        .collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

struct Loaded {
    light: Theme,
    dark: Theme,
    /// The UI and the mono family; None keeps the system's.
    font: Option<SharedString>,
    mono: Option<SharedString>,
    /// The user's file it came from.
    file: Option<PathBuf>,
}

type Found = Result<Loaded, String>;

/// Every theme's name, bundled ones first, and theme `name` with its file or why it can't be had.
/// `last` is the file it came from before: if that no longer parses, that is why.
fn find(
    user: &Stamp,
    name: &str,
    last: Option<&Path>,
    plugins: &[PathBuf],
) -> (Vec<String>, Found) {
    let bases = bundled();
    let mut names = bundled_names().to_vec();
    let mut found = bases.get(name).map(|v| (name.to_string(), v.clone(), None));
    let mut broken = None;
    let paths = plugins
        .iter()
        .map(|p| (p, false))
        .chain(user.iter().map(|(p, ..)| (p, true)));
    for (path, own_file) in paths {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        let file = if own_file {
            format!(
                "themes/{}",
                path.file_name().unwrap_or_default().to_string_lossy()
            )
        } else {
            path.display().to_string()
        };
        let parsed = std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|t| serde_json::from_str::<Value>(&t).map_err(|e| e.to_string()));
        match parsed {
            Ok(v) => {
                let own = v["name"].as_str().map_or(stem, String::from);
                if own == name && (own_file || found.is_none()) {
                    found = Some((file, v, Some(path.clone())));
                }
                if !names.contains(&own) {
                    names.push(own);
                }
            }
            Err(e) if stem == name || last == Some(path.as_path()) => {
                broken = Some(format!("{file}: {e}"))
            }
            Err(_) => {}
        }
    }
    let theme = match (broken, found) {
        (Some(e), _) => Err(e),
        (None, Some((file, v, path))) => pair(&v, bases)
            .map(|(light, dark)| {
                let font = |k: &str| v[k].as_str().map(|f| SharedString::from(f.to_string()));
                let (font, mono) = (font("font"), font("mono_font"));
                Loaded {
                    light,
                    dark,
                    font,
                    mono,
                    file: path,
                }
            })
            .map_err(|e| format!("{file}: {e}")),
        (None, None) => Err(format!("there is no theme named {name}")),
    };
    (names, theme)
}

fn load_bundled(name: &str) -> Option<Loaded> {
    let bases = bundled();
    let v = bases.get(name)?;
    let (light, dark) = pair(v, bases).ok()?;
    let font = |k: &str| v[k].as_str().map(|f| SharedString::from(f.to_string()));
    Some(Loaded {
        light,
        dark,
        font: font("font"),
        mono: font("mono_font"),
        file: None,
    })
}

static FALLBACK: LazyLock<(Arc<Theme>, Arc<Theme>)> = LazyLock::new(|| {
    let bases = bundled();
    let (l, d) = pair(&bases[DEFAULT], bases).expect("the bundled default theme parses");
    (Arc::new(l), Arc::new(d))
});

type Seen = (String, Stamp, Vec<(String, PathBuf)>);

struct Watch {
    dir: PathBuf,
    seen: Option<Seen>,
    last: Option<PathBuf>,
    plugins: Interest<Vec<Plugin>>,
    _task: Option<Task<()>>,
}

struct Active {
    name: String,
    names: Vec<String>,
    light: Arc<Theme>,
    dark: Arc<Theme>,
    /// Single preview slot; replacing or clearing drops the previous tokens.
    preview: Option<(Arc<Theme>, Arc<Theme>)>,
    font: SharedString,
    mono: SharedString,
    system: (SharedString, SharedString),
    error: Option<String>,
    text_save: Option<Task<()>>,
    watch: Option<Watch>,
}

impl Global for Active {}

/// Loads the chosen theme and reloads it when theme files, plugins, or selection change.
pub fn init(config_dir: &Path, cx: &mut App) {
    if cx.has_global::<Active>() {
        return;
    }
    let startup = cx
        .has_global::<StartupTextSize>()
        .then(|| cx.remove_global::<StartupTextSize>().0);
    TEXT_SIZE.set(if Settings::ready(cx) {
        Settings::get(cx).text_size()
    } else {
        startup.unwrap_or(DEFAULT_TEXT_SIZE)
    });
    cx.observe(&Settings::global(cx), |settings, cx| {
        let percent = settings.read(cx).text_size();
        if TEXT_SIZE.replace(percent) != percent {
            sync_kit(cx);
        }
    })
    .detach();
    if let Err(e) = cx
        .text_system()
        .add_fonts(FONTS.map(Cow::Borrowed).to_vec())
    {
        eprintln!("detached: the bundled fonts did not load: {e}");
    }
    let dir = config_dir.join("themes");
    let name = chosen(cx);
    let k = Kit::global(cx);
    let system = (k.font_family.clone(), k.mono_font_family.clone());
    let (light, dark, font, mono) = match load_bundled(&name) {
        Some(loaded) => (
            Arc::new(loaded.light),
            Arc::new(loaded.dark),
            loaded.font.unwrap_or_else(|| system.0.clone()),
            loaded.mono.unwrap_or_else(|| system.1.clone()),
        ),
        None => (
            Arc::clone(&FALLBACK.0),
            Arc::clone(&FALLBACK.1),
            system.0.clone(),
            system.1.clone(),
        ),
    };
    let plugins = Interest::new(
        kernel::plugins::list(cx, kernel::calls::Scope::local(String::new())),
        cx,
    );
    cx.observe(plugins.resource(), |_, cx| reload(cx)).detach();
    invalidate::on_activated_app(cx, reload).detach();
    invalidate::watch_dir(&dir, reload, cx);
    cx.set_global(Active {
        name,
        names: bundled_names().to_vec(),
        light,
        dark,
        preview: None,
        font,
        mono,
        system,
        error: None,
        text_save: None,
        watch: Some(Watch {
            dir,
            seen: None,
            last: None,
            plugins,
            _task: None,
        }),
    });
    sync_kit(cx);
    reload(cx);
}

/// Whether the initial user/plugin theme scan has completed.
pub fn ready(cx: &App) -> bool {
    cx.try_global::<Active>()
        .and_then(|a| a.watch.as_ref())
        .is_none_or(|w| w.seen.is_some())
}

fn plugin_list(plugins: &Interest<Vec<Plugin>>, cx: &App) -> Vec<(String, PathBuf)> {
    let list = plugins.read(cx).value.as_deref().unwrap_or_default();
    plugin_themes(list)
        .map(|(hash, path)| (hash.to_owned(), path))
        .collect()
}

fn reload(cx: &mut App) {
    let Some(w) = cx.try_global::<Active>().and_then(|a| a.watch.as_ref()) else {
        return;
    };
    let themes = plugin_list(&w.plugins, cx);
    let (dir, name, seen, last) = (w.dir.clone(), chosen(cx), w.seen.clone(), w.last.clone());
    let load = blocking::run(cx, move || {
        let now = (name.clone(), stamp(&dir), themes);
        if seen.as_ref() == Some(&now) {
            return None;
        }
        let files: Vec<_> = now.2.iter().map(|(_, path)| path.clone()).collect();
        let (names, found) = find(&now.1, &name, last.as_deref(), &files);
        Some((name, now, names, found))
    });
    let task = kernel::spawn(cx, async move |cx| {
        let Some((name, now, names, found)) = load.await else {
            return;
        };
        cx.update(|cx| {
            if !cx.has_global::<Active>() {
                return;
            }
            let a = cx.global_mut::<Active>();
            a.names = names;
            if let Some(w) = a.watch.as_mut() {
                w.seen = Some(now);
                if let Ok(f) = &found {
                    w.last = f.file.clone();
                }
            }
            apply(name, found, cx);
        });
    });
    if let Some(w) = cx.global_mut::<Active>().watch.as_mut() {
        w._task = Some(task);
    }
}

fn chosen(cx: &App) -> String {
    ui_state::get(KEY, cx).unwrap_or(DEFAULT.into())
}

/// Shows `found`, or keeps the last good theme and says why.
fn apply(name: String, found: Found, cx: &mut App) {
    match found {
        Ok(l) => {
            let a = cx.global_mut::<Active>();
            (a.light, a.dark) = (Arc::new(l.light), Arc::new(l.dark));
            a.font = l.font.unwrap_or(a.system.0.clone());
            a.mono = l.mono.unwrap_or(a.system.1.clone());
            a.name = name;
            a.error = None;
            sync_kit(cx);
            cx.refresh_windows();
        }
        Err(e) => {
            let text = format!("Theme {name} not loaded, keeping the last one: {e}");
            cx.global_mut::<Active>().error = Some(text.clone());
            Activity::global(cx).update(cx, |a, cx| a.say(text, true, cx));
        }
    }
}

/// Installs a live preview in the single preview slot, dropping any previous preview.
pub fn preview(light: Theme, dark: Theme, cx: &mut App) {
    if !cx.has_global::<Active>() {
        let system = cx
            .try_global::<Kit>()
            .map(|k| (k.font_family.clone(), k.mono_font_family.clone()))
            .unwrap_or_default();
        cx.set_global(Active {
            name: DEFAULT.into(),
            names: vec![DEFAULT.into()],
            light: Arc::clone(&FALLBACK.0),
            dark: Arc::clone(&FALLBACK.1),
            preview: None,
            font: system.0.clone(),
            mono: system.1.clone(),
            system,
            error: None,
            text_save: None,
            watch: None,
        });
    }
    cx.global_mut::<Active>().preview = Some((Arc::new(light), Arc::new(dark)));
    sync_kit(cx);
    cx.refresh_windows();
}

/// Drops the active preview and restores the selected theme.
pub fn clear_preview(cx: &mut App) {
    if !cx.has_global::<Active>() {
        return;
    }
    cx.global_mut::<Active>().preview = None;
    sync_kit(cx);
    cx.refresh_windows();
}

/// Makes the user's themes folder, with a copy of the default to edit when it has none.
pub fn seed(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    if stamp(dir).is_empty() {
        let mine = BUNDLED[0].replacen(
            &format!("\"name\": \"{DEFAULT}\""),
            &format!("\"name\": \"My theme\",\n  \"extends\": \"{DEFAULT}\""),
            1,
        );
        std::fs::write(dir.join("my-theme.json"), mine)?;
    }
    Ok(())
}

/// Every theme by name and the one in use.
pub fn names(cx: &App) -> (Vec<String>, String) {
    match cx.try_global::<Active>() {
        Some(a) => (a.names.clone(), a.name.clone()),
        None => (vec![DEFAULT.into()], DEFAULT.into()),
    }
}

/// Every theme that loads, by name, with its light and dark tokens.
pub fn previews(core: &detached_core::state::AppState) -> Vec<(String, Theme, Theme)> {
    let dir = core.config_dir.join("themes");
    let plugins = detached_core::plugins::list(core, None).unwrap_or_default();
    let paths: Vec<_> = plugin_themes(&plugins).map(|(_, path)| path).collect();
    let user = stamp(&dir);
    let (names, _) = find(&user, DEFAULT, None, &paths);
    let load = |n: String| {
        find(&user, &n, None, &paths)
            .1
            .ok()
            .map(|l| (n, l.light, l.dark))
    };
    names.into_iter().filter_map(load).collect()
}

/// Switches to theme `name` and reloads it.
pub fn choose(name: &str, cx: &mut App) {
    ui_state::set(KEY, name, cx);
    reload(cx);
}

/// Why the chosen theme did not load, if it did not.
pub fn error(cx: &App) -> Option<String> {
    cx.try_global::<Active>()?.error.clone()
}

impl Theme {
    /// The surfaces the shell paints: the authored panel, the window and bands stepped away from it.
    fn derive(mut self, dark: bool) -> Self {
        let (black, white) = (gpui_kit::black(), gpui_kit::white());
        // `a` moved `w` of the way to opaque `b`.
        let mix = |a: Hsla, b: Hsla, w: f32| a.blend(b.opacity(w));
        let g = black.blend(self.ground);
        let p = g.blend(self.panel);
        let (f, a, u) = (p.blend(self.fg), p.blend(self.accent), g.blend(self.popup));
        self.panel_bg = p;
        if dark {
            self.window_bg = mix(g, black, 0.8);
            self.header_bg = mix(p, f, 0.10);
            self.popover_bg = mix(mix(self.header_bg, u, 0.25), f, 0.04);
            self.segment_bg = f.opacity(0.12);
        } else {
            self.window_bg = mix(g, f, 0.03);
            self.header_bg = mix(p, self.window_bg, 0.7);
            self.popover_bg = mix(u, white, 0.5);
            self.segment_bg = self.popover_bg;
        }
        let (edge, user, code) = if dark {
            (0.25, 0.15, 0.65)
        } else {
            (0.37, 0.09, 0.68)
        };
        self.panel_edge = mix(self.panel_bg.blend(self.panel_line), f, edge);
        self.active_bg = p.blend(self.selected);
        self.tab_active = self.header_bg.blend(self.selected);
        self.tab_unfocused = self.header_bg.blend(self.selected_inactive);
        // Dark popovers start lighter than panels, leaving less contrast for status inks.
        self.popover_selected = self.popover_bg.blend(Hsla {
            a: self.selected.a.min(if dark { 0.07 } else { 1. }),
            ..self.selected
        });
        self.user_bg = mix(self.panel_bg, a, user);
        self.code_block_bg = mix(self.panel_bg.blend(self.code), self.window_bg, code);
        self
    }

    pub fn status(&self, s: Status) -> Hsla {
        match s {
            Status::Modified | Status::Renamed => self.modified,
            Status::Added => self.added,
            Status::Deleted => self.deleted,
            Status::Untracked => self.untracked,
            Status::Conflict => self.conflict,
        }
    }
}

/// Whether the kit's theme last synced to dark.
pub fn is_dark(cx: &App) -> bool {
    cx.try_global::<Kit>().is_some_and(|k| k.is_dark())
}

/// The tokens for the appearance the kit's theme last synced to.
pub fn theme(cx: &App) -> Arc<Theme> {
    let dark = is_dark(cx);
    let (light, night) = match cx.try_global::<Active>() {
        Some(a) => match &a.preview {
            Some((l, d)) => (l, d),
            None => (&a.light, &a.dark),
        },
        None => (&FALLBACK.0, &FALLBACK.1),
    };
    Arc::clone(if dark { night } else { light })
}

impl Theme {
    /// A log graph lane's color.
    pub fn lane(&self, color: u32) -> Hsla {
        self.lanes[color as usize % self.lanes.len()]
    }
}

/// The theme's monospace family, or the platform's, which the kit makes sure is installed.
pub fn mono(cx: &App) -> SharedString {
    Kit::global(cx).mono_font_family.clone()
}

/// The family the window's text is set in.
pub fn sans(cx: &App) -> SharedString {
    Kit::global(cx).font_family.clone()
}

/// Light, dark, or the window's appearance.
#[derive(Clone, Copy, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    System,
    Light,
    Dark,
}

pub fn mode(cx: &App) -> Mode {
    ui_state::get(MODE, cx).unwrap_or_default()
}

pub fn set_mode(mode: Mode, window: &mut Window, cx: &mut App) {
    ui_state::set(MODE, mode, cx);
    sync(window, cx);
}

/// Sets the kit's appearance from the mode and gives its widgets our colors and text size.
pub fn sync(window: &mut Window, cx: &mut App) {
    match mode(cx) {
        Mode::System => Kit::sync_system_appearance(Some(window), cx),
        Mode::Light => Kit::change(ThemeMode::Light, Some(window), cx),
        Mode::Dark => Kit::change(ThemeMode::Dark, Some(window), cx),
    }
    sync_kit(cx);
}

pub fn sync_headless(cx: &mut App) {
    match mode(cx) {
        Mode::System => {}
        Mode::Light => Kit::change(ThemeMode::Light, None, cx),
        Mode::Dark => Kit::change(ThemeMode::Dark, None, cx),
    }
    sync_kit(cx);
}

fn sync_kit(cx: &mut App) {
    if !cx.has_global::<Kit>() {
        return;
    }
    let t = theme(cx);
    let fonts = cx
        .try_global::<Active>()
        .map(|a| (a.font.clone(), a.mono.clone()));
    Kit::update(cx, |k| {
        if let Some((font, mono)) = fonts {
            (k.font_family, k.mono_font_family) = (font, mono);
        }
        k.font_size = text::body();
        k.mono_font_size = k.font_size;
        k.background = t.window_bg;
        k.foreground = t.fg;
        k.muted_foreground = t.muted;
        k.border = t.line;
        k.input = t.line;
        k.ring = t.selected_ring;
        k.selection = t.text_selection;
        k.accent = t.hover;
        k.accent_foreground = t.fg;
        k.popover = t.popover_bg;
        k.popover_foreground = t.fg;
        k.list_hover = t.hover;
        k.list_active = t.active_bg;
        k.primary = t.primary;
        k.primary_foreground = t.primary_fg;
        k.danger = t.error;
        k.warning = t.warning;
        k.success = t.success;
        let mut code = (*k.highlight_theme).clone();
        code.style.editor_foreground = Some(t.fg);
        code.style.editor_background = Some(t.code);
        code.style.editor_gutter_background = Some(t.code);
        code.style.editor_active_line = Some(t.line_highlight);
        let token = |c: Hsla| -> Option<ThemeStyle> {
            serde_json::from_value(serde_json::json!({ "color": c })).ok()
        };
        let s = t.syntax;
        let syn = &mut code.style.syntax;
        syn.keyword = token(s.keyword);
        syn.preproc = token(s.keyword);
        syn.tag = token(s.keyword);
        syn.string = token(s.string);
        syn.string_escape = token(s.constant);
        syn.string_regex = token(s.string);
        syn.string_special = token(s.string);
        syn.string_special_symbol = token(s.constant);
        syn.type_ = token(s.type_);
        syn.constructor = token(s.type_);
        syn.enum_ = token(s.type_);
        syn.function = token(s.function);
        syn.number = token(s.number);
        syn.boolean = token(s.constant);
        syn.constant = token(s.constant);
        syn.attribute = token(s.constant);
        syn.comment = token(s.comment);
        syn.comment_doc = token(s.comment);
        syn.variable = token(t.fg);
        syn.property = token(t.fg);
        syn.operator = token(t.muted);
        syn.punctuation = token(t.muted);
        syn.punctuation_bracket = token(t.muted);
        syn.punctuation_delimiter = token(t.muted);
        k.highlight_theme = Arc::new(code);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundled_themes_are_complete_on_their_own() {
        for (name, v) in bundled() {
            for mode in ["light", "dark"] {
                let m = v[mode].as_object().unwrap();
                parse(m).unwrap_or_else(|e| panic!("{name} {mode}: {e}"));
            }
        }
        assert_eq!(bundled().len(), BUNDLED.len());
    }

    #[test]
    fn a_bad_token_says_which_and_why() {
        let v: Value = serde_json::from_str(r##"{"dark": {"fg": "red"}}"##).unwrap();
        let e = pair(&v, bundled()).err().unwrap();
        assert_eq!(e, r#"dark.fg: "red" is not #rrggbb or #rrggbbaa"#);
        let v: Value = serde_json::from_str(r#"{"extends": "Nope"}"#).unwrap();
        assert!(pair(&v, bundled()).is_err());
    }

    #[test]
    fn a_theme_extends_any_bundled_one() {
        for name in bundled().keys() {
            let v = serde_json::json!({"extends": name, "dark": {"accent": "#ff0000"}});
            let (light, dark) = pair(&v, bundled()).unwrap();
            let (base, _) = pair(&bundled()[name.as_str()], bundled()).unwrap();
            assert_eq!(light.accent, base.accent, "{name}");
            assert_eq!(dark.accent, hex("#ff0000").unwrap(), "{name}");
        }
    }

    #[test]
    fn a_theme_extends_a_single_syntax_token() {
        let v = serde_json::json!({
            "extends": "Stillness",
            "dark": {"syntax": {"keyword": "#ff0000"}}
        });
        let (light, dark) = pair(&v, bundled()).unwrap();
        let (base_l, base_d) = pair(&bundled()["Stillness"], bundled()).unwrap();
        assert_eq!(light.syntax, base_l.syntax);
        assert_eq!(dark.syntax.keyword, hex("#ff0000").unwrap());
        assert_eq!(dark.syntax.string, base_d.syntax.string);
    }

    /// WCAG's contrast ratio of two opaque colors.
    fn contrast(a: Hsla, b: Hsla) -> f32 {
        let lum = |c: Hsla| {
            let c = gpui_kit::Rgba::from(c);
            let f = |v: f32| match v <= 0.04045 {
                true => v / 12.92,
                false => ((v + 0.055) / 1.055).powf(2.4),
            };
            0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b)
        };
        let (a, b) = (lum(a), lum(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    fn hex_of(c: Hsla) -> String {
        let c = gpui_kit::Rgba::from(c);
        let b = |v: f32| (v * 255.).round() as u8;
        format!("#{:02x}{:02x}{:02x}", b(c.r), b(c.g), b(c.b))
    }

    #[test]
    fn the_surfaces_step_apart_from_the_authored_colors() {
        let (light, dark) = pair(&bundled()["Indigo"], bundled()).unwrap();
        let surfaces = |t: &Theme| {
            [
                t.window_bg,
                t.panel_bg,
                t.header_bg,
                t.popover_bg,
                t.popover_selected,
                t.panel_edge,
                t.active_bg,
                t.user_bg,
                t.code_block_bg,
            ]
            .map(hex_of)
        };
        assert_eq!(
            surfaces(&light),
            [
                "#dddee6", "#ffffff", "#e7e8ed", "#ffffff", "#e4e3f8", "#80828d", "#e4e3f8",
                "#eeedfa", "#e8e9ee",
            ]
        );
        assert_eq!(
            surfaces(&dark),
            [
                "#0a0a0d", "#18181f", "#2e2e35", "#33333b", "#323340", "#62626f", "#202752",
                "#2b2c40", "#0f0f13",
            ]
        );
        let (sl, sd) = pair(&bundled()[DEFAULT], bundled()).unwrap();
        for t in [&sl, &sd] {
            assert_ne!(t.card, t.panel_bg);
            assert_ne!(t.card_hover, t.card);
            assert_ne!(t.card_inset, t.card);
        }
    }

    #[test]
    fn the_focused_tab_outline_contrasts_with_the_tab_and_strip() {
        let (light, dark) = pair(&bundled()[DEFAULT], bundled()).unwrap();
        for (mode, t) in [("light", light), ("dark", dark)] {
            for bg in [t.tab_active, t.panel_bg] {
                let ratio = contrast(t.selected_ring, bg);
                assert!(ratio >= 3., "{mode} focused tab outline is {ratio:.2}:1");
            }
        }
    }

    #[test]
    fn text_keeps_4_5_to_1_on_every_ground_it_sits_on() {
        let black: Hsla = rgba(0x000000ff).into();
        for (name, v) in bundled() {
            let (light, dark) = pair(v, bundled()).unwrap();
            for (mode, t) in [("light", light), ("dark", dark)] {
                let ground = black.blend(t.ground);
                let pb = t.panel_bg;
                let text_grounds = [
                    ("window_bg", t.window_bg),
                    ("ground", ground),
                    ("segment track", t.header_bg.blend(t.hover)),
                    ("user_bg", t.user_bg),
                    ("code_block_bg", t.code_block_bg),
                ];
                let ink_grounds = [
                    ("popup", ground.blend(t.popup)),
                    ("popover_bg", t.popover_bg),
                    ("popover_selected", t.popover_selected),
                    ("menu hover", t.popover_bg.blend(t.hover)),
                    ("panel_bg", pb),
                    ("header_bg", t.header_bg),
                    ("code", pb.blend(t.code)),
                    ("card", pb.blend(t.card)),
                    ("card_hover", pb.blend(t.card_hover)),
                    ("card_inset", pb.blend(t.card_inset)),
                    ("input", pb.blend(t.input)),
                    ("active_bg", t.active_bg),
                    ("selected_inactive", pb.blend(t.selected_inactive)),
                ];
                let mut pairs = vec![
                    ("primary_fg", t.primary_fg, "primary", t.primary),
                    ("accent_fg", t.accent_fg, "accent", t.accent),
                    ("fg", t.fg, "active tab", t.tab_active),
                    ("fg", t.fg, "unfocused or hovered tab", t.tab_unfocused),
                    (
                        "fg",
                        t.fg,
                        "segment",
                        t.header_bg.blend(t.hover).blend(t.segment_bg),
                    ),
                ];
                for (g, bg) in text_grounds.into_iter().chain(ink_grounds) {
                    pairs.push(("fg", t.fg, g, bg));
                    pairs.push(("muted", t.muted, g, bg));
                }
                let colored = [
                    ("accent", t.accent),
                    ("hit", t.hit),
                    ("error", t.error),
                    ("warning", t.warning),
                    ("success", t.success),
                    ("wait", t.wait),
                    ("ready", t.ready),
                    ("fail", t.fail),
                    ("added", t.added),
                    ("modified", t.modified),
                    ("deleted", t.deleted),
                    ("conflict", t.conflict),
                    ("untracked", t.untracked),
                ];
                for (k, c) in colored {
                    for (g, bg) in ink_grounds {
                        pairs.push((k, c, g, bg));
                    }
                }
                for (k, c, g, bg) in pairs {
                    let r = contrast(c, bg);
                    assert!(r >= 4.5, "{name} {mode}: {k} on {g} is {r:.2}:1");
                }
            }
        }
    }

    #[gpui_kit::test]
    fn preview_and_reload_drop_previous_tokens_and_sync_syntax(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let bases = bundled();
        let make = |kw: &str| {
            let v = serde_json::json!({
                "extends": "Stillness",
                "light": {"syntax": {"keyword": kw}},
                "dark": {"syntax": {"keyword": kw}},
            });
            pair(&v, bases).unwrap()
        };
        let (l1, d1) = make("#112233");
        let (l2, d2) = make("#445566");
        let (l3, d3) = make("#778899");
        let (l4, d4) = make("#aabbcc");

        let w1 = cx.update(|cx| {
            preview(l1, d1, cx);
            let cur = theme(cx);
            let kw = Kit::global(cx)
                .highlight_theme
                .style
                .syntax
                .style("keyword")
                .and_then(|s| s.color)
                .unwrap();
            assert_eq!(hex_of(kw), "#112233");
            Arc::downgrade(&cur)
        });
        assert!(w1.upgrade().is_some());

        let w2 = cx.update(|cx| {
            preview(l2, d2, cx);
            let cur = theme(cx);
            let kw = Kit::global(cx)
                .highlight_theme
                .style
                .syntax
                .style("keyword")
                .and_then(|s| s.color)
                .unwrap();
            assert_eq!(hex_of(kw), "#445566");
            Arc::downgrade(&cur)
        });
        assert!(w1.upgrade().is_none(), "replaced preview must not leak");
        assert!(w2.upgrade().is_some());

        cx.update(clear_preview);
        assert!(w2.upgrade().is_none(), "cleared preview must not leak");

        let w3 = cx.update(|cx| {
            let loaded = Loaded {
                light: l3,
                dark: d3,
                font: None,
                mono: None,
                file: None,
            };
            apply("One".into(), Ok(loaded), cx);
            Arc::downgrade(&theme(cx))
        });
        assert!(w3.upgrade().is_some());

        cx.update(|cx| {
            let loaded = Loaded {
                light: l4,
                dark: d4,
                font: None,
                mono: None,
                file: None,
            };
            apply("Two".into(), Ok(loaded), cx);
        });
        assert!(w3.upgrade().is_none(), "reloaded theme must not leak");
    }

    #[test]
    fn repos_dense_metrics_fit_within_toolbar() {
        assert_eq!(repos::row(), px(24.));
        assert_eq!(repos::toolbar(), px(34.));
        assert!(repos::row() < repos::toolbar());
    }

    #[gpui_kit::test]
    fn bundled_themes_are_cached_and_nerd_font_loads_lazily(cx: &mut gpui_kit::TestAppContext) {
        assert!(std::ptr::eq(bundled(), bundled()));
        assert_eq!(bundled_names().len(), BUNDLED.len());
        assert!(!FONTS.contains(&NERD_FONT));
        assert!(!cx.read(|cx| cx.has_global::<NerdFontLoaded>()));
        cx.update(ensure_nerd_font);
        assert!(cx.read(|cx| cx.has_global::<NerdFontLoaded>()));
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
