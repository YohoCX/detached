//! Updates: `latest.json` in the latest GitHub release names a package per platform, and minisign
//! signs both. A package downloads to a temp file, is verified there and installed from it.

use std::collections::HashMap;
use std::env;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use minisign_verify::{PublicKey, Signature};
use semver::Version;
use serde::Deserialize;
use tempfile::TempPath;

use crate::error::{Error, Result};
use crate::state::Cancel;

#[cfg(any(target_os = "linux", test))]
pub mod deb;
#[cfg(any(target_os = "macos", all(target_os = "linux", test)))]
mod mac;
#[cfg(any(test, feature = "testutil"))]
pub mod testutil;

/// The release key's public half: the second line of its `minisign.pub`.
pub const PUBLIC_KEY: &str = "RWQA2ncifHAARGR4m3nVLn/10nR/FZjkpUc8ObrB5Ca4FS9UyD/QIzeZ";
pub const LATEST: &str = "https://github.com/YohoCX/detached/releases/latest/download";
pub const RELEASES: &str = "https://github.com/YohoCX/detached/releases";

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: Version,
    pub url: String,
    /// The `.minisig` file's text.
    pub signature: String,
}

/// Whether `candidate` and `current` are valid versions with `candidate > current`.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    matches!(
        (Version::parse(candidate), Version::parse(current)),
        (Ok(a), Ok(b)) if a > b
    )
}

/// The release `{base}/latest.json` has for this platform, when it is newer than `current` and the
/// file's signature by `key` holds.
pub fn check(base: &str, current: &str, key: &str) -> Result<Option<Release>> {
    check_platform(base, current, key, &platform())
}

pub fn check_deb(base: &str, current: &str, key: &str) -> Result<Option<Release>> {
    check_platform(base, current, key, &format!("{}-deb", platform()))
}

fn check_platform(base: &str, current: &str, key: &str, platform: &str) -> Result<Option<Release>> {
    let get = |file| get(&format!("{base}/{file}"));
    let json = get("latest.json")?;
    let signature = get("latest.json.minisig")?;
    verify(&json, &String::from_utf8_lossy(&signature), key)?;
    release(&json, platform, current)
}

/// This machine's key in `latest.json`'s platforms: an Apple silicon Mac takes its own build even
/// when this one runs under Rosetta.
pub(crate) fn platform() -> String {
    #[cfg(target_os = "macos")]
    if apple_silicon() {
        return "macos-aarch64".into();
    }
    format!("{}-{}", env::consts::OS, env::consts::ARCH)
}

