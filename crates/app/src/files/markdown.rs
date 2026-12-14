//! Markdown on the kit's TextView: files, MR and chat text, and Mermaid.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread;
use std::time::Duration;

use base64::Engine;
use detached_core::error::{Error, Result as CoreResult};
use detached_core::git::files::{revision_file, slashed, working_file};
use detached_core::os;
use detached_core::state::AppState;
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use futures::channel::oneshot;
use gpui_kit::base::markdown_ast::Node;
use gpui_kit::base::{
    ElementExt, MarkdownNode, TestSupportExt, TextView, TextViewState, TextViewStyle,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, BoxShadow, ClipboardItem, Context, Entity, FontWeight, Global,
    HighlightStyle, Image, ImageFormat, ImageSource, InteractiveElement, IntoElement, ListOffset,
    Overflow, ParentElement, Pixels, Render, SharedString, SharedUri, StatefulInteractiveElement,
    StyleRefinement, Styled, Subscription, Task, WeakEntity, Window, div, img, px, relative,
};
use markdown::ParseOptions;
use percent_encoding::percent_decode_str;
use url::Url;

use super::api::{Links, Location, open};
use super::code::fence_language;
use super::content::{file_input, repo_inputs};
use super::open::{OpenFrom, open_in};
use crate::ui::key_hints::HintClick;
use crate::ui::theme::{self, doc, radius, space, text, theme};
use crate::ui::{self, Icon};
use kernel::activity::{Activity, Level, Notice};
use kernel::blocking;
use kernel::calls::Scope;
use kernel::resource::{self, Interest, Policy};
use kernel::workspace::Workspace;

type Diagram = Result<Arc<Image>, SharedString>;
type Fetched = Option<Arc<Image>>;
type InlineImage = (Interest<Fetched>, Subscription);

/// How web images load, set as a global in place of the network; tests record with it.
#[derive(Clone)]
pub struct ImageFetch(pub Arc<dyn Fn(&str) -> Fetched + Send + Sync>);

impl Global for ImageFetch {}

pub struct Markdown {
    links: Links,
    scope: Scope,
    breaks: bool,
    chat: bool,
    wide: bool,
    chat_width: Pixels,
    state: Entity<TextViewState>,
    /// By URL as written; None while loading, or when it is no image.
    images: Arc<HashMap<String, Option<Arc<Image>>>>,
    want: UnboundedSender<String>,
    /// By source, with whether it was drawn dark.
    diagrams: HashMap<String, (bool, Diagram)>,
    /// Draws under way, by source and appearance.
    drawing: HashSet<(String, bool)>,
    /// A file's side padding, which centers its column.
    pad: Pixels,
    /// A long text's pieces still to show, last first, and the length shown so far.
    rest: Vec<String>,
    fed: usize,
    preparing: Option<Task<()>>,
    pending: Option<SharedString>,
    _images: Task<()>,
    inline: Vec<InlineImage>,
}

impl Markdown {
    /// `breaks` renders a lone newline as a line break, as MR text does.
    pub fn new(
        text: impl Into<SharedString>,
        links: Links,
        breaks: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let scope = Workspace::get(cx).scope().clone();
        Self::new_in(scope, text, links, breaks, cx)
    }

    pub(crate) fn new_in(
        scope: Scope,
        text: impl Into<SharedString>,
        links: Links,
        breaks: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let (want, mut wanted) = unbounded();
        let images = cx.spawn(async move |this, cx| {
            while let Some(url) = wanted.next().await {
                if this.update(cx, |m, cx| m.load(url, cx)).is_err() {
                    break;
                }
            }
        });
        let mut md = Markdown {
            links,
            scope,
            breaks,
            chat: false,
            wide: false,
            chat_width: px(0.),
            state: cx.new(|cx| TextViewState::markdown("", cx)),
            images: Arc::default(),
            want,
            diagrams: HashMap::new(),
            drawing: HashSet::new(),
            pad: doc::PAD_X,
            rest: vec![],
            fed: 0,
            preparing: None,
            pending: None,
            _images: images,
            inline: vec![],
        };
        md.set_text(text.into(), cx);
        md
    }

    pub fn chat(mut self) -> Self {
        self.chat = true;
        self
    }

    pub(crate) fn set_text(&mut self, text: SharedString, cx: &mut Context<Self>) {
        if self.chat && self.preparing.is_some() && text.len() >= PIECE {
            self.pending = Some(text);
            return;
        }
        self.pending = None;
        let (links, breaks) = (self.links.clone(), self.breaks);
        if text.len() < PIECE {
            self.preparing = None;
            let (text, wide) = prepare(&text, &links, breaks);
            return self.show(vec![text], wide, cx);
        }
        let first = self.fed == 0;
        let job = blocking::run(cx, move || {
            let (text, wide) = prepare(&text, &links, breaks);
            (if first { pieces(text) } else { vec![text] }, wide)
        });
        self.preparing = Some(cx.spawn(async move |this, cx| {
            let (pieces, wide) = job.await;
            this.update(cx, |m, cx| {
                m.preparing = None;
                m.show(pieces, wide, cx);
                if let Some(text) = m.pending.take() {
                    m.set_text(text, cx);
                }
            })
            .ok();
        }));
    }

    // Bound initial layout work (https://github.com/longbridge/gpui-kit/issues/3695).
    fn show(&mut self, mut pieces: Vec<String>, wide: bool, cx: &mut Context<Self>) {
        let text = pieces.remove(0);
        // A new reference definition can change blocks before the kit's incremental parse.
        let reparse = self.chat && self.fed != 0 && text.contains("]:");
        pieces.reverse();
        (self.rest, self.fed) = (pieces, text.len());
        self.wide = wide;
        self.state.update(cx, |s, cx| {
            if reparse {
                s.set_text("", cx);
            }
            s.set_text(&text, cx);
        });
        cx.notify();
    }

    fn feed(&mut self, cx: &mut Context<Self>) {
        let shown = self.state.read(cx).rendered_text().source().len();
        if shown != self.fed {
            return;
        }
        if let Some(piece) = self.rest.pop() {
            self.fed += piece.len();
            self.state.update(cx, |s, cx| s.push_str(&piece, cx));
        }
    }

    pub(super) fn focus(&self, window: &mut Window, cx: &mut App) {
        self.state.read(cx).focus_handle().clone().focus(window, cx);
    }

    fn load(&mut self, url: String, cx: &mut Context<Self>) {
        if self.images.contains_key(&url) {
            return;
        }
        Arc::make_mut(&mut self.images).insert(url.clone(), None);
        let Some(from) = image_url(&self.links, &url) else {
            return;
        };
        let lower = from.to_ascii_lowercase();
        let job = if lower.starts_with("https:") {
            web_image(cx, from)
        } else if lower.starts_with("data:") {
            blocking::run(cx, move || data_image(&from))
        } else {
            return self.load_inline(url, from, cx);
        };
        cx.spawn(async move |this, cx| {
            let image = job.await;
            this.update(cx, |m, cx| m.image_loaded(url, image, cx)).ok();
        })
        .detach();
    }

    fn load_inline(&mut self, url: String, from: String, cx: &mut Context<Self>) {
        let (root, rev, path, on) = match &self.links {
            Links::Repo { repo, rev, .. } => {
                let on = repo_inputs(repo, rev.as_deref(), &from);
                (repo.clone(), rev.clone(), from, on)
            }
            Links::Loose { path } => {
                let Some(relative) = loose_image_path(&from, path) else {
                    return;
                };
                let Some(root) = path.parent().and_then(Path::to_str) else {
                    return;
                };
                let on = vec![file_input(root, &relative)];
                (root.into(), None, relative, on)
            }
            _ => return,
        };
        let repo = matches!(self.links, Links::Repo { .. });
        let assets = resource::named_for_view(
            cx,
            self.scope.clone(),
            format!("file.image\0{root}\0{rev:?}\0{path}\0{repo}"),
            Policy {
                fresh_for: None,
                poll: None,
            },
            on,
            move |scope, cx| {
                let image = scope.inline_image(cx, root.clone(), rev.clone(), path.clone());
                cx.spawn(async move |cx| {
                    let Some(data) = image.await? else {
                        return Ok(None);
                    };
                    Ok(cx
                        .update(|cx| blocking::run(cx, move || data_image(&data)))
                        .await)
                })
            },
        );
        let sub = cx.observe(&assets, move |this, assets, cx| {
            let resource = assets.read(cx);
            if !resource.loading() {
                let image = if resource.error.is_none() || !this.scope.is_connected() {
                    resource.value.clone().flatten()
                } else {
                    None
                };
                this.image_loaded(url.clone(), image, cx);
            }
        });
        self.inline.push((Interest::new(assets, cx), sub));
    }

    fn image_loaded(&mut self, url: String, image: Fetched, cx: &mut Context<Self>) {
        Arc::make_mut(&mut self.images).insert(url, image);
        self.state
            .update(cx, |s, cx| s.invalidate_inline_layout(cx));
    }

