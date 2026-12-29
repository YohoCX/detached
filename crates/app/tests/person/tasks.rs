//! What the list of tasks tells a person.

use detached_core::sessions;
use detached_core::sessions::tasks::{Edit, State};

use crate::common::{
    self,
    mission::{topic, workspace},
};
use crate::hand::{Person, Place, everywhere};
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

everywhere!(a_stuck_task_can_be_retried_or_left_for_later, |place| {
    let words = concat!(
        "Retry failed payments\n",
        r#"fake: act {"action": "track", "args": {"items": ["#,
        r#"{"title": "Look around", "brief": "fake: write kept.txt ok\u003b say Looked\nfake-resume: first r1 fail not yet\u003b first r2 fail not yet\u003b first r3 fail not yet\u003b first r4 fail not yet\u003b commit kept\u003b report-step Looked"},"#,
        r#"{"title": "Put aside", "brief": "fake: say Looked"}"#,
        r#"]}}; say Tracked"#,
    );
    let me = &mut begins_over(place, words, "{}", common::mark_trusted);
    me.sees("Look around");
    me.sees("Put aside");
    me.comes_to("not both stuck", |look| look.times("stuck") == 2);

    me.menu_of("Put aside");
    me.press("Leave it for later");
    me.sees("later");

    me.menu_of("Look around");
    me.press("Try again");
    me.sees("1 of 2");
    me.sees("kept.txt");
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

everywhere!(a_waiting_next_task_names_the_task_it_waits_for, |place| {
    let words = concat!(
        "Ship it\n",
        r#"fake: act {"action": "track", "args": {"items": ["#,
        r#"{"title": "Parse the input", "paths": ["src/parse/**"], "brief": "fake: wait never"},"#,
        r#"{"title": "Write the docs", "paths": ["docs"], "brief": "fake: wait never"},"#,
        r#"{"title": "Scan tokens", "paths": ["src/parse/lex.rs"], "brief": "fake: say Done"},"#,
        r#"{"title": "Test both", "paths": ["tests"], "after": [-1, -2], "brief": "fake: say Done"}"#,
        r#"]}}; say Tracked"#,
    );
    let me = &mut begins_over(place, words, "{}", common::mark_trusted);
    me.sees("both change src/parse/lex.rs");
    let look = me.stands_still();
    assert!(
        look.times("After Parse the input: both change src/parse/lex.rs") > 0,
        "{}",
        look.describe()
    );
    assert!(
        look.times("After Parse the input, Write the docs") > 0,
        "{}",
        look.describe()
    );
    assert_eq!(look.times("After 1"), 0, "{}", look.describe());
});

everywhere!(
    forbidden_workers_speak_to_the_person_and_offer_the_setting,
    |place| {
        let words = r#"Ship it
fake: act {"action": "track", "args": {"items": [{"title": "Look around", "brief": "fake: write done.txt ok\u003b commit done\u003b report-step Looked"}]}}; say Tracked"#;
        let me = &mut begins_over(place, words, "{}", |sb, api| {
            common::mark_trusted(sb, api);
            detached_core::settings::WorkLimit::None
                .save(&sb.state)
                .unwrap();
        });
        me.sees("Look around");
        me.sees("You do not let agents start workers");
        me.sees_no("The user does not let agents start workers");
        me.cannot_as("Start now", "You do not let agents start workers");
        me.press("Limits and prices");
        me.sees("Workers and Councils");
        me.press("No limit");
        me.has_set("Workers and Councils", "No limit");
        me.key("escape");
        me.sees_no("Limits and prices");
        me.press("Start now");
        me.sees("1 of 1");
        me.sees("done.txt");
    }
);

everywhere!(words_for_a_task_stay_until_it_has_them, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        common::step_by_step(sb);
        common::pushed(sb, "web");
        let topic = topic(sb, &["api"]);
        topic.add_task(sb, "Pick the currency", State::Waiting);
        of = Some(topic);
    });
    me.sizes(1600., 1000.);
    me.press("Retry payments");
    me.press("Answer");
    me.types("Euro");
    me.finds_written("Euro");
    me.goes_to("Home");
    me.restarts();
    me.press("Retry payments");
    me.press("Answer");
    me.finds_written("Euro");
    if place == Place::OtherMachine {
        me.loses_the_line_at("enter");
        me.comes_to_rest();
        me.has_the_line_again();
        me.finds_written("Euro");
        me.press_field("A task");
    }
    me.key("enter");
    me.sees_no("Waits for you");
    me.press("Add a task");
    let look = me.stands_still();
    assert!(!look.holds("Euro"), "{}", look.describe());
});

