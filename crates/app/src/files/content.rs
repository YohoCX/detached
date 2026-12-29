use std::path::{Path, PathBuf};
use std::sync::Arc;

use detached_core::drafts::Draft;
use detached_core::types::Content;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, Entity, Image, ImageFormat, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    RenderImage, StatefulInteractiveElement, Styled, StyledImage, div, img,
};

use kernel::blocking;
use kernel::calls::{FileData, FileSource, Scope};
use kernel::resource::{self, On, Policy, Resource};
use kit::theme::colors;
use kit::tokens::{radius, space};

#[derive(Clone)]
pub(super) enum Loaded {
    File(Content),
    Image(Arc<RenderImage>),
}

#[derive(Clone)]
pub(super) struct TabContent {
    pub content: Result<Loaded, String>,
    pub repo: Option<PathBuf>,
    pub draft: Option<Draft>,
}

impl TabContent {
    /// What was just written to the file.
    pub fn set_text(&mut self, text: &str) {
        self.content = Ok(Loaded::File(Content::Text {
            text: text.to_owned(),
            fixed: None,
        }));
        self.draft = None;
    }
}

pub(super) fn tab(
    cx: &mut App,
    scope: Scope,
    source: FileSource,
    editable: bool,
) -> Entity<Resource<TabContent>> {
    let key = format!("file.tab\0{source:?}\0{editable}");
    let draft_key = editable
        .then(|| source.draft_path().map(|path| scope.id().draft_key(path)))
        .flatten();
    let (path, on, fresh_for) = match &source {
        FileSource::Repo { repo, rev, path } => {
            (path, repo_inputs(repo, rev.as_deref(), path), None)
        }
        FileSource::Loose(path) => (
            path,
            vec![On::File(path.clone())],
            Some(std::time::Duration::ZERO),
        ),
    };
    let format = format(Path::new(path));
    resource::named_for_view(
        cx,
        scope,
        key,
        Policy {
            fresh_for,
            poll: None,
        },
        on,
        move |scope, cx| {
            let source = source.clone();
            let scope = scope.clone();
            let renderer = cx.svg_renderer();
            let draft_key = draft_key.clone();
            kernel::spawn_or(
                cx,
                || Err(kernel::app_closed()),
                async move |cx| {
                    let draft = match draft_key {
                        Some(key) => {
                            let load = cx.update(|cx| {
                                let dir = kernel::core(cx).data_dir.clone();
                                // After the writes of it that are on their way.
                                blocking::save(cx, move || key.load(&dir))
                            });
                            load.await
                        }
                        None => None,
                    };
                    let read = cx.update(|cx| {
                        scope.read_file(cx, source, format.is_some() && draft.is_none())
                    });
                    let (data, repo) = match read.await {
                        Ok(read) => (read.data, read.repo),
                        Err(error) if draft.is_some() => {
                            return Ok(TabContent {
                                content: Err(error.to_string()),
                                repo: None,
                                draft,
                            });
                        }
                        Err(error) => return Err(error),
                    };
                    let content = match (data, format) {
                        (FileData::Content(file), _) => Ok(Loaded::File(file)),
                        (FileData::Image(bytes), Some(format)) => {
                            cx.update(|cx| {
                                blocking::run(cx, move || {
                                    Image::from_bytes(format, bytes)
                                        .to_image_data(renderer)
                                        .map(Loaded::Image)
                                        .map_err(|_| "Could not decode image".into())
                                })
                            })
                            .await
                        }
                        (FileData::Image(_), None) => Err("Could not decode image".into()),
                    };
                    Ok(TabContent {
                        content,
                        repo,
                        draft,
                    })
                },
            )
        },
    )
}

pub(super) fn repo_inputs(repo: &str, rev: Option<&str>, path: &str) -> Vec<On> {
    if rev.is_some() {
        vec![On::Refs(repo.into()), On::Head(repo.into())]
    } else {
        vec![On::Head(repo.into()), file_input(repo, path)]
    }
}

pub(super) fn file_input(root: &str, path: &str) -> On {
    On::File(detached_core::any_path::join(root, path))
}