    fn draw(&mut self, source: String, dark: bool, cx: &mut Context<Self>) {
        if !self.drawing.insert((source.clone(), dark)) {
            return;
        }
        let src = source.clone();
        let job = blocking::run(cx, move || mermaid(&src, dark));
        cx.spawn(async move |this, cx| {
            let diagram = job.await;
            this.update(cx, |m, cx| {
                m.drawing.remove(&(source.clone(), dark));
                m.diagrams.insert(source, (dark, diagram));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn click(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let url = resolve_url(url, &self.links);
        if is_web(&url) {
            cx.open_url(&url);
        } else if let Some(anchor) = url.strip_prefix('#') {
            let id = percent_decode_str(anchor).decode_utf8_lossy();
            self.state.update(cx, |s, cx| {
                let text = s.rendered_text();
                let Some((block, range)) = heading(text.source(), &id) else {
                    return;
                };
                // Puts the heading at the top, as a browser does; reveal_range alone scrolls
                // only as far as its line.
                let top = ListOffset {
                    item_ix: block,
                    offset_in_item: px(0.),
                };
                s.list_state().scroll_to(top);
                if let Some(range) = text.range_for_source(range) {
                    s.reveal_range(range, cx).ok();
                }
                cx.notify();
            });
        } else if let Links::Agent { folder, rev } = &self.links {
            if Workspace::get(cx).scope().id() != self.scope.id() {
                return;
            }
            if self.scope.id().is_local() {
                open_agent_link(&url, folder, rev.clone(), cx).detach();
            } else if let Some((path, line)) = agent_path(&url) {
                if self.chat && rev.is_none() && detached_core::report::is_html(&path) {
                    super::report::open(self.scope.clone(), folder.join(path), window, cx);
                } else if let Some((rev, path)) = rev.as_ref().zip(review_path(&path)) {
                    open(
                        cx,
                        Location {
                            repo: folder.to_string_lossy().into_owned(),
                            rev: Some(rev.clone()),
                            path: path.to_string_lossy().into_owned(),
                            line,
                            doc: None,
                        },
                    );
                } else {
                    open_in(
                        cx,
                        vec![folder.join(path)],
                        OpenFrom::Link(self.scope.clone(), line),
                    );
                }
            }
        } else if let Links::Loose { path } = &self.links {
            if let Some(file) = loose_path(&url, path) {
                open_in(cx, vec![file], OpenFrom::Link(self.scope.clone(), None));
            }
        } else if let Links::Repo { repo, rev, path } = &self.links
            && Workspace::get(cx).scope().id() == self.scope.id()
            && !url.is_empty()
            && !has_scheme(&url)
            && let Some(path) = repo_path(&url, path)
        {
            let loc = Location {
                repo: repo.clone(),
                rev: rev.clone(),
                path,
                line: None,
                doc: None,
            };
            open(cx, loc);
        }
    }

    /// Images as the rules allow, asking for each one not loaded yet.
    fn image_source(&self) -> impl Fn(&SharedUri) -> ImageSource + Send + Sync + 'static {
        let (images, want, links) = (self.images.clone(), self.want.clone(), self.links.clone());
        move |url| {
            let none = || ImageSource::Custom(Arc::new(|_, _| None));
            match images.get(url.as_ref()) {
                Some(Some(image)) => ImageSource::Image(image.clone()),
                Some(None) => none(),
                None => {
                    if image_url(&links, url).is_some() {
                        want.unbounded_send(url.to_string()).ok();
                    }
                    none()
                }
            }
        }
    }
}

impl Render for Markdown {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.feed(cx);
        let file = matches!(self.links, Links::Repo { .. } | Links::Loose { .. });
        let this = cx.weak_entity();
        let click = this.clone();
        let measure = this.clone();
        let view = TextView::new(&self.state)
            .style(style(file, self.chat, self.chat_width, cx))
            .image_source(self.image_source())
            // In place of the kit's language label, which Monaco's colorized blocks did not have.
            .code_block_actions(|block, _, cx| copy_button(block.code(), cx))
            .on_link_click(move |url, _, window, cx| {
                click.update(cx, |m, cx| m.click(url, window, cx)).ok();
            })
            .markdown_block_parser(|node, _| mermaid_block(node))
            .markdown_block_renderer("mermaid", move |node, _, cx| diagram(&this, node, cx));
        let root = div().id("markdown").test_support();
        if !file {
            let view = view.text_size(doc::body());
            let view = match self.chat {
                true => view
                    .line_height(relative(doc::LINE_HEIGHT))
                    .text_color(theme(cx).fg),
                false => view,
            };
            return root
                .when(self.chat && self.wide, |d| {
                    d.relative().on_prepaint(move |bounds, _, cx| {
                        measure
                            .update(cx, |m, cx| {
                                if m.chat_width != bounds.size.width {
                                    m.chat_width = bounds.size.width;
                                    cx.notify();
                                }
                            })
                            .ok();
                    })
                })
                .child(view.when(self.chat, |v| v.max_w(theme::chat::PROSE)))
                .into_any_element();
        }
        // The column is centered by padding, so the scrollbar stays at the edge.
        let list = self.state.read(cx).list_state().clone();
        let width = list.viewport_bounds().size.width + self.pad * 2.;
        self.pad = ((width - doc::WIDTH) / 2.).max(px(0.)) + doc::PAD_X;
        root.size_full()
            .bg(theme::theme(cx).code)
            .on_scroll(move |e, window, _| {
                if !list.viewport_bounds().contains(&e.position) {
                    list.scroll_by(-e.delta.pixel_delta(px(20.)).y);
                    window.refresh();
                }
            })
            .child(
                view.scrollable(true)
                    .size_full()
                    .pt(doc::PAD_TOP)
                    .pb(doc::PAD_BOTTOM)
                    .px(self.pad)
                    .text_size(doc::body())
                    .line_height(relative(doc::LINE_HEIGHT)),
            )
            .into_any_element()
    }
}

fn copy_button(code: SharedString, cx: &App) -> impl IntoElement + use<> {
    let id = SharedString::from(format!("md.copy.{}", code.len()));
    ui::titled(ui::icon_button(id, Icon::Copy.size(px(12.)), cx), "Copy")
        .text_color(theme(cx).muted)
        .on_hint_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(code.to_string()))
        })
}

fn mermaid_block(node: &Node) -> Option<MarkdownNode> {
    match node {
        Node::Code(c) if c.lang.as_deref() == Some("mermaid") => {
            Some(MarkdownNode::new("mermaid", c.value.clone()).text(c.value.clone()))
        }
        _ => None,
    }
}

/// A mermaid block: the diagram, or its source until drawn and with the error when it cannot be.
fn diagram(this: &WeakEntity<Markdown>, node: &MarkdownNode, cx: &mut App) -> AnyElement {
    let source = node.data::<String>().cloned().unwrap_or_default();
    let dark = theme::is_dark(cx);
    let drawn = this
        .upgrade()
        .and_then(|m| m.read(cx).diagrams.get(&source).cloned());
    if drawn.as_ref().is_none_or(|d| d.0 != dark) {
        let (this, source) = (this.clone(), source.clone());
        cx.defer(move |cx| {
            this.update(cx, |m, cx| m.draw(source, dark, cx)).ok();
        });
    }
    let t = theme::theme(cx);
    let pre = div()
        .id("md.mermaid.source")
        .test_support()
        .aria_label(source.clone())
        .p(space::LG)
        .rounded(radius::ITEM)
        .bg(t.hover)
        .font_family(theme::mono(cx))
        .text_size(text::small())
        .child(source);
    match drawn {
        Some((dark, Ok(image))) => div()
            .id("md.mermaid")
            .test_support()
            .aria_label("Diagram")
            .aria_description(if dark { "dark" } else { "light" })
            .flex()
            .justify_center()
            .child(img(image).max_w(relative(1.)))
            .into_any_element(),
        Some((_, Err(e))) => div()
            .flex()
            .flex_col()
            .gap(space::XS)
            .child(pre)
            .child(
                div()
                    .id("md.mermaid.error")
                    .test_support()
                    .aria_label(e.clone())
                    .text_color(t.error)
                    .font_family(theme::mono(cx))
                    .text_size(text::small())
                    .child(e),
            )
            .into_any_element(),
        None => pre.into_any_element(),
    }
}

fn mermaid(source: &str, dark: bool) -> Diagram {
    use mermaid_rs_renderer::{RenderOptions, Theme};
    let theme = if dark {
        Theme::dark()
    } else {
        Theme::mermaid_default()
    };
    let theme = Theme {
        background: "none".into(),
        ..theme
    };
    let options = RenderOptions {
        theme,
        ..RenderOptions::default()
    };
    let svg = mermaid_rs_renderer::render_strict(source, options).map_err(|e| e.to_string())?;
    Ok(Arc::new(Image::from_bytes(
        ImageFormat::Svg,
        svg.into_bytes(),
    )))
}

