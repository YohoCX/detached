//! Finding words in the chat, and where it opens after it was away.

use super::*;

fn drawn(cx: &mut VisualTestContext, text: &str) -> bool {
    cx.update(|w, cx| {
        w.render_frame(cx);
        texts(w).iter().any(|t| t.text() == text)
    })
}

#[gpui_kit::test]
fn find_goes_through_what_was_said_and_opens_folded_work(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "say We echo a word");
    wait_for_item(cx, "We echo a word");
    idle(cx);
    say(cx, "tools");
    let step = index_of(cx, "Run echo a ok");
    idle(cx);
    let group = (0..=step).rfind(|i| cx.find(("chat.group", *i)).is_some());
    cx.click(("chat.group", group.unwrap()));
    assert!(cx.find(("chat.step", step)).is_none(), "folded");

    cx.click("chat.input");
    cx.press("secondary-f");
    cx.input("echo a");
    // My message, the answer and the step.
    wait_until(cx, |cx| drawn(cx, "1 of 3"));
    cx.press("enter");
    cx.press("enter");
    assert!(drawn(cx, "3 of 3"));
    assert!(cx.find(("chat.step", step)).is_some(), "it opened");
    cx.press("escape");
    assert!(cx.find("find.words").is_none());
    cx.input("back in the box");
    assert_eq!(composer(cx).value(), Some("back in the box"));
}

#[gpui_kit::test]
fn find_stands_in_the_menu_of_the_mission_and_opens_from_anywhere(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "say We echo a word");
    wait_for_item(cx, "We echo a word");
    idle(cx);
    cx.click("mission.more");
    cx.click("find.here");
    find_opens(cx);
    cx.update(|w, cx| w.blur(cx));
    act(cx, "find.here");
    find_opens(cx);
}

#[gpui_kit::test]
fn find_goes_to_what_was_refused_and_not_to_its_hidden_step(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, step_by_step);
    say(cx, ASK);
    let i = index_of(cx, "Allow Run: rm -rf build waiting");
    cx.click(("chat.deny", i));
    assert_eq!(composer(cx).focused(), Some(true));
    idle(cx);
    assert!(cx.find(("chat.group", i - 1)).is_none());

    cx.press("secondary-f");
    cx.input("rm -rf build");
    // My message and the ask.
    wait_until(cx, |cx| drawn(cx, "1 of 2"));
}

#[gpui_kit::test]
fn a_chat_that_went_on_out_of_sight_opens_at_the_first_unread_line(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "say Read before");
    wait_for_item(cx, "Read before");
    idle(cx);
    let read = items(cx).len();
    cx.click("page.today");
    assert!(cx.find("chat").is_none());
    let solo = cx.sb.solo().display().to_string();
    let talk = |cx: &mut VisualTestContext, text: String| {
        cx.update(|_, cx| {
            let chat = chat::find(&solo, 0, cx).unwrap();
            let run = chat.read(cx).current().unwrap().clone();
            run.update(cx, |s, cx| {
                s.items.push(kernel::session::Item::Text(text));
                cx.notify();
            });
        });
        settle(cx);
    };
    talk(cx, "First unread".into());
    talk(cx, "line\n\n".repeat(80));
    cx.executor().advance_clock(Duration::from_secs(2));
    open_all(cx);
    wait_until(cx, |cx| cx.find(("chat.item", read)).is_some());
    let page = cx.find("chat").unwrap().bounds();
    let first = cx.find(("chat.item", read)).unwrap().bounds();
    assert!(
        first.top() < page.top() + page.size.height / 3.,
        "{first:?}"
    );
    assert!(cx.find("chat.latest").is_some());
}
