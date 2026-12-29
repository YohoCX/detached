//! What the agents used: the sums, the prices they are counted by, and the machines they ran on.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use detached_core::adapters::CLAUDE;
use detached_core::api;
use detached_core::backend::Limit;
use detached_core::git::testutil::Sandbox;
use detached_core::limits;
use detached_core::os::now_ms;
use detached_core::run_record::Store;
use detached_core::sessions;
use detached_core::sessions::finish::{Job, Outcome, Record, Summary, Target};
use detached_core::usage::{BLOCK, ModelPrice, Pricing};
use gpui_kit::{point, px};

use crate::common::{self, seed_turn};
use crate::hand::{Person, Place, everywhere};
use crate::work::begins_to;

const DAY: i64 = 86_400_000;

fn worked(sb: &Sandbox, id: &str, agent: &str, days_ago: i64, cost: Option<f64>) {
    let at = now_ms() as i64 - days_ago * DAY;
    let turn = seed_turn(id, agent, at, 1_000, 200, cost);
    Store::open_global(&sb.state)
        .unwrap()
        .save_turn(&turn)
        .unwrap();
}

fn week(used: f64) -> Limit {
    Limit {
        name: "Week".into(),
        used,
        resets: None,
        read_at: now_ms(),
        of: vec![],
        disabled: false,
    }
}

#[test]
fn what_agents_used_is_counted_for_a_time_and_saved() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        worked(sb, "week", "codex", 10, None);
        worked(sb, "old", "claude", 45, Some(0.40));
        limits::record(&sb.state, CLAUDE.id, None, &[week(72.)]).unwrap();
    });
    me.press("Claude 28% left");
    me.press("Today");
    me.sees("No agent worked in this period.");
    me.cannot("Save as CSV");
    worked(&me.sb, "today", "claude", 0, Some(0.12));
    me.press("Refresh");
    me.sees("$0.12");
    let to = me.sb.path("exports");
    fs::create_dir(&to).unwrap();
    me.press("Save as CSV");
    me.picks_file(to.clone());
    me.sees("Saved ");
    let csv = fs::read_to_string(to.join("detached-usage-today-provider.csv")).unwrap();
    assert!(
        csv.contains("provider,claude,Claude Agent,1,1000,200,50,0,"),
        "{csv}"
    );
    assert!(!csv.contains("codex"), "{csv}");
    me.press("All");
    me.sees("$0.52");
}

#[test]
fn a_table_saved_again_leaves_the_earlier_one() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        worked(sb, "one", "claude", 0, Some(0.12));
    });
    let to = me.sb.path("exports");
    fs::create_dir(&to).unwrap();
    fs::write(to.join("detached-usage-all-provider.csv"), "kept").unwrap();
    me.goes_to("Usage");
    me.press("All");
    me.press("Save as CSV");
    me.picks_file(to.clone());
    me.sees("detached-usage-all-provider (2).csv");
    let read = |name: &str| fs::read_to_string(to.join(name)).unwrap();
    assert_eq!(read("detached-usage-all-provider.csv"), "kept");
    assert!(read("detached-usage-all-provider (2).csv").contains("claude"));
}

everywhere!(usage_is_counted_by_the_prices_one_sets, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        let mut turn = seed_turn("a", "codex", now_ms() as i64, 1_000_000, 500_000, None);
        turn.metrics.model = Some("gpt-6.2-sol".into());
        turn.metrics.cache_read = None;
        Store::open_global(&sb.state)
            .unwrap()
            .save_turn(&turn)
            .unwrap();
    });
    me.goes_to("Usage");
    me.sees("~$7.00");
    me.press("Prices");
    me.sees("Used only where the agent does not tell its cost.");
    me.sees("gpt-6.2-sol");
    me.comes_back();
    me.press("$2.00");
    me.types("20");
    me.key("enter");
    me.key("enter");
    me.types("abc");
    me.key("enter");
    me.sees("Output must be a number, 0 or more.");
    me.key("secondary-a");
    me.types("40");
    me.key("tab");
    me.sees("yours");
    me.press("$40.00");
    me.types("7");
    me.key("escape");
    me.sees("$40.00");
    me.key("escape");
    me.sees("~$40.00");
    me.press("Prices");
    me.press("Reset");
    me.sees_no("yours");
    me.key("escape");
    me.sees("~$7.00");
});

