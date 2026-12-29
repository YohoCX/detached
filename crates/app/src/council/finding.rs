//! The row of a finding, the same wherever findings are listed.

use detached_core::council::record::{Ending, Of, State};
use detached_core::council::track::{Fate, Thread};
use detached_core::council::{Counts, Run};
use detached_core::said::Warning;
use gpui_kit::{ElementId, SharedString};
use kernel::council::Rounds;
use kit::Tone;
use kit::basis::tiny;
use kit::patterns::{ListRow, list_row};

/// What a person calls the task: a question by its own words.
pub(super) fn name_of(rounds: &Rounds, task: &str) -> String {
    let mut of = rounds.records.iter().filter(|((t, _), _)| t == task);
    match of.find_map(|(_, s)| Some(&s.started.as_ref()?.subject.of)) {
        Some(Of::Question { text }) => text.split_whitespace().collect::<Vec<_>>().join(" "),
        _ => task.into(),
    }
}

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

/// How a round came out, None while it is `live`; one that has no record says how many of its
/// participants reported.
pub(super) fn ending(run: &Run, record: Option<&State>, live: bool) -> Option<Ending> {
    let ended = record.map_or_else(|| reported(run), State::ending);
    ended.or((!live).then_some(Ending::Interrupted))
}

fn reported(run: &Run) -> Option<Ending> {
    let failed = run.participants.iter().filter(|p| p.degraded).count();
    Some(match failed {
        0 => Ending::Done,
        n if n == run.participants.len() => Ending::Failed,
        _ => Ending::Incomplete,
    })
}

/// How a round that is over came out, in a word.
pub(super) fn ended(ending: Ending) -> (&'static str, Tone) {
    let tone = match ending {
        Ending::Done | Ending::Ship => Tone::Good,
        Ending::Block | Ending::Failed => Tone::Bad,
        Ending::Incomplete | Ending::Interrupted => Tone::Waits,
        Ending::Cancelled => Tone::Dim,
    };
    (ending.word(), tone)
}

/// What a round found, after how it ended when that says more.
pub(super) fn result(counts: Counts, ending: Option<Ending>) -> String {
    let word = ending.filter(|e| cut(*e)).map(|e| e.word().to_lowercase());
    let said: Vec<_> = word.into_iter().chain(found(counts, ending)).collect();
    said.join(", ")
}

/// The same with the word of a gate, which has its own way to end.
pub(crate) fn told(run: &Run, ending: Option<Ending>) -> String {
    let word = ending.filter(|e| matches!(e, Ending::Ship | Ending::Block));
    let word = word.map(|e| e.word().to_owned());
    let found = result(run.counts(), ending);
    word.into_iter()
        .chain([found])
        .collect::<Vec<_>>()
        .join(", ")
}

/// Whether an agent of the round failed or it has a warning.
pub(super) fn troubled(run: &Run) -> bool {
    let warns = |w: &Warning| !matches!(w, Warning::Note(_));
    run.participants.iter().any(|p| p.degraded) || run.warnings.iter().any(warns)
}

/// Whether a round did not come to its whole end.
fn cut(ending: Ending) -> bool {
    !matches!(ending, Ending::Done | Ending::Ship | Ending::Block)
}

/// "1 critical, 3 major", or that there is nothing; None for nothing in a round that was cut short.
pub(super) fn found(counts: Counts, ending: Option<Ending>) -> Option<String> {
    let all = [
        (counts.critical, "critical"),
        (counts.major, "major"),
        (counts.minor, "minor"),
    ];
    let all = all.iter().filter(|(n, _)| *n > 0);
    let all: Vec<_> = all.map(|(n, word)| format!("{n} {word}")).collect();
    match ending {
        _ if !all.is_empty() => Some(all.join(", ")),
        None => Some("nothing found yet".into()),
        Some(ending) => (!cut(ending)).then(|| "nothing found".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_finished_round_found_nothing() {
        let none = Counts::default();
        assert_eq!(result(none, None), "nothing found yet");
        assert_eq!(result(none, Some(Ending::Done)), "nothing found");
        assert_eq!(result(none, Some(Ending::Failed)), "failed");
        let one = Counts { major: 1, ..none };
        assert_eq!(result(one, Some(Ending::Failed)), "failed, 1 major");
    }

    #[test]
    fn a_round_nobody_runs_any_more_was_interrupted() {
        let (run, left) = (Run::default(), State::default());
        assert_eq!(ending(&run, Some(&left), true), None);
        let gone = ending(&run, Some(&left), false);
        assert_eq!(gone, Some(Ending::Interrupted));
        assert_eq!(ending(&run, None, false), Some(Ending::Done));
    }
}
