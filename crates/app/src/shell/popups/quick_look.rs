//! Quick Look: floating in-window peek (no scrim) on Space for files, commits and diff rows.
//! Renders syntax-highlighted code, Markdown, images, or commit details; ←/→ siblings, ↵ opens tab.

use std::rc::Rc;
use std::sync::Arc;

use detached_core::api;
use detached_core::git::patch::FilePatch;
use detached_core::types::{CommitDetails, Content, FileChange, Side};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, Image, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, Role, StatefulInteractiveElement, Styled,
    Task, Window, div, img, prelude::FluentBuilder, relative,
};
use kernel::blocking;
use kernel::doc::{DiffDoc, Doc, Location};

use super::mission_peek::kbd_on_primary;
use crate::dock;
use crate::files::{Links, Markdown, data_image, is_markdown, language_for};
use crate::shell::rails::section_label;
use crate::ui::key_hints::HintClick;
use crate::ui::overlay::{Kind, Layer};
use crate::ui::theme::{mono, segment};
use crate::ui::{self, radius, space, text, theme};
use crate::util::{self, Status, status_of};

pub(crate) const ID: &str = "popup.quickLook";

const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

#[derive(Clone, Debug)]
pub(crate) enum QuickLookItem {
    File {
        repo: String,
        repo_name: String,
        rev: Option<String>,
        path: String,
        status: Option<Status>,
    },
    Diff {
        doc: DiffDoc,
        repo_name: String,
        status: Option<Status>,
    },
    Commit {
        repo: String,
        repo_name: String,
        sha: String,
        subject: String,
    },
}

impl QuickLookItem {
    fn display_path(&self) -> String {
        match self {
            Self::File {
                repo_name, path, ..
            } => format!("{repo_name} / {path}"),
            Self::Diff { doc, repo_name, .. } => format!("{repo_name} / {}", doc.path),
            Self::Commit {
                repo_name,
                sha,
                subject,
                ..
            } => format!("{repo_name} · {} — {subject}", short_sha(sha)),
        }
    }

    fn status(&self) -> Option<Status> {
        match self {
            Self::File { status, .. } | Self::Diff { status, .. } => *status,
            Self::Commit { .. } => None,
        }
    }

    fn doc(&self) -> Doc {
        match self {
            Self::File {
                repo, rev, path, ..
            } => Doc::File(Location {
                repo: repo.clone(),
                rev: rev.clone(),
                path: path.clone(),
                line: None,
                doc: None,
            }),
            Self::Diff { doc, .. } => Doc::Diff(doc.clone()),
            Self::Commit { repo, .. } => Doc::Log { repo: repo.clone() },
        }
    }
}

enum Loaded {
    Loading,
    Code {
        lang: &'static str,
        bytes: usize,
        editor: Entity<EditorState>,
    },
    Markdown {
        bytes: usize,
        view: Entity<Markdown>,
    },
    Image {
        ext: String,
        image: Arc<Image>,
    },
    Commit {
        details: CommitDetails,
        files: Vec<FileChange>,
        patch: Option<String>,
    },
    Placeholder(String),
}

enum RawLoaded {
    Code {
        lang: &'static str,
        text: String,
    },
    Markdown {
        links: Links,
        text: String,
    },
    Image {
        ext: String,
        image: Arc<Image>,
    },
    Commit {
        details: CommitDetails,
        files: Vec<FileChange>,
        patch: Option<String>,
    },
    Placeholder(String),
}

pub(crate) type OnSelect = Rc<dyn Fn(usize, &mut Window, &mut App)>;

