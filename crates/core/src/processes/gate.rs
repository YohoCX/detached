use std::collections::{BTreeSet, VecDeque};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, mpsc};
use std::time::Duration;

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::{Agents, Definition, Output, Unusable, entry, get, scripts, start_run};
use crate::error::{Error, Result};
use crate::git::worktree::cancelled;
use crate::hash::{Sha256, sha256, sha256_hex};
use crate::settings::repo_defaults::At;
use crate::state::{AppState, Cancel};
use crate::store;

pub const NAME: &str = "check";
pub(crate) const FILE: &str = "check.toml";
const PREFIX: &str = "gate-";
pub(super) const ID_LEN: usize = 16;
const PAGE: usize = 64 * 1024;
const SUMMARY: usize = 8 * 1024;
const MAX_FAILURES: usize = 4096;

#[derive(Debug)]
pub struct Report {
    pub exit_code: Option<i32>,
    pub summary: String,
    pub failing_set: Option<String>,
    pub log_id: String,
    pub log_path: PathBuf,
}

pub struct LogPage {
    pub text: String,
    pub next_offset: Option<u64>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Unconfigured,
    Needed,
    Passed,
    Failed(String),
}

#[derive(Deserialize, Serialize)]
pub(super) struct Checked {
    pub(super) head: String,
    pub(super) branch: String,
    pub(super) definition: String,
    pub(super) exit_code: Option<i32>,
    pub(super) summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) dispatch: Option<String>,
    #[serde(default)]
    pub(super) log_id: String,
    #[serde(default)]
    pub(super) failing_set: Option<String>,
}

pub(super) fn fingerprint(def: &Definition) -> Result<String> {
    let input = serde_json::to_vec(&(&def.command, &def.folder, &def.profile))?;
    Ok(sha256_hex(input))
}

pub fn status<'a>(
    state: &AppState,
    repo: impl Into<At<'a>>,
    branch: &str,
    head: &str,
) -> std::result::Result<Status, Unusable> {
    let repo = repo.into();
    let Some(entry) = entry(state, repo, NAME)? else {
        return Ok(Status::Unconfigured);
    };
    let def = entry.def?;
    let bytes = match fs::read(log_dir(state, repo.path)?.join("latest.json")) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Status::Needed),
        Err(e) => return Err(Error::from(e).into()),
    };
    let definition = fingerprint(&def)?;
    // A record that cannot be read is no answer: the check runs again.
    let checked = serde_json::from_slice::<Checked>(&bytes).ok();
    let Some(checked) = checked.filter(|checked| {
        checked.head == head && checked.branch == branch && checked.definition == definition
    }) else {
        return Ok(Status::Needed);
    };
    Ok(if checked.exit_code == Some(0) {
        Status::Passed
    } else {
        Status::Failed(checked.summary)
    })
}

pub(super) fn clean_head(state: &AppState, repo: &Path) -> Option<(String, String)> {
    let status = crate::git::status::status(&state.env(), repo).ok()?;
    if !status.changes.is_empty() || status.in_progress.is_some() {
        return None;
    }
    status.branch.zip(status.head)
}

pub(super) fn log_dir(state: &AppState, repo: &Path) -> Result<PathBuf> {
    let key = sha256_hex(repo.canonicalize()?.as_os_str().as_encoded_bytes());
    let dir = store::real_root(&state.data_dir)?
        .join("gate-logs")
        .join(key);
    store::no_links(&dir)?;
    Ok(dir)
}

pub(super) fn unconfigured(repo: &Path) -> Error {
    const SHOWN: usize = 6;
    let mut why = format!(
        "Gate unavailable in {}. No process named `check` is defined. Open Processes to define it.",
        repo.display()
    );
    match scripts::candidates(repo) {
        Ok(candidates) => {
            for candidate in candidates.iter().take(SHOWN) {
                let cwd = repo.join(&candidate.folder);
                why.push_str(&format!(
                    "\nCandidate in {}: {}",
                    cwd.display(),
                    candidate.command
                ));
            }
            if candidates.len() > SHOWN {
                why.push_str(&format!(
                    "\n{} more in Processes.",
                    candidates.len() - SHOWN
                ));
            }
        }
        Err(e) => why.push_str(&format!("\nCould not read package scripts: {e}")),
    }
    Error::Other(why)
}

