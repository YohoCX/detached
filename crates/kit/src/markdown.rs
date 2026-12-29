//! Markdown to read: an agent's answer as it comes, a description, a whole file. Its text can be
//! selected; code and tables can be copied.

mod diagram;
mod image;
mod paint;
mod prepare;
mod quote;
mod table;
#[cfg(test)]
mod tests;

use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui_kit::base::{TestSupportExt, TextView, TextViewState, TextViewStyle};
use gpui_kit::{
    App, AppContext, ClickEvent, Context, Entity, FocusHandle, FontWeight, Global, HighlightStyle,
    Image, ImageSource, InteractiveElement, IntoElement, ListOffset, ParentElement, Pixels, Point,
    Render, SharedString, SharedUri, StyleRefinement, Styled, Task, WeakEntity, Window, div, px,
    relative, transparent_black,
};

pub use self::image::{data_image, percent_decode};
pub use self::quote::clean_quote;

use self::diagram::Diagram;
use self::paint::{Code, Paint};
use self::prepare::{Def, PIECE, Prep, Prepared, block_lines, heading};
use crate::basis::{row, tiny};
use crate::controls::{Copy, copy};
use crate::highlight;
use crate::theme::{Colors, colors, theme};
use crate::tokens::{height, prose, radius, space, text};

/// The address an image is loaded from; None makes it a link.
pub type ImagePolicy = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Rewrites the address of a link or an image before it is shown or opened.
pub type UrlResolver = Arc<dyn Fn(&str) -> String + Send + Sync>;

/// Takes links that lead neither to the web nor to a heading.
pub type LinkHandler = Rc<dyn Fn(&str, &mut Window, &mut App)>;

/// A right click on such a link, with its place.
pub type LinkMenuHandler = Rc<dyn Fn(&str, Point<Pixels>, &mut Window, &mut App)>;

/// Loads the image written as the first address from the second, neither `https:` nor `data:`, and
/// hands it to `set_image`, again whenever it changes. What it returns lives as long as the text.
pub type ImageLoader =
    Rc<dyn Fn(String, String, WeakEntity<Markdown>, &mut App) -> Option<Box<dyn Any>>>;

type OpenWeb = dyn Fn(&str, &mut App);
type WebImage = dyn Fn(String, &mut App) -> Task<Option<Arc<Image>>>;

/// What the app does for every text. Without it web images do not show and links do not open.
#[derive(Clone)]
pub struct Web {
    pub open: Rc<OpenWeb>,
    pub image: Rc<WebImage>,
}

impl Global for Web {}

#[derive(Clone, Default)]
pub struct Options {
    /// Takes the whole place, scrolls and keeps its column in the middle.
    pub page: bool,
    /// A lone new line is a break.
    pub breaks: bool,
    /// Raw HTML is shown as text and its images as links.
    pub escape_html: bool,
    pub resolve_url: Option<UrlResolver>,
    /// Without it `https:` and `data:` images are.
    pub allow_image: Option<ImagePolicy>,
    pub load_image: Option<ImageLoader>,
    pub on_link: Option<LinkHandler>,
    pub on_link_menu: Option<LinkMenuHandler>,
}

impl Options {
    /// The text as the view is given it.
    pub fn prepare(&self, text: &str) -> String {
        prepare::prepare(text, &Prep::from(self), false)
            .pieces
            .concat()
    }
}

/// What drawing found missing.
enum Want {
    Image(String),
    Colors(Code),
}

pub struct Markdown {
    options: Options,
    prep: Prep,
    state: Entity<TextViewState>,
    links: Vec<String>,
    defs: Vec<Def>,
    /// By address as written; None while loading, or when it is no image.
    images: Arc<HashMap<String, Option<Arc<Image>>>>,
    paint: Option<Paint>,
    codes: HashSet<String>,
    /// Sources of the diagrams written to their end.
    closed: HashSet<String>,
    /// By source, with the colors it was drawn in.
    diagrams: HashMap<String, (Colors, Diagram)>,
    drawing: HashMap<String, (Colors, Task<()>)>,
    want: UnboundedSender<Want>,
    /// A page's side padding, which keeps its column in the middle.
    pad: Pixels,
    /// A long text's pieces still to show, last first, and the length shown so far.
    rest: Vec<String>,
    fed: usize,
    /// A line or heading to scroll to once laid out, and the block it was put at last.
    sought: Option<u32>,
    sought_heading: Option<String>,
    placed: usize,
    preparing: Option<Task<()>>,
    pending: Option<SharedString>,
    kept: HashMap<String, Box<dyn Any>>,
    loading_images: HashMap<String, Task<()>>,
    link_menu_at: Option<Point<Pixels>>,
    _wanted: Task<()>,
    #[cfg(test)]
    reparses: usize,
}