/// Files in a 14px column with rules under h1 and h2; MR text stays compact; the chat's code on
/// its own surface in the mono font.
fn style(file: bool, chat: bool, chat_width: Pixels, cx: &App) -> TextViewStyle {
    let t = theme::theme(cx);
    let (h1, h2, h3, code) = match file {
        true => (doc::h1(), doc::h2(), doc::h3(), doc::code()),
        false if chat => (doc::h3(), text::heading(), text::title(), doc::code()),
        false => (text::title(), text::title(), text::title(), text::small()),
    };
    let block = StyleRefinement::default().rounded(radius::ITEM);
    let (mut block, inline) = match chat {
        // The top padding keeps the first line clear of the Copy button.
        true => (
            block
                .font_family(theme::mono(cx))
                .text_size(doc::code())
                .line_height(theme::scale(px(20.)))
                .px(space::LG)
                .pt(space::PAGE)
                .pb(space::MD),
            StyleRefinement::default().font_family(theme::mono(cx)),
        ),
        false => (block, StyleRefinement::default()),
    };
    let rule = t.line;
    let bg = t.panel_bg.blend(t.code);
    let mut table = StyleRefinement::default();
    if chat {
        table.overflow.x = Some(Overflow::Scroll);
        if chat_width > theme::chat::PROSE {
            // Scale the containing width so nested blocks stay inside the column.
            let width = relative(chat_width / theme::chat::PROSE);
            table = table.w(width);
            block = block.w(width);
        }
    }
    TextViewStyle::default()
        .with_foreground(t.fg)
        .with_muted_foreground(t.muted)
        .with_link(t.accent)
        .with_selection(t.text_selection)
        .with_code_background(if chat { t.code_block_bg } else { t.hover })
        .with_border(t.line)
        .with_dark(theme::is_dark(cx))
        .with_heading(move |level| {
            let size = [h1, h2, h3].get(level as usize - 1).copied();
            let s = StyleRefinement::default()
                .text_size(size.unwrap_or(text::title()))
                .font_weight(if chat {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::BOLD
                });
            match file && level <= 2 {
                // List rows ignore margin, so inset shadows place the 1px rule above the gap.
                true => s.pb(space::SM + px(1.) + space::LG).shadow(vec![
                    BoxShadow::new(px(0.), -(space::LG + px(1.)), rule).inset(),
                    BoxShadow::new(px(0.), -space::LG, bg).inset(),
                ]),
                false => s,
            }
        })
        .with_inline_code(HighlightStyle {
            background_color: Some(t.hover),
            ..HighlightStyle::default()
        })
        .with_code_block(block)
        .with_table(table)
        .with_inline_code_style(inline.text_size(code).rounded(radius::LETTER).px(space::XS))
        .with_blockquote_style(
            StyleRefinement::default()
                .border_l(px(3.))
                .border_color(t.line)
                .pl(space::LG),
        )
}

/// Raw HTML whose content a browser does not show, but the kit would as text.
const HIDDEN: &[&str] = &[
    "script", "style", "iframe", "noscript", "template", "svg", "math", "title", "object", "video",
    "audio", "noembed", "noframes", "xmp",
];

/// The text the kit parses: fence languages by the viewer's names, images the rules show as
/// links made links, `HIDDEN` elements dropped, and with `breaks` a lone newline outside code
/// made a hard break.
fn prepare(text: &str, links: &Links, breaks: bool) -> (String, bool) {
    let Ok(root) = markdown::to_mdast(text, &ParseOptions::gfm()) else {
        return (text.into(), false);
    };
    let mut code = vec![];
    let mut wide = false;
    visit(&root, &mut |n| {
        wide |= matches!(n, Node::Code(_) | Node::Table(_));
        if let Node::Code(_) | Node::InlineCode(_) = n
            && let Some(p) = n.position()
        {
            code.push(p.start.offset..p.end.offset);
        }
    });
    let dropped: Vec<_> = hidden(text, &code).collect();
    if !dropped.is_empty() {
        let (mut visible, mut at) = (String::new(), 0);
        for range in dropped {
            visible.push_str(&text[at..range.start]);
            at = range.end;
        }
        visible.push_str(&text[at..]);
        return prepare(&visible, links, breaks);
    }
    let mut defs = HashMap::new();
    visit(&root, &mut |n| {
        if let Node::Definition(d) = n {
            defs.entry(d.identifier.clone()).or_insert(d.url.clone());
        }
    });
    let mut edits = vec![];
    visit(&root, &mut |n| {
        let Some(p) = n.position() else { return };
        let span = p.start.offset..p.end.offset;
        match n {
            Node::Text(_) if breaks => {
                let lines = text[span.clone()].match_indices('\n');
                edits.extend(lines.map(|(i, _)| {
                    let at = span.start + i - text[..span.start + i].ends_with('\r') as usize;
                    (at..at, "\\".to_string())
                }));
            }
            Node::Html(h) if matches!(links, Links::Agent { .. }) => {
                edits.push((span, agent_html(&h.value)));
            }
            Node::Code(c) => edits.extend(fence(text, span, c.lang.as_deref())),
            Node::Image(i) => edits.extend(image_link(links, &i.url, &i.alt, span)),
            Node::ImageReference(r) => {
                let url = defs.get(&r.identifier);
                edits.extend(url.and_then(|url| image_link(links, url, &r.alt, span)));
            }
            _ => {}
        }
    });
    edits.sort_by_key(|e: &(Range<usize>, String)| e.0.start);
    let (mut out, mut at) = (String::with_capacity(text.len()), 0);
    for (range, with) in edits {
        if range.start < at {
            continue;
        }
        out.push_str(&text[at..range.start]);
        out.push_str(&with);
        at = range.end;
    }
    (out + &text[at..], wide)
}

/// `HIDDEN` elements outside code, from their start tag to the end of their end tag.
fn hidden<'a>(text: &'a str, code: &'a [Range<usize>]) -> impl Iterator<Item = Range<usize>> + 'a {
    let lower = text.to_ascii_lowercase();
    let mut at = 0;
    std::iter::from_fn(move || {
        loop {
            let start = at + lower[at..].find('<')?;
            at = start + 1;
            let rest = &lower[at..];
            let Some(tag) = HIDDEN.iter().find(|t| {
                rest.starts_with(**t) && rest[t.len()..].starts_with([' ', '\t', '\n', '/', '>'])
            }) else {
                continue;
            };
            let open_end = at + rest.find('>')? + 1;
            if code.iter().any(|c| c.contains(&start)) {
                continue;
            }
            let close = match lower[..open_end].ends_with("/>") {
                true => Some(open_end),
                false => lower[open_end..].find(&format!("</{tag}")).and_then(|i| {
                    lower[open_end + i..]
                        .find('>')
                        .map(|j| open_end + i + j + 1)
                }),
            };
            if let Some(end) = close {
                at = end;
                return Some(start..end);
            }
        }
    })
}

/// About how much text the kit lays out in a frame.
const PIECE: usize = 4 << 10;

/// `text` cut before top-level blocks into pieces of about `PIECE` bytes, or whole when it has
/// definitions, as the kit resolves references only within a piece.
fn pieces(text: String) -> Vec<String> {
    let Ok(root) = markdown::to_mdast(&text, &ParseOptions::gfm()) else {
        return vec![text];
    };
    let mut defs = false;
    visit(&root, &mut |n| {
        defs |= matches!(n, Node::Definition(_) | Node::FootnoteDefinition(_))
    });
    if defs {
        return vec![text];
    }
    let starts = root.children().into_iter().flatten();
    let starts = starts.filter_map(|n| n.position().map(|p| p.start.offset));
    let (mut pieces, mut at) = (vec![], 0);
    for start in starts {
        if start - at >= PIECE {
            pieces.push(text[at..start].to_string());
            at = start;
        }
    }
    pieces.push(text[at..].to_string());
    pieces
}

fn visit(node: &Node, f: &mut impl FnMut(&Node)) {
    f(node);
    for child in node.children().into_iter().flatten() {
        visit(child, f);
    }
}

/// The fence's language renamed to the one the viewer highlights.
fn fence(text: &str, span: Range<usize>, lang: Option<&str>) -> Option<(Range<usize>, String)> {
    let lang = lang?;
    let name = fence_language(lang).filter(|name| *name != lang)?;
    let line = text[span.clone()].lines().next()?;
    let at = line.find(|c: char| !matches!(c, ' ' | '\t' | '`' | '~'))?;
    let start = span.start + at;
    line[at..]
        .starts_with(lang)
        .then(|| (start..start + lang.len(), name.to_string()))
}

/// An image without a URL goes; one the rules do not load becomes a link, labeled with its alt
/// text or its URL.
fn image_link(
    links: &Links,
    url: &str,
    alt: &str,
    span: Range<usize>,
) -> Option<(Range<usize>, String)> {
    if url.is_empty() {
        return Some((span, String::new()));
    }
    if image_url(links, url).is_some() {
        return None;
    }
    Some((span, link(alt, &resolve_url(url, links))))
}

