//! Fills the cache of old turn records, once, from the agents' own saved chats.

use std::collections::HashMap;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use serde::Deserialize as _;
use serde_json::Value;

use crate::error::Result;
use crate::run_record::summary;
use crate::run_record::{Metrics, TurnRecord};
use crate::state::AppState;
use crate::{claude, codex, jsonl, proc, store, utc};

const MARK: &str = "cache-backfill-v1";
const MAX_LOG: u64 = 1 << 30;
/// How far a turn's measured start may be off the clock of the agent's log.
const SLACK_MS: u64 = 1_000;

/// What one call of a model took; Codex's input holds the cached part.
#[derive(Clone, Copy, Default)]
struct Call {
    at: i64,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
}

/// A record from before the cache was recorded; `cost_per_turn` came a version later.
pub(super) fn lacks_cache(turn: &TurnRecord) -> bool {
    !turn.cost_per_turn
        && matches!(turn.provider.as_str(), "claude" | "codex")
        && turn.metrics.tokens.is_some()
        && turn.metrics.cache_read.is_none()
        && turn.metrics.cache_write.is_none()
}

/// How many record files it filled.
pub fn backfill_once(core: &AppState) -> Result<usize> {
    let mark = store::real_root(&core.data_dir)?.join("runs").join(MARK);
    if mark.is_file() {
        return Ok(0);
    }
    let mut chats = saved_turns(core)?;
    chats.retain(|_, turns| turns.iter().any(|(_, turn)| lacks_cache(turn)));
    let mut filled = 0;
    if !chats.is_empty() {
        let env = core.env();
        let claude_home = claude::config_dir(&proc::parent(&env), false);
        let rollouts = codex::history::home(core).map_or_else(Default::default, |home| {
            codex::history::rollouts(&home, &mut vec![], true, |id| {
                chats.contains_key(&("codex".into(), id.into()))
            })
        });
        for ((provider, session), turns) in &chats {
            let calls = if provider == "codex" {
                rollouts.get(session).map(|log| codex_calls(log))
            } else {
                let log = claude_home
                    .as_deref()
                    .and_then(|home| claude::history::file(home, session));
                log.map(|log| claude_calls(&log))
            };
            let Some(Ok(calls)) = calls else { continue };
            for (path, turn) in turns.iter().filter(|(_, turn)| lacks_cache(turn)) {
                if let Some(metrics) = matched(turn, turns, &calls) {
                    filled += usize::from(fill(path, turn, &metrics).unwrap_or(false));
                }
            }
        }
    }
    fs::create_dir_all(mark.parent().unwrap())?;
    store::atomic(&mark, b"")?;
    Ok(filled)
}

type Saved = Vec<(PathBuf, TurnRecord)>;

/// Every record's file by provider and session, summaries too.
fn saved_turns(core: &AppState) -> Result<HashMap<(String, String), Saved>> {
    let mut chats = HashMap::<_, Saved>::new();
    let mut add = |dir: &Path, turn: TurnRecord| {
        let path = dir.join(format!("run-{}.json", turn.id));
        let chat = (turn.provider.clone(), turn.session.clone());
        chats.entry(chat).or_default().push((path, turn));
    };
    for source in super::sources(core)? {
        let mut turns = vec![];
        core.usage.read_turns(&source.turns_dir, &mut turns)?;
        for turn in turns {
            add(&source.turns_dir, turn);
        }
    }
    let (dir, mut summaries) = (summary::dir(core)?, vec![]);
    core.usage.read_summaries(&dir, &mut summaries)?;
    for (_, turn) in summaries {
        add(&dir, turn);
    }
    Ok(chats)
}

