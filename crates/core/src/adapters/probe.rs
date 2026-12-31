use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use semver::Version;
use serde::{Deserialize, Serialize};

use super::{ANTIGRAVITY, CliCommand, Provider, resolve_command};
use crate::backend;
use crate::env::Env;
use crate::error::{Error, Result};
use crate::proc::probe_output as cli_probe;

/// How long `--version` may take when the caller names no deadline.
const CLI_PROBE: Duration = Duration::from_secs(10);

/// The version `exe --version` prints.
pub fn cli_version(provider: &Provider, exe: &Path, env: &Env) -> Result<Version> {
    cli_version_until(provider, exe, env, None)
}

pub fn cli_version_until(
    provider: &Provider,
    exe: &Path,
    env: &Env,
    deadline: Option<Instant>,
) -> Result<Version> {
    let mut cmd = cli_command(provider, exe, env, &["--version"]);
    let left = deadline.map_or(CLI_PROBE, |d| d.saturating_duration_since(Instant::now()));
    let out = cli_probe(&mut cmd, left)
        .map_err(|e| Error::Other(format!("{} --version failed: {e}", provider.name)))?;
    parse_version(&String::from_utf8_lossy(&out.stdout))
        .ok_or_else(|| Error::Other(format!("{} printed no version", exe.display())))
}

fn cli_command(provider: &Provider, exe: &Path, env: &Env, args: &[&str]) -> Command {
    let resolved = resolve_command(exe, env);
    let mut cmd = Command::new(&resolved.program);
    crate::os::group(&mut cmd)
        .args(&resolved.args)
        .args(args)
        .env_clear()
        .envs(crate::proc::env(provider.env, crate::proc::parent(env)))
        .stdin(Stdio::null());
    cmd
}

fn parse_version(text: &str) -> Option<Version> {
    text.split_whitespace().find_map(|w| Version::parse(w).ok())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoginStatus {
    LoggedIn,
    LoggedOut,
    Unknown,
}

pub fn login_probe(
    provider: &Provider,
    cli: &Path,
    env: &Env,
) -> (LoginStatus, Option<backend::Account>, Vec<backend::Limit>) {
    let args: &[&str] = match provider.id {
        "claude" => &["auth", "status", "--json"],
        "codex" => &["login", "status"],
        "antigravity" => &["usage", "--json"],
        _ => return (LoginStatus::Unknown, None, vec![]),
    };
    match cli_probe(
        &mut cli_command(provider, cli, env, args),
        Duration::from_secs(5),
    ) {
        Ok(out) => {
            let status = parse_login_status(provider, out.status.code(), &out.stdout, &out.stderr);
            let account = (provider.id == "claude")
                .then(|| parse_claude_account(&out.stdout))
                .flatten();
            let limits = if provider.id == ANTIGRAVITY.id && out.status.success() {
                parse_antigravity_limits(&out.stdout, crate::os::now_ms()).unwrap_or_default()
            } else {
                vec![]
            };
            (status, account, limits)
        }
        Err(_) => (LoginStatus::Unknown, None, vec![]),
    }
}

pub fn antigravity_usage(
    cli: &CliCommand,
    vars: &[(String, std::ffi::OsString)],
    wait: Duration,
) -> Result<Vec<backend::Limit>> {
    let mut cmd = Command::new(&cli.program);
    crate::os::group(&mut cmd)
        .args(&cli.args)
        .args(["usage", "--json"])
        .env_clear()
        .envs(vars.iter().map(|(k, v)| (k.as_str(), v.as_os_str())))
        .stdin(Stdio::null());
    let out = cli_probe(&mut cmd, wait)?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr);
        let msg = msg.trim();
        return Err(Error::Other(if msg.is_empty() {
            "Antigravity usage exited with an error.".into()
        } else {
            msg.into()
        }));
    }
    parse_antigravity_limits(&out.stdout, crate::os::now_ms())
        .ok_or_else(|| Error::Other("Antigravity usage returned unreadable JSON.".into()))
}

