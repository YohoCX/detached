//! Startup retention pruning for the refs an older Detached's plans left, ended Council runs, and expired disk caches.

use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::council::record::{self as council_record, Event as CouncilEvent};
use crate::git::runner::{Kind, out};
use crate::git::{git_common_dir, locked};
use crate::state::AppState;
use crate::store;

pub const LOOP_REF_TTL: Duration = Duration::from_secs(7 * 86_400);
pub const COUNCIL_RUN_TTL: Duration = Duration::from_secs(90 * 86_400);
pub const PLUGIN_TMP_TTL: Duration = Duration::from_secs(24 * 3600);
pub const GATE_LOG_TTL: Duration = Duration::from_secs(7 * 86_400);

const LOOP_REFS: &str = "refs/detached/loop/";

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub loop_refs: usize,
    pub council_runs: usize,
    pub avatars: usize,
    pub plugin_temps: usize,
    pub gate_logs: usize,
}

fn expired(mtime: SystemTime, now: SystemTime, ttl: Duration) -> bool {
    now.duration_since(mtime).is_ok_and(|age| age >= ttl)
}

/// Prunes expired local caches, the refs of old plans, and ended Council run folders as of `now`.
pub fn prune_at(core: &AppState, now: SystemTime) -> Report {
    let mut report = Report {
        avatars: prune_avatars(&core.cache_dir, now),
        plugin_temps: prune_plugin_temps(&core.cache_dir, now),
        gate_logs: prune_gate_logs(&core.data_dir, now),
        ..Report::default()
    };
    let env = core.env();
    let mut seen = HashSet::new();
    for repo in core.all_repos() {
        if repo.read_only {
            continue;
        }
        let path = Path::new(&repo.path);
        let Ok(common) = git_common_dir(&env, path) else {
            continue;
        };
        let common = crate::os::canonical(&common).unwrap_or(common);
        if !seen.insert(common.clone()) {
            continue;
        }
        report.loop_refs += prune_loop_refs(core, path, &common, now);
        report.council_runs += prune_council_runs(&common, now);
    }
    report
}

