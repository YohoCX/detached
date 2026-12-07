//! Read-only transfer of a selected HTML report and its referenced local illustrations.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;
use std::time::SystemTime;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::{
    error::{Error, Result},
    sessions,
    state::AppState,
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
    let full = path.canonicalize()?;
    let chat = sessions::chat_root(core, workspace, &source.session);
    let repos = core.list_repos(workspace);
    let roots = repos
        .iter()
        .map(|repo| Path::new(&repo.path))
        .chain(chat.as_deref());
    let permitted = roots
        .filter_map(|root| root.canonicalize().ok())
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
            "This HTML file exceeds the 12 MiB preview limit.".into(),
        ));
    }
    let mut text = String::new();
    File::open(&full)?
        .take(MAX_HTML + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > MAX_HTML {
        return Err(Error::Other(
            "This HTML file exceeds the 12 MiB preview limit.".into(),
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
    let file = path.with_file_name(&expected.path);
    let mut file = File::open(file)?;
    file.seek(SeekFrom::Start(offset))?;
    let size = (expected.length - offset).min(CHUNK_SIZE as u64) as usize;
    let mut buffer = vec![0; size];
    file.read_exact(&mut buffer)?;
    Ok(buffer)
}