pub(crate) struct QuickLook {
    items: Vec<QuickLookItem>,
    index: usize,
    loaded: Loaded,
    on_select: Option<OnSelect>,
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
            items,
            index: idx,
            loaded: Loaded::Loading,
            on_select,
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
        if let Some(cb) = self.on_select.clone() {
            cb(self.index, window, cx);
        }
        self.load_current(window, cx);
        cx.notify();
    }

    fn open_in_tab(&self, window: &mut Window, cx: &mut App) {
        let Some(item) = self.current() else { return };
        let doc = item.doc();
        crate::shell::close_overlay(window, cx);
        crate::shell::enter_session(window, cx);
        dock::open_doc(doc, true, window, cx);
    }

    fn handle_key(
        &mut self,
        e: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = &e.keystroke.modifiers;
        if m.control || m.alt || m.platform {
            return false;
        }
        match e.keystroke.key.as_str() {
            "left" => {
                self.step(-1, window, cx);
                true
            }
            "right" => {
                self.step(1, window, cx);
                true
            }
            "enter" => {
                self.open_in_tab(window, cx);
                true
            }
            _ => false,
        }
    }

    fn load_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.current().cloned() else {
            self.loaded = Loaded::Placeholder("Nothing selected.".into());
            return;
        };
        self.loaded = Loaded::Loading;
        let core = kernel::core(cx).clone();
        let job = blocking::run(cx, move || load_raw(&core, item));
        self._load = cx.spawn_in(window, async move |this, cx| {
            let raw = job.await;
            this.update_in(cx, |ql, window, cx| {
                ql.loaded = match raw {
                    RawLoaded::Code { lang, text } => {
                        let bytes = text.len();
                        let editor = cx.new(|cx| {
                            let mut e = EditorState::new(window, cx);
                            e.set_highlighter(lang, cx);
                            e.set_value(text, window, cx);
                            e
                        });
                        Loaded::Code {
                            lang,
                            bytes,
                            editor,
                        }
                    }
                    RawLoaded::Markdown { links, text } => {
                        let bytes = text.len();
                        let view = cx.new(|cx| Markdown::new(text, links, false, cx));
                        Loaded::Markdown { bytes, view }
                    }
                    RawLoaded::Image { ext, image } => Loaded::Image { ext, image },
                    RawLoaded::Commit {
                        details,
                        files,
                        patch,
                    } => Loaded::Commit {
                        details,
                        files,
                        patch,
                    },
                    RawLoaded::Placeholder(msg) => Loaded::Placeholder(msg),
                };
                cx.notify();
            })
            .ok();
        });
    }

    fn meta(&self) -> String {
        match &self.loaded {
            Loaded::Loading => "Loading…".into(),
            Loaded::Code { lang, bytes, .. } => format!("{lang} · {}", human_bytes(*bytes)),
            Loaded::Markdown { bytes, .. } => {
                format!("Markdown · rendered · {}", human_bytes(*bytes))
            }
            Loaded::Image { ext, .. } => format!("Image · {}", ext.to_ascii_uppercase()),
            Loaded::Commit { files, .. } => {
                let s = if files.len() == 1 { "" } else { "s" };
                format!("Commit · {} file{s}", files.len())
            }
            Loaded::Placeholder(_) => String::new(),
        }
    }

    fn render_header(&self, me: Entity<Self>, cx: &App) -> AnyElement {
        let t = theme(cx);
        let Some(item) = self.current() else {
            return div()
                .text_size(text::TITLE)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.fg)
                .child("Quick Look")
                .into_any_element();
        };
        let path = item.display_path();
        let meta = self.meta();
        let total = self.items.len();
        let pos = format!("{} / {total}", self.index + 1);
        let leading = match item {
            QuickLookItem::Commit { sha, .. } => Some(
                div()
                    .flex_none()
                    .px(space::SM)
                    .py(space::XXS)
                    .rounded(radius::BADGE)
                    .bg(t.card)
                    .font_family(mono(cx))
                    .text_size(text::LABEL)
                    .text_color(t.muted)
                    .child(short_sha(sha).to_string())
                    .into_any_element(),
            ),
            _ => item
                .status()
                .map(|st| ui::status(st, cx).into_any_element()),
        };
        let prev_me = me.clone();
        let next_me = me;
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(space::MD)
                    .children(leading)
                    .child(
                        div()
                            .id("ql.path")
                            .test_support()
                            .aria_label(path.clone())
                            .min_w_0()
                            .truncate()
                            .font_family(mono(cx))
                            .text_size(text::SMALL)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(path),
                    )
                    .when(!meta.is_empty(), |h| {
                        h.child(
                            div()
                                .id("ql.meta")
                                .test_support()
                                .aria_label(meta.clone())
                                .flex_none()
                                .font_family(mono(cx))
                                .text_size(text::LABEL)
                                .text_color(t.muted)
                                .child(meta),
                        )
                    }),
            )
            .when(total > 1, |h| {
                h.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(space::XS)
                        .child(
                            div()
                                .id("ql.pos")
                                .test_support()
                                .aria_label(pos.clone())
                                .font_family(mono(cx))
                                .text_size(text::LABEL)
                                .text_color(t.muted)
                                .child(pos),
                        )
                        .child(
                            ui::quiet_button("ql.prev", "←", cx)
                                .test_support()
                                .role(Role::Button)
                                .aria_label("Previous sibling")
                                .h(segment::HEIGHT)
                                .on_hint_click(move |_, w, cx| {
                                    prev_me.update(cx, |v, cx| v.step(-1, w, cx));
                                }),
                        )
                        .child(
                            ui::quiet_button("ql.next", "→", cx)
                                .test_support()
                                .role(Role::Button)
                                .aria_label("Next sibling")
                                .h(segment::HEIGHT)
                                .on_hint_click(move |_, w, cx| {
                                    next_me.update(cx, |v, cx| v.step(1, w, cx));
                                }),
                        ),
                )
            })
            .into_any_element()
    }
}

