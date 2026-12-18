//! Quick Look: floating in-window peek (no scrim) on Space for files, commits and diff rows.
//! Renders syntax-highlighted code, Markdown, images, or commit details; ←/→ siblings, ↵ opens tab.

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use detached_core::types::{Content, Side};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, Image, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, Role, StatefulInteractiveElement, Styled,
    Task, Window, div, img, prelude::FluentBuilder, relative,
};
use kernel::blocking;
use kernel::calls::{CommitComparison, CommitView, FileData, FileSource, Scope};
use kernel::doc::{DiffDoc, Doc, Location};
use kernel::workspace::Workspace;

use super::mission_peek::kbd_on_primary;
use crate::dock;
use crate::files::{DiffOptions, DiffView, Links, image_format, markdown_options_in};
use crate::shell::rails::section_label;
use crate::util::{self, Status, status_of};
use render::{
    CodeView, Markdown, MarkdownMode, MarkdownOptions, data_image, is_markdown, language_for,
};
use ui::key_hints::HintClick;
use ui::overlay::{Kind, Layer};
use ui::theme::{mono, segment};
use ui::{self, radius, space, text, theme};

pub(crate) const ID: &str = "popup.quickLook";

type NoteOpener = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub(crate) struct NoteOpen(pub(crate) NoteOpener);

impl std::fmt::Debug for NoteOpen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NoteOpen")
    }
}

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
    /// A file outside the repos, under `name`.
    Loose { name: String, path: String },
    /// A worker report or last-turn preview shown as markdown.
    Note {
        title: String,
        subtitle: String,
        body: String,
        open: Option<NoteOpen>,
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
            Self::Loose { name, .. } => name.clone(),
            Self::Note { title, .. } => title.clone(),
        }
    }

    fn status(&self) -> Option<Status> {
        match self {
            Self::File { status, .. } | Self::Diff { status, .. } => *status,
            Self::Commit { .. } | Self::Loose { .. } | Self::Note { .. } => None,
        }
    }

    fn can_open(&self) -> bool {
        !matches!(self, Self::Note { open: None, .. })
    }

    fn doc(&self) -> Option<Doc> {
        match self {
            Self::File {
                repo, rev, path, ..
            } => Some(Doc::File(Location {
                repo: repo.clone(),
                rev: rev.clone(),
                path: path.clone(),
                line: None,
                doc: None,
            })),
            Self::Diff { doc, .. } => Some(Doc::Diff(doc.clone())),
            Self::Commit { repo, .. } => Some(Doc::Log { repo: repo.clone() }),
            Self::Loose { path, .. } => Some(Doc::Loose(path.clone())),
            Self::Note { .. } => None,
        }
    }
}

