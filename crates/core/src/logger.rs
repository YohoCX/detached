//! The log file: what the app did, in plain words, so that a cause can be found afterwards. One thread writes it, and no
//! caller waits. Never the words of a chat, what is in a file, or the value of a variable.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use std::{env, mem, process, thread};

pub use crate::app_log::Level;
use crate::{os, redact, utc};

const FILE: &str = "detached.log";
/// Past this it becomes `detached.1.log`, that one `detached.2.log`, up to `OLD`.
const FULL: u64 = 5 << 20;
pub(crate) const OLD: usize = 5;
/// Lines that wait at most, as when the disk hangs.
const WAITING: usize = 10_000;
const LONGEST: usize = 10_000;
/// Between what were lines of their own.
pub(crate) const BREAK: &str = " | ";
/// How long a line of `again` is not written once more.
const QUIET: Duration = Duration::from_secs(10 * 60);

struct Line {
    file: Arc<Path>,
    /// Unix milliseconds.
    at: u64,
    level: Level,
    part: String,
    text: String,
    again: bool,
}

struct Queue {
    lines: Vec<Line>,
    lost: usize,
    running: bool,
    writing: bool,
}

/// Where the lines of this process go.
static OWN: OnceLock<Arc<Path>> = OnceLock::new();
static QUEUE: Mutex<Queue> = Mutex::new(Queue {
    lines: Vec::new(),
    lost: 0,
    running: false,
    writing: false,
});
static MOVED: Condvar = Condvar::new();

pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join("logs").join(FILE)
}

/// From here on the process writes there; until then nothing is kept. `kind` says what this process is.
pub fn start(data_dir: &Path, kind: &str) {
    if OWN.set(path(data_dir).into()).is_err() {
        return;
    }
    if log::set_logger(&Libraries).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    let text = format!(
        "Detached {} starts as {kind} on {} {}, process {}, data in {}",
        env!("CARGO_PKG_VERSION"),
        os::version(),
        env::consts::ARCH,
        process::id(),
        data_dir.display()
    );
    info("app", text);
}

pub fn write(level: Level, part: &str, text: impl Into<String>) {
    push(level, part, text.into(), false);
}

pub fn info(part: &str, text: impl Into<String>) {
    write(Level::Info, part, text);
}

pub fn warn(part: &str, text: impl Into<String>) {
    write(Level::Warn, part, text);
}

/// The last words of this process.
pub fn end(text: &str) {
    info("app", text);
    flush();
}

/// A failure that may come over and over: the same words are written once in ten minutes.
pub fn again(part: &str, text: impl Into<String>) {
    push(Level::Warn, part, text.into(), true);
}

/// Waits a second at most until all is written.
pub fn flush() {
    let done = MOVED.wait_timeout_while(queue(), Duration::from_secs(1), |q| {
        q.writing || !q.lines.is_empty()
    });
    drop(done);
}

fn queue() -> MutexGuard<'static, Queue> {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner())
}

fn push(level: Level, part: &str, text: String, again: bool) {
    if let Some(file) = OWN.get() {
        push_to(file.clone(), level, part, text, again);
    }
}

pub(crate) fn push_to(file: Arc<Path>, level: Level, part: &str, text: String, again: bool) {
    let mut queue = queue();
    if queue.lines.len() >= WAITING {
        queue.lost += 1;
        return;
    }
    if !queue.running {
        let writer = thread::Builder::new().name("log".into());
        queue.running = writer.spawn(|| Out::default().run()).is_ok();
    }
    queue.lines.push(Line {
        file,
        at: os::now_ms(),
        level,
        part: part.into(),
        text,
        again,
    });
    drop(queue);
    MOVED.notify_all();
}

/// What the libraries say: their warnings and errors, and all of our own crates that do not know this one.
struct Libraries;