impl Markdown {
    pub fn new(text: impl Into<SharedString>, options: Options, cx: &mut Context<Self>) -> Self {
        let (want, mut wanted) = unbounded();
        let answer = cx.spawn(async move |this, cx| {
            while let Some(want) = wanted.next().await {
                let got = this.update(cx, |m: &mut Self, cx| match want {
                    Want::Image(url) => m.load(url, cx),
                    Want::Colors(code) => m.color(code, cx),
                });
                if got.is_err() {
                    break;
                }
            }
        });
        let mut md = Self {
            prep: Prep::from(&options),
            options,
            state: cx.new(|cx| TextViewState::markdown("", cx)),
            links: vec![],
            defs: vec![],
            images: Arc::default(),
            paint: None,
            codes: HashSet::new(),
            closed: HashSet::new(),
            diagrams: HashMap::new(),
            drawing: HashMap::new(),
            want,
            pad: space::XL,
            rest: vec![],
            fed: 0,
            sought: None,
            sought_heading: None,
            placed: 0,
            preparing: None,
            pending: None,
            kept: HashMap::new(),
            loading_images: HashMap::new(),
            link_menu_at: None,
            _wanted: answer,
            #[cfg(test)]
            reparses: 0,
        };
        md.set_text(text, cx);
        md
    }

    /// The whole text; one that goes on from the last is only added to.
    pub fn set_text(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let text = text.into();
        if self.preparing.is_some() && text.len() >= PIECE {
            self.pending = Some(text);
            return;
        }
        self.pending = None;
        let prep = self.prep.clone();
        if text.len() < PIECE {
            self.preparing = None;
            return self.show(prepare::prepare(&text, &prep, false), cx);
        }
        let first = self.fed == 0;
        let job = cx
            .background_executor()
            .spawn(async move { prepare::prepare(&text, &prep, first) });
        self.preparing = Some(cx.spawn(async move |this, cx| {
            let prepared = job.await;
            this.update(cx, |m, cx| {
                m.preparing = None;
                m.show(prepared, cx);
                if let Some(text) = m.pending.take() {
                    m.set_text(text, cx);
                }
            })
            .ok();
        }));
    }

    // Bounds the first layout (https://github.com/longbridge/gpui-kit/issues/3695).
    fn show(&mut self, prepared: Prepared, cx: &mut Context<Self>) {
        let mut pieces = prepared.pieces.into_iter();
        let text = pieces.next().unwrap_or_default();
        self.rest = pieces.rev().collect();
        // A definition can change blocks before it, which the view's parse of the tail misses.
        let reparse = self.fed != 0 && prepared.defs != self.defs;
        #[cfg(test)]
        if reparse {
            self.reparses += 1;
        }
        self.fed = text.len();
        self.links = prepared.links;
        self.defs = prepared.defs;
        self.codes = prepared.codes;
        self.closed = prepared.diagrams;
        self.diagrams
            .retain(|source, _| self.closed.contains(source));
        if let Some(paint) = &self.paint {
            paint.keep(&self.codes);
        }
        self.kept.retain(|url, _| prepared.images.contains(url));
        self.loading_images
            .retain(|url, _| prepared.images.contains(url));
        let mut dropped_images = false;
        if !self.images.is_empty() {
            let before = self.images.len();
            Arc::make_mut(&mut self.images).retain(|url, img| {
                prepared.images.contains(url)
                    && (img.is_some()
                        || self.kept.contains_key(url)
                        || self.loading_images.contains_key(url))
            });
            dropped_images = self.images.len() < before;
        }
        self.state.update(cx, |s, cx| {
            if reparse {
                s.set_text("", cx);
            }
            s.set_text(&text, cx);
            if dropped_images {
                s.invalidate_inline_layout(cx);
            }
        });
        cx.notify();
    }