/// Runs the checkout's check for an agent and saves its redacted output.
pub fn run<'a>(state: &AppState, repo: impl Into<At<'a>>, op: u64) -> Result<Report> {
    state.op(op, |cancel| {
        run_check(state, repo.into(), cancel, true, None, None)
    })
}

pub fn run_on<'a>(
    state: &AppState,
    repo: impl Into<At<'a>>,
    branch: &str,
    head: &str,
    cancel: &Cancel,
) -> Result<Report> {
    run_check(state, repo.into(), cancel, true, Some((branch, head)), None)
}

pub fn run_once_on<'a>(
    state: &AppState,
    repo: impl Into<At<'a>>,
    branch: &str,
    head: &str,
    dispatch: &str,
    cancel: &Cancel,
) -> Result<Report> {
    if dispatch.is_empty() || !dispatch.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(Error::Other("Invalid dispatch id.".into()));
    }
    run_check(
        state,
        repo.into(),
        cancel,
        true,
        Some((branch, head)),
        Some(dispatch),
    )
}

pub(crate) fn run_for_review(state: &AppState, repo: At, cancel: &Cancel) -> Result<Report> {
    let (branch, head) = clean_head(state, repo.path)
        .ok_or_else(|| Error::Other("Commit or stash changes before running the check.".into()))?;
    run_check(state, repo, cancel, false, Some((&branch, &head)), None)
}

fn changed_error(state: &AppState, repo: &Path, review: bool) -> Error {
    if review
        && let Ok(st) = crate::git::status::status(&state.env(), repo)
        && !st.changes.is_empty()
    {
        let names: Vec<&str> = st.changes.iter().map(|c| c.path.as_str()).take(3).collect();
        let extra = st.changes.len().saturating_sub(names.len());
        let list = match extra {
            0 => names.join(", "),
            n => format!("{} and {n} more", names.join(", ")),
        };
        return Error::Other(format!(
            "The check changed files in the worktree, so its result does not count ({list})."
        ));
    }
    if review {
        return Error::Other(
            "The worktree or check definition changed while the check ran, so its result does not count."
                .into(),
        );
    }
    Error::Other("The stage worktree or check definition changed.".into())
}

