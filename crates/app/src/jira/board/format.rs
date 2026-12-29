//! Pure board helpers: status-to-column matching, transition matching, counts, initials and dates.

use detached_core::tracker::{
    BoardColumn, Issue, Sprint, StatusCategory, TrackerSource, Transition,
};
use detached_core::utc::month_day;
use kernel::calls::ScopeId;

pub(in super::super) const VIEW_STATE_KEY: &str = "jira.view";

/// Where the board picked in this workspace is kept, and where earlier versions had one for all.
pub(super) fn board_state_keys(scope: &ScopeId, source: Option<&TrackerSource>) -> [String; 2] {
    let suffix = source.map_or_else(|| "default".into(), TrackerSource::storage_key);
    let old = format!("jira.board.{suffix}");
    [scope.ui_key("jira.board", &[&suffix]), old]
}

/// Where the tracker picked in this workspace is kept.
pub(in super::super) fn source_state_key(scope: &ScopeId) -> String {
    scope.ui_key("jira.source", &[])
}

pub(super) fn column_for_issue(columns: &[BoardColumn], issue: &Issue) -> Option<usize> {
    if !issue.status_id.is_empty()
        && let Some(ix) = columns
            .iter()
            .position(|c| c.statuses.iter().any(|s| s == &issue.status_id))
    {
        return Some(ix);
    }
    if let Some(ix) = columns.iter().position(|c| {
        c.statuses
            .iter()
            .any(|s| s.eq_ignore_ascii_case(&issue.status))
    }) {
        return Some(ix);
    }
    if let Some(ix) = columns.iter().position(|c| {
        c.category.is_some_and(|cat| {
            cat == issue.status_category
                || (cat == StatusCategory::Todo && issue.status_category == StatusCategory::Unknown)
        })
    }) {
        return Some(ix);
    }
    columns
        .iter()
        .position(|c| c.name.eq_ignore_ascii_case(&issue.status))
}

pub(super) fn matching_transitions<'a>(
    col: &BoardColumn,
    transitions: &'a [Transition],
) -> Vec<&'a Transition> {
    if !col.statuses.is_empty() {
        transitions
            .iter()
            .filter(|t| {
                (!t.to_status_id.is_empty() && col.statuses.iter().any(|id| id == &t.to_status_id))
                    || col.statuses.iter().any(|s| {
                        s.eq_ignore_ascii_case(&t.to_status) || s.eq_ignore_ascii_case(&t.name)
                    })
            })
            .collect()
    } else if let Some(cat) = col.category {
        transitions
            .iter()
            .filter(|t| t.to_category == cat)
            .collect()
    } else {
        Vec::new()
    }
}

pub(super) fn format_column_count(
    shown: usize,
    total: usize,
    min: Option<u32>,
    max: Option<u32>,
) -> String {
    let count = if shown == total {
        total.to_string()
    } else {
        format!("{shown}/{total}")
    };
    match (min, max) {
        (None, None) => count,
        (None, Some(max)) if shown == total => format!("{total} / {max}"),
        (None, Some(max)) => format!("{count} · max {max}"),
        (Some(min), Some(max)) => format!("{count} · {min}–{max}"),
        (Some(min), None) => format!("{count} · min {min}"),
    }
}

pub(in super::super) fn initials(name: &str) -> String {
    let parts: Vec<&str> = name.split_whitespace().collect();
    match parts.as_slice() {
        [] => "?".into(),
        [one] => one.chars().take(2).collect::<String>().to_uppercase(),
        [first, .., last] => {
            let mut s = String::new();
            if let Some(c) = first.chars().next() {
                s.push(c);
            }
            if let Some(c) = last.chars().next() {
                s.push(c);
            }
            s.to_uppercase()
        }
    }
}

pub(super) fn format_sprint_header(sprint: &Sprint) -> String {
    match (
        sprint.start_date.as_deref().and_then(month_day),
        sprint.end_date.as_deref().and_then(month_day),
    ) {
        (Some(start), Some(end)) => format!("{} · {start} – {end}", sprint.name),
        (Some(start), None) => format!("{} · {start}", sprint.name),
        _ => sprint.name.clone(),
    }
}
