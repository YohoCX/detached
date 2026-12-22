//! Multi-model debate: provider seating, guarded rebuttal rounds, position-change citations,
//! read-only scout facts board, structured summary extraction, and single-run comparison stats.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::mode::{self, Mode, Seat, Stage};
use super::record::{Found, REBUT, State, Status};
use super::run::{Preview, Start};
use crate::adapters::{
    self, ANTIGRAVITY, CLAUDE, CODEX, Config as AdapterConfig, PROVIDERS, Provider, RepoTrust,
};
use crate::backend;
use crate::state::AppState;

pub const MAX_REBUT_ROUNDS: u32 = 2;
pub const SCOUT_MAX_TOKENS: usize = 400;
pub const SCOUT_ROLE: &str = "scout";

/// A factual answer gathered by a read-only scout and shared with all debate participants.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fact {
    pub question: String,
    pub answer: String,
    pub asked_by: String,
    pub model: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Position {
    #[default]
    Unchanged,
    Changed,
    Agree,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rebuttal {
    pub position: Position,
    pub evidence: Option<String>,
    pub objections: Vec<String>,
    pub scouts: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MindChange {
    pub who: String,
    pub why: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SummaryView {
    pub why: String,
    pub changed_mind: Vec<MindChange>,
    pub open_disagreements: Vec<String>,
}

/// Comparison between a debate and a single self-checking run of the same subject.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DebateCompare {
    pub task: String,
    pub debate_run: String,
    pub single_run: String,
    pub debate_findings: usize,
    pub single_findings: usize,
    pub shared: usize,
    pub debate_only: usize,
    pub single_only: usize,
    pub debate_tokens: u64,
    pub single_tokens: u64,
}

/// Participant name for rebuttal `round` (1-indexed) and `side`.
pub fn rebut_name(round: u32, side: &str) -> String {
    if round <= 1 {
        format!("{REBUT}{side}")
    } else {
        format!("rebut{round}-{side}")
    }
}

/// Extracts `(side, round)` from a rebuttal participant's name.
pub fn rebut_side(name: &str) -> (&str, u32) {
    if let Some(side) = name.strip_prefix(REBUT) {
        return (side, 1);
    }
    if let Some(rest) = name.strip_prefix("rebut")
        && let Some((num, side)) = rest.split_once('-')
        && let Ok(round) = num.parse::<u32>()
    {
        return (side, round);
    }
    (name, 1)
}

pub fn adapter_config(core: &AppState) -> AdapterConfig {
    core.get_settings()
        .block(adapters::BLOCK)
        .unwrap_or_default()
}

/// Puts Claude in the place of every other provider in `mode`; whether there was one.
pub(super) fn claude_only(m: &mut Mode) -> bool {
    let other = |model: &String| mode::provider(model).0.id != CLAUDE.id;
    let mut changed = false;
    if m.debate() {
        if m.roster.iter().any(|s| s.provider != CLAUDE.id) {
            changed = true;
            m.roster.truncate(2);
            for (i, s) in m.roster.iter_mut().enumerate() {
                s.provider = CLAUDE.id.into();
                s.model = if i == 0 { "opus" } else { "sonnet" }.into();
            }
        }
    } else {
        for s in m.roster.iter_mut().filter(|s| s.provider != CLAUDE.id) {
            (s.provider, s.model, changed) = (CLAUDE.id.into(), "opus".into(), true);
        }
    }
    changed |= m.verifiers.iter().any(other);
    m.verifiers.retain(|v| !other(v));
    for one in [
        &mut m.merge,
        &mut m.synthesizer,
        &mut m.cluster,
        &mut m.rank,
    ] {
        changed |= one.as_ref().is_some_and(other);
        *one = one.take().filter(|v| !other(v));
    }
    if changed && m.debate() && m.synthesizer.is_none() {
        m.synthesizer = Some("sonnet".into());
    }
    changed
}

fn used_providers(mode: &Mode) -> Vec<&'static Provider> {
    let mut out: Vec<&'static Provider> = Vec::new();
    let mut push = |p: &'static Provider| {
        if !out.iter().any(|x| x.id == p.id) {
            out.push(p);
        }
    };
    for s in &mode.roster {
        push(mode::provider(&s.model()).0);
    }
    for v in &mode.verifiers {
        push(mode::provider(v).0);
    }
    for m in [&mode.merge, &mode.synthesizer, &mode.cluster, &mode.rank]
        .into_iter()
        .flatten()
    {
        push(mode::provider(m).0);
    }
    out
}