everywhere!(a_price_set_elsewhere_shows_beside_ones_own, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        for (id, model) in [("one", "gpt-6.2-sol"), ("two", "own-model")] {
            let mut turn = seed_turn(id, "codex", now_ms() as i64, 1_000_000, 0, None);
            turn.metrics.model = Some(model.into());
            let store = Store::open_global(&sb.state).unwrap();
            store.save_turn(&turn).unwrap();
        }
    });
    me.goes_to("Usage");
    me.press("Prices");
    let wait = me.saves_nothing();
    me.press("$2.00");
    me.types("20");
    me.key("enter");
    me.sees("$20.00");
    let theirs = |p: &mut Pricing| {
        let price = ModelPrice {
            input: 33.,
            ..Default::default()
        };
        p.models.insert("own-model".into(), price);
    };
    me.another_saves(|core| _ = core.change_block(BLOCK, theirs).unwrap());
    drop(wait);
    me.sees("$33.00");
    me.sees("$20.00");
});

#[test]
fn usage_of_all_machines_is_one_sum() {
    let me = &mut Person::at(Place::OtherMachine, |sb| {
        common::pushed(sb, "api");
        worked(sb, "both", "claude", 0, Some(0.10));
        worked(sb, "there", "claude", 0, Some(0.20));
    });
    let here = me.cx.update(|_, cx| kernel::core(cx).clone());
    let store = Store::open_global(&here).unwrap();
    for (id, cost) in [("both", 0.10), ("here", 0.05)] {
        let turn = seed_turn(id, "claude", now_ms() as i64, 1_000, 200, Some(cost));
        store.save_turn(&turn).unwrap();
    }
    me.goes_to("Usage");
    me.sees("$0.35");
    me.loses_the_line();
    me.waits(15);
    me.press("Refresh");
    me.sees("Home: as of ");
    me.sees("$0.35");
    worked(&me.sb, "later", "claude", 0, Some(1.));
    me.has_the_line_again();
    me.sees("$1.35");
    me.sees_no("Home: as of ");
}

#[test]
fn a_local_usage_error_says_why_instead_of_unreachable() {
    let me = &mut Person::at(Place::OtherMachine, |sb| {
        common::pushed(sb, "api");
        worked(sb, "there", "claude", 0, Some(0.20));
    });
    let here = me.cx.update(|_, cx| kernel::core(cx).clone());
    let blocked = here.data_dir.join("runs").join("usage");
    fs::create_dir_all(blocked.parent().unwrap()).unwrap();
    fs::write(&blocked, "").unwrap();

    let local_name = detached_app::util::LOCAL_NAME;
    me.goes_to("Usage");
    me.sees("$0.20");
    me.sees(&format!("{local_name}: "));
    let look = me.stands_still();
    assert_eq!(
        look.times(&format!("{local_name} could not be reached")),
        0,
        "{}",
        look.describe()
    );

    fs::remove_file(&blocked).unwrap();
    let local = seed_turn("here", "claude", now_ms() as i64, 1_000, 200, Some(0.05));
    Store::open_global(&here)
        .unwrap()
        .save_turn(&local)
        .unwrap();
    me.loses_the_line();
    me.waits(15);
    me.press("All");
    me.sees("$0.05");
    me.sees("Home could not be reached");
}

#[test]
fn a_mission_of_another_machine_is_read_from_what_it_used() {
    let me = &mut Person::at(Place::OtherMachine, |sb| drop(common::pushed(sb, "api")));
    let here = me.cx.update(|_, cx| kernel::core(cx).clone());
    let own = Sandbox::new();
    let docs = common::pushed(&own, "docs");
    let tree = own.path("tree").display().to_string();
    own.git(&docs, &["worktree", "add", "-qb", "topic-docs", &tree]);
    here.add_folder(None, docs.display().to_string()).unwrap();
    let ws = here.get_settings().workspaces[0].id.clone();
    let set = sessions::adopt(&here, &ws, "docs work", &[tree]).unwrap();
    sessions::archive(&here, &ws, &set.id).unwrap();
    let mut turn = seed_turn("docs", "claude", now_ms() as i64, 1_000, 200, Some(0.10));
    turn.mission = Some(set.id);
    let store = Store::open_global(&here).unwrap();
    store.save_turn(&turn).unwrap();
    me.goes_to("Usage");
    me.press_words("Missions");
    me.press("docs work");
    me.sees("It has no saved chats.");
    me.sees(" · docs");
}

