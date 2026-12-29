use detached_core::council::debate;
use detached_core::council::record::{self, End, Ending, Found, Of, State};
use detached_core::council::run::{Over, Start};
use detached_core::host::{Judged, Severity};

/// "Review `feature/x`", "Triage !7".
pub fn title(s: &Start) -> String {
    title_parts(&s.mode, &s.branch, &s.over)
}

/// The same of a recorded one.
pub fn title_of(mode: &str, s: &record::Subject) -> String {
    let over = match &s.of {
        Of::Branch => Over::Branch,
        Of::Mr { number, .. } => Over::Mr(*number),
        Of::Issue { number, .. } => Over::Issue(*number),
        Of::Document { path } => Over::Document(path.clone()),
        Of::Question { text } => Over::Question(text.clone()),
    };
    title_parts(mode, &s.branch, &over)
}

pub(super) fn title_parts(mode: &str, branch: &str, over: &Over) -> String {
    let mut mode = mode.replace('-', " ");
    if let Some(c) = mode.get_mut(..1) {
        c.make_ascii_uppercase();
    }
    let what = match over {
        Over::Branch => format!("`{branch}`"),
        Over::Mr(n) => format!("!{n}"),
        Over::Issue(n) => format!("#{n}"),
        Over::Document(path) => format!("`{path}`"),
        Over::Question(q) => match q.chars().count() > 40 {
            true => format!("“{}…”", q.chars().take(40).collect::<String>().trim_end()),
            false => format!("“{q}”"),
        },
    };
    format!("{mode} {what}")
}

/// What an asker reads when a run ends, or ended: its outcome, verdicts by severity and the top
/// confirmed findings, within about 2 KB. `failed` says why it could not start; `live` is whether
/// `councils(run:)` can still read its details.
pub(crate) fn summary(
    run: &str,
    title: &str,
    s: &State,
    failed: Option<&str>,
    live: bool,
) -> String {
    let outcome = failed.map_or_else(|| ended(s), |why| format!("Failed: {why}"));
    let mut text = format!("Council {run} ({title}): {outcome}.\n");
    let details = match live {
        true => format!("Details: councils(run: \"{run}\")"),
        false => "This summary is the whole result.".into(),
    };
    if failed.is_some() {
        return text + &details;
    }
    let mode = s.started.as_ref().map_or("", |x| x.mode.as_str());
    if mode == "brainstorm" || !s.ideas.is_empty() {
        let clusters = s.clusters();
        text.push_str(&format!("ideas: {}\n", clusters.len()));
        let lines: Vec<String> = (clusters.into_iter())
            .map(|(lead, rest)| {
                let more = match rest.is_empty() {
                    true => String::new(),
                    false => format!(" (+{} similar)", rest.len()),
                };
                let rank = match &lead.rank {
                    Some(r) => format!(
                        "value {}/5, cost {}/5 — {}",
                        r.value,
                        r.cost,
                        cut(&r.reason, 180)
                    ),
                    None => "unranked".into(),
                };
                format!("- {}{more} ({rank})\n", cut(&lead.idea.title, 120))
            })
            .collect();
        push_lines(&mut text, lines, &details);
        return text + &details;
    }
    if s.synthesis.is_some() || mode == "dialectic" {
        debate_summary(&mut text, s, &details);
        return text + &details;
    }
    if s.outcome.is_some() || mode == "triage" {
        if let Some(o) = &s.outcome {
            text.push_str(&format!("recommends: {}\n", word(o.recommend)));
            if let Some((_, why)) = o.answers().iter().find(|(a, _)| *a == o.recommend) {
                text.push_str(&format!("why: {}\n", cut(why, 1000)));
            }
        }
        return text + &details;
    }
    if mode == "self-check" {
        for (_, note) in s.cases() {
            let note = note.trim();
            if !note.is_empty() {
                text.push_str(&format!("answer: {}\n", cut(note, 1000)));
            }
        }
        return text + &details;
    }
    findings_summary(&mut text, s, &details);
    text + &details
}

