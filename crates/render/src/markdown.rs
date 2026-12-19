//! Markdown rendering on the kit's TextView, with Mermaid blocks and callback-driven links/images.

use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread;
use std::time::Duration;

use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use futures::channel::oneshot;
use gpui_kit::base::markdown_ast::Node;
use gpui_kit::base::{ElementExt, TestSupportExt, TextView, TextViewState, TextViewStyle};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, AppContext, BoxShadow, ClickEvent, ClipboardItem, Context, Entity, FocusHandle,
    FontWeight, Global, HighlightStyle, Image, ImageFormat, ImageSource, InteractiveElement,
    IntoElement, ListOffset, Overflow, ParentElement, Pixels, Point, Render, SharedString,
    SharedUri, StyleRefinement, Styled, Task, WeakEntity, Window, div, px, relative,
};
use kernel::blocking;
use markdown::ParseOptions;
use ui::key_hints::HintClick;
use ui::theme::{self, doc, radius, space, text, theme};
use ui::{self, Icon};

use crate::code::fence_language;
use crate::mermaid::{self, Diagram};

type Fetched = Option<Arc<Image>>;

/// How web images load, set as a global in place of the network; tests record with it.
#[derive(Clone)]
pub struct ImageFetch(pub Arc<dyn Fn(&str) -> Fetched + Send + Sync>);

impl Global for ImageFetch {}

/// Decides which image URLs may load (`https:`, `data:`, or an inline key); `None` turns the image
/// into a link.
pub type ImagePolicy = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Rewrites a link or image URL before displaying or opening it.
pub type UrlResolver = Arc<dyn Fn(&str) -> String + Send + Sync>;

/// Handles clicks on non-web, non-`#anchor` links.
pub type LinkHandler = Rc<dyn Fn(&str, &mut Window, &mut App)>;

/// Handles secondary clicks (context menu) on non-web, non-`#anchor` links.
pub type LinkMenuHandler = Rc<dyn Fn(&str, Point<Pixels>, &mut Window, &mut App)>;

/// Loads a non-`https:`, non-`data:` inline image; returns an optional guard kept until drop.
pub type ImageLoader =
    Rc<dyn Fn(String, String, WeakEntity<Markdown>, &mut App) -> Option<Box<dyn Any>>>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MarkdownMode {
    #[default]
    Inline,
    File,
    Chat,
}

#[derive(Clone, Default)]
pub struct MarkdownOptions {
    pub mode: MarkdownMode,
    /// Renders a lone newline outside code as a hard break.
    pub breaks: bool,
    /// Escapes raw HTML to text and turns `<img>` tags into links.
    pub escape_html: bool,
    pub resolve_url: Option<UrlResolver>,
    pub allow_image: Option<ImagePolicy>,
    pub load_image: Option<ImageLoader>,
    pub on_link: Option<LinkHandler>,
    pub on_link_menu: Option<LinkMenuHandler>,
}

impl MarkdownOptions {
    pub fn prepare(&self, text: &str) -> (String, bool) {
        let (out, wide, _) = prepare(text, &Prep::from(self));
        (out, wide)
    }
}

#[derive(Clone)]
struct Prep {
    breaks: bool,
    escape_html: bool,
    resolve_url: Option<UrlResolver>,
    allow_image: Option<ImagePolicy>,
}

impl From<&MarkdownOptions> for Prep {
    fn from(o: &MarkdownOptions) -> Self {
        Self {
            breaks: o.breaks,
            escape_html: o.escape_html,
            resolve_url: o.resolve_url.clone(),
            allow_image: o.allow_image.clone(),
        }
    }
}

impl Prep {
    fn resolve(&self, url: &str) -> String {
        match &self.resolve_url {
            Some(f) => f(url),
            None => url.into(),
        }
    }

    fn image(&self, url: &str) -> Option<String> {
        match &self.allow_image {
            Some(f) => f(url),
            None => is_secure_image(url).then(|| url.into()),
        }
    }
}

