//! Fakes for unit tests and other crates' tests.

pub mod api;
pub mod claude;
pub mod codex;

use std::collections::HashMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;
#[cfg(feature = "testutil")]
use std::sync::mpsc;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

use crate::error::Result;
use crate::sessions::{self, Request, Workset};
use crate::state::AppState;

#[cfg(feature = "testutil")]
struct FileRead {
    repo: String,
    path: String,
    started: mpsc::Sender<()>,
    release: mpsc::Receiver<()>,
}

#[cfg(feature = "testutil")]
static FILE_READS: Mutex<Vec<FileRead>> = Mutex::new(vec![]);

#[cfg(feature = "testutil")]
pub fn hold_file_read(repo: &str, path: &str) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (started, wait) = mpsc::channel();
    let (resume, release) = mpsc::channel();
    FILE_READS.lock().unwrap().push(FileRead {
        repo: repo.into(),
        path: path.into(),
        started,
        release,
    });
    (wait, resume)
}

#[cfg(feature = "testutil")]
pub(crate) fn wait_file_read(repo: &str, path: &str) {
    let read = {
        let mut reads = FILE_READS.lock().unwrap();
        reads
            .iter()
            .position(|r| r.repo == repo && r.path == path)
            .map(|i| reads.remove(i))
    };
    if let Some(read) = read {
        let _ = read.started.send(());
        let _ = read.release.recv();
    }
}

pub(crate) fn fake_dir() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"))
        .join("fake")
}

/// Builds the binary `name` of `package` with the cargo that builds this crate, and returns a copy
/// of its executable that no later build rewrites; other crates' tests cannot name a binary of
/// another crate.
pub fn bin(package: &str, name: &str) -> PathBuf {
    let copy = build_bin(package, name);
    // Warm the Unix leash host during test setup, not inside a test's wait timeout.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if matches!(name, "fake_claude" | "fake_codex" | "fake_acp") {
        let _ = agent_host();
    }
    copy
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn agent_host() -> PathBuf {
    static HOST: OnceLock<PathBuf> = OnceLock::new();
    HOST.get_or_init(|| build_bin("detached-core", "fake_agent_host"))
        .clone()
}

fn build_bin(package: &str, name: &str) -> PathBuf {
    static CACHE: Mutex<Option<HashMap<(String, String), PathBuf>>> = Mutex::new(None);
    let key = (package.to_string(), name.to_string());
    let mut cache = CACHE.lock().unwrap();
    if let Some(path) = cache.get_or_insert_with(HashMap::new).get(&key) {
        return path.clone();
    }
    // A target dir of its own: the features of the crates under test would rebuild it each time.
    let target = fake_dir();
    fs::create_dir_all(&target).unwrap();
    // A cargo run, a no-op too, deletes and copies the executable again on macOS, so a test
    // process spawning it meanwhile finds nothing: builds take turns, and tests run a copy.
    let lock = File::create(target.join("build.lock")).unwrap();
    lock.lock().unwrap();
    let mut cargo = Command::new(env!("CARGO"));
    // What cargo test sets for the crate under test reaches build scripts, and ring's reruns on
    // it: each test crate would relink the fake.
    let per_crate = [
        "CARGO_PKG_",
        "CARGO_MANIFEST_",
        "CARGO_CRATE_",
        "CARGO_BIN_",
        "CARGO_PRIMARY_",
        "OUT_DIR",
    ];
    for (k, _) in std::env::vars() {
        if per_crate.iter().any(|p| k.starts_with(p)) {
            cargo.env_remove(k);
        }
    }
    let out = cargo
        .args(["build", "-p", package, "--bin", name])
        .arg("--target-dir")
        .arg(&target)
        .arg("--message-format=json-render-diagnostics")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("cargo runs");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let messages = stdout.lines().filter_map(|l| serde_json::from_str(l).ok());
    let exe = |m: serde_json::Value| {
        (m["target"]["name"] == name)
            .then(|| m["executable"].as_str().map(PathBuf::from))
            .flatten()
    };
    let exe = messages.filter_map(exe).next();
    let exe = exe.unwrap_or_else(|| panic!("cargo built {name}"));
    let built = fs::metadata(&exe).unwrap().modified().unwrap();
    let at = built.duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let copy = exe.with_file_name(format!("{name}-{at}{}", std::env::consts::EXE_SUFFIX));
    if !copy.exists() {
        // Older builds' copies and a cut-short copy go; Windows keeps one that still runs.
        let older = format!("{name}-");
        for e in fs::read_dir(copy.parent().unwrap()).unwrap().flatten() {
            if e.file_name().to_string_lossy().starts_with(&older) {
                _ = fs::remove_file(e.path());
            }
        }
        let part = copy.with_extension("part");
        fs::copy(&exe, &part).unwrap();
        fs::rename(&part, &copy).unwrap();
    }
    cache.as_mut().unwrap().insert(key, copy.clone());
    copy
}