impl Render for QuickLook {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let path_label = self
            .current()
            .map(QuickLookItem::display_path)
            .unwrap_or_default();
        let body: AnyElement = match &self.loaded {
            Loaded::Loading => ui::loading(cx)
                .id("ql.loading")
                .test_support()
                .into_any_element(),
            Loaded::Code { lang, editor, .. } => div()
                .id("ql.code")
                .test_support()
                .aria_label(format!("{lang} · {path_label}"))
                .flex_1()
                .min_h_0()
                .size_full()
                .bg(t.code)
                .child(Editor::new(editor).readonly(true).bordered(false).h_full())
                .into_any_element(),
            Loaded::Markdown { view, .. } => div()
                .id("ql.markdown")
                .test_support()
                .aria_label(path_label.clone())
                .flex_1()
                .min_h_0()
                .size_full()
                .bg(t.panel_bg)
                .child(view.clone())
                .into_any_element(),
            Loaded::Image { ext, image } => div()
                .id("ql.image")
                .test_support()
                .aria_label(format!("{ext} · {path_label}"))
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .size_full()
                .items_center()
                .justify_center()
                .gap(space::MD)
                .p(space::XXL)
                .bg(t.code)
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .items_center()
                        .justify_center()
                        .child(img(image.clone()).max_w(relative(1.)).max_h(relative(1.))),
                )
                .child(
                    div()
                        .font_family(mono(cx))
                        .text_size(text::LABEL)
                        .text_color(t.muted)
                        .child(path_label.clone()),
                )
                .into_any_element(),
            Loaded::Commit {
                details,
                files,
                patch,
            } => {
                let first_line = details
                    .message
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_string();
                let when = util::when(details.author_time);
                let repo = match self.current() {
                    Some(QuickLookItem::Commit { repo, .. }) => repo.clone(),
                    _ => String::new(),
                };
                let sha = details.sha.clone();
                let parent = details
                    .parents
                    .first()
                    .cloned()
                    .unwrap_or_else(|| EMPTY_TREE.into());
                div()
                    .id("ql.commit")
                    .test_support()
                    .aria_label(format!("{} {first_line}", short_sha(&details.sha)))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(space::XL)
                    .gap(space::LG)
                    .child(
                        ui::card(div(), cx)
                            .flex()
                            .flex_col()
                            .gap(space::SM)
                            .p(space::LG)
                            .child(
                                div()
                                    .text_size(text::TITLE)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(details.message.trim().to_string()),
                            )
                            .child(
                                div()
                                    .font_family(mono(cx))
                                    .text_size(text::LABEL)
                                    .text_color(t.muted)
                                    .child(format!(
                                        "{} · {} <{}> · {when}",
                                        short_sha(&details.sha),
                                        details.author,
                                        details.author_email
                                    )),
                            ),
                    )
                    .child(
                        ui::card(div(), cx)
                            .flex()
                            .flex_col()
                            .gap(space::SM)
                            .p(space::LG)
                            .child(section_label(
                                format!("Changed files · {}", files.len()),
                                cx,
                            ))
                            .children(files.iter().take(12).enumerate().map(|(i, f)| {
                                let doc = DiffDoc {
                                    repo: repo.clone(),
                                    path: f.path.clone(),
                                    orig_path: f.orig_path.clone(),
                                    left: Side::Rev {
                                        rev: parent.clone(),
                                    },
                                    right: Side::Rev { rev: sha.clone() },
                                };
                                ui::pressable(("ql.commit.file", i))
                                    .test_support()
                                    .gap(space::MD)
                                    .px(space::MD)
                                    .py(space::XS)
                                    .rounded(radius::ITEM)
                                    .hover(|s| s.bg(t.hover))
                                    .on_hint_click(move |_, w, cx| {
                                        crate::shell::close_overlay(w, cx);
                                        crate::shell::enter_session(w, cx);
                                        dock::open_doc(Doc::Diff(doc.clone()), true, w, cx);
                                    })
                                    .child(ui::status(status_of(f), cx))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .font_family(mono(cx))
                                            .text_size(text::SMALL)
                                            .text_color(t.fg)
                                            .child(f.path.clone()),
                                    )
                            })),
                    )
                    .when_some(patch.clone(), |d, text| {
                        d.child(
                            ui::card(div(), cx)
                                .flex()
                                .flex_col()
                                .gap(space::SM)
                                .p(space::LG)
                                .child(section_label("Diff preview", cx))
                                .child(
                                    ui::card_inset(div(), cx)
                                        .p(space::MD)
                                        .font_family(mono(cx))
                                        .text_size(text::LABEL)
                                        .text_color(t.fg)
                                        .child(text),
                                ),
                        )
                    })
                    .into_any_element()
            }
            Loaded::Placeholder(msg) => ui::placeholder(msg.clone(), cx)
                .id("ql.placeholder")
                .test_support()
                .aria_label(msg.clone())
                .into_any_element(),
        };

        let footer = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .px(space::XL)
            .py(space::MD)
            .border_t_1()
            .border_color(t.line)
            .bg(t.card)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::MD)
                    .text_size(text::LABEL)
                    .text_color(t.muted)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::XS)
                            .child(ui::kbd("←", cx))
                            .child(ui::kbd("→", cx))
                            .child("siblings"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::XS)
                            .child(ui::kbd("Space", cx))
                            .child("close"),
                    ),
            )
            .child(
                ui::primary_button("ql.openTab", "Open in tab", cx)
                    .test_support()
                    .h(segment::HEIGHT)
                    .px(space::LG)
                    .gap(space::XS)
                    .on_hint_click(cx.listener(|this, _, w, cx| this.open_in_tab(w, cx)))
                    .child(kbd_on_primary("↵", cx)),
            );

        div()
            .id("ql.peek")
            .test_support()
            .aria_label(path_label)
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .size_full()
            .child(div().flex_1().min_h_0().flex().flex_col().child(body))
            .child(footer)
            .into_any_element()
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
    let header_view = view.clone();
    let body_view = view.clone();
    let key_view = view.clone();
    let layer = Layer::new(ID, "Quick Look", Kind::peek(), move |_, _| {
        body_view.clone().into_any_element()
    })
    .trigger_key("space")
    .watch(&view)
    .header(move |_, cx| header_view.read(cx).render_header(header_view.clone(), cx))
    .on_key(move |e, w, cx| key_view.update(cx, |v, cx| v.handle_key(e, w, cx)));
    crate::shell::open_overlay(layer, window, cx);
}

