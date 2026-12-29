//! Quick Look over the window, on Space: a commit, a changed file, what was attached to a chat.

mod sections;

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use detached_core::types::{Content, Side};
use gpui_kit::{
    App, AppContext, Context, Entity, FocusHandle, Image, InteractiveElement, IntoElement,
    KeyBinding, ParentElement, Render, Styled, Task, Window, div,
};
use kernel::blocking;
use kernel::calls::{CommitComparison, CommitView, FileData, FileSource, Scope};
use kernel::doc::{DiffDoc, Doc, Location};
use kernel::workspace::Workspace;
use kit::basis::{Icon, row, tiny};
use kit::code::EditorState;
use kit::controls::{Button, button, icon_button};
use kit::highlight::Language;
use kit::markdown::{Markdown, data_image, is_markdown};
use kit::patterns::sheet;
use kit::tokens::space;

use crate::dock;
use crate::files::{DiffOptions, DiffView, Links, image_format, markdown_options_in};
use crate::util::{self, Status};
use crate::window;

const LOOK: &str = "ql.peek";
const CONTEXT: &str = "QuickLook";

gpui_kit::actions!(quick_look, [Before, After, OpenTab, Close]);

pub(crate) fn register(cx: &mut App) {
    let on = Some("QuickLook && !Input");
    let before = ["left", "k", "ctrl-p"].map(|key| KeyBinding::new(key, Before, on));
    let after = ["right", "j", "ctrl-n"].map(|key| KeyBinding::new(key, After, on));
    cx.bind_keys(before.into_iter().chain(after));
    cx.bind_keys([
        KeyBinding::new("enter", OpenTab, on),
        KeyBinding::new("space", Close, on),
    ]);
    window::register_quick_look_files(cx, open_files);
}

fn open_files(repo: String, paths: Vec<String>, index: usize, window: &mut Window, cx: &mut App) {
    let repo_name = Workspace::get(cx).name_of(&repo).to_owned();
    let items = paths
        .into_iter()
        .map(|path| QuickLookItem::File {
            repo: repo.clone(),
            repo_name: repo_name.clone(),
            path,
        })
        .collect();
    open(items, index, None, window, cx);
}

#[derive(Clone, Debug)]
pub(crate) enum QuickLookItem {
    Diff {
        doc: DiffDoc,
        repo_name: String,
        status: Option<Status>,
    },
    File {
        repo: String,
        repo_name: String,
        path: String,
    },
    Commit {
        repo: String,
        repo_name: String,
        sha: String,
        subject: String,
    },
    /// A file outside the repos, under `name`.
    Loose { name: String, path: String },
}

impl QuickLookItem {
    fn display_path(&self) -> String {
        match self {
            Self::Diff { doc, repo_name, .. } => format!("{repo_name} / {}", doc.path),
            Self::File {
                repo_name, path, ..
            } => format!("{repo_name} / {path}"),
            Self::Commit { subject, .. } => subject.clone(),
            Self::Loose { name, .. } => name.clone(),
        }
    }

    fn status(&self) -> Option<Status> {
        match self {
            Self::Diff { status, .. } => *status,
            Self::File { .. } | Self::Commit { .. } | Self::Loose { .. } => None,
        }
    }

    fn doc(&self) -> Option<Doc> {
        match self {
            Self::Diff { doc, .. } => Some(Doc::Diff(doc.clone())),
            Self::File { repo, path, .. } => Some(Doc::File(Location {
                repo: repo.clone(),
                rev: None,
                path: path.clone(),
                line: None,
                doc: None,
            })),
            Self::Commit { repo, .. } => Some(Doc::Log { repo: repo.clone() }),
            Self::Loose { path, .. } => Some(Doc::Loose(path.clone())),
        }
    }
}

enum Loaded {
    Loading,
    Diff(Entity<DiffView>),
    Code {
        lang: &'static str,
        bytes: usize,
        state: Entity<EditorState>,
    },
    Markdown {
        bytes: usize,
        view: Entity<Markdown>,
    },
    Image {
        ext: String,
        image: Arc<Image>,
    },
    Commit(Box<CommitView>),
    Placeholder(String),
}

