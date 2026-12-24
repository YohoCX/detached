//! A file its plugin gives as cards: filling in, sending, the pane at its side and the keys.

use gpui_kit::base::test_support::texts;
use gpui_kit::test::{ElementSnapshot, TestQueryExt};
use gpui_kit::{Modifiers, SharedString, point, px};

use super::*;

const FORM: &str = "form
run Get a token
# Every other step needs it.
POST {{host}}/oauth/token
id: {{client_id}}
password: {{client_secret}}
sets auth
run Create the run
PUT {{host}}/runs
Authorization: {{auth}}
code json
1
2
3
4
5
6
7
8
9
10
end
run Read the run
GET {{host}}/runs/{{import}}
Authorization: {{auth}}
";
const CARDS: &str = "plugin.form.cards";
const CREATE: &str = "plugin.send.8";

/// `text` as `flow.demo`, open in its form, with `host` in the environment `dev`.
fn open_form(cx: &mut TestAppContext, text: &str) -> TestApp {
    let mut app = open_app_with(cx, |sb| {
        let r = repo(sb, "api");
        let dev = r#"{"dev": {"host": "https://dev.test"}}"#;
        write(&r, [("flow.demo", text), ("http-client.env.json", dev)]);
        install_fake_files(sb, "demo", "Demo", "D", None);
    });
    let r = app.sb.path("repos").join("api");
    open_file(&mut app, &r, "flow.demo");
    wait_until(&mut app, |cx| cx.find("plugin.form").is_some());
    app
}

fn in_dev(app: &mut TestApp) {
    wait_until(app, |cx| cx.find("plugin.form.needs").is_some());
    choose(app, "plugin.env", "dev");
    wait_label(app, "plugin.chip.2.0", "https://dev.test");
}

fn name(cx: &mut VisualTestContext, id: &str) -> Option<String> {
    cx.find(SharedString::from(id.to_owned()))?
        .label()
        .map(str::to_owned)
}

fn ran(app: &mut TestApp) -> Option<String> {
    reveal(app, CARDS, "plugin.last.8");
    app.click("plugin.last.8");
    text_in(app, "plugin.result.part.0").and_then(|e| e.value().map(str::to_owned))
}

fn is_said(app: &mut TestApp, words: &str) -> bool {
    app.update(|w, cx| {
        w.render_frame(cx);
        let drawn = texts(w).iter().any(|t| t.text().contains(words));
        let read = |e: &ElementSnapshot| {
            [e.label(), e.value()]
                .into_iter()
                .flatten()
                .any(|t| t.contains(words))
        };
        drawn || w.elements().iter().any(read)
    })
}

#[gpui_kit::test]
fn cards_stand_for_the_text_and_say_what_each_variable_holds(cx: &mut TestAppContext) {
    let app = &mut open_form(cx, FORM);
    assert!(app.find("viewer.code").is_none());
    assert_eq!(
        name(app, "plugin.form.needs").as_deref(),
        Some("Choose an environment to fill in 4 variables")
    );
    choose(app, "plugin.form.env", "dev");
    wait_label(app, "plugin.chip.2.0", "https://dev.test");
    assert!(app.find("plugin.form.needs").is_none());
    assert_eq!(app.find("plugin.env").unwrap().value(), Some("dev"));
    for (id, says) in [
        ("plugin.chip.2.1", "client_id, no value"),
        ("plugin.chip.2.2", "client_secret, no value"),
        ("plugin.chip.8.1", "auth, made by a run"),
    ] {
        assert_eq!(name(app, id).as_deref(), Some(says));
    }
    assert!(is_said(app, "Show all 10 lines"));
    reveal(app, CARDS, "plugin.fold.1.0");
    app.click("plugin.fold.1.0");
    assert!(is_said(app, "Show less"));
}

#[gpui_kit::test]
fn edit_shows_the_text_and_read_returns_to_the_card(cx: &mut TestAppContext) {
    let app = &mut open_form(cx, FORM);
    in_dev(app);
    act(app, "file.edit");
    assert!(app.find("plugin.form").is_none());
    wait_until(app, |cx| cx.find("code.mark.2").is_some());
    let last = FORM.lines().count() - 1;
    (0..last).for_each(|_| app.press("down"));
    app.press("escape");
    assert_eq!(app.find("plugin.form").unwrap().focused(), Some(true));
    app.press("up");
    app.press("secondary-enter");
    assert!(app.find("plugin.fill.client_id").is_some());
    app.press("escape");
    let ringed = app.find("plugin.form.8").unwrap();
    assert!(
        ringed.visible(),
        "the last card is left for the one over it"
    );
}

#[gpui_kit::test]
fn send_asks_for_all_that_is_missing_and_runs_what_it_needs_first(cx: &mut TestAppContext) {
    let app = &mut open_form(cx, FORM);
    in_dev(app);
    app.click(CREATE);
    assert!(app.find("plugin.fill.client_id").is_some());
    assert!(app.find("plugin.fill.client_secret").is_some());
    app.input("orders");
    // Enter goes to the next one that is empty, then saves.
    app.press("enter");
    app.input("hunter2");
    assert!(!is_said(app, "hunter2"), "a secret is hidden while typed");
    app.press("enter");
    wait_until(app, |cx| cx.find("plugin.last.8").is_some());
    assert!(app.find("plugin.fill.once").is_none());
    assert_eq!(name(app, "plugin.last.2").as_deref(), Some("200 OK, 12 ms"));
    assert!(app.find("plugin.last.23").is_none());
    assert_eq!(app.find("plugin.form").unwrap().focused(), Some(true));
    assert_eq!(ran(app).as_deref(), Some("Get a token, Create the run"));
    // What it needed is made by now.
    app.press("secondary-enter");
    wait_until(app, |cx| {
        text_in(cx, "plugin.result.part.0")
            .is_some_and(|e| e.value() == Some("Get a token, Create the run, Create the run"))
    });

    let file = app.sb.path("repos/api/http-client.env.json");
    let kept = fs::read_to_string(file).unwrap();
    assert!(kept.contains("\"client_id\": \"orders\"") && !kept.contains("hunter2"));
    wait_until(app, |cx| {
        name(cx, "plugin.chip.2.2").as_deref() == Some("client_secret, secret")
    });
    assert!(!is_said(app, "hunter2"));
}

