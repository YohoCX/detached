//! The parts of the screen are as large as the person drags them.

use detached_core::jira::{self, JiraAccountInput, JiraFlavor};
use detached_forge_fake::{Forge, JiraSeed};
use gpui_kit::{Pixels, point, px};

use crate::common::mission::{Topic, topic};
use crate::hand::{Line, Person, Place};

/// How close to an end of the whole a line must go.
const NEAR: f32 = 160.;

/// How far the line is from both ends of what it divides.
fn ends(l: &Line) -> [Pixels; 2] {
    let at = l.at.center();
    match l.flat() {
        true => [at.y - l.whole.top(), l.whole.bottom() - at.y],
        false => [at.x - l.whole.left(), l.whole.right() - at.x],
    }
}

/// Drags the line in the part `of` to both ends of the part, then back.
#[track_caller]
fn goes_anywhere(me: &mut Person, of: &str) {
    let first = me.line(of).at.center();
    for (end, way) in [(0, -1.), (1, 1.)] {
        let line = me.line(of);
        let from = line.at.center();
        let by = (ends(&line)[end] - px(NEAR - 5.)) * way;
        let to = match line.flat() {
            true => point(from.x, from.y + by),
            false => point(from.x + by, from.y),
        };
        me.drags(from, to);
        let left = ends(&me.line(of))[end];
        assert!(left <= px(NEAR), "{of} stops {left} before its end");
    }
    let now = me.line(of).at.center();
    me.drags(now, first);
}

/// A mission with changes, a merge request and issues.
struct Work {
    me: Person,
    _forges: (Topic, Forge),
}

fn work() -> Work {
    let jira = Forge::start().unwrap();
    jira.seed_jira(JiraSeed::sample());
    let account = JiraAccountInput {
        id: None,
        flavor: JiraFlavor::Cloud,
        base_url: jira.jira_cloud(),
        email: "dev@example.com".into(),
        label: "Work".into(),
        token: Some("token".into()),
    };
    let mut of = None;
    let mut me = Person::at(Place::Here, |sb| {
        let mut topic = topic(sb, &["api", "web"]);
        topic.open_mr(sb, 0, 12, &[]);
        jira::save_account(&sb.state, account).unwrap();
        of = Some(topic);
    });
    me.sizes(1700., 1000.);
    me.press("Retry payments");
    Work {
        me,
        _forges: (of.unwrap(), jira),
    }
}

#[test]
fn the_lines_of_a_mission_go_anywhere() {
    let me = &mut work().me;
    goes_anywhere(me, "menu.edge");
    goes_anywhere(me, "frame");
    me.press("api/src/retry.rs");
    goes_anywhere(me, "changes.split");
    me.press_tab("Files");
    goes_anywhere(me, "files.split");
    me.press("Add a tool");
    me.press("Second tool under this one");
    goes_anywhere(me, "dock");
}

#[test]
fn the_lines_of_the_terminals_go_anywhere() {
    let me = &mut work().me;
    me.press("Terminal");
    goes_anywhere(me, "terminal.split");
    me.press("Split");
    goes_anywhere(me, "terminal.beside");
    me.sizes(2400., 1000.);
    goes_anywhere(me, "terminal.beside");
}

#[test]
fn the_lines_of_the_log_issues_and_requests_go_anywhere() {
    let me = &mut work().me;
    me.press("Add a tool");
    me.press("Log");
    me.sizes(1500., 1000.);
    me.press("Back off twice as long");
    goes_anywhere(me, "log.under");
    me.press("Wide");
    goes_anywhere(me, "log.side");
    me.press("Add a tool");
    me.press("Issues");
    goes_anywhere(me, "jira.split");
    me.press("Add a tool");
    me.press("Merge requests");
    me.press("api · !12");
    me.press("Commits");
    goes_anywhere(me, "mr.split");
    me.press("Beside the chat");
    goes_anywhere(me, "mr.split");
}

#[test]
fn resizing_the_panel_by_keys_does_not_panic_in_a_small_window() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| of = Some(topic(sb, &["api"])));
    let _topic = of;
    me.sizes(1700., 1000.);
    me.press("Retry payments");
    let [left, right] = if cfg!(target_os = "macos") {
        ["ctrl-cmd-left", "ctrl-cmd-right"]
    } else {
        ["alt-shift-left", "alt-shift-right"]
    };
    let before = me.line("frame").at.center().x;
    me.key(left);
    let wider = me.line("frame").at.center().x;
    assert!(wider < before, "panel should widen: {wider:?} < {before:?}");
    me.key(right);
    assert!(me.line("frame").at.center().x > wider);
    for _ in 0..10 {
        me.key("secondary-=");
    }
    me.sizes(500., 600.);
    me.stands_still();
    me.key(left);
    me.key(right);
}