fn load_raw(core: &detached_core::state::AppState, item: QuickLookItem) -> RawLoaded {
    match item {
        QuickLookItem::File {
            repo, rev, path, ..
        } => load_file(core, repo, rev, path),
        QuickLookItem::Diff { doc, .. } => {
            let rev = match &doc.right {
                Side::Worktree | Side::Index => None,
                Side::Head => Some("HEAD".into()),
                Side::Rev { rev } => Some(rev.clone()),
            };
            let loaded = load_file(core, doc.repo.clone(), rev, doc.path.clone());
            if matches!(loaded, RawLoaded::Placeholder(_)) {
                match api::file_patch(
                    core,
                    &doc.repo,
                    &doc.path,
                    doc.orig_path.as_deref(),
                    &doc.left,
                    &doc.right,
                ) {
                    Ok(FilePatch::Patch(patch)) => RawLoaded::Code {
                        lang: "diff",
                        text: patch,
                    },
                    Ok(FilePatch::Unchanged(text)) => RawLoaded::Code {
                        lang: language_for(&doc.path),
                        text,
                    },
                    _ => loaded,
                }
            } else {
                loaded
            }
        }
        QuickLookItem::Commit { repo, sha, .. } => {
            let details = match api::commit_details(core, &repo, &sha) {
                Ok(d) => d,
                Err(e) => return RawLoaded::Placeholder(e.to_string()),
            };
            let parent = details
                .parents
                .first()
                .map_or(EMPTY_TREE, String::as_str)
                .to_string();
            let left = Side::Rev { rev: parent };
            let right = Side::Rev {
                rev: details.sha.clone(),
            };
            let files = api::list_changes(core, &repo, &left, &right).unwrap_or_default();
            let patch = files.first().and_then(|f| {
                match api::file_patch(core, &repo, &f.path, f.orig_path.as_deref(), &left, &right) {
                    Ok(FilePatch::Patch(p)) => {
                        let snippet: Vec<&str> = p.lines().take(36).collect();
                        Some(snippet.join("\n"))
                    }
                    _ => None,
                }
            });
            RawLoaded::Commit {
                details,
                files,
                patch,
            }
        }
    }
}