fn prune_avatars(cache_dir: &Path, now: SystemTime) -> usize {
    let dir = cache_dir.join("jira-avatars");
    if store::no_links(&dir).is_err() {
        return 0;
    }
    let Ok(entries) = fs::read_dir(&dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        if entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|mtime| expired(mtime, now, crate::jira::AVATAR_TTL))
            && fs::remove_file(entry.path()).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

fn prune_plugin_temps(cache_dir: &Path, now: SystemTime) -> usize {
    let dir = cache_dir.join("plugins");
    if store::no_links(&dir).is_err() {
        return 0;
    }
    let Ok(entries) = fs::read_dir(&dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        if !entry.file_name().to_string_lossy().contains('.') {
            continue;
        }
        if entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|mtime| expired(mtime, now, PLUGIN_TMP_TTL))
            && fs::remove_dir_all(entry.path()).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

fn prune_gate_logs(data_dir: &Path, now: SystemTime) -> usize {
    let root = data_dir.join("gate-logs");
    if store::no_links(&root).is_err() {
        return 0;
    }
    let Ok(repos) = fs::read_dir(&root) else {
        return 0;
    };
    let mut removed = 0;
    for repo in repos.flatten() {
        if !repo.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let dir = repo.path();
        let keep = fs::read(dir.join("latest.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .and_then(|v| v["log_id"].as_str().map(str::to_owned));
        let Ok(files) = fs::read_dir(&dir) else {
            continue;
        };
        for file in files.flatten() {
            if !file.file_type().is_ok_and(|t| t.is_file()) {
                continue;
            }
            let name = file.file_name();
            let name = name.to_string_lossy();
            if name == "latest.json" || keep.as_deref() == Some(name.as_ref()) {
                continue;
            }
            if !["gate-", ".gate-", "dispatch-"]
                .iter()
                .any(|prefix| name.starts_with(prefix))
            {
                continue;
            }
            if file
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|mtime| expired(mtime, now, GATE_LOG_TTL))
                && fs::remove_file(file.path()).is_ok()
            {
                removed += 1;
            }
        }
        let _ = fs::remove_dir(&dir);
    }
    removed
}

fn prune_council_runs(common: &Path, now: SystemTime) -> usize {
    let mut removed = 0;
    let detached = common.join("detached");
    for root in [detached.join("council"), detached.join("panels")] {
        if store::no_links(&root).is_err() {
            continue;
        }
        let Ok(tasks) = fs::read_dir(&root) else {
            continue;
        };
        for task in tasks.flatten() {
            if !task.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let task_dir = task.path();
            let Ok(runs) = fs::read_dir(&task_dir) else {
                continue;
            };
            for run in runs.flatten() {
                if !run.file_type().is_ok_and(|t| t.is_dir()) {
                    continue;
                }
                let run_dir = run.path();
                let log = run_dir.join("events.jsonl");
                let Ok(meta) = fs::symlink_metadata(&log) else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                let Ok(mtime) = meta.modified() else {
                    continue;
                };
                if !expired(mtime, now, COUNCIL_RUN_TTL) {
                    continue;
                }
                let Ok(events) = council_record::read(&run_dir) else {
                    continue;
                };
                if events
                    .iter()
                    .any(|(_, e)| matches!(e, CouncilEvent::RunEnded(_)))
                    && fs::remove_dir_all(&run_dir).is_ok()
                {
                    removed += 1;
                }
            }
            let _ = fs::remove_dir(&task_dir);
        }
    }
    removed
}

fn has_loop_refs(common: &Path) -> bool {
    if common.join("reftable").is_dir() {
        return true;
    }
    let loose = common.join("refs").join("detached").join("loop");
    if fs::read_dir(&loose).is_ok_and(|mut d| d.next().is_some()) {
        return true;
    }
    match fs::read(common.join("packed-refs")) {
        Ok(bytes) => bytes
            .windows(LOOP_REFS.len())
            .any(|w| w == LOOP_REFS.as_bytes()),
        Err(e) if e.kind() == ErrorKind::NotFound => false,
        Err(_) => true,
    }
}

struct LoopPlanRefs {
    has_active: bool,
    keep: Vec<String>,
    expired: Vec<(String, PathBuf)>,
}

fn collect_loop_plan_refs(common: &Path, now: SystemTime) -> LoopPlanRefs {
    let mut info = LoopPlanRefs {
        has_active: false,
        keep: Vec::new(),
        expired: Vec::new(),
    };
    let dir = common.join("detached").join("loop");
    if store::no_links(&dir).is_err() {
        return info;
    }
    let Ok(entries) = fs::read_dir(&dir) else {
        return info;
    };
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let plan_dir = entry.path();
        let refs_file = plan_dir.join("refs");
        let prefixes: Vec<String> = fs::read_to_string(&refs_file).map_or_else(
            |_| Vec::new(),
            |text| {
                text.lines()
                    .filter(|l| !l.is_empty())
                    .map(String::from)
                    .collect()
            },
        );
        if plan_dir.join("active.json").exists() {
            info.has_active = true;
            info.keep.extend(prefixes);
            continue;
        }
        let ended_at = fs::symlink_metadata(plan_dir.join("ended"))
            .and_then(|m| m.modified())
            .or_else(|_| fs::symlink_metadata(plan_dir.join("STATE")).and_then(|m| m.modified()))
            .or_else(|_| entry.metadata().and_then(|m| m.modified()));
        if ended_at.is_ok_and(|t| expired(t, now, LOOP_REF_TTL)) {
            for prefix in prefixes {
                info.expired.push((prefix, refs_file.clone()));
            }
        } else {
            info.keep.extend(prefixes);
        }
    }
    info
}

fn prune_loop_refs(core: &AppState, repo: &Path, common: &Path, now: SystemTime) -> usize {
    if !has_loop_refs(common) {
        return 0;
    }
    let env = core.env();
    let Ok(text) = out(
        &env,
        repo,
        &["for-each-ref", "--format=%(refname)", LOOP_REFS],
        Kind::Read,
    ) else {
        return 0;
    };
    let refs: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
    if refs.is_empty() {
        return 0;
    }
    let plans = collect_loop_plan_refs(common, now);
    let mut to_delete: Vec<(String, Option<PathBuf>)> = Vec::new();
    let mut expired_files = HashSet::new();
    for r in refs {
        if plans.keep.iter().any(|p| r.starts_with(p)) {
            continue;
        }
        if let Some((_, file)) = plans.expired.iter().find(|(p, _)| r.starts_with(p)) {
            to_delete.push((r.to_string(), Some(file.clone())));
            expired_files.insert(file.clone());
            continue;
        }
        if plans.has_active {
            continue;
        }
        let mtime = fs::symlink_metadata(common.join(r))
            .and_then(|m| m.modified())
            .or_else(|_| {
                fs::symlink_metadata(common.join("packed-refs")).and_then(|m| m.modified())
            });
        if mtime.is_ok_and(|t| expired(t, now, LOOP_REF_TTL)) {
            to_delete.push((r.to_string(), None));
        }
    }
    if to_delete.is_empty() {
        return 0;
    }
    let outcome = locked(core, repo, || {
        let mut count = 0;
        let mut failed_files = HashSet::new();
        for (r, file) in &to_delete {
            if out(&env, repo, &["update-ref", "-d", r], Kind::Write).is_ok() {
                count += 1;
            } else if let Some(file) = file {
                failed_files.insert(file.clone());
            }
        }
        Ok((count, failed_files))
    });
    let Ok((removed, failed_files)) = outcome else {
        return 0;
    };
    for file in expired_files {
        if !failed_files.contains(&file) {
            let _ = fs::remove_file(file);
        }
    }
    removed
}
