use std::collections::BTreeMap;
use std::sync::Arc;

use detached_core::adapters::CLAUDE;
use detached_core::backend::{Kind, Spec, Tool, Update};
use detached_core::git::testutil::Sandbox;
use detached_core::sessions::MAIN;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AnyWindowHandle, AppContext, Entity, TestAppContext, WindowBounds, WindowOptions, px, size,
};
use kernel::session::{Answer, Item, Session};
use kernel::ui_state;

use super::ChatView;
use super::transcript::{ANSWER_TEXT_CALLS, HELD_SCANS};

#[test]
fn a_long_paste_stands_beside_the_words() {
    let lines = |n| "line\n".repeat(n);
    for (text, long) in [
        ("two\nlines".into(), false),
        (lines(20), false),
        (lines(21), true),
        ("a".repeat(2000), false),
        ("a".repeat(2001), true),
        ("\n".repeat(50), false),
    ] {
        assert_eq!(super::composer::is_long(&text), long, "{text:?}");
    }
}

#[test]
fn lru_evicts_least_recently_used_entry_and_respects_retain() {
    use super::transcript::Lru;

    let mut cache = Lru::new(3);
    cache.insert(1, "a");
    cache.insert(2, "b");
    cache.insert(3, "c");
    assert_eq!(cache.len(), 3);

    // Refresh key 1 so key 2 becomes the least recently used.
    assert_eq!(cache.touch_mut(&1), Some(&mut "a"));
    cache.insert(4, "d");
    assert_eq!(cache.len(), 3);
    assert_eq!(cache.get(&2), None);
    assert_eq!(cache.get(&1), Some(&"a"));
    assert_eq!(cache.get(&3), Some(&"c"));
    assert_eq!(cache.get(&4), Some(&"d"));

    // Updating an existing key refreshes it without evicting another entry.
    cache.insert(3, "c2");
    assert_eq!(cache.len(), 3);
    assert_eq!(cache.get(&3), Some(&"c2"));
    cache.insert(5, "e");
    assert_eq!(cache.len(), 3);
    assert_eq!(cache.get(&1), None);
    assert_eq!(cache.get(&3), Some(&"c2"));

    cache.retain(|k, _| *k >= 4);
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.get(&3), None);
    assert_eq!(cache.get(&4), Some(&"d"));
    assert_eq!(cache.get(&5), Some(&"e"));
}

/// A window of a chat with `items`, and its session.
fn opened(
    cx: &mut TestAppContext,
    items: Vec<Item>,
) -> (AnyWindowHandle, Entity<ChatView>, Entity<Session>) {
    let Sandbox { dir, state } = Sandbox::new();
    let repo = dir.path().display().to_string();
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
        crate::actions::init(cx);
        ui_state::init(dir.path(), cx);
        crate::keymap::bind(&BTreeMap::new(), cx);
        kernel::init(Arc::new(state), cx);
        crate::register(cx);
        crate::appearance::init(cx);
        let chat = kernel::chat::local(String::new(), MAIN.into(), repo.clone(), 0, vec![], cx);
        let session = Session::test_session(Spec::new(&CLAUDE, &repo, Kind::Chat), cx);
        session.update(cx, |s, _| *s.items = items);
        chat.update(cx, |c, cx| c.attach_worker(session.clone(), cx));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(size(px(800.), px(600.)), cx)),
            ..WindowOptions::default()
        };
        let (window, view) = gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| ChatView::new(chat.clone(), window, cx))
        })
        .unwrap();
        (window, view, session)
    })
}

fn render(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| w.render_frame(cx))
        .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_chat_of_5000_items_draws_only_what_is_in_view(cx: &mut TestAppContext) {
    let turn = |n: usize| {
        let step = Tool {
            id: format!("step-{n}"),
            kind: Some("Read".into()),
            title: Some("README.md".into()),
            status: Some("completed".into()),
            ..Tool::default()
        };
        [
            Item::User(format!("Question {n}")),
            Item::Thought("Reads the file first.".into()),
            Item::Tool(step),
            Item::Text(format!("Answer **{n}** with `code`.\n\n- one\n- two")),
        ]
    };
    let (window, view, _) = opened(cx, (0..1250).flat_map(turn).collect());
    let began = std::time::Instant::now();
    render(cx, window);
    println!("opened in {:?}", began.elapsed());
    cx.read(|cx| {
        let view = view.read(cx);
        assert_eq!(view.transcript.as_ref().unwrap().items.len(), 5000);
        let drawn = view.texts.len();
        assert!((1..60).contains(&drawn), "{drawn} texts laid out");
        assert!(view.stick, "it opens at its end");
    });
}