enum RawLoaded {
    Code { lang: &'static str, text: String },
    Markdown { links: Links, text: String },
    Image { ext: String, image: Arc<Image> },
    Commit(Box<CommitView>),
    Placeholder(String),
}

pub(crate) type OnSelect = Rc<dyn Fn(&QuickLookItem, &mut Window, &mut App)>;

pub(crate) struct QuickLook {
    scope: Scope,
    items: Vec<QuickLookItem>,
    index: usize,
    loaded: Loaded,
    full_file: bool,
    commit_diff: Option<(usize, Entity<DiffView>)>,
    on_select: Option<OnSelect>,
    focus: FocusHandle,
    _load: Task<()>,
}

impl QuickLook {
    fn new(
        items: Vec<QuickLookItem>,
        index: usize,
        on_select: Option<OnSelect>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let idx = index.min(items.len().saturating_sub(1));
        let mut this = Self {
            scope: Workspace::get(cx).scope().clone(),
            items,
            index: idx,
            loaded: Loaded::Loading,
            full_file: false,
            commit_diff: None,
            on_select,
            focus: cx.focus_handle(),
            _load: Task::ready(()),
        };
        this.load_current(window, cx);
        this
    }

    fn current(&self) -> Option<&QuickLookItem> {
        self.items.get(self.index)
    }

    fn step(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.items.len() <= 1 {
            return;
        }
        let len = self.items.len() as isize;
        self.index = ((self.index as isize + delta) % len + len) as usize % self.items.len();
        self.full_file = false;
        if let (Some(cb), Some(item)) = (self.on_select.clone(), self.current()) {
            cb(item, window, cx);
        }
        self.load_current(window, cx);
        cx.notify();
    }

    fn open_in_tab(&self, window: &mut Window, cx: &mut App) {
        if Workspace::get(cx).scope().id() != self.scope.id() {
            return;
        }
        let Some(item) = self.current() else { return };
        window::sink(window, cx);
        match item {
            QuickLookItem::Commit { repo, sha, .. } => {
                crate::history::open_commit(repo, sha, window, cx);
            }
            _ => {
                if let Some(doc) = item.doc() {
                    dock::open_doc(doc, true, window, cx);
                }
            }
        }
    }

    fn load_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.current().cloned() else {
            self.loaded = Loaded::Placeholder("Nothing selected.".into());
            return;
        };
        self.loaded = Loaded::Loading;
        self.commit_diff = None;
        let job = match item {
            QuickLookItem::Commit { repo, sha, .. } => {
                let preview =
                    self.scope
                        .commit_details(cx, repo, vec![sha], CommitComparison::Range);
                cx.spawn(async move |_, _| match preview.await {
                    Ok(preview) => RawLoaded::Commit(preview),
                    Err(error) => RawLoaded::Placeholder(error.to_string()),
                })
            }
            QuickLookItem::Loose { path, .. } => {
                load_file(&self.scope, cx, FileSource::Loose(path))
            }
            QuickLookItem::File { repo, path, .. } => load_file(
                &self.scope,
                cx,
                FileSource::Repo {
                    repo,
                    rev: None,
                    path,
                },
            ),
            QuickLookItem::Diff { doc, .. } if !self.full_file => {
                let view = cx.new(|cx| {
                    DiffView::in_scope(
                        self.scope.clone(),
                        doc,
                        DiffOptions {
                            side_by_side: Some(false),
                            ..DiffOptions::default()
                        },
                        cx,
                    )
                });
                self.loaded = Loaded::Diff(view);
                self._load = Task::ready(());
                return;
            }
            QuickLookItem::Diff { doc, .. } => {
                let rev = match &doc.right {
                    Side::Worktree | Side::Index => None,
                    Side::Head => Some("HEAD".into()),
                    Side::Rev { rev } => Some(rev.clone()),
                };
                load_file(
                    &self.scope,
                    cx,
                    FileSource::Repo {
                        repo: doc.repo.clone(),
                        rev,
                        path: doc.path.clone(),
                    },
                )
            }
        };
        self._load = cx.spawn_in(window, async move |this, cx| {
            let raw = job.await;
            this.update_in(cx, |ql, window, cx| {
                ql.loaded = match raw {
                    RawLoaded::Code { lang, text } => {
                        let bytes = text.len();
                        let state = cx.new(|cx| {
                            let mut state = EditorState::new(window, cx);
                            state.set_highlighter(lang, cx);
                            state.set_value(text, window, cx);
                            state
                        });
                        Loaded::Code { lang, bytes, state }
                    }
                    RawLoaded::Markdown { links, text } => {
                        let bytes = text.len();
                        let scope = ql.scope.clone();
                        let opts = markdown_options_in(scope, links, false);
                        let view = cx.new(|cx| Markdown::new(text, opts, cx));
                        Loaded::Markdown { bytes, view }
                    }
                    RawLoaded::Image { ext, image } => Loaded::Image { ext, image },
                    RawLoaded::Commit(preview) => Loaded::Commit(preview),
                    RawLoaded::Placeholder(msg) => Loaded::Placeholder(msg),
                };
                ql.select_commit_file(0, cx);
                cx.notify();
            })
            .ok();
        });
    }

