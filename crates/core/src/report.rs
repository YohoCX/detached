//! Read-only transfer of a selected HTML report and its referenced local illustrations.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;
use std::time::SystemTime;

use regex::Regex;
use serde::{Deserialize, Serialize};
use tempfile::{TempDir, TempPath};

use crate::{
    error::{Error, Result},
    os, sessions,
    state::AppState,
    store,
};

pub const CHUNK_SIZE: usize = 128 * 1024;
const MAX_HTML: u64 = 12 * 1024 * 1024;
const MAX_REPORT: u64 = 100 * 1024 * 1024;
const MAX_MEMBERS: usize = 256;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Source {
    pub session: String,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    pub path: String,
    pub length: u64,
    modified: SystemTime,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Manifest {
    pub name: String,
    pub parts: Vec<Part>,
}

pub fn is_html(path: &Path) -> bool {
    matches!(extension(path).as_str(), "html" | "htm")
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|p| p.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn private(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .is_some_and(|part| part.eq_ignore_ascii_case(".git"))
}

fn relative(path: &Path) -> bool {
    !path.as_os_str().is_empty() && path.components().all(|part| {
        matches!(part, Component::Normal(name) if !private(name) && name.to_str().is_some())
    })
}

fn source_root(core: &AppState, workspace: &str, source: &Source) -> Result<PathBuf> {
    let path = Path::new(&source.path);
    if !path.is_absolute() || !is_html(path) {
        return Err(Error::Other(
            "Select an HTML report in this workspace.".into(),
        ));
    }
    let full = os::canonical(path)?;
    let chat = sessions::chat_root(core, workspace, &source.session);
    let repos = core.list_repos(workspace);
    let roots = repos
        .iter()
        .map(|repo| Path::new(&repo.path))
        .chain(chat.as_deref());
    let permitted = roots
        .filter_map(|root| os::canonical(root).ok())
        .any(|root| full.strip_prefix(root).ok().is_some_and(relative));
    if !permitted || path.symlink_metadata()?.is_symlink() {
        return Err(Error::Other(
            "This report is outside the workspace's files.".into(),
        ));
    }
    Ok(full)
}

fn part(root: &Path, path: &Path) -> Result<Part> {
    if !relative(path) {
        return Err(Error::Other("Invalid report resource path.".into()));
    }
    let mut full = root.to_path_buf();
    for component in path.components() {
        full.push(component);
        if full.symlink_metadata()?.is_symlink() {
            return Err(Error::Other(
                "Symbolic links cannot be included in a report.".into(),
            ));
        }
    }
    let metadata = full.metadata()?;
    if !metadata.is_file() {
        return Err(Error::Other(
            "Each report resource must be a regular file.".into(),
        ));
    }
    Ok(Part {
        path: path
            .components()
            .map(|p| p.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
        length: metadata.len(),
        modified: metadata.modified()?,
    })
}

fn asset(raw: &str) -> Option<PathBuf> {
    let raw = raw.trim().split(['?', '#']).next()?;
    if raw.contains([':', '\\', '\0']) || raw.starts_with('/') {
        return None;
    }
    let mut bytes = Vec::new();
    let mut input = raw.as_bytes().iter().copied();
    while let Some(ch) = input.next() {
        if ch == b'%' {
            let hi = (input.next()? as char).to_digit(16)?;
            let lo = (input.next()? as char).to_digit(16)?;
            bytes.push((hi * 16 + lo) as u8);
        } else {
            bytes.push(ch);
        }
    }
    let name = String::from_utf8(bytes).ok()?;
    if name.contains([':', '\\', '\0']) {
        return None;
    }
    let path: PathBuf = Path::new(&name)
        .components()
        .filter(|part| !matches!(part, Component::CurDir))
        .collect();
    (relative(&path)
        && matches!(
            extension(&path).as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "bmp" | "svg"
        ))
    .then_some(path)
}

fn illustrations(html: &str) -> BTreeSet<PathBuf> {
    static TAGS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)<!--.*?-->|<(?:script|style)\b.*?</(?:script|style)\s*>|<(?:img|source)\b(?:[^"'<>]|"[^"]*"|'[^']*')*>"#).unwrap()
    });
    static SOURCE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)\s(src|srcset)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#).unwrap()
    });
    let mut paths = BTreeSet::new();
    for tag in TAGS.find_iter(html).map(|tag| tag.as_str()) {
        if !tag
            .get(..4)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("<img"))
            && !tag
                .get(..7)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("<source"))
        {
            continue;
        }
        for src in SOURCE.captures_iter(tag) {
            let Some(value) = (2..5).find_map(|i| src.get(i)).map(|m| m.as_str()) else {
                continue;
            };
            if src[1].eq_ignore_ascii_case("srcset") && !value.contains("data:") {
                paths.extend(
                    value
                        .split(',')
                        .filter_map(|option| asset(option.split_whitespace().next()?)),
                );
            } else {
                paths.extend(asset(value));
            }
        }
    }
    paths
}