/// A temp dir for Unix sockets: in `/tmp` when TMPDIR is too long for a socket path in it.
pub fn socket_dir() -> tempfile::TempDir {
    if std::env::temp_dir().as_os_str().len() < 64 {
        tempfile::tempdir()
    } else {
        tempfile::tempdir_in("/tmp")
    }
    .unwrap()
}

/// Builds `fake_pg` once and returns its executable.
pub fn fake_pg() -> PathBuf {
    static FAKE: OnceLock<PathBuf> = OnceLock::new();
    FAKE.get_or_init(|| bin("detached-fakes", "fake_pg"))
        .clone()
}

/// Builds `fake_tracker` once and returns its executable.
pub fn fake_tracker() -> PathBuf {
    static FAKE: OnceLock<PathBuf> = OnceLock::new();
    FAKE.get_or_init(|| bin("detached-fakes", "fake_tracker"))
        .clone()
}

/// Builds `fake_mcp` once and returns its executable.
pub fn fake_mcp() -> PathBuf {
    static FAKE: OnceLock<PathBuf> = OnceLock::new();
    FAKE.get_or_init(|| bin("detached-fakes", "fake_mcp"))
        .clone()
}

/// Builds `fake_hook` once and returns its executable.
pub fn fake_hook() -> PathBuf {
    static FAKE: OnceLock<PathBuf> = OnceLock::new();
    FAKE.get_or_init(|| bin("detached-fakes", "fake_hook"))
        .clone()
}

/// Builds `fake_files` once and returns its executable.
pub fn fake_files() -> PathBuf {
    static FAKE: OnceLock<PathBuf> = OnceLock::new();
    FAKE.get_or_init(|| bin("detached-fakes", "fake_files"))
        .clone()
}

/// Fails clearly when `perl` (with `POSIX`) is not on PATH.
#[cfg(unix)]
pub fn need_perl() {
    let status = Command::new("perl")
        .args(["-MPOSIX", "-e", ""])
        .status()
        .expect("perl is needed for this test");
    assert!(status.success(), "perl with POSIX is needed for this test");
}

/// Puts an empty program at `path`.
pub fn program(path: &Path) {
    fs::write(path, "").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// Whether `pid` runs, a zombie counting as gone.
pub fn alive(pid: u32) -> bool {
    if cfg!(windows) {
        let out = Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output()
            .unwrap();
        return String::from_utf8_lossy(&out.stdout).contains(&pid.to_string());
    }
    let out = Command::new("/bin/ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let stat = String::from_utf8_lossy(&out.stdout);
    !stat.trim().is_empty() && !stat.trim().starts_with('Z')
}

/// Runs the current test as a host, once exiting normally and once killed with its agent open.
#[cfg(unix)]
pub fn check_agent_host_exit<G>(start: impl FnOnce() -> (G, Vec<u32>)) {
    use std::io::Read;
    use std::process::Stdio;
    use std::time::Instant;

    const FILE: &str = "DETACHED_TEST_AGENT_PIDS";
    if let Some(path) = std::env::var_os(FILE) {
        let (_session, pids) = start();
        let tmp = PathBuf::from(&path).with_extension("tmp");
        fs::write(&tmp, serde_json::to_vec(&pids).unwrap()).unwrap();
        fs::rename(tmp, path).unwrap();
        let _ = std::io::stdin().read(&mut [0]);
        std::process::exit(0);
    }
    let exe = std::env::current_exe().unwrap();
    let test = std::thread::current().name().unwrap().to_owned();
    let dir = tempfile::tempdir().unwrap();
    std::thread::scope(|scope| {
        let handles: Vec<_> = [false, true]
            .into_iter()
            .map(|crash| {
                let (exe, test, root) = (&exe, &test, dir.path());
                scope.spawn(move || {
                    let file = root.join(crash.to_string());
                    let mut host = Command::new(exe)
                        .args(["--exact", test.as_str()])
                        .env(FILE, &file)
                        .env("TMPDIR", root)
                        .stdin(Stdio::piped())
                        .spawn()
                        .unwrap();
                    let deadline = Instant::now() + scaled(Duration::from_secs(60));
                    let pids: Vec<u32> = loop {
                        if let Ok(bytes) = fs::read(&file) {
                            break serde_json::from_slice(&bytes).unwrap();
                        }
                        assert!(
                            host.try_wait().unwrap().is_none(),
                            "fixture host exited early"
                        );
                        assert!(
                            Instant::now() < deadline,
                            "fixture host did not publish its PIDs"
                        );
                        std::thread::sleep(Duration::from_millis(10));
                    };
                    assert!(!pids.is_empty() && pids.iter().all(|&p| alive(p)));
                    let mut unrelated = Command::new("/bin/sleep").arg("300").spawn().unwrap();
                    if crash {
                        host.kill().unwrap();
                    } else {
                        drop(host.stdin.take());
                    }
                    assert_eq!(host.wait().unwrap().success(), !crash);
                    let deadline = Instant::now() + scaled(Duration::from_secs(15));
                    for pid in pids {
                        while alive(pid) {
                            assert!(
                                Instant::now() < deadline,
                                "PID {pid} survived host exit (crash={crash})"
                            );
                            std::thread::sleep(Duration::from_millis(10));
                        }
                    }
                    assert!(unrelated.try_wait().unwrap().is_none());
                    unrelated.kill().unwrap();
                    unrelated.wait().unwrap();
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
    });
}

/// `limit` stretched by how many times over the machine's cores are busy, for tests' waits.
pub fn scaled(limit: Duration) -> Duration {
    #[cfg(unix)]
    let load = {
        let mut avg = 0.0;
        // SAFETY: one sample into one f64; a failure leaves it 0.
        unsafe { libc::getloadavg(&mut avg, 1) };
        avg
    };
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    // Windows has no load average, and its CI runs the UI tests about three times slower.
    #[cfg(not(unix))]
    let load = 3.0 * cores as f64;
    limit.mul_f64((load / cores as f64).max(1.0))
}

/// Polls `done` until it holds, failing with `what` after a scaled 15 s.
pub fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + scaled(Duration::from_secs(15));
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Forward-slash form for POSIX `sh` scripts run by Git for Windows.
pub fn sh_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// File symlink; converts `/` to `\` on Windows so NTFS resolves relative targets.
pub fn symlink_file(target: impl AsRef<Path>, link: impl AsRef<Path>) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)
    }
    #[cfg(windows)]
    {
        let target = PathBuf::from(target.as_ref().to_string_lossy().replace('/', "\\"));
        std::os::windows::fs::symlink_file(target, link)
    }
}

/// Directory symlink; converts `/` to `\` on Windows so NTFS resolves relative targets.
pub fn symlink_dir(target: impl AsRef<Path>, link: impl AsRef<Path>) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)
    }
    #[cfg(windows)]
    {
        let target = PathBuf::from(target.as_ref().to_string_lossy().replace('/', "\\"));
        std::os::windows::fs::symlink_dir(target, link)
    }
}

