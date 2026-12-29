//! The row of a finding, the same wherever findings are listed.

use detached_core::council::record::{Ending, Of, State};
use detached_core::council::track::{Fate, Thread, Track};
use detached_core::council::{Counts, Run};
use detached_core::said::Warning;
use gpui_kit::{ElementId, SharedString};
use kernel::council::{Rounds, live};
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
pub(super) fn result(counts: Counts, record: Option<&State>, ending: Option<Ending>) -> String {
    let word = ending.filter(|e| cut(*e)).map(|e| e.word().to_lowercase());
    let said: Vec<_> = word
        .into_iter()
        .chain(found(counts, record, ending))
        .collect();
    said.join(", ")
}

/// The same with the word of a gate, which has its own way to end.
pub(crate) fn told(run: &Run, record: Option<&State>, ending: Option<Ending>) -> String {
    let word = ending.filter(|e| matches!(e, Ending::Ship | Ending::Block));
    let word = word.map(|e| e.word().to_owned());
    let found = result(run.counts(), record, ending);
    word.into_iter()
        .chain([found])
        .collect::<Vec<_>>()
        .join(", ")
}

/// Whether a live round is paused.
pub(super) fn paused(live: &live::Council) -> bool {
    live.phase == live::Phase::Running && live.state.paused.is_some()
}

/// How a round stands, in a word and a tone.
pub(crate) fn stands(
    run: &Run,
    record: Option<&State>,
    track: Option<&Track>,
    ending: Option<Ending>,
    paused: bool,
) -> (&'static str, Tone) {
    let seeks = record.is_none_or(State::seeks_findings);
    let open = open_major(run, track);
    match ending {
        None if paused => ("Paused", Tone::Waits),
        None => ("Running", Tone::Runs),
        Some(Ending::Done | Ending::Incomplete) if troubled(run) => {
            ("An agent failed or gave a warning", Tone::Waits)
        }
        Some(Ending::Done | Ending::Incomplete) if seeks && open > 0 => {
            ("Critical or major findings", Tone::Bad)
        }
        Some(Ending::Done) if !seeks => ("Done", Tone::Good),
        Some(Ending::Done) => ("No critical or major findings", Tone::Good),
        Some(ending) => ended(ending),
    }
}

fn open_major(run: &Run, track: Option<&Track>) -> usize {
    match track {
        Some(track) => run
            .findings
            .iter()
            .filter(|f| matches!(f.severity.as_str(), "critical" | "major"))
            .filter(|f| {
                !matches!(
                    track.of(&run.round, &f.id),
                    Some((t, _)) if matches!(t.fate, Fate::Dismissed(_) | Fate::Deferred)
                )
            })
            .count(),
        None => {
            let c = run.counts();
            c.critical + c.major
        }
    }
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

/// What a non-review round came to, or None for a review.
fn answer(record: &State, ending: Option<Ending>) -> Option<Option<String>> {
    if record.seeks_findings() {
        return None;
    }
    let mode = record.started.as_ref().map_or("", |s| s.mode.as_str());
    if mode == "brainstorm" || !record.ideas.is_empty() {
        let n = record.clusters().len();
        return Some(if n > 0 {
            Some(kit::fmt::count(n, "idea", "ideas"))
        } else {
            match ending {
                None => Some("no ideas yet".into()),
                Some(e) if !cut(e) => Some("no ideas".into()),
                Some(_) => None,
            }
        });
    }
    if let Some(s) = &record.synthesis {
        let rec = s
            .recommendation
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if !rec.is_empty() {
            return Some(Some(format!("Recommended: {rec}")));
        }
    }
    if let Some(o) = &record.outcome {
        return Some(Some(format!("Recommended: {}", o.recommend.text())));
    }
    Some(match ending {
        None => Some("working on it".into()),
        Some(e) if !cut(e) => Some("no recommendation".into()),
        Some(_) => None,
    })
}

/// "1 critical, 3 major", or what a non-review mode came to; None for nothing in a cut round.
pub(super) fn found(
    counts: Counts,
    record: Option<&State>,
    ending: Option<Ending>,
) -> Option<String> {
    if let Some(said) = record.and_then(|s| answer(s, ending)) {
        return said;
    }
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
        assert_eq!(result(none, None, None), "nothing found yet");
        assert_eq!(result(none, None, Some(Ending::Done)), "nothing found");
        assert_eq!(result(none, None, Some(Ending::Failed)), "failed");
        let one = Counts { major: 1, ..none };
        assert_eq!(result(one, None, Some(Ending::Failed)), "failed, 1 major");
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