    fn select_commit_file(&mut self, index: usize, cx: &mut Context<Self>) {
        let Loaded::Commit(preview) = &self.loaded else {
            return;
        };
        let Some(file) = preview.files.get(index) else {
            return;
        };
        let Some(doc) = self.commit_doc(file, preview) else {
            return;
        };
        let view = match self.commit_diff.take() {
            Some((_, view)) => {
                view.update(cx, |v, cx| v.show(doc, cx));
                view
            }
            None => cx.new(|cx| {
                DiffView::in_scope(
                    self.scope.clone(),
                    doc,
                    DiffOptions {
                        side_by_side: Some(false),
                        ..DiffOptions::default()
                    },
                    cx,
                )
            }),
        };
        self.commit_diff = Some((index, view));
        cx.notify();
    }

    fn meta(&self) -> String {
        match &self.loaded {
            Loaded::Loading => "Loading…".into(),
            Loaded::Diff(_) => "Diff".into(),
            Loaded::Code { lang, bytes, .. } => {
                format!("{lang} · {}", kit::fmt::human_bytes(*bytes as u64))
            }
            Loaded::Markdown { bytes, .. } => {
                format!("Markdown · {}", kit::fmt::human_bytes(*bytes as u64))
            }
            Loaded::Image { ext, .. } => format!("Image · {}", ext.to_ascii_uppercase()),
            Loaded::Commit(preview) => {
                let sha = kit::fmt::short_sha(&preview.commit.sha, 7);
                match self.current() {
                    Some(QuickLookItem::Commit { repo_name, .. }) => format!("{repo_name} · {sha}"),
                    _ => sha.into(),
                }
            }
            Loaded::Placeholder(_) => String::new(),
        }
    }

    /// What it is, and the way to the ones beside it.
    fn beside(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let total = self.items.len();
        let status = self.current().and_then(QuickLookItem::status);
        let step = |id: &'static str, icon, name: &'static str, by| {
            icon_button(id, icon, name)
                .on_click(cx.listener(move |this, _, window, cx| this.step(by, window, cx)))
        };
        let steps = (total > 1).then(|| {
            row()
                .gap(space::XS)
                .child(tiny(format!("{} / {total}", self.index + 1)).dim())
                .child(step("ql.prev", Icon::Up, "Previous", -1))
                .child(step("ql.next", Icon::Next, "Next", 1))
        });
        row()
            .children(status.map(|s| tiny(util::word(s)).tone(util::tone(s))))
            .child(tiny(self.meta()).faint())
            .children(steps)
    }

    /// Between a changed file's diff and the whole of it.
    fn whole_or_diff(&self, cx: &Context<Self>) -> Option<Button> {
        let Some(QuickLookItem::Diff { status, .. }) = self.current() else {
            return None;
        };
        let label = if self.full_file {
            "Show diff"
        } else {
            "Full file"
        };
        (*status != Some(Status::Deleted)).then(|| {
            button("ql.toggleMode", label)
                .quiet()
                .on_click(cx.listener(|this, _, window, cx| {
                    this.full_file = !this.full_file;
                    this.load_current(window, cx);
                    cx.notify();
                }))
        })
    }
}