    /// Adds the next piece once the last is laid out.
    fn feed(&mut self, cx: &mut Context<Self>) {
        let text = self.state.read(cx).rendered_text();
        if self.preparing.is_some() || text.source().len() != self.fed {
            return;
        }
        if let Some(line) = self.sought.map(|line| line as usize)
            && (self.rest.is_empty() || text.source().lines().count() > line)
        {
            let lines = block_lines(text.source());
            self.placed = lines.partition_point(|at| *at <= line).saturating_sub(1);
            self.sought = None;
            let list = self.state.read(cx).list_state();
            // Its first layout does the same, and would forget where it is scrolled to.
            if list.item_count() != lines.len() {
                list.reset(lines.len());
            }
            list.scroll_to(ListOffset {
                item_ix: self.placed,
                offset_in_item: px(0.),
            });
        }
        if let Some(id) = self.sought_heading.clone()
            && (self.scroll_heading(&id, cx) || self.rest.is_empty())
        {
            self.sought_heading = None;
        }
        if let Some(piece) = self.rest.pop() {
            self.fed += piece.len();
            self.state.update(cx, |s, cx| s.push_str(&piece, cx));
        }
    }

    /// Brings what is written at `line`, counted from 1, to the top.
    pub fn show_line(&mut self, line: u32, cx: &mut Context<Self>) {
        self.sought_heading = None;
        self.sought = Some(line);
        cx.notify();
    }

