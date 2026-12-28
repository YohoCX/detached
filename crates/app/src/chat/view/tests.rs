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
use kernel::session::{Item, Session};
use kernel::ui_state;

use super::ChatView;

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
fn staged_next_agent_does_not_inherit_image_restriction(cx: &mut TestAppContext) {
    use std::time::{Duration, Instant};

    use detached_core::adapters::{self, CODEX};
    use kernel::calls::{ChatAction, Scope, WriteOutcome};
    use kernel::session::State;
    use kernel::settings::Settings;

    let Sandbox { dir, state } = Sandbox::new();
    let repo = dir.path().display().to_string();
    let config = adapters::Config {
        cli: [
            (CLAUDE.id.into(), "/nowhere/claude".into()),
            (CODEX.id.into(), "/nowhere/codex".into()),
        ]
        .into(),
        claude: true,
        codex: true,
        codex_acp: true,
        ..adapters::Config::default()
    };
    state.set_block(adapters::BLOCK, config).unwrap();
    cx.executor().allow_parking();
    let (_window, view, chat, session) = cx.update(|cx| {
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
        session.update(cx, |s, _| {
            s.state = State::Idle;
            s.id = Some("s1".into());
            s.version = Some("2.1.0".into());
            s.images = false;
        });
        chat.update(cx, |c, cx| c.attach_worker(session.clone(), cx));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(size(px(800.), px(600.)), cx)),
            ..WindowOptions::default()
        };
        let (window, view) = gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| ChatView::new(chat.clone(), window, cx))
        })
        .unwrap();
        (window, view, chat, session)
    });
    let start = Instant::now();
    while !cx.read(|cx| Settings::ready(cx) && kernel::chat::provider_config(cx).shows(&CODEX)) {
        assert!(
            start.elapsed() < detached_core::testutil::scaled(Duration::from_secs(10)),
            "timed out waiting for settings"
        );
        let tick = cx.executor().timer(Duration::from_millis(10));
        cx.foreground_executor().block_test(tick);
        cx.run_until_parked();
    }
    let _ = &session;
    assert!(cx.read(|cx| view.read(cx).takes_no_images(cx)));

    let chat_id = chat.read_with(cx, |c, _| c.id().to_owned());
    let staged = cx.update(|cx| {
        Scope::local(String::new()).chat_action(cx, chat_id, ChatAction::GoOnWith(CODEX.id.into()))
    });
    assert!(matches!(
        cx.foreground_executor().block_test(staged),
        WriteOutcome::Confirmed(())
    ));
    assert!(chat.read_with(cx, |c, _| c.next().is_some()));
    assert!(!cx.read(|cx| view.read(cx).takes_no_images(cx)));
    drop(dir);
}