everywhere!(the_menu_says_what_is_left_for_the_model_in_use, |place| {
    let limits = r#"{"rate_limits": {"seven_day": {"utilization": 20}, "seven_day_opus": {"utilization": 95}}}"#;
    let me = &mut begins_to(place, "Look", limits);
    me.sees("Claude 80% left");
    me.hears("said Look");
    me.press("Default model");
    me.press("opus");
    me.key("escape");
    me.sees("Claude 5% left");
});

everywhere!(
    the_numbers_of_another_period_do_not_stand_under_this_one,
    |place| {
        let me = &mut Person::at(place, |sb| {
            common::pushed(sb, "api");
            worked(sb, "today", "claude", 0, Some(0.12));
            worked(sb, "old", "claude", 20, Some(0.40));
        });
        me.goes_to("Usage");
        me.press("Today");
        me.sees("$0.12");
        let held = me.work_waits();
        me.press("30 days");
        me.sees_no("$0.12");
        me.sees("Counting…");
        drop(held);
        me.sees("$0.52");
    }
);

#[test]
fn custom_dates_hold_refresh_while_invalid() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        worked(sb, "week", "claude", 10, Some(0.40));
    });
    me.goes_to("Usage");
    me.sees("$0.40");
    me.press("Custom");
    me.sees("No agent worked in this period.");
    me.goes_into("From");
    me.key("secondary-a");
    me.types("not-a-date");
    me.press("Show");
    me.sees("Invalid date");
    me.cannot_as("Refresh", "Invalid date");
    me.press("30 days");
    me.sees("$0.40");
    me.press("Refresh");
}

everywhere!(
    a_failed_models_load_says_so_instead_of_not_read_yet,
    |place| {
        let me = &mut Person::at(place, |sb| {
            common::pushed(sb, "api");
            let blocked = sb.state.data_dir.join("runs").join("usage");
            fs::create_dir_all(blocked.parent().unwrap()).unwrap();
            fs::write(&blocked, "").unwrap();
        });
        me.goes_to("Usage");
        me.press("Prices");
        me.sees("Could not read the list of models:");
        let look = me.stands_still();
        assert_eq!(
            look.times("The list of models is not read yet"),
            0,
            "{}",
            look.describe()
        );
        assert_eq!(
            look.times("A model is listed here after its first turn"),
            0,
            "{}",
            look.describe()
        );
        assert_eq!(
            look.times("Could not read the list of models:"),
            1,
            "{}",
            look.describe()
        );
    }
);

#[test]
fn a_slow_machine_does_not_hold_back_local_usage_or_double_count_cache() {
    let me = &mut Person::at(Place::OtherMachine, |sb| {
        common::pushed(sb, "api");
        worked(sb, "there", "claude", 0, Some(0.20));
    });
    let here = me.cx.update(|_, cx| kernel::core(cx).clone());
    let local = seed_turn("here", "claude", now_ms() as i64, 1_000, 200, Some(0.05));
    Store::open_global(&here)
        .unwrap()
        .save_turn(&local)
        .unwrap();

    let held = me.work_waits();
    me.goes_to("Usage");
    me.sees("$0.05");
    me.sees("Home: counting");
    drop(held);
    me.sees("$0.25");
    me.sees_no("Home: counting");

    worked(&me.sb, "later", "claude", 0, Some(1.00));
    let held = me.work_waits();
    me.press("Refresh");
    me.sees("Home: counting (as of ");
    let look = me.stands_still();
    assert!(look.says("$0.25"), "{}", look.describe());
    assert!(!look.says("$0.45"), "{}", look.describe());
    drop(held);
    me.sees("$1.25");
    me.sees_no("Home: counting");
}

#[test]
fn save_as_csv_says_counting_while_loading_and_error_when_unreadable() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        worked(sb, "today", "claude", 0, Some(0.12));
    });
    me.goes_to("Usage");
    me.sees("$0.12");
    let held = me.work_waits();
    me.press("Today");
    me.cannot_as("Save as CSV", "Counting…");
    drop(held);
    me.sees("$0.12");
    me.press("Custom");
    me.goes_into("From");
    me.key("secondary-a");
    me.types("not-a-date");
    me.press("Show");
    me.cannot_as("Save as CSV", "Usage could not be read");
}

