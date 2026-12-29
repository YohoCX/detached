//! What a run came to, above its findings: a triage's six answers and its finders' cases, a plan
//! review's edits to its document, a dialectic's synthesis with both cases and their rebuttals, a
//! brainstorm's ranked ideas. Agent text shows as plain text, so it loads nothing.

use std::collections::HashMap;

use detached_core::council::record::{Of, State};
use detached_core::council::{Run, debate};
use gpui_kit::ClipboardItem;
use gpui_kit::base::SelectableText;
use kit::basis::{small, tiny};
use kit::patterns::empty;
use kit::tokens::text;

use super::*;

pub(super) fn has(state: &State) -> bool {
    let Some(started) = &state.started else {
        return false;
    };
    matches!(started.subject.of, Of::Document { .. })
        || state.synthesis.is_some()
        || !state.ideas.is_empty()
        || state.outcome.is_some()
        || matches!(
            started.mode.as_str(),
            "dialectic" | "brainstorm" | "triage" | "self-check"
        )
}

pub(super) fn render(state: &State, run: &Run) -> Option<AnyElement> {
    let started = state.started.as_ref()?;
    if let Of::Document { path } = &started.subject.of {
        return Some(edits(path, run));
    }
    if state.synthesis.is_some() || started.mode == "dialectic" {
        return Some(dialectic(state));
    }
    if !state.ideas.is_empty() || started.mode == "brainstorm" {
        return Some(brainstorm(state));
    }
    if state.outcome.is_some() || started.mode == "triage" {
        return Some(triage(state));
    }
    (started.mode == "self-check").then(|| self_check(state))
}

fn block(
    id: &'static str,
    label: String,
    parts: impl IntoIterator<Item = AnyElement>,
) -> AnyElement {
    column()
        .id(id)
        .test_support()
        .aria_label(label)
        .min_w_0()
        .gap(space::MD)
        .px(space::SM)
        .pb(space::SM)
        .children(parts)
        .into_any_element()
}

/// A few words of an agent under a name; the one that counts most reads stronger.
fn part(id: String, label: String, words: String, first: bool) -> AnyElement {
    let body = SharedString::from(format!("{id}.body"));
    let name = small(label.clone()).wraps();
    column()
        .id(SharedString::from(id))
        .test_support()
        .aria_label(format!("{label} · {words}"))
        .min_w_0()
        .gap(space::XS / 2.)
        .child(if first { name.strong() } else { name.dim() })
        .child(
            div()
                .min_w_0()
                .text_size(text::small())
                .child(SelectableText::new(body, words)),
        )
        .into_any_element()
}

fn parts(kind: &str, end: &str, all: Vec<(String, String)>) -> Vec<AnyElement> {
    let part = |(by, words)| {
        part(
            format!("council.{kind}.{by}"),
            format!("{by}'s {end}"),
            words,
            false,
        )
    };
    all.into_iter().map(part).collect()
}

/// What the outcome waits for, or that the run ended without it.
fn waits(state: &State, what: &str, comes: &str) -> AnyElement {
    let words = match state.ended {
        Some(_) => format!("The run ended without {what}."),
        None => format!("{} {comes}.", kit::fmt::capitalize(what)),
    };
    empty(words).into_any_element()
}

fn self_check(state: &State) -> AnyElement {
    let cases = state.cases();
    if cases.is_empty() {
        let waits = waits(state, "the answer", "comes once the reviewer reports");
        return block("council.outcome", String::new(), [waits]);
    }
    let many = cases.len() > 1;
    let answers = cases.into_iter().map(|(by, words)| {
        let label = match many {
            true => format!("{by}'s answer"),
            false => "Answer".into(),
        };
        part(format!("council.case.{by}"), label, words, true)
    });
    block("council.outcome", "Answer".into(), answers)
}

fn triage(state: &State) -> AnyElement {
    let Some(o) = &state.outcome else {
        let waits = waits(state, "the six answers", "come once the synthesis reports");
        return block("council.outcome", String::new(), [waits]);
    };
    let answers = o.answers().into_iter().map(|(a, words)| {
        let best = a == o.recommend;
        let mark = if best { " · recommended" } else { "" };
        let label = format!("{}{mark}", a.text());
        part(
            format!("council.answer.{}", a.text()),
            label,
            words.to_string(),
            best,
        )
    });
    let cases = parts("case", "case", state.cases());
    let label = format!("Recommended: {}", o.recommend.text());
    block("council.outcome", label, answers.chain(cases))
}

