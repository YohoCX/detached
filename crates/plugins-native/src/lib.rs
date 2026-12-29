//! Shared JSON-RPC 2.0 stdio transport, rustls HTTP client, and RFC 3339 timestamp parser
//! for Detached's native plugin binaries.

pub mod http;
pub mod linear;
pub mod outline;
pub mod slack_ci;

#[cfg(test)]
mod test_http;

use std::io::{self, BufRead, Write};
use std::sync::OnceLock;
use std::time::Duration;

use serde_json::{Value, json};

const MAX_RESPONSE_BYTES: u64 = 8 * 1024 * 1024;
const MCP_PROTOCOL_VERSION: &str = "2025-06-18";

#[derive(Debug, PartialEq, Eq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

impl RpcError {
    pub fn internal(message: impl Into<String>) -> Self {
        Self {
            code: -32000,
            message: message.into(),
        }
    }

    pub fn method_not_found(method: &str) -> Self {
        Self {
            code: -32601,
            message: format!("Unknown method {method}"),
        }
    }
}

pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

pub(crate) fn rpc_reply(id: Value, res: Result<Value, RpcError>) -> Value {
    match res {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err(err) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": err.code, "message": err.message},
        }),
    }
}

pub(crate) fn mcp_init(name: &str, params: &Value) -> Value {
    json!({
        "protocolVersion": params["protocolVersion"]
            .as_str()
            .unwrap_or(MCP_PROTOCOL_VERSION),
        "capabilities": {"tools": {}},
        "serverInfo": {
            "name": name,
            "version": env!("CARGO_PKG_VERSION"),
        },
    })
}

pub(crate) fn mcp_tool_result(res: Result<String, String>) -> Value {
    match res {
        Ok(text) => json!({"content": [{"type": "text", "text": text}], "isError": false}),
        Err(err) => json!({"content": [{"type": "text", "text": err}], "isError": true}),
    }
}

/// Dispatches one JSON-RPC 2.0 line; returns `None` for blank lines, bad JSON, or notifications.
pub fn dispatch_line(
    line: &str,
    handle: &mut impl FnMut(&str, &Value) -> Result<Value, RpcError>,
) -> Option<Value> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let msg: Value = serde_json::from_str(trimmed).ok()?;
    let id = msg.get("id")?.clone();
    let method = msg
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let empty = json!({});
    let params = msg.get("params").filter(|v| !v.is_null()).unwrap_or(&empty);
    Some(rpc_reply(id, handle(method, params)))
}

/// Serves line-delimited JSON-RPC 2.0 over stdin/stdout until EOF.
pub fn serve_stdio(mut handle: impl FnMut(&str, &Value) -> Result<Value, RpcError>) {
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        if let Some(reply) = dispatch_line(&line, &mut handle)
            && (serde_json::to_writer(&mut stdout, &reply).is_err()
                || stdout.write_all(b"\n").is_err()
                || stdout.flush().is_err())
        {
            break;
        }
    }
}

fn http_agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .build()
            .into()
    })
}

/// Sends a JSON POST with rustls, no redirects, and status codes returned rather than erred.
pub fn post_json(
    url: &str,
    auth: Option<&str>,
    payload: &Value,
    timeout: Duration,
) -> Result<HttpResponse, String> {
    let bytes = serde_json::to_vec(payload).map_err(|e| e.to_string())?;
    let mut req = http_agent()
        .post(url)
        .config()
        .timeout_global(Some(timeout))
        .build()
        .header("Content-Type", "application/json")
        .header("Accept", "application/json");
    if let Some(auth) = auth {
        req = req.header("Authorization", auth);
    }
    let mut resp = req.send(bytes.as_slice()).map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let body = resp
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE_BYTES)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    Ok(HttpResponse { status, body })
}

/// Parses an RFC 3339 timestamp (`YYYY-MM-DDTHH:MM:SS[.frac](Z|±HH:MM)`) into Unix seconds.
pub fn parse_rfc3339(s: &str) -> Option<i64> {
    let b = s.trim().as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't' | b' ') {
        return None;
    }
    if b[13] != b':' || b[16] != b':' {
        return None;
    }
    let year = parse_u32(&b[0..4])? as i64;
    let month = parse_u32(&b[5..7])?;
    let day = parse_u32(&b[8..10])?;
    let hour = parse_u32(&b[11..13])? as i64;
    let minute = parse_u32(&b[14..16])? as i64;
    let second = parse_u32(&b[17..19])? as i64;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let mut idx = 19;
    if b.get(idx) == Some(&b'.') {
        idx += 1;
        let start = idx;
        while b.get(idx).is_some_and(u8::is_ascii_digit) {
            idx += 1;
        }
        if idx == start {
            return None;
        }
    }
    let tz_secs = match b.get(idx)? {
        b'Z' | b'z' if idx + 1 == b.len() => 0i64,
        sign @ (b'+' | b'-') if idx + 6 == b.len() && b[idx + 3] == b':' => {
            let th = parse_u32(&b[idx + 1..idx + 3])? as i64;
            let tm = parse_u32(&b[idx + 4..idx + 6])? as i64;
            if th > 23 || tm > 59 {
                return None;
            }
            let off = th * 3600 + tm * 60;
            if *sign == b'+' { off } else { -off }
        }
        _ => return None,
    };
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(month);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second - tz_secs)
}

/// Formats Unix seconds as a UTC RFC 3339 timestamp (`YYYY-MM-DDTHH:MM:SSZ`).
pub fn format_rfc3339(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let (hour, minute, second) = (sod / 3600, (sod % 3600) / 60, sod % 60);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let y = y + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn parse_u32(bytes: &[u8]) -> Option<u32> {
    let mut n = 0u32;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        n = n * 10 + u32::from(b - b'0');
    }
    Some(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339_parses_utc_fractional_and_offsets() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_rfc3339("2024-02-29T12:30:45.123Z"),
            Some(1_709_209_845)
        );
        assert_eq!(
            parse_rfc3339("2024-02-29T14:30:45+02:00"),
            Some(1_709_209_845)
        );
        assert_eq!(
            parse_rfc3339("2024-02-29T07:30:45-05:00"),
            Some(1_709_209_845)
        );
        assert_eq!(parse_rfc3339("not-a-date"), None);
        assert_eq!(parse_rfc3339("2024-02-29T12:30:45"), None);
        for ts in [
            "1970-01-01T00:00:00Z",
            "2024-02-29T12:30:45Z",
            "2025-12-31T23:59:59Z",
            "2026-03-01T00:00:00Z",
        ] {
            assert_eq!(format_rfc3339(parse_rfc3339(ts).unwrap()), ts);
        }
    }

    #[test]
    fn dispatch_ignores_notifications_and_returns_errors() {
        let mut h = |method: &str, params: &Value| match method {
            "echo" => Ok(params.clone()),
            _ => Err(RpcError::method_not_found(method)),
        };
        assert_eq!(dispatch_line("", &mut h), None);
        assert_eq!(dispatch_line("not json", &mut h), None);
        assert_eq!(
            dispatch_line(
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                &mut h
            ),
            None
        );
        let ok = dispatch_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"echo","params":{"a":2}}"#,
            &mut h,
        )
        .unwrap();
        assert_eq!(ok, json!({"jsonrpc": "2.0", "id": 1, "result": {"a": 2}}));
        let err = dispatch_line(r#"{"jsonrpc":"2.0","id":2,"method":"nope"}"#, &mut h).unwrap();
        assert_eq!(err["error"]["code"], -32601);
    }
}
