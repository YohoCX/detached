// Moved from gpui-component 0.9.0, `diff/state.rs` (Apache-2.0, see `LICENSE-gpui-component.txt`).
//! The lines of a file in the order they are drawn.

use super::{
    File, Mode, Side,
    file::{Hunk, Pair},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Row {
    /// How many lines the patch left out here.
    Hidden(usize),
    Code(Pair),
}

pub(super) fn rows(file: &File, mode: Mode) -> Vec<Row> {
    let mut rows = Vec::with_capacity(file.0.pairs.len());
    for Hunk { pairs, hidden } in &file.0.hunks {
        if *hidden > 0 {
            rows.push(Row::Hidden(*hidden));
        }
        for run in file.0.pairs[pairs.clone()].chunk_by(|a, b| a.changed && b.changed) {
            if mode == Mode::Split || !run[0].changed {
                rows.extend(run.iter().copied().map(Row::Code));
                continue;
            }
            let old = run.iter().filter(|pair| pair.old.is_some());
            rows.extend(old.map(|&pair| Row::Code(Pair { new: None, ..pair })));
            let new = run.iter().filter(|pair| pair.new.is_some());
            rows.extend(new.map(|&pair| Row::Code(Pair { old: None, ..pair })));
        }
    }
    rows
}

/// The row of each line of each side.
pub(super) fn places(file: &File, rows: &[Row]) -> [Vec<usize>; 2] {
    let mut places = [Side::Old, Side::New].map(|side| vec![0; file.side(side).lines.len()]);
    for (row, pair) in rows.iter().enumerate().filter_map(|(ix, row)| match row {
        Row::Code(pair) => Some((ix, pair)),
        Row::Hidden(_) => None,
    }) {
        for side in [Side::Old, Side::New] {
            if let Some(line) = pair.on(side) {
                places[side as usize][line] = row;
            }
        }
    }
    places
}