everywhere!(
    allowing_agents_from_a_stuck_task_starts_only_that_mission_s_task,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            of = Some(topic(sb, &["api"]));
            let web = common::pushed(sb, "web");
            common::mark_trusted(sb, &web);
            let beta_tree = sb.path("trees/beta").display().to_string();
            sb.git(&web, &["worktree", "add", "-qb", "beta", &beta_tree]);
            let ws = workspace(sb);
            let beta = sessions::adopt(&sb.state, &ws, "Beta", &[beta_tree]).unwrap();
            sessions::tasks::edit(
                &sb.state,
                &ws,
                &beta.id,
                &Edit::add("Hold beta".into(), State::Later),
            )
            .unwrap();
        });
        let _topic = of;
        me.press("Retry payments");
        me.press("Add a task");
        me.types("Parse alpha");
        me.key("enter");
        me.sees("Agents may not work here");
        let (go, gate) = std::sync::mpsc::channel::<()>();
        let hold = move |me: &mut Person| {
            me.cx.update(|_, cx| {
                kernel::blocking::save(cx, move || _ = gate.recv()).detach();
            });
        };
        match place {
            Place::OtherMachine => me.over_there(hold),
            _ => hold(me),
        }
        me.press("Let agents work here");
        me.goes_to("Beta");
        me.sees("Hold beta");
        drop(go);
        me.goes_to("Retry payments");
        me.sees("Its agent stopped without saying whether it is done");
        me.sees_no("Let agents work here");
        me.goes_to("Beta");
        me.sees("Hold beta");
        let look = me.stands_still();
        assert!(look.times("later") > 0, "{}", look.describe());
        assert_eq!(look.times("Its agent stopped"), 0, "{}", look.describe());
    }
);

#[test]
fn answering_from_home_clears_on_navigation_and_targets_its_window() {
    let me = &mut Person::at(Place::OtherMachine, |sb| {
        common::step_by_step(sb);
        let topic = topic(sb, &["api"]);
        topic.add_task(sb, "Pick the currency", State::Waiting);
    });
    me.sizes(1600., 1000.);
    me.sees("Pick the currency");
    let held = me.work_waits();
    me.press("Answer");
    me.goes_to("Repositories");
    drop(held);
    me.goes_to("Retry payments");
    me.sees("What should we work on in Retry payments?");
    me.shows_the_panel();
    me.sees("Pick the currency");
    assert!(me.stands_still().called("A task").is_empty());

    let me = &mut Person::at(Place::Here, |sb| {
        common::step_by_step(sb);
        common::pushed(sb, "api");
        let other = detached_core::api::save_workspace(&sb.state, "Other".into(), None).unwrap();
        let web = sb.clone_pair("web");
        detached_core::api::add_folder(&sb.state, Some(other.clone()), web.display().to_string())
            .unwrap();
        let tree = sb.path("trees/other-work").display().to_string();
        sb.git(&web, &["worktree", "add", "-qb", "other-work", &tree]);
        let set = sessions::adopt(&sb.state, &other, "Other work", &[tree]).unwrap();
        sessions::tasks::edit(
            &sb.state,
            &other,
            &set.id,
            &Edit::add("Pick the bank".into(), State::Waiting),
        )
        .unwrap();
    });
    me.key("secondary-shift-n");
    me.is_taken_to("Other");
    me.goes_to_the_window_of("Default");
    me.sees("Pick the bank");
    me.press("Answer");
    me.is_taken_to("Other");
    me.comes_to("answer field has keyboard", |l| l.has_keyboard("A task"));
}
