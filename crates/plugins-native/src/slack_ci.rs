//! Slack CI webhook hook binary (`detached-slack-ci`).

use std::io::Read;
use std::time::Duration;

use serde_json::{Value, json};

use crate::post_json;

const TIMEOUT: Duration = Duration::from_secs(10);

pub fn run_with(webhook: &str, stdin: &[u8]) -> Result<Value, String> {
    let webhook = webhook.trim();
    if webhook.is_empty() {
        return Err("SLACK_WEBHOOK_URL is not set".into());
    }
    let ev: Value =
        serde_json::from_slice(stdin).map_err(|e| format!("Invalid event JSON: {e}"))?;
    let pipeline = ev
        .get("pipeline")
        .filter(|v| v.is_object())
        .ok_or_else(|| "Event is missing pipeline".to_owned())?;
    let id = json_id(pipeline.get("id")).ok_or_else(|| "Pipeline is missing id".to_owned())?;
    let jobs: Vec<&str> = pipeline["failedJobs"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter_map(|j| j["name"].as_str())
        .collect();
    let jobs = if jobs.is_empty() {
        "unknown".to_owned()
    } else {
        jobs.join(", ")
    };
    let sha: String = ev["sha"]
        .as_str()
        .unwrap_or_default()
        .chars()
        .take(7)
        .collect();
    let repo = ev["repoName"].as_str().unwrap_or_default();
    let branch = ev["branch"].as_str().unwrap_or_default();
    let url = pipeline["url"].as_str().unwrap_or_default();
    let text =
        format!(":red_circle: *{repo}* `{branch}` (`{sha}`) failed in {jobs}: <{url}|#{id}>");
    let resp = post_json(webhook, None, &json!({"text": text}), TIMEOUT)
        .map_err(|e| format!("Slack webhook failed: {e}"))?;
    if !(200..300).contains(&resp.status) {
        let body = String::from_utf8_lossy(&resp.body);
        let detail = body.trim();
        return Err(if detail.is_empty() {
            format!("Slack webhook failed with HTTP {}", resp.status)
        } else {
            format!("Slack webhook failed with HTTP {}: {detail}", resp.status)
        });
    }
    Ok(json!({
        "notice": {
            "level": "info",
            "title": format!("Notified Slack for #{id}"),
            "url": (!url.is_empty()).then_some(url),
        }
    }))
}

pub fn run() -> i32 {
    let webhook = std::env::var("SLACK_WEBHOOK_URL").unwrap_or_default();
    let mut stdin = Vec::new();
    if let Err(e) = std::io::stdin().read_to_end(&mut stdin) {
        eprintln!("Failed to read stdin: {e}");
        return 1;
    }
    match run_with(&webhook, &stdin) {
        Ok(notice) => {
            println!("{notice}");
            0
        }
        Err(err) => {
            eprintln!("{err}");
            1
        }
    }
}

fn json_id(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_http::FakeServer;

    #[test]
    fn posts_same_slack_payload_and_returns_notice() {
        let srv = FakeServer::start(|_| (200, "ok".into()));
        let event = json!({
            "repoName": "detached",
            "branch": "release/0.10",
            "sha": "0123456789abcdef",
            "pipeline": {
                "id": 42,
                "url": "https://ci.example/pipelines/42",
                "failedJobs": [
                    {"name": "clippy"},
                    {"name": "ui-tests"},
                ]
            }
        });
        let notice = run_with(
            &format!("{}/services/T/B/X", srv.base_url),
            &serde_json::to_vec(&event).unwrap(),
        )
        .unwrap();
        assert_eq!(
            notice,
            json!({
                "notice": {
                    "level": "info",
                    "title": "Notified Slack for #42",
                    "url": "https://ci.example/pipelines/42",
                }
            })
        );
        let reqs = srv.taken();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].method, "POST");
        assert_eq!(reqs[0].path, "/services/T/B/X");
        let sent: Value = serde_json::from_str(&reqs[0].body).unwrap();
        assert_eq!(
            sent,
            json!({
                "text": ":red_circle: *detached* `release/0.10` (`0123456`) failed in clippy, ui-tests: <https://ci.example/pipelines/42|#42>"
            })
        );

        let missing = run_with("", b"{}").unwrap_err();
        assert!(missing.contains("SLACK_WEBHOOK_URL"));

        let fail_srv = FakeServer::start(|_| (500, "invalid_payload".into()));
        let err = run_with(&fail_srv.base_url, &serde_json::to_vec(&event).unwrap()).unwrap_err();
        assert!(
            err.contains("500") && err.contains("invalid_payload"),
            "{err}"
        );
    }
}
