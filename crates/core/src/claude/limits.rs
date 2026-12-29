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

/// Tokens in and out, read from and written to the cache, by the `usage` of a turn's results.
pub(super) fn result_usage(all: &[Value]) -> (Option<(u64, u64)>, Option<u64>, Option<u64>) {
    let sum = |key: &str| (all.iter().filter_map(|u| u[key].as_u64())).reduce(|a, b| a + b);
    (
        sum("input_tokens").zip(sum("output_tokens")),
        sum("cache_read_input_tokens"),
        sum("cache_creation_input_tokens"),
    )
}