enum Loaded {
    Loading,
    Diff(Entity<DiffView>),
    Code {
        lang: &'static str,
        bytes: usize,
        view: Entity<CodeView>,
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

pub(crate) type OnSelect = Rc<dyn Fn(usize, &mut Window, &mut App)>;

pub(crate) struct QuickLook {
    scope: Scope,
    items: Vec<QuickLookItem>,
    index: usize,
    loaded: Loaded,
    full_file: bool,
    commit_diff: Option<(usize, Entity<DiffView>)>,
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
            scope: Workspace::get(cx).scope().clone(),
            items,
            index: idx,
            loaded: Loaded::Loading,
            full_file: false,
            commit_diff: None,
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
        self.full_file = false;
        if let Some(cb) = self.on_select.clone() {
            cb(self.index, window, cx);
        }
        self.load_current(window, cx);
        cx.notify();
    }

    fn open_in_tab(&self, window: &mut Window, cx: &mut App) {
        if Workspace::get(cx).scope().id() != self.scope.id() {
            return;
        }
        let Some(item) = self.current() else { return };
        if !item.can_open() {
            return;
        }
        crate::shell::close_overlay(window, cx);
        match item {
            QuickLookItem::Commit { repo, sha, .. } => {
                crate::history::open_commit(repo, sha, window, cx);
            }
            QuickLookItem::Note {
                open: Some(open), ..
            } => (open.0)(window, cx),
            _ => {
                if let Some(doc) = item.doc() {
                    dock::open_doc(doc, true, window, cx);
                }
            }
        }
    }

    fn handle_key(
        &mut self,
        e: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = &e.keystroke.modifiers;
        if m.control && !m.alt && !m.platform && !m.shift {
            return match e.keystroke.key.as_str() {
                "p" => {
                    self.step(-1, window, cx);
                    true
                }
                "n" => {
                    self.step(1, window, cx);
                    true
                }
                _ => false,
            };
        }
        if m.control || m.alt || m.platform {
            return false;
        }
        match e.keystroke.key.as_str() {
            "left" | "k" => {
                self.step(-1, window, cx);
                true
            }
            "right" | "j" => {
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
            QuickLookItem::File {
                repo, rev, path, ..
            } => load_file(&self.scope, cx, FileSource::Repo { repo, rev, path }),
            QuickLookItem::Loose { path, .. } => {
                load_file(&self.scope, cx, FileSource::Loose(path))
            }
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
            QuickLookItem::Note { body, .. } => {
                let bytes = body.len();
                let opts = MarkdownOptions {
                    mode: MarkdownMode::File,
                    breaks: true,
                    escape_html: true,
                    ..MarkdownOptions::default()
                };
                let view = cx.new(|cx| Markdown::new(body, opts, cx));
                self.loaded = Loaded::Markdown { bytes, view };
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
                        let view = cx.new(|cx| CodeView::new(lang, text, window, cx));
                        Loaded::Code { lang, bytes, view }
                    }
                    RawLoaded::Markdown { links, text } => {
                        let bytes = text.len();
                        let scope = ql.scope.clone();
                        let opts = markdown_options_in(scope, links, MarkdownMode::File, false);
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
        let (Some(QuickLookItem::Commit { repo, .. }), Loaded::Commit(preview)) =
            (self.current(), &self.loaded)
        else {
            return;
        };
        let Some(file) = preview.files.get(index) else {
            return;
        };
        let doc = DiffDoc {
            repo: repo.clone(),
            path: file.path.clone(),
            orig_path: file.orig_path.clone(),
            left: preview.left.clone(),
            right: preview.right.clone(),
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
        if let Some(QuickLookItem::Note { subtitle, .. }) = self.current() {
            return subtitle.clone();
        }
        match &self.loaded {
            Loaded::Loading => "Loading…".into(),
            Loaded::Diff(_) => "Diff".into(),
            Loaded::Code { lang, bytes, .. } => format!("{lang} · {}", human_bytes(*bytes)),
            Loaded::Markdown { bytes, .. } => {
                format!("Markdown · rendered · {}", human_bytes(*bytes))
            }
            Loaded::Image { ext, .. } => format!("Image · {}", ext.to_ascii_uppercase()),
            Loaded::Commit(preview) => {
                let count = preview.files.len();
                let s = if count == 1 { "" } else { "s" };
                format!("Commit · {count} file{s}")
            }
            Loaded::Placeholder(_) => String::new(),
        }
    }

    fn render_header(&self, me: Entity<Self>, cx: &App) -> AnyElement {
        let t = theme(cx);
        let Some(item) = self.current() else {
            return div()
                .text_size(text::title())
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
                    .text_size(text::label())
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
                            .text_size(text::small())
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
                                .text_size(text::label())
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
                                .text_size(text::label())
                                .text_color(t.muted)
                                .child(pos),
                        )
                        .child(
                            ui::quiet_button("ql.prev", "←", cx)
                                .test_support()
                                .role(Role::Button)
                                .aria_label("Previous sibling")
                                .h(segment::height())
                                .on_hint_click(move |_, w, cx| {
                                    prev_me.update(cx, |v, cx| v.step(-1, w, cx));
                                }),
                        )
                        .child(
                            ui::quiet_button("ql.next", "→", cx)
                                .test_support()
                                .role(Role::Button)
                                .aria_label("Next sibling")
                                .h(segment::height())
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
            Loaded::Diff(view) => div()
                .id("ql.diff")
                .test_support()
                .aria_label(format!("Diff · {path_label}"))
                .flex_1()
                .min_h_0()
                .size_full()
                .overflow_hidden()
                .child(view.clone())
                .into_any_element(),
            Loaded::Code { lang, view, .. } => div()
                .id("ql.code")
                .test_support()
                .aria_label(format!("{lang} · {path_label}"))
                .flex_1()
                .min_h_0()
                .size_full()
                .bg(t.code)
                .child(view.clone())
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
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(path_label.clone()),
                )
                .into_any_element(),
            Loaded::Commit(preview) => {
                let CommitView {
                    commit: details,
                    left,
                    right,
                    files,
                    ..
                } = preview.as_ref();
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
                let scope = self.scope.id();
                div()
                    .id("ql.commit")
                    .test_support()
                    .aria_label(format!("{} {first_line}", short_sha(&details.sha)))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .p(space::LG)
                    .gap(space::MD)
                    .child(
                        ui::card(div(), cx)
                            .id("ql.commit.info")
                            .flex()
                            .flex_none()
                            .flex_col()
                            .max_h(relative(0.3))
                            .overflow_y_scroll()
                            .gap(space::SM)
                            .p(space::LG)
                            .child(
                                div()
                                    .text_size(text::title())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(details.message.trim().to_string()),
                            )
                            .child(
                                div()
                                    .font_family(mono(cx))
                                    .text_size(text::label())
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
                            .id("ql.commit.files")
                            .flex()
                            .flex_none()
                            .flex_col()
                            .max_h(relative(0.25))
                            .overflow_y_scroll()
                            .gap(space::SM)
                            .p(space::LG)
                            .child(section_label(
                                format!("Changed files · {}", files.len()),
                                cx,
                            ))
                            .children(files.iter().enumerate().map(|(i, f)| {
                                let doc = DiffDoc {
                                    repo: repo.clone(),
                                    path: f.path.clone(),
                                    orig_path: f.orig_path.clone(),
                                    left: left.clone(),
                                    right: right.clone(),
                                };
                                let scope = scope.clone();
                                let selected =
                                    self.commit_diff.as_ref().is_some_and(|(n, _)| *n == i);
                                let pick =
                                    cx.listener(move |this, e: &gpui_kit::ClickEvent, w, cx| {
                                        if Workspace::get(cx).scope().id() != &scope {
                                            return;
                                        }
                                        if e.click_count() > 1 {
                                            crate::shell::close_overlay(w, cx);
                                            dock::open_doc(Doc::Diff(doc.clone()), true, w, cx);
                                        } else {
                                            this.select_commit_file(i, cx);
                                        }
                                    });
                                ui::pressable(("ql.commit.file", i))
                                    .test_support()
                                    .aria_label(f.path.clone())
                                    .aria_selected(selected)
                                    .flex_none()
                                    .gap(space::MD)
                                    .px(space::MD)
                                    .py(space::XS)
                                    .rounded(radius::ITEM)
                                    .when(selected, |d| d.bg(t.selected))
                                    .hover(|s| s.bg(t.hover))
                                    .on_hint_click(pick)
                                    .child(ui::status(status_of(f), cx))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .font_family(mono(cx))
                                            .text_size(text::small())
                                            .text_color(t.fg)
                                            .child(f.path.clone()),
                                    )
                            })),
                    )
                    .children(self.commit_diff.as_ref().map(|(_, view)| {
                        div()
                            .id("ql.commit.diff")
                            .test_support()
                            .flex_1()
                            .min_h_0()
                            .rounded(radius::ITEM)
                            .overflow_hidden()
                            .child(view.clone())
                    }))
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
                    .text_size(text::label())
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
                div()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .when(
                        matches!(
                            self.current(),
                            Some(QuickLookItem::Diff { status, .. })
                                if *status != Some(Status::Deleted)
                        ),
                        |bar| {
                            let label = if self.full_file {
                                "Show diff"
                            } else {
                                "Full file"
                            };
                            bar.child(
                                ui::quiet_button("ql.toggleMode", label, cx)
                                    .test_support()
                                    .role(Role::Button)
                                    .aria_label(label)
                                    .h(segment::height())
                                    .on_hint_click(cx.listener(|this, _, w, cx| {
                                        this.full_file = !this.full_file;
                                        this.load_current(w, cx);
                                        cx.notify();
                                    })),
                            )
                        },
                    )
                    .when(self.current().is_some_and(QuickLookItem::can_open), |bar| {
                        bar.child(
                            ui::primary_button("ql.openTab", "Open in tab", cx)
                                .test_support()
                                .h(segment::height())
                                .px(space::LG)
                                .gap(space::XS)
                                .on_hint_click(
                                    cx.listener(|this, _, w, cx| this.open_in_tab(w, cx)),
                                )
                                .child(kbd_on_primary("↵", cx)),
                        )
                    }),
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
    .fixed()
    .trigger_key("space")
    .watch(&view)
    .header(move |_, cx| header_view.read(cx).render_header(header_view.clone(), cx))
    .on_key(move |e, w, cx| key_view.update(cx, |v, cx| v.handle_key(e, w, cx)));
    crate::shell::open_overlay(layer, window, cx);
}

fn load_file(scope: &Scope, cx: &App, source: FileSource) -> Task<RawLoaded> {
    let (path, links, image) = match &source {
        FileSource::Repo { repo, rev, path } => (
            path.clone(),
            Links::Repo {
                repo: repo.clone(),
                rev: rev.clone(),
                path: path.clone(),
            },
            image_ext(path)
                .map(|_| scope.inline_image(cx, repo.clone(), rev.clone(), path.clone())),
        ),
        FileSource::Loose(path) => (path.clone(), Links::Loose { path: path.into() }, None),
    };
    let loose_image = image.is_none() && image_ext(&path).is_some();
    let scope = scope.clone();
    kernel::spawn_or(
        cx,
        || RawLoaded::Placeholder(String::new()),
        async move |cx| {
            if let Some(image) = image
                && let Ok(Some(url)) = image.await
            {
                let decoded = cx.update(|cx| blocking::run(cx, move || data_image(&url)));
                if let Some(image) = decoded.await {
                    return RawLoaded::Image {
                        ext: image_ext(&path).unwrap_or_default().into(),
                        image,
                    };
                }
            }
            let read = cx.update(|cx| scope.read_file(cx, source, loose_image));
            match read.await.map(|file| file.data) {
                Ok(FileData::Image(bytes)) if let Some(format) = image_format(Path::new(&path)) => {
                    RawLoaded::Image {
                        ext: image_ext(&path).unwrap_or_default().into(),
                        image: Arc::new(Image::from_bytes(format, bytes)),
                    }
                }
                Ok(FileData::Content(Content::Text { text })) if is_markdown(&path) => {
                    RawLoaded::Markdown { links, text }
                }
                Ok(FileData::Content(Content::Text { text } | Content::Conflicted { text })) => {
                    RawLoaded::Code {
                        lang: language_for(&path),
                        text,
                    }
                }
                Ok(FileData::Image(_) | FileData::Content(Content::Binary)) => {
                    RawLoaded::Placeholder("Binary file — cannot preview.".into())
                }
                Ok(FileData::Content(Content::TooLarge { size })) => {
                    RawLoaded::Placeholder(format!(
                        "File too large to preview ({}).",
                        human_bytes(size as usize)
                    ))
                }
                Ok(FileData::Content(Content::Missing)) => {
                    RawLoaded::Placeholder("File is no longer present.".into())
                }
                Ok(FileData::Content(Content::Submodule { commit })) => {
                    RawLoaded::Placeholder(format!("Submodule at {}", short_sha(&commit)))
                }
                Err(e) => RawLoaded::Placeholder(e.to_string()),
            }
        },
    )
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
