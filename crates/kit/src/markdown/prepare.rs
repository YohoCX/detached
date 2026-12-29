//! The text as it is given to the view: links and images decided, raw HTML made safe, a long one cut
//! into pieces.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use gpui_kit::base::markdown_ast::Node;
use markdown::ParseOptions;

use super::{ImagePolicy, Options, UrlResolver, is_safe_image};

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Def {
    Link(String, String, Option<String>),
    Footnote(String),
}

pub(super) struct Prepared {
    pub(super) pieces: Vec<String>,
    pub(super) links: Vec<String>,
    pub(super) defs: Vec<Def>,
    /// What stands in its code blocks.
    pub(super) codes: HashSet<String>,
    /// Diagrams written to their end.
    pub(super) diagrams: HashSet<String>,
    /// Allowed image addresses referenced by the text.
    pub(super) images: HashSet<String>,
}

#[derive(Clone)]
pub(super) struct Prep {
    breaks: bool,
    escape_html: bool,
    resolve_url: Option<UrlResolver>,
    allow_image: Option<ImagePolicy>,
}

impl From<&Options> for Prep {
    fn from(o: &Options) -> Self {
        Self {
            breaks: o.breaks,
            escape_html: o.escape_html,
            resolve_url: o.resolve_url.clone(),
            allow_image: o.allow_image.clone(),
        }
    }
}

impl Prep {
    pub(super) fn resolve(&self, url: &str) -> String {
        match &self.resolve_url {
            Some(f) => f(url),
            None => url.into(),
        }
    }

    pub(super) fn image(&self, url: &str) -> Option<String> {
        match &self.allow_image {
            Some(f) => f(url),
            None => is_safe_image(url).then(|| url.into()),
        }
    }
}

/// Raw HTML whose content a browser does not show, but the view would as text.
const HIDDEN: &[&str] = &[
    "script", "style", "iframe", "noscript", "template", "svg", "math", "title", "object", "video",
    "audio", "noembed", "noframes", "xmp",
];

pub(super) fn prepare(text: &str, prep: &Prep, split: bool) -> Prepared {
    let Ok(root) = markdown::to_mdast(text, &ParseOptions::gfm()) else {
        return Prepared {
            pieces: vec![text.into()],
            links: vec![],
            defs: vec![],
            codes: HashSet::new(),
            diagrams: HashSet::new(),
            images: HashSet::new(),
        };
    };
    if let Some(visible) = strip_hidden(&root, text) {
        return prepare(&visible, prep, split);
    }
    let mut defs_map = HashMap::new();
    let mut defs = vec![];
    visit(&root, &mut |n| match n {
        Node::Definition(d) => {
            defs_map
                .entry(d.identifier.clone())
                .or_insert(d.url.clone());
            defs.push(Def::Link(
                d.identifier.clone(),
                d.url.clone(),
                d.title.clone(),
            ));
        }
        Node::FootnoteDefinition(f) => defs.push(Def::Footnote(f.identifier.clone())),
        _ => {}
    });
    let mut edits = vec![];
    let mut links = vec![];
    let (mut codes, mut diagrams, mut images) = (HashSet::new(), HashSet::new(), HashSet::new());
    visit(&root, &mut |n| {
        match n {
            Node::Link(l) => links.push(l.url.clone()),
            Node::LinkReference(r) => {
                if let Some(url) = defs_map.get(&r.identifier) {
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
            Node::Html(h) => collect_html_images(&h.value, prep, &mut images),
            Node::Code(c) => {
                if c.lang.as_deref() == Some("mermaid") && is_closed_fence(text, span) {
                    diagrams.insert(c.value.clone());
                }
                codes.insert(c.value.clone());
            }
            Node::Image(i) => {
                edits.extend(image_link(prep, &i.url, &i.alt, span, &mut images));
            }
            Node::ImageReference(r) => {
                if let Some(url) = defs_map.get(&r.identifier) {
                    edits.extend(image_link(prep, url, &r.alt, span, &mut images));
                }
            }
            _ => {}
        }
    });
    let pieces = if edits.is_empty() {
        if split && defs.is_empty() {
            split_root(&root, text)
        } else {
            vec![text.to_string()]
        }
    } else {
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
        out.push_str(&text[at..]);
        if split && defs.is_empty() {
            pieces(out)
        } else {
            vec![out]
        }
    };
    Prepared {
        pieces,
        links,
        defs,
        codes,
        diagrams,
        images,
    }
}

fn strip_hidden(root: &Node, text: &str) -> Option<String> {
    let (mut code, mut blocks) = (vec![], vec![]);
    visit(root, &mut |n| {
        if let Node::Code(_) | Node::InlineCode(_) = n
            && let Some(p) = n.position()
        {
            let range = p.start.offset..p.end.offset;
            if matches!(n, Node::Code(_)) {
                blocks.push(range.clone());
            }
            code.push(range);
        }
    });
    let dropped: Vec<_> = hidden(text, &code, &blocks).collect();
    if dropped.is_empty() {
        return None;
    }
    let (mut visible, mut at) = (String::new(), 0);
    for range in dropped {
        visible.push_str(&text[at..range.start]);
        at = range.end;
    }
    visible.push_str(&text[at..]);
    Some(visible)
}

pub(super) fn is_closed_fence(text: &str, span: Range<usize>) -> bool {
    let block = &text[span.start..span.end];
    let trimmed = block.strip_suffix('\n').unwrap_or(block);
    let trimmed = trimmed.strip_suffix('\r').unwrap_or(trimmed);
    let Some((first, rest)) = trimmed.split_once('\n') else {
        return false;
    };
    let open = first.trim_start_matches([' ', '\t']);
    let Some(fence @ (b'`' | b'~')) = open.bytes().next() else {
        return false;
    };
    let open_len = open.bytes().take_while(|&b| b == fence).count();
    if open_len < 3 {
        return false;
    }
    let line_start = text[..span.start].rfind('\n').map_or(0, |i| i + 1);
    let in_quote = text[line_start..span.start].contains('>');
    let last = rest.rsplit_once('\n').map_or(rest, |(_, l)| l);
    let close = if in_quote {
        last.trim_start_matches([' ', '\t', '>'])
    } else {
        last.trim_start_matches([' ', '\t'])
    };
    let close_len = close.bytes().take_while(|&b| b == fence).count();
    close_len >= open_len
        && close[close_len..]
            .bytes()
            .all(|b| matches!(b, b' ' | b'\t' | b'\r'))
}

/// `HIDDEN` elements outside code, from their start tag to the end of their end tag.
fn hidden<'a>(
    text: &'a str,
    code: &'a [Range<usize>],
    blocks: &'a [Range<usize>],
) -> impl Iterator<Item = Range<usize>> + 'a {
    let lower = text.to_ascii_lowercase();
    let in_code = |offset: usize| code.iter().any(|c| c.contains(&offset));
    let mut at = 0;
    std::iter::from_fn(move || {
        loop {
            let start = at + lower[at..].find('<')?;
            at = start + 1;
            let rest = &lower[at..];
            let Some(tag) = HIDDEN.iter().find(|t| {
                rest.starts_with(**t)
                    && rest[t.len()..].starts_with([' ', '\t', '\n', '\r', '/', '>'])
            }) else {
                continue;
            };
            let open_end = at + rest.find('>')? + 1;
            if in_code(start) || in_code(open_end - 1) {
                continue;
            }
            let close = if lower[..open_end].ends_with("/>") {
                Some(open_end)
            } else {
                close_tag(&lower, open_end, tag)
                    .filter(|&(close_start, end)| !in_code(close_start) && !in_code(end - 1))
                    .map(|(_, end)| end)
            };
            let Some(end) = close else {
                continue;
            };
            if has_blank_line(&lower[start..end])
                || blocks.iter().any(|b| b.start < end && start < b.end)
            {
                continue;
            }
            at = end;
            return Some(start..end);
        }
    })
}

