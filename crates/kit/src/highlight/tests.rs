// Moved from gpui-component 0.9.0, `highlighter/highlighter.rs` (Apache-2.0, see `LICENSE-gpui-component.txt`).
use std::{ops::Range, sync::atomic::AtomicBool, time::Instant};

use gpui_kit::base::input::{HighlightStyleResolver, Rope};
use gpui_kit::{FontStyle, FontWeight, HighlightStyle, Hsla, blue, green, hsla, red};
use tree_sitter::{InputEdit, Point};

use super::grammar::{Pace, bytes_from};
use super::injections::{MAX_LAYERS, has_inline, name_at};
use super::*;

fn colors() -> Colors {
    let color = |i: usize| hsla(i as f32 / 12., 1., 0.5, 1.);
    Colors {
        keyword: color(0),
        string: color(1),
        constant: color(2),
        type_: color(3),
        function: color(4),
        number: color(5),
        comment: color(6),
        variable: color(7),
        punctuation: color(8),
        title: color(9),
        literal: color(10),
        link: color(11),
    }
}

fn syntax(tag: &str, text: &str) -> Syntax {
    Syntax::of(Language::of_tag(tag).unwrap(), text)
}

#[track_caller]
fn assert_named(syntax: &Syntax, part: &str, name: &str) {
    let text = syntax.text.to_string();
    let start = text.find(part).unwrap();
    let found = syntax
        .captures(0..text.len())
        .iter()
        .any(|(bytes, n)| *n == name && bytes.start <= start && bytes.end >= start + part.len());
    assert!(found, "{part:?} is no {name}");
}

fn injected<'a>(syntax: &'a Syntax, name: &'a str) -> impl Iterator<Item = &'a injections::Layer> {
    syntax
        .layers
        .iter()
        .filter(move |l| l.language.name == name)
}

#[test]
fn every_language_compiles_and_has_its_own_names() {
    for language in Language::all() {
        assert!(language.grammar().is_some(), "{language:?}");
        assert_eq!(Language::of_tag(language.name), Some(language));
    }
}

#[test]
fn files_and_fences_name_their_language() {
    for (path, name) in [
        ("src/main.RS", "rust"),
        ("src/App.jsx", "javascript"),
        ("C:\\src\\lib.hpp", "cpp"),
        ("a/Dockerfile", "dockerfile"),
        ("Jakefile", "javascript"),
        ("x.vue", "html"),
        (".babelrc", "text"),
        ("a.b/rust", "text"),
        ("notes.txt", "text"),
    ] {
        assert_eq!(Language::of_path(path).name, name, "{path}");
    }
    for (tag, name) in [
        ("C++", "cpp"),
        ("shell", "bash"),
        ("yml", "yaml"),
        ("jsonc", "json"),
    ] {
        assert_eq!(Language::of_tag(tag).unwrap().name, name);
    }
    assert_eq!(Language::of_tag("text"), None);
}

#[test]
fn queries_of_our_own_name_the_parts() {
    let check = |tag: &str, text: &str, parts: &[(&str, &str)]| {
        let syntax = syntax(tag, text);
        for (part, name) in parts {
            assert_named(&syntax, part, name);
        }
    };
    let tsx = "const App = (p: Props) => <div className=\"a\">{p.size + 12}</div>;";
    check(
        "tsx",
        tsx,
        &[
            ("const", "keyword"),
            ("Props", "type"),
            ("div", "tag"),
            ("className", "attribute"),
            ("12", "number"),
        ],
    );
    let csharp = "// note\nclass Box { string Name = \"a\"; int Size() { return 12; } }";
    check(
        "c#",
        csharp,
        &[
            ("// note", "comment"),
            ("class", "keyword"),
            ("Box", "type"),
            ("\"a\"", "string"),
            ("Size", "function"),
            ("12", "number"),
        ],
    );
    let graphql = "# note\ntype User { age(min: Int = 12): Int! @old(why: \"a\") }";
    check(
        "gql",
        graphql,
        &[
            ("# note", "comment"),
            ("type", "keyword"),
            ("User", "type"),
            ("Int", "type"),
            ("12", "number"),
            ("old", "attribute"),
            ("\"a\"", "string"),
        ],
    );
    let proto = "syntax = \"proto3\";\n// note\nmessage User { repeated Item items = 12; }";
    check(
        "protobuf",
        proto,
        &[
            ("\"proto3\"", "string"),
            ("message", "keyword"),
            ("// note", "comment"),
            ("User", "type"),
            ("Item", "type"),
            ("12", "number"),
        ],
    );
}

