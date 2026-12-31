use std::collections::HashMap;
use std::path::{Path, PathBuf};

use detached_core::error::{Error, Result};
use detached_core::git::{self, diff, files, patch::FilePatch};
use detached_core::state::AppState;
use detached_core::types::{CompareBase, Content, FileChange, FileEntry, Side};
use detached_core::{api, os};
use gpui::{App, Task};
use serde::{Deserialize, Serialize};

use super::{Call, Reply, Scope, ScopeId, WriteOutcome, invalid};
use crate::doc::{DiffDoc, Doc, Location};
use crate::{blocking, invalidate};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum FileSource {
    Repo {
        repo: String,
        rev: Option<String>,
        path: String,
    },
    Loose(String),
}

impl FileSource {
    pub fn draft_path(&self) -> Option<PathBuf> {
        match self {
            Self::Repo {
                repo,
                rev: None,
                path,
            } => Some(PathBuf::from(detached_core::any_path::join(repo, path))),
            Self::Loose(path) => Some(PathBuf::from(path)),
            _ => None,
        }
    }
}

#[derive(Serialize, Deserialize)]
pub enum FileSettingsEdit {
    Hidden { pattern: String, add: bool },
    HideName(String),
}

#[derive(Serialize, Deserialize)]
pub enum FileData {
    Content(Content),
    Image(#[serde(with = "super::wire::bytes")] Vec<u8>),
}

#[derive(Serialize, Deserialize)]
pub struct FileRead {
    pub data: FileData,
    pub repo: Option<PathBuf>,
}

#[derive(Serialize, Deserialize)]
pub struct PreviewDocs {
    pub paths: Vec<String>,
    pub readme: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileStamp {
    pub len: u64,
    pub modified_secs: u64,
    pub modified_nanos: u32,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct OpenedFile {
    pub session: Option<String>,
    pub doc: Doc,
}

impl Scope {
    pub fn save_file(
        &self,
        cx: &App,
        source: FileSource,
        text: String,
        base: Option<[u8; 32]>,
    ) -> Task<WriteOutcome<diff::TextWrite>> {
        self.write_call(
            cx,
            None,
            Call::SaveFile { source, text, base },
            |reply| match reply {
                Reply::FileSaved(saved) => Ok(saved),
                _ => Err(invalid()),
            },
        )
    }

    pub fn edit_file_settings(&self, cx: &App, edit: FileSettingsEdit) -> Task<WriteOutcome<()>> {
        self.write_call(
            cx,
            None,
            Call::EditFileSettings(edit),
            |reply| match reply {
                Reply::Written => Ok(()),
                _ => Err(invalid()),
            },
        )
    }

    pub fn file_tree(
        &self,
        cx: &App,
        repo: String,
        rev: Option<String>,
        dir: Option<String>,
    ) -> Task<Result<Vec<FileEntry>>> {
        self.query(cx, Call::FileTree { repo, rev, dir }, |reply| match reply {
            Reply::FileTree(entries) => Ok(entries),
            _ => Err(invalid()),
        })
    }

    pub fn read_file(&self, cx: &App, source: FileSource, image: bool) -> Task<Result<FileRead>> {
        self.query(cx, Call::ReadFile { source, image }, |reply| match reply {
            Reply::FileRead(file) => Ok(file),
            _ => Err(invalid()),
        })
    }

    pub fn preview_docs(&self, cx: &App, repo: String) -> Task<Result<PreviewDocs>> {
        self.query(cx, Call::PreviewDocs(repo), |reply| match reply {
            Reply::PreviewDocs(docs) => Ok(docs),
            _ => Err(invalid()),
        })
    }

    pub fn inline_image(
        &self,
        cx: &App,
        root: String,
        rev: Option<String>,
        path: String,
    ) -> Task<Result<Option<String>>> {
        self.query(
            cx,
            Call::InlineImage { root, rev, path },
            |reply| match reply {
                Reply::InlineImage(image) => Ok(image),
                _ => Err(invalid()),
            },
        )
    }

    pub fn file_patch(&self, cx: &App, doc: DiffDoc) -> Task<Result<FilePatch>> {
        self.query(cx, Call::FilePatch(doc), |reply| match reply {
            Reply::FilePatch(patch) => Ok(patch),
            _ => Err(invalid()),
        })
    }

    pub fn file_stamps(
        &self,
        cx: &App,
        repo: String,
        paths: Vec<String>,
    ) -> Task<Result<HashMap<String, Option<FileStamp>>>> {
        let call = Call::FileStamps { repo, paths };
        self.query(cx, call, |reply| match reply {
            Reply::FileStamps(stamps) => Ok(stamps),
            _ => Err(invalid()),
        })
    }

    pub fn compare_files(
        &self,
        cx: &App,
        repo: String,
        base: String,
        target: Option<String>,
    ) -> Task<Result<(CompareBase, Vec<FileChange>)>> {
        let call = Call::CompareFiles { repo, base, target };
        self.query(cx, call, |reply| match reply {
            Reply::ComparedFiles(info, changes) => Ok((info, changes)),
            _ => Err(invalid()),
        })
    }

    pub fn check_compare_base(&self, cx: &App, repo: String, base: String) -> Task<Result<()>> {
        if self.host_level() < 4 {
            let fallback = self.compare_files(cx, repo, base, None);
            return cx.spawn(async move |_| fallback.await.map(|_| ()));
        }
        self.query(cx, Call::CheckCompareBase { repo, base }, super::written)
    }

    pub fn resolve_files(
        &self,
        cx: &App,
        paths: Vec<PathBuf>,
        places: Vec<(String, String)>,
    ) -> Task<Result<Vec<OpenedFile>>> {
        self.query(
            cx,
            Call::ResolveFiles { paths, places },
            |reply| match reply {
                Reply::OpenedFiles(files) => Ok(files),
                _ => Err(invalid()),
            },
        )
    }
}

fn absolute(path: &Path) -> Result<&Path> {
    if path.is_absolute() {
        Ok(path)
    } else {
        Err(Error::Other(format!(
            "Expected an absolute path: {}",
            path.display()
        )))
    }
}

pub(super) fn preview_docs(repo: &str) -> Result<Reply> {
    let repo = absolute(Path::new(repo))?;
    let paths = detached_core::docs::Docs::read(repo)
        .all
        .into_iter()
        .map(|doc| doc.path)
        .collect();
    Ok(Reply::PreviewDocs(PreviewDocs {
        paths,
        readme: repo.join("README.md").is_file(),
    }))
}

pub(super) fn save(
    source: FileSource,
    text: String,
    base: Option<Option<[u8; 32]>>,
    scope: &ScopeId,
    cx: &mut App,
) -> Task<Result<Reply>> {
    let core = crate::core(cx).clone();
    let scope = scope.clone();
    let write = blocking::run(cx, move || {
        let (file, repo, result) = match source {
            FileSource::Repo {
                repo,
                rev: None,
                path,
            } => {
                let root = absolute(Path::new(&repo))?;
                let file = PathBuf::from(detached_core::any_path::join(&repo, &path));
                let result = git::locked(&core, &os::canonical(root)?, || {
                    if !files::working_file(root, &path) {
                        return Err(Error::Other("Invalid working-tree file path".into()));
                    }
                    // Repo tabs display a symlink's target string, not its target file.
                    if file.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
                        return Err(Error::Other(
                            "not saved: the path is not a regular file".into(),
                        ));
                    }
                    diff::save_text_in(&core, &file, &text, base)
                })?;
                (file, Some(repo), result)
            }
            FileSource::Loose(path) => {
                let file = absolute(Path::new(&path))?;
                let result = diff::save_text_in(&core, file, &text, base)?;
                let repo = api::repo_root(file).and_then(|p| p.into_os_string().into_string().ok());
                (file.to_path_buf(), repo, result)
            }
            _ => return Err(Error::Other("Historical files are read-only".into())),
        };
        Ok((file, repo, result))
    });
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let (file, repo, result) = write.await?;
            if matches!(result, diff::TextWrite::Saved(_)) {
                cx.update(|cx| invalidate::saved_file(cx, &scope, &file, repo.as_deref()));
            }
            Ok(Reply::FileSaved(result))
        },
    )
}