fn findings_summary(text: &mut String, s: &State, details: &str) {
    let heads: Vec<&Found> = s.heads().collect();
    let dismissed: Vec<&Found> = heads
        .iter()
        .copied()
        .filter(|f| f.unverified.is_none() && s.dismissed_before(f))
        .collect();
    let judged = |of: &[Judged]| {
        let is = |f: &&Found| {
            f.unverified.is_none()
                && !s.dismissed_before(f)
                && (f.verdict.as_ref()).is_some_and(|(v, _)| of.contains(&v.verdict))
        };
        heads.iter().copied().filter(is).collect::<Vec<_>>()
    };
    let mut counted = dismissed.len();
    let verdicts: [(&str, &[Judged]); 4] = [
        ("confirmed", &[Judged::Confirmed]),
        ("refined", &[Judged::Refined]),
        ("pre_existing", &[Judged::PreExisting]),
        ("rejected", &[Judged::Rejected, Judged::Immaterial]),
    ];
    for (name, of) in verdicts {
        let these = judged(of);
        counted += these.len();
        let by: Vec<String> = [Severity::Critical, Severity::Major, Severity::Minor]
            .into_iter()
            .filter_map(|v| {
                let n = these.iter().filter(|f| f.finding.severity == v).count();
                (n > 0).then(|| format!("{n} {}", word(v)))
            })
            .collect();
        let by = match by.is_empty() {
            true => String::new(),
            false => format!(" ({})", by.join(", ")),
        };
        text.push_str(&format!("{name}: {}{by}\n", these.len()));
    }
    if !dismissed.is_empty() {
        text.push_str(&format!("dismissed before: {}\n", dismissed.len()));
    }
    if heads.len() > counted {
        text.push_str(&format!("unverified: {}\n", heads.len() - counted));
    }
    let mut top = judged(&[Judged::Confirmed, Judged::Refined]);
    top.sort_by_key(|f| f.finding.severity as u8);
    let line = |f: &Found, note: &str| {
        let at = &f.finding;
        format!(
            "{} {}:{} {}{note}\n",
            word(at.severity),
            at.file,
            at.line,
            cut(&at.title, 160)
        )
    };
    let lines: Vec<String> = top
        .into_iter()
        .map(|f| line(f, ""))
        .chain(
            dismissed
                .into_iter()
                .map(|f| line(f, " (dismissed before)")),
        )
        .collect();
    push_lines(text, lines, details);
}

fn debate_summary(text: &mut String, s: &State, details: &str) {
    let view = debate::summarize(s);
    if let Some(sy) = &s.synthesis {
        text.push_str(&format!("recommends: {}\n", cut(&sy.recommendation, 400)));
        text.push_str(&format!("why: {}\n", cut(&view.why, 1000)));
    }
    let mut lines = Vec::new();
    for mc in &view.changed_mind {
        lines.push(format!(
            "changed mind ({}): {}\n",
            mc.who,
            cut(&mc.why, 200)
        ));
    }
    for d in &view.open_disagreements {
        lines.push(format!("open disagreement: {}\n", cut(d, 200)));
    }
    push_lines(text, lines, details);
}

/// Appends `lines` within `LIMIT`, leaving room for `details` and `"… and N more\n"` if cut.
fn push_lines(text: &mut String, lines: Vec<String>, details: &str) {
    let total = lines.len();
    for (i, line) in lines.into_iter().enumerate() {
        let left = total - i;
        let tail = if left > 1 {
            format!("… and {} more\n", left - 1)
        } else {
            String::new()
        };
        if text.len() + line.len() + tail.len() + details.len() > LIMIT {
            text.push_str(&format!("… and {left} more\n"));
            break;
        }
        text.push_str(&line);
    }
}

/// About how long a run's summary may be.
const LIMIT: usize = 2048;

/// A snake_case enum's name.
fn word(v: impl serde::Serialize) -> String {
    let v = serde_json::to_value(v).unwrap_or_default();
    v.as_str().unwrap_or_default().into()
}

/// `t` to `n` chars, with an ellipsis when cut.
fn cut(t: &str, n: usize) -> String {
    match t.chars().count() > n {
        true => format!("{}…", t.chars().take(n).collect::<String>()),
        false => t.into(),
    }
}

/// How a run ended, in words.
pub fn ended(s: &State) -> String {
    let Some(ending) = s.ending() else {
        return "Ended".into();
    };
    let why = match (ending, &s.ended) {
        (_, Some(End::Failed { reason })) => reason,
        (Ending::Failed, _) => "no reviewer reported",
        (Ending::Incomplete, _) => "not every reviewer reported",
        _ => return ending.word().into(),
    };
    format!("{}: {why}", ending.word())
}