/// A link to `href`, labeled `label` or else `href`.
fn link(label: &str, href: &str) -> String {
    let label = if label.is_empty() { href } else { label };
    let label: String = label
        .chars()
        .flat_map(|c| {
            c.is_ascii_punctuation()
                .then_some('\\')
                .into_iter()
                .chain([c])
        })
        .collect();
    let href = href.replace('<', "%3C").replace('>', "%3E");
    format!("[{label}](<{href}>)")
}

/// Raw HTML as text, each `<img>` a link to its source.
fn agent_html(html: &str) -> String {
    let escape = |s: &str| s.replace('<', "&lt;").replace('>', "&gt;");
    let lower = html.to_ascii_lowercase();
    let (mut out, mut at, mut from) = (String::new(), 0, 0);
    while let Some(start) = lower[from..].find("<img").map(|i| from + i) {
        from = start + 4;
        if !lower[from..].starts_with(|c: char| c.is_whitespace() || c == '/' || c == '>') {
            continue;
        }
        let Some(end) = lower[start..].find('>').map(|i| start + i + 1) else {
            break;
        };
        let tag = &html[start..end];
        out += &escape(&html[at..start]);
        if let Some(src) = attr(tag, "src").filter(|s| !s.is_empty()) {
            out += &link(attr(tag, "alt").unwrap_or_default(), src);
        }
        (at, from) = (end, end);
    }
    out + &escape(&html[at..])
}

/// A tag's attribute value, quoted or not.
fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let lower = tag.to_ascii_lowercase();
    lower.match_indices(name).find_map(|(i, _)| {
        lower[..i].ends_with(char::is_whitespace).then_some(())?;
        let rest = lower[i + name.len()..].trim_start().strip_prefix('=')?;
        let value = &tag[tag.len() - rest.trim_start().len()..];
        match value.chars().next()? {
            q @ ('"' | '\'') => value[1..].split(q).next(),
            _ => value.split(|c: char| c.is_whitespace() || c == '>').next(),
        }
    })
}

/// Where an image loads from: a data or https URL, or a path in the repo; None when it does not.
fn image_url(links: &Links, url: &str) -> Option<String> {
    let secure = |u: &str| {
        let u = u.to_ascii_lowercase();
        u.starts_with("https:") || u.starts_with("data:")
    };
    match links {
        Links::Agent { .. } => None,
        Links::Repo { path, .. } if !has_scheme(url) => repo_path(url, path),
        Links::Repo { .. } => secure(url).then(|| url.into()),
        Links::Loose { path } => {
            (secure(url) || loose_image_path(url, path).is_some()).then(|| url.into())
        }
        Links::Forge {
            project_url,
            gitlab,
            ..
        } => {
            let url = resolve_url(url, links);
            let upload = format!("{}/uploads/", project_url.trim_end_matches('/'));
            (secure(&url) && !(*gitlab && url.starts_with(&upload))).then_some(url)
        }
    }
}

/// Web images load a few at a time on threads of their own, so a slow host cannot hold core's
/// pool.
fn web_image(cx: &App, url: String) -> Task<Fetched> {
    type Job = (String, Option<ImageFetch>, oneshot::Sender<Fetched>);
    static QUEUE: OnceLock<mpsc::Sender<Job>> = OnceLock::new();
    let queue = QUEUE.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        let config = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(10)));
        let agent = ureq::Agent::new_with_config(config.build());
        for _ in 0..4 {
            let (rx, agent) = (rx.clone(), agent.clone());
            let work = move || {
                loop {
                    let job = rx.lock().map(|rx| rx.recv());
                    let Ok(Ok((url, fetch, tx))) = job else {
                        return;
                    };
                    tx.send(fetch.map_or_else(|| get(&agent, &url), |f| f.0(&url)))
                        .ok();
                }
            };
            thread::Builder::new()
                .name("images".into())
                .spawn(work)
                .ok();
        }
        tx
    });
    let (tx, rx) = oneshot::channel();
    queue.send((url, cx.try_global().cloned(), tx)).ok();
    cx.foreground_executor()
        .spawn(async move { rx.await.ok().flatten() })
}

fn get(agent: &ureq::Agent, url: &str) -> Option<Arc<Image>> {
    let mut response = agent.get(url).call().ok()?;
    let mime = response.body().mime_type()?.to_string();
    let bytes = response
        .body_mut()
        .with_config()
        .limit(5 << 20)
        .read_to_vec()
        .ok()?;
    Some(Arc::new(Image::from_bytes(
        ImageFormat::from_mime_type(&mime)?,
        bytes,
    )))
}

/// A base64 or percent-encoded data URL's image.
pub(crate) fn data_image(url: &str) -> Option<Arc<Image>> {
    let (head, data) = url.get(5..)?.split_once(',')?;
    let bytes = match head.strip_suffix(";base64") {
        Some(_) => base64::engine::general_purpose::STANDARD
            .decode(data)
            .ok()?,
        None => percent_decode_str(data).collect(),
    };
    let mime = head.split(';').next()?;
    Some(Arc::new(Image::from_bytes(
        ImageFormat::from_mime_type(mime)?,
        bytes,
    )))
}

fn is_web(url: &str) -> bool {
    let url = url.to_ascii_lowercase();
    url.starts_with("http://") || url.starts_with("https://")
}

fn has_scheme(url: &str) -> bool {
    let scheme = url.split_once(':').map(|(s, _)| s);
    url.starts_with("//")
        || scheme.is_some_and(|s| {
            s.starts_with(|c: char| c.is_ascii_alphabetic())
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
        })
}

enum AgentFile {
    Repo(Location),
    External(PathBuf),
}

