use std::path::Path;

use crate::common::*;
use detached_app::{chat, pages};
use gpui_kit::base::test_support::texts;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{ElementId, Role, px, size};
use kernel::doc::{Doc, Location};

fn row_texts(cx: &mut TestApp, id: &str) -> Vec<String> {
    let id = ElementId::from(id.to_string());
    cx.update(|w, cx| {
        w.render_frame(cx);
        texts(w)
            .into_iter()
            .filter(|t| t.visible() && t.path().contains(&id))
            .map(|t| t.text().to_string())
            .collect()
    })
}

fn label(cx: &mut TestApp, id: &str) -> String {
    cx.find(id.to_string())
        .unwrap()
        .label()
        .unwrap()
        .to_string()
}

fn shown(cx: &mut gpui_kit::VisualTestContext) -> Option<Doc> {
    cx.update(|_, cx| kernel::workspace::Workspace::get(cx).shown().cloned())
}

fn show_docs(cx: &mut TestApp, repo: &Path) {
    let repo = repo.display().to_string();
    cx.workspace(|w, cx| w.set_current(Some(repo), cx));
    open_tab(cx, "tab.docs");
}

#[gpui_kit::test]
fn the_docs_app_shows_the_index_sections_their_cites_staleness_and_decisions_by_date(
    cx: &mut gpui_kit::TestAppContext,
) {
    let cx = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "main");
        write(
            &r,
            [
                (
                    "docs/INDEX.md",
                    "- docs/src.md — src — read when the watcher misses events.\n",
                ),
                (
                    "docs/src.md",
                    "---\ncovers:\n  - src\n---\n# src\n\n## Purpose\nWatches.\n\n## Flow\n\
                     Debounced in `src/w.rs:3`.\n",
                ),
                ("src/w.rs", "1\n2\n3\n"),
                ("docs/plans/A.md", "# Plan A\n\n## Steps\nOne.\n"),
                ("docs/decisions/2026-01-01-old.md", "# Old\n"),
                ("docs/decisions/2026-02-01-new.md", "# New\n"),
                ("docs/KEYMAP.md", "# Keys\n\n| a | b |\n"),
            ],
        );
        sb.git(&r, &["add", "."]);
        sb.git(&r, &["commit", "-qm", "docs"]);
        sb.commit(&r, "src/w.rs", "1\n2\n3\n4\n", "w moved");
    });
    let main = cx.sb.path("repos/main");
    show_docs(cx, &main);
    wait_until(cx, |cx| cx.find("docs.doc.docs/src.md").is_some());
    assert_eq!(label(cx, "docs.doc.docs/src.md"), "docs · src");
    assert_eq!(
        label(cx, "docs.stale.docs/src.md"),
        "Possibly stale: 1 newer commit"
    );
    let src_texts = row_texts(cx, "docs.doc.docs/src.md");
    assert!(src_texts.iter().any(|t| t == "docs · "), "{src_texts:?}");
    assert!(
        src_texts
            .iter()
            .any(|t| t == "Read when the watcher misses events."),
        "{src_texts:?}"
    );
    assert!(src_texts.iter().any(|t| t == "stale"), "{src_texts:?}");
    assert!(
        cx.update(|_, cx| kernel::waiting::Waiting::get(cx).entries().next().is_none()),
        "a stale doc stays off Needs you"
    );
    assert_eq!(label(cx, "docs.doc.docs/plans/A.md"), "docs/plans · Plan A");
    assert!(cx.find("docs.stale.docs/plans/A.md").is_none());
    let decisions = cx.update(|w, cx| {
        w.render_frame(cx);
        let ids = [
            "docs.doc.docs/decisions/2026-02-01-new.md",
            "docs.doc.docs/decisions/2026-01-01-old.md",
        ];
        ids.map(|id| w.find(id).bounds().origin.y)
    });
    assert!(decisions[0] < decisions[1], "newest first");
    assert!(cx.find("docs.section.docs/src.md:10").is_none());
    cx.click("docs.doc.docs/src.md");
    assert_eq!(
        label(cx, "docs.section.docs/src.md:10"),
        "docs/src.md:10 Flow"
    );
    let at = |path: &str, line: Option<u32>| {
        Some(Doc::File(Location {
            repo: main.display().to_string(),
            rev: None,
            path: path.into(),
            line,
            doc: None,
        }))
    };
    cx.click("docs.section.docs/src.md:10");
    assert_eq!(shown(cx), at("docs/src.md", Some(10)));
    open_tab(cx, "tab.docs");
    cx.click("docs.cite.docs/src.md:10.src/w.rs:3");
    assert_eq!(shown(cx), at("src/w.rs", Some(3)));
    open_tab(cx, "tab.docs");
    cx.click("docs.doc.docs/KEYMAP.md");
    assert_eq!(
        shown(cx),
        at("docs/KEYMAP.md", None),
        "no sections: it opens"
    );
}