impl log::Log for Libraries {
    fn enabled(&self, about: &log::Metadata) -> bool {
        about.level() <= log::Level::Warn || about.target().starts_with("detached")
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let level = match record.level() {
            log::Level::Error => Level::Error,
            log::Level::Warn => Level::Warn,
            _ => Level::Info,
        };
        let mut names = record.target().split("::");
        let part = match names.next() {
            Some(name) if name.starts_with("detached") => names.next(),
            name => name,
        };
        push(
            level,
            part.unwrap_or("app"),
            record.args().to_string(),
            level != Level::Info,
        );
    }

    fn flush(&self) {}
}

#[derive(Default)]
struct Out {
    said: HashMap<String, Instant>,
}

impl Out {
    fn run(&mut self) {
        loop {
            let mut queue = MOVED
                .wait_while(queue(), |q| q.lines.is_empty())
                .unwrap_or_else(|e| e.into_inner());
            let (lines, lost) = (mem::take(&mut queue.lines), mem::take(&mut queue.lost));
            queue.writing = true;
            drop(queue);
            for lines in lines.chunk_by(|a, b| a.file == b.file) {
                let text: String = lines.iter().filter_map(|line| self.words(line)).collect();
                // A full disk loses the lines, never the app.
                let _ = append(&lines[0].file, text.as_bytes(), FULL);
            }
            if lost > 0 {
                warn("app", format!("{lost} lines of the log did not fit"));
            }
            self::queue().writing = false;
            MOVED.notify_all();
        }
    }

    fn words(&mut self, line: &Line) -> Option<String> {
        let text = redact::text(&line.text);
        let text: Vec<_> = text.lines().map(str::trim).collect();
        let text: Vec<_> = text.into_iter().filter(|l| !l.is_empty()).collect();
        let mut text = text.join(BREAK);
        text.truncate(text.floor_char_boundary(LONGEST));
        if line.again {
            self.said.retain(|_, at| at.elapsed() < QUIET);
            if self.said.contains_key(&text) {
                return None;
            }
            self.said.insert(text.clone(), Instant::now());
        }
        let level = match line.level {
            Level::Info => "info ",
            Level::Warn => "warn ",
            Level::Error => "error",
        };
        let at = time(line.at);
        Some(format!("{at} {level} {:<7} {text}\n", line.part))
    }
}

/// Other processes of the app write here too: only who holds the lock writes or turns the file over.
fn append(file: &Path, text: &[u8], full: u64) -> io::Result<()> {
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut open = File::options();
    open.create(true).truncate(false).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    let turn = open.open(file.with_extension("lock"))?;
    turn.lock()?;
    let len = fs::metadata(file).map_or(0, |m| m.len());
    // First aside: on Windows a file that another program holds cannot move, and the old ones stay then.
    if len > 0 && len + text.len() as u64 > full && fs::rename(file, old(file, 0)).is_ok() {
        for n in (0..OLD).rev() {
            let _ = fs::rename(old(file, n), old(file, n + 1));
        }
    }
    open.append(true).open(file)?.write_all(text)
}

/// The file that was turned over `n` times.
pub(crate) fn old(file: &Path, n: usize) -> PathBuf {
    file.with_extension(format!("{n}.log"))
}

/// The last words of a program that failed.
pub(crate) fn last(said: &str) -> String {
    let lines: Vec<_> = said.trim().lines().collect();
    lines[lines.len().saturating_sub(5)..].join("\n")
}

/// How long it was, in words.
pub fn took(time: Duration) -> String {
    if time < Duration::from_secs(60) {
        return format!("{:.1} s", time.as_secs_f32());
    }
    utc::span(time.as_secs() as i64)
}