pub fn parse_antigravity_limits(bytes: &[u8], read_at: u64) -> Option<Vec<backend::Limit>> {
    let v: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    if v["status"]
        .as_str()
        .is_some_and(|s| !s.eq_ignore_ascii_case("SUCCESS"))
    {
        return None;
    }
    let root = v
        .get("command")
        .and_then(|c| c.get("data"))
        .or_else(|| v.get("data"))
        .unwrap_or(&v);
    let mut out: Vec<backend::Limit> = vec![];
    if let Some(groups) = root["groups"].as_array() {
        parse_agy_groups(groups, read_at, &mut out);
    }
    if out.is_empty()
        && let Some(buckets) = root["buckets"].as_array()
    {
        for bucket in buckets {
            let disabled = bucket["disabled"] == true;
            let used = if disabled {
                0.0
            } else {
                let Some(used) = agy_used(bucket) else {
                    continue;
                };
                used
            };
            let id = agy_str(bucket, &["bucketId", "id"]).unwrap_or_default();
            let cadence = agy_cadence(bucket);
            let label = agy_str(bucket, &["displayName", "label"]);
            let of = agy_of(label.as_deref().unwrap_or_default(), Some(&id));
            let name = if id.is_empty() || id.to_ascii_lowercase().starts_with("gemini") {
                cadence.or(label).unwrap_or(id)
            } else {
                label.or(cadence).unwrap_or(id)
            };
            push_agy_limit(
                &mut out,
                backend::Limit {
                    name,
                    used,
                    resets: (!disabled).then(|| agy_reset(bucket, read_at)).flatten(),
                    read_at,
                    of,
                    disabled,
                },
            );
        }
    }
    if out.is_empty() {
        let models = root["models"]
            .as_array()
            .or_else(|| root["clientModelConfigs"].as_array())
            .or_else(|| root["cascadeModelConfigData"]["clientModelConfigs"].as_array());
        for model in models.into_iter().flatten() {
            let quota = model
                .get("quotaInfo")
                .or_else(|| model.get("quota_info"))
                .unwrap_or(model);
            let disabled = model["disabled"] == true || quota["disabled"] == true;
            let used = if disabled {
                0.0
            } else {
                let Some(used) = agy_used(quota) else {
                    continue;
                };
                used
            };
            let id = agy_str(model, &["modelId", "id"])
                .or_else(|| agy_str(&model["modelOrAlias"], &["model"]));
            let name = agy_str(model, &["displayName", "label", "name", "modelId", "id"])
                .or_else(|| id.clone())
                .unwrap_or_default();
            let of = agy_of(&name, id.as_deref());
            push_agy_limit(
                &mut out,
                backend::Limit {
                    name,
                    used,
                    resets: (!disabled).then(|| agy_reset(quota, read_at)).flatten(),
                    read_at,
                    of,
                    disabled,
                },
            );
        }
    }
    (!out.is_empty()).then_some(out)
}

fn push_agy_limit(out: &mut Vec<backend::Limit>, mut limit: backend::Limit) {
    limit.name = limit.name.trim().into();
    if !limit.name.is_empty() && !out.iter().any(|l| l.name == limit.name) {
        out.push(limit);
    }
}

