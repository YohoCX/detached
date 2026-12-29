use serde_json::Value;

use super::text;
use crate::backend::Limit;

/// The plan's windows, as `/usage` shows them; turned-off ones stay marked so `merge` drops them.
pub(super) fn limits(r: &Value) -> Vec<Limit> {
    let read_at = crate::os::now_ms();
    let window = |name: String, of: Vec<String>, w: &Value| {
        if name.is_empty() {
            return None;
        }
        if w["disabled"] == true {
            return Some(Limit {
                name,
                used: 0.,
                resets: None,
                read_at,
                of,
                disabled: true,
            });
        }
        let resets = w["resets_at"].as_str().and_then(crate::utc::rfc3339_ms);
        Some(Limit {
            name,
            used: w["utilization"].as_f64()?,
            resets: resets.map(|ms| ms as u64),
            read_at,
            of,
            disabled: false,
        })
    };
    let all = [("5h", "five_hour"), ("Week", "seven_day")]
        .map(|(name, key)| window(name.into(), vec![], &r[key]));
    let of_model = |name: String, w| {
        let of = vec![name.to_ascii_lowercase()];
        window(name, of, w)
    };
    let named = [("Opus", "seven_day_opus"), ("Sonnet", "seven_day_sonnet")]
        .map(|(name, key)| of_model(name.into(), &r[key]));
    let scoped = r["model_scoped"].as_array().into_iter().flatten();
    let scoped = scoped.map(|m| of_model(text(&m["display_name"]), m));
    (all.into_iter().chain(named).chain(scoped))
        .flatten()
        .collect()
}

pub(super) type TurnUsage = (Option<(u64, u64)>, Option<u64>, Option<u64>);

pub(super) fn rejected_reset(info: &Value) -> Option<u64> {
    if info["status"] != "rejected" {
        return None;
    }
    let regular = info["resetsAt"].as_u64();
    let overage = info["overageResetsAt"].as_u64();
    regular
        .into_iter()
        .chain(overage)
        .filter(|&at| at != 0)
        .min()?
        .checked_mul(1000)
}

pub(super) fn result_usage(usage: &Value) -> TurnUsage {
    let tokens = usage["input_tokens"]
        .as_u64()
        .zip(usage["output_tokens"].as_u64());
    let cache_read = usage["cache_read_input_tokens"].as_u64();
    let cache_write = usage["cache_creation_input_tokens"].as_u64();
    (tokens, cache_read, cache_write)
}

pub(super) fn add_usage(dst: &mut TurnUsage, add: TurnUsage) {
    let sum = |a: Option<u64>, b: Option<u64>| match (a, b) {
        (Some(x), Some(y)) => Some(x + y),
        (a, b) => a.or(b),
    };
    dst.0 = match (dst.0, add.0) {
        (Some((i1, o1)), Some((i2, o2))) => Some((i1 + i2, o1 + o2)),
        (a, b) => a.or(b),
    };
    dst.1 = sum(dst.1, add.1);
    dst.2 = sum(dst.2, add.2);
}