fn dialectic(state: &State) -> AnyElement {
    let summary = debate::summarize(state);
    let (top, label) = match &state.synthesis {
        Some(s) => {
            let label = format!("Recommended: {}", s.recommendation);
            let top = part("council.synthesis".into(), label.clone(), summary.why, true);
            (top, label)
        }
        None => {
            let comes = "comes once the sides have argued and rebutted";
            (waits(state, "the synthesis", comes), String::new())
        }
    };
    let mut seen: HashMap<String, usize> = HashMap::new();
    let changed = summary.changed_mind.into_iter().map(move |mc| {
        let n = seen.entry(mc.who.to_ascii_lowercase()).or_insert(0);
        let id = match *n {
            0 => format!("council.changed.{}", mc.who),
            n => format!("council.changed.{}-{n}", mc.who),
        };
        *n += 1;
        part(id, format!("Changed mind · {}", mc.who), mc.why, false)
    });
    let open = summary.open_disagreements.into_iter().enumerate();
    let open = open.map(|(i, words)| {
        let id = format!("council.disagreement.{i}");
        part(id, "Open disagreement for owner".into(), words, false)
    });
    let facts = state.facts.iter().enumerate().map(|(i, f)| {
        let label = format!("Scout fact · {}", f.question);
        part(format!("council.fact.{i}"), label, f.answer.clone(), false)
    });
    let all = std::iter::once(top).chain(changed).chain(open).chain(facts);
    let all = all.chain(parts("case", "case", state.cases()));
    let all = all.chain(parts("rebuttal", "rebuttal", state.rebuttals()));
    block("council.outcome", label, all)
}

fn brainstorm(state: &State) -> AnyElement {
    let clusters = state.clusters();
    if clusters.is_empty() {
        let waits = waits(state, "ideas", "come once the generators report");
        return block("council.outcome", String::new(), [waits]);
    }
    let ranked = clusters.iter().filter(|(c, _)| c.rank.is_some()).count();
    let ideas = clusters.iter().enumerate().map(|(i, (lead, rest))| {
        let mut words = lead.idea.body.clone();
        let score = match &lead.rank {
            Some(r) => {
                words.push_str(&format!("\n\nWhy: {}", r.reason));
                format!("value {}, cost {}", r.value, r.cost)
            }
            None => "not ranked".into(),
        };
        if !rest.is_empty() {
            let titles: Vec<&str> = rest.iter().map(|v| v.idea.title.as_str()).collect();
            words.push_str(&format!("\n\nVariants: {}", titles.join("; ")));
        }
        let label = format!("{}. {} · {score}", i + 1, lead.idea.title);
        let best = i == 0 && lead.rank.is_some();
        part(format!("council.idea.{}", lead.id), label, words, best)
    });
    let label = format!("{ranked} of {} ideas ranked", clusters.len());
    block("council.outcome", label, ideas)
}

fn edits(path: &str, run: &Run) -> AnyElement {
    let verified = |v: &Option<String>| matches!(v.as_deref(), Some("confirmed" | "refined"));
    let all: Vec<_> = (run.findings.iter())
        .filter(|f| verified(&f.verdict) && !f.fix.is_empty())
        .collect();
    let count = all.len();
    let markdown: String = (all.iter())
        .map(|f| format!("- {}:{} — {}\n\n  {}\n\n", f.file, f.line, f.title, f.fix))
        .collect();
    let copy = (count > 0).then(|| {
        button("council.edits.copy", "Copy edits").on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(markdown.clone()));
            let copied = kit::fmt::count(count, "proposed edit", "proposed edits");
            kernel::activity::say(format!("Copied {copied}"), false, cx);
        })
    });
    const NONE: &str = "No verified findings propose an edit.";
    let none = (count == 0).then(|| {
        div()
            .id("council.edits.empty")
            .test_support()
            .child(tiny(NONE).dim().wraps())
    });
    let name = div()
        .id("council.edits.title")
        .test_support()
        .flex_1()
        .min_w_0()
        .tooltip(kit::controls::tip(path.to_owned()))
        .child(small(format!("Edits to {path} ({count})")).strong());
    let head = row()
        .id("council.edits.head")
        .test_support()
        .min_w_0()
        .child(name)
        .children(copy);
    let edits = all.iter().map(|f| {
        let label = format!("{}:{} · {}", f.file, f.line, f.title);
        part(
            format!("council.edit.{}", f.id),
            label,
            f.fix.clone(),
            false,
        )
    });
    let label = match count {
        0 => NONE.into(),
        n => kit::fmt::count(n, "edit", "edits"),
    };
    let head = [head.into_any_element()];
    let none = none.map(IntoElement::into_any_element);
    block(
        "council.edits",
        label,
        head.into_iter().chain(none).chain(edits),
    )
}