fn close_tag(lower: &str, from: usize, tag: &str) -> Option<(usize, usize)> {
    let needle = format!("</{tag}");
    let mut search = from;
    while let Some(i) = lower[search..].find(&needle) {
        let start = search + i;
        let after = start + needle.len();
        if lower[after..].starts_with([' ', '\t', '\n', '\r', '>']) {
            let end = after + lower[after..].find('>')? + 1;
            return Some((start, end));
        }
        search = after;
    }
    None
}

fn has_blank_line(text: &str) -> bool {
    text.split('\n')
        .any(|line| line.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\r')))
}

/// About how much text is laid out in a frame.
pub(super) const PIECE: usize = 4 << 10;

fn split_root(root: &Node, text: &str) -> Vec<String> {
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

/// `text` cut before top-level blocks into pieces of about `PIECE` bytes, or whole when it has
/// definitions, as the view resolves references only within a piece.
pub(super) fn pieces(text: String) -> Vec<String> {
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
    split_root(&root, &text)
}

pub(super) fn visit(node: &Node, f: &mut impl FnMut(&Node)) {
    f(node);
    for child in node.children().into_iter().flatten() {
        visit(child, f);
    }
}

fn image_link(
    prep: &Prep,
    url: &str,
    alt: &str,
    span: Range<usize>,
    images: &mut HashSet<String>,
) -> Option<(Range<usize>, String)> {
    if url.is_empty() {
        return Some((span, String::new()));
    }
    if prep.image(url).is_some() {
        images.insert(url.to_owned());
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

fn collect_html_images(html: &str, prep: &Prep, out: &mut HashSet<String>) {
    let lower = html.to_ascii_lowercase();
    let mut from = 0;
    while let Some(start) = lower[from..].find("<img").map(|i| from + i) {
        from = start + 4;
        if !lower[from..].starts_with(|c: char| c.is_whitespace() || c == '/' || c == '>') {
            continue;
        }
        let Some(end) = lower[start..].find('>').map(|i| start + i + 1) else {
            break;
        };
        if let Some(src) = attr(&html[start..end], "src").filter(|s| !s.is_empty())
            && prep.image(src).is_some()
        {
            out.insert(src.to_owned());
        }
        from = end;
    }
}

/// Raw HTML as text, each `<img>` a link to its source.
pub(super) fn escape_html(html: &str) -> String {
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

/// GitHub's anchor for a heading.
pub(super) fn slug(text: &str) -> String {
    let kept = text.trim().to_lowercase();
    let kept = kept
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace() || "_-".contains(*c));
    kept.map(|c| if c.is_whitespace() { '-' } else { c })
        .collect()
}

/// The top-level blocks, by the view's own options: the rows of its list.
fn blocks(source: &str) -> Vec<Node> {
    let mut options = ParseOptions::gfm();
    options.constructs.math_text = true;
    options.constructs.math_flow = true;
    match markdown::to_mdast(source, &options) {
        Ok(Node::Root(root)) => root.children,
        _ => Vec::new(),
    }
}

/// The lines the top-level blocks start at, counted from 1.
pub(super) fn block_lines(source: &str) -> Vec<usize> {
    let blocks = blocks(source);
    let starts = blocks.iter().filter_map(Node::position);
    starts.map(|p| p.start.line).collect()
}

/// The first heading whose slug is `id`: its top-level block and its source range.
pub(super) fn heading(source: &str, id: &str) -> Option<(usize, Range<usize>)> {
    blocks(source).iter().enumerate().find_map(|(i, block)| {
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