pub(super) fn edit_settings(edit: FileSettingsEdit, cx: &App) -> Task<Result<Reply>> {
    let core = crate::core(cx).clone();
    blocking::save(cx, move || {
        match edit {
            FileSettingsEdit::Hidden { pattern, add } => files::change_hidden(&core, pattern, add)?,
            FileSettingsEdit::HideName(name) => files::hide(&core, &name)?,
        };
        Ok(Reply::Written)
    })
}

pub(super) fn cached_changes(cx: &App, scope: &ScopeId, repo: &str) -> Option<Vec<FileChange>> {
    crate::workspace::Workspace::get(cx)
        .repo_in(scope, repo)?
        .read(cx)
        .status
        .as_ref()?
        .as_ref()
        .ok()
        .map(|s| s.changes.clone())
}

pub(super) fn tree(
    core: &AppState,
    repo: &str,
    rev: Option<&str>,
    dir: Option<&str>,
    cached: Option<&[FileChange]>,
) -> Result<Reply> {
    let repo = absolute(Path::new(repo))?;
    match dir {
        Some(dir) => files::children(repo, dir),
        None => files::tree_with_changes(&core.env(), repo, rev, cached),
    }
    .map(Reply::FileTree)
}

pub(super) fn read(core: &AppState, source: FileSource, image: bool) -> Result<Reply> {
    let (data, repo) = match source {
        FileSource::Repo { repo, rev, path } => {
            absolute(Path::new(&repo))?;
            let rev = rev.as_deref();
            let bytes = if image {
                api::read_image_bytes(core, &repo, rev, &path)?
            } else {
                None
            };
            let data = match bytes {
                Some(bytes) => FileData::Image(bytes),
                None => FileData::Content(api::read_file(core, &repo, rev, &path)?),
            };
            (data, None)
        }
        FileSource::Loose(path) => {
            let file = absolute(Path::new(&path))?;
            let bytes = if image {
                api::read_loose_image(file)?
            } else {
                None
            };
            let data = match bytes {
                Some(bytes) => FileData::Image(bytes),
                None => FileData::Content(match api::read_loose(file) {
                    Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                        Content::Missing
                    }
                    result => result?,
                }),
            };
            (data, api::repo_root(file))
        }
    };
    Ok(Reply::FileRead(FileRead { data, repo }))
}