#[cfg(target_os = "macos")]
fn apple_silicon() -> bool {
    let (mut v, mut len) = (0i32, size_of::<i32>());
    // SAFETY: the name is NUL-terminated and `v` holds the int the key returns.
    let r = unsafe {
        libc::sysctlbyname(
            c"hw.optional.arm64".as_ptr(),
            (&raw mut v).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    r == 0 && v == 1
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Progress {
    /// Bytes so far, and the length when the server sent one.
    Received(u64, Option<u64>),
    Verifying,
}

const PACKAGE: &str = ".detached-package";

/// The release's package in a temp file in `dir` once its signature by `key` holds. The file goes
/// with the result, and at once on an error or a cancel.
pub fn download(
    release: &Release,
    key: &str,
    dir: &Path,
    cancel: &Cancel,
    progress: &dyn Fn(Progress),
) -> Result<TempPath> {
    fs::create_dir_all(dir)?;
    // A quit skips the TempPath's drop, so a quit's package is still here.
    clear(dir, Duration::ZERO)?;
    // Up to 0.11.3 it lay there; one of today may belong to a Detached that runs.
    let _ = clear(&env::temp_dir(), Duration::from_secs(24 * 60 * 60));
    let mut file = tempfile::Builder::new().prefix(PACKAGE).tempfile_in(dir)?;
    let mut received = 0u64;
    stream_sized(
        &release.url,
        || cancel.load(Ordering::Relaxed),
        |chunk, total| {
            file.write_all(chunk)?;
            received += chunk.len() as u64;
            progress(Progress::Received(received, total));
            Ok(())
        },
    )?;
    progress(Progress::Verifying);
    file.rewind()?;
    verify_file(file.as_file_mut(), &release.signature, key)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    Ok(file.into_temp_path())
}

/// Removes the packages in `dir` that are older than `age`.
fn clear(dir: &Path, age: Duration) -> Result<()> {
    for e in fs::read_dir(dir)?.flatten() {
        let old = || {
            e.metadata()?
                .modified()?
                .elapsed()
                .map_err(io::Error::other)
        };
        if e.file_name().to_string_lossy().starts_with(PACKAGE) && old().is_ok_and(|a| a >= age) {
            let _ = fs::remove_file(e.path());
        }
    }
    Ok(())
}

fn release(json: &[u8], platform: &str, current: &str) -> Result<Option<Release>> {
    #[derive(Deserialize)]
    struct Latest {
        version: Version,
        platforms: HashMap<String, Package>,
    }
    #[derive(Deserialize)]
    struct Package {
        url: String,
        signature: String,
    }
    let mut latest: Latest = serde_json::from_slice(json)?;
    let current = Version::parse(current).map_err(|e| Error::Other(e.to_string()))?;
    let package = latest.platforms.remove(platform);
    Ok(package
        .filter(|_| latest.version > current)
        .map(|p| Release {
            version: latest.version,
            url: p.url,
            signature: p.signature,
        }))
}

pub(crate) fn fail(url: &str, e: &dyn std::fmt::Display) -> Error {
    Error::Other(format!("{url}: {e}"))
}

const MAX_MANIFEST: usize = 4 * 1024 * 1024;
const HTTP_TIMEOUT: Duration = Duration::from_secs(30);

fn call_with(
    url: &str,
    global: Option<Duration>,
    io: Duration,
) -> Result<ureq::http::Response<ureq::Body>> {
    let config = ureq::Agent::config_builder()
        .timeout_global(global)
        .timeout_connect(Some(io))
        .timeout_recv_response(Some(io))
        .timeout_per_read(Some(io));
    ureq::Agent::new_with_config(config.build())
        .get(url)
        .call()
        .map_err(|e| crate::error::unread(url, &e))
}

pub(crate) fn call(url: &str) -> Result<ureq::http::Response<ureq::Body>> {
    call_with(url, None, HTTP_TIMEOUT)
}

pub(crate) fn get(url: &str) -> Result<Vec<u8>> {
    let mut data = vec![];
    call_with(url, Some(HTTP_TIMEOUT), HTTP_TIMEOUT)?
        .body_mut()
        .as_reader()
        .take(MAX_MANIFEST as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|e| fail(url, &e))?;
    if data.len() > MAX_MANIFEST {
        return Err(fail(url, &"response exceeded 4 MB"));
    }
    Ok(data)
}

/// Streams `url` in chunks off a reader thread so `cancelled` aborts a stalled read without
/// keeping the caller's file handles open.
pub(crate) fn stream(
    url: &str,
    cancelled: impl Fn() -> bool,
    mut on_chunk: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    stream_sized(url, cancelled, |chunk, _| on_chunk(chunk))
}

fn stream_sized(
    url: &str,
    cancelled: impl Fn() -> bool,
    mut on_chunk: impl FnMut(&[u8], Option<u64>) -> Result<()>,
) -> Result<()> {
    if cancelled() {
        return Err(Error::Cancelled);
    }
    let (tx, rx) = mpsc::sync_channel::<Result<(Option<u64>, Vec<u8>)>>(4);
    let target = url.to_owned();
    thread::Builder::new()
        .name("http-download".into())
        .spawn(move || {
            let mut response = match call(&target) {
                Ok(r) => r,
                Err(e) => {
                    let _ = tx.send(Err(e));
                    return;
                }
            };
            let total = response.body().content_length();
            let mut body = response.body_mut().as_reader();
            let mut buf = vec![0u8; 1 << 16];
            loop {
                match body.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if tx.send(Ok((total, buf[..n].to_vec()))).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Err(fail(&target, &e)));
                        break;
                    }
                }
            }
        })?;
    loop {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Ok((total, chunk))) => on_chunk(&chunk, total)?,
            Ok(Err(e)) => return Err(e),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}

pub(crate) struct CancelReader<'a, R> {
    inner: R,
    cancel: &'a Cancel,
}

impl<'a, R> CancelReader<'a, R> {
    pub(crate) fn new(inner: R, cancel: &'a Cancel) -> Self {
        Self { inner, cancel }
    }
}

impl<R: Read> Read for CancelReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(std::io::Error::other("cancelled"));
        }
        self.inner.read(buf)
    }
}

fn keys(signature: &str, key: &str) -> Result<(PublicKey, Signature)> {
    Ok((
        PublicKey::from_base64(key).map_err(bad)?,
        Signature::decode(signature).map_err(bad)?,
    ))
}

fn bad(e: minisign_verify::Error) -> Error {
    Error::Other(format!("signature: {e}"))
}

pub(crate) fn verify(data: &[u8], signature: &str, key: &str) -> Result<()> {
    let (key, signature) = keys(signature, key)?;
    key.verify(data, &signature, false).map_err(bad)
}

