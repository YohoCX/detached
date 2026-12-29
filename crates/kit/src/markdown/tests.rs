use std::time::Duration;

use ::markdown::ParseOptions;
use gpui_kit::base::markdown_ast::Node;
use gpui_kit::base::test_support::texts;
use gpui_kit::base::text::CodeBlock;
use gpui_kit::test::{ElementSnapshot, TestQueryExt, TestWindowExt};
use gpui_kit::{ImageFormat, TestAppContext, VisualTestContext};

use super::image::decode_base64;
use super::prepare::{escape_html, is_closed_fence, pieces, slug, visit};
use super::*;
use crate::stage::stage;

fn agent_options(breaks: bool) -> Options {
    Options {
        breaks,
        escape_html: true,
        allow_image: Some(Arc::new(|_| None)),
        ..Options::default()
    }
}

fn rendered(md: &str, cx: &mut TestAppContext) -> String {
    cx.update(gpui_kit::init);
    let state = cx.new(|cx| TextViewState::markdown(md, cx));
    cx.run_until_parked();
    state.read_with(cx, |s, _| s.rendered_text().as_str().to_string())
}

#[gpui_kit::test]
fn keeps_task_list_checkboxes_and_drops_other_inputs(cx: &mut TestAppContext) {
    let md = "- [x] done\n- [ ] todo\n\n<input type=\"text\" value=\"x\">";
    assert_eq!(Options::default().prepare(md), md);
    let mut boxes = vec![];
    let root = ::markdown::to_mdast(md, &ParseOptions::gfm()).unwrap();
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
    assert_eq!(opts.prepare("<script>hidden</script>"), "");
    assert_eq!(
        opts.prepare("<div>visible<script>hidden</script></div>"),
        "&lt;div&gt;visible&lt;/div&gt;"
    );
    assert_eq!(
        opts.prepare("`<script>hidden</script>`"),
        "`<script>hidden</script>`"
    );
}