pub(super) fn remove_if_present(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn run_check(
    state: &AppState,
    at: At,
    cancel: &Cancel,
    agent: bool,
    expected: Option<(&str, &str)>,
    dispatch: Option<&str>,
) -> Result<Report> {
    cancelled(cancel)?;
    let repo = at.path;
    let dir = log_dir(state, repo)?;
    let lock = state.locks.get(&dir);
    let _guard = lock
        .try_lock()
        .map_err(|_| Error::Other("A check is already running in this checkout.".into()))?;
    let def = entry(state, at, NAME)?
        .ok_or_else(|| unconfigured(repo))?
        .def
        .map_err(|e| Error::Other(format!("{NAME}: {e}")))?;
    if agent {
        def.allows(Agents::Start)?;
    }
    fs::create_dir_all(&dir)?;
    let latest = dir.join("latest.json");
    let start = clean_head(state, repo);
    let changed = || Error::Other("The stage worktree or check definition changed.".into());
    if let Some((branch, head)) = expected
        && !start.as_ref().is_some_and(|s| s.0 == branch && s.1 == head)
    {
        return Err(changed());
    }
    let receipt = dispatch.map(|id| dir.join(format!("dispatch-{id}.json")));
    if let Some(path) = &receipt {
        store::no_links(path)?;
        match fs::read(path) {
            Ok(bytes) => {
                let checked: Checked = serde_json::from_slice(&bytes)?;
                crate::council::marks::require(state, repo)?;
                if expected != Some((&checked.branch, &checked.head))
                    || checked.definition != fingerprint(&def)?
                    || checked.dispatch.as_deref() != dispatch
                {
                    return Err(changed());
                }
                if !latest.try_exists()? {
                    store::atomic(&latest, &bytes)?;
                }
                return Ok(Report {
                    exit_code: checked.exit_code,
                    summary: checked.summary,
                    failing_set: checked.failing_set,
                    log_path: dir.join(&checked.log_id),
                    log_id: checked.log_id,
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    let file = tempfile::Builder::new()
        .prefix(".gate-")
        .rand_bytes(ID_LEN)
        .tempfile_in(&dir)?;
    let capture = Arc::new(Mutex::new(Some(Ok(BufWriter::new(file)))));
    let sink = capture.clone();
    let (send, recv) = mpsc::channel();
    let run = start_run(
        state,
        at,
        &def,
        Some(cancel),
        dispatch.is_some(),
        move |out| match out {
            Output::Line(line) => {
                let mut capture = sink.lock().unwrap();
                if let Some(Ok(writer)) = capture.as_mut()
                    && let Err(e) = writeln!(writer, "{line}")
                {
                    *capture = Some(Err(e));
                }
            }
            Output::Exit(code) => _ = send.send(code),
            Output::Ready | Output::Open(_) => {}
        },
    )?;
    let exit_code = loop {
        if let Err(e) = cancelled(cancel) {
            run.stop();
            return Err(e);
        }
        match recv.recv_timeout(Duration::from_millis(50)) {
            Ok(code) => break code,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(Error::Other("The check did not report an exit.".into()));
            }
        }
    };
    drop(run);
    let writer = capture.lock().unwrap().take().expect("one check reader")?;
    let mut file = writer.into_inner().map_err(|e| e.into_error())?;
    let (summary, failing_set) = if exit_code == Some(0) {
        (String::new(), None)
    } else {
        file.as_file_mut().rewind()?;
        summarize(BufReader::new(file.as_file_mut()), cancel)?
    };
    let log_id = file
        .path()
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .trim_start_matches('.')
        .to_string();
    let log_path = dir.join(&log_id);
    cancelled(cancel)?;
    file.persist_noclobber(&log_path).map_err(|e| e.error)?;
    if let Some((branch, head)) = start
        && clean_head(state, repo).is_some_and(|end| end.0 == branch && end.1 == head)
        && get(state, repo, NAME).is_ok_and(|current| current == def)
    {
        let checked = Checked {
            head,
            branch,
            definition: fingerprint(&def)?,
            exit_code,
            summary: summary.clone(),
            dispatch: dispatch.map(str::to_owned),
            log_id: log_id.clone(),
            failing_set: failing_set.clone(),
        };
        let bytes = serde_json::to_vec(&checked)?;
        if let Some(path) = receipt {
            store::atomic(&path, &bytes)?;
        }
        store::atomic(&latest, &bytes)?;
    } else {
        remove_if_present(&latest)?;
        if expected.is_some() {
            return Err(changed_error(state, repo, !agent));
        }
    }
    Ok(Report {
        exit_code,
        summary,
        failing_set,
        log_id,
        log_path,
    })
}

/// Reads the log for this checkout from its start or a previous page's next offset.
pub fn log<'a>(
    state: &AppState,
    repo: impl Into<At<'a>>,
    id: &str,
    offset: u64,
) -> Result<LogPage> {
    if !id.strip_prefix(PREFIX).is_some_and(|suffix| {
        suffix.len() == ID_LEN && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
    }) {
        return Err(Error::Other("Invalid check log id.".into()));
    }
    let repo = repo.into();
    get(state, repo, NAME)?.allows(Agents::Read)?;
    let path = log_dir(state, repo.path)?.join(id);
    if !path.symlink_metadata()?.is_file() {
        return Err(Error::Other("The check log is not a regular file.".into()));
    }
    let mut reader = BufReader::new(File::open(path)?);
    reader.seek(SeekFrom::Start(offset))?;
    let mut text = String::new();
    let mut line = String::new();
    loop {
        line.clear();
        let bytes = reader.by_ref().take(PAGE as u64 + 1).read_line(&mut line)?;
        if bytes > PAGE {
            return Err(Error::Other(
                "The check log contains an oversized line.".into(),
            ));
        }
        if bytes == 0 {
            return Ok(LogPage {
                text,
                next_offset: None,
            });
        }
        if text.len() + bytes > PAGE {
            let next_offset = Some(offset + text.len() as u64);
            return Ok(LogPage { text, next_offset });
        }
        text.push_str(&line);
    }
}

static FAILURE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)^\s*(?:error\b|fatal\b|panic\b|assertion\b|goroutine \d+|",
        r"npm ERR!|[\w.]+(?:Error|Exception):)|",
        r"\b(?:fail(?:ed|ures?)?|panicked|traceback|stack backtrace)\b|:\s*(?:fatal )?error\b",
    ))
    .expect("failure pattern")
});