fn verify_file(file: &mut File, signature: &str, key: &str) -> Result<()> {
    let (key, signature) = keys(signature, key)?;
    let mut stream = key.verify_stream(&signature).map_err(bad)?;
    let mut chunk = vec![0; 1 << 16];
    loop {
        match file.read(&mut chunk)? {
            0 => return stream.finalize().map_err(bad),
            n => stream.update(&chunk[..n]),
        }
    }
}

/// How this copy was installed, which decides how it updates.
#[derive(Clone, Debug, PartialEq)]
pub enum Install {
    /// The `.app` bundle.
    Mac(PathBuf),
    /// By the NSIS installer, which an update runs again.
    Windows,
    AppImage(PathBuf),
    /// By the `.deb`, which only the package manager updates.
    Deb,
    /// By the `.rpm`, as the `.deb`.
    Rpm,
}

/// The AppImage this app runs from. Children of another one inherit its variables; ours runs from
/// its own mount.
pub fn own_appimage() -> Option<PathBuf> {
    let mount = env::var_os("APPDIR")?;
    let ours = env::current_exe().ok()?.starts_with(mount);
    env::var_os("APPIMAGE").filter(|_| ours).map(PathBuf::from)
}

impl Install {
    pub fn packaged(&self) -> bool {
        matches!(self, Install::Deb | Install::Rpm)
    }

    /// Whether this copy's folder can be written to for an in-place update.
    pub fn writable(&self) -> bool {
        let path = match self {
            Install::Mac(path) | Install::AppImage(path) => path,
            Install::Windows => return true,
            Install::Deb | Install::Rpm => return false,
        };
        let Some(dir) = path.parent() else {
            return false;
        };
        tempfile::Builder::new()
            .prefix(".detached-write-check-")
            .tempfile_in(dir)
            .is_ok()
    }

    /// None when not run from a release package: cargo runs, `make app`, tests.
    pub fn current() -> Option<Install> {
        let exe = env::current_exe().ok()?;
        let dir = exe.parent()?;
        if cfg!(target_os = "macos") {
            let app = dir.parent()?.parent()?;
            let bundle = dir.ends_with("Contents/MacOS") && app.extension()? == "app";
            return bundle.then(|| Install::Mac(app.into()));
        }
        if cfg!(windows) {
            return dir
                .join("uninstall.exe")
                .exists()
                .then_some(Install::Windows);
        }
        own_appimage().map(Install::AppImage).or_else(|| {
            let deb = Path::new("/var/lib/dpkg/info/detached.list").exists();
            let of = if deb { Install::Deb } else { Install::Rpm };
            (exe == Path::new("/usr/bin/detached")).then_some(of)
        })
    }

    /// Puts the verified package in place without starting it yet; call [`Self::start_again`]
    /// right before exiting.
    pub fn apply(&self, package: &Path, cache_dir: &Path) -> Result<Option<PathBuf>> {
        match self {
            #[cfg(target_os = "macos")]
            Install::Mac(app) => mac::apply(app, package).map(|()| None),
            #[cfg(not(target_os = "macos"))]
            Install::Mac(_) => Err(Error::Other("macOS updates require macOS".into())),
            Install::AppImage(image) => replace_file(image, package).map(|()| None),
            Install::Windows => stage_windows(package, cache_dir).map(Some),
            Install::Deb | Install::Rpm => {
                Err(Error::Other("the package manager updates it".into()))
            }
        }
    }

    /// Starts the already-applied update once this process exits.
    pub fn start_again(&self, staged: Option<&Path>) -> Result<()> {
        match self {
            #[cfg(target_os = "macos")]
            Install::Mac(app) => {
                let _ = staged;
                mac::start_again(app)
            }
            #[cfg(not(target_os = "macos"))]
            Install::Mac(_) => {
                let _ = staged;
                Err(Error::Other("macOS updates require macOS".into()))
            }
            Install::AppImage(image) => {
                let _ = staged;
                let host = is_host().then_some(HOST.as_ref());
                relaunch(&[&[image.as_os_str()], host.as_slice()].concat())
            }
            Install::Windows => {
                let setup =
                    staged.ok_or_else(|| Error::Other("No staged update installer".into()))?;
                relaunch_windows(setup)
            }
            Install::Deb | Install::Rpm => {
                let _ = staged;
                let path = Path::new("/usr/bin/detached");
                let exe = if path.exists() {
                    path.to_path_buf()
                } else {
                    env::current_exe()?
                };
                let host = is_host().then_some(HOST.as_ref());
                relaunch(&[&[exe.as_os_str()], host.as_slice()].concat())
            }
        }
    }
}

const WINDOWS_SETUP_PREFIX: &str = "Detached-setup-";
const WINDOWS_SETUP_SUFFIX: &str = ".exe";
const UNDONE_MARKER: &str = ".undone";