fn block_reason<'a>(pv: &'a Preview, p: &Provider) -> Option<&'a str> {
    if p.repo_trust != RepoTrust::RequireTrust {
        return None;
    }
    pv.refuses(p)
        .or_else(|| (!pv.accepted).then_some("the subject's agent settings are not accepted"))
}

fn strip_blocked(m: &mut Mode, is_blocked: impl Fn(&str) -> bool) {
    let blocked_model = |model: &String| is_blocked(mode::provider(model).0.id);
    for s in m.roster.iter_mut().filter(|s| is_blocked(&s.provider)) {
        (s.provider, s.model) = (CLAUDE.id.into(), "opus".into());
    }
    m.verifiers.retain(|v| !blocked_model(v));
    for one in [
        &mut m.merge,
        &mut m.synthesizer,
        &mut m.cluster,
        &mut m.rank,
    ] {
        *one = one.take().filter(|v| !blocked_model(v));
    }
}

fn push_block_limits(blocked: &[(&'static Provider, &str)], limits: &mut Vec<String>) {
    let mut by_why: Vec<(&str, Vec<&str>)> = Vec::new();
    for &(p, why) in blocked {
        if let Some((_, names)) = by_why.iter_mut().find(|(w, _)| *w == why) {
            names.push(p.short_name);
        } else {
            by_why.push((why, vec![p.short_name]));
        }
    }
    for (why, names) in by_why {
        let (who, verb) = match names.as_slice() {
            [one] => (String::from(*one), "does not run"),
            many => (many.join(" and "), "do not run"),
        };
        limits.push(format!(
            "cross-provider verification unavailable: {why}, so {who} {verb}"
        ));
    }
}

pub(super) fn configure_mode(
    core: &AppState,
    mode: &mut Mode,
    s: &Start,
    pv: &Preview,
    limits: &mut Vec<String>,
) -> String {
    let cfg = adapter_config(core);
    seat_mode(mode, &cfg);
    mode::sit(mode, s.depth, &s.lenses);
    for r in &s.roles {
        if !mode.roster.iter().any(|x| &x.role == r) {
            mode.roster.push(Seat {
                role: r.clone(),
                ..mode.roster[0].clone()
            });
        }
    }
    if s.codex {
        mode.verifiers.insert(0, CODEX.id.into());
    }
    let (debate, env) = (mode.debate(), core.env());
    let no_cli = |p: &Provider| {
        let setting = cfg.cli.get(p.id).map(String::as_str);
        debate && p.id != CLAUDE.id && adapters::find_cli(p, setting, &env).is_none()
    };
    let reason =
        |p: &Provider| block_reason(pv, p).or_else(|| no_cli(p).then_some("no CLI was found"));
    let mut safe_cfg = cfg.clone();
    for p in PROVIDERS {
        if reason(p).is_some() {
            safe_cfg.set_enabled(p, false);
        }
    }
    let blocked_used: Vec<(&'static Provider, &str)> = used_providers(mode)
        .into_iter()
        .filter_map(|p| Some((p, reason(p)?)))
        .collect();
    if !blocked_used.is_empty() {
        let is_blocked = |id: &str| blocked_used.iter().any(|(p, _)| p.id == id);
        let fallback_claude = !PROVIDERS
            .iter()
            .any(|p| p.id != CLAUDE.id && safe_cfg.shows(p));
        if mode.debate() && fallback_claude {
            claude_only(mode);
        } else if mode.debate() {
            seat_mode(mode, &safe_cfg);
            mode::sit(mode, s.depth, &s.lenses);
            strip_blocked(mode, is_blocked);
        } else {
            strip_blocked(mode, is_blocked);
        }
        push_block_limits(&blocked_used, limits);
    }
    scout_model(&safe_cfg)
}

pub fn cases(state: &State) -> Vec<(String, String)> {
    state
        .participants
        .iter()
        .filter(|p| p.stage == Stage::Find && p.role != SCOUT_ROLE)
        .filter_map(|p| Some((p.name.clone(), p.note.clone()?)))
        .collect()
}

pub fn rebuttals(state: &State) -> Vec<(String, String)> {
    state
        .participants
        .iter()
        .filter(|p| p.stage == Stage::Rebut && p.role != SCOUT_ROLE && p.status == Status::Done)
        .filter_map(|p| {
            let (side, round) = rebut_side(&p.name);
            let by = match round {
                1 => side.to_string(),
                r => format!("{side} (round {r})"),
            };
            Some((by, p.note.clone()?))
        })
        .collect()
}

/// Seats a debate mode across up to three enabled providers (Claude, Codex, Antigravity).
pub fn seat_mode(mode: &mut Mode, cfg: &AdapterConfig) {
    if !mode.debate() {
        return;
    }
    let enabled: Vec<&'static Provider> =
        PROVIDERS.iter().copied().filter(|p| cfg.shows(p)).collect();
    if enabled.is_empty() {
        return;
    }
    if enabled.len() == 1 {
        let p = enabled[0];
        mode.roster.truncate(2);
        for (i, seat) in mode.roster.iter_mut().enumerate() {
            seat.provider = p.id.into();
            seat.model = if p.id == CLAUDE.id {
                if i == 0 { "opus" } else { "sonnet" }
            } else {
                ""
            }
            .into();
        }
    } else {
        mode.roster.truncate(enabled.len());
        for (seat, p) in mode.roster.iter_mut().zip(enabled.iter()) {
            seat.provider = p.id.into();
            seat.model = if p.id == CLAUDE.id { "opus" } else { "" }.into();
        }
    }
    if let Some(synth) = &mode.synthesizer
        && !cfg.shows(mode::provider(synth).0)
    {
        let p = enabled[0];
        mode.synthesizer = Some(if p.id == CLAUDE.id { "sonnet" } else { p.id }.into());
    }
}

pub fn who_summary(cfg: &AdapterConfig) -> String {
    let enabled: Vec<&'static Provider> =
        PROVIDERS.iter().copied().filter(|p| cfg.shows(p)).collect();
    match enabled.as_slice() {
        [] => "Claude takes part".into(),
        [only] => format!("{} takes part", only.short_name),
        many => {
            let names: Vec<&str> = many.iter().map(|p| p.short_name).collect();
            format!("{} take part", names.join(", "))
        }
    }
}

/// Cheap model used for read-only scout lookups.
pub fn scout_model(cfg: &AdapterConfig) -> String {
    if cfg.shows(&CLAUDE) {
        "haiku".into()
    } else if cfg.shows(&ANTIGRAVITY) {
        ANTIGRAVITY.id.into()
    } else if cfg.shows(&CODEX) {
        CODEX.id.into()
    } else {
        "haiku".into()
    }
}

/// Read-only permission mode for a scout on `provider`.
pub fn scout_mode(provider: &Provider) -> backend::Mode {
    if provider.mode("plan").is_some() {
        backend::Mode::Plan
    } else {
        backend::Mode::Ask
    }
}

pub fn normalize_question(q: &str) -> String {
    let collapsed: Vec<&str> = q.split_whitespace().collect();
    collapsed
        .join(" ")
        .trim_end_matches(['?', '.', '!'])
        .trim()
        .to_lowercase()
}

fn strip_bullet(line: &str) -> &str {
    let t = line.trim();
    t.strip_prefix("- ")
        .or_else(|| t.strip_prefix("* "))
        .or_else(|| t.strip_prefix("• "))
        .map_or(t, str::trim_start)
}

fn strip_directive<'a>(line: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    let t = strip_bullet(line);
    for p in prefixes {
        if let Some(head) = t.get(..p.len())
            && head.eq_ignore_ascii_case(p)
        {
            return Some(t[p.len()..].trim());
        }
    }
    None
}

fn meaningful(s: &str) -> Option<&str> {
    let t = s.trim();
    if t.is_empty()
        || matches!(
            t.to_ascii_lowercase().as_str(),
            "none" | "n/a" | "na" | "-" | "nil" | "no"
        )
    {
        None
    } else {
        Some(t)
    }
}

pub fn extract_scouts(note: &str) -> Vec<String> {
    note.lines()
        .filter_map(|l| strip_directive(l, &["scout:"]))
        .filter_map(meaningful)
        .map(String::from)
        .collect()
}

pub fn parse_rebuttal(note: &str) -> Rebuttal {
    let mut r = Rebuttal::default();
    for line in note.lines() {
        if let Some(val) = strip_directive(line, &["position:", "status:"]) {
            let low = val.to_ascii_lowercase();
            let word = low
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_matches(|c: char| !c.is_ascii_alphanumeric());
            r.position = match word {
                "changed" | "concede" | "conceded" | "revised" | "switched" => Position::Changed,
                "agree" | "agreed" | "consensus" => Position::Agree,
                _ => Position::Unchanged,
            };
        } else if let Some(val) = strip_directive(line, &["evidence:", "cited:", "because:"]) {
            if let Some(ev) = meaningful(val) {
                r.evidence = Some(ev.into());
            }
        } else if let Some(val) = strip_directive(line, &["objection:", "new_objection:"]) {
            if let Some(obj) = meaningful(val) {
                r.objections.push(obj.into());
            }
        } else if let Some(val) = strip_directive(line, &["scout:"])
            && let Some(q) = meaningful(val)
        {
            r.scouts.push(q.into());
        }
    }
    r
}

/// Checks whether a rebuttal's `done` note satisfies the debate rules.
pub fn validate_rebuttal(note: &str) -> Option<&'static str> {
    if note.trim().is_empty() {
        return Some("a rebuttal");
    }
    let r = parse_rebuttal(note);
    if r.position == Position::Changed && r.evidence.is_none() {
        return Some("citing the argument or evidence for its changed position");
    }
    None
}

/// Whether rebuttal should continue to another round after `round` finished with `notes`.
pub fn should_continue_rebut(round: u32, notes: &[&str]) -> bool {
    if round >= MAX_REBUT_ROUNDS || notes.is_empty() {
        return false;
    }
    let parsed: Vec<Rebuttal> = notes.iter().map(|n| parse_rebuttal(n)).collect();
    let all_agree = parsed.iter().all(|r| r.position == Position::Agree);
    let has_objection = parsed.iter().any(|r| !r.objections.is_empty());
    !all_agree && has_objection
}

/// Truncates `text` to roughly `max_tokens` (~4 chars/token, <= `max_tokens` words).
pub fn cap_tokens(text: &str, max_tokens: usize) -> String {
    let trimmed = text.trim();
    let max_chars = max_tokens.saturating_mul(4);
    if trimmed.chars().count() <= max_chars && trimmed.split_whitespace().count() <= max_tokens {
        return trimmed.to_string();
    }
    let mut cut = 0;
    let mut words = 0;
    let mut in_word = false;
    for (chars, (idx, ch)) in trimmed.char_indices().enumerate() {
        if chars >= max_chars {
            break;
        }
        if ch.is_whitespace() {
            in_word = false;
            cut = idx;
        } else {
            if !in_word {
                if words >= max_tokens {
                    break;
                }
                words += 1;
                in_word = true;
            }
            cut = idx + ch.len_utf8();
        }
    }
    let end = if cut == 0 {
        trimmed
            .char_indices()
            .nth(max_chars)
            .map_or(trimmed.len(), |(i, _)| i)
    } else {
        cut
    };
    let mut out = trimmed[..end].trim_end().to_string();
    out.push('…');
    out
}

/// Recorded position changes with cited evidence from rebuttal participants.
pub fn mind_changes(state: &State) -> Vec<MindChange> {
    let mut out: Vec<MindChange> = Vec::new();
    for p in state
        .participants
        .iter()
        .filter(|p| p.stage == Stage::Rebut && p.role != SCOUT_ROLE && p.status == Status::Done)
    {
        let Some(note) = &p.note else { continue };
        let r = parse_rebuttal(note);
        if r.position == Position::Changed
            && let Some(why) = r.evidence
        {
            let who = rebut_side(&p.name).0.to_string();
            if let Some(prev) = out.iter_mut().find(|m| m.who.eq_ignore_ascii_case(&who)) {
                prev.why = why;
            } else {
                out.push(MindChange { who, why });
            }
        }
    }
    out
}

fn parse_mind_change(raw: &str) -> Option<MindChange> {
    let raw = meaningful(raw)?;
    let split = raw
        .split_once(':')
        .or_else(|| raw.split_once(" — "))
        .or_else(|| raw.split_once(" - "));
    let (who, why) = match split {
        Some((w, r)) if !w.trim().is_empty() && !r.trim().is_empty() => (w.trim(), r.trim()),
        _ => ("participant", raw),
    };
    Some(MindChange {
        who: who.into(),
        why: why.into(),
    })
}

fn parse_synthesis_why(why: &str, view: &mut SummaryView) {
    #[derive(PartialEq)]
    enum Section {
        None,
        Changed,
        Open,
    }
    let mut section = Section::None;
    let mut body = Vec::new();
    for line in why.lines() {
        if let Some(val) = strip_directive(line, &["changed_mind:", "changed mind:"]) {
            if let Some(mc) = parse_mind_change(val) {
                view.changed_mind.push(mc);
            }
            continue;
        }
        if let Some(val) = strip_directive(line, &["open_disagreement:", "open disagreement:"]) {
            if let Some(d) = meaningful(val) {
                view.open_disagreements.push(d.into());
            }
            continue;
        }
        if let Some(heading) = line.trim().strip_prefix('#') {
            let h = heading.trim_start_matches('#').trim().to_ascii_lowercase();
            if h.contains("changed mind") || h.contains("changed their mind") {
                section = Section::Changed;
                continue;
            }
            if h.contains("open disagreement") || h.contains("disagreements") {
                section = Section::Open;
                continue;
            }
            section = Section::None;
            body.push(line);
            continue;
        }
        match section {
            Section::Changed => {
                if let Some(mc) = parse_mind_change(strip_bullet(line)) {
                    view.changed_mind.push(mc);
                }
            }
            Section::Open => {
                if let Some(d) = meaningful(strip_bullet(line)) {
                    view.open_disagreements.push(d.into());
                }
            }
            Section::None => body.push(line),
        }
    }
    let cleaned = body.join("\n").trim().to_string();
    view.why = if cleaned.is_empty() {
        why.trim().to_string()
    } else {
        cleaned
    };
}

/// Extracts clean `why`, who changed their mind and why, and open disagreements for the owner.
pub fn summarize(state: &State) -> SummaryView {
    let mut view = SummaryView::default();
    if let Some(syn) = &state.synthesis {
        parse_synthesis_why(&syn.why, &mut view);
    }
    for mc in mind_changes(state) {
        if !view
            .changed_mind
            .iter()
            .any(|x| x.who.eq_ignore_ascii_case(&mc.who))
        {
            view.changed_mind.push(mc);
        }
    }
    if view.open_disagreements.is_empty() {
        let rebuts: Vec<(&str, u32, Rebuttal)> = state
            .participants
            .iter()
            .filter(|p| p.stage == Stage::Rebut && p.role != SCOUT_ROLE && p.status == Status::Done)
            .filter_map(|p| {
                let note = p.note.as_deref()?;
                let (side, round) = rebut_side(&p.name);
                Some((side, round, parse_rebuttal(note)))
            })
            .collect();
        if let Some(last) = rebuts.iter().map(|(_, r, _)| *r).max() {
            let final_round: Vec<_> = rebuts.iter().filter(|(_, r, _)| *r == last).collect();
            if !final_round
                .iter()
                .all(|(_, _, r)| r.position == Position::Agree)
            {
                for (side, _, r) in final_round {
                    for obj in &r.objections {
                        view.open_disagreements.push(format!("{side}: {obj}"));
                    }
                }
            }
        }
    }
    view
}

pub fn is_debate(s: &State) -> bool {
    s.started.as_ref().is_some_and(|x| x.mode == "dialectic")
        || s.participants.iter().any(|p| p.stage == Stage::Rebut)
}

pub fn is_single_self_check(s: &State) -> bool {
    if is_debate(s) {
        return false;
    }
    let finders = s
        .participants
        .iter()
        .filter(|p| p.stage == Stage::Find && p.role != SCOUT_ROLE)
        .count();
    let seats = s.started.as_ref().map_or(0, |x| x.seats.len());
    let count = if finders > 0 { finders } else { seats };
    count == 1
}

fn same_finding(a: &Found, b: &Found) -> bool {
    if a.finding.file == b.finding.file && a.finding.line.abs_diff(b.finding.line) <= 3 {
        return true;
    }
    let ta = a.finding.title.trim();
    !ta.is_empty() && ta.eq_ignore_ascii_case(b.finding.title.trim())
}

/// Compares each subject's latest debate run with its latest single self-checking run.
pub fn compare_debates(records: &BTreeMap<(String, String), State>) -> Vec<DebateCompare> {
    let mut by_task: BTreeMap<&str, Vec<(&str, &State)>> = BTreeMap::new();
    for ((task, run), s) in records {
        by_task.entry(task).or_default().push((run, s));
    }
    let mut out = Vec::new();
    for (task, mut task_runs) in by_task {
        task_runs.sort_by(|a, b| (a.1.at, a.0).cmp(&(b.1.at, b.0)));
        let mut by_head: BTreeMap<&str, Vec<(&str, &State)>> = BTreeMap::new();
        for &(run, s) in &task_runs {
            let head = s
                .started
                .as_ref()
                .map_or("", |x| x.subject.head_sha.as_str());
            by_head.entry(head).or_default().push((run, s));
        }
        let mut best: Option<(i64, &str, &State, &str, &State)> = None;
        for runs in by_head.values() {
            let Some(&(debate_run, debate)) = runs.iter().rev().find(|(_, s)| is_debate(s)) else {
                continue;
            };
            let Some(&(single_run, single)) =
                runs.iter().rev().find(|(_, s)| is_single_self_check(s))
            else {
                continue;
            };
            if best.is_none_or(|(at, ..)| debate.at >= at) {
                best = Some((debate.at, debate_run, debate, single_run, single));
            }
        }
        let Some((_, debate_run, debate, single_run, single)) = best else {
            continue;
        };
        let d_heads: Vec<&Found> = debate.heads().collect();
        let s_heads: Vec<&Found> = single.heads().collect();
        let mut used = vec![false; s_heads.len()];
        let mut shared = 0;
        for df in &d_heads {
            if let Some((idx, _)) = s_heads
                .iter()
                .enumerate()
                .find(|(i, sf)| !used[*i] && same_finding(df, sf))
            {
                used[idx] = true;
                shared += 1;
            }
        }
        out.push(DebateCompare {
            task: task.into(),
            debate_run: debate_run.into(),
            single_run: single_run.into(),
            debate_findings: d_heads.len(),
            single_findings: s_heads.len(),
            shared,
            debate_only: d_heads.len().saturating_sub(shared),
            single_only: s_heads.len().saturating_sub(shared),
            debate_tokens: debate.tokens(),
            single_tokens: single.tokens(),
        });
    }
    out
}

#[cfg(test)]
mod tests;
