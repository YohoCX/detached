use super::scale;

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

    pub fn tree_row() -> Pixels {
        super::scale(px(26.))
    }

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

pub mod which_key {
    use gpui_kit::{Pixels, px};

    pub fn row() -> Pixels {
        super::scale(px(26.))
    }

    pub fn column() -> Pixels {
        super::scale(px(188.))
    }
}

pub mod settings {
    use gpui_kit::{Pixels, px};

    pub const CONTENT_MAX: Pixels = px(760.);
    pub const CLOSE_INSET: Pixels = px(14.);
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

pub mod chat {
    use gpui_kit::{Pixels, px};

    pub const INSET: Pixels = px(20.);
    pub const CONVERSATION: Pixels = px(736.);
    pub const PROSE: Pixels = px(736.);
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

    /// The room a box keeps for its Copy button.
    pub fn copy_room() -> Pixels {
        super::scale(px(84.))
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

pub mod terminal {
    use gpui_kit::{Pixels, px};

    pub fn find_width() -> Pixels {
        super::scale(px(352.))
    }
}