/// Removes staged update files left by an interrupted or completed update.
pub fn clean_stale(cache_dir: &Path) {
    let _ = clean_windows_setups(cache_dir);
    if let Some(Install::AppImage(image)) = Install::current() {
        clean_appimage_new(&image);
    }
}

fn undone_marker(data_dir: &Path) -> PathBuf {
    data_dir.join("updates").join(UNDONE_MARKER)
}

/// Notes that an unfinished update was rolled back so the next start tells the person.
pub fn mark_undone(data_dir: &Path) {
    let path = undone_marker(data_dir);
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let _ = fs::write(&path, b"");
}

/// Whether the launch before this one rolled back an unfinished update; clears the note.
pub fn take_undone(data_dir: &Path) -> bool {
    fs::remove_file(undone_marker(data_dir)).is_ok()
}

fn stage_windows(package: &Path, cache_dir: &Path) -> Result<PathBuf> {
    fs::create_dir_all(cache_dir)?;
    let _ = clean_windows_setups(cache_dir);
    let mut src = File::open(package)?;
    let mut dst = tempfile::Builder::new()
        .prefix(WINDOWS_SETUP_PREFIX)
        .suffix(WINDOWS_SETUP_SUFFIX)
        .tempfile_in(cache_dir)?;
    io::copy(&mut src, &mut dst)?;
    dst.as_file().sync_all()?;
    let (_, path) = dst.keep().map_err(|e| e.error)?;
    Ok(path)
}

fn clean_windows_setups(dir: &Path) -> Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(WINDOWS_SETUP_PREFIX) && name.ends_with(WINDOWS_SETUP_SUFFIX) {
            let _ = fs::remove_file(entry.path());
        }
    }
    Ok(())
}

/// Waits for this process to exit before starting NSIS so quit hooks finish first.
fn relaunch_windows(setup: &Path) -> Result<()> {
    let script = "$p = [int]$env:DETACHED_UPDATE_PID; $s = $env:DETACHED_UPDATE_SETUP; \
        Remove-Item Env:DETACHED_UPDATE_PID, Env:DETACHED_UPDATE_SETUP -ErrorAction SilentlyContinue; \
        Wait-Process -Id $p -Timeout 30 -ErrorAction SilentlyContinue; \
        Start-Process -FilePath $s -ArgumentList '/S','/NS','/R'";
    let mut cmd = Command::new("powershell.exe");
    crate::os::group(&mut cmd)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            script,
        ])
        .env("DETACHED_UPDATE_PID", process::id().to_string())
        .env("DETACHED_UPDATE_SETUP", setup)
        .stdin(process::Stdio::null())
        .stdout(process::Stdio::null())
        .stderr(process::Stdio::null());
    if cmd.spawn().is_err() {
        Command::new(setup).args(["/S", "/NS", "/R"]).spawn()?;
    }
    Ok(())
}

/// Repairs an interrupted bundle update. The executable to restart if this invocation
/// had already loaded the rejected bundle.
#[cfg(target_os = "macos")]
pub fn recover_running_app() -> Result<Option<PathBuf>> {
    mac::recover_running_app()
}

fn appimage_new(path: &Path) -> PathBuf {
    let mut new = path.as_os_str().to_owned();
    new.push(".new");
    PathBuf::from(new)
}

fn clean_appimage_new(image: &Path) {
    let _ = fs::remove_file(appimage_new(image));
}

/// Copies `package` next to `path` and renames it over `path`, executable.
fn replace_file(path: &Path, package: &Path) -> Result<()> {
    let new = appimage_new(path);
    let result = (|| {
        fs::copy(package, &new)?;
        #[cfg(unix)]
        fs::set_permissions(&new, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
        fs::rename(&new, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&new);
    }
    result
}

const HOST: &str = "--host-service";

fn is_host() -> bool {
    env::args_os().any(|a| a == HOST)
}

/// Runs `cmd` once this process has exited, in a group of its own: launchd ends the one of a job.
fn relaunch(cmd: &[&OsStr]) -> Result<()> {
    let wait = r#"while kill -0 "$0" 2>/dev/null; do sleep 0.2; done; exec "$@""#;
    crate::os::group(&mut Command::new("sh"))
        .args(["-c", wait])
        .arg(process::id().to_string())
        .args(cmd)
        .spawn()?;
    Ok(())
}

#[cfg(any(target_os = "linux", test))]
fn run(cmd: &mut Command) -> Result<()> {
    let out = cmd.output()?;
    if out.status.success() {
        return Ok(());
    }
    Err(Error::Other(
        String::from_utf8_lossy(&out.stderr).trim().into(),
    ))
}

#[cfg(test)]
mod tests;