pub(super) fn inline_image(
    core: &AppState,
    root: &str,
    rev: Option<&str>,
    path: &str,
) -> Result<Reply> {
    absolute(Path::new(root))?;
    api::read_image(core, root, rev, path).map(Reply::InlineImage)
}

pub(super) fn patch(core: &AppState, doc: DiffDoc) -> Result<Reply> {
    absolute(Path::new(&doc.repo))?;
    api::file_patch(
        core,
        &doc.repo,
        &doc.path,
        doc.orig_path.as_deref(),
        &doc.left,
        &doc.right,
    )
    .map(Reply::FilePatch)
}

pub(super) fn stamps(repo: &str, paths: &[String]) -> Result<Reply> {
    let root = Path::new(repo);
    absolute(root)?;
    let mut out = HashMap::with_capacity(paths.len());
    for path in paths {
        let stamp = if files::working_file(root, path) {
            let full = root.join(path);
            let meta = std::fs::metadata(&full).or_else(|_| std::fs::symlink_metadata(&full));
            meta.ok().map(|m| {
                let (secs, nanos) = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or((0, 0), |d| (d.as_secs(), d.subsec_nanos()));
                FileStamp {
                    len: m.len(),
                    modified_secs: secs,
                    modified_nanos: nanos,
                }
            })
        } else {
            None
        };
        out.insert(path.clone(), stamp);
    }
    Ok(Reply::FileStamps(out))
}

pub(super) fn check_compare_base(core: &AppState, repo: &str, base: &str) -> Result<Reply> {
    let repo = absolute(Path::new(repo))?;
    git::compare::check_base(&core.env(), repo, base).map(|()| Reply::Written)
}

pub(super) fn compare(
    core: &AppState,
    repo: &str,
    base: &str,
    target: Option<&str>,
    cached: Option<Vec<FileChange>>,
) -> Result<Reply> {
    absolute(Path::new(repo))?;
    let info = match target {
        Some(target) => api::compare_work(core, repo, target, base)?,
        None => api::compare_base(core, repo, Some(base).filter(|b| !b.is_empty()))?,
    };
    let from = Side::Rev {
        rev: info.merge_base.clone(),
    };
    let mut changes =
        diff::list_changes_with(&core.env(), Path::new(repo), &from, &Side::Worktree, cached)?;
    changes.sort_by_cached_key(|c| (c.path.to_lowercase(), c.path.clone()));
    Ok(Reply::ComparedFiles(info, changes))
}

pub(super) fn resolve(
    file: &Path,
    places: &[(String, String)],
    home: Option<&Path>,
) -> Option<OpenedFile> {
    let file = match file.to_str().and_then(detached_core::any_path::home_tail) {
        Some(Some(rest)) => home?.join(rest),
        Some(None) => return None,
        None => file.to_owned(),
    };
    let file = os::canonical(absolute(&file).ok()?)
        .ok()
        .filter(|f| f.is_file())?;
    let held = places.iter().filter_map(|(session, repo)| {
        let root = os::canonical(absolute(Path::new(repo)).ok()?).ok()?;
        let path = files::slashed(file.strip_prefix(&root).ok()?.to_str()?);
        Some((root.components().count(), session, repo, path))
    });
    Some(match held.reduce(|a, b| if b.0 > a.0 { b } else { a }) {
        Some((_, session, repo, path)) => OpenedFile {
            session: Some(session.clone()),
            doc: Location {
                repo: repo.clone(),
                rev: None,
                path,
                line: None,
                doc: None,
            }
            .into(),
        },
        None => OpenedFile {
            session: None,
            doc: Doc::Loose(file.to_string_lossy().into_owned()),
        },
    })
}

#[cfg(test)]
mod tests;