#[test]
fn agent_images_are_links_and_never_load() {
    let opts = agent_options(true);
    let source = "![inline](https://example.invalid/a.png)\n\n![reference][r]\n\n[r]: https://example.invalid/b.png\n\n<img src=\"https://example.invalid/c.png\">";
    let text = opts.prepare(source);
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
        "A", "AA", "AAA", "AB==", "AAB=", "AA==AAAA", "AAA=AAAA", "A===", "====", "A$==", "Zm-v",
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
    let opts = Options {
        breaks: true,
        ..Options::default()
    };
    let p = opts.prepare(&md);
    assert!(
        !p.contains("<script") && !p.contains("<style") && !p.contains("<iframe"),
        "{p}"
    );
    assert!(p.contains(r#"<img src="https://x/a.png""#), "{p}");
    assert!(is_safe_image("https://x/a.png"));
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
fn streaming_a_split_fence_and_long_reply_matches_the_finished_markdown(cx: &mut TestAppContext) {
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
    let prepared = opts.prepare(&reply);
    let expected = rendered(&prepared, cx);
    md.update(cx, |md, cx| {
        md.set_text(body.clone(), cx);
        md.set_text(format!("{body}**last"), cx);
        md.set_text(reply, cx);
    });
    cx.run_until_parked();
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
    let opts = Options {
        page: true,
        ..Options::default()
    };
    let m = cx.new(|cx| Markdown::new(long, opts, cx));
    assert!(m.read_with(cx, |m, _| m.preparing.is_some()));
    m.update(cx, |m, cx| m.set_text("short", cx));
    cx.run_until_parked();
    assert_eq!(m.read_with(cx, |m, _| m.fed), "short".len());
}

#[test]
fn breaks_turn_lone_newlines_outside_code_into_hard_breaks() {
    let md = "a\nb\r\nc\n\n```\nd\ne\n```\n\n`f\ng` h";
    let want = "a\\\nb\\\r\nc\n\n```\nd\ne\n```\n\n`f\ng` h";
    let with_breaks = Options {
        breaks: true,
        ..Options::default()
    };
    assert_eq!(with_breaks.prepare(md), want);
    assert_eq!(Options::default().prepare(md), md);
}

#[test]
fn closed_mermaid_fence_detection() {
    let open_cases = [
        "```mermaid",
        "```mermaid\n",
        "```mermaid\ngraph TD; A-->B",
        "```mermaid\ngraph TD; A-->B\n",
        "```mermaid\ngraph TD; A-->B\n``",
        "```mermaid\ngraph TD; A-->B\n~~~",
        "```mermaid\ngraph TD; A-->B\n```extra",
        "````mermaid\ngraph TD; A-->B\n```",
    ];
    for src in open_cases {
        assert!(
            !is_closed_fence(src, 0..src.len()),
            "expected open: {src:?}"
        );
    }
    let closed_cases = [
        "```mermaid\ngraph TD; A-->B\n```",
        "```mermaid\ngraph TD; A-->B\n```\n",
        "```mermaid\r\ngraph TD; A-->B\r\n```\r\n",
        "```mermaid\ngraph TD; A-->B\n```  ",
        "~~~mermaid\ngraph TD; A-->B\n~~~~",
        "```mermaid\n```",
    ];
    for src in closed_cases {
        assert!(
            is_closed_fence(src, 0..src.len()),
            "expected closed: {src:?}"
        );
    }
    let quoted = "> ```mermaid\n> graph TD; A-->B\n> ```";
    assert!(is_closed_fence(quoted, 2..quoted.len()));
    let listed = "- ```mermaid\n  graph TD; A-->B\n  ```";
    assert!(is_closed_fence(listed, 2..listed.len()));
}

#[gpui_kit::test]
fn streaming_bracket_colon_in_code_or_prose_does_not_reparse(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let opts = agent_options(true);
    let md = cx.new(|cx| Markdown::new("Start ", opts.clone(), cx));
    let state = md.read_with(cx, |m, _| m.state.clone());

    let non_defs = [
        "Start \n```md\n[code]: https://example.com\n```\n",
        "Start \n```md\n[code]: https://example.com\n```\nfoo[bar]: baz",
        "Start \n```md\n[code]: https://example.com\n```\nfoo[bar]: baz\nmore text",
        "See [Read][guide].\n\n",
    ];
    for step in non_defs {
        md.update(cx, |m, cx| m.set_text(step, cx));
    }
    assert_eq!(md.read_with(cx, |m, _| m.reparses), 0);

    let with_def = "See [Read][guide].\n\n[guide]: README.md";
    md.update(cx, |m, cx| m.set_text(with_def, cx));
    assert_eq!(md.read_with(cx, |m, _| m.reparses), 1);

    let after_def = format!("{with_def}\n\nMore prose.");
    let final_text = format!("{after_def} Still streaming.");
    md.update(cx, |m, cx| m.set_text(after_def, cx));
    md.update(cx, |m, cx| m.set_text(final_text.clone(), cx));
    assert_eq!(md.read_with(cx, |m, _| m.reparses), 1);

    cx.run_until_parked();
    let expected = rendered(&opts.prepare(&final_text), cx);
    assert_eq!(
        state.read_with(cx, |s, _| s.rendered_text().as_str().to_owned()),
        expected
    );
    assert_eq!(md.read_with(cx, |m, _| m.links().to_vec()), ["README.md"]);
}

/// The view as drawn, once everything it asked for has come.
fn drawn(
    text: &str,
    options: Options,
    cx: &mut TestAppContext,
) -> (Entity<Markdown>, VisualTestContext) {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let md = cx.new(|cx| Markdown::new(text.to_string(), options, cx));
    let view = md.clone();
    let mut window = stage(cx, move |_, _| view.clone());
    settle(&mut window);
    (md, window)
}

fn settle(cx: &mut VisualTestContext) {
    for _ in 0..4 {
        cx.run_until_parked();
        cx.update(|w, cx| w.render_frame(cx));
    }
}

fn styles_of(md: &Entity<Markdown>, tag: &str, code: &str, cx: &mut VisualTestContext) -> usize {
    let block = CodeBlock::from_code(code.to_string(), Some(tag.to_string()));
    md.read_with(cx, |m, _| (m.paint.as_ref().unwrap().painter)(&block).len())
}

#[gpui_kit::test]
fn code_gets_its_colors_even_when_its_grammar_is_not_ready_yet(cx: &mut TestAppContext) {
    let code = "fn main() { let a = 1; }";
    let (md, mut cx) = drawn(&format!("```rs\n{code}\n```"), Options::default(), cx);
    assert!(styles_of(&md, "rs", code, &mut cx) > 3);
    assert_eq!(styles_of(&md, "nope", code, &mut cx), 0);
}

#[gpui_kit::test]
fn colors_of_code_that_is_gone_go_too(cx: &mut TestAppContext) {
    let (md, mut cx) = drawn("```json\n[1]\n```", Options::default(), cx);
    let kept =
        |cx: &mut VisualTestContext| md.read_with(cx, |m, _| m.paint.as_ref().unwrap().len());
    assert_eq!(kept(&mut cx), 1);
    md.update(&mut cx, |m, cx| m.set_text("```json\n[1, 2]\n```", cx));
    settle(&mut cx);
    assert_eq!(kept(&mut cx), 1);
    md.update(&mut cx, |m, cx| m.set_text("No code.", cx));
    settle(&mut cx);
    assert_eq!(kept(&mut cx), 0);
}

#[gpui_kit::test]
fn a_diagram_is_drawn_once_its_fence_closes_and_goes_with_its_text(cx: &mut TestAppContext) {
    let source = "graph TD;\nA-->B";
    let open = format!("```mermaid\n{source}\n``");
    let (md, mut cx) = drawn(&open, agent_options(true), cx);
    assert!(md.read_with(&cx, |m, _| m.closed.is_empty() && m.diagrams.is_empty()));
    let picture = |cx: &mut VisualTestContext| cx.update(|w, _| w.try_find("md.diagram").is_some());
    assert!(!picture(&mut cx));
    md.update(&mut cx, |m, cx| m.set_text(format!("{open}`"), cx));
    settle(&mut cx);
    assert!(picture(&mut cx));
    md.update(&mut cx, |m, cx| m.set_text(format!("{open}`\n\nDone."), cx));
    assert_eq!(md.read_with(&cx, |m, _| m.diagrams.len()), 1);
    let colors = cx.update(|_, cx| {
        let mut theme = crate::theme::theme(cx).clone();
        theme.colors = crate::theme::colors_of("Dracula", !theme.colors.dark()).unwrap();
        theme.clone().install(cx);
        theme.colors
    });
    settle(&mut cx);
    assert!(md.read_with(&cx, |m, _| m.diagrams[source].0 == colors));
    md.update(&mut cx, |m, cx| m.set_text("No diagram here.", cx));
    assert!(md.read_with(&cx, |m, _| m.diagrams.is_empty()));
}

#[test]
fn a_diagram_that_cannot_be_drawn_says_why() {
    let colors = crate::theme::colors_of("Dracula", false).unwrap();
    assert!(diagram::draw("graph TD; A-->B", colors).is_ok());
    let error = diagram::draw("graph TD; A-->", colors).unwrap_err();
    assert!(error.contains("invalid flowchart edge syntax"), "{error}");
}

#[gpui_kit::test]
fn copy_takes_the_whole_block_and_says_so(cx: &mut TestAppContext) {
    let (_, mut cx) = drawn("```sh\nmake kit\nmake check\n```", Options::default(), cx);
    let label =
        |cx: &mut VisualTestContext| cx.update(|w, _| w.find("md.copy").label().map(str::to_owned));
    assert_eq!(label(&mut cx).as_deref(), Some("Copy the code"));
    cx.update(|w, cx| w.click("md.copy", cx));
    settle(&mut cx);
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some("make kit\nmake check"));
    assert_eq!(label(&mut cx).as_deref(), Some("Copied"));
    cx.executor().advance_clock(Duration::from_secs(2));
    settle(&mut cx);
    assert_eq!(label(&mut cx).as_deref(), Some("Copy the code"));
}

#[gpui_kit::test]
fn the_pointer_selects_nothing_after_copy(cx: &mut TestAppContext) {
    use gpui_kit::base::TextSelection;
    use gpui_kit::{Modifiers, MouseButton, point, px};

    let blocks = [
        "```sh\nmake kit\n```",
        "| a | b |\n|---|---|\n| 1 | 2 |",
        "> First line.\n>\n> Second line.",
    ];
    for block in blocks {
        let text = format!("{block}\n\nWords under the block.\n\nMore words under it.");
        let (_, mut cx) = drawn(&text, Options::default(), cx);
        let selected = |cx: &mut VisualTestContext| {
            cx.update(|w, cx| TextSelection::selected_text(w, cx).to_string())
        };
        let bottom = cx.update(|w, _| w.find("markdown").bounds().bottom_left());
        cx.update(|w, cx| w.click("md.copy", cx));
        cx.simulate_mouse_move(bottom + point(px(60.), px(-4.)), None, Modifiers::none());
        settle(&mut cx);
        assert_eq!(selected(&mut cx), "", "{block}");

        let left = MouseButton::Left;
        let (from, to) = (
            bottom + point(px(1.), px(-10.)),
            bottom + point(px(60.), px(-10.)),
        );
        cx.simulate_mouse_down(from, left, Modifiers::none());
        cx.simulate_mouse_move(to, Some(left), Modifiers::none());
        cx.simulate_mouse_up(to, left, Modifiers::none());
        let made = selected(&mut cx);
        assert!(!made.is_empty(), "{block}");
        cx.simulate_mouse_move(bottom + point(px(1.), px(-60.)), None, Modifiers::none());
        settle(&mut cx);
        assert_eq!(selected(&mut cx), made, "{block}");
    }
}

#[gpui_kit::test]
fn an_image_is_loaded_once_from_where_the_policy_says(cx: &mut TestAppContext) {
    let asked = Rc::new(std::cell::RefCell::new(vec![]));
    let log = asked.clone();
    let options = Options {
        allow_image: Some(Arc::new(|url| Some(format!("repo/{url}")))),
        load_image: Some(Rc::new(move |url, from, _, _| {
            log.borrow_mut().push((url, from));
            None
        })),
        ..Options::default()
    };
    let (_, _cx) = drawn("![a](a.png) and ![again](a.png)", options, cx);
    assert_eq!(
        *asked.borrow(),
        [("a.png".to_string(), "repo/a.png".to_string())]
    );
}

#[test]
fn clean_quote_strips_markdown_keeps_bullets_and_expands_links() {
    let raw = concat!(
        "> **Heads up**: run `cargo test` in the workspace.\n",
        ">\n",
        "> - *First* check [the guide](https://example.com/guide)\n",
        "> - Second check ~~old~~ [notes][n]\n",
        ">   - Nested item\n",
        "> 1. Numbered step\n",
        ">\n",
        "> ```sh\n",
        "> make check\n",
        "> ```\n",
        ">\n",
        "> [n]: https://example.com/notes",
    );
    let want = concat!(
        "Heads up: run cargo test in the workspace.\n",
        "\n",
        "- First check https://example.com/guide\n",
        "- Second check old https://example.com/notes\n",
        "  - Nested item\n",
        "\n",
        "1. Numbered step\n",
        "\n",
        "make check",
    );
    assert_eq!(clean_quote(raw), want);
}

#[gpui_kit::test]
fn a_multiline_quote_has_copy_in_sight_and_right_click_copies_markdown(cx: &mut TestAppContext) {
    let (_, mut one) = drawn("> Just one line.", Options::default(), cx);
    assert!(one.update(|w, _| w.try_find("md.copy").is_none()));

    let md = "> First **bold** line with `code`.\n>\n> - Check [docs](https://example.com/docs)";
    let (_, mut cx) = drawn(md, Options::default(), cx);
    let visible = cx.update(|w, _| w.find("md.copy").visible());
    assert!(visible, "Copy is visible without the pointer");
    cx.update(|w, cx| w.click("md.copy", cx));
    settle(&mut cx);
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(
        copied.as_deref(),
        Some("First bold line with code.\n\n- Check https://example.com/docs")
    );

    cx.update(|w, cx| w.right_click(("md.quote", 0_usize), cx));
    settle(&mut cx);
    assert_eq!(
        cx.update(|w, _| w.find("md.quote.copyMarkdown").label().map(str::to_owned)),
        Some("Copy as Markdown".to_string())
    );
    cx.update(|w, cx| w.click("md.quote.copyMarkdown", cx));
    settle(&mut cx);
    let raw = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(raw.as_deref(), Some(md));
}

#[gpui_kit::test]
fn a_long_page_opens_at_a_line_and_tells_the_one_it_is_scrolled_to(cx: &mut TestAppContext) {
    let text = "one\ntwo\n\n".repeat(PIECE);
    let options = Options {
        page: true,
        ..Options::default()
    };
    let (md, mut window) = drawn(&text, options, cx);
    let line = |cx: &mut VisualTestContext| md.read_with(cx, |m, cx| m.line(cx));
    let top = |cx: &mut VisualTestContext| {
        md.read_with(cx, |m, cx| {
            m.state.read(cx).list_state().logical_scroll_top().item_ix
        })
    };
    assert_eq!(line(&mut window), None, "it was not scrolled");
    md.update(&mut window, |m, cx| m.show_line(302, cx));
    settle(&mut window);
    assert_eq!(top(&mut window), 100);
    assert_eq!(line(&mut window), None, "it stands where it was put");
    md.update(&mut window, |m, cx| {
        m.state.read(cx).list_state().scroll_to(ListOffset {
            item_ix: 40,
            offset_in_item: px(0.),
        });
        cx.notify();
    });
    settle(&mut window);
    assert_eq!(line(&mut window), Some(121));
    md.update(&mut window, |m, cx| m.show_line(3 * PIECE as u32 - 2, cx));
    settle(&mut window);
    assert_eq!(line(&mut window), None, "the end does not go to the top");
}

#[gpui_kit::test]
fn a_page_not_drawn_yet_opens_at_a_line(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let text = "one\ntwo\n\n".repeat(2 * PIECE);
    let options = Options {
        page: true,
        ..Options::default()
    };
    let md = cx.new(|cx| Markdown::new(text, options, cx));
    md.update(cx, |m, cx| m.show_line(302, cx));
    let view = md.clone();
    let mut window = stage(cx, move |_, _| view.clone());
    settle(&mut window);
    let top = |m: &Markdown, cx: &App| m.state.read(cx).list_state().logical_scroll_top().item_ix;
    assert_eq!(md.read_with(&window, top), 100);
}

#[gpui_kit::test]
fn a_wide_table_keeps_its_words_whole_and_scrolls_sideways(cx: &mut TestAppContext) {
    let words =
        "service | customer_notification_preferences | 2026-12-26 | international_settlement";
    let wide = format!("| {words} |\n|{}\n| {words} |", " --- |".repeat(4));
    let small = "| a | b |\n| --- | --- |\n| c | d |";
    let text = format!("{wide}\n\n{small}");
    let mut window = {
        cx.update(gpui_kit::init);
        cx.executor().allow_parking();
        let md = cx.new(|cx| Markdown::new(text, Options::default(), cx));
        stage(cx, move |_, _| div().w(px(320.)).child(md.clone()))
    };
    for size in [13., 17.] {
        window.update(|_, cx| {
            let theme = crate::theme::Theme {
                text: size,
                ..theme(cx).clone()
            };
            theme.install(cx);
        });
        settle(&mut window);
        window.update(|w, _| {
            assert_eq!(w.find(("md.table", 0usize)).bounds().size.width, px(320.));
            let drawn = texts(w);
            let place = |cell: &str| drawn.iter().find(|t| t.text() == cell).unwrap().bounds();
            let line = place("a").size.height;
            for word in words.split(" | ") {
                assert_eq!(place(word).size.height, line, "{word} at {size}");
            }
            assert!(place("international_settlement").left() > px(320.));
        });
    }
    window.update(|w, cx| {
        let along = gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(-2000.), px(0.)));
        w.scroll(("md.table", 0usize), along, cx);
    });
    settle(&mut window);
    window.update(|w, _| {
        let last = texts(w)
            .into_iter()
            .find(|t| t.text() == "international_settlement");
        assert!(last.unwrap().bounds().right() <= px(320.));
    });
}