#[gpui_kit::test]
fn a_repo_with_no_index_offers_a_chat_that_writes_one(cx: &mut gpui_kit::TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        claude(sb, Path::new("/nowhere/claude"));
        repo(sb, "bare");
    });
    let bare = cx.sb.path("repos/bare");
    show_docs(cx, &bare);
    wait_until(cx, |cx| cx.find("docs.no-index").is_some());
    let repo = bare.display().to_string();
    cx.click("docs.write-index");
    wait_until(cx, |cx| cx.find("docs.index-preview.task").is_some());
    assert_eq!(
        label(cx, "docs.index-preview.task"),
        kernel::docs::WRITE_INDEX
    );
    assert!(
        cx.find("docs.index-preview.task")
            .unwrap()
            .bounds()
            .size
            .height
            > gpui_kit::px(40.)
    );
    cx.click("docs.index-preview.cancel");
    assert!(cx.update(|_, cx| chat::find(&repo, 0, cx).is_none()));
    cx.click("docs.write-index");
    wait_until(cx, |cx| cx.find("docs.index-preview.send").is_some());
    cx.click("docs.index-preview.send");
    wait_until(cx, |cx| {
        shown(cx)
            == Some(Doc::Chat {
                repo: repo.clone(),
                n: 0,
            })
    });
    // No claude here: the failed start puts the prompt back in the composer.
    let composer = gpui_kit::ElementId::from("chat.composer");
    wait_until(cx, |cx| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.find_all_by_role(Role::MultilineTextInput)
                .into_iter()
                .rfind(|e| e.path().contains(&composer))
                .and_then(|c| c.value().map(String::from))
        })
        .as_deref()
            == Some(kernel::docs::WRITE_INDEX)
    });
    assert!(cx.update(|_, cx| chat::find(&repo, 0, cx).is_some()));
}

#[gpui_kit::test]
fn docs_repo_picker_switches_docs_and_create_index_without_changing_current(
    cx: &mut gpui_kit::TestAppContext,
) {
    let cx = &mut open_app_with(cx, |sb| {
        claude(sb, Path::new("/nowhere/claude"));
        let api = repo(sb, "api");
        write(
            &api,
            [
                (
                    "docs/INDEX.md",
                    "- docs/api.md — api — read when changing api.\n",
                ),
                ("docs/api.md", "# api\n\n## Purpose\nAPI.\n"),
            ],
        );
        sb.git(&api, &["add", "."]);
        sb.git(&api, &["commit", "-qm", "api docs"]);
        let web = repo(sb, "web");
        write(&web, [("docs/plans/W.md", "# Plan W\n")]);
        sb.git(&web, &["add", "."]);
        sb.git(&web, &["commit", "-qm", "web plan"]);
    });
    let api = cx.sb.path("repos/api");
    let web = cx.sb.path("repos/web");
    let api_path = api.display().to_string();
    let web_path = web.display().to_string();
    show_docs(cx, &api);
    wait_until(cx, |cx| {
        cx.find("docs.doc.docs/api.md").is_some()
            && cx
                .find("docs.repo")
                .is_some_and(|e| e.label() == Some("api"))
    });

    cx.click("docs.repo");
    let item = (0usize..6)
        .find(|&i| {
            cx.find(("menu.item", i))
                .and_then(|e| e.label().map(String::from))
                .as_deref()
                == Some("web")
        })
        .expect("web menu item");
    cx.click(("menu.item", item));
    wait_until(cx, |cx| {
        cx.find("docs.doc.docs/plans/W.md").is_some() && cx.find("docs.write-index").is_some()
    });
    assert!(cx.find("docs.doc.docs/api.md").is_none());
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(api_path.clone())
    );
    assert_eq!(
        cx.update(|_, cx| detached_app::dock::active_repo(cx)),
        Some(web_path.clone())
    );

    cx.click("docs.write-index");
    wait_until(cx, |cx| cx.find("docs.index-preview.send").is_some());
    cx.click("docs.index-preview.send");
    wait_until(cx, |cx| {
        shown(cx)
            == Some(Doc::Chat {
                repo: web_path.clone(),
                n: 0,
            })
    });
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(api_path)
    );
}