static FAILED_TEST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^test (.+) \.\.\. FAILED$|^--- FAIL: (\S+)|",
        r"^FAILED (\S+::\S+)|^(\S+::\S+) FAILED\b",
    ))
    .expect("test pattern")
});

/// Tells the lines of a log that say a failure, each with those that belong to it.
#[derive(Default)]
struct Failures {
    context: u8,
}

impl Failures {
    fn has(&mut self, line: &str, hit: bool) -> bool {
        if hit {
            self.context = 16;
        }
        let belongs = hit
            || line.starts_with(char::is_whitespace)
            || line.is_empty()
            || line.starts_with("at ")
            || line.starts_with("Caused by:")
            || line.split_once('(').is_some_and(|(frame, _)| {
                frame.contains('.') && !frame.contains(' ') && line.ends_with(')')
            });
        let has = belongs && self.context > 0;
        self.context = if has { self.context - 1 } else { 0 };
        has
    }
}

fn is_failure(line: &str) -> bool {
    // A passed suite of a failed job counts its failures too
    FAILURE.is_match(&line.replace(" 0 fail", ""))
}

/// The places of the lines that say what failed, with those that belong to them.
pub fn failed_lines<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<usize> {
    let mut failures = Failures::default();
    let said = |(at, line): (usize, &str)| failures.has(line, is_failure(line)).then_some(at);
    lines.enumerate().filter_map(said).collect()
}