#[test]
fn plain_text_is_one_run_without_a_style() {
    let syntax = Syntax::of(Language::plain(), "hello {\"a\": 1}");
    assert_eq!(
        syntax.styles(0..14, &colors()),
        [(0..14, HighlightStyle::default())]
    );
}

#[test]
fn an_old_tree_reads_and_colors_whole_characters() {
    let text = Rope::from("# \u{4f60}\n*a*");
    let inside = 3;
    assert_eq!(bytes_from(&text, inside), &"\u{4f60}\n*a*".as_bytes()[1..]);
    assert_eq!(bytes_from(&text, text.len() + 4), b"");
    assert_eq!(name_at(&text, inside..text.len()), None);
    assert_eq!(name_at(&text, 2..5), Some("\u{4f60}".into()));
    let range = |start_byte, end_byte| tree_sitter::Range {
        start_byte,
        end_byte,
        start_point: Point::new(0, 0),
        end_point: Point::new(0, 0),
    };
    assert!(!has_inline(&text, &range(inside, inside + 1)));
    assert!(has_inline(&text, &range(inside, text.len() + 4)));
    assert!(!has_inline(&text, &range(text.len() + 1, text.len() + 4)));

    let mut syntax = syntax("markdown", "# hello world\n*emphasis* and `code` here\n");
    let text =
        Rope::from("# \u{4f60}\u{597d}\u{4e16}\u{754c}\n\u{4f60}*\u{4e16}\u{754c}* `\u{4ee3}`\n");
    syntax.edit(&[], &text);
    for (run, _) in syntax.styles(0..text.len(), &colors()) {
        assert!(text.is_char_boundary(run.start) && text.is_char_boundary(run.end));
    }
}

#[test]
fn styles_and_scripts_in_html_have_their_own_colors() {
    let syntax = syntax(
        "html",
        "<style>\n.card { color: #336699; }\n</style>\n<script>\nconst answer = 42;\n</script>\n",
    );
    assert_named(&syntax, "color", "property");
    assert_named(&syntax, "#336699", "string.special");
    assert_named(&syntax, "const", "keyword");
    assert_named(&syntax, "answer", "variable");
}

#[test]
fn fences_in_markdown_have_the_colors_of_their_language() {
    let text = "```rs\nfn first() {}\n```\n\n```rust\nfn second() {}\n```\n\n```nothing\nx\n```\n";
    let syntax = syntax("markdown", text);
    assert_eq!(syntax.layers.len(), 2);
    assert_named(&syntax, "first", "function");
    assert_named(&syntax, "second", "function");
    let keyword = text.find("fn first").unwrap();
    let styles = syntax.styles(0..text.len(), &colors());
    assert!(styles.contains(&(keyword..keyword + 2, colors().keyword.into())));
}

#[test]
fn a_dockerfile_shows_the_shell_in_it() {
    let syntax = syntax("dockerfile", "FROM debian\nRUN echo \"hi\" && exit\n");
    assert_named(&syntax, "FROM", "keyword");
    assert_named(&syntax, "echo", "function");
}

#[test]
fn html_tags_around_php_blocks_pair_up() {
    let text = "<?php $x = 1; ?>\n<ul>\n<?php foreach ($a as $b): ?>\n<li><?php echo $b; ?></li>\n\
                <?php endforeach; ?>\n</ul>\n";
    let syntax = syntax("php", text);
    for tag in ["ul>\n<?php f", "li>\n", "ul>\n"] {
        let start = text.rfind(tag).unwrap();
        let named = syntax.captures(start..start + 2);
        assert!(named.iter().any(|(_, name)| *name == "tag"), "{tag}");
    }
}

