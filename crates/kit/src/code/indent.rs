//! How far a text indents its lines.

use gpui_kit::base::input::{Rope, TabSize};
use ropey::LineType;

/// Enough lines to know by.
const LINES: usize = 1000;
const WIDEST: usize = 8;

/// The step most lines of `text` go in by, four spaces if none does.
pub(super) fn indent(text: &Rope) -> TabSize {
    let mut steps = [0; WIDEST + 1];
    let mut last = 0;
    for line in text.lines(LineType::LF).take(LINES) {
        let line = line.to_string();
        let code = line.trim_start_matches(' ');
        if code.starts_with('\t') {
            return TabSize {
                tab_size: 4,
                hard_tabs: true,
            };
        }
        if code.trim().is_empty() {
            continue;
        }
        let lead = line.len() - code.len();
        if (last + 2..=last + WIDEST).contains(&lead) {
            steps[lead - last] += 1;
        }
        last = lead;
    }
    let most = (2..=WIDEST).rev().max_by_key(|step| steps[*step]);
    TabSize {
        tab_size: most.filter(|step| steps[*step] > 0).unwrap_or(4),
        hard_tabs: false,
    }
}
