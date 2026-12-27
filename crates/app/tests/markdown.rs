//! Markdown that others wrote: what its links and images may reach.

use std::sync::{Arc, Mutex};

use crate::common::*;
use detached_app::files::{ImageFetch, Links, markdown_options};
use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{TestAppContext, VisualTestContext, point, px};
use kit::markdown::Markdown;

fn visible(cx: &mut VisualTestContext, text: &str) -> bool {
    cx.update(|w, cx| {
        w.render_frame(cx);
        texts(w).iter().any(|t| t.text() == text && t.visible())
    })
}

/// Clicks the start of `text`, `down` of the way down its lines.
fn click_text(cx: &mut VisualTestContext, text: &str, down: f32) {
    let page = cx.find("markdown").unwrap().bounds();
    let all = cx.update(|w, _| texts(w));
    let mut texts = all.into_iter().filter(|t| t.text() == text);
    let t = texts.find(|t| t.visible() && page.contains(&t.bounds().origin));
    let b = t.unwrap().bounds();
    let at = point(b.left() + px(3.), b.top() + b.size.height * down) - page.origin;
    cx.update(|w, cx| w.click_at("markdown", at, cx));
    settle(cx);
}

#[gpui_kit::test]
fn forge_markdown_breaks_lines_and_opens_only_web_links(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    let links = Links::Forge {
        project_url: "https://git.example.com/gitlab/group/app".into(),
        base_url: "https://git.example.com/gitlab".into(),
        gitlab: true,
    };
    let text = "[the docs](docs/a.md)\n[this](javascript:alert(1))";
    let cx = app
        .cx
        .add_window_view(|_, cx| {
            let opts = markdown_options(links, cx);
            Markdown::new(text, opts, cx)
        })
        .1;
    wait_until(cx, |cx| visible(cx, "the docs\nthis"));
    click_text(cx, "the docs\nthis", 0.25);
    let docs = "https://git.example.com/gitlab/group/app/docs/a.md";
    assert_eq!(cx.opened_url().as_deref(), Some(docs));
    click_text(cx, "the docs\nthis", 0.75);
    assert_eq!(
        cx.opened_url().as_deref(),
        Some(docs),
        "javascript: does nothing"
    );
}

#[gpui_kit::test]
fn agent_markdown_links_every_image_and_fetches_none(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    let asked = Arc::new(Mutex::new(Vec::<String>::new()));
    let log = asked.clone();
    app.cx.update(|_, cx| {
        cx.set_global(ImageFetch(Arc::new(move |url| {
            log.lock().unwrap().push(url.into());
            None
        })))
    });
    let images = [
        ("f", None),
        ("a", Some("https://x.invalid/a.png")),
        ("b", Some("http://x.invalid/b.png")),
        ("c", Some("https://x.invalid/c.png")),
        ("d", Some("https://x.invalid/d.png")),
        ("e inline", Some("https://x.invalid/e.png")),
    ];
    let text = "![a](https://x.invalid/a.png)\n\n![b](http://x.invalid/b.png)\n\n![c][r]\n\n\
        <img src=\"https://x.invalid/d.png\" alt=\"d\">\n\n<img alt=e src='https://x.invalid/e.png'> inline\n\n\
        ![f](//x.invalid/f.png)\n\n[r]: https://x.invalid/c.png\n";
    let links = Links::Agent {
        folder: app.sb.root(),
        rev: None,
    };
    let agent = app
        .cx
        .add_window_view(|_, cx| {
            let opts = markdown_options(links, cx);
            Markdown::new(text, opts, cx)
        })
        .1;
    for (label, url) in images {
        wait_until(agent, |cx| visible(cx, label));
        click_text(agent, label, 0.5);
        assert_eq!(agent.opened_url().as_deref(), url, "{label}");
    }
    assert_eq!(
        *asked.lock().unwrap(),
        Vec::<String>::new(),
        "agent text fetches nothing"
    );

    let links = Links::Forge {
        project_url: "https://github.com/owner/app".into(),
        base_url: "https://github.com".into(),
        gitlab: false,
    };
    let forge = app
        .cx
        .add_window_view(|_, cx| {
            let opts = markdown_options(links, cx);
            Markdown::new(text, opts, cx)
        })
        .1;
    wait_until(forge, |_| asked.lock().unwrap().len() >= 4);
    settle(forge);
    let mut fetched = asked.lock().unwrap().clone();
    fetched.sort();
    let https = ["a", "c", "d", "e"].map(|n| format!("https://x.invalid/{n}.png"));
    assert_eq!(
        fetched, https,
        "a file's or MR's https images load; http and // do not"
    );
}