#[test]
fn a_mission_of_another_workspace_opens_from_usage_with_its_chats_and_note() {
    let me = &mut Person::at(Place::Here, |sb| {
        let codex = ("CODEX_HOME".into(), sb.path("codex").display().to_string());
        sb.state.env.write().unwrap().vars.push(codex);
        common::pushed(sb, "api");
        let other = api::save_workspace(&sb.state, "Other".into(), None).unwrap();
        let web = sb.clone_pair("web");
        api::add_folder(&sb.state, Some(other.clone()), web.display().to_string()).unwrap();

        let arch_tree = sb.path("trees/other-arch").display().to_string();
        sb.git(&web, &["worktree", "add", "-qb", "topic-arch", &arch_tree]);
        let archived = sessions::adopt(&sb.state, &other, "other archived", &[arch_tree]).unwrap();
        sessions::archive(&sb.state, &other, &archived.id).unwrap();
        crate::past::said(
            sb,
            1,
            Path::new(&archived.members[0].path),
            "Billing works?",
        );
        let job = Job::Archive {
            session: archived.id.clone(),
            name: "other archived".into(),
        };
        let record = Record {
            id: "r1".into(),
            target: Target::Session(archived.id.clone()),
            at: detached_core::os::now(),
            completed: Some(detached_core::os::now()),
            summary: Summary {
                goal: "Ship billing".into(),
                ..Summary::default()
            },
            results: BTreeMap::from([(job.key(), Outcome::Confirmed("ok".into()))]),
            jobs: vec![job],
            stopped_work: false,
        };
        let history = sb
            .state
            .data_dir
            .join("workspaces")
            .join(&other)
            .join("work-history.json");
        fs::create_dir_all(history.parent().unwrap()).unwrap();
        fs::write(history, serde_json::to_vec(&[record]).unwrap()).unwrap();

        let live_tree = sb.path("trees/other-live").display().to_string();
        sb.git(&web, &["worktree", "add", "-qb", "topic-live", &live_tree]);
        let live = sessions::adopt(&sb.state, &other, "other live", &[live_tree]).unwrap();

        let store = Store::open_global(&sb.state).unwrap();
        for (id, mission) in [("t1", archived.id), ("t2", live.id)] {
            let mut turn = seed_turn(id, "claude", now_ms() as i64, 1_000, 200, Some(0.10));
            turn.mission = Some(mission);
            store.save_turn(&turn).unwrap();
        }
    });
    me.goes_to("Usage");
    me.press_words("Missions");
    me.press("other archived");
    me.sees("Goal: Ship billing");
    me.sees("Billing works?");
    me.goes_to("Usage");
    me.press_words("Missions");
    me.press("other live");
    me.sees("web · topic-live");
}

#[test]
fn unrelated_settings_changes_do_not_reload_usage() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        let mut turn = seed_turn("a", "codex", now_ms() as i64, 1_000_000, 500_000, None);
        turn.metrics.model = Some("gpt-6.2-sol".into());
        turn.metrics.cache_read = None;
        Store::open_global(&sb.state)
            .unwrap()
            .save_turn(&turn)
            .unwrap();
    });
    me.goes_to("Usage");
    me.sees("~$7.00");

    worked(&me.sb, "extra", "claude", 0, Some(10.00));
    me.another_saves(|core| _ = core.set_block("unrelated", 1).unwrap());
    common::wait_until(&mut me.cx, |cx| {
        cx.read(|cx| kernel::settings::Settings::get(cx).block::<i32>("unrelated") == Some(1))
    });
    let look = me.stands_still();
    assert!(look.says("~$7.00"), "{}", look.describe());
    assert!(
        !look.says("$10.00"),
        "unrelated settings change reloaded Usage{}",
        look.describe()
    );

    me.another_saves(|core| {
        core.change_block(BLOCK, |p: &mut Pricing| {
            p.models.insert(
                "gpt-6.2-sol".into(),
                ModelPrice {
                    input: 2.0,
                    output: 40.0,
                    ..Default::default()
                },
            );
        })
        .unwrap();
    });
    me.sees("$10.00");
    me.sees("~$22.00");
}

