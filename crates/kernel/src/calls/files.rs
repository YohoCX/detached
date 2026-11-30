use std::path::{Path, PathBuf};

use detached_core::error::{Error, Result};
use detached_core::git::{files, patch::FilePatch};
use detached_core::state::AppState;
use detached_core::types::{CompareBase, Content, FileChange, FileEntry, Side};
use detached_core::{api, os};
use gpui::{App, Task};
use serde::{Deserialize, Serialize};

use super::{Call, Reply, Scope, invalid};
use crate::doc::{DiffDoc, Doc, Location};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum FileSource {
    Repo {
        repo: String,
        rev: Option<String>,
        path: String,
    },
    Loose(String),
}

#[derive(Serialize, Deserialize)]
pub enum FileData {
    Content(Content),
    Image(Vec<u8>),
}

#[derive(Serialize, Deserialize)]
pub struct FileRead {
    pub data: FileData,
    pub repo: Option<PathBuf>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct OpenedFile {
    pub session: Option<String>,
    pub doc: Doc,
}

impl Scope {
    pub fn file_tree(
        &self,
        cx: &App,
        repo: String,
        rev: Option<String>,
        dir: Option<String>,
    ) -> Task<Result<Vec<FileEntry>>> {
        self.query(
            cx,
            Call::FileTree { repo, rev, dir },
            |reply| match reply {
                Reply::FileTree(entries) => Ok(entries),
                _ => Err(invalid()),
            },
        )
    }

