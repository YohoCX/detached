//! What a Council is at, for a mission's state.

use kernel::council::live;

pub(crate) fn council_paused(c: &live::Council) -> bool {
    c.paused_for_owner() && c.phase == live::Phase::Running && c.state.ended.is_none()
}

pub(crate) fn council_active(c: &live::Council) -> bool {
    matches!(
        c.phase,
        live::Phase::Preparing | live::Phase::Running | live::Phase::Ending
    ) && !council_paused(c)
        && c.state.ended.is_none()
}

pub(crate) fn council_progress(c: &live::Council) -> (usize, usize) {
    match c.state.stage {
        Some(stage) => super::live::stage_counts(c, stage),
        None => (0, c.seats.len()),
    }
}