pub(super) fn summarize(log: impl BufRead, cancel: &Cancel) -> Result<(String, Option<String>)> {
    let mut summary = String::new();
    let mut tail = VecDeque::new();
    let mut near = Failures::default();
    let mut failures = BTreeSet::new();
    let mut tests = BTreeSet::new();
    let mut truncated = false;
    for line in log.lines() {
        cancelled(cancel)?;
        let line = line?;
        let hit = is_failure(&line);
        if hit {
            let diagnostic = line.trim();
            if let Some(name) = FAILED_TEST
                .captures(diagnostic)
                .and_then(|m| m.iter().skip(1).flatten().next())
            {
                if tests.len() <= MAX_FAILURES {
                    tests.insert(sha256(name.as_str()));
                }
            } else if failures.len() <= MAX_FAILURES
                && !["test result:", "failures:", "FAIL\t", "="]
                    .iter()
                    .any(|prefix| diagnostic.starts_with(prefix))
            {
                failures.insert(sha256(diagnostic));
            }
        }
        if truncated {
            continue;
        }
        let mut end = line.len().min(512);
        while !line.is_char_boundary(end) {
            end -= 1;
        }
        let line = if end == line.len() {
            line
        } else {
            format!("{}…", &line[..end])
        };
        if near.has(&line, hit) {
            if summary.len() + line.len() + 1 > SUMMARY {
                summary.push_str("… (more in the log)\n");
                truncated = true;
                continue;
            }
            summary.push_str(&line);
            summary.push('\n');
        }
        if tail.len() == 12 {
            tail.pop_front();
        }
        tail.push_back(line);
    }
    if summary.is_empty() {
        summary = tail.make_contiguous().join("\n");
    }
    let failures = if tests.is_empty() { failures } else { tests };
    let failing_set = (!failures.is_empty() && failures.len() <= MAX_FAILURES).then(|| {
        let mut hash = Sha256::new();
        for failure in failures {
            hash.update(failure);
        }
        hash.finalize_hex()
    });
    Ok((summary.trim_end().to_string(), failing_set))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::council::marks;
    use crate::git::testutil::Sandbox;
    use crate::processes::{Definition, save, start};

    #[cfg(unix)]
    #[test]
    fn a_check_on_a_commit_cannot_push() {
        let sb = Sandbox::new();
        let repo = crate::os::canonical(&sb.clone_pair("repo")).unwrap();
        marks::mark_repo(&sb.state, repo.to_str().unwrap()).unwrap();
        let def = Definition {
            name: NAME.into(),
            command: "git push origin HEAD:refs/heads/leaked".into(),
            agents: Agents::Start,
            ..Default::default()
        };
        save(&sb.state, &repo, &def).unwrap();
        let head = sb.git(&repo, &["rev-parse", "HEAD"]);
        let ran = run_once_on(&sb.state, &repo, "main", &head, "push", &Cancel::default());
        let report = ran.unwrap();
        assert_ne!(report.exit_code, Some(0));
        let log = fs::read_to_string(report.log_path).unwrap();
        assert!(log.contains("transport 'file' not allowed"), "{log}");
        let origin = sb.path("origin.git");
        let refs = sb.git(&origin, &["for-each-ref", "--format=%(refname)"]);
        assert_eq!(refs, "refs/heads/main");
    }

    #[test]
    fn a_check_runs_only_on_a_trusted_checkout_and_respects_agent_access() {
        let sb = Sandbox::new();
        let main = sb.clone_pair("repo");
        let checkout = sb.path("linked");
        let main = crate::os::canonical(&main).unwrap();
        sb.git(
            &main,
            &["worktree", "add", "-b", "topic", checkout.to_str().unwrap()],
        );
        let mut def = Definition {
            name: NAME.into(),
            command: "echo checked>gate-ran".into(),
            agents: Agents::Start,
            ..Default::default()
        };
        save(&sb.state, &main, &def).unwrap();
        let check = || run(&sb.state, &checkout, sb.state.ops.id());
        let marker = checkout.join("gate-ran");
        assert!(
            check()
                .unwrap_err()
                .to_string()
                .contains("Agents may not work here")
        );
        assert!(start(&sb.state, &checkout, &def, |_| {}).is_err());
        marks::mark_repo(&sb.state, main.to_str().unwrap()).unwrap();
        sb.git(&checkout, &["config", "branch.topic.remote", "origin"]);
        sb.git(
            &checkout,
            &["config", "branch.topic.merge", "refs/pull/5/head"],
        );
        assert!(
            check()
                .unwrap_err()
                .to_string()
                .contains("refs/pull/5/head")
        );
        sb.git(&checkout, &["config", "--unset", "branch.topic.merge"]);
        sb.git(&checkout, &["checkout", "--detach", "HEAD"]);
        assert!(check().unwrap_err().to_string().contains("detached HEAD"));
        sb.git(&checkout, &["checkout", "topic"]);
        def.agents = Agents::Read;
        save(&sb.state, &checkout, &def).unwrap();
        assert!(
            check()
                .unwrap_err()
                .to_string()
                .contains("The owner closed check to agents")
        );
        assert!(!marker.exists());

        def.agents = Agents::Start;
        save(&sb.state, &checkout, &def).unwrap();
        let op = sb.state.ops.id();
        sb.state.ops.cancel(op);
        assert!(matches!(
            run(&sb.state, &checkout, op),
            Err(Error::Cancelled)
        ));
        assert!(!marker.exists());
        assert_eq!(check().unwrap().exit_code, Some(0));
        assert!(marker.exists());
    }

    #[test]
    fn a_damaged_record_of_a_check_asks_for_another_run() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("repo");
        marks::mark_repo(&sb.state, repo.to_str().unwrap()).unwrap();
        let def = Definition {
            name: NAME.into(),
            command: "exit 0".into(),
            agents: Agents::Start,
            ..Default::default()
        };
        save(&sb.state, &repo, &def).unwrap();
        run(&sb.state, &repo, sb.state.ops.id()).unwrap();
        let head = sb.git(&repo, &["rev-parse", "HEAD"]);
        let status = || status(&sb.state, &repo, "main", &head);
        assert_eq!(status(), Ok(Status::Passed));
        let latest = log_dir(&sb.state, &repo).unwrap().join("latest.json");
        fs::write(latest, "{").unwrap();
        assert_eq!(status(), Ok(Status::Needed));
    }

    #[test]
    fn a_failed_check_reports_early_failures_and_keeps_the_redacted_log() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("repo");
        let name = repo.to_str().unwrap();
        marks::mark_repo(&sb.state, name).unwrap();
        crate::secrets::save(
            &sb.state,
            "gate",
            &[("CHECK_SECRET".into(), "gate-token-981".into())],
        )
        .unwrap();
        let noise = "routine progress ".repeat(6);
        let command = if cfg!(windows) {
            format!(
                "echo ordinary start\r\necho error: %CHECK_SECRET%\r\necho   at test.rs:3\r\n\
                 for /L %%i in (1,1,2200) do @echo {noise}\r\necho ordinary end\r\nexit /b 7"
            )
        } else {
            format!(
                "echo 'ordinary start'; echo \"error: $CHECK_SECRET\"; echo '  at test.rs:3'; \
                 i=0; while [ \"$i\" -lt 2200 ]; do echo '{noise}'; i=$((i+1)); done; \
                 echo 'ordinary end'; exit 7"
            )
        };
        let mut def = Definition {
            name: NAME.into(),
            command,
            profile: Some("gate".into()),
            agents: Agents::Start,
            ..Default::default()
        };
        save(&sb.state, &repo, &def).unwrap();
        let check = run(&sb.state, &repo, sb.state.ops.id()).unwrap();
        assert_eq!(check.exit_code, Some(7));
        assert!(
            check.summary.contains("error: [redacted]"),
            "{}",
            check.summary
        );
        assert!(check.summary.contains("at test.rs:3"));
        assert!(!check.summary.contains("ordinary") && !check.summary.contains("routine"));
        let full = fs::read_to_string(&check.log_path).unwrap();
        assert!(full.contains("ordinary start") && full.contains("ordinary end"));
        assert_eq!(
            full.lines()
                .filter(|l| l.starts_with("routine progress"))
                .count(),
            2200
        );
        assert!(!full.contains("gate-token-981"));
        let first = log(&sb.state, &repo, &check.log_id, 0).unwrap();
        let mut offset = first.next_offset;
        let mut pages = first.text;
        assert!(offset.is_some());
        while let Some(next) = offset {
            let page = log(&sb.state, &repo, &check.log_id, next).unwrap();
            assert!(page.next_offset.is_none_or(|end| end > next));
            pages.push_str(&page.text);
            offset = page.next_offset;
        }
        assert_eq!(pages, full);
        assert!(log(&sb.state, &repo, "../settings.json", 0).is_err());
        def.agents = Agents::Closed;
        save(&sb.state, &repo, &def).unwrap();
        assert!(log(&sb.state, &repo, &check.log_id, 0).is_err());
    }

    #[test]
    fn summary_keeps_tracebacks_and_bounds_unrecognized_output() {
        let cancel = Cancel::default();
        let text = b"spinning\nTraceback (most recent call last):\n\
                     \x20 File \"test.py\", line 3\nValueError: bad\nfinished\n";
        let (summary, _) = summarize(&text[..], &cancel).unwrap();
        assert_eq!(
            summary,
            "Traceback (most recent call last):\n  File \"test.py\", line 3\nValueError: bad"
        );
        let go = b"panic: bad\ngoroutine 7 [running]:\npkg.test()\n\tcheck.go:3\nfinished\n";
        let (summary, _) = summarize(&go[..], &cancel).unwrap();
        assert!(summary.contains("pkg.test()\n\tcheck.go:3"));
        assert!(!summary.contains("finished"));
        let line = format!("{}\n", "é".repeat(600));
        let verbose = format!("old\n{}last\n", line.repeat(13));
        let (tail, _) = summarize(verbose.as_bytes(), &cancel).unwrap();
        assert!(tail.ends_with("\nlast") && !tail.contains("old"));
        assert!(tail.len() < SUMMARY);
    }

    #[test]
    fn the_failing_set_ignores_order_repetition_and_test_runner_timing() {
        let failures = |log: &str| summarize(log.as_bytes(), &Cancel::default()).unwrap().1;
        let first = failures(
            "test first ... FAILED\n--- FAIL: second (0.01s)\ntest result: FAILED. finished in 0.02s\n",
        );
        assert!(first.is_some());
        assert_eq!(
            first,
            failures(
                "--- FAIL: second (0.07s)\nassertion failed: 123\ntest first ... FAILED\ntest first ... FAILED\n"
            )
        );
        assert_ne!(first, failures("test first ... FAILED\n"));
        assert_eq!(failures("no diagnostics\n"), None);
        let truncated = format!("{}test first ... FAILED\n", "error: noisy\n".repeat(1024));
        assert_eq!(failures(&truncated), failures("test first ... FAILED\n"));
    }

    #[test]
    fn a_review_check_that_dirties_the_worktree_fails_while_an_agent_check_reports() {
        let sb = Sandbox::new();
        let repo = crate::os::canonical(&sb.clone_pair("repo")).unwrap();
        marks::mark_repo(&sb.state, repo.to_str().unwrap()).unwrap();
        let def = Definition {
            name: NAME.into(),
            command: "echo dirty>made.txt".into(),
            agents: Agents::Start,
            ..Default::default()
        };
        save(&sb.state, &repo, &def).unwrap();
        let err = run_for_review(&sb.state, (&repo).into(), &Cancel::default())
            .unwrap_err()
            .to_string();
        assert!(err.contains("changed files in the worktree"), "{err}");
        assert!(err.contains("made.txt"), "{err}");
        let head = sb.git(&repo, &["rev-parse", "HEAD"]);
        assert_eq!(status(&sb.state, &repo, "main", &head), Ok(Status::Needed));
        let report = run(&sb.state, &repo, sb.state.ops.id()).unwrap();
        assert_eq!(report.exit_code, Some(0));
    }

    #[test]
    fn summarize_ignores_zero_failed_lines_like_failed_lines() {
        let mut log = String::new();
        for i in 0..160 {
            log.push_str(&format!(
                "test result: ok. {i} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n"
            ));
        }
        log.push_str("error: real failure\n");
        assert_eq!(failed_lines(log.lines()), vec![160]);
        let (summary, _) = summarize(log.as_bytes(), &Cancel::default()).unwrap();
        assert!(!summary.contains("0 failed"), "{summary}");
        assert!(summary.contains("error: real failure"), "{summary}");
    }
}