pub fn manifest(core: &AppState, workspace: &str, source: &Source) -> Result<Manifest> {
    let full = source_root(core, workspace, source)?;
    let root = full
        .parent()
        .ok_or_else(|| Error::Other("The report has no folder.".into()))?;
    let name = full
        .file_name()
        .and_then(|p| p.to_str())
        .ok_or_else(|| Error::Other("The report needs a UTF-8 name.".into()))?;
    let html = part(root, Path::new(name))?;
    if html.length > MAX_HTML {
        return Err(Error::Other(
            "This HTML file exceeds the 12 MB preview limit.".into(),
        ));
    }
    let mut text = String::new();
    File::open(&full)?
        .take(MAX_HTML + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > MAX_HTML {
        return Err(Error::Other(
            "This HTML file exceeds the 12 MB preview limit.".into(),
        ));
    }
    let mut parts = vec![html];
    let mut total = parts[0].length;
    for path in illustrations(&text) {
        let resource = part(root, &path)?;
        total = total.saturating_add(resource.length);
        if total > MAX_REPORT || parts.len() >= MAX_MEMBERS {
            return Err(Error::Other(
                "The report bundle exceeds the transfer limit.".into(),
            ));
        }
        parts.push(resource);
    }
    Ok(Manifest {
        name: name.into(),
        parts,
    })
}

pub fn chunk(
    core: &AppState,
    workspace: &str,
    source: &Source,
    expected: &Part,
    offset: u64,
) -> Result<Vec<u8>> {
    let manifest = manifest(core, workspace, source)?;
    if offset >= expected.length || !manifest.parts.contains(expected) {
        return Err(Error::Other(
            "The report changed during transfer. Read the new version and retry.".into(),
        ));
    }
    let path = source_root(core, workspace, source)?;
    let mut file = path
        .parent()
        .ok_or_else(|| Error::Other("The report has no folder.".into()))?
        .to_path_buf();
    file.extend(expected.path.split('/'));
    let mut file = File::open(file)?;
    file.seek(SeekFrom::Start(offset))?;
    let size = (expected.length - offset).min(CHUNK_SIZE as u64) as usize;
    let mut buffer = vec![0; size];
    file.read_exact(&mut buffer)?;
    Ok(buffer)
}

/// Temporary staging directory for a report bundle being written locally.
pub struct Stage(TempDir);

impl Stage {
    pub fn path(&self) -> &Path {
        self.0.path()
    }
}

pub fn stage_in(folder: &Path) -> Result<Stage> {
    tempfile::Builder::new()
        .prefix(".detached-report-")
        .tempdir_in(folder)
        .map(Stage)
        .map_err(Into::into)
}

pub fn create_staged_part(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    OpenOptions::new().write(true).create_new(true).open(path)?;
    Ok(())
}

pub fn append_staged_part(path: &Path, chunk: &[u8]) -> Result<()> {
    OpenOptions::new()
        .append(true)
        .open(path)?
        .write_all(chunk)?;
    Ok(())
}

pub fn publish(stage: Stage, folder: &Path, manifest: &Manifest) -> Result<PathBuf> {
    let name = Path::new(&manifest.name);
    let stem = name
        .file_stem()
        .and_then(|part| part.to_str())
        .unwrap_or("Report");
    let ext = name
        .extension()
        .and_then(|part| part.to_str())
        .unwrap_or("html");
    let mut single = match manifest.parts.len() {
        1 => Some(TempPath::try_from_path(stage.path().join(name))?),
        _ => None,
    };
    store::under_free_name(stem, |free| {
        if let Some(staged) = single.take() {
            let target = folder.join(format!("{free}.{ext}"));
            let placed = staged.persist_noclobber(&target).map_err(|e| {
                single = Some(e.path);
                e.error
            });
            return placed.map(|()| target);
        }
        let taken = folder.join(free);
        fs::create_dir(&taken)?;
        let target = taken.join("Report");
        fs::rename(stage.path(), &target).inspect_err(|_| _ = fs::remove_dir(&taken))?;
        Ok(target.join(name))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_part(path: &str, length: u64) -> Part {
        Part {
            path: path.into(),
            length,
            modified: SystemTime::UNIX_EPOCH,
        }
    }

    #[test]
    fn stages_and_publishes_single_and_multipart_reports_without_clobbering() {
        let dir = tempfile::tempdir().unwrap();
        let single_manifest = Manifest {
            name: "summary.html".into(),
            parts: vec![fake_part("summary.html", 5)],
        };
        for expected_name in ["summary.html", "summary (2).html"] {
            let stage = stage_in(dir.path()).unwrap();
            let path = stage.path().join("summary.html");
            create_staged_part(&path).unwrap();
            append_staged_part(&path, b"hello").unwrap();
            let published = publish(stage, dir.path(), &single_manifest).unwrap();
            assert_eq!(published, dir.path().join(expected_name));
            assert_eq!(fs::read(&published).unwrap(), b"hello");
        }

        let multi_manifest = Manifest {
            name: "bundle.html".into(),
            parts: vec![fake_part("bundle.html", 4), fake_part("img/chart.png", 3)],
        };
        let stage = stage_in(dir.path()).unwrap();
        let html = stage.path().join("bundle.html");
        let img = stage.path().join("img/chart.png");
        create_staged_part(&html).unwrap();
        append_staged_part(&html, b"html").unwrap();
        create_staged_part(&img).unwrap();
        append_staged_part(&img, b"png").unwrap();
        let published = publish(stage, dir.path(), &multi_manifest).unwrap();
        assert_eq!(published, dir.path().join("bundle/Report/bundle.html"));
        assert_eq!(fs::read(&published).unwrap(), b"html");
        assert_eq!(
            fs::read(dir.path().join("bundle/Report/img/chart.png")).unwrap(),
            b"png"
        );
    }

    #[test]
    fn reads_manifest_and_chunks_for_report_with_subfolder_image() {
        let sb = crate::git::testutil::Sandbox::new();
        let repo = sb.path("repo");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir_all(repo.join("img")).unwrap();
        let html_path = repo.join("report.html");
        fs::write(&html_path, r#"<img src="img/chart.png">"#).unwrap();
        fs::write(repo.join("img/chart.png"), b"png-bytes").unwrap();
        sb.state
            .add_folder(None, repo.to_str().unwrap().into())
            .unwrap();
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let source = Source {
            session: String::new(),
            path: html_path.to_str().unwrap().into(),
        };
        let m = manifest(&sb.state, &ws, &source).unwrap();
        assert_eq!(m.name, "report.html");
        assert_eq!(m.parts.len(), 2);
        let img = m.parts.iter().find(|p| p.path == "img/chart.png").unwrap();
        assert_eq!(
            chunk(&sb.state, &ws, &source, img, 0).unwrap(),
            b"png-bytes"
        );
    }
}
