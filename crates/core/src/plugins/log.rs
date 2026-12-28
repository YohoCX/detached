//! Per-plugin 256 KB ring log in the cache directory, with secret redaction.

use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::Scope;
use crate::error::Result;
use crate::logger;
use crate::state::AppState;

pub const MAX_BYTES: usize = 256 * 1024;

#[derive(Default)]
pub(crate) struct Locks {
    files: Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>,
    noted: Mutex<HashSet<PathBuf>>,
}

impl Locks {
    fn get(&self, path: &Path) -> Arc<Mutex<()>> {
        self.files
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(path.to_path_buf())
            .or_default()
            .clone()
    }
}

/// Path to the plugins scan log in the cache directory.
pub fn scan_path(state: &AppState) -> PathBuf {
    state.cache_dir.join("plugins").join("plugins.log")
}

/// Path to `(scope, id)`'s log file in the cache directory.
pub fn path(state: &AppState, scope: &Scope, id: &str) -> PathBuf {
    let root = state.cache_dir.join("plugins");
    match scope {
        Scope::Global => root.join("global").join(format!("{id}.log")),
        Scope::Workspace(ws) => root.join("workspaces").join(ws).join(format!("{id}.log")),
    }
}

pub fn read(state: &AppState, scope: &Scope, id: &str) -> Result<String> {
    super::id(id)?;
    if let Scope::Workspace(ws) = scope {
        super::id(ws)?;
    }
    let path = path(state, scope, id);
    let lock = state.plugin_logs.get(&path);
    let _guard = lock.lock().unwrap();
    match fs::read(&path) {
        Ok(bytes) => Ok(String::from_utf8_lossy(trim_ring(&bytes, MAX_BYTES)).into_owned()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn clear(state: &AppState, scope: &Scope, id: &str) {
    let path = path(state, scope, id);
    let lock = state.plugin_logs.get(&path);
    let _guard = lock.lock().unwrap();
    let _ = fs::remove_file(&path);
}

pub(crate) fn redactions(state: &AppState, scope: &Scope, id: &str) -> Vec<String> {
    let Ok(stored) = crate::secrets::plugin_values(state, scope, id) else {
        return Vec::new();
    };
    crate::processes::redactions(stored.values().map(String::as_str))
}

pub(crate) fn line(state: &AppState, scope: &Scope, id: &str, text: &str, redact: &[String]) {
    let clean = crate::processes::redact_str(text, redact);
    write_line(state, &path(state, scope, id), &clean);
}

/// A failure, which goes to the log file of the app too.
pub(crate) fn failed(state: &AppState, scope: &Scope, id: &str, text: &str, redact: &[String]) {
    line(state, scope, id, text, redact);
    tell(id, text, redact);
}

/// To the log file of the app alone. Without times, or a repeat is not known as one.
pub(crate) fn tell(id: &str, text: &str, redact: &[String]) {
    let clean = crate::processes::redact_str(text, redact);
    logger::again("plugin", format!("{id}: {clean}"));
}

pub(crate) fn note_once(state: &AppState, key: PathBuf, text: &str) {
    if !state
        .plugin_logs
        .noted
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key)
    {
        return;
    }
    write_line(state, &scan_path(state), text);
}

fn write_line(state: &AppState, path: &Path, text: &str) {
    let ts = crate::utc::format_hms(crate::os::now());
    let formatted = format!("[{ts}] {text}\n");
    let lock = state.plugin_logs.get(path);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let _ = append_ring(path, formatted.as_bytes(), MAX_BYTES);
}

pub(crate) fn append_plain(state: &AppState, scope: &Scope, id: &str, text: &str) -> Result<()> {
    super::id(id)?;
    if let Scope::Workspace(ws) = scope {
        super::id(ws)?;
    }
    let redact = redactions(state, scope, id);
    let clean = crate::processes::redact_str(text, &redact).replace(['\r', '\n'], " ");
    let mut formatted = clean.into_bytes();
    formatted.push(b'\n');
    let path = path(state, scope, id);
    let lock = state.plugin_logs.get(&path);
    let _guard = lock.lock().unwrap();
    append_ring(&path, &formatted, MAX_BYTES)
}

pub(crate) fn sink(state: &AppState, scope: &Scope, id: &str) -> crate::proc::StderrSink {
    let path = path(state, scope, id);
    let lock = state.plugin_logs.get(&path);
    Box::new(move |bytes: &[u8]| {
        let _guard = lock.lock().unwrap();
        let _ = append_ring(&path, bytes, MAX_BYTES);
    })
}

fn append_ring(path: &Path, data: &[u8], max: usize) -> Result<()> {
    if data.is_empty() || max == 0 {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let existing = fs::metadata(path).map(|m| m.len() as usize).unwrap_or(0);
    // Append in place up to 2x before compacting back to max.
    if existing.saturating_add(data.len()) <= max.saturating_mul(2) {
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        file.write_all(data)?;
        return Ok(());
    }
    let kept = if data.len() >= max {
        trim_ring(data, max).to_vec()
    } else {
        let mut buf = fs::read(path).unwrap_or_default();
        buf.extend_from_slice(data);
        trim_ring(&buf, max).to_vec()
    };
    crate::store::atomic(path, &kept)
}

fn trim_ring(bytes: &[u8], max: usize) -> &[u8] {
    if bytes.len() <= max {
        return bytes;
    }
    let mut start = bytes.len() - max;
    while start < bytes.len() && (bytes[start] & 0xC0) == 0x80 {
        start += 1;
    }
    if let Some(nl) = bytes[start..].iter().position(|&b| b == b'\n')
        && start + nl + 1 < bytes.len()
    {
        start += nl + 1;
    }
    &bytes[start..]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;
    use crate::secrets;

    #[test]
    fn ring_caps_at_256kb_and_keeps_newest_complete_lines() {
        let sb = Sandbox::new();
        let file = path(&sb.state, &Scope::Global, "demo");
        assert!(file.starts_with(&sb.state.cache_dir));

        for i in 0..4000 {
            let entry = format!("line-{i:04}: {}\n", "x".repeat(80));
            append_ring(&file, entry.as_bytes(), MAX_BYTES).unwrap();
        }
        let content = read(&sb.state, &Scope::Global, "demo").unwrap();
        assert!(content.len() <= MAX_BYTES, "len={}", content.len());
        assert!(content.len() > MAX_BYTES - 512, "len={}", content.len());
        assert!(!content.contains("line-0000:"), "oldest line should wrap");
        assert!(
            content.contains("line-3999:"),
            "newest line must be retained"
        );
        // Every retained line starts cleanly after a newline boundary.
        let first_line = content.lines().next().unwrap();
        assert!(first_line.starts_with("line-"), "first={first_line:?}");
    }

    #[test]
    fn ring_appends_past_max_and_rotates_at_2x() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("rot.log");
        let max = 1024;
        let line = format!("{}\n", "a".repeat(63));

        for _ in 0..24 {
            append_ring(&file, line.as_bytes(), max).unwrap();
        }
        assert_eq!(fs::metadata(&file).unwrap().len() as usize, 24 * 64);

        for _ in 0..9 {
            append_ring(&file, line.as_bytes(), max).unwrap();
        }
        let len = fs::metadata(&file).unwrap().len() as usize;
        assert!(len <= max, "len={len}");
        assert!(len >= max - 64, "len={len}");
    }

    #[test]
    fn ring_preserves_utf8_boundaries_on_wrap() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("utf8.log");
        // Single multi-byte line larger than max forces mid-line truncation.
        let chunk = "€".repeat(40);
        append_ring(&file, chunk.as_bytes(), 32).unwrap();
        let raw = fs::read(&file).unwrap();
        assert!(raw.len() <= 32);
        assert!(std::str::from_utf8(&raw).is_ok());
    }

    #[test]
    fn log_lines_redact_plugin_secrets_per_scope() {
        let sb = Sandbox::new();
        let ws = sb.state.save_workspace("W".into(), None).unwrap();
        let global_secret = "global-top-secret-1234";
        let ws_secret = "workspace-top-secret-5678";
        secrets::save_plugin(
            &sb.state,
            &Scope::Global,
            "demo",
            &[("TOKEN".into(), Some(global_secret.into()))],
        )
        .unwrap();
        secrets::save_plugin(
            &sb.state,
            &Scope::Workspace(ws.clone()),
            "demo",
            &[("TOKEN".into(), Some(ws_secret.into()))],
        )
        .unwrap();

        let r_global = redactions(&sb.state, &Scope::Global, "demo");
        let r_ws = redactions(&sb.state, &Scope::Workspace(ws.clone()), "demo");
        let said = crate::testutil::logged();
        let text = format!("refused {global_secret}");
        failed(&sb.state, &Scope::Global, "demo", &text, &r_global);
        let said = said();
        assert!(said.contains(" warn  plugin  demo: refused "), "{said}");
        assert!(!said.contains(global_secret));
        line(
            &sb.state,
            &Scope::Global,
            "demo",
            &format!("auth header Bearer {global_secret}"),
            &r_global,
        );
        line(
            &sb.state,
            &Scope::Workspace(ws.clone()),
            "demo",
            &format!("auth header Bearer {ws_secret}"),
            &r_ws,
        );

        let g = read(&sb.state, &Scope::Global, "demo").unwrap();
        let w = read(&sb.state, &Scope::Workspace(ws.clone()), "demo").unwrap();
        assert!(g.contains("Bearer [redacted]"), "{g}");
        assert!(!g.contains(global_secret), "{g}");
        assert!(w.contains("Bearer [redacted]"), "{w}");
        assert!(!w.contains(ws_secret), "{w}");
        assert_ne!(
            path(&sb.state, &Scope::Global, "demo"),
            path(&sb.state, &Scope::Workspace(ws), "demo")
        );
    }
}
