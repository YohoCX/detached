//! Merging and caching usage reports across machines.

use std::collections::HashMap;

use detached_core::usage::{
    Period, Pricing, Report, load_remote_report, merge_reports, save_remote_report,
};
use gpui_kit::SharedString;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::usage) enum MachineNote {
    Counting {
        name: SharedString,
        saved_at_ms: Option<i64>,
    },
    AsOf {
        name: SharedString,
        saved_at_ms: i64,
    },
    Missing {
        name: SharedString,
        why: Option<String>,
    },
}

/// What a machine answered: its report, or whether it is away and why. None until then.
pub(super) type Slot = Option<Result<Report, (bool, String)>>;

pub(super) type RawSlot = (usize, Option<String>, SharedString, Slot);
pub(super) type Combined = (
    Report,
    Vec<MachineNote>,
    HashMap<String, usize>,
    HashMap<String, usize>,
);

pub(super) fn combine_reports(
    core: &detached_core::state::AppState,
    period: Period,
    raw: Vec<RawSlot>,
    arrived: usize,
    prices: &Pricing,
) -> Result<Option<Combined>, String> {
    let now_ms = detached_core::os::now_ms() as i64;
    let mut reports = Vec::new();
    let mut notes = Vec::new();
    let mut session_idx = HashMap::new();
    let mut mission_idx = HashMap::new();
    let mut first_err = None;
    let mut any_pending = false;
    for (idx, host_id, name, slot) in raw {
        let rep = match slot {
            None => {
                any_pending = true;
                let cached = host_id
                    .as_deref()
                    .and_then(|id| load_remote_report(core, id, period, now_ms));
                notes.push(MachineNote::Counting {
                    name,
                    saved_at_ms: cached.as_ref().map(|c| c.saved_at_ms),
                });
                cached.map(|c| c.report)
            }
            Some(Ok(report)) => {
                if idx == arrived
                    && let Some(id) = &host_id
                {
                    let _ = save_remote_report(core, id, period, &report, now_ms);
                }
                Some(report)
            }
            Some(Err((away, err))) => {
                let cached = host_id
                    .as_deref()
                    .and_then(|id| load_remote_report(core, id, period, now_ms));
                match cached {
                    Some(cached) => {
                        notes.push(MachineNote::AsOf {
                            name,
                            saved_at_ms: cached.saved_at_ms,
                        });
                        Some(cached.report)
                    }
                    None => {
                        notes.push(MachineNote::Missing {
                            name,
                            why: (!away).then(|| err.clone()),
                        });
                        first_err.get_or_insert(err);
                        None
                    }
                }
            }
        };
        if let Some(report) = rep {
            for s in &report.by_session {
                session_idx.entry(s.id.clone()).or_insert(idx);
            }
            for m in &report.by_mission {
                if !m.key.is_empty() {
                    mission_idx.entry(m.key.clone()).or_insert(idx);
                }
            }
            reports.push(report);
        }
    }
    if reports.is_empty() {
        if any_pending {
            return Ok(None);
        }
        if let Some(err) = first_err {
            return Err(err);
        }
    }
    let report = merge_reports(&reports, prices);
    Ok(Some((report, notes, session_idx, mission_idx)))
}