pub struct Markdown {
    mode: MarkdownMode,
    prep: Prep,
    load_image: Option<ImageLoader>,
    on_link: Option<LinkHandler>,
    on_link_menu: Option<LinkMenuHandler>,
    wide: bool,
    links: Vec<String>,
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
    image_guards: Vec<Box<dyn Any>>,
}

impl Markdown {
    pub fn new(
        text: impl Into<SharedString>,
        options: MarkdownOptions,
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
        let prep = Prep::from(&options);
        let mut md = Markdown {
            mode: options.mode,
            prep,
            load_image: options.load_image,
            on_link: options.on_link,
            on_link_menu: options.on_link_menu,
            wide: false,
            links: vec![],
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
            image_guards: vec![],
        };
        md.set_text(text.into(), cx);
        md
    }

    pub fn set_text(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let text = text.into();
        let chat = self.mode == MarkdownMode::Chat;
        if chat && self.preparing.is_some() && text.len() >= PIECE {
            self.pending = Some(text);
            return;
        }
        self.pending = None;
        let prep = self.prep.clone();
        if text.len() < PIECE {
            self.preparing = None;
            let (text, wide, links) = prepare(&text, &prep);
            return self.show(vec![text], wide, links, cx);
        }
        let first = self.fed == 0;
        let job = blocking::run(cx, move || {
            let (text, wide, links) = prepare(&text, &prep);
            (if first { pieces(text) } else { vec![text] }, wide, links)
        });
        self.preparing = Some(cx.spawn(async move |this, cx| {
            let (pieces, wide, links) = job.await;
            this.update(cx, |m, cx| {
                m.preparing = None;
                m.show(pieces, wide, links, cx);
                if let Some(text) = m.pending.take() {
                    m.set_text(text, cx);
                }
            })
            .ok();
        }));
    }