#[test]
fn an_edited_text_gets_the_colors_of_a_new_one() {
    let mut text = String::from(
        "# Title\n\nSome *emphasis* and `code`.\n\n```rust\nfn first() {}\n```\n\n\
         More **bold** text.\n\n```html\n<b>x</b>\n```\n",
    );
    let point = |text: &str, at: usize| {
        let before = &text[..at];
        let line = before.rfind('\n').map_or(0, |ix| ix + 1);
        Point::new(before.matches('\n').count(), at - line)
    };
    let mut edited = syntax("markdown", &text);
    for (old, new) in [
        ("# Title", "# Longer title"),
        ("fn first", "fn renamed_first"),
        ("*emphasis*", "*more emphasis*"),
        ("text.", "text with `span`."),
        ("<b>x</b>", "<i>y</i>\n<b>x</b>"),
        ("# Longer title\n\n", ""),
    ] {
        let start = text.find(old).unwrap();
        let changed = text.replacen(old, new, 1);
        let edit = InputEdit {
            start_byte: start,
            old_end_byte: start + old.len(),
            new_end_byte: start + new.len(),
            start_position: point(&text, start),
            old_end_position: point(&text, start + old.len()),
            new_end_position: point(&changed, start + new.len()),
        };
        text = changed;
        edited.edit(&[edit], &Rope::from_str(&text));
        edited = edited
            .parsed(&Pace::Unless(&AtomicBool::new(false)))
            .unwrap();
        assert_eq!(
            edited.styles(0..text.len(), &colors()),
            syntax("markdown", &text).styles(0..text.len(), &colors()),
            "{old:?} to {new:?}"
        );
    }
}

#[test]
fn injected_languages_are_bounded() {
    let fences: String = (0..MAX_LAYERS + 128)
        .map(|i| format!("```rust\nfn function_{i}() {{}}\n```\n"))
        .collect();
    let many = syntax("markdown", &format!("{fences}\nparagraph *inline*\n"));
    assert_eq!(injected(&many, "rust").count(), MAX_LAYERS);
    assert_eq!(injected(&many, "markdown_inline").count(), 1);

    let long: String = (0..5000)
        .map(|i| format!("paragraph {i} *x*\n\n"))
        .collect();
    let long = syntax("markdown", &long);
    assert_eq!(long.layers.len(), 1);
    assert!(long.layers[0].ranges().len() <= 4096);

    assert!(syntax("markdown", "plain\n\nprose\n").layers.is_empty());
}

#[test]
fn code_spans_of_list_items_stay_apart() {
    let syntax = syntax("markdown", "- `one`\n- `two`\n- `three`\n\nLater `four`\n");
    for part in ["one", "two", "three", "four"] {
        assert_named(&syntax, part, "text.code.span");
    }
    let later = syntax.captures(28..33);
    assert!(!later.iter().any(|(_, name)| *name == "text.code.span"));
}

#[test]
fn bold_and_italic_add_up() {
    let text = "This has **_bold and italic_** and **bold _with_ italic** text.";
    let styles = syntax("markdown", text).styles(0..text.len(), &colors());
    for part in ["bold and italic", "with"] {
        let start = text.find(part).unwrap();
        let (_, style) = styles.iter().find(|(run, _)| run.contains(&start)).unwrap();
        assert_eq!(style.font_weight, Some(FontWeight::BOLD));
        assert_eq!(style.font_style, Some(FontStyle::Italic));
    }
}

#[test]
fn a_name_falls_back_to_its_group() {
    let colors = colors();
    assert_eq!(colors.style("keyword.modifier"), colors.style("keyword"));
    assert_eq!(colors.style("string.escape"), colors.style("constant"));
    assert_eq!(colors.style("none"), None);
}

#[test]
fn later_styles_lie_over_earlier_ones() {
    let run = |bytes: Range<usize>, color: Hsla| (bytes, HighlightStyle::from(color));
    let plain = |bytes: Range<usize>| (bytes, HighlightStyle::default());
    let styles = vec![
        run(5..11, red()),
        run(10..15, green()),
        run(29..35, blue()),
        run(30..32, red()),
        run(35..40, green()),
        run(50..50, red()),
    ];
    assert_eq!(
        flatten(0..65, styles),
        [
            plain(0..5),
            run(5..10, red()),
            run(10..15, green()),
            plain(15..29),
            run(29..30, blue()),
            run(30..32, red()),
            run(32..35, blue()),
            run(35..40, green()),
            plain(40..65),
        ]
    );
}

#[test]
fn a_parse_stops_when_nobody_wants_it() {
    let text = "fn a() { b!(c); }\n".repeat(20_000);
    let mut syntax = Syntax::new(Language::of_tag("rust").unwrap());
    syntax.text = Rope::from_str(&text);
    assert!(
        syntax
            .parsed(&Pace::Unless(&AtomicBool::new(true)))
            .is_none()
    );
    syntax.language.grammar();
    assert!(syntax.parsed(&Pace::Until(Instant::now())).is_none());
}
