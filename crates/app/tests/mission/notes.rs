//! Notes on the lines of the changes, until they go to the agent.

use kernel::session::Item;

use super::*;

fn file(at: &str) -> SharedString {
    SharedString::from(format!("changes.file.{at}"))
}

/// Writes a note on the first line that takes one in the file at `at`, and returns the line.
pub(super) fn write(app: &mut VisualTestContext, at: &str, words: &str) -> usize {
    wait_until(app, |app| app.find(file(at)).is_some());
    app.click(file(at));
    wait_until(app, |app| {
        label(app, "changes.diff").is_some_and(|diff| diff.contains(" added"))
    });
    let diff = app.find("changes.diff").unwrap().bounds();
    let plus =
        |app: &mut VisualTestContext| (1usize..9).find(|&line| app.find(("note", line)).is_some());
    let line = (0..20).find_map(|n| {
        let at = point(diff.left() + px(80.), diff.top() + px(12. * n as f32));
        app.simulate_mouse_move(at, None, Modifiers::none());
        plus(app)
    });
    let line = line.expect("a line takes a note");
    app.click(("note", line));
    app.input(words);
    app.click("changes.note.keep");
    line
}

fn sends(app: &mut VisualTestContext) -> Option<String> {
    label(app, "changes.send")
}

#[gpui_kit::test]
fn notes_are_mended_taken_away_and_go_to_the_agent_as_one_message(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        claude(sb, &fake());
        of = Some(topic(sb, &["api", "web"]));
    });
    let topic = of.unwrap();
    open(app, &topic.set.id, "changes");
    let line = write(app, "0.0", "Cap it at");
    app.click(("note.edit", line));
    app.input("Cap it at a minute");
    app.press("secondary-enter");
    assert!(shown(app, "Cap it at a minute"));
    assert_eq!(sends(app).as_deref(), Some("Send 1 note"));

    let line = write(app, "1.0", "Say why");
    assert_eq!(sends(app).as_deref(), Some("Send 2 notes"));
    app.click(("note.drop", line));
    assert_eq!(sends(app).as_deref(), Some("Send 1 note"));
    write(app, "1.0", "Say why it doubles");

    let more = || (ElementId::from("changes.send"), "more");
    app.click(more());
    app.click(("note", 0usize));
    wait_until(app, |app| {
        label(app, "changes.place").is_some_and(|place| place.starts_with("api / "))
    });

    app.click("changes.send");
    let sent = |app: &mut VisualTestContext| {
        app.update(|_, cx| {
            let chats = chat::open(cx).into_iter();
            let mut asked = chats.filter_map(|(.., c)| {
                let mut feed = c.read(cx).feed(cx);
                feed.find_map(|(_, item)| match item {
                    Item::User(words) => Some(words.clone()),
                    _ => None,
                })
            });
            asked.next()
        })
    };
    wait_until(app, |app| sent(app).is_some());
    let words = sent(app).unwrap();
    for part in ["src/retry.rs", "Cap it at a minute", "Say why it doubles"] {
        assert!(words.contains(part), "{words}");
    }
    assert!(
        app.find("changes.notes").is_none(),
        "they are gone once sent"
    );

    app.update(|w, cx| panel::open_tool("changes", w, cx));
    write(app, "0.0", "Never mind");
    app.click(more());
    app.click("clear");
    app.click("notes.sure.cancel");
    assert_eq!(sends(app).as_deref(), Some("Send 1 note"));
    app.click(more());
    app.click("clear");
    app.click("notes.sure.go");
    assert!(app.find("changes.notes").is_none());
}

#[gpui_kit::test]
fn a_changed_file_opens_in_a_tab_of_its_own(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| of = Some(topic(sb, &["api"])));
    open(app, &of.unwrap().set.id, "changes");
    wait_until(app, |app| app.find(file("0.0")).is_some());
    app.click(file("0.0"));
    wait_until(app, |app| app.find("changes.whole").is_some());
    app.click("changes.whole");
    wait_until(app, |app| app.find("doc.diff.src/retry.rs").is_some());
}