#[gpui_kit::test]
fn docs_index_preview_sheet_pins_footer_at_720x480_with_large_text(
    cx: &mut gpui_kit::TestAppContext,
) {
    let cx = &mut open_app_with(cx, |sb| {
        claude(sb, Path::new("/nowhere/claude"));
        repo(sb, "bare");
    });
    compact_large_text(cx);
    let bare = cx.sb.path("repos/bare");
    show_docs(cx, &bare);
    wait_until(cx, |cx| cx.find("docs.write-index").is_some());
    cx.click("docs.write-index");
    wait_until(cx, |cx| cx.find("docs.index-preview.send").is_some());
    assert_reachable(cx, "docs.index-preview.cancel");
    assert_reachable(cx, "docs.index-preview.send");
}

#[gpui_kit::test]
fn docs_search_filters_rows_and_page_fits_wide_and_narrow(cx: &mut gpui_kit::TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "main");
        write(
            &r,
            [
                (
                    "docs/INDEX.md",
                    "- docs/src.md — src — read when testing.\n",
                ),
                ("docs/src.md", "# src\n\n## Purpose\nTests.\n"),
                ("docs/plans/A.md", "# Plan A\n"),
                ("docs/KEYMAP.md", "# Keys\n"),
            ],
        );
        sb.git(&r, &["add", "."]);
        sb.git(&r, &["commit", "-qm", "docs"]);
    });
    let main = cx.sb.path("repos/main");
    cx.workspace(|w, cx| w.set_current(Some(main.display().to_string()), cx));
    cx.simulate_resize(size(px(1200.), px(800.)));
    cx.update(|w, cx| pages::open(pages::DOCS, w, cx));
    settle(cx);
    wait_until(cx, |cx| cx.find("docs.doc.docs/plans/A.md").is_some());

    assert_reachable(cx, "docs.search");
    assert_reachable(cx, "docs.refresh");
    assert_reachable(cx, "docs.doc.docs/plans/A.md");
    assert!(cx.find("docs.search").unwrap().bounds().size.width <= px(741.));

    cx.click("docs.search");
    cx.input("Plan");
    wait_until(cx, |cx| cx.find("docs.doc.docs/KEYMAP.md").is_none());
    assert!(cx.find("docs.doc.docs/plans/A.md").is_some());

    cx.input("zzz");
    wait_until(cx, |cx| cx.find("docs.no-matches").is_some());
    cx.click("docs.clear-search");
    wait_until(cx, |cx| cx.find("docs.doc.docs/KEYMAP.md").is_some());

    cx.simulate_resize(size(px(420.), px(600.)));
    settle(cx);
    assert_reachable(cx, "docs.search");
    assert_reachable(cx, "docs.refresh");
    assert_reachable(cx, "docs.doc.docs/plans/A.md");
}