fn parse_agy_groups(groups: &[serde_json::Value], read_at: u64, out: &mut Vec<backend::Limit>) {
    let mut used_primary = false;
    for group in groups {
        let Some(buckets) = group["buckets"].as_array() else {
            continue;
        };
        let group_name =
            agy_str(group, &["displayName", "name", "label", "id"]).unwrap_or_default();
        let primary = !used_primary
            && (groups.len() == 1
                || group_name.eq_ignore_ascii_case("gemini")
                || group_name.eq_ignore_ascii_case("gemini models"));
        let before = out.len();
        for bucket in buckets {
            let disabled = bucket["disabled"] == true;
            let used = if disabled {
                0.0
            } else {
                let Some(used) = agy_used(bucket) else {
                    continue;
                };
                used
            };
            let cadence = agy_cadence(bucket);
            let bucket_id = agy_str(bucket, &["bucketId", "id"]);
            let bucket_label = agy_str(bucket, &["displayName", "label", "bucketId", "id"]);
            let mut name = if primary && matches!(cadence.as_deref(), Some("5h" | "Week")) {
                cadence.unwrap_or_default()
            } else if !group_name.is_empty() {
                match cadence.as_deref() {
                    None | Some("Week") => group_name.clone(),
                    Some(w) => format!("{group_name} {w}"),
                }
            } else {
                cadence
                    .or_else(|| bucket_label.clone())
                    .unwrap_or_else(|| "Limit".into())
            };
            if out.iter().any(|l| l.name == name)
                && let Some(suffix) = bucket_label.as_deref()
                && !suffix.eq_ignore_ascii_case(&name)
            {
                name = format!("{name} {suffix}");
            }
            let of = agy_of(&group_name, bucket_id.as_deref());
            push_agy_limit(
                out,
                backend::Limit {
                    name,
                    used,
                    resets: (!disabled).then(|| agy_reset(bucket, read_at)).flatten(),
                    read_at,
                    of,
                    disabled,
                },
            );
        }
        if primary && out[before..].iter().any(|l| !l.disabled) {
            used_primary = true;
        }
    }
}

/// The models a limit counts, by its group's name and its id; `3p` are those of other makers.
fn agy_of(group: &str, id: Option<&str>) -> Vec<String> {
    let said = format!("{} {group}", id.unwrap_or_default()).to_ascii_lowercase();
    ["gemini", "claude", "gpt"]
        .into_iter()
        .filter(|f| said.contains(f) || (said.starts_with("3p") && *f != "gemini"))
        .map(String::from)
        .collect()
}

fn agy_str(v: &serde_json::Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|k| v.get(*k)?.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

fn agy_f64(v: &serde_json::Value, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|k| v.get(*k)?.as_f64())
}

fn agy_used(v: &serde_json::Value) -> Option<f64> {
    if let Some(f) = agy_f64(v, &["remainingFraction", "remaining_fraction"]) {
        return Some((1.0 - f.clamp(0.0, 1.0)) * 100.0);
    }
    if let Some(p) = agy_f64(v, &["remainingPercentage", "remaining_percentage"]) {
        return Some(100.0 - p.clamp(0.0, 100.0));
    }
    if let Some(f) = agy_f64(v, &["usedFraction", "used_fraction"]) {
        return Some(f.clamp(0.0, 1.0) * 100.0);
    }
    agy_f64(v, &["usedPercentage", "used_percentage", "utilization"]).map(|p| p.clamp(0.0, 100.0))
}

fn agy_cadence(v: &serde_json::Value) -> Option<String> {
    for k in ["window", "bucketId", "id", "displayName", "label"] {
        let Some(raw) = v.get(k).and_then(serde_json::Value::as_str) else {
            continue;
        };
        let lower = raw.trim().to_ascii_lowercase();
        if matches!(lower.as_str(), "5h" | "five_hour" | "5-hour")
            || lower.ends_with("-5h")
            || lower.ends_with("_5h")
        {
            return Some("5h".into());
        }
        if matches!(lower.as_str(), "weekly" | "week" | "7d" | "seven_day")
            || lower.ends_with("-weekly")
            || lower.ends_with("_weekly")
        {
            return Some("Week".into());
        }
    }
    agy_str(v, &["window"])
}

fn agy_reset(v: &serde_json::Value, read_at: u64) -> Option<u64> {
    for k in ["resetTime", "reset_time", "resetsAt", "resets_at"] {
        if let Some(s) = v.get(k).and_then(serde_json::Value::as_str)
            && let Some(ms) = crate::utc::rfc3339_ms(s)
        {
            return (ms > 0).then_some(ms as u64);
        }
        if let Some(n) = v.get(k).and_then(serde_json::Value::as_u64)
            && n > 0
        {
            return Some(if n > 10_000_000_000 {
                n
            } else {
                n.saturating_mul(1000)
            });
        }
    }
    agy_f64(v, &["resetsInSeconds", "resets_in_seconds"])
        .filter(|&s| s.is_finite() && s > 0.0)
        .map(|s| read_at.saturating_add((s * 1000.0) as u64))
}