fn network_path(path: &[u8]) -> bool {
    matches!(path, [b'/' | b'\\', b'/' | b'\\', ..]) || path.starts_with(br"\??\")
}

#[cfg(windows)]
fn unsafe_windows_path(path: &Path) -> bool {
    use std::io::ErrorKind;

    let Ok(path) = std::path::absolute(path) else {
        return true;
    };
    if network_path(path.as_os_str().as_encoded_bytes()) {
        return true;
    }
    // Preserve dots and spaces at the end of intermediate names.
    let mut verbatim = OsString::from(r"\\?\");
    verbatim.push(path);
    let path = Path::new(&verbatim).components().as_path();
    let prefixes: Vec<_> = path.ancestors().collect();
    for prefix in prefixes.into_iter().rev() {
        match prefix.symlink_metadata() {
            // Windows reports junctions as symlinks here.
            Ok(meta) if meta.is_symlink() => return true,
            Ok(_) => {}
            Err(e) => return e.kind() != ErrorKind::NotFound,
        }
    }
    false
}

fn local_path(url: &str) -> Option<PathBuf> {
    let bytes: Vec<_> = percent_decode_str(url).collect();
    if bytes.is_empty() || bytes.contains(&0) {
        return None;
    }
    let path = if url
        .get(..7)
        .is_some_and(|s| s.eq_ignore_ascii_case("file://"))
    {
        let (host, _) = url[7..].split_once('/')?;
        if (!host.is_empty() && !host.eq_ignore_ascii_case("localhost"))
            || network_path(&bytes[7 + host.len()..])
        {
            return None;
        }
        let uri = Url::parse(url).ok()?;
        if uri.has_host() {
            return None;
        }
        uri.to_file_path().ok()?
    } else {
        #[cfg(unix)]
        let path = {
            use std::os::unix::ffi::OsStringExt;
            PathBuf::from(OsString::from_vec(bytes))
        };
        #[cfg(not(unix))]
        let path = PathBuf::from(String::from_utf8(bytes).ok()?);
        if has_scheme(url) && !path.is_absolute() {
            return None;
        }
        path
    };
    (!network_path(path.as_os_str().as_encoded_bytes())).then_some(path)
}

fn review_path(path: &Path) -> Option<OsString> {
    let mut parts = Vec::new();
    for part in path.components() {
        match part {
            Component::Normal(name) => parts.push(name),
            Component::CurDir => {}
            Component::ParentDir if parts.pop().is_some() => {}
            _ => return None,
        }
    }
    Some(parts.join(OsStr::new("/")))
}

fn agent_path(url: &str) -> Option<(PathBuf, Option<u32>)> {
    let (url, anchor) = url.split_once('#').unwrap_or((url, ""));
    let line = anchor.strip_prefix('L').and_then(|n| n.parse().ok());
    let (url, suffix) = url
        .rsplit_once(':')
        .and_then(|(path, n)| n.parse().ok().map(|line| (path, Some(line))))
        .unwrap_or((url, None));
    Some((local_path(url)?, line.or(suffix)))
}

fn resolve_in_repos(path: &Path, repos: &[(Option<String>, String)]) -> Option<PathBuf> {
    if path.is_absolute() {
        return None;
    }
    let clean: PathBuf = path
        .components()
        .skip_while(|c| matches!(c, Component::CurDir))
        .collect();
    let try_repo = |repo: &str, rel: &Path| -> Option<PathBuf> {
        if network_path(repo.as_bytes()) {
            return None;
        }
        let root = Path::new(repo);
        #[cfg(windows)]
        if unsafe_windows_path(root) {
            return None;
        }
        let root = os::canonical(root).ok()?;
        let candidate = root.join(rel);
        if network_path(candidate.as_os_str().as_encoded_bytes()) {
            return None;
        }
        #[cfg(windows)]
        if unsafe_windows_path(&candidate) {
            return None;
        }
        let real = os::canonical(&candidate).ok()?;
        (!network_path(real.as_os_str().as_encoded_bytes())
            && real.is_file()
            && real.starts_with(&root))
        .then_some(real)
    };
    for (name, repo) in repos {
        if let Some(rest) = name
            .as_deref()
            .filter(|n| !n.is_empty())
            .and_then(|n| clean.strip_prefix(n).ok())
            .filter(|r| !r.as_os_str().is_empty())
            && let Some(real) = try_repo(repo, rest)
        {
            return Some(real);
        }
    }
    let mut parts = clean.components();
    if let Some(Component::Normal(first)) = parts.next() {
        let rest = parts.as_path();
        if !rest.as_os_str().is_empty() {
            for (_, repo) in repos {
                if Path::new(repo).file_name() == Some(first)
                    && let Some(real) = try_repo(repo, rest)
                {
                    return Some(real);
                }
            }
        }
    }
    for (_, repo) in repos {
        if let Some(real) = try_repo(repo, &clean) {
            return Some(real);
        }
    }
    None
}

#[cfg(test)]
fn agent_file(
    url: &str,
    folder: &Path,
    repos: &[String],
    review: Option<(&AppState, &str)>,
) -> CoreResult<Option<AgentFile>> {
    let named: Vec<_> = repos.iter().map(|r| (None, r.clone())).collect();
    agent_file_in(url, folder, &named, review)
}

fn agent_file_in(
    url: &str,
    folder: &Path,
    repos: &[(Option<String>, String)],
    review: Option<(&AppState, &str)>,
) -> CoreResult<Option<AgentFile>> {
    let Some((path, line)) = agent_path(url) else {
        return Ok(None);
    };
    let location = |repo, rev, path| {
        AgentFile::Repo(Location {
            repo,
            rev,
            path,
            line,
            doc: None,
        })
    };
    if let Some((core, rev)) = review
        && let Some(relative) = review_path(&path)
    {
        if network_path(folder.as_os_str().as_encoded_bytes()) {
            return Ok(None);
        }
        #[cfg(windows)]
        if unsafe_windows_path(folder) {
            return Ok(None);
        }
        if let (Some(repo), Some(path)) = (folder.to_str(), relative.to_str())
            && revision_file(&core.env(), folder, rev, path)?
        {
            return Ok(Some(location(
                repo.to_owned(),
                Some(rev.to_owned()),
                path.to_owned(),
            )));
        }
        return Err(Error::Other(format!(
            "File not found at {rev}: {}",
            path.display()
        )));
    }

    let direct = folder.join(&path);
    if network_path(direct.as_os_str().as_encoded_bytes()) {
        return Ok(None);
    }
    #[cfg(windows)]
    if unsafe_windows_path(&direct) {
        return Ok(None);
    }
    let real = match os::canonical(&direct) {
        Ok(real) => real,
        Err(e) => match resolve_in_repos(&path, repos) {
            Some(real) => real,
            None => return Err(Error::Other(format!("{}: {e}", direct.display()))),
        },
    };
    if network_path(real.as_os_str().as_encoded_bytes()) {
        return Ok(None);
    }
    if !real.is_file() {
        return Err(Error::Other(format!("Not a file: {}", direct.display())));
    }
    let repo = repos
        .iter()
        .filter_map(|(_, repo)| {
            if network_path(repo.as_bytes()) {
                return None;
            }
            let root = Path::new(repo);
            #[cfg(windows)]
            if unsafe_windows_path(root) {
                return None;
            }
            let root = os::canonical(root).ok()?;
            let relative = real.strip_prefix(&root).ok()?;
            let path = slashed(relative.to_str()?);
            working_file(&root, &path).then_some((repo, path, relative.components().count()))
        })
        .min_by_key(|(_, _, depth)| *depth);
    Ok(Some(match repo {
        Some((repo, path, _)) => location(repo.clone(), None, path),
        None => AgentFile::External(real),
    }))
}

fn is_data(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(OsStr::to_str)
        .map(str::to_ascii_lowercase);
    matches!(
        ext.as_deref(),
        Some("json" | "jsonl" | "txt" | "md" | "csv" | "tsv" | "log" | "yaml" | "yml" | "toml")
            | Some("xml" | "png" | "jpg" | "jpeg" | "gif" | "webp" | "pdf")
            | Some("xlsx" | "xls" | "docx" | "doc" | "pptx")
            | Some("odt" | "ods" | "rtf" | "numbers" | "pages" | "key")
    )
}

fn open_agent_link(url: &str, folder: &Path, rev: Option<String>, cx: &mut App) -> Task<()> {
    let workspace = Workspace::get(cx);
    let origin = (
        workspace.scope().id().clone(),
        workspace.session_id().to_owned(),
    );
    let repos: Vec<_> = workspace
        .session_repos()
        .iter()
        .chain(workspace.repos())
        .map(|r| (Some(r.name.clone()), r.path.clone()))
        .collect();
    let (url, folder) = (url.to_owned(), folder.to_owned());
    let core = kernel::core(cx).clone();
    let job = blocking::run(cx, move || {
        agent_file_in(
            &url,
            &folder,
            &repos,
            rev.as_deref().map(|rev| (&*core, rev)),
        )
    });
    cx.spawn(async move |cx| {
        let result = job.await;
        let external = cx.update(|cx| {
            let current = Workspace::get(cx);
            if (current.scope().id(), current.session_id()) != (&origin.0, origin.1.as_str()) {
                return None;
            }
            match result {
                Ok(Some(AgentFile::Repo(loc))) => open(cx, loc),
                Ok(Some(AgentFile::External(path))) => {
                    return Some(blocking::run(cx, move || {
                        if is_data(&path) {
                            os::open_path(&path)
                        } else {
                            os::reveal_path(&path)
                        }
                    }));
                }
                Ok(None) => {}
                Err(e) => link_error(e, cx),
            }
            None
        });
        if let Some(job) = external
            && let Err(e) = job.await
        {
            cx.update(|cx| link_error(e, cx));
        }
    })
}

pub(super) fn link_error(error: Error, cx: &mut App) {
    Activity::global(cx).update(cx, |a, cx| {
        a.notify(
            Notice {
                level: Level::Error,
                title: "Could not open file link".into(),
                body: Some(error.to_string()),
                ..Notice::default()
            },
            cx,
        );
    });
}

fn repo_path(url: &str, from: &str) -> Option<String> {
    let mut base = Url::parse("file:///").ok()?;
    base.path_segments_mut()
        .ok()?
        .pop_if_empty()
        .extend(from.split('/'));
    let joined = base.join(url).ok()?;
    if joined.has_host() || network_path(url.as_bytes()) {
        return None;
    }
    let path = joined.path().strip_prefix('/')?;
    let path = percent_decode_str(path).decode_utf8().ok()?;
    let relative = Path::new(path.as_ref())
        .components()
        .all(|part| matches!(part, Component::Normal(name) if name != ".git"));
    (!path.is_empty() && !network_path(path.as_bytes()) && relative).then(|| path.into_owned())
}

fn loose_path(url: &str, from: &Path) -> Option<PathBuf> {
    if url.is_empty() || has_scheme(url) || network_path(url.as_bytes()) {
        return None;
    }
    let joined = Url::from_file_path(from).ok()?.join(url).ok()?;
    let path = joined.to_file_path().ok()?;
    (!joined.has_host() && !network_path(path.as_os_str().as_encoded_bytes())).then_some(path)
}

fn loose_image_path(url: &str, from: &Path) -> Option<String> {
    let path = loose_path(url, from)?;
    Some(slashed(path.strip_prefix(from.parent()?).ok()?.to_str()?))
}

/// GitLab uploads under the project, other root-relative URLs under the base URL, relative ones
/// against the project; repo files keep theirs.
fn resolve_url(url: &str, links: &Links) -> String {
    let Links::Forge {
        project_url,
        base_url,
        gitlab,
    } = links
    else {
        return url.into();
    };
    let project = project_url.trim_end_matches('/');
    if has_scheme(url) || url.starts_with('#') {
        return url.into();
    }
    if url.starts_with('/') {
        let uploads = *gitlab && url.starts_with("/uploads/");
        return format!("{}{url}", if uploads { project } else { base_url });
    }
    let joined = Url::parse(&format!("{project}/")).and_then(|base| base.join(url));
    joined.map_or_else(|_| url.into(), String::from)
}

/// GitHub's anchor for a heading.
fn slug(text: &str) -> String {
    let kept = text.trim().to_lowercase();
    let kept = kept
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace() || "_-".contains(*c));
    kept.map(|c| if c.is_whitespace() { '-' } else { c })
        .collect()
}

/// The first heading whose slug is `id`: its top-level block, a row of the kit's list, and its
/// source range.
fn heading(source: &str, id: &str) -> Option<(usize, Range<usize>)> {
    // The kit's options, so the blocks are its rows.
    let mut options = ParseOptions::gfm();
    options.constructs.math_text = true;
    options.constructs.math_flow = true;
    let root = markdown::to_mdast(source, &options).ok()?;
    root.children()?.iter().enumerate().find_map(|(i, block)| {
        let mut found = None;
        visit(block, &mut |n| {
            if let Node::Heading(_) = n
                && found.is_none()
                && slug(&n.to_string()) == id
            {
                found = n.position().map(|p| (i, p.start.offset..p.end.offset));
            }
        });
        found
    })
}

pub(crate) fn is_markdown(path: &str) -> bool {
    let path = path.to_lowercase();
    path.ends_with(".md") || path.ends_with(".markdown")
}

#[cfg(test)]
mod tests {
    use super::*;
    use detached_core::api;
    use gpui_kit::TestAppContext;

    fn prepare(text: &str, links: &Links, breaks: bool) -> String {
        super::prepare(text, links, breaks).0
    }

    fn repo(path: &str) -> Links {
        Links::Repo {
            repo: "/r".into(),
            rev: None,
            path: path.into(),
        }
    }

    fn agent() -> Links {
        Links::Agent {
            folder: "/r".into(),
            rev: None,
        }
    }

    fn gitlab() -> Links {
        Links::Forge {
            project_url: "https://git.example.com/gitlab/group/app".into(),
            base_url: "https://git.example.com/gitlab".into(),
            gitlab: true,
        }
    }

    fn github() -> Links {
        Links::Forge {
            project_url: "https://github.com/owner/app".into(),
            base_url: "https://github.com".into(),
            gitlab: false,
        }
    }

    /// The text the kit renders for `md`, as plain copy has it.
    fn rendered(md: &str, cx: &mut TestAppContext) -> String {
        cx.update(gpui_kit::init);
        let state = cx.new(|cx| TextViewState::markdown(md, cx));
        cx.run_until_parked();
        state.read_with(cx, |s, _| s.rendered_text().as_str().to_string())
    }

    #[test]
    fn marks_code_languages_and_mermaid_blocks() {
        let md = "```ts title\nconst a = \"<b>\"\n```\n\n```mermaid\ngraph TD; A-->B\n```\n\n```\nplain\n```";
        let p = prepare(md, &repo("a.md"), false);
        assert_eq!(p, md.replace("```ts", "```typescript"));
        let root = markdown::to_mdast(&p, &ParseOptions::gfm()).unwrap();
        let blocks = root.children().unwrap().iter().filter_map(mermaid_block);
        let blocks: Vec<_> = blocks.map(|n| n.as_text().to_string()).collect();
        assert_eq!(blocks, ["graph TD; A-->B"]);
        let tags = [
            "ts",
            "TypeScript",
            "shell",
            "py",
            "Dockerfile",
            "mermaid",
            "",
        ];
        assert_eq!(
            tags.map(fence_language),
            [
                Some("typescript"),
                Some("typescript"),
                Some("bash"),
                Some("python"),
                Some("dockerfile"),
                None,
                None
            ]
        );
        assert!(mermaid("graph TD; A-->B", true).is_ok());
        let error = mermaid("graph TD; A-->", false).unwrap_err();
        assert!(error.contains("invalid flowchart edge syntax"), "{error}");
    }

    #[gpui_kit::test]
    fn keeps_task_list_checkboxes_and_drops_other_inputs(cx: &mut TestAppContext) {
        let md = "- [x] done\n- [ ] todo\n\n<input type=\"text\" value=\"x\">";
        assert_eq!(prepare(md, &repo("a.md"), false), md);
        let mut boxes = vec![];
        let root = markdown::to_mdast(md, &ParseOptions::gfm()).unwrap();
        visit(&root, &mut |n| {
            if let Node::ListItem(item) = n {
                boxes.push(item.checked);
            }
        });
        assert_eq!(boxes, [Some(true), Some(false)], "the kit draws these");
        let text = rendered(md, cx);
        assert_eq!(text.trim_end(), "done\ntodo", "the boxes are no text");
    }

    #[test]
    fn agent_drops_hidden_html_before_escaping() {
        let links = agent();
        assert_eq!(prepare("<script>hidden</script>", &links, false), "");
        assert_eq!(
            prepare("<div>visible<script>hidden</script></div>", &links, false),
            "&lt;div&gt;visible&lt;/div&gt;"
        );
        assert_eq!(
            prepare("`<script>hidden</script>`", &links, false),
            "`<script>hidden</script>`"
        );
    }

    #[test]
    fn agent_images_are_links_and_never_load() {
        let links = agent();
        for url in [
            "https://example.invalid/a.png",
            "http://example.invalid/a.png",
            "data:image/png;base64,abc",
            "a.png",
        ] {
            assert_eq!(image_url(&links, url), None);
        }
        let source = "![inline](https://example.invalid/a.png)\n\n![reference][r]\n\n[r]: https://example.invalid/b.png\n\n<img src=\"https://example.invalid/c.png\">";
        let text = prepare(source, &links, true);
        assert!(!text.contains("!["), "{text}");
        assert!(!text.contains("<img"), "{text}");
        assert!(text.contains("https://example.invalid/a.png"));
        let html = [
            (
                "<p><img alt=\"a b\" src='https://x/a.png'/></p>",
                r"&lt;p&gt;[a b](<https://x/a.png>)&lt;/p&gt;",
            ),
            ("<IMG\nSRC=//x/b.png>", r"[\/\/x\/b\.png](<//x/b.png>)"),
            ("<img src=\"\"><imgur srcset=x>", "&lt;imgur srcset=x&gt;"),
        ];
        for (raw, want) in html {
            assert_eq!(agent_html(raw), want, "{raw}");
        }
    }

    #[test]
    fn agent_file_links_resolve_in_the_deepest_repo_and_keep_the_line() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let folder = repo.join("docs");
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("a b.txt");
        std::fs::write(&file, "text").unwrap();
        std::fs::write(folder.join("Dockerfile"), "text").unwrap();
        let repos = [dir.path(), &repo].map(|p| p.to_str().unwrap().to_owned());
        let uri = Url::from_file_path(&file).unwrap();
        let localhost = uri.as_str().replacen("file://", "file://localhost", 1);
        let urls = [
            ("a%20b.txt:2".into(), "a b.txt", 2),
            (format!("{}#L3", file.display()), "a b.txt", 3),
            (format!("{uri}#L4"), "a b.txt", 4),
            (format!("{uri}:5"), "a b.txt", 5),
            ("Dockerfile:6".into(), "Dockerfile", 6),
            (format!("{localhost}#L7"), "a b.txt", 7),
        ];
        for (url, path, line) in urls {
            let Some(AgentFile::Repo(loc)) = agent_file(&url, &folder, &repos, None).unwrap()
            else {
                panic!("{url} should open in the repo");
            };
            assert_eq!(loc.repo, repos[1]);
            assert_eq!(loc.path, format!("docs/{path}"));
            assert_eq!(loc.line, Some(line));
        }
    }

    #[test]
    fn agent_file_links_match_multi_segment_repo_names() {
        let dir = tempfile::tempdir().unwrap();
        let api = dir.path().join("group/api");
        let web = dir.path().join("group/web");
        std::fs::create_dir_all(&api).unwrap();
        std::fs::create_dir_all(&web).unwrap();
        std::fs::write(api.join("shared.txt"), "api").unwrap();
        std::fs::write(web.join("shared.txt"), "web").unwrap();
        let api_str = os::canonical(&api).unwrap().to_str().unwrap().to_owned();
        let web_str = os::canonical(&web).unwrap().to_str().unwrap().to_owned();
        let repos = vec![
            (Some("group/api".into()), api_str.clone()),
            (Some("group/web".into()), web_str.clone()),
        ];
        let Some(AgentFile::Repo(loc)) =
            agent_file_in("group/web/shared.txt#L2", dir.path(), &repos, None).unwrap()
        else {
            panic!("multi-segment prefixed link should resolve to group/web");
        };
        assert_eq!(loc.repo, web_str);
        assert_eq!(loc.path, "shared.txt");
        assert_eq!(loc.line, Some(2));
    }

    #[test]
    fn agent_file_links_distinguish_external_missing_and_unsupported_targets() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        let file = dir.path().join("repo-outside.json");
        std::fs::write(&file, "{}").unwrap();
        let repos = [repo.to_str().unwrap().to_owned()];
        let Some(AgentFile::External(path)) =
            agent_file("../repo-outside.json", &repo, &repos, None).unwrap()
        else {
            panic!("the file should open externally");
        };
        assert_eq!(path, os::canonical(&file).unwrap());
        assert!(agent_file("missing.json", &repo, &repos, None).is_err());
        for url in [
            "",
            "#heading",
            "javascript:alert(1)",
            "//host/file",
            "file://host/file",
        ] {
            assert!(
                agent_file(url, &repo, &repos, None).unwrap().is_none(),
                "{url}"
            );
        }
    }

    #[test]
    fn agent_file_links_open_external_documents_as_data() {
        for ext in [
            "json", "XLSX", "xls", "docx", "doc", "pptx", "odt", "ods", "rtf", "numbers", "pages",
            "key",
        ] {
            assert!(is_data(&Path::new("report").with_extension(ext)), "{ext}");
        }
        for ext in ["exe", "bat", "cmd", "ps1", "sh", "app"] {
            assert!(!is_data(&Path::new("report").with_extension(ext)), "{ext}");
        }
    }

    #[test]
    fn agent_file_links_reject_network_paths_during_parsing() {
        for url in [
            r"\\host.invalid\share\file.txt",
            r"/\host.invalid/share/file.txt",
            "//host.invalid/share/file.txt",
            "%5c%5Chost.invalid%5cshare%5cfile.txt",
            "%2F%2fhost.invalid/share/file.txt",
            "file://host.invalid/share/file.txt",
            "file://localhost//host.invalid/share/file.txt",
            "file://localhost/%5chost.invalid/share/file.txt",
            "FILE:////host.invalid/share/file.txt",
            "file:///%5chost.invalid/share/file.txt",
            "file:///%2Fhost.invalid/share/file.txt",
            r"\\?\C:\file.txt",
            r"\\.\C:\file.txt",
        ] {
            assert!(local_path(url).is_none(), "{url}");
        }
    }

    #[test]
    fn agent_file_links_refuse_directory_links_on_windows() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("report.json"), "{}").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, dir.path().join("alias")).unwrap();
        #[cfg(windows)]
        assert!(
            std::process::Command::new("cmd")
                .args(["/D", "/C", "mklink", "/J", "alias", "target"])
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success()
        );
        let file = agent_file("alias/report.json", dir.path(), &[], None).unwrap();
        assert_eq!(file.is_none(), cfg!(windows));
        let repos = [dir.path().join("alias").to_str().unwrap().to_owned()];
        let file = agent_file("target/report.json", dir.path(), &repos, None)
            .unwrap()
            .unwrap();
        assert_eq!(matches!(file, AgentFile::Repo(_)), cfg!(unix));
    }

    #[test]
    fn agent_file_links_treat_nested_checkouts_and_git_metadata_as_external() {
        let sb = detached_core::git::testutil::Sandbox::new();
        let repo = sb.dir.path();
        sb.git(repo, &["init", "-q"]);
        let nested = repo.join("nested");
        std::fs::create_dir(&nested).unwrap();
        sb.git(&nested, &["init", "-q"]);
        std::fs::write(nested.join("README.md"), "nested").unwrap();
        let repos = [repo.to_str().unwrap().to_owned()];
        for url in ["nested/README.md", ".git/config"] {
            let Some(AgentFile::External(path)) = agent_file(url, repo, &repos, None).unwrap()
            else {
                panic!("{url} should use external handling");
            };
            assert_eq!(path, os::canonical(&repo.join(url)).unwrap());
        }
    }

    #[test]
    fn agent_file_links_never_substitute_non_utf8_filename_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        let uri = Url::from_directory_path(repo).unwrap();
        let encoded_uri = format!("{uri}a%FF.txt");
        let urls = ["a%FF.txt", &encoded_uri];
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let name = OsStr::from_bytes(b"a\xff.txt");
            std::fs::write(repo.join("a\u{fffd}.txt"), "different").unwrap();
            let repos = [repo.to_str().unwrap().to_owned()];
            for url in urls {
                assert_eq!(local_path(url).unwrap().file_name(), Some(name));
                assert!(agent_file(url, repo, &repos, None).is_err());
            }
            #[cfg(not(target_os = "macos"))]
            {
                let original = repo.join(name);
                std::fs::write(&original, "original").unwrap();
                for url in urls {
                    let Some(AgentFile::External(path)) =
                        agent_file(url, repo, &repos, None).unwrap()
                    else {
                        panic!("{url} must preserve the original native filename");
                    };
                    assert_eq!(path, os::canonical(&original).unwrap());
                }
            }
        }
        #[cfg(not(unix))]
        for url in urls {
            assert!(local_path(url).is_none(), "{url}");
        }
    }

    #[test]
    fn agent_file_links_use_the_review_tree_for_relative_paths() {
        let sb = detached_core::git::testutil::Sandbox::new();
        let repo = sb.dir.path();
        sb.git(repo, &["init", "-q"]);
        let rev = sb.commit(repo, "reviewed.txt", "reviewed", "review");
        std::fs::rename(repo.join("reviewed.txt"), repo.join("local.txt")).unwrap();
        let review = Some((&sb.state, rev.as_str()));
        let Some(AgentFile::Repo(loc)) =
            agent_file("./docs/../reviewed.txt:7", repo, &[], review).unwrap()
        else {
            panic!("the file should open from the review tree");
        };
        assert_eq!(loc.rev, Some(rev.clone()));
        assert_eq!(loc.path, "reviewed.txt");
        assert_eq!(loc.line, Some(7));
        let error = agent_file("local.txt", repo, &[], review).err().unwrap();
        assert!(error.to_string().contains("local.txt"));
    }

    #[gpui_kit::test]
    fn agent_file_links_leave_the_new_session_preview_alone(cx: &mut TestAppContext) {
        use detached_core::git::testutil::Sandbox;
        use kernel::doc::Doc;
        use kernel::workspace::Event;

        let sb = Sandbox::new();
        let repo = sb.path("repo");
        std::fs::create_dir(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        sb.commit(&repo, "README.md", "readme", "initial");
        api::add_folder(&sb.state, None, repo.to_str().unwrap().into()).unwrap();
        api::assign_ids(&sb.state).unwrap();
        let ready = cx.update(|cx| {
            kernel::init(Arc::new(sb.state), cx);
            let (tx, rx) = oneshot::channel();
            let mut tx = Some(tx);
            cx.subscribe(&Workspace::global(cx), move |_, event, _| {
                if matches!(event, Event::Switched)
                    && let Some(tx) = tx.take()
                {
                    tx.send(()).unwrap();
                }
            })
            .detach();
            rx
        });
        cx.executor().allow_parking();
        cx.foreground_executor().block_test(ready).unwrap();
        let preview = Doc::from(Location {
            repo: repo.display().to_string(),
            path: "preview.txt".into(),
            rev: None,
            line: None,
            doc: None,
        });
        let job = cx.update(|cx| {
            let w = Workspace::get(cx);
            assert_eq!(w.repos().len(), 1);
            let ws = w.id().unwrap().to_owned();
            let other = serde_json::from_value(serde_json::json!({
                "id": "other", "name": "Other", "members": [], "created": 0
            }))
            .unwrap();
            let job = open_agent_link("README.md", &repo, None, cx);
            Workspace::global(cx).update(cx, |w, cx| {
                w.session_adopted(&ws, other, cx);
                assert_eq!(w.session_id(), "other");
                w.set_shown(Some(preview.clone()), cx);
            });
            job
        });
        cx.foreground_executor().block_test(job);
        cx.read(|cx| assert_eq!(Workspace::get(cx).shown(), Some(&preview)));
    }

    #[test]
    fn loose_markdown_resolves_links_and_keeps_inline_images_in_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("docs");
        let path = folder.join("guide.md");
        assert_eq!(
            loose_path("img/a%20b.svg", &path),
            Some(folder.join("img/a b.svg"))
        );
        assert_eq!(
            loose_path("../other.md", &path),
            Some(dir.path().join("other.md"))
        );
        let links = Links::Loose { path };
        assert_eq!(
            image_url(&links, "img/a%20b.svg").as_deref(),
            Some("img/a%20b.svg")
        );
        assert_eq!(image_url(&links, "../a.svg"), None);
        assert_eq!(image_url(&links, "//example.com/a.svg"), None);
        assert_eq!(image_url(&links, "file:///a.svg"), None);
    }

    #[test]
    fn loads_relative_images_from_the_repo_and_links_insecure_ones() {
        let md = "![a](img/a.png) ![b](/b.svg) ![c](https://x/c.png) ![d](http://x/d.png) ![e](../e.gif)";
        let links = repo("docs/README.md");
        let want = md.replace("![d](http://x/d.png)", "[d](<http://x/d.png>)");
        assert_eq!(prepare(md, &links, false), want);
        let urls = [
            "img/a.png",
            "/b.svg",
            "https://x/c.png",
            "http://x/d.png",
            "../e.gif",
        ];
        let urls = urls.map(|u| image_url(&links, u));
        let want = ["docs/img/a.png", "b.svg", "https://x/c.png", "", "e.gif"];
        assert_eq!(urls, want.map(|u| (!u.is_empty()).then(|| u.to_string())));
        assert_eq!(
            prepare("![](http://x/a_b.png) ![]()", &links, false),
            r"[http\:\/\/x\/a\_b\.png](<http://x/a_b.png>) "
        );
        let svg = data_image("data:image/svg+xml;base64,PHN2Zy8+").unwrap();
        assert_eq!(
            (svg.format, &svg.bytes[..]),
            (ImageFormat::Svg, &b"<svg/>"[..])
        );
        let svg = data_image("data:image/svg+xml,%3Csvg%2F%3E").unwrap();
        assert_eq!(&svg.bytes[..], b"<svg/>");
    }

    #[test]
    fn resolves_repo_links_and_heading_anchors() {
        assert_eq!(
            repo_path("b.md#part", "docs/a.md").as_deref(),
            Some("docs/b.md")
        );
        assert_eq!(
            repo_path("b.md", "docs/a#b%2Fc/guide.md").as_deref(),
            Some("docs/a#b%2Fc/b.md")
        );
        assert_eq!(
            repo_path("../src/x%20y.ts?plain=1", "docs/a.md").as_deref(),
            Some("src/x y.ts")
        );
        assert_eq!(
            repo_path("/LICENSE", "docs/deep/a.md").as_deref(),
            Some("LICENSE")
        );
        assert_eq!(slug(" Install & Run: v2_beta "), "install--run-v2_beta");
        assert_eq!(slug("Привет, мир"), "привет-мир");
        let md = "# Guide\n\ntext\n\n## Install & Run\n";
        assert_eq!(heading(md, "install--run"), Some((2, 15..31)));
        assert_eq!(heading(md, "nope"), None);
    }

    #[test]
    fn repo_markdown_paths_reject_decoded_network_prefixes_and_invalid_utf8() {
        for url in [
            r"\\localhost\share\file.txt",
            "/%2f%2fhost/share/file.txt",
            "a%ff.txt",
        ] {
            assert!(repo_path(url, "docs/a.md").is_none(), "{url}");
        }
    }

    #[gpui_kit::test]
    fn strips_script_handlers_style_forms_and_frames(cx: &mut TestAppContext) {
        let md = [
            r#"<script>alert(1)</script><img src="https://x/a.png" onerror="alert(1)">"#,
            r#"<p style="color:red" onclick="alert(1)">hi</p><style>body{}</style>"#,
            r#"<form action="https://x"><input name="a"><button>go</button></form><iframe src="https://x">frame</iframe>"#,
            r#"<map><area href="https://x"></map><a href="javascript:alert(1)">js</a> and <script>alert(2)</script><svg/>"#,
        ]
        .join("\n");
        let p = prepare(&md, &github(), true);
        assert!(
            !p.contains("<script") && !p.contains("<style") && !p.contains("<iframe"),
            "{p}"
        );
        assert!(p.contains(r#"<img src="https://x/a.png""#), "{p}");
        assert!(image_url(&github(), "https://x/a.png").is_some());
        let text = rendered(&p, cx);
        for gone in ["alert", "body", "frame"] {
            assert!(!text.contains(gone), "{gone} in {text:?}");
        }
        assert!(text.contains("hi"), "{text:?}");
        assert!(!is_web(&resolve_url("javascript:alert(1)", &github())));
    }

    #[test]
    fn resolves_links_against_the_project_and_the_base_url() {
        let cases = [
            (
                "/uploads/abc/x.png",
                gitlab(),
                "https://git.example.com/gitlab/group/app/uploads/abc/x.png",
            ),
            (
                "/group/other",
                gitlab(),
                "https://git.example.com/gitlab/group/other",
            ),
            (
                "docs/a.md",
                gitlab(),
                "https://git.example.com/gitlab/group/app/docs/a.md",
            ),
            ("../b", github(), "https://github.com/owner/b"),
            ("/uploads/x", github(), "https://github.com/uploads/x"),
            ("https://a.b/c", gitlab(), "https://a.b/c"),
            ("#top", gitlab(), "#top"),
        ];
        for (url, links, want) in cases {
            assert_eq!(resolve_url(url, &links), want, "{url}");
        }
    }

    #[test]
    fn shows_gitlab_uploads_and_non_https_images_as_links() {
        let md = "![shot](/uploads/abc/x.png) ![plain](http://x/y.png) ![ok](https://x/z.png)";
        assert_eq!(
            prepare(md, &gitlab(), true),
            "[shot](<https://git.example.com/gitlab/group/app/uploads/abc/x.png>) [plain](<http://x/y.png>) ![ok](https://x/z.png)"
        );
        assert_eq!(
            resolve_url("src/a.ts", &gitlab()),
            "https://git.example.com/gitlab/group/app/src/a.ts"
        );
    }

    #[test]
    fn keeps_a_long_text_with_definitions_in_one_piece() {
        let body = "[a] and [^1]\n\n".to_string() + &"para\n\n".repeat(PIECE);
        assert!(pieces(body.clone()).len() > 1);
        for def in ["[a]: https://x/a", "[^1]: note"] {
            assert_eq!(pieces(format!("{body}{def}\n")).len(), 1, "{def}");
        }
    }

    #[gpui_kit::test]
    fn streaming_a_split_fence_and_long_reply_matches_the_finished_markdown(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        cx.executor().allow_parking();
        let md = cx.new(|cx| {
            Markdown::new_in(Scope::local(String::new()), "``", agent(), true, cx).chat()
        });
        let state = md.read_with(cx, |md, _| md.state.clone());
        let fence = "```ts\n**literal**\n``";
        md.update(cx, |md, cx| md.set_text(fence.into(), cx));
        cx.run_until_parked();
        assert!(state.read_with(cx, |s, _| {
            s.rendered_text().as_str().contains("**literal**")
        }));

        let body = format!(
            "{fence}`\n\n[Read][guide]\n\n{}",
            "a **paragraph**\n\n".repeat(500)
        );
        let reply = format!("{body}**last words**\n\n[guide]: README.md");
        let prepared = prepare(&reply, &agent(), true);
        let expected = rendered(&prepared, cx);
        let mut updates = cx.notifications(&state);
        md.update(cx, |md, cx| {
            md.set_text(body.clone().into(), cx);
            md.set_text(format!("{body}**last").into(), cx);
            md.set_text(reply.into(), cx);
        });
        while state.read_with(cx, |s, _| s.rendered_text().source() != prepared.as_str()) {
            cx.foreground_executor().block_test(updates.next()).unwrap();
        }
        assert_eq!(
            state.read_with(cx, |s, _| s.rendered_text().as_str().to_owned()),
            expected
        );
    }

    #[gpui_kit::test]
    fn a_short_text_drops_a_long_one_still_preparing(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.executor().allow_parking();
        let long = "para\n\n".repeat(PIECE);
        let m = cx.new(|cx| {
            Markdown::new_in(
                Scope::local(String::new()),
                long.clone(),
                repo("a.md"),
                false,
                cx,
            )
        });
        m.update(cx, |m, cx| m.set_text("short".into(), cx));
        // Queued later and longer, so its prepare ends after the first one's.
        let probe = cx.new(|cx| {
            Markdown::new_in(
                Scope::local(String::new()),
                long.repeat(2),
                repo("a.md"),
                false,
                cx,
            )
        });
        while probe.read_with(cx, |p, _| p.fed == 0) {
            let tick = cx.executor().timer(Duration::from_millis(10));
            cx.foreground_executor().block_test(tick);
        }
        cx.run_until_parked();
        assert_eq!(m.read_with(cx, |m, _| m.fed), "short".len());
    }

    #[test]
    fn breaks_turn_lone_newlines_outside_code_into_hard_breaks() {
        let md = "a\nb\r\nc\n\n```\nd\ne\n```\n\n`f\ng` h";
        let want = "a\\\nb\\\r\nc\n\n```\nd\ne\n```\n\n`f\ng` h";
        assert_eq!(prepare(md, &github(), true), want);
        assert_eq!(prepare(md, &repo("a.md"), false), md);
    }

    #[gpui_kit::test]
    fn file_h1_and_h2_leave_space_under_their_rule(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(|cx| {
            let file_style = style(true, false, px(0.), cx);
            let want_pb = StyleRefinement::default()
                .pb(space::SM + px(1.) + space::LG)
                .padding
                .bottom;
            for level in [1, 2] {
                let h = file_style.heading(level);
                assert_eq!(h.padding.bottom, want_pb, "h{level}");
                let shadows = h.box_shadow.as_deref().unwrap();
                assert_eq!(shadows.len(), 2, "h{level}");
                assert!(shadows[0].inset && shadows[1].inset);
                assert_eq!(shadows[0].offset.y, -(space::LG + px(1.)));
                assert_eq!(shadows[1].offset.y, -space::LG);
            }
            assert_eq!(file_style.heading(3).box_shadow, None);
            assert_eq!(style(false, true, px(0.), cx).heading(1).box_shadow, None);
        });
    }
}