    // Bound initial layout work (https://github.com/longbridge/gpui-kit/issues/3695).
    fn show(
        &mut self,
        mut pieces: Vec<String>,
        wide: bool,
        links: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let text = pieces.remove(0);
        // A new reference definition can change blocks before the kit's incremental parse.
        let reparse = self.mode == MarkdownMode::Chat && self.fed != 0 && text.contains("]:");
        pieces.reverse();
        (self.rest, self.fed) = (pieces, text.len());
        self.wide = wide;
        self.links = links;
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

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.state.read(cx).focus_handle().clone().focus(window, cx);
    }

    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.state.read(cx).focus_handle().clone()
    }

    pub fn links(&self) -> &[String] {
        &self.links
    }

    pub fn set_image(&mut self, url: String, image: Option<Arc<Image>>, cx: &mut Context<Self>) {
        Arc::make_mut(&mut self.images).insert(url, image);
        self.state
            .update(cx, |s, cx| s.invalidate_inline_layout(cx));
    }

    fn load(&mut self, url: String, cx: &mut Context<Self>) {
        if self.images.contains_key(&url) {
            return;
        }
        Arc::make_mut(&mut self.images).insert(url.clone(), None);
        let Some(from) = self.prep.image(&url) else {
            return;
        };
        let lower = from.to_ascii_lowercase();
        let job = if lower.starts_with("https:") {
            web_image(cx, from)
        } else if lower.starts_with("data:") {
            blocking::run(cx, move || data_image(&from))
        } else {
            if let Some(loader) = self.load_image.clone()
                && let Some(guard) = loader(url, from, cx.weak_entity(), cx)
            {
                self.image_guards.push(guard);
            }
            return;
        };
        kernel::spawn_entity(cx, async move |this, cx| {
            let image = job.await;
            this.update(cx, |m, cx| m.set_image(url, image, cx)).ok();
        })
        .detach();
    }

    pub(crate) fn diagram(&self, source: &str) -> Option<(bool, Diagram)> {
        self.diagrams.get(source).cloned()
    }

    pub(crate) fn draw_mermaid(&mut self, source: String, dark: bool, cx: &mut Context<Self>) {
        if !self.drawing.insert((source.clone(), dark)) {
            return;
        }
        let src = source.clone();
        let job = blocking::run(cx, move || mermaid::render(&src, dark));
        kernel::spawn_entity(cx, async move |this, cx| {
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

    fn click(
        &mut self,
        url: &str,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let url = self.prep.resolve(url);
        if event.is_secondary() {
            if !is_web(&url)
                && !url.starts_with('#')
                && let Some(on_link_menu) = self.on_link_menu.clone()
            {
                on_link_menu(&url, event.position(), window, cx);
            }
            return;
        }
        if is_web(&url) {
            cx.open_url(&url);
        } else if let Some(anchor) = url.strip_prefix('#') {
            let decoded = percent_decode(anchor);
            let id = String::from_utf8_lossy(&decoded);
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
        } else if let Some(on_link) = self.on_link.clone() {
            on_link(&url, window, cx);
        }
    }

    /// Images as the policy allows, asking for each one not loaded yet.
    fn image_source(&self) -> impl Fn(&SharedUri) -> ImageSource + Send + Sync + 'static {
        let (images, want, prep) = (self.images.clone(), self.want.clone(), self.prep.clone());
        move |url| {
            let none = || ImageSource::Custom(Arc::new(|_, _| None));
            match images.get(url.as_ref()) {
                Some(Some(image)) => ImageSource::Image(image.clone()),
                Some(None) => none(),
                None => {
                    if prep.image(url).is_some() {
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
        let file = self.mode == MarkdownMode::File;
        let chat = self.mode == MarkdownMode::Chat;
        let this = cx.weak_entity();
        let click = this.clone();
        let measure = this.clone();
        let view = TextView::new(&self.state)
            .style(style(self.mode, self.chat_width, cx))
            .image_source(self.image_source())
            .code_block_actions(|block, _, cx| copy_button(block.code(), cx))
            .on_link_click(move |url, event, window, cx| {
                click
                    .update(cx, |m, cx| m.click(url, event, window, cx))
                    .ok();
            })
            .markdown_block_parser(|node, _| mermaid::block(node))
            .markdown_block_renderer("mermaid", move |node, _, cx| {
                mermaid::diagram(&this, node, cx)
            });
        let root = div().id("markdown").test_support();
        if !file {
            let view = view.text_size(doc::body());
            let view = match chat {
                true => view
                    .line_height(relative(doc::LINE_HEIGHT))
                    .text_color(theme(cx).fg),
                false => view,
            };
            return root
                .when(chat && self.wide, |d| {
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
                .child(view.when(chat, |v| v.max_w(theme::chat::PROSE)))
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

fn style(mode: MarkdownMode, chat_width: Pixels, cx: &App) -> TextViewStyle {
    let file = mode == MarkdownMode::File;
    let chat = mode == MarkdownMode::Chat;
    let t = theme::theme(cx);
    let (h1, h2, h3, code) = match mode {
        MarkdownMode::File => (doc::h1(), doc::h2(), doc::h3(), doc::code()),
        MarkdownMode::Chat => (doc::h3(), text::heading(), text::title(), doc::code()),
        MarkdownMode::Inline => (text::title(), text::title(), text::title(), text::small()),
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

fn prepare(text: &str, prep: &Prep) -> (String, bool, Vec<String>) {
    let Ok(root) = markdown::to_mdast(text, &ParseOptions::gfm()) else {
        return (text.into(), false, vec![]);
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
        return prepare(&visible, prep);
    }
    let mut defs = HashMap::new();
    visit(&root, &mut |n| {
        if let Node::Definition(d) = n {
            defs.entry(d.identifier.clone()).or_insert(d.url.clone());
        }
    });
    let mut edits = vec![];
    let mut links = vec![];
    visit(&root, &mut |n| {
        match n {
            Node::Link(l) => links.push(l.url.clone()),
            Node::LinkReference(r) => {
                if let Some(url) = defs.get(&r.identifier) {
                    links.push(url.clone());
                }
            }
            _ => {}
        }
        let Some(p) = n.position() else { return };
        let span = p.start.offset..p.end.offset;
        match n {
            Node::Text(_) if prep.breaks => {
                let lines = text[span.clone()].match_indices('\n');
                edits.extend(lines.map(|(i, _)| {
                    let at = span.start + i - text[..span.start + i].ends_with('\r') as usize;
                    (at..at, "\\".to_string())
                }));
            }
            Node::Html(h) if prep.escape_html => {
                edits.push((span, escape_html(&h.value)));
            }
            Node::Code(c) => edits.extend(fence(text, span, c.lang.as_deref())),
            Node::Image(i) => edits.extend(image_link(prep, &i.url, &i.alt, span)),
            Node::ImageReference(r) => {
                let url = defs.get(&r.identifier);
                edits.extend(url.and_then(|url| image_link(prep, url, &r.alt, span)));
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
    (out + &text[at..], wide, links)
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

fn image_link(
    prep: &Prep,
    url: &str,
    alt: &str,
    span: Range<usize>,
) -> Option<(Range<usize>, String)> {
    if url.is_empty() {
        return Some((span, String::new()));
    }
    if prep.image(url).is_some() {
        return None;
    }
    Some((span, link(alt, &prep.resolve(url))))
}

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
fn escape_html(html: &str) -> String {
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
pub fn data_image(url: &str) -> Option<Arc<Image>> {
    let (head, data) = url.get(5..)?.split_once(',')?;
    let bytes = match head.strip_suffix(";base64") {
        Some(_) => decode_base64(data)?,
        None => percent_decode(data),
    };
    let mime = head.split(';').next()?;
    Some(Arc::new(Image::from_bytes(
        ImageFormat::from_mime_type(mime)?,
        bytes,
    )))
}

/// Decodes `%XX` hex escapes, passing malformed `%` sequences through verbatim.
pub fn percent_decode(input: &str) -> Vec<u8> {
    let hex = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    };
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    if bytes.is_empty() {
        return Some(Vec::new());
    }
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let val = |b: u8| match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    let last = bytes.len() / 4 - 1;
    for (idx, chunk) in bytes.chunks_exact(4).enumerate() {
        let (a, b) = (val(chunk[0])?, val(chunk[1])?);
        if chunk[2] == b'=' {
            if idx != last || chunk[3] != b'=' || (b & 0x0f) != 0 {
                return None;
            }
            out.push((a << 2) | (b >> 4));
        } else if chunk[3] == b'=' {
            if idx != last {
                return None;
            }
            let c = val(chunk[2])?;
            if (c & 0x03) != 0 {
                return None;
            }
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
        } else {
            let (c, d) = (val(chunk[2])?, val(chunk[3])?);
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
            out.push((c << 6) | d);
        }
    }
    Some(out)
}

pub fn is_secure_image(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("https:") || lower.starts_with("data:")
}

pub fn is_web(url: &str) -> bool {
    let url = url.to_ascii_lowercase();
    url.starts_with("http://") || url.starts_with("https://")
}

pub fn has_scheme(url: &str) -> bool {
    let scheme = url.split_once(':').map(|(s, _)| s);
    url.starts_with("//")
        || scheme.is_some_and(|s| {
            s.starts_with(|c: char| c.is_ascii_alphabetic())
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
        })
}

pub fn is_markdown(path: &str) -> bool {
    let path = path.to_lowercase();
    path.ends_with(".md") || path.ends_with(".markdown")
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

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;

    fn agent_options(breaks: bool) -> MarkdownOptions {
        MarkdownOptions {
            mode: MarkdownMode::Chat,
            breaks,
            escape_html: true,
            allow_image: Some(Arc::new(|_| None)),
            ..MarkdownOptions::default()
        }
    }

    fn rendered(md: &str, cx: &mut TestAppContext) -> String {
        cx.update(gpui_kit::init);
        let state = cx.new(|cx| TextViewState::markdown(md, cx));
        cx.run_until_parked();
        state.read_with(cx, |s, _| s.rendered_text().as_str().to_string())
    }

    #[test]
    fn marks_code_languages_and_mermaid_blocks() {
        let md = "```ts title\nconst a = \"<b>\"\n```\n\n```mermaid\ngraph TD; A-->B\n```\n\n```\nplain\n```";
        let p = MarkdownOptions::default().prepare(md).0;
        assert_eq!(p, md.replace("```ts", "```typescript"));
        let root = markdown::to_mdast(&p, &ParseOptions::gfm()).unwrap();
        let blocks = root.children().unwrap().iter().filter_map(mermaid::block);
        let blocks: Vec<_> = blocks.map(|n| n.as_text().to_string()).collect();
        assert_eq!(blocks, ["graph TD; A-->B"]);
    }

    #[gpui_kit::test]
    fn keeps_task_list_checkboxes_and_drops_other_inputs(cx: &mut TestAppContext) {
        let md = "- [x] done\n- [ ] todo\n\n<input type=\"text\" value=\"x\">";
        assert_eq!(MarkdownOptions::default().prepare(md).0, md);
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
        let opts = agent_options(false);
        assert_eq!(opts.prepare("<script>hidden</script>").0, "");
        assert_eq!(
            opts.prepare("<div>visible<script>hidden</script></div>").0,
            "&lt;div&gt;visible&lt;/div&gt;"
        );
        assert_eq!(
            opts.prepare("`<script>hidden</script>`").0,
            "`<script>hidden</script>`"
        );
    }

    #[test]
    fn agent_images_are_links_and_never_load() {
        let opts = agent_options(true);
        let source = "![inline](https://example.invalid/a.png)\n\n![reference][r]\n\n[r]: https://example.invalid/b.png\n\n<img src=\"https://example.invalid/c.png\">";
        let text = opts.prepare(source).0;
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
            assert_eq!(escape_html(raw), want, "{raw}");
        }
    }

    #[test]
    fn decodes_base64_and_percent_encoded_data_images() {
        let svg = data_image("data:image/svg+xml;base64,PHN2Zy8+").unwrap();
        assert_eq!(
            (svg.format, &svg.bytes[..]),
            (ImageFormat::Svg, &b"<svg/>"[..])
        );
        let svg = data_image("data:image/svg+xml,%3Csvg%2F%3E").unwrap();
        assert_eq!(&svg.bytes[..], b"<svg/>");
    }

    #[test]
    fn percent_decode_handles_escapes_and_malformed_sequences() {
        assert_eq!(percent_decode(""), b"");
        assert_eq!(percent_decode("a%20b%2Fc"), b"a b/c");
        assert_eq!(percent_decode("caf%c3%A9"), "café".as_bytes());
        assert_eq!(percent_decode("100%"), b"100%");
        assert_eq!(percent_decode("%2"), b"%2");
        assert_eq!(percent_decode("%ZZ"), b"%ZZ");
        assert_eq!(percent_decode("%%20"), b"% ");
    }

    #[test]
    fn decode_base64_validates_padding_and_alphabet() {
        assert_eq!(decode_base64(""), Some(vec![]));
        assert_eq!(decode_base64("Zg=="), Some(b"f".to_vec()));
        assert_eq!(decode_base64("Zm8="), Some(b"fo".to_vec()));
        assert_eq!(decode_base64("Zm9v"), Some(b"foo".to_vec()));
        assert_eq!(decode_base64("+/8="), Some(vec![0xfb, 0xff]));
        for bad in [
            "A", "AA", "AAA", "AB==", "AAB=", "AA==AAAA", "AAA=AAAA", "A===", "====", "A$==",
            "Zm-v",
        ] {
            assert_eq!(decode_base64(bad), None, "{bad}");
        }
    }

    #[test]
    fn resolves_heading_anchors() {
        assert_eq!(slug(" Install & Run: v2_beta "), "install--run-v2_beta");
        assert_eq!(slug("Привет, мир"), "привет-мир");
        let md = "# Guide\n\ntext\n\n## Install & Run\n";
        assert_eq!(heading(md, "install--run"), Some((2, 15..31)));
        assert_eq!(heading(md, "nope"), None);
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
        let opts = MarkdownOptions {
            breaks: true,
            ..MarkdownOptions::default()
        };
        let p = opts.prepare(&md).0;
        assert!(
            !p.contains("<script") && !p.contains("<style") && !p.contains("<iframe"),
            "{p}"
        );
        assert!(p.contains(r#"<img src="https://x/a.png""#), "{p}");
        assert!(is_secure_image("https://x/a.png"));
        let text = rendered(&p, cx);
        for gone in ["alert", "body", "frame"] {
            assert!(!text.contains(gone), "{gone} in {text:?}");
        }
        assert!(text.contains("hi"), "{text:?}");
        assert!(!is_web("javascript:alert(1)"));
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
        let opts = agent_options(true);
        let md = cx.new(|cx| Markdown::new("``", opts.clone(), cx));
        let state = md.read_with(cx, |md, _| md.state.clone());
        let fence = "```ts\n**literal**\n``";
        md.update(cx, |md, cx| md.set_text(fence, cx));
        cx.run_until_parked();
        assert!(state.read_with(cx, |s, _| {
            s.rendered_text().as_str().contains("**literal**")
        }));

        let body = format!(
            "{fence}`\n\n[Read][guide]\n\n{}",
            "a **paragraph**\n\n".repeat(500)
        );
        let reply = format!("{body}**last words**\n\n[guide]: README.md");
        let prepared = opts.prepare(&reply).0;
        let expected = rendered(&prepared, cx);
        let mut updates = cx.notifications(&state);
        md.update(cx, |md, cx| {
            md.set_text(body.clone(), cx);
            md.set_text(format!("{body}**last"), cx);
            md.set_text(reply, cx);
        });
        while state.read_with(cx, |s, _| s.rendered_text().source() != prepared.as_str()) {
            cx.foreground_executor().block_test(updates.next()).unwrap();
        }
        assert_eq!(
            state.read_with(cx, |s, _| s.rendered_text().as_str().to_owned()),
            expected
        );
        assert_eq!(md.read_with(cx, |m, _| m.links().to_vec()), ["README.md"]);
    }

    #[gpui_kit::test]
    fn a_short_text_drops_a_long_one_still_preparing(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.executor().allow_parking();
        let long = "para\n\n".repeat(PIECE);
        let opts = MarkdownOptions {
            mode: MarkdownMode::File,
            ..MarkdownOptions::default()
        };
        let m = cx.new(|cx| Markdown::new(long.clone(), opts.clone(), cx));
        m.update(cx, |m, cx| m.set_text("short", cx));
        // Queued later and longer, so its prepare ends after the first one's.
        let probe = cx.new(|cx| Markdown::new(long.repeat(2), opts, cx));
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
        let with_breaks = MarkdownOptions {
            breaks: true,
            ..MarkdownOptions::default()
        };
        assert_eq!(with_breaks.prepare(md).0, want);
        assert_eq!(MarkdownOptions::default().prepare(md).0, md);
    }

    #[gpui_kit::test]
    fn file_h1_and_h2_leave_space_under_their_rule(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(|cx| {
            let file_style = style(MarkdownMode::File, px(0.), cx);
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
            assert_eq!(
                style(MarkdownMode::Chat, px(0.), cx).heading(1).box_shadow,
                None
            );
        });
    }
}