fn parse_claude_account(stdout: &[u8]) -> Option<backend::Account> {
    let v: serde_json::Value = serde_json::from_slice(stdout).ok()?;
    let has = ["email", "subscriptionType", "apiProvider", "apiKeySource"]
        .iter()
        .any(|k| v.get(*k).is_some_and(|f| !f.is_null()));
    (v["loggedIn"] == true && has).then(|| crate::claude::account(&v))
}

fn parse_login_status(
    provider: &Provider,
    code: Option<i32>,
    stdout: &[u8],
    stderr: &[u8],
) -> LoginStatus {
    use LoginStatus::{LoggedIn, LoggedOut, Unknown};

    let says = |text: &str| {
        [stdout, stderr]
            .iter()
            .any(|bytes| String::from_utf8_lossy(bytes).contains(text))
    };
    match (provider.id, code) {
        ("claude", Some(_)) => match serde_json::from_slice::<serde_json::Value>(stdout)
            .ok()
            .and_then(|value| value["loggedIn"].as_bool())
        {
            Some(true) => LoggedIn,
            Some(false) => LoggedOut,
            None => Unknown,
        },
        ("codex" | "antigravity", Some(0)) => LoggedIn,
        ("codex", _) if says("Not logged in") => LoggedOut,
        ("antigravity", _) if says("Please sign in") => LoggedOut,
        _ => Unknown,
    }
}

/// The login as a line to type into the terminal's shell, with the CLI found in place of its name.
pub fn login(provider: &Provider, cli: &Path) -> String {
    let quote = |s: &str| match cfg!(windows) {
        true => format!("'{}'", s.replace('\'', "''")),
        false => format!("'{}'", s.replace('\'', r"'\''")),
    };
    let mut line = quote(&cli.to_string_lossy());
    if cfg!(windows) {
        line.insert_str(0, "& ");
    }
    for arg in &provider.login[1..] {
        line.push(' ');
        line.push_str(arg);
    }
    line
}