pub(super) fn tab_value(resource: &Resource<TabContent>, scope: &Scope) -> Option<TabContent> {
    if resource.loading() {
        return None;
    }
    if let Some(error) = &resource.error
        && (scope.is_connected() || resource.value.is_none())
    {
        return Some(TabContent {
            content: Err(error.clone()),
            repo: None,
            draft: None,
        });
    }
    resource.value.clone()
}

pub(crate) fn format(path: &Path) -> Option<ImageFormat> {
    let name = path
        .to_str()
        .map(detached_core::any_path::base_name)
        .map(Path::new)
        .unwrap_or(path);
    Some(
        match name.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "png" => ImageFormat::Png,
            "jpg" | "jpeg" => ImageFormat::Jpeg,
            "webp" => ImageFormat::Webp,
            "gif" => ImageFormat::Gif,
            "svg" => ImageFormat::Svg,
            "bmp" => ImageFormat::Bmp,
            "tif" | "tiff" => ImageFormat::Tiff,
            "ico" => ImageFormat::Ico,
            "pbm" | "ppm" | "pgm" | "pam" => ImageFormat::Pnm,
            _ => return None,
        },
    )
}

pub(super) fn image(data: &Arc<RenderImage>, label: &str, cx: &App) -> impl IntoElement {
    div()
        .id("file.image")
        .test_support()
        .role(gpui_kit::Role::Image)
        .aria_label(label.to_string())
        .size_full()
        .p(space::LG)
        .rounded(radius::CARD)
        .bg(colors(cx).code)
        .child(
            img(data.clone())
                .id("image")
                .size_full()
                .object_fit(ObjectFit::ScaleDown),
        )
}

/// What a side is when it is not text to show.
pub(super) fn describe(c: &Content) -> String {
    match c {
        Content::Binary => "Binary file".into(),
        Content::TooLarge { size } => {
            format!("File too large to show ({})", kit::fmt::human_bytes(*size))
        }
        Content::Missing => "No file here".into(),
        Content::Folder => "Folder".into(),
        Content::Submodule { commit } => {
            format!("Submodule at {}", kit::fmt::short_sha(commit, 10))
        }
        Content::Text { fixed: Some(_), .. } => "Not UTF-8".into(),
        _ => "Text".into(),
    }
}

/// Error banner shown over kept text when the file on disk failed to load or stopped being text.
pub(super) fn load_error(content: &Result<Loaded, String>, kept: bool) -> Option<String> {
    match content {
        Err(e) => Some(e.clone()),
        Ok(Loaded::Image(_)) if kept => Some("The file on disk is now an image.".into()),
        Ok(Loaded::File(c))
            if kept
                && !matches!(
                    c,
                    Content::Text { .. } | Content::Conflicted { .. } | Content::Missing
                ) =>
        {
            Some(describe(c))
        }
        _ => None,
    }
}

pub(super) fn wraps_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".md", ".markdown", ".mdx", ".txt"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_is_not_text() {
        assert_eq!(describe(&Content::Binary), "Binary file");
        let large = Content::TooLarge {
            size: 6 * 1048576 + 104858,
        };
        assert_eq!(describe(&large), "File too large to show (6.1 MB)");
        assert_eq!(describe(&Content::Missing), "No file here");
        assert_eq!(describe(&Content::Folder), "Folder");
        let sub = Content::Submodule {
            commit: "0123456789abcdef".into(),
        };
        assert_eq!(describe(&sub), "Submodule at 0123456789");
    }

    #[test]
    fn words_wrap_and_code_does_not() {
        for (path, wraps) in [
            ("notes.txt", true),
            ("docs/GUIDE.MD", true),
            ("a.markdown", true),
            ("wide.rs", false),
            ("md", false),
        ] {
            assert_eq!(wraps_path(path), wraps, "{path}");
        }
    }

    #[test]
    fn file_input_keeps_the_roots_path_syntax() {
        for (root, want) in [
            ("/repo", "/repo/src/a.rs"),
            (r"C:\repo", r"C:\repo\src\a.rs"),
            (r"\\host\share\repo", r"\\host\share\repo\src\a.rs"),
        ] {
            let On::File(got) = file_input(root, "src/a.rs") else {
                panic!("expected On::File for {root}");
            };
            assert_eq!(got, want, "{root}");
        }
    }
}
