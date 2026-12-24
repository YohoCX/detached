// Moved from gpui-component 0.9.0, `highlighter/registry.rs` and `highlighter/highlighter.rs` (Apache-2.0, see `LICENSE-gpui-component.txt`).
//! The colors of code, by the names the grammars' queries give its parts.

use std::ops::Range;

use gpui_kit::{FontStyle, FontWeight, HighlightStyle, Hsla, base::input::HighlightStyleResolver};

/// Styled runs of a text, in order.
pub type Styles = Vec<(Range<usize>, HighlightStyle)>;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Colors {
    pub keyword: Hsla,
    pub string: Hsla,
    pub constant: Hsla,
    pub type_: Hsla,
    pub function: Hsla,
    pub number: Hsla,
    pub comment: Hsla,
    pub variable: Hsla,
    pub punctuation: Hsla,
    /// A heading in Markdown.
    pub title: Hsla,
    /// Code in Markdown.
    pub literal: Hsla,
    pub link: Hsla,
}

impl Colors {
    pub fn of(c: crate::theme::Colors) -> Self {
        Self {
            keyword: c.kw,
            string: c.string,
            constant: c.number,
            type_: c.ty,
            function: c.func,
            number: c.number,
            comment: c.t3,
            variable: c.plain(),
            punctuation: c.plain(),
            title: c.t1,
            literal: c.string,
            link: c.run_word,
        }
    }
}

impl HighlightStyleResolver for Colors {
    fn style(&self, name: &str) -> Option<HighlightStyle> {
        let color = match name {
            "keyword" | "preproc" | "tag" => self.keyword,
            "string.escape" | "string.special.symbol" => self.constant,
            "boolean" | "constant" | "attribute" | "variable.special" => self.constant,
            "string" => self.string,
            "type" | "constructor" | "enum" => self.type_,
            "function" => self.function,
            "number" => self.number,
            "comment" => self.comment,
            "variable" | "property" => self.variable,
            "operator" | "punctuation" => self.punctuation,
            "title" => self.title,
            "text.literal" | "text.code.span" => self.literal,
            "link_text" => self.link,
            "link_uri" => {
                return Some(HighlightStyle {
                    font_style: Some(FontStyle::Italic),
                    ..self.link.into()
                });
            }
            "emphasis" => return Some(FontStyle::Italic.into()),
            "emphasis.strong" => return Some(FontWeight::BOLD.into()),
            _ => return self.style(name.rsplit_once('.')?.0),
        };
        Some(color.into())
    }
}

/// Runs that cover `range` without overlaps: a later style lies over the earlier ones.
pub fn flatten(range: Range<usize>, styles: Styles) -> Styles {
    let mut edges: Vec<_> = styles
        .iter()
        .enumerate()
        .filter(|(_, (run, _))| !run.is_empty())
        .flat_map(|(ix, (run, _))| [(run.start, true, ix), (run.end, false, ix)])
        .collect();
    edges.sort_unstable();
    let mut runs: Styles = Vec::new();
    let mut push = |run: Range<usize>, style| match runs.last_mut() {
        _ if run.is_empty() => {}
        Some((last, same)) if *same == style => last.end = run.end,
        _ => runs.push((run, style)),
    };
    let mut open: Vec<usize> = Vec::new();
    let mut at = range.start;
    for (edge, starts, ix) in edges {
        let style = open.iter().fold(HighlightStyle::default(), |style, &ix| {
            style.highlight(styles[ix].1)
        });
        push(at..edge, style);
        at = edge;
        match open.binary_search(&ix) {
            Err(place) if starts => open.insert(place, ix),
            Ok(place) if !starts => drop(open.remove(place)),
            _ => {}
        }
    }
    push(at..range.end, HighlightStyle::default());
    runs
}
