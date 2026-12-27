//! What the list of tasks tells a person.

use crate::common;
use crate::hand::everywhere;
use crate::work::begins_over;

/// The lead gives a task to a worker, which ends each turn without a report.
const SILENT: &str = r#"Retry failed payments
fake: act {"action": "track", "args": {"items": [{"title": "Look around", "brief": "fake: say Looked"}]}}"#;

everywhere!(a_stuck_task_says_why_in_words_for_a_person, |place| {
    let me = &mut begins_over(place, SILENT, "{}", common::mark_trusted);
    me.sees("Look around");
    me.sees("stuck");
    me.sees("Its agent stopped without saying whether it is done");
});

everywhere!(
    a_worker_that_did_not_hear_its_task_is_told_it_again,
    |place| {
        let words = r#"Mend it
fake: act {"action": "track", "args": {"items": [{"title": "Mend the page", "brief": "fake: unheard early\u003b write mended.txt ok\u003b commit mended\u003b report-step Mended it"}]}}"#;
        let me = &mut begins_over(place, words, "{}", common::mark_trusted);
        me.agent_makes("early");
        me.press_by("Effort", "Stop");
        me.press("Stop all");
        me.press("Go on");
        me.sees("1 of 1");
        me.sees("mended.txt");
    }
);

everywhere!(a_mission_woken_after_a_restart_goes_on_by_itself, |place| {
    let words = r#"Mend it
fake: act {"action": "track", "args": {"items": [{"title": "Mend the page", "brief": "fake: write mended.txt ok\u003b wait gate\u003b commit mended\u003b report-step Mended it\nfake-resume: wait gate\u003b commit mended\u003b report-step Mended it"}]}}; say Tracked"#;
    let me = &mut begins_over(place, words, "{}", common::mark_trusted);
    me.comes_to("the lead goes on", |look| look.answers("Tracked"));
    me.sees("Mend the page");
    me.restarts();
    std::fs::write(me.sb.path("claude/gate"), "").unwrap();
    me.goes_to("Mend it");
    me.sees("1 of 1");
    me.sees("Woken by new messages");
    me.sees("On its own");
    me.sees_no("Step by step");
});