/// Unix milliseconds as local time with its offset, such as `2026-12-28 14:35:17.123 +05:00`.
fn time(ms: u64) -> String {
    let secs = (ms / 1000) as i64;
    let (t, utc) = (os::local(secs), os::utc(secs));
    let days = match t.tm_year.cmp(&utc.tm_year) {
        std::cmp::Ordering::Equal => t.tm_yday - utc.tm_yday,
        other => other as i32,
    };
    let off = (days * 24 + t.tm_hour - utc.tm_hour) * 60 + t.tm_min - utc.tm_min;
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {}{:02}:{:02}",
        t.tm_year + 1900,
        t.tm_mon + 1,
        t.tm_mday,
        t.tm_hour,
        t.tm_min,
        t.tm_sec,
        ms % 1000,
        if off < 0 { '-' } else { '+' },
        off.abs() / 60,
        off.abs() % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, again: bool) -> Line {
        Line {
            file: Path::new("").into(),
            at: 1_700_000_000_123,
            level: Level::Warn,
            part: "git".into(),
            text: text.into(),
            again,
        }
    }

    #[test]
    fn a_line_has_its_time_its_part_and_no_secret() {
        let mut out = Out::default();
        let said = "git fetch failed\n\n  API_TOKEN=abc123 https://ann:hunter2@git.example/x\n";
        let said = out.words(&line(said, false)).unwrap();
        let (at, rest) = said.split_at(30);
        assert!(at.starts_with("2023-11-1") && at.contains(".123 "), "{at}");
        assert!(matches!(at.as_bytes()[24], b'+' | b'-'), "{at}");
        assert_eq!(
            rest,
            " warn  git     git fetch failed | API_TOKEN=[redacted] https://ann:[redacted]@git.example/x\n"
        );
        let long = out.words(&line(&"é".repeat(LONGEST), false)).unwrap();
        assert!(long.len() < LONGEST + 60);
    }

    #[test]
    fn what_comes_over_and_over_is_written_once() {
        let mut out = Out::default();
        let mut times = |text, again| {
            let said = (0..3).filter(|_| out.words(&line(text, again)).is_some());
            said.count()
        };
        assert_eq!(times("no answer", true), 1);
        assert_eq!(times("another", true), 1);
        assert_eq!(times("connected", false), 3);
    }

    #[test]
    fn many_write_whole_lines_and_the_last_files_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = path(dir.path());
        thread::scope(|s| {
            for who in 0..8 {
                let file = &file;
                s.spawn(move || {
                    for n in 0..100 {
                        let two = format!("from {who} the line {n:03} end\n").repeat(2);
                        append(file, two.as_bytes(), 4000).unwrap();
                    }
                });
            }
        });
        let logs = fs::read_dir(file.parent().unwrap()).unwrap();
        let logs = logs.map(|e| e.unwrap().path());
        let logs: Vec<_> = logs
            .filter(|p| p.extension().is_some_and(|e| e == "log"))
            .collect();
        assert_eq!(logs.len(), 1 + OLD, "{logs:?}");
        for log in logs {
            let text = fs::read_to_string(&log).unwrap();
            assert!(text.len() <= 4000);
            let whole = |l: &str| l.len() == 23 && l.starts_with("from ") && l.ends_with(" end");
            assert!(text.lines().all(whole), "{text}");
        }
        let last = fs::read_to_string(&file).unwrap();
        assert!(last.contains("line 099"), "{last}");
    }

    #[test]
    fn a_file_that_cannot_be_turned_over_takes_the_next_lines() {
        let dir = tempfile::tempdir().unwrap();
        let file = path(dir.path());
        for n in 0..=OLD {
            fs::create_dir_all(file.with_extension(format!("{n}.log")).join("held")).unwrap();
        }
        append(&file, b"one\n", 5).unwrap();
        append(&file, b"two\n", 5).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "one\ntwo\n");
    }

    #[test]
    fn a_folder_that_takes_no_file_harms_nobody() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("logs"), "").unwrap();
        assert!(append(&path(dir.path()), b"x\n", FULL).is_err());
        let said = crate::testutil::logged();
        info("app", "still here");
        flush();
        assert!(said().contains("still here"));
    }
}