#[gpui_kit::test]
fn each_markdown_block_has_its_own_copy_state_and_diagram_id(cx: &mut TestAppContext) {
    use std::collections::HashSet;

    use gpui_kit::{Modifiers, MouseButton};

    let wide = |a: &str| {
        format!(
            "| {a}_column | beta_column | gamma_column | delta_column |\n|---|---|---|---|\n| 1 | 2 | 3 | 4 |"
        )
    };
    let wide_pair = format!("{}\n\n{}", wide("alpha"), wide("omega"));
    let mixed = format!(
        "```sh\nonly\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n{}\n\n> one\n>\n> two",
        wide("mixed")
    );
    let key = |e: &ElementSnapshot| e.path().iter().map(ToString::to_string).collect::<Vec<_>>();
    let cases = [
        (
            "```sh\nfirst\n```\n\n```sh\nsecond\n```",
            "Copy the code",
            Some("first"),
            2,
        ),
        (
            "| a | b |\n|---|---|\n| 1 | 2 |\n\n| c | d |\n|---|---|\n| 3 | 4 |",
            "Copy the table",
            None,
            2,
        ),
        (wide_pair.as_str(), "Copy the table", None, 2),
        (
            "> quote one\n>\n> line two\n\n> quote two\n>\n> line four",
            "Copy the quote",
            Some("quote one\n\nline two"),
            2,
        ),
        (mixed.as_str(), "Copy the code", Some("only"), 4),
    ];
    for (doc, label, copied, total) in cases {
        let (_, mut window) = drawn(doc, Options::default(), cx);
        let (first, paths) = window.update(|w, _| {
            let buttons: Vec<_> = w
                .elements()
                .into_iter()
                .filter(|e| {
                    matches!(
                        e.label(),
                        Some("Copy the code" | "Copy the table" | "Copy the quote")
                    )
                })
                .collect();
            assert_eq!(buttons.len(), total, "{doc}");
            let at = buttons.iter().find(|e| e.label() == Some(label)).unwrap();
            let paths: HashSet<_> = buttons.iter().map(key).collect();
            (at.bounds().center(), paths.len())
        });
        assert_eq!(paths, total, "duplicate copy paths in {doc}");
        window.simulate_mouse_down(first, MouseButton::Left, Modifiers::none());
        window.simulate_mouse_up(first, MouseButton::Left, Modifiers::none());
        settle(&mut window);
        if let Some(want) = copied {
            let got = window.read_from_clipboard().and_then(|c| c.text());
            assert_eq!(got.as_deref(), Some(want), "{doc}");
        }
        let n = window.update(|w, _| {
            w.elements()
                .into_iter()
                .filter(|e| e.label() == Some("Copied"))
                .count()
        });
        assert_eq!(n, 1, "copy leaked to other blocks in {doc}");
    }

    let diagrams = concat!(
        "```mermaid\ngraph TD; A-->B\n```\n\n",
        "```mermaid\ngraph TD; C-->D\n```\n\n",
        "```mermaid\ngraph TD; A-->\n```\n\n",
        "```mermaid\ngraph TD; B-->\n```",
    );
    let (_, mut window) = drawn(diagrams, agent_options(true), cx);
    window.update(|w, _| {
        let all = w.elements();
        let pictures: HashSet<_> = all
            .iter()
            .filter(|e| e.label() == Some("Diagram"))
            .map(key)
            .collect();
        let sources: HashSet<_> = all
            .iter()
            .filter(|e| {
                e.path()
                    .last()
                    .is_some_and(|id| id.to_string().contains("md.diagram.source"))
            })
            .map(key)
            .collect();
        assert_eq!((pictures.len(), sources.len()), (2, 2));
    });
}
