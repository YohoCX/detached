use std::collections::HashSet;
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
            } => Some(Path::new(repo).join(path)),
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
    Image(Vec<u8>),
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
                let file = root.join(&path);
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
                let repo =
                    api::repo_root(&core, file).and_then(|p| p.into_os_string().into_string().ok());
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
    // Read before the comparison, so a file added or committed meanwhile is in one of the two.
    let mut changes = match cached {
        Some(changes) => changes,
        None => api::list_changes(core, repo, &Side::Head, &Side::Worktree)?,
    };
    changes.retain(|c| c.conflicted || c.index == '?');
    let new: HashSet<String> = changes.iter().map(|c| c.path.clone()).collect();
    let since = api::list_changes(core, repo, &from, &Side::Worktree)?;
    changes.extend(since.into_iter().filter(|c| !new.contains(&c.path)));
    changes.sort_by_cached_key(|c| (c.path.to_lowercase(), c.path.clone()));
    Ok(Reply::ComparedFiles(info, changes))
}

pub(super) fn resolve(file: &Path, places: &[(String, String)]) -> Option<OpenedFile> {
    let home = file.strip_prefix("~").ok().zip(os::home_dir());
    let file = home.map_or_else(|| file.to_owned(), |(rest, home)| home.join(rest));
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
mod tests {
    use std::fs;
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;
    use gpui::TestAppContext;

    use super::*;

    #[test]
    fn preview_candidates_keep_index_order_and_report_readme_availability() {
        let sb = Sandbox::new();
        let repo = sb.path("repo");
        let docs = repo.join("docs");
        fs::create_dir_all(&docs).unwrap();
        fs::write(
            docs.join("INDEX.md"),
            "- docs/b.md — src/b — read when editing B.\n- docs/a.md — src/a — read when editing A.\n",
        )
        .unwrap();
        fs::write(docs.join("a.md"), "# A\n").unwrap();
        fs::write(docs.join("b.md"), "# B\n").unwrap();
        fs::write(repo.join("README.md"), "# Home\n").unwrap();
        let Reply::PreviewDocs(preview) = preview_docs(repo.to_str().unwrap()).unwrap() else {
            panic!("Expected preview candidates");
        };
        assert_eq!(preview.paths, ["docs/b.md", "docs/a.md"]);
        assert!(preview.readme);
    }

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
        let places = [
            place("one", &outer),
            place("two", &inner),
            place("three", &inner),
        ];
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
    fn a_host_save_with_a_lost_reply_can_be_reconciled_and_retried(cx: &mut TestAppContext) {
        use futures::{StreamExt, channel::mpsc};
        use std::time::Duration;

        use crate::calls::{Pipe, Request, Response, serve_local};
        use crate::remote::{LinkState, Remote};
        use crate::workspace::Workspace;

        let mut host = cx.new_app();
        let sb = Sandbox::new();
        let repo = sb.clone_pair("host");
        sb.commit(&repo, "notes.txt", "base\n", "notes");
        let file = repo.join("notes.txt");
        let repo = repo.display().to_string();
        let (workspace, _) = api::add_folder_in(&sb.state, None, repo.clone()).unwrap();
        let Sandbox { dir: _host, state } = sb;
        host.update(|cx| crate::init(Arc::new(state), cx));
        crate::wait_until(&mut host, |cx| {
            Workspace::get(cx).id() == Some(workspace.as_str())
        });
        let _client = crate::boot(cx);
        let (tx, mut incoming) = mpsc::unbounded();
        let remote = cx.update(|cx| {
            Remote::connect(
                "home".into(),
                workspace,
                move || {
                    let (client, host) = Pipe::pair();
                    tx.unbounded_send(host).unwrap();
                    std::future::ready(Ok(client))
                },
                cx,
            )
        });
        let executor = cx.foreground_executor().clone();
        let pipe = executor.block_test(incoming.next()).unwrap();
        let feed = host.update(|cx| serve_local(cx, pipe));
        crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
        let scope = cx.read(|cx| remote.read(cx).scope().clone());
        let source = FileSource::Repo {
            repo,
            rev: None,
            path: "notes.txt".into(),
        };
        let attempt = |cx: &TestAppContext, text: &str, base: &str| {
            cx.read(|cx| {
                scope.save_file(
                    cx,
                    source.clone(),
                    text.into(),
                    Some(diff::text_version(base)),
                )
            })
        };
        let saved = attempt(cx, "edited", "base\n");
        let mut caller = executor.block_test(incoming.next()).unwrap();
        let (mut proxy, server) = Pipe::pair();
        let _write = host.update(|cx| serve_local(cx, server));
        executor.block_test(async {
            let request: Request = caller.recv().await.unwrap();
            proxy.send(&request).await.unwrap();
            let accepted: Response = proxy.recv().await.unwrap();
            assert!(matches!(accepted.reply, Reply::Accepted));
            caller.send(&accepted).await.unwrap();
            let written: Response = proxy.recv().await.unwrap();
            assert!(matches!(
                written.reply,
                Reply::FileSaved(diff::TextWrite::Saved(_))
            ));
        });
        drop(caller);
        drop(feed);
        assert!(matches!(executor.block_test(saved), WriteOutcome::Unknown));
        crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Reconnecting);
        let refused = attempt(cx, "offline", "edited\n");
        assert!(matches!(
            executor.block_test(refused),
            WriteOutcome::Refused(_)
        ));
        assert_eq!(fs::read_to_string(&file).unwrap(), "edited\n");

        cx.executor().advance_clock(Duration::from_secs(1));
        let pipe = executor.block_test(incoming.next()).unwrap();
        let _feed = host.update(|cx| serve_local(cx, pipe));
        crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
        let read = cx.read(|cx| scope.read_file(cx, source.clone(), false));
        let pipe = executor.block_test(incoming.next()).unwrap();
        let _read = host.update(|cx| serve_local(cx, pipe));
        assert!(matches!(
            executor.block_test(read).unwrap().data,
            FileData::Content(Content::Text { text, .. }) if text == "edited\n"
        ));

        fs::write(&file, "host changed\n").unwrap();
        let mut retry = |cx: &TestAppContext, base| {
            let saved = attempt(cx, "edited again", base);
            let pipe = executor.block_test(incoming.next()).unwrap();
            let _write = host.update(|cx| serve_local(cx, pipe));
            executor.block_test(saved)
        };
        assert!(matches!(
            retry(cx, "edited\n"),
            WriteOutcome::Confirmed(diff::TextWrite::Conflict(Some(text))) if text == "host changed\n"
        ));
        assert_eq!(fs::read_to_string(&file).unwrap(), "host changed\n");
        assert!(matches!(
            retry(cx, "host changed\n"),
            WriteOutcome::Confirmed(diff::TextWrite::Saved(text)) if text == "edited again\n"
        ));
        assert_eq!(fs::read_to_string(&file).unwrap(), "edited again\n");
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
        fs::write(work.join("guide/new.txt"), "new\n").unwrap();
        fs::create_dir(work.join(".cache")).unwrap();
        fs::write(work.join(".cache/ignored.txt"), "ignored").unwrap();
        let loose = sb.path("loose.svg");
        fs::write(&loose, svg).unwrap();
        let repo = work.display().to_string();
        let Sandbox {
            dir: _host_dir,
            state,
        } = sb;
        host.update(|cx| crate::init(Arc::new(state), cx));
        let scope = host.read(|cx| Scope::loopback("home".into(), "workspace".into(), cx));

        let client = Sandbox::new();
        let checkout = client.clone_pair("client");
        client.state.env.write().unwrap().vars.extend([
            (
                "GIT_DIR".into(),
                checkout.join(".git").display().to_string(),
            ),
            ("GIT_WORK_TREE".into(), checkout.display().to_string()),
        ]);
        let Sandbox {
            dir: _client_dir,
            state,
        } = client;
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
            let compared = scope.compare_files(cx, repo.clone(), "main".into(), None);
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
                    FileData::Content(Content::Text { text, .. }) if text == "after\n"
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
                let compared = compared.await.unwrap().1;
                let paths: Vec<_> = compared.iter().map(|c| c.path.as_str()).collect();
                assert_eq!(paths, [".gitignore", "guide/a.txt", "guide/new.txt"]);
            })
        });
        cx.foreground_executor().block_test(task);
    }

    #[gpui::test]
    fn repo_save_refuses_symlinks_and_keeps_the_target_untouched(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("repo");
        let outside = sb.path("outside.txt");
        fs::write(&outside, "original\n").unwrap();
        let link = repo.join("link.txt");
        detached_core::testutil::symlink_file(&outside, &link).unwrap();
        let Sandbox { dir: _dir, state } = sb;
        cx.update(|cx| crate::init(Arc::new(state), cx));
        cx.executor().allow_parking();

        let scope = ScopeId::local("ws".into());
        let task = cx.update(|cx| {
            save(
                FileSource::Repo {
                    repo: repo.display().to_string(),
                    rev: None,
                    path: "link.txt".into(),
                },
                "overwritten".into(),
                None,
                &scope,
                cx,
            )
        });
        let err = cx.foreground_executor().block_test(task).err().unwrap();
        assert!(err.to_string().contains("not a regular file"), "{err}");
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::read_to_string(&outside).unwrap(), "original\n");
    }

    #[gpui::test]
    fn compare_and_tree_reuse_cached_repo_status_without_git_status(cx: &mut TestAppContext) {
        use crate::repo::Repo;
        use crate::workspace::Workspace;

        let sb = Sandbox::new();
        let work = sb.clone_pair("repo");
        sb.commit(&work, "a.txt", "base\n", "base");
        sb.git(&work, &["checkout", "-qb", "topic"]);
        sb.commit(&work, "committed.txt", "c\n", "topic");
        fs::write(work.join("a.txt"), "edited\n").unwrap();
        fs::write(work.join("new.txt"), "new\n").unwrap();
        let repo = work.display().to_string();
        api::add_folder_in(&sb.state, None, repo.clone()).unwrap();
        let trace = sb.path("git.trace");
        sb.state
            .env
            .write()
            .unwrap()
            .vars
            .push(("GIT_TRACE".into(), trace.display().to_string()));
        let Sandbox { dir: _dir, state } = sb;
        cx.update(|cx| crate::init(Arc::new(state), cx));
        crate::wait_until(cx, |cx| {
            !invalidate::rescanning(cx)
                && !invalidate::status_loading(cx, &repo)
                && Repo::get(cx, &repo).and_then(Repo::status).is_some()
                && crate::blocking::idle(cx)
        });
        let read = || -> Vec<String> {
            fs::read_to_string(&trace)
                .unwrap_or_default()
                .lines()
                .filter_map(|l| l.split_once("built-in: ").map(|(_, c)| c.to_owned()))
                .collect()
        };
        let before = read().len();
        let (compared, tree) = cx.read(|cx| {
            let scope = Workspace::get(cx).scope();
            (
                scope.compare_files(cx, repo.clone(), "main".into(), None),
                scope.file_tree(cx, repo.clone(), None, None),
            )
        });
        cx.executor().allow_parking();
        let (_, changes) = cx.foreground_executor().block_test(compared).unwrap();
        let entries = cx.foreground_executor().block_test(tree).unwrap();
        let paths: Vec<_> = changes.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(paths, ["a.txt", "committed.txt", "new.txt"]);
        assert!(
            entries
                .iter()
                .any(|e| e.path == "a.txt" && e.change.is_some())
        );
        assert!(
            entries
                .iter()
                .any(|e| e.path == "new.txt" && e.change.as_ref().is_some_and(|c| c.index == '?'))
        );
        let ran = read().split_off(before);
        let statuses = ran.iter().filter(|c| c.starts_with("git status")).count();
        assert_eq!(statuses, 0, "ran git status:\n{}", ran.join("\n"));
    }
}
