use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use detached_core::adapters::CLAUDE;
use detached_core::backend::{Kind, Spec};
use detached_core::git::testutil::Sandbox;
use detached_core::sessions::MAIN;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AppContext, TestAppContext, WindowBounds, WindowOptions, px, size};
use kernel::session::{Item as SessionItem, Session};
use kernel::ui_state;
use kernel::workspace::Workspace;

use super::items::mr_number;
use super::row::{checkout_detail, split};
use super::{CHAT_DEBOUNCE, CHAT_READS, Item, Mode, Palette, ROWS_BUILT};

#[test]
fn parses_exact_mr_numbers() {
    assert_eq!(mr_number(" !123 "), Some(123));
    assert_eq!(mr_number("#123"), Some(123));
    for query in ["123", "!0", "#", "!+123", "#123 fix", "!１２３"] {
        assert_eq!(mr_number(query), None, "{query}");
    }
}

#[test]
fn checkout_detail_strips_repeated_name_and_shortens_home() {
    let home = Some(Path::new("/Users/me"));
    assert_eq!(
        checkout_detail(
            "catalog/api",
            "/Users/me/dev/code/javascript/catalog/api",
            home,
        ),
        "~/dev/code/javascript"
    );
    assert_eq!(checkout_detail("detached", "/Users/me/detached", home), "~");
    assert_eq!(
        checkout_detail("catalog/api", "/Users/me/worktrees/catalog/api/feat", home),
        "~/worktrees/catalog/api/feat"
    );
    assert_eq!(
        checkout_detail("catalog/api", "/srv/work/catalog/api", None),
        "/srv/work"
    );
    assert_eq!(
        checkout_detail("catalog/api", r"C:\Users\me\dev\catalog\api", None),
        r"C:\Users\me\dev"
    );
    assert_eq!(
        checkout_detail("catalog/api", r"C:\catalog\api", None),
        r"C:\"
    );
    assert_eq!(
        checkout_detail("catalog/api", r"\\files\share\work\catalog\api", None),
        r"\\files\share\work"
    );
    assert_eq!(
        checkout_detail(
            "catalog/api",
            r"C:\Users\me\dev\catalog\api",
            Some(Path::new(r"C:\Users\me")),
        ),
        "~/dev"
    );
}

#[test]
fn split_maps_char_indices_to_the_name_and_the_folder() {
    assert_eq!(
        split("src/comp-07.ts", &[0, 4, 5, 13]),
        [("comp-07.ts", vec![0, 1, 9]), ("src/", vec![0])]
    );
    assert_eq!(split("a.ts", &[0]), [("a.ts", vec![0]), ("", vec![])]);
    // Indices count chars, not bytes.
    assert_eq!(
        split("é/ü/ö.ts", &[0, 2, 4, 5]),
        [("ö.ts", vec![0, 1]), ("é/ü/", vec![0, 2])]
    );
}

#[gpui_kit::test]
fn stepping_through_session_palette_does_not_rescan_chats(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let folder = sb.path("ws");
    std::fs::create_dir(&folder).unwrap();
    let repo = folder.display().to_string();
    detached_core::api::add_folder(&sb.state, None, repo.clone()).unwrap();
    let Sandbox { dir, state } = sb;
    cx.executor().allow_parking();
    let (window, palette) = cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
        crate::actions::init(cx);
        ui_state::init(dir.path(), cx);
        crate::keymap::bind(&BTreeMap::new(), cx);
        kernel::init(Arc::new(state), cx);
        crate::register(cx);
        crate::appearance::init(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(size(px(800.), px(600.)), cx)),
            ..WindowOptions::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| Palette::new(window, cx))
        })
        .unwrap()
    });
    kernel::wait_until(cx, |cx| {
        kernel::settings::Settings::ready(cx) && !Workspace::get(cx).local_id().workspace.is_empty()
    });
    cx.update(|cx| {
        let ws = Workspace::get(cx).local_id().workspace.clone();
        for n in 0..2 {
            let chat = kernel::chat::local(ws.clone(), MAIN.into(), repo.clone(), n, vec![], cx);
            let session = Session::test_session(Spec::new(&CLAUDE, &repo, Kind::Chat), cx);
            session.update(cx, |s, _| {
                *s.items = vec![
                    SessionItem::User(format!("unrelated title {n}")),
                    SessionItem::Text(format!("hidden banana {n}")),
                ];
            });
            chat.update(cx, |c, cx| c.attach_worker(session, cx));
        }
    });

    cx.update(|cx| super::super::open(Mode::Session, cx));
    cx.run_until_parked();

    CHAT_READS.with(|n| n.set(0));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.input("banana", cx);
        w.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        CHAT_READS.with(|n| n.get()),
        0,
        "typing should debounce full transcript scans"
    );

    cx.executor().advance_clock(CHAT_DEBOUNCE);
    cx.run_until_parked();
    let matched = cx
        .update_window(window, |_, w, cx| {
            palette
                .read(cx)
                .rows(w, cx)
                .iter()
                .filter(|r| matches!(r.item, Item::Chat(..)))
                .count()
        })
        .unwrap();
    assert_eq!(matched, 2, "both chats should match by body text");
    assert!(CHAT_READS.with(|n| n.get()) >= 2);

    CHAT_READS.with(|n| n.set(0));
    ROWS_BUILT.with(|n| n.set(0));
    for _ in 0..3 {
        cx.update_window(window, |_, w, cx| {
            palette.update(cx, |p, cx| p.step(1, w, cx));
            w.render_frame(cx);
        })
        .unwrap();
    }
    let reads = CHAT_READS.with(|n| n.get());
    assert_eq!(
        reads, 0,
        "three steps down read chat transcripts {reads} times"
    );
    assert_eq!(
        ROWS_BUILT.with(|n| n.get()),
        0,
        "stepping through cached palette rows should not rebuild them"
    );

    cx.update(super::close);
    cx.run_until_parked();
    cx.update(|cx| super::super::open(Mode::Everywhere, cx));
    cx.run_until_parked();
    assert!(
        cx.read(|cx| palette.read(cx).branch_repos.is_empty()),
        "Search Everywhere should not load branches while the query is empty"
    );
}