    /// The line of what stands at the top, once the place it was put at is out of sight.
    pub fn line(&self, cx: &App) -> Option<u32> {
        let state = self.state.read(cx);
        let list = state.list_state();
        let view = list.viewport_bounds();
        let put = list.bounds_for_item(self.placed);
        if put.is_some_and(|put| put.top() < view.bottom() && put.bottom() > view.top()) {
            return None;
        }
        let lines = block_lines(state.rendered_text().source());
        let top = list.logical_scroll_top().item_ix;
        lines.get(top).map(|line| *line as u32)
    }

    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.state.read(cx).focus_handle().clone()
    }

    pub fn links(&self) -> &[String] {
        &self.links
    }

    pub fn is_ready(&self, cx: &App) -> bool {
        self.preparing.is_none()
            && self.pending.is_none()
            && self.state.read(cx).rendered_text().source().len() == self.fed
    }

    /// True once when a secondary click at `at` already opened a link menu.
    pub fn took_link_menu(&mut self, at: Point<Pixels>) -> bool {
        self.link_menu_at.take() == Some(at)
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
        let scheme = from.to_ascii_lowercase();
        let image = if scheme.starts_with("data:") {
            cx.background_executor()
                .spawn(async move { data_image(&from) })
        } else if scheme.starts_with("https:") {
            let Some(web) = cx.try_global::<Web>().cloned() else {
                return;
            };
            (web.image)(from, cx)
        } else {
            if let Some(load) = self.options.load_image.clone()
                && let Some(kept) = load(url.clone(), from, cx.weak_entity(), cx)
            {
                self.kept.insert(url, kept);
            }
            return;
        };
        let key = url.clone();
        let task = cx.spawn(async move |this, cx| {
            let image = image.await;
            this.update(cx, |m, cx| {
                m.loading_images.remove(&url);
                m.set_image(url, image, cx);
            })
            .ok();
        });
        self.loading_images.insert(key, task);
    }

    fn color(&mut self, code: Code, cx: &mut Context<Self>) {
        let Some(colors) = self.paint.as_ref().map(|p| p.colors) else {
            return;
        };
        let of = code.clone();
        let styles = cx
            .background_executor()
            .spawn(async move { paint::styles(&of, colors) });
        cx.spawn(async move |this, cx| {
            let styles = styles.await;
            this.update(cx, |m, cx| {
                if let Some(paint) = m.paint.as_mut().filter(|p| p.colors == colors) {
                    paint.ready(code, styles);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn draw(&mut self, source: String, colors: Colors, cx: &mut Context<Self>) {
        let under_way = self.drawing.get(&source).is_some_and(|d| d.0 == colors);
        if !self.closed.contains(&source) || under_way {
            return;
        }
        let (of, key) = (source.clone(), source.clone());
        let diagram = cx
            .background_executor()
            .spawn(async move { diagram::draw(&of, colors) });
        let task = cx.spawn(async move |this, cx| {
            let diagram = diagram.await;
            this.update(cx, |m, cx| {
                m.drawing.remove(&source);
                if m.closed.contains(&source) {
                    m.diagrams.insert(source, (colors, diagram));
                    cx.notify();
                }
            })
            .ok();
        });
        self.drawing.insert(key, (colors, task));
    }

    fn click(
        &mut self,
        url: &str,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let url = self.prep.resolve(url);
        if let Some(anchor) = url.strip_prefix('#') {
            if !event.is_secondary() {
                self.go_to(anchor, cx);
            }
            return;
        }
        if event.is_secondary() {
            if let Some(menu) = self.options.on_link_menu.clone().filter(|_| !is_web(&url)) {
                self.link_menu_at = Some(event.position());
                menu(&url, event.position(), window, cx);
            }
        } else if let Some(open) = self.options.on_link.clone() {
            open(&url, window, cx);
        } else if let Some(web) = cx.try_global::<Web>().cloned() {
            (web.open)(&url, cx);
        }
    }

    fn go_to(&mut self, anchor: &str, cx: &mut Context<Self>) {
        let id = percent_decode(anchor);
        let id = String::from_utf8_lossy(&id).into_owned();
        self.sought = None;
        self.sought_heading = None;
        if !self.scroll_heading(&id, cx) && (self.preparing.is_some() || !self.rest.is_empty()) {
            self.sought_heading = Some(id);
            cx.notify();
        }
    }

    fn scroll_heading(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let mut found = None;
        self.state.update(cx, |s, cx| {
            let text = s.rendered_text();
            let Some((block, range)) = heading(text.source(), id) else {
                return;
            };
            let count = block_lines(text.source()).len();
            let list = s.list_state();
            if list.item_count() != count {
                list.reset(count);
            }
            // Puts the heading at the top; `reveal_range` alone scrolls only until it is seen.
            list.scroll_to(ListOffset {
                item_ix: block,
                offset_in_item: px(0.),
            });
            if let Some(range) = text.range_for_source(range) {
                s.reveal_range(range, cx).ok();
            }
            found = Some(block);
            cx.notify();
        });
        if let Some(block) = found {
            self.placed = block;
        }
        found.is_some()
    }

    /// Those loaded; it asks for the others.
    fn image_source(&self) -> impl Fn(&SharedUri) -> ImageSource + Send + Sync + 'static {
        let (images, want, prep) = (self.images.clone(), self.want.clone(), self.prep.clone());
        move |url| {
            let image = images.get(url.as_ref());
            if image.is_none() && prep.image(url).is_some() {
                want.unbounded_send(Want::Image(url.to_string())).ok();
            }
            match image {
                Some(Some(image)) => ImageSource::Image(image.clone()),
                _ => ImageSource::Custom(Arc::new(|_, _| None)),
            }
        }
    }

    /// `source` with the definitions its links may need.
    fn defined(&self, source: &str) -> String {
        let defs = self.defs.iter().filter_map(|d| match d {
            Def::Link(id, url, _) => Some(format!("\n\n[{id}]: {url}")),
            Def::Footnote(_) => None,
        });
        source.to_owned() + &defs.collect::<String>()
    }

    /// A part of the text that is drawn by itself.
    fn part(
        this: &Entity<Self>,
        id: SharedString,
        text: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> TextView {
        let state = window.use_keyed_state(id, cx, |_, cx| TextViewState::markdown(text, cx));
        if state.read(cx).rendered_text().source() != text {
            state.update(cx, |s, cx| s.set_text(text, cx));
        }
        let m = this.read(cx);
        let painter = m.paint.as_ref().map(|p| p.painter.clone());
        let body = m.reads(&state, this.downgrade(), style(false, cx));
        match painter {
            Some(painter) => body.shared_code_block_highlighter(painter),
            None => body,
        }
    }

    /// How every text is read, with its images and links.
    fn reads(
        &self,
        state: &Entity<TextViewState>,
        this: WeakEntity<Self>,
        style: TextViewStyle,
    ) -> TextView {
        TextView::new(state)
            .style(style)
            .text_size(prose::body())
            .line_height(relative(prose::LEADING))
            .image_source(self.image_source())
            .on_link_click(move |url, event, window, cx| {
                this.update(cx, |m, cx| m.click(url, event, window, cx))
                    .ok();
            })
    }

    fn view(&mut self, cx: &mut Context<Self>) -> TextView {
        let colors = highlight::Colors::of(colors(cx));
        let paint = match self.paint.take() {
            Some(paint) if paint.colors == colors => paint,
            _ => Paint::new(colors, self.want.clone()),
        };
        let painter = self.paint.insert(paint).painter.clone();
        let this = cx.weak_entity();
        let [diagrams, quotes, tables] = [(); 3].map(|()| this.clone());
        self.reads(&self.state, this, style(self.options.page, cx))
            .shared_code_block_highlighter(painter)
            .code_block_actions(|block, _, cx| {
                acts(
                    block.lang(),
                    copy("md.copy", "Copy the code", block.code()),
                    cx,
                )
            })
            .table_actions(|table, _, cx| {
                let table = table.markdown.to_string();
                acts(None, copy("md.copy", "Copy the table", table), cx)
            })
            .markdown_block_parser(|node, cx| {
                diagram::block(node, cx)
                    .or_else(|| quote::block(node, cx))
                    .or_else(|| table::block(node, cx))
            })
            .markdown_block_renderer("mermaid", move |node, _, cx| {
                diagram::diagram(&diagrams, node, cx)
            })
            .markdown_block_renderer("quote", move |node, window, cx| {
                quote::quote(&quotes, node, window, cx)
            })
            .markdown_block_renderer("table", move |node, window, cx| {
                table::table(&tables, node, window, cx)
            })
    }
}

impl Render for Markdown {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.feed(cx);
        let view = self.view(cx);
        let root = div().id("markdown").test_support();
        if !self.options.page {
            return root.child(view);
        }
        // Padding and not a narrower view: the scrollbar stays at the edge.
        let list = self.state.read(cx).list_state().clone();
        let width = list.viewport_bounds().size.width + self.pad * 2.;
        self.pad = ((width - prose::width()) / 2.).max(space::XL);
        root.size_full()
            .on_scroll(move |e, window, _| {
                if !list.viewport_bounds().contains(&e.position) {
                    list.scroll_by(-e.delta.pixel_delta(text::body()).y);
                    window.refresh();
                }
            })
            .child(view.scrollable(true).size_full().py(space::XL).px(self.pad))
    }
}

/// A block's language and what can be done with it.
fn acts(language: Option<SharedString>, act: Copy, cx: &App) -> impl IntoElement + use<> {
    row()
        .font_family(theme(cx).font.clone())
        .justify_end()
        .children(language.map(|l| tiny(l).dim()))
        .child(act)
}

fn style(page: bool, cx: &App) -> TextViewStyle {
    let c = colors(cx);
    let mono = StyleRefinement::default()
        .font_family(theme(cx).mono.clone())
        .text_size(text::code());
    let bare = StyleRefinement::default().border_color(transparent_black());
    let sizes = match page {
        true => [prose::h1(), prose::h2()],
        false => [prose::h3(); 2],
    };
    TextViewStyle::default()
        .with_foreground(c.t1)
        .with_muted_foreground(c.t2)
        .with_link(c.run_word)
        .with_selection(c.selection())
        .with_code_background(transparent_black())
        .with_border(c.line)
        .with_dark(c.dark())
        .with_heading(move |level| {
            let size = sizes.get(level as usize - 1).copied();
            StyleRefinement::default()
                .text_size(size.unwrap_or(prose::body()))
                .font_weight(FontWeight::SEMIBOLD)
        })
        .with_inline_code(HighlightStyle {
            background_color: Some(c.at),
            ..HighlightStyle::default()
        })
        .with_inline_code_style(mono.clone().rounded(space::XS).px(space::XS))
        .with_code_block(
            mono.bg(c.code)
                .border_0()
                .line_height(height::line())
                .rounded(radius::CARD)
                .px(space::CARD)
                .pb(space::INPUT)
                // The language and Copy have a line of their own.
                .pt(height::code_head()),
        )
        // Lines between the rows and no others.
        .with_table(bare.clone())
        // Said here, or the columns are measured without what larger text adds to it.
        .with_table_cell(bare.px_3())
        .with_blockquote_style(
            StyleRefinement::default()
                .border_l(prose::QUOTE)
                .border_color(c.line)
                .pl(space::MD),
        )
}

pub fn is_markdown(path: &str) -> bool {
    highlight::Language::of_path(path).name == "markdown"
}

pub fn is_safe_image(url: &str) -> bool {
    let url = url.to_ascii_lowercase();
    url.starts_with("https:") || url.starts_with("data:")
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

pub fn is_web(url: &str) -> bool {
    let url = url.to_ascii_lowercase();
    url.starts_with("http://") || url.starts_with("https://")
}