/// The turn's metrics with its cache, if the calls in its time add up to what it recorded.
fn matched(turn: &TurnRecord, chat: &Saved, calls: &[Call]) -> Option<Metrics> {
    let (input, output) = turn.metrics.tokens?;
    let end = turn.finished_at_ms;
    let start = end.saturating_sub_unsigned(turn.metrics.duration_ms.saturating_add(SLACK_MS));
    let others = chat.iter().map(|(_, other)| other.finished_at_ms);
    let after = others.filter(|at| *at < end).fold(start, i64::max);
    let sum = calls
        .iter()
        .filter(|call| after < call.at && call.at <= end)
        .copied()
        .reduce(|a, b| Call {
            at: b.at,
            input: a.input.saturating_add(b.input),
            output: a.output.saturating_add(b.output),
            cache_read: a.cache_read.saturating_add(b.cache_read),
            cache_write: a.cache_write.saturating_add(b.cache_write),
        })?;
    let mut metrics = turn.metrics.clone();
    metrics.cache_read = Some(sum.cache_read);
    if turn.provider == "codex" {
        metrics.tokens = Some((input.checked_sub(sum.cache_read)?, output));
        return ((sum.input, sum.output) == (input, output)).then_some(metrics);
    }
    metrics.cache_write = Some(sum.cache_write);
    // Claude's log may hold a message's output from before its end.
    (sum.input == input && sum.output <= output).then_some(metrics)
}

/// Writes the cache into the record's file unless the file is another record by now.
fn fill(path: &Path, turn: &TurnRecord, metrics: &Metrics) -> Result<bool> {
    store::no_links(path)?;
    let mut file: Value = serde_json::from_slice(&fs::read(path)?)?;
    let is_summary = file["turn"].is_object();
    let saved = if is_summary {
        &mut file["turn"]
    } else {
        &mut file
    };
    if TurnRecord::deserialize(&*saved)? != *turn {
        return Ok(false);
    }
    saved["metrics"] = serde_json::to_value(metrics)?;
    store::atomic(path, &serde_json::to_vec(&file)?)?;
    Ok(true)
}

fn rows(log: &Path) -> Result<impl Iterator<Item = (i64, Value)>> {
    let log = codex::history::open(log)?.take(MAX_LOG);
    Ok(jsonl::records(log).flatten().filter_map(|row| {
        let at = utc::rfc3339_ms(row["timestamp"].as_str()?)?;
        Some((at, row))
    }))
}

fn claude_calls(log: &Path) -> Result<Vec<Call>> {
    let mut calls = HashMap::new();
    for (at, row) in rows(log)? {
        if row["type"] != "assistant" || row["isSidechain"] == true {
            continue;
        }
        let count = |key: &str| row["message"]["usage"][key].as_u64();
        if let (Some(id), Some(input), Some(output)) = (
            row["message"]["id"].as_str(),
            count("input_tokens"),
            count("output_tokens"),
        ) {
            let call = Call {
                at,
                input,
                output,
                cache_read: count("cache_read_input_tokens").unwrap_or(0),
                cache_write: count("cache_creation_input_tokens").unwrap_or(0),
            };
            // A message has a line for each of its blocks; the last one has its whole usage.
            calls.insert(id.to_owned(), call);
        }
    }
    Ok(calls.into_values().collect())
}

fn codex_calls(log: &Path) -> Result<Vec<Call>> {
    let mut calls = vec![];
    let mut before: Option<[u64; 3]> = None;
    for (at, row) in rows(log)? {
        if row["type"] != "event_msg" || row["payload"]["type"] != "token_count" {
            continue;
        }
        let counts = |key: &str| {
            let usage = &row["payload"]["info"][key];
            let [input, output, cached] = ["input_tokens", "output_tokens", "cached_input_tokens"]
                .map(|count| usage[count].as_u64());
            Some([input?, output?, cached?])
        };
        let Some(total) = counts("total_token_usage") else {
            continue;
        };
        let since = |was: [u64; 3]| {
            let [input, output, cached] = [0, 1, 2].map(|n| total[n].checked_sub(was[n]));
            Some([input?, output?, cached?])
        };
        let spent = before.replace(total).and_then(since);
        // A total with none before it, or one that starts anew, may hold other calls than this.
        if let Some([input, output, cache_read]) = spent.or_else(|| counts("last_token_usage")) {
            calls.push(Call {
                at,
                input,
                output,
                cache_read,
                cache_write: 0,
            });
        }
    }
    Ok(calls)
}

#[cfg(test)]
mod tests;