/// The provider's installer as a line for this OS's shell.
pub fn installer(provider: &Provider) -> &'static str {
    provider.installer[usize::from(cfg!(windows))]
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::adapters::{CLAUDE, CODEX};

    #[test]
    fn a_hung_cli_version_fails_at_its_deadline_naming_the_cli() {
        let dir = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        let (exe, env) = {
            let exe = dir.path().join("hung");
            fs::write(&exe, "#!/bin/sh\nexec /bin/sleep 60\n").unwrap();
            fs::set_permissions(&exe, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            (exe, Env::default())
        };
        #[cfg(windows)]
        let (exe, env) = {
            let exe = dir.path().join("hung.cmd");
            fs::write(&exe, "@ping -n 60 127.0.0.1 >nul\r\n").unwrap();
            (exe, Env::from_process(None))
        };
        let until = Instant::now() + crate::testutil::scaled(Duration::from_millis(300));
        let e = cli_version_until(&CLAUDE, &exe, &env, Some(until)).unwrap_err();
        assert!(e.to_string().contains("Claude"), "{e}");
    }

    #[cfg(unix)]
    #[test]
    fn a_timed_out_probe_kills_a_descendant_holding_its_pipe() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("child");
        let mut cmd = Command::new("sh");
        crate::os::group(&mut cmd)
            .args(["-c", "sleep 60 & echo $! > \"$1\"", "probe"])
            .arg(&file);
        assert!(cli_probe(&mut cmd, crate::testutil::scaled(Duration::from_secs(2))).is_err());
        let pid = fs::read_to_string(file).unwrap();
        let until = Instant::now() + crate::testutil::scaled(Duration::from_secs(10));
        loop {
            let out = Command::new("ps")
                .args(["-o", "stat=", "-p", pid.trim()])
                .output()
                .unwrap();
            let state = String::from_utf8_lossy(&out.stdout);
            if state.trim().is_empty() || state.trim_start().starts_with('Z') {
                break;
            }
            assert!(
                Instant::now() < until,
                "probe descendant is still running: {state}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_timed_out_probe_kills_a_descendant_holding_its_pipe_on_windows() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("child");
        let script = dir.path().join("probe.ps1");
        fs::write(
            &script,
            format!(
                "$p = Start-Process -NoNewWindow -PassThru -FilePath powershell \
                 -ArgumentList '-NoProfile','-Command','Start-Sleep 60'\r\n\
                 $p.Id | Set-Content -LiteralPath '{0}.tmp'\r\n\
                 Move-Item -LiteralPath '{0}.tmp' -Destination '{0}'\r\n",
                file.display()
            ),
        )
        .unwrap();
        let mut cmd = Command::new("powershell");
        crate::os::group(&mut cmd).args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            script.to_str().unwrap(),
        ]);
        // PowerShell takes seconds to begin beside other tests.
        assert!(cli_probe(&mut cmd, crate::testutil::scaled(Duration::from_secs(8))).is_err());
        let pid: u32 = fs::read_to_string(&file).unwrap().trim().parse().unwrap();
        crate::testutil::eventually("probe descendant is still running", || {
            !crate::testutil::alive(pid)
        });
    }

    #[test]
    fn a_cli_version_is_the_first_word_that_parses() {
        assert_eq!(
            parse_version("2.1.322 (Claude Agent)\n"),
            Some(Version::parse("2.1.322").unwrap())
        );
        assert_eq!(
            parse_version("codex-cli 0.166.0"),
            Some(Version::parse("0.166.0").unwrap())
        );
        assert_eq!(parse_version("command not found"), None);
    }

    #[test]
    fn login_status_uses_claudes_json_and_codexs_exit_code_and_output() {
        use LoginStatus::{LoggedIn, LoggedOut, Unknown};

        assert_eq!(
            parse_login_status(&CLAUDE, Some(0), br#"{"loggedIn":true}"#, b""),
            LoggedIn
        );
        assert_eq!(parse_claude_account(br#"{"loggedIn":true}"#), None);
        assert_eq!(
            parse_claude_account(br#"{"loggedIn":true,"email":"a@b.c","subscriptionType":"max"}"#),
            Some(backend::Account {
                plan: "Claude Max".into(),
                email: Some("a@b.c".into()),
            })
        );
        assert_eq!(
            parse_claude_account(br#"{"loggedIn":false,"email":"a@b.c"}"#),
            None
        );
        assert_eq!(
            parse_login_status(&CLAUDE, Some(1), br#"{"loggedIn":false}"#, b""),
            LoggedOut
        );
        for stdout in ["invalid JSON", "{}", r#"{"loggedIn":"false"}"#] {
            assert_eq!(
                parse_login_status(&CLAUDE, Some(0), stdout.as_bytes(), b""),
                Unknown
            );
        }
        assert_eq!(parse_login_status(&CODEX, Some(0), b"", b""), LoggedIn);
        assert_eq!(
            parse_login_status(&CODEX, Some(1), b"", b"Not logged in\n"),
            LoggedOut
        );
        assert_eq!(
            parse_login_status(&CODEX, Some(1), b"Not logged in\n", b""),
            LoggedOut
        );
        assert_eq!(
            parse_login_status(&CODEX, Some(1), b"", b"Error loading configuration"),
            Unknown
        );
        assert_eq!(
            parse_login_status(&ANTIGRAVITY, Some(0), br#"{"status":"SUCCESS"}"#, b""),
            LoggedIn
        );
        let out = b"Error: Please sign in to view account usage.\n";
        assert_eq!(
            parse_login_status(&ANTIGRAVITY, Some(1), b"", out),
            LoggedOut
        );
        assert_eq!(
            parse_login_status(&ANTIGRAVITY, Some(1), b"", b"timeout"),
            Unknown
        );
        assert_eq!(parse_login_status(&CODEX, None, b"", b""), Unknown);
    }

    #[test]
    fn the_login_runs_the_found_cli_with_the_manifests_arguments() {
        let line = login(&CLAUDE, Path::new("/a b/it's/claude"));
        match cfg!(windows) {
            true => assert_eq!(line, "& '/a b/it''s/claude' /login"),
            false => assert_eq!(line, r"'/a b/it'\''s/claude' /login"),
        }
        assert!(login(&CODEX, Path::new("codex")).ends_with("'codex' login"));
    }

    #[test]
    fn antigravity_usage_parser_handles_groups_buckets_and_model_quotas() {
        let now = 1_700_000_000_000u64;
        let grouped = br#"{
            "status": "SUCCESS",
            "groups": [
                {
                    "displayName": "Gemini Models",
                    "buckets": [
                        {"bucketId": "gemini-5h", "window": "5h", "remainingFraction": 0.69, "resetTime": "2026-12-16T15:00:00Z"},
                        {"bucketId": "gemini-weekly", "window": "weekly", "remainingFraction": 0.53, "resetTime": "2026-12-21T08:00:00Z"}
                    ]
                },
                {
                    "displayName": "Claude and GPT models",
                    "buckets": [
                        {"bucketId": "3p-5h", "window": "5h", "remainingFraction": 1.0, "resetTime": "1970-01-01T00:00:00Z"},
                        {"bucketId": "3p-weekly", "window": "weekly", "remainingFraction": 0.75, "resetsInSeconds": 3600}
                    ]
                }
            ]
        }"#;
        let limits = parse_antigravity_limits(grouped, now).unwrap();
        assert_eq!(limits.len(), 4);
        assert_eq!(limits[0].name, "5h");
        assert!((limits[0].used - 31.0).abs() < 1e-6);
        assert!(limits[0].resets.is_some());
        assert_eq!(limits[1].name, "Week");
        assert!((limits[1].used - 47.0).abs() < 1e-6);
        assert_eq!(limits[2].name, "Claude and GPT models 5h");
        assert_eq!(limits[2].resets, None);
        assert_eq!(limits[3].name, "Claude and GPT models");
        assert!((limits[3].used - 25.0).abs() < 1e-6);
        assert_eq!(limits[3].resets, Some(now + 3_600_000));

        let wrapped = br#"{
            "command": {
                "data": {
                    "groups": [{
                        "name": "Gemini",
                        "buckets": [
                            {"id": "gemini-weekly", "remaining_fraction": 0.8, "reset_time": "2026-12-21T08:00:00Z"}
                        ]
                    }]
                }
            }
        }"#;
        let limits = parse_antigravity_limits(wrapped, now).unwrap();
        assert_eq!(limits.len(), 1);
        assert_eq!(limits[0].name, "Week");
        assert!((limits[0].used - 20.0).abs() < 1e-6);

        let models = br#"{
            "status": "SUCCESS",
            "clientModelConfigs": [
                {"label": "Gemini 4 Neon", "quotaInfo": {"remainingFraction": 0.4, "resetTime": "2026-12-16T15:00:00Z"}},
                {"label": "Gemini 4 Hydrogen", "quotaInfo": {"remainingFraction": 0.9}}
            ]
        }"#;
        let limits = parse_antigravity_limits(models, now).unwrap();
        assert_eq!(limits.len(), 2);
        assert_eq!(limits[0].name, "Gemini 4 Neon");
        assert!((limits[0].used - 60.0).abs() < 1e-6);
        assert_eq!(limits[1].name, "Gemini 4 Hydrogen");
        assert!((limits[1].used - 10.0).abs() < 1e-6);

        assert_eq!(
            parse_antigravity_limits(br#"{"status":"ERROR"}"#, now),
            None
        );
        assert_eq!(parse_antigravity_limits(br#"{}"#, now), None);
        assert_eq!(
            parse_antigravity_limits(br#"{"status":"SUCCESS","groups":[]}"#, now),
            None
        );
        assert_eq!(parse_antigravity_limits(b"not json", now), None);

        // Non-primary group with colliding weekly + unlabelled buckets and duplicate bucket names.
        let dup_groups = br#"{
            "status": "SUCCESS",
            "groups": [
                {
                    "displayName": "Gemini Models",
                    "buckets": [{"bucketId": "gemini-5h", "window": "5h", "remainingFraction": 0.5}]
                },
                {
                    "displayName": "Claude and GPT models",
                    "buckets": [
                        {"bucketId": "3p-weekly", "window": "weekly", "remainingFraction": 0.75},
                        {"bucketId": "3p-extra", "remainingFraction": 0.6},
                        {"remainingFraction": 0.4}
                    ]
                }
            ]
        }"#;
        let limits = parse_antigravity_limits(dup_groups, now).unwrap();
        let names: Vec<_> = limits.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "5h",
                "Claude and GPT models",
                "Claude and GPT models 3p-extra"
            ]
        );

        let dup_buckets = br#"{
            "buckets": [
                {"bucketId": "gemini-5h", "remainingFraction": 0.8},
                {"bucketId": "gemini-5h", "remainingFraction": 0.2},
                {"displayName": "Flash", "remainingFraction": 0.9},
                {"displayName": "Flash", "remainingFraction": 0.1}
            ]
        }"#;
        let limits = parse_antigravity_limits(dup_buckets, now).unwrap();
        let names: Vec<_> = limits.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["5h", "Flash"]);
    }

    #[test]
    fn antigravity_1_6_3_usage_skips_disabled_and_scopes_model_groups() {
        let raw = br#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.3,"reset_time":"2026-12-25T09:31:08Z"},{"id":"gemini-5h","window":"5h","remaining_fraction":0.99,"reset_time":"2026-12-23T23:34:43Z"}]},{"name":"Claude and GPT models","buckets":[{"id":"3p-weekly","window":"weekly","remaining_fraction":0,"reset_time":"2026-12-25T09:03:16Z"},{"id":"3p-5h","window":"5h","disabled":true,"remaining_fraction":1}]}]}}}"#;
        let read_at = crate::utc::rfc3339_ms("2026-12-23T19:00:00Z").unwrap() as u64;
        let limits = parse_antigravity_limits(raw, read_at).unwrap();
        let active: Vec<_> = limits.iter().filter(|l| !l.disabled).collect();
        assert_eq!(active.len(), 3);
        assert_eq!(active[0].name, "Week");
        assert_eq!(active[0].of, ["gemini"]);
        assert!((active[0].used - 70.0).abs() < 1e-6);
        assert_eq!(active[1].name, "5h");
        assert_eq!(active[1].of, ["gemini"]);
        assert!((active[1].used - 1.0).abs() < 1e-6);
        assert_eq!(active[2].name, "Claude and GPT models");
        assert_eq!(active[2].of, ["claude", "gpt"]);
        assert!((active[2].used - 100.0).abs() < 1e-6);
        let disabled: Vec<_> = limits.iter().filter(|l| l.disabled).collect();
        assert_eq!(disabled.len(), 1);
        assert_eq!(disabled[0].name, "Claude and GPT models 5h");

        let mut saved = vec![backend::Limit {
            name: "Claude and GPT models 5h".into(),
            used: 90.0,
            resets: None,
            read_at: read_at - 1,
            of: vec!["claude".into(), "gpt".into()],
            disabled: false,
        }];
        assert!(crate::limits::merge(&mut saved, &limits));
        assert_eq!(
            saved.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
            ["Week", "5h", "Claude and GPT models"]
        );
        assert!(!crate::limits::used_up(
            &limits,
            Some("gemini-4-neon"),
            read_at
        ));
        assert!(!crate::limits::used_up(&limits, None, read_at));
        assert!(crate::limits::used_up(
            &limits,
            Some("claude-opus-5-6"),
            read_at
        ));
        assert!(crate::limits::used_up(
            &limits,
            Some("gpt-6.2-sol"),
            read_at
        ));
    }
}
