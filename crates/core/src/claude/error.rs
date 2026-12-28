//! Classification of Claude CLI error result frames and one-time key logging for unknown errors.

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

use serde_json::Value;

use crate::backend::{self, Cause, Failure};

const MAX_LOGGED: usize = 256;

/// Builds a `Failure` from a Claude CLI `result` frame and logs raw keys once when unclassified.
pub(super) fn failure(v: &Value, limit_reset: Option<u64>) -> Failure {
    static SEEN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let seen = SEEN.get_or_init(Mutex::default);
    classify(v, limit_reset, seen, |line| {
        crate::logger::warn("agent", line)
    })
}

fn classify(
    v: &Value,
    limit_reset: Option<u64>,
    seen: &Mutex<HashSet<String>>,
    mut log: impl FnMut(&str),
) -> Failure {
    let errors = v["errors"].as_array().into_iter().flatten();
    let text = v["result"].as_str().map(String::from);
    let text = text.unwrap_or_else(|| errors.filter_map(Value::as_str).collect());
    let (status, kind) = (v["api_error_status"].as_u64(), v["api_error_type"].as_str());
    let cause = limit_reset
        .map(|resets| Cause::RateLimited { resets })
        .or_else(|| {
            text.contains("out of extra usage")
                .then_some(Cause::OutOfExtraUsage)
        })
        .or_else(|| backend::transient(status, kind, &text).then_some(Cause::Transient));
    if cause.is_none() {
        let line = raw_keys_line(v);
        let mut guard = seen.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() < MAX_LOGGED && guard.insert(line.clone()) {
            drop(guard);
            log(&line);
        }
    }
    Failure { cause, text }
}

fn raw_keys_line(v: &Value) -> String {
    let mut keys: Vec<&str> = v
        .as_object()
        .map(|o| o.keys().map(String::as_str).collect())
        .unwrap_or_default();
    keys.sort_unstable();
    let subtype = v["subtype"].as_str().unwrap_or("-");
    let stop = v["stop_reason"].as_str().unwrap_or("-");
    let status = v
        .get("api_error_status")
        .filter(|val| !val.is_null())
        .map_or_else(|| "-".into(), Value::to_string);
    let kind = v["api_error_type"].as_str().unwrap_or("-");
    format!(
        "claude: unclassified error keys=[{}] subtype={subtype} stop_reason={stop} api_error_status={status} api_error_type={kind}",
        keys.join(",")
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn unknown_errors_log_their_raw_keys_once_and_known_causes_stay_quiet() {
        let seen = Mutex::new(HashSet::new());
        let run = |v: Value, reset: Option<u64>| {
            let mut logged = None;
            let failure = classify(&v, reset, &seen, |line| logged = Some(line.to_owned()));
            (failure, logged)
        };

        let (transient, line) = run(
            json!({
                "type": "result",
                "subtype": "error_during_execution",
                "is_error": true,
                "api_error_status": 529,
                "result": "Overloaded"
            }),
            None,
        );
        assert_eq!(transient.cause, Some(Cause::Transient));
        assert_eq!(line, None);

        let (limited, line) = run(
            json!({"is_error": true, "result": "limit"}),
            Some(1_800_000_000_000),
        );
        assert_eq!(
            limited.cause,
            Some(Cause::RateLimited {
                resets: 1_800_000_000_000
            })
        );
        assert_eq!(line, None);

        let (extra, line) = run(
            json!({"is_error": true, "result": "out of extra usage"}),
            None,
        );
        assert_eq!(extra.cause, Some(Cause::OutOfExtraUsage));
        assert_eq!(line, None);

        let (first, line) = run(
            json!({
                "type": "result",
                "subtype": "error_during_execution",
                "is_error": true,
                "api_error_type": "service_busy",
                "upstream_code": "E_TEMP",
                "result": "secret body text"
            }),
            None,
        );
        assert_eq!(first.cause, None);
        assert_eq!(first.text, "secret body text");
        let line = line.expect("unknown error should log raw keys");
        assert!(line.contains("keys=[api_error_type,is_error,result,subtype,type,upstream_code]"));
        assert!(line.contains("subtype=error_during_execution"));
        assert!(line.contains("api_error_type=service_busy"));
        assert!(!line.contains("secret body text"));

        // Repeating the same error shape with different result text does not log again.
        let (repeat, line) = run(
            json!({
                "type": "result",
                "subtype": "error_during_execution",
                "is_error": true,
                "api_error_type": "service_busy",
                "upstream_code": "E_OTHER",
                "result": "another body"
            }),
            None,
        );
        assert_eq!(repeat.cause, None);
        assert_eq!(line, None);

        // A new key shape or status logs once more.
        let (other, line) = run(
            json!({
                "type": "result",
                "subtype": "error_during_execution",
                "is_error": true,
                "api_error_status": "529",
                "result": "string status"
            }),
            None,
        );
        assert_eq!(other.cause, None);
        assert!(
            line.expect("distinct error shape should log")
                .contains("api_error_status=\"529\"")
        );
    }
}