#[gpui_kit::test]
fn a_bad_first_run_stops_the_rest(cx: &mut TestAppContext) {
    let text = "form\nrun fail to sign in\nsets auth\nrun Read\nAuthorization: {{auth}}\n";
    let app = &mut open_form(cx, text);
    app.click("plugin.send.4");
    wait_until(app, |cx| cx.find("plugin.last.2").is_some());
    settle(app);
    assert!(app.find("plugin.last.4").is_none());
    app.click("plugin.last.2");
    wait_label(app, "plugin.result.title", "401 Unauthorized");
}

#[gpui_kit::test]
fn without_an_environment_a_value_is_for_this_time_only(cx: &mut TestAppContext) {
    let app = &mut open_form(cx, FORM);
    wait_until(app, |cx| cx.find("plugin.form.needs").is_some());
    app.click("plugin.chip.2.1");
    assert!(app.find("plugin.fill.once").is_some());
    assert!(app.find("plugin.fill.save").is_none());
    choose(app, "plugin.fill.env", "dev");
    wait_until(app, |cx| cx.find("plugin.fill.save").is_some());
    app.click("plugin.fill.client_id");
    app.input("orders");
    app.click("plugin.fill.once");
    wait_until(app, |cx| cx.find("plugin.fill.once").is_none());
    let file = app.sb.path("repos/api/http-client.env.json");
    assert!(!fs::read_to_string(file).unwrap().contains("orders"));
}

#[gpui_kit::test]
fn what_a_run_makes_offers_that_run(cx: &mut TestAppContext) {
    let text = "form\nrun Get a token\nsets auth\nrun Read\nAuthorization: {{auth}}\n";
    let app = &mut open_form(cx, text);
    app.click("plugin.chip.4.0");
    assert!(is_said(app, "Made by “Get a token”"));
    app.click("plugin.fill.run");
    wait_until(app, |cx| cx.find("plugin.last.2").is_some());
    app.click("plugin.chip.4.0");
    wait_until(app, |_| true);
    assert!(is_said(app, "auth-1"));
}

#[gpui_kit::test]
fn the_keyboard_walks_the_cards_sends_and_fills_in(cx: &mut TestAppContext) {
    let app = &mut open_form(cx, FORM);
    in_dev(app);
    app.click("plugin.form.2");
    app.press("down");
    app.press("down");
    app.press("up");
    app.press("secondary-enter");
    assert!(
        app.find("plugin.fill.client_id").is_some(),
        "the second asks"
    );
    app.press("escape");
    assert!(app.find("plugin.fill.once").is_none());

    app.press("up");
    app.press("tab");
    let chips = (0..9).any(|_| {
        app.press("tab");
        app.find("plugin.chip.2.1").unwrap().focused() == Some(true)
    });
    assert!(chips);
    app.press("enter");
    assert!(app.find("plugin.fill.client_id").is_some());
    app.press("escape");
    app.press("escape");
    assert_eq!(app.find("plugin.form").unwrap().focused(), Some(true));
}

#[gpui_kit::test]
fn the_pane_lists_the_variables_and_folds_where_there_is_little_room(cx: &mut TestAppContext) {
    let app = &mut open_form(cx, FORM);
    in_dev(app);
    let is_open = app.find("plugin.variable.client_id").is_some();
    if !is_open {
        app.click("plugin.side");
    }
    assert_eq!(
        row_texts(app, "plugin.variable.host"),
        ["host", "https://dev.test"]
    );
    app.click("plugin.variable.client_id");
    app.input("orders");
    app.click("plugin.fill.save");
    wait_label(app, "plugin.chip.2.1", "orders");
    app.click("plugin.side");
    assert!(app.find("plugin.variable.host").is_none());
}

#[gpui_kit::test]
fn a_command_click_on_a_name_in_the_text_fills_it_in(cx: &mut TestAppContext) {
    let app = &mut open_form(cx, "form\nrun Go\nGET {{somewhere}}\n");
    act(app, "file.edit");
    wait_until(app, |cx| cx.find("code.mark.2").is_some());
    let mark = app.find("code.mark.2").unwrap().bounds();
    let at = |x: f32| mark.bottom_left() + point(px(x), mark.size.height / 2.);
    let key = app.update(|_, cx| Modifiers::secondary_key(cx));
    let mut steps = (4..40).map(|n| n as f32 * 8.);
    let x = steps.find(|x| {
        app.simulate_click(at(*x), key);
        settle(app);
        app.find("plugin.fill.once").is_some()
    });
    let x = x.unwrap();
    app.press("escape");
    assert!(app.find("plugin.fill.once").is_none());
    app.simulate_click(at(x), Modifiers::none());
    settle(app);
    assert!(
        app.find("plugin.fill.once").is_none(),
        "a plain press only puts the caret"
    );
}