impl Render for QuickLook {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.current().map(QuickLookItem::display_path);
        let name = name.unwrap_or_default();
        let body = div()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Before, window, cx| this.step(-1, window, cx)))
            .on_action(cx.listener(|this, _: &After, window, cx| this.step(1, window, cx)))
            .on_action(cx.listener(|this, _: &OpenTab, window, cx| this.open_in_tab(window, cx)))
            .on_action(|_: &Close, window, cx| window::sink(window, cx))
            .flex()
            .flex_col()
            .size_full()
            .child(self.body(&name, cx));
        let open = button("ql.openTab", "Open in a tab")
            .main()
            .on_click(cx.listener(|this, _, window, cx| this.open_in_tab(window, cx)));
        let face = sheet(LOOK, name, |window, cx| window::sink(window, cx))
            .whole()
            .first(&self.focus)
            .beside(self.beside(cx))
            .child(body);
        let face = self
            .whole_or_diff(cx)
            .into_iter()
            .fold(face, |f, b| f.act(b));
        face.act(open)
    }
}

pub(crate) fn open(
    items: Vec<QuickLookItem>,
    index: usize,
    on_select: Option<OnSelect>,
    window: &mut Window,
    cx: &mut App,
) {
    if items.is_empty() {
        return;
    }
    let view = cx.new(|cx| QuickLook::new(items, index, on_select, window, cx));
    window::float(LOOK, view, window, cx);
}

fn load_file(scope: &Scope, cx: &App, source: FileSource) -> Task<RawLoaded> {
    let scope = scope.clone();
    kernel::spawn_or(
        cx,
        || RawLoaded::Placeholder(String::new()),
        async move |cx| read_file(scope, source, cx).await,
    )
}

async fn read_file(scope: Scope, source: FileSource, cx: &mut gpui_kit::AsyncApp) -> RawLoaded {
    let (path, links, image) = match &source {
        FileSource::Repo { repo, rev, path } => (
            path.clone(),
            Links::Repo {
                repo: repo.clone(),
                rev: rev.clone(),
                path: path.clone(),
            },
            image_ext(path).map(|_| {
                let (repo, rev, path) = (repo.clone(), rev.clone(), path.clone());
                cx.update(|cx| scope.inline_image(cx, repo, rev, path))
            }),
        ),
        FileSource::Loose(path) => (path.clone(), Links::Loose { path: path.into() }, None),
    };
    let loose_image = image.is_none() && image_ext(&path).is_some();
    let url = match image {
        Some(image) => image.await.ok().flatten(),
        None => None,
    };
    if let Some(url) = url {
        let decoded = cx.update(|cx| blocking::run(cx, move || data_image(&url)));
        if let Some(image) = decoded.await {
            return RawLoaded::Image {
                ext: image_ext(&path).unwrap_or_default().into(),
                image,
            };
        }
    }
    let read = cx.update(|cx| scope.read_file(cx, source, loose_image));
    let data = match read.await {
        Ok(file) => file.data,
        Err(e) => return RawLoaded::Placeholder(e.to_string()),
    };
    match data {
        FileData::Image(bytes) => match image_format(Path::new(&path)) {
            Some(format) => RawLoaded::Image {
                ext: image_ext(&path).unwrap_or_default().into(),
                image: Arc::new(Image::from_bytes(format, bytes)),
            },
            None => RawLoaded::Placeholder("Binary file — cannot preview.".into()),
        },
        FileData::Content(Content::Text { text, .. }) if is_markdown(&path) => {
            RawLoaded::Markdown { links, text }
        }
        FileData::Content(Content::Text { text, .. } | Content::Conflicted { text, .. }) => {
            RawLoaded::Code {
                lang: Language::of_path(&path).name,
                text,
            }
        }
        FileData::Content(Content::Binary) => {
            RawLoaded::Placeholder("Binary file — cannot preview.".into())
        }
        FileData::Content(Content::TooLarge { size }) => RawLoaded::Placeholder(format!(
            "File too large to preview ({}).",
            kit::fmt::human_bytes(size)
        )),
        FileData::Content(Content::Missing) => {
            RawLoaded::Placeholder("File is no longer present.".into())
        }
        FileData::Content(Content::Folder) => {
            RawLoaded::Placeholder("Folder — cannot preview.".into())
        }
        FileData::Content(Content::Submodule { commit }) => {
            RawLoaded::Placeholder(format!("Submodule at {}", kit::fmt::short_sha(&commit, 7)))
        }
    }
}

fn image_ext(path: &str) -> Option<&str> {
    let ext = path.rsplit_once('.')?.1;
    match ext.to_ascii_lowercase().as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "svg" | "ico" | "bmp" => Some(ext),
        _ => None,
    }
}