#[gpui_kit::test]
fn streaming_tail_text_reuses_transcript_and_earlier_markdown_rows(cx: &mut TestAppContext) {
    let (window, view, session) = opened(cx, vec![]);
    session.update(cx, |s, cx| {
        s.record_test_update(Update::Text("First answer.".into()), cx);
        s.record_test_update(Update::User("Follow up".into()), cx);
        s.record_test_update(Update::Text("Streaming".into()), cx);
    });
    let session_id = session.entity_id();
    let render = |cx: &mut TestAppContext| render(cx, window);
    let counts = |cx: &mut TestAppContext, at| {
        cx.read(|cx| {
            let v = view.read(cx);
            (
                v.transcript_builds,
                v.markdown_checks.get(&at).copied().unwrap_or(0),
                v.markdown_updates.get(&at).copied().unwrap_or(0),
            )
        })
    };

    render(cx);
    let (builds_before, _, _) = counts(cx, (0, 0));
    assert!(builds_before >= 1);
    assert!(cx.read(|cx| view.read(cx).texts.get(&(session_id, 0)).is_some()));
    assert!(cx.read(|cx| view.read(cx).texts.get(&(session_id, 2)).is_some()));

    for delta in [" token 1", " token 2", " token 3"] {
        session.update(cx, |s, cx| {
            s.record_test_update(Update::Text(delta.into()), cx);
        });
        render(cx);
    }
    assert_eq!(counts(cx, (0, 0)), (builds_before, 0, 0));
    assert_eq!(counts(cx, (0, 2)).2, 3);
    assert_eq!(
        cx.read(|cx| view
            .read(cx)
            .texts
            .get(&(session_id, 2))
            .unwrap()
            .source
            .to_string()),
        "Streaming token 1 token 2 token 3"
    );

    session.update(cx, |s, cx| {
        s.record_test_update(Update::User("Next turn".into()), cx);
    });
    render(cx);
    assert_eq!(counts(cx, (0, 0)).0, builds_before + 1);
    assert_eq!(counts(cx, (0, 0)).2, 0);
    assert_eq!(counts(cx, (0, 2)).2, 3);
}

#[gpui_kit::test]
fn unchanged_redraw_skips_held_scans_and_lazy_answer_text(cx: &mut TestAppContext) {
    let mut items = vec![Item::User("Go".into())];
    for n in 0..100 {
        items.push(Item::Tool(Tool {
            id: format!("t-{n}"),
            kind: Some("Read".into()),
            title: Some("a.rs".into()),
            status: Some("completed".into()),
            ..Tool::default()
        }));
    }
    let ask = |id: &str, tool_id: &str, answer: Answer| Item::Ask {
        id: id.into(),
        tool: Tool {
            id: tool_id.into(),
            kind: Some("Bash".into()),
            ..Tool::default()
        },
        answer,
        always: None,
        questions: vec![],
        danger: None,
    };
    items.push(ask("ask-once", "t-97", Answer::Once));
    items.push(ask("ask-rej", "t-98", Answer::Rejected));
    items.push(ask("ask-wait", "t-99", Answer::Waiting));
    items.push(Item::Text("Answer body.".into()));

    HELD_SCANS.with(|n| n.set(0));
    ANSWER_TEXT_CALLS.with(|n| n.set(0));
    let (window, view, _) = opened(cx, items);
    render(cx, window);
    let held_first = HELD_SCANS.with(|n| n.get());
    let answer_first = ANSWER_TEXT_CALLS.with(|n| n.get());
    assert!(
        held_first <= 200,
        "held_by_ask scanned {held_first} items on initial draw of 100 tools"
    );
    assert_eq!(answer_first, 0, "answer_text ran eagerly on initial draw");

    cx.read(|cx| {
        let v = view.read(cx);
        assert!(v.held_by_ask((0, 100)));
        assert!(v.held_by_ask((0, 99)));
        assert!(!v.held_by_ask((0, 98)));
        assert!(!v.held_by_ask((0, 1)));
    });

    HELD_SCANS.with(|n| n.set(0));
    ANSWER_TEXT_CALLS.with(|n| n.set(0));
    view.update(cx, |_, cx| cx.notify());
    render(cx, window);
    assert_eq!(HELD_SCANS.with(|n| n.get()), 0);
    assert_eq!(ANSWER_TEXT_CALLS.with(|n| n.get()), 0);
}