/// Removes a directory symlink (`remove_dir` on Windows, `remove_file` on Unix).
pub fn remove_dir_symlink(link: impl AsRef<Path>) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        fs::remove_file(link)
    }
    #[cfg(windows)]
    {
        fs::remove_dir(link)
    }
}

/// Begins the log file of this test process, and reads what stands in it. All its tests write there: look for words of
/// your own.
pub fn logged() -> impl Fn() -> String {
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    let dir = DIR.get_or_init(|| tempfile::tempdir().unwrap()).path();
    crate::logger::start(dir, "a test");
    move || {
        crate::logger::flush();
        fs::read_to_string(crate::logger::path(dir)).unwrap_or_default()
    }
}

/// A mission called `name` whose worktrees are still to be made.
pub fn mission(core: &AppState, ws: &str, name: &str, requests: &[Request]) -> Result<Workset> {
    let (_, mut set) = sessions::new_mission(core, Some(ws))?;
    sessions::rename(core, ws, &set.id, name)?;
    for request in requests {
        set = sessions::begin_add(core, ws, &set.id, request)?;
    }
    Ok(set)
}

/// Runs the current test once more in a process of its own, as `setup` prepares it.
pub fn again(setup: impl FnOnce(&mut Command)) {
    let name = std::thread::current().name().unwrap().to_owned();
    alone(&name, setup).unwrap_or_else(|e| panic!("{e}"));
}

/// Runs the test `name`, an ignored one too, in a process of its own; its output when it fails.
pub fn alone(name: &str, setup: impl FnOnce(&mut Command)) -> std::result::Result<(), String> {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    setup(cmd.args(["--exact", name, "--include-ignored"]));
    let out = cmd.output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    // A name that no test has ends well too.
    match out.status.success() && said.contains(" 1 passed;") {
        true => Ok(()),
        false => Err(format!("{said}{}", String::from_utf8_lossy(&out.stderr))),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_test_alone_fails_when_it_is_missing_or_fails() {
        const CHILD: &str = "DETACHED_TEST_FAILS";
        assert!(std::env::var_os(CHILD).is_none(), "on purpose");
        let missing = super::alone("no_such_test", |_| {}).unwrap_err();
        assert!(missing.contains(" 0 passed"), "{missing}");
        let name = "testutil::tests::a_test_alone_fails_when_it_is_missing_or_fails";
        let failed = super::alone(name, |c| _ = c.env(CHILD, "1")).unwrap_err();
        assert!(failed.contains("on purpose"), "{failed}");
    }
}
