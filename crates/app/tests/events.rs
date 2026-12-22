use crate::common::*;
use detached_app::pages;
use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{ElementId, TestAppContext, VisualTestContext, px, size};
use kernel::activity::Level;

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id).and_then(|e| e.label().map(String::from))
}

fn open_events_page(cx: &mut VisualTestContext) {
    cx.update(|w, cx| pages::open(pages::EVENTS, w, cx));
    settle(cx);
}

fn row_texts(cx: &mut VisualTestContext, row_ix: usize) -> Vec<String> {
    let id = ElementId::from(("events.row", row_ix));
    cx.update(|w, cx| {
        w.render_frame(cx);
        texts(w)
            .into_iter()
            .filter(|t| t.visible() && t.path().contains(&id))
            .map(|t| t.text().to_string())
            .collect()
    })
}

#[gpui_kit::test]
fn events_group_by_day_with_dots_only_for_errors_and_warnings(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| drop(repo(sb, "api")));
    let now = detached_core::os::now();
    let tm = detached_core::os::local(now);
    let since_midnight = tm.tm_hour as i64 * 3600 + tm.tm_min as i64 * 60 + tm.tm_sec as i64;
    let yesterday = now - since_midnight - 43_200;
    let earlier = yesterday - 2 * 86_400;

    app.activity(|a, cx| {
        a.record(Level::Info, "Background scan finished", cx);
        a.log.last_mut().unwrap().at = earlier;
        a.record(Level::Warn, "Slow fetch on mirror", cx);
        a.log.last_mut().unwrap().at = yesterday;
        a.record(
            Level::Error,
            "api: push rejected\nfatal: non-fast-forward",
            cx,
        );
        a.log.last_mut().unwrap().at = now;
    });

    open_events_page(app);
    wait_until(app, |cx| cx.find(("events.day", 2usize)).is_some());

    assert_eq!(label(app, ("events.day", 0usize)).as_deref(), Some("Today"));
    assert_eq!(
        label(app, ("events.day", 1usize)).as_deref(),
        Some("Yesterday")
    );
    let older = label(app, ("events.day", 2usize)).unwrap();
    assert!(!older.is_empty() && older != "Today" && older != "Yesterday");

    let tops = [0usize, 1, 2].map(|i| app.find(("events.day", i)).unwrap().bounds().top());
    assert!(tops[0] < tops[1] && tops[1] < tops[2]);

    assert_eq!(
        label(app, ("events.row", 0usize)).as_deref(),
        Some("push rejected")
    );
    assert_eq!(label(app, ("events.dot", 0usize)).as_deref(), Some("Error"));
    assert!(row_texts(app, 0).iter().any(|t| t == "api"));

    assert_eq!(
        label(app, ("events.row", 1usize)).as_deref(),
        Some("Slow fetch on mirror")
    );
    assert_eq!(
        label(app, ("events.dot", 1usize)).as_deref(),
        Some("Warning")
    );

    assert_eq!(
        label(app, ("events.row", 2usize)).as_deref(),
        Some("Background scan finished")
    );
    assert!(app.find(("events.dot", 2usize)).is_none());
    wait_until(app, |cx| cx.activity(|a, _| a.unread) == 0);
}

#[gpui_kit::test]
fn clicking_an_event_opens_its_full_text_in_place_and_copies_it(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    let full = "Pull failed\nfatal: couldn't find remote ref main\nhint: check origin";
    app.activity(|a, cx| {
        a.record(Level::Warn, "Older warning", cx);
        a.record(Level::Error, full, cx);
    });

    open_tab(app, "bottom.Events");
    wait_until(app, |cx| cx.find(("events.row", 1usize)).is_some());
    assert!(app.find(("events.detail", 0usize)).is_none());

    app.click(("events.row", 0usize));
    assert_eq!(
        app.find(("events.row", 0usize)).unwrap().selected(),
        Some(true)
    );
    assert_eq!(label(app, ("events.detail", 0usize)).as_deref(), Some(full));
    let r0 = app.find(("events.row", 0usize)).unwrap().bounds();
    let detail = app.find(("events.detail", 0usize)).unwrap().bounds();
    let r1 = app.find(("events.row", 1usize)).unwrap().bounds();
    assert!(r0.bottom() <= detail.top() + px(1.));
    assert!(detail.bottom() <= r1.top() + px(1.));

    app.click(("events.copy", 0usize));
    assert_eq!(
        app.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some(full)
    );
    assert_eq!(
        label(app, ("events.copy", 0usize)).as_deref(),
        Some("Copied")
    );

    app.click(("events.row", 0usize));
    assert!(app.find(("events.detail", 0usize)).is_none());
}

#[gpui_kit::test]
fn clear_empties_the_log_and_shows_the_empty_line(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    open_tab(app, "bottom.Events");
    assert_eq!(
        label(app, "events.empty").as_deref(),
        Some("Nothing has gone wrong.")
    );
    assert!(app.find("events.clear").is_none());

    app.activity(|a, cx| {
        a.record(Level::Warn, "First warning", cx);
        a.record(Level::Error, "Second error", cx);
    });
    wait_until(app, |cx| cx.find("events.clear").is_some());
    assert!(app.find("events.empty").is_none());
    assert_eq!(
        label(app, ("events.row", 0usize)).as_deref(),
        Some("Second error")
    );

    app.click("events.clear");
    assert!(app.activity(|a, _| a.log.is_empty()));
    assert!(app.find(("events.row", 0usize)).is_none());
    assert!(app.find("events.clear").is_none());
    assert_eq!(
        label(app, "events.empty").as_deref(),
        Some("Nothing has gone wrong.")
    );
}

#[gpui_kit::test]
fn events_page_stays_bounded_wide_and_narrow(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| drop(repo(sb, "api")));
    let full = format!("api: {}\nsecond line detail", "long message ".repeat(16));
    app.activity(|a, cx| a.record(Level::Error, full, cx));

    app.simulate_resize(size(px(1200.), px(800.)));
    open_events_page(app);
    wait_until(app, |cx| cx.find(("events.row", 0usize)).is_some());
    app.click(("events.row", 0usize));
    assert_reachable(app, "events.clear");
    assert_reachable(app, ("events.row", 0usize));
    assert_reachable(app, ("events.detail", 0usize));
    assert_reachable(app, ("events.copy", 0usize));
    let detail = app.find(("events.detail", 0usize)).unwrap().bounds();
    assert!(detail.size.width <= px(741.));

    app.simulate_resize(size(px(420.), px(600.)));
    settle(app);
    assert_reachable(app, "events.clear");
    assert_reachable(app, ("events.row", 0usize));
    assert_reachable(app, ("events.detail", 0usize));
    assert_reachable(app, ("events.copy", 0usize));
}
