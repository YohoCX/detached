//! The row of a finding, the same wherever findings are listed.

use detached_core::council::Counts;
use detached_core::council::track::{Fate, Thread};
use gpui_kit::{ElementId, SharedString};
use kit::Tone;
use kit::basis::tiny;
use kit::patterns::{ListRow, list_row};

/// From the worst on.
pub(super) const SEVERITIES: [&str; 3] = ["critical", "major", "minor"];

pub(super) fn tone(severity: &str) -> Tone {
    match severity {
        "critical" => Tone::Bad,
        "major" => Tone::Waits,
        _ => Tone::Dim,
    }
}

/// The title, and how bad it is at the end.
pub(super) fn row(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    severity: &str,
) -> ListRow {
    list_row(id, title)
        .lines(2)
        .trailing(tiny(severity.to_owned()).tone(tone(severity)))
}

/// A finding nobody closed yet; none for one that was.
pub(crate) fn open_row(id: impl Into<ElementId>, thread: &Thread) -> Option<ListRow> {
    let row = row(
        id,
        thread.title.clone(),
        SEVERITIES[thread.severity as usize],
    );
    match thread.fate {
        Fate::Open => Some(row),
        Fate::FixReady => Some(row.facts(tiny("fix ready").tone(Tone::Good))),
        _ => None,
    }
}

/// "1 critical, 3 major", or that there is nothing.
pub(super) fn counted(counts: Counts) -> String {
    let all = [
        (counts.critical, "critical"),
        (counts.major, "major"),
        (counts.minor, "minor"),
    ];
    let all = all.iter().filter(|(n, _)| *n > 0);
    let all: Vec<_> = all.map(|(n, word)| format!("{n} {word}")).collect();
    match all.is_empty() {
        true => "nothing found".into(),
        false => all.join(", "),
    }
}