    pub fn read_file(&self, cx: &App, source: FileSource, image: bool) -> Task<Result<FileRead>> {
        self.query(cx, Call::ReadFile { source, image }, |reply| match reply {
            Reply::FileRead(file) => Ok(file),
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

    pub fn compare_files(
        &self,
        cx: &App,
        repo: String,
        base: String,
    ) -> Task<Result<(CompareBase, Vec<FileChange>)>> {
        self.query(cx, Call::CompareFiles { repo, base }, |reply| match reply {
            Reply::ComparedFiles(info, changes) => Ok((info, changes)),
            _ => Err(invalid()),
        })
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

pub(super) fn tree(
    core: &AppState,
    repo: &str,
    rev: Option<&str>,
    dir: Option<&str>,
) -> Result<Reply> {
    let repo = absolute(Path::new(repo))?;
    let settings = Default::default();
    match dir {
        Some(dir) => files::children(repo, dir, &settings),
        None => files::tree(&core.env(), repo, rev, &settings),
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
                None => FileData::Content(api::read_loose(file)?),
            };
            (data, api::repo_root(core, file))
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

pub(super) fn compare(core: &AppState, repo: &str, base: &str) -> Result<Reply> {
    absolute(Path::new(repo))?;
    let info = api::compare_base(core, repo, Some(base).filter(|b| !b.is_empty()))?;
    let from = Side::Rev {
        rev: info.merge_base.clone(),
    };
    let mut changes = api::list_changes(core, repo, &from, &Side::Worktree)?;
    changes.sort_by_cached_key(|c| (c.path.to_lowercase(), c.path.clone()));
    Ok(Reply::ComparedFiles(info, changes))
}

pub(super) fn resolve(file: &Path, places: &[(String, String)]) -> Option<OpenedFile> {
    let file = os::canonical(absolute(file).ok()?)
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
mod tests {
    use std::fs;
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;
    use gpui::TestAppContext;

    use super::*;

    #[test]
    fn resolves_to_the_deepest_checkout_and_keeps_ties_in_order() {
        let sb = Sandbox::new();
        let outer = sb.path("outer");
        let inner = outer.join("inner");
        fs::create_dir_all(&inner).unwrap();
        let file = inner.join("a.txt");
        let loose = sb.path("loose.txt");
        fs::write(&file, "tracked").unwrap();
        fs::write(&loose, "loose").unwrap();
        let place = |session: &str, path: &Path| (session.into(), path.display().to_string());
        let places = [place("one", &outer), place("two", &inner), place("three", &inner)];
        let opened = resolve(&file, &places).unwrap();
        assert_eq!(opened.session.as_deref(), Some("two"));
        assert!(matches!(opened.doc, Doc::File(loc) if loc.path == "a.txt"));
        assert_eq!(
            resolve(&loose, &places).unwrap().doc,
            Doc::Loose(os::canonical(&loose).unwrap().display().to_string())
        );
        assert!(resolve(&outer, &places).is_none());
        assert!(resolve(&inner.join("missing"), &places).is_none());
        assert!(resolve(Path::new("a.txt"), &places).is_none());
    }

    #[gpui::test]
    fn file_queries_use_the_serving_kernels_git_and_checkout(cx: &mut TestAppContext) {
        let host = cx.new_app();
        let sb = Sandbox::new();
        let work = sb.clone_pair("host");
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#;
        fs::create_dir(work.join("guide")).unwrap();
        let rev = sb.commit(&work, "guide/logo.svg", svg, "image");
        sb.commit(&work, "guide/a.txt", "before\n", "guide");
        fs::write(work.join("guide/a.txt"), "after\n").unwrap();
        fs::write(work.join(".gitignore"), ".cache/\n").unwrap();
        fs::create_dir(work.join(".cache")).unwrap();
        fs::write(work.join(".cache/ignored.txt"), "ignored").unwrap();
        let loose = sb.path("loose.svg");
        fs::write(&loose, svg).unwrap();
        let repo = work.display().to_string();
        let Sandbox { dir: _host_dir, state } = sb;
        host.update(|cx| crate::init(Arc::new(state), cx));
        let scope = host.read(|cx| Scope::loopback("home".into(), "workspace".into(), cx));

        let client = Sandbox::new();
        let checkout = client.clone_pair("client");
        client.state.env.write().unwrap().vars.extend([
            ("GIT_DIR".into(), checkout.join(".git").display().to_string()),
            ("GIT_WORK_TREE".into(), checkout.display().to_string()),
        ]);
        let Sandbox { dir: _client_dir, state } = client;
        cx.update(|cx| crate::init(Arc::new(state), cx));
        cx.executor().allow_parking();
        let task = cx.read(|cx| {
            let tree = scope.file_tree(cx, repo.clone(), Some(rev.clone()), None);
            let children = scope.file_tree(cx, repo.clone(), None, Some(".cache".into()));
            let file = |path: &str, rev, image| {
                scope.read_file(
                    cx,
                    FileSource::Repo {
                        repo: repo.clone(),
                        rev,
                        path: path.into(),
                    },
                    image,
                )
            };
            let text = file("guide/a.txt", None, false);
            let image = file("guide/logo.svg", Some(rev.clone()), true);
            let invalid = file("../loose.svg", None, true);
            let embed = scope.inline_image(cx, repo.clone(), None, "guide/logo.svg".into());
            let loose = scope.read_file(cx, FileSource::Loose(loose.display().to_string()), true);
            let patch = scope.file_patch(
                cx,
                DiffDoc {
                    repo: repo.clone(),
                    path: "guide/a.txt".into(),
                    orig_path: None,
                    left: Side::Head,
                    right: Side::Worktree,
                },
            );
            let compared = scope.compare_files(cx, repo.clone(), "main".into());
            cx.spawn(async move |_| {
                assert!(
                    tree.await
                        .unwrap()
                        .iter()
                        .any(|entry| entry.path == "guide/logo.svg")
                );
                let dir = children.await.unwrap();
                assert_eq!(dir.len(), 1);
                assert_eq!(dir[0].path, ".cache/ignored.txt");
                assert!(dir[0].ignored);
                assert!(matches!(
                    text.await.unwrap().data,
                    FileData::Content(Content::Text { text }) if text == "after\n"
                ));
                assert!(
                    matches!(image.await.unwrap().data, FileData::Image(bytes) if bytes == svg.as_bytes())
                );
                assert!(
                    matches!(loose.await.unwrap().data, FileData::Image(bytes) if bytes == svg.as_bytes())
                );
                assert!(matches!(
                    invalid.await.unwrap().data,
                    FileData::Content(Content::Missing)
                ));
                assert!(
                    embed.await
                        .unwrap()
                        .unwrap()
                        .starts_with("data:image/svg+xml;base64,")
                );
                assert!(
                    matches!(patch.await.unwrap(), FilePatch::Patch(patch) if patch.contains("-before\n+after"))
                );
                assert!(
                    compared
                        .await
                        .unwrap()
                        .1
                        .iter()
                        .any(|change| change.path == "guide/a.txt")
                );
            })
        });
        cx.foreground_executor().block_test(task);
    }
}