fn load_file(
    core: &detached_core::state::AppState,
    repo: String,
    rev: Option<String>,
    path: String,
) -> RawLoaded {
    if let Some(ext) = image_ext(&path)
        && let Ok(Some(url)) = api::read_image(core, &repo, rev.as_deref(), &path)
        && let Some(image) = data_image(&url)
    {
        return RawLoaded::Image {
            ext: ext.to_string(),
            image,
        };
    }
    match api::read_file(core, &repo, rev.as_deref(), &path) {
        Ok(Content::Text { text }) if is_markdown(&path) => RawLoaded::Markdown {
            links: Links::Repo { repo, rev, path },
            text,
        },
        Ok(Content::Text { text } | Content::Conflicted { text }) => RawLoaded::Code {
            lang: language_for(&path),
            text,
        },
        Ok(Content::Binary) => RawLoaded::Placeholder("Binary file — cannot preview.".into()),
        Ok(Content::TooLarge { size }) => RawLoaded::Placeholder(format!(
            "File too large to preview ({}).",
            human_bytes(size as usize)
        )),
        Ok(Content::Missing) => RawLoaded::Placeholder("File is no longer present.".into()),
        Ok(Content::Submodule { commit }) => {
            RawLoaded::Placeholder(format!("Submodule at {}", short_sha(&commit)))
        }
        Err(e) => RawLoaded::Placeholder(e.to_string()),
    }
}

fn image_ext(path: &str) -> Option<&str> {
    let ext = path.rsplit_once('.')?.1;
    match ext.to_ascii_lowercase().as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "svg" | "ico" | "bmp" => Some(ext),
        _ => None,
    }
}

fn short_sha(sha: &str) -> &str {
    &sha[..sha.len().min(7)]
}

fn human_bytes(n: usize) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{:.1} MB", n as f64 / (1024.0 * 1024.0))
    }
}