#[test]
fn chats_table_says_when_it_cuts_at_100() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        let store = Store::open_global(&sb.state).unwrap();
        let now = now_ms() as i64;
        for n in 0..100 {
            let turn = seed_turn(&format!("c{n}"), "claude", now, 1_000 + n, 200, Some(0.01));
            store.save_turn(&turn).unwrap();
        }
        for n in 0..5 {
            let turn = seed_turn(
                &format!("old{n}"),
                "claude",
                now - 10 * DAY,
                2_000,
                200,
                Some(0.01),
            );
            store.save_turn(&turn).unwrap();
        }
    });
    me.goes_to("Usage");
    me.sees("$1.05");
    assert_eq!(me.stands_still().times("The first 100 of"), 0);

    me.press_by("Models", "Chats");
    me.sees("sess-");
    let top = me.place_of("Work done in Detached");
    me.rolls(top, point(px(0.), px(-8000.)));
    me.sees("The first 100 of 105");

    let foot = me.place_of("The first 100 of 105");
    me.rolls(foot, point(px(0.), px(8000.)));
    me.press("Today");
    me.sees("$1.00");
    let top = me.place_of("Work done in Detached");
    me.rolls(top, point(px(0.), px(-8000.)));
    me.sees("sess-c0");
    assert_eq!(me.stands_still().times("The first 100 of"), 0);
}

everywhere!(
    a_drafted_commit_message_is_counted_under_its_repo_and_mission,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let topic = common::mission::topic(sb, &["api"]);
            fs::write(topic.trees[0].join("staged.txt"), "pub fn retry() {}\n").unwrap();
            sb.git(&topic.trees[0], &["add", "staged.txt"]);
            of = Some(topic);
        });
        let _topic = of;
        me.goes_to("Usage");
        me.sees("No agent worked in this period.");
        me.goes_to("Retry payments");
        me.shows_the_panel();
        me.press("What to do with the changes");
        me.press("Write a commit message");
        me.sees("Copy");
        me.key("escape");
        me.goes_to("Usage");
        me.sees("Claude Agent");
        me.press_by("Models", "Repositories");
        me.sees("api · 1 turn");
        me.sees_no("Global");
        me.press_by("Models", "Missions");
        me.sees("Retry payments · 1 turn");
        me.sees_no("No mission ·");
        assert_eq!(me.stands_still().times("No mission"), 0);
    }
);

#[test]
fn going_on_from_a_usage_chat_starts_the_mission_in_the_chats_workspace() {
    for place in [Place::Here, Place::OtherMachine] {
        let mut other_ws = None;
        let me = &mut Person::at(place, |sb| {
            let codex = ("CODEX_HOME".into(), sb.path("codex").display().to_string());
            sb.state.env.write().unwrap().vars.push(codex);
            common::pushed(sb, "api");
            let other = api::save_workspace(&sb.state, "Other".into(), None).unwrap();
            let web = sb.clone_pair("web");
            api::add_folder(&sb.state, Some(other.clone()), web.display().to_string()).unwrap();
            let tree = sb.path("trees/other-web");
            let at = tree.display().to_string();
            sb.git(&web, &["worktree", "add", "-qb", "topic-web", &at]);
            let set = sessions::adopt(&sb.state, &other, "web work", &[at]).unwrap();
            sessions::archive(&sb.state, &other, &set.id).unwrap();
            let chat_id = crate::past::said(sb, 1, &tree, "Carry on in Other");
            detached_core::chat_index::created_in(
                &sb.state,
                &chat_id,
                "codex",
                Some(tree.to_str().unwrap()),
            )
            .unwrap();
            detached_core::chat_index::retitle(&sb.state, &chat_id, "Carry on in Other").unwrap();
            let mut turn = seed_turn("t-other", "codex", now_ms() as i64, 1_000, 200, Some(0.10));
            turn.session = chat_id;
            turn.mission = Some(set.id);
            Store::open(&sb.state, &web)
                .unwrap()
                .save_turn(&turn)
                .unwrap();
            other_ws = Some(other);
        });
        let other = other_ws.unwrap();
        let default_scope = me
            .cx
            .read(|cx| kernel::workspace::Workspace::get(cx).scope().id().clone());
        me.goes_to("Usage");
        me.press_by("Models", "Chats");
        me.press("Carry on in Other");
        me.sees("Go on in a new mission");
        me.press("Go on in a new mission");
        me.finds_written("our conversation so far");
        let (ws, other_live, default_live) = me.cx.read(|cx| {
            let w = kernel::workspace::Workspace::get(cx);
            let live = |sets: &[sessions::Workset]| sets.iter().filter(|s| s.visible()).count();
            (
                w.scope().id().workspace.clone(),
                live(w.sessions()),
                live(w.sessions_in(&default_scope)),
            )
        });
        assert_eq!(ws, other, "{place:?}: mission opened in wrong workspace");
        assert_eq!(other_live, 1, "{place:?}: mission missing in Other");
        assert_eq!(default_live, 0, "{place:?}: leaked mission into Default");
    }
}
