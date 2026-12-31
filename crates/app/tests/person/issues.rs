//! The issues of a tracker.

use std::env::consts::EXE_SUFFIX;
use std::fs;

use detached_core::git::testutil::Sandbox;
use detached_core::jira::{self, JiraAccountInput, JiraFlavor};
use detached_core::plugins::{self, Plugin, Scope};
use detached_core::testutil::fake_tracker;
use detached_forge_fake::{Forge, JiraSeed, Seed};
use gpui_kit::{ElementId, SharedString, point, px};
use serde_json::json;

use crate::common;
use crate::hand::{Person, Place, everywhere};
use crate::reviews::sent;
use crate::work::begins_over;

pub(crate) fn account(tracker: &Forge) -> JiraAccountInput {
    JiraAccountInput {
        id: None,
        flavor: JiraFlavor::Cloud,
        base_url: tracker.jira_cloud(),
        email: "dev@example.com".into(),
        label: "Jira Cloud".into(),
        token: Some("jira-cloud-token".into()),
    }
}

/// The repositories `gitlab` and `github` with a tracker, as `change` leaves them.
fn tracked(place: Place, change: impl FnOnce(&Sandbox, &Forge, Seed)) -> (Person, Forge) {
    let mut of = None;
    let me = Person::at(place, |sb| {
        let (tracker, seed) = common::make_forge(sb, &sb.path("repos"));
        tracker.seed_jira(JiraSeed::sample());
        change(sb, &tracker, seed);
        jira::save_account(&sb.state, account(&tracker)).unwrap();
        of = Some(tracker);
    });
    (me, of.unwrap())
}

/// Before the issues of a tracker.
fn issues(place: Place, change: impl FnOnce(&mut JiraSeed)) -> (Person, Forge) {
    let (mut me, tracker) = tracked(place, |_, tracker, _| {
        let mut seed = JiraSeed::sample();
        change(&mut seed);
        tracker.seed_jira(seed);
    });
    me.goes_to("More");
    me.goes_to("Issues");
    me.sees("Fix login timeout");
    (me, tracker)
}

everywhere!(an_issue_an_agent_moves_is_moved_on_the_screen, |place| {
    let tracker = Forge::start().unwrap();
    tracker.seed_jira(JiraSeed::sample());
    let words = r#"Mend it
fake: say Mended; wait gate; act {"action": "tracker", "args": {"op": "transition", "key": "DET-101", "to": "Done"}}"#;
    let me = &mut begins_over(place, words, "{}", |sb, _| {
        _ = jira::save_account(&sb.state, account(&tracker)).unwrap();
    });
    me.sees("Mended");
    me.goes_to("More");
    me.goes_to("Issues");
    me.sees("Fix login timeout");
    me.press("Board");
    me.sees("In Progress)");
    fs::write(me.sb.path("claude/gate"), "").unwrap();
    me.sees("slow networks (Done)");
});

everywhere!(an_issue_goes_from_the_list_into_work, |place| {
    let (me, _tracker) = &mut issues(place, |seed| {
        for n in 1..60 {
            let mut more = seed.issues[1].clone();
            (more.key, more.summary) = (format!("DET-{}", 200 + n), format!("Small thing {n}."));
            more.updated = "2026-11-15T14:00:00.000+0000".into();
            seed.issues.push(more);
        }
    });
    me.press("Next");
    me.sees("Small thing 55.");
    me.press("Prev");
    me.goes_into("Search by words, key or JQL");
    me.types("shortcut");
    me.key("enter");
    me.sees_no("Small thing 1.");
    me.sees("Allow jumping straight into the JQL bar.");
    me.press("To Do");
    me.press("In Review");
    me.comes_to("the issue is moved in the list too", |look| {
        look.times("In Review") >= 2
    });
    me.press("Branch");
    me.press_line("gitlab");
    me.sees("Created branch DET-102-add-keyboard-shortcut-for-issue-search");
    let on = |repo: &str| {
        let repo = me.sb.path("repos").join(repo);
        me.sb.git(&repo, &["branch", "--show-current"])
    };
    let branch = "DET-102-add-keyboard-shortcut-for-issue-search";
    assert_eq!(
        (on("gitlab").as_str(), on("github").as_str()),
        (branch, "feature")
    );
    me.goes_to("Issues");
    me.press("Ask agent");
    me.press_line("github");
    me.sees("What should we work on in github?");
    me.finds_written("Allow jumping straight");
    me.goes_to("Home");
    me.press_field("Message");
    me.types("Half a task");
    me.finds_written("Half a task");
    me.goes_to("Issues");
    me.press_by("Branch", "Start a mission");
    me.sees("From an issue");
    me.finds_written("Half a task");
    me.finds_written("DET-102");
});

everywhere!(
    an_issue_is_not_asked_about_where_nothing_is_written,
    |place| {
        let (me, _tracker) = &mut issues(place, |_| ());
        me.goes_to("Repositories");
        me.menu_of("github");
        me.press("Read only");
        me.goes_to("Issues");
        me.press("Fix login timeout");
        me.press("Ask agent");
        me.sees("What should we work on in gitlab?");
        me.finds_written("Fix login timeout");
    }
);

#[test]
fn an_issue_that_comes_while_a_mission_starts_waits_for_the_next_one() {
    let (me, _tracker) = &mut issues(Place::Here, |_| ());
    me.press("Fix login timeout");
    me.sees("Ask agent");
    me.goes_to("Home");
    me.press_field("Message");
    me.types("fake: say It began");
    me.comes_to_rest();
    let busy = me.has_no_free_thread();
    me.key("enter");
    me.goes_to("Issues");
    me.press_by("Branch", "Start a mission");
    me.finds_written("Fix login timeout");
    drop(busy);
    me.hears("It began");
    me.goes_to("Home");
    me.finds_written("Fix login timeout");
    assert!(!me.stands_still().holds("It began"));
}

everywhere!(
    what_is_written_in_a_second_chat_outlives_a_finish,
    |place| {
        let (me, _tracker) = &mut tracked(place, |sb, _, _| {
            let at = sb.path("topic").display().to_string();
            let gitlab = sb.path("repos/gitlab");
            sb.git(&gitlab, &["worktree", "add", "-qb", "topic", &at, "main"]);
            let ws = common::mission::workspace(sb);
            detached_core::sessions::adopt(&sb.state, &ws, "Retry payments", &[at]).unwrap();
        });
        me.press("Retry payments");
        me.sees("What should we work on");
        me.says("fake: say It waits longer");
        me.hears("It waits longer");
        me.goes_to("More");
        me.goes_to("Issues");
        me.press("Fix login timeout");
        me.press("Ask agent");
        me.finds_written("Fix login timeout");
        me.press_field("Message");
        me.types("Half a task. ");
        me.finds_written("Half a task. ");
        me.menu_of("Retry payments");
        me.press("Finish…");
        me.sees("Nothing needs you");
        me.sees_no("Half a task. ");
        me.goes_to("History");
        me.press("Retry payments");
        me.cannot("Remove worktrees…");
        me.press("Bring back");
        me.sees("gitlab: its worktree is made again from topic.");
        me.press_by("Cancel", "Bring back");
        me.finds_written("Half a task. ");
        me.restarts();
        me.goes_to("Retry payments");
        me.finds_written("Half a task. ");
    }
);

everywhere!(a_card_is_moved_on_its_board, |place| {
    let (me, tracker) = &mut issues(place, |_| ());
    me.press("Board");
    me.drags_to("DET-101", "DET-102");
    me.sees("slow networks (To Do)");
    me.menu_of("DET-102");
    me.press("Move to › In Review");
    me.sees("issue search (In Review)");
    me.comes_to("the server has it", |_| {
        !sent(tracker, "/DET-102/transitions").is_empty()
    });
    let mut stuck = JiraSeed::sample();
    stuck.fail_transitions = true;
    (stuck.issues[1].status, stuck.issues[1].status_id) = ("In Review".into(), "4".into());
    tracker.seed_jira(stuck);
    me.menu_of("DET-102");
    me.press("Move to › Done");
    me.sees("Could not move DET-102");
    me.sees("issue search (In Review)");
    me.press("DET Scrum");
    me.press("OPS Kanban");
    me.sees("OPS-7");
    me.press("Only mine");
    me.sees_no("OPS-7");
    me.press("Clear");
    me.goes_into("Filter cards");
    me.types("certif");
    me.sees("OPS-7");
    me.types("zzz");
    me.sees_no("OPS-7");
    me.restarts();
    me.goes_to("Issues");
    me.sees("OPS-7");
});

everywhere!(
    a_tracker_is_connected_where_its_issues_are_missed,
    |place| {
        let tracker = Forge::start().unwrap();
        tracker.seed_jira(JiraSeed::sample());
        let me = &mut Person::at(place, |_| ());
        me.goes_to("More");
        me.goes_to("Issues");
        me.press("Connect…");
        me.press("Add account");
        me.press("Service");
        me.press("Jira");
        for (field, words) in [
            ("Address", tracker.jira_cloud()),
            ("Email", "dev@example.com".into()),
            ("Token", "jira-cloud-token".into()),
        ] {
            me.goes_into(field);
            me.types(&words);
        }
        me.press("Connect");
        me.sees("Signed in as Jane Dev");
        me.press("Back");
        me.sees("Fix login timeout");
    }
);

everywhere!(a_card_dropped_twice_moves_once, |place| {
    let (me, tracker) = &mut issues(place, |_| ());
    me.press("Board");
    me.sees("DET-102");
    me.drags_twice_to("DET-101", "DET-102");
    me.sees("slow networks (To Do)");
    me.comes_to("the server does not have it", |_| {
        !sent(tracker, "/DET-101/transitions").is_empty()
    });
    me.stands_still_for(1000);
    me.sees_no("Could not move");
    assert_eq!(sent(tracker, "/DET-101/transitions").len(), 1);
});

/// Puts `repo` on a pushed `branch`.
fn on_branch(sb: &Sandbox, repo: &str, branch: &str) {
    let repo = sb.path("repos").join(repo);
    let (there, upstream) = (
        format!("refs/remotes/origin/{branch}"),
        format!("origin/{branch}"),
    );
    sb.git(&repo, &["switch", "-qC", branch]);
    sb.git(&repo, &["update-ref", &there, "HEAD"]);
    sb.git(&repo, &["branch", "-q", "--set-upstream-to", &upstream]);
}

everywhere!(the_issue_of_a_branch_is_told_beside_it, |place| {
    let (me, _tracker) = &mut tracked(place, |sb, forge, mut seed| {
        on_branch(sb, "gitlab", "DET-101-fix-login");
        seed.projects[0].mrs[0].source_branch = "DET-101-fix-login".into();
        forge.reset(seed);
        let github = sb.path("repos/github");
        sb.commit(&github, "more.txt", "more\n", "DET-101 rewrite the login");
    });
    let github = me.sb.path("repos/github");
    me.press("New chat");
    me.press("DET-101 In Progress");
    me.press("In Review");
    me.sees("DET-101 In Review");
    me.goes_to("More");
    me.goes_to("Merge requests");
    me.press("github");
    me.press("All repos");
    me.press("DET-101 In Review");
    me.press("Done");
    me.sees("DET-101 Done");
    me.press_by("New", "New chat");
    me.sees("DET-101 Done");
    me.sb.git(&github, &["switch", "-qc", "OPS-7-certificates"]);
    me.sees("OPS-7 Done");
    me.goes_to("Issues");
    me.press("Board");
    me.sees("OPS Kanban");
    me.press("New chat");
    me.sb.git(&github, &["switch", "-qc", "DET-999-missing"]);
    me.sees("DET-999 unavailable");
    me.sees("404");
    me.press("github · DET-999");
    me.press("OPS-7 Done");
    me.press("Open");
    me.sees("Certificates rotated and verified.");
});

everywhere!(a_new_request_moves_its_issue_when_one_asks, |place| {
    let (me, tracker) = &mut tracked(place, |sb, forge, mut seed| {
        on_branch(sb, "gitlab", "DET-101-fix-login");
        on_branch(sb, "github", "DET-102-shortcut");
        seed.projects.iter_mut().for_each(|p| p.mrs.clear());
        forge.reset(seed);
    });
    me.goes_to("More");
    me.goes_to("Merge requests");
    me.press("Create");
    me.sees("Move DET-102 to");
    me.press_by("Cancel", "Create");
    me.sees("#1");
    assert!(
        sent(tracker, "/transitions").is_empty(),
        "nobody asked for it"
    );
    me.goes_to("Merge requests");
    me.press("github");
    me.press("gitlab");
    me.press("Create");
    me.press("Move DET-101 to");
    me.press("Next state");
    me.press("In Review");
    me.press_by("Cancel", "Create");
    me.sees("!1");
    me.comes_to("the issue is moved", |_| {
        let moved = sent(tracker, "/DET-101/transitions");
        moved == [json!({ "transition": { "id": "31" } })]
    });
    on_branch(&me.sb, "github", "DET-102-again");
    me.key("escape");
    me.goes_to("Repositories");
    me.sees("DET-102-again");
    me.goes_to("Merge requests");
    me.press("gitlab");
    me.press("github");
    me.press("Create");
    me.sees("Move DET-102 to");
    me.sees("In Review");
});

/// Puts in the plugin of a tracker with the issues `ENG-1` and `ENG-2`.
fn plugin(sb: &Sandbox, id: &str, name: &str, scope: &Scope) -> Plugin {
    plugin_with(sb, id, name, scope, "")
}

fn plugin_with(sb: &Sandbox, id: &str, name: &str, scope: &Scope, arg: &str) -> Plugin {
    let dir = sb.path(id);
    let bin = format!("fake_tracker{EXE_SUFFIX}");
    let is = format!(
        "detached = 2\nid = \"{id}\"\nname = \"{name}\"\nversion = \"0.1.0\"\n\n[tracker]\nrun = [\"./{bin}\", \"{arg}\"]\n"
    );
    common::write(&dir, [("plugin.toml", is)]);
    fs::copy(fake_tracker(), dir.join(&bin)).unwrap();
    let plugin = plugins::install(&sb.state, &dir, scope).unwrap();
    plugins::accept(&sb.state, &plugin).unwrap();
    plugin
}

everywhere!(a_tracker_of_a_plugin_stands_beside_the_other, |place| {
    let (me, _tracker) = &mut tracked(place, |sb, _, _| {
        on_branch(sb, "github", "ENG-1-pty");
        let all = plugin(sb, "linear", "Linear", &Scope::Global);
        plugins::set_on(&sb.state, &all, true).unwrap();
        plugin(sb, "team", "Team", &Scope::Global);
    });
    me.press("New chat");
    me.press("ENG-1 In Progress");
    me.press("In Review");
    me.sees("ENG-1 In Review");
    me.goes_to("More");
    me.goes_to("Issues");
    me.sees("Fix PTY leak");
    me.press("Board");
    me.drags_to("ENG-2", "ENG-1");
    me.press("In Review");
    me.sees("filter (In Review)");
    me.press("Linear");
    me.press("Jira Cloud");
    me.sees("DET-101");
    me.press("Jira Cloud");
    me.press("Linear");
    me.sees("filter (In Review)");
    me.press("Settings");
    me.press("Plugins");
    me.press("Use Linear");
    me.press("Use Team");
    me.press("Back");
    me.press("New chat");
    me.sees("ENG-1 In Progress");
});

everywhere!(
    an_agent_asks_before_it_writes_to_a_tracker_or_a_server,
    |place| {
        let (me, tracker) = &mut tracked(place, |sb, _, _| {
            fs::write(sb.path("claude/fake.json"), "{}").unwrap();
            common::step_by_step(sb);
        });
        me.key("secondary-n");
        me.press("gitlab");
        me.key("secondary-n");
        me.types(r#"Tell them
fake: act {"action": "tracker", "args": {"op": "transition", "key": "DET-101", "to": "Done"}}; act {"action": "forge", "args": {"op": "comment", "mr": 1, "body": "It is mended"}}; say Told"#);
        me.key("enter");
        me.sees("Move DET-101 from In Progress to Done");
        assert!(
            sent(tracker, "/transitions").is_empty(),
            "it has only asked"
        );
        me.press("Update");
        me.sees("mr: #1");
        assert_eq!(sent(tracker, "/DET-101/transitions").len(), 1);
        assert!(sent(tracker, "/notes").is_empty(), "it has only asked");
        me.press("Allow once");
        me.sees("Told");
        assert_eq!(sent(tracker, "/notes"), [json!({ "body": "It is mended" })]);
    }
);

#[test]
fn the_board_of_earlier_versions_shows_until_a_workspace_picks_its_own() {
    let (mut old, mut of) = (String::new(), None);
    let me = &mut Person::at(Place::Here, |sb| {
        let (tracker, _) = common::make_forge(sb, &sb.path("repos"));
        tracker.seed_jira(JiraSeed::sample());
        let saved = jira::save_account(&sb.state, account(&tracker)).unwrap();
        old = format!("jira.board.{}", saved.id);
        let kept = serde_json::json!({&old: 2}).to_string();
        fs::write(sb.state.config_dir.join("ui.json"), kept).unwrap();
        of = Some(tracker);
    });
    me.goes_to("More");
    me.goes_to("Issues");
    me.press("Board");
    me.press("OPS Kanban");
    me.press("DET Scrum");
    me.sees_no("OPS Kanban");
    me.restarts();
    me.goes_to("Issues");
    me.press("Board");
    me.sees("DET Scrum");
    let kept = fs::read_to_string(me.sb.state.config_dir.join("ui.json")).unwrap();
    let kept: serde_json::Value = serde_json::from_str(&kept).unwrap();
    assert_eq!(kept[&old], 2, "{kept}");
}

#[test]
fn a_board_rolls_one_way_at_a_time() {
    let (me, _tracker) = &mut issues(Place::Here, |seed| {
        for n in 200..230 {
            let mut more = seed.issues[1].clone();
            (more.key, more.summary) = (format!("DET-{n}"), format!("Small thing {n}"));
            let key = more.key.clone();
            seed.issues.push(more);
            seed.boards[0].sprints[0].issue_keys.push(key.clone());
            seed.boards[0].issue_keys.push(key);
        }
        for n in 1..=4 {
            let mut more = seed.boards[0].columns[0].clone();
            (more.name, more.status_ids) = (format!("Extra {n}"), vec![format!("9{n}")]);
            seed.boards[0].columns.push(more);
        }
    });
    me.press("Board");
    let at = me.place_of("Small thing 201");
    me.rolls(at, point(px(0.), px(-90.)));
    let down = me.place_of("Small thing 201");
    assert_eq!((down.x, down.y < at.y), (at.x, true));
    me.rolls(down, point(px(-120.), px(0.)));
    let aside = me.place_of("Small thing 201");
    assert_eq!((aside.x < at.x, aside.y), (true, down.y));
    me.press("More columns");
    me.sees("Extra 4");
}

everywhere!(
    a_branch_from_an_issue_tells_checkout_failures_and_skips_read_only_repos,
    |place| {
        let (me, _tracker) = &mut tracked(place, |sb, _, _| {
            common::pushed(sb, "api");
            let ws = common::mission::workspace(sb);
            let github = sb.path("repos/github").display().to_string();
            detached_core::api::set_repo_read_only(&sb.state, ws, github, true).unwrap();
            let gitlab = sb.path("repos/gitlab");
            sb.git(&gitlab, &["switch", "-qc", "side"]);
            sb.commit(&gitlab, "README.md", "side\n", "Side");
            sb.git(&gitlab, &["switch", "-q", "feature"]);
            sb.commit(&gitlab, "README.md", "feature\n", "Feature");
            let _ = detached_core::git::runner::run(
                &sb.state.env(),
                &gitlab,
                &["merge", "side"],
                detached_core::git::runner::Kind::Write,
                detached_core::git::runner::Opts::default(),
            );
        });
        me.goes_to("More");
        me.goes_to("Issues");
        me.sees("Fix login timeout");
        me.press("Branch");
        me.sees("gitlab");
        me.sees("api");
        me.sees_no("github");
        me.press_line("gitlab");
        me.sees("Checkout of DET-101-fix-login-timeout-on-slow-networks refused");
        me.sees_no("Created branch");
        let on = me
            .sb
            .git(&me.sb.path("repos/gitlab"), &["branch", "--show-current"]);
        assert_eq!(on, "feature");
        me.goes_to("Repositories");
        for repo in ["gitlab", "api"] {
            me.menu_of(repo);
            me.press("Read only");
        }
        me.goes_to("Issues");
        me.press("Branch");
        me.sees("No writable repository");
    }
);

#[test]
fn hidden_selection_is_not_moved_or_opened_on_the_board() {
    let (me, tracker) = &mut issues(Place::Here, |_| ());
    let marked = |me: &mut Person, key: &str| {
        me.comes_to("the card is not marked", |look| {
            let card = look.called(key).into_iter().next();
            card.is_some_and(|card| card.selected() == Some(true))
        });
    };
    me.press("Board");
    me.sees("DET-102");
    me.key("right");
    marked(me, "DET-101");
    me.press("Type");
    me.press("Story");
    me.sees_no("DET-101");
    me.key("shift-right");
    marked(me, "DET-102");
    me.stands_still();
    assert!(sent(tracker, "/transitions").is_empty());

    me.press("Story");
    me.press("Bug");
    me.sees_no("DET-102");
    me.key("enter");
    marked(me, "DET-101");
    assert_eq!(me.stands_still().times("Raise timeout"), 0);
    me.key("enter");
    me.sees("Raise timeout");
}

#[test]

fn the_marked_issue_stays_in_sight_with_the_keyboard() {
    let (me, _tracker) = &mut issues(Place::Here, |seed| {
        let mut far = seed.boards[0].columns[0].clone();
        (far.name, far.status_ids) = ("Far".into(), vec!["94".into()]);
        seed.boards[0].columns.push(far);
        for n in 200..=230 {
            let mut more = seed.issues[1].clone();
            (more.key, more.summary) = (format!("DET-{n}"), format!("Small thing {n}"));
            if n == 230 {
                (more.status, more.status_id) = ("Far".into(), "94".into());
            }
            seed.boards[0].sprints[0].issue_keys.push(more.key.clone());
            seed.boards[0].issue_keys.push(more.key.clone());
            seed.issues.push(more);
        }
    });
    let mut marked = |keys: &[(&str, usize)], within: &str, key: &str| {
        let place = ElementId::from(SharedString::from(within.to_owned()));
        me.comes_to(&format!("no {within}"), |look| {
            look.things.iter().any(|e| e.path().last() == Some(&place))
        });
        me.stands_still();
        for (key, times) in keys {
            (0..*times).for_each(|_| me.key(key));
        }
        me.comes_to(&format!("{key} is marked out of sight"), |look| {
            let place = look.things.iter().find(|e| e.path().last() == Some(&place));
            let mut marked = look.things.iter().filter(|e| {
                let is_key = e.label().is_some_and(|label| label.contains(key));
                e.selected() == Some(true) && is_key
            });
            let place = place.map(|e| e.bounds().dilate(px(1.)));
            marked.any(|e| place.is_some_and(|place| e.bounds().is_contained_within(&place)))
        });
        me.press(if within == "jira.list" {
            "Board"
        } else {
            "List"
        });
    };
    marked(&[("down", 25)], "jira.list", "Small thing 2");
    marked(&[("down", 25)], "jira.board.columns", "DET-2");
}

#[test]
fn only_a_plugin_that_tracks_offers_an_issue_on_home() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        on_branch(sb, "api", "ENG-1-pty");
        let bin = format!("fake_tracker{EXE_SUFFIX}");
        let plain = "detached = 3\nid = \"plain\"\nname = \"Plain\"\n\n[[files]]\nextensions = [\"demo\"]\nrun = [\"true\"]\n";
        let tracks = format!(
            "detached = 2\nid = \"tracks\"\nname = \"Tracks\"\nversion = \"0.1.0\"\n\n[tracker]\nrun = [\"./{bin}\"]\n"
        );
        common::write(&sb.path("plain"), [("plugin.toml", plain)]);
        common::write(&sb.path("tracks"), [("plugin.toml", &*tracks)]);
        fs::copy(fake_tracker(), sb.path("tracks").join(&bin)).unwrap();
        let p = plugins::install(&sb.state, &sb.path("plain"), &Scope::Global).unwrap();
        plugins::accept(&sb.state, &p).unwrap();
        plugins::set_on(&sb.state, &p, true).unwrap();
    });
    let look = me.stands_still();
    assert_eq!(look.buttons("From an issue"), 0, "{}", look.describe());
    me.press("Settings");
    me.press_tab("Plugins");
    me.press("Use Plain");
    me.press("Catalog");
    me.press("Choose its folder");
    me.picks_file(me.sb.path("tracks"));
    me.sees("On, 0.1.0, works from its folder");
    me.press("Back");
    me.goes_to("Home");
    me.press("From an issue");
    me.sees("ENG-1 Fix PTY leak");
    me.key("escape");
    me.press("New chat");
    me.sees("ENG-1 In Progress");
}

#[test]
fn an_agent_moves_an_issue_whose_tracker_names_only_the_transition() {
    let words = r#"Close it
fake: act {"action": "tracker", "args": {"op": "transition", "key": "ENG-1", "to": "Done"}}; say Moved"#;
    let me = &mut begins_over(Place::Here, words, "{}", |sb, _| {
        common::step_by_step(sb);
        let p = plugin_with(sb, "linear", "Linear", &Scope::Global, "--omit-to-status");
        plugins::set_on(&sb.state, &p, true).unwrap();
    });
    me.sees("Move ENG-1 from In Progress to Done");
    me.press("Update");
    me.hears("Moved");
    me.goes_to("More");
    me.goes_to("Issues");
    me.press("Board");
    me.sees("PTY leak (Done)");
}

#[test]
fn editing_a_file_does_not_re_run_own_commits_for_the_issue_chip() {
    let (me, _tracker) = &mut tracked(Place::Here, |sb, _, _| {
        let github = sb.path("repos/github");
        sb.commit(&github, "more.txt", "more\n", "DET-101 rewrite the login");
    });
    me.press("New chat");
    me.sees("DET-101 In Progress");
    me.comes_to_rest();

    let before = me.gits().len();
    me.writes("github", "draft.txt", "wip\n");
    let trace = me.sb.path("git.trace");
    me.comes_to("status ran", |_| {
        fs::read_to_string(&trace).is_ok_and(|t| t.matches("built-in: ").count() > before)
    });
    me.comes_to_rest();
    let ran = me.gits().split_off(before);
    let all = ran.join("\n");
    assert!(
        ran.iter().any(|c| c.contains("status")),
        "no status:\n{all}"
    );
    assert!(
        !ran.iter().any(|c| c.contains("--no-merges")),
        "OwnCommits should not re-run when HEAD and upstream are unchanged:\n{all}"
    );
}

everywhere!(
    a_card_dropped_as_one_leaves_its_board_moves_only_there,
    |place| {
        let other = Forge::start().unwrap();
        other.seed_jira(JiraSeed::sample());
        let (me, tracker) = &mut tracked(place, |sb, _, _| {
            let second = JiraAccountInput {
                label: "Second".into(),
                ..account(&other)
            };
            jira::save_account(&sb.state, second).unwrap();
        });
        me.goes_to("More");
        me.goes_to("Issues");
        me.sees("Fix login timeout");
        me.press("Board");
        me.sees("DET-101");
        let tracks = |me: &mut Person, now: &str, next: &str| {
            me.press(now);
            me.press(next);
            me.sees("DET-101");
        };
        let first = me.until("a tracker is picked", |look| {
            ["Jira Cloud", "Second"]
                .into_iter()
                .find(|name| look.buttons(name) > 0)
        });
        let second = if first == "Second" {
            "Jira Cloud"
        } else {
            "Second"
        };
        let (here, there) = match first {
            "Second" => (&other, &*tracker),
            _ => (&*tracker, &other),
        };
        here.holds(Some("/transitions"));
        me.drags_to("DET-101", "DET-102");
        tracks(me, first, second);
        me.sees("slow networks (In Progress)");
        here.holds(None);
        me.comes_to("its own tracker has it", |_| {
            !sent(here, "/DET-101/transitions").is_empty()
        });
        me.stands_still_for(500);
        assert!(sent(there, "/DET-101/transitions").is_empty());
        me.sees("slow networks (In Progress)");
        tracks(me, second, first);
        me.sees("slow networks (To Do)");
    }
);

everywhere!(words_typed_for_one_tracker_do_not_search_another, |place| {
    let other = Forge::start().unwrap();
    other.seed_jira(JiraSeed::sample());
    let (me, _tracker) = &mut tracked(place, |sb, _, _| {
        let second = JiraAccountInput {
            label: "Second".into(),
            ..account(&other)
        };
        jira::save_account(&sb.state, second).unwrap();
    });
    me.goes_to("More");
    me.goes_to("Issues");
    me.sees("Fix login timeout");
    me.goes_into("Search by words, key or JQL");
    me.types("shortcut");
    me.key("enter");
    me.sees_no("Fix login timeout");
    let (now, next) = me.until("a tracker is picked", |look| {
        [("Jira Cloud", "Second"), ("Second", "Jira Cloud")]
            .into_iter()
            .find(|(now, _)| look.buttons(now) > 0)
    });
    me.press(now);
    me.press(next);
    me.sees("Fix login timeout");
});

#[test]
fn switching_from_board_to_list_loads_the_marked_issue() {
    let (me, _tracker) = &mut issues(Place::Here, |_| ());
    me.sees("Raise timeout");
    me.press("Board");
    me.sees("DET-102");
    me.key("left");
    me.press("List");
    me.sees("Allow jumping straight into the JQL bar.");
    assert_eq!(me.stands_still().times("Raise timeout"), 0);

    // The list has not the card that the board marks.
    me.goes_into("Search by words, key or JQL");
    me.types("shortcut");
    me.key("enter");
    me.sees_no("Fix login timeout");
    me.press("Board");
    me.press("DET Scrum");
    me.press("OPS Kanban");
    me.sees("OPS-7");
    me.key("right");
    me.press("List");
    me.sees("Allow jumping straight into the JQL bar.");
    let look = me.stands_still();
    let row = look.called("Add keyboard shortcut for issue search")[0];
    assert_eq!(row.selected(), Some(true));
}

everywhere!(
    a_board_move_handles_closing_the_view_and_switching_boards,
    |place| {
        let mut seed = JiraSeed::sample();
        // Give In Progress two statuses so dropping DET-102 there asks which transition to run.
        seed.boards[0].columns[1].status_ids = vec!["3".into(), "4".into()];
        let mut done = seed.issues[1].clone();
        done.key = "DET-103".into();
        done.summary = "Already done".into();
        done.status = "Done".into();
        done.status_id = "5".into();
        done.status_category = "done".into();
        seed.issues.push(done);
        seed.boards[0].sprints[0].issue_keys.push("DET-103".into());
        seed.boards[0].issue_keys.push("DET-103".into());

        let (me, tracker) = &mut tracked(place, |sb, tracker, _| {
            tracker.seed_jira(seed.clone());
            let aside = sb.state.save_workspace("Aside".into(), None).unwrap();
            let repo = sb.clone_pair("aside").display().to_string();
            sb.state.add_folder(Some(aside), repo).unwrap();
        });
        let origin = me
            .cx
            .read(|cx| kernel::workspace::Workspace::get(cx).scope().id().clone());
        me.goes_to("More");
        me.goes_to("Issues");
        me.sees("Fix login timeout");
        me.press("Board");
        me.sees("DET-101");

        // 1. Switching boards on the same tracker while a multi-transition drop loads must not pop a menu.
        tracker.holds(Some("/transitions"));
        me.drags_to("DET-102", "DET-101");
        me.press("DET Scrum");
        me.press("OPS Kanban");
        me.sees("OPS-7");
        tracker.holds(None);
        me.sees("DET-102 was not moved");
        assert_eq!(me.stands_still().buttons("In Review"), 0);

        // 2. Leaving the workspace (dropping JiraView) mid-fetch still runs a single-transition move.
        me.press("OPS Kanban");
        me.press("DET Scrum");
        me.sees("DET-101");
        tracker.holds(Some("/transitions"));
        me.drags_to("DET-101", "DET-102");
        me.key("secondary-o");
        me.press_line("Aside");
        let cx = me.cx.clone();
        me.comes_to("switched to Aside", |_| {
            cx.read(|cx| kernel::workspace::Workspace::get(cx).scope().id() != &origin)
        });
        tracker.holds(None);
        me.comes_to("move ran after JiraView closed", |_| {
            !sent(tracker, "/DET-101/transitions").is_empty()
        });

        // 3. A failed transition after JiraView closes still shows its failure notice.
        me.cx.update(|_, cx| {
            kernel::workspace::Workspace::global(cx)
                .update(cx, |w, cx| w.switch_scope(&origin, cx));
        });
        let cx = me.cx.clone();
        me.comes_to("returned to origin workspace", |_| {
            cx.read(|cx| kernel::workspace::Workspace::get(cx).scope().id() == &origin)
        });
        me.goes_to("Issues");
        me.tries("Board");
        me.sees("DET-101");
        seed.fail_transitions = true;
        tracker.seed_jira(seed);
        tracker.holds(Some("/transitions"));
        me.drags_to("DET-101", "DET-103");
        me.key("secondary-o");
        me.press_line("Aside");
        let cx = me.cx.clone();
        me.comes_to("switched to Aside again", |_| {
            cx.read(|cx| kernel::workspace::Workspace::get(cx).scope().id() != &origin)
        });
        tracker.holds(None);
        me.sees("Could not move DET-101");
    }
);

everywhere!(
    issues_show_load_error_instead_of_setup_when_trackers_fail,
    |place| {
        let me = &mut Person::at(place, |sb| {
            fs::write(sb.state.config_dir.join("plugins"), "").unwrap();
        });
        me.goes_to("More");
        me.goes_to("Issues");
        me.sees("Try again");
        let look = me.stands_still();
        assert_eq!(
            look.times("Connect Jira or add a tracker plugin"),
            0,
            "{}",
            look.describe()
        );
        assert_eq!(look.buttons("Connect…"), 0, "{}", look.describe());
        fs::remove_file(me.sb.state.config_dir.join("plugins")).unwrap();
        me.press("Try again");
        me.sees("Connect Jira or add a tracker plugin to see issues");
        me.sees("Connect…");
    }
);

everywhere!(
    issues_keep_cached_data_on_refresh_errors_and_disable_only_mine_without_user,
    |place| {
        let (me, tracker) = &mut tracked(place, |_, tracker, _| tracker.fail("/myself"));
        me.goes_to("More");
        me.goes_to("Issues");
        me.sees("Fix login timeout");
        me.press("Board");
        me.sees("DET-101");
        me.sees("DET-102");
        me.cannot_as("Only mine", "500");

        tracker.fail("");
        me.press("Refresh");
        me.press("Only mine");
        me.sees("Clear");
        me.sees("DET-101");
        me.press("Clear");
        me.sees_no("Clear");

        tracker.fail("/board");
        me.press("Refresh");
        me.sees("500");
        assert!(me.stands_still().says("DET-101"));
        tracker.fail("");
        me.press("Refresh");
        me.sees_no("500");
        me.sees("DET-101");

        me.press("List");
        me.press("Fix login timeout");
        me.sees("Raise timeout");
        tracker.fail("/search");
        me.press("Refresh");
        me.sees("500");
        assert!(me.stands_still().says("Fix login timeout"));
        tracker.fail("");
        me.press("Refresh");
        me.sees_no("500");

        tracker.fail("/issue/DET-101");
        me.press("Refresh");
        me.sees("500");
        assert!(me.stands_still().says("Raise timeout"));
        tracker.fail("");
        me.press("Refresh");
        me.sees_no("500");
        me.sees("Raise timeout");
    }
);

#[test]
fn board_filter_keys_clear_with_escape_and_return_to_cards_on_backspace() {
    let (me, _tracker) = &mut issues(Place::Here, |_| ());
    me.press("Board");
    me.sees("DET-102");
    me.key("left");
    me.comes_to("DET-102 is not marked", |look| {
        look.called("DET-102")
            .into_iter()
            .next()
            .is_some_and(|card| card.selected() == Some(true))
    });
    me.key("/");
    me.types("shortcut");
    me.sees_no("DET-101");
    me.key("escape");
    me.sees("DET-101");
    me.key("backspace");
    me.key("right");
    me.comes_to(
        "DET-101 is not marked after returning from filter",
        |look| {
            look.called("DET-101")
                .into_iter()
                .next()
                .is_some_and(|card| card.selected() == Some(true))
        },
    );
}

#[test]
fn a_context_menu_on_the_board_blocks_board_shortcuts() {
    let (me, tracker) = &mut issues(Place::Here, |_| ());
    me.press("Board");
    me.sees("DET-102");
    me.key("left");
    me.comes_to("DET-102 is not marked", |look| {
        look.called("DET-102")
            .into_iter()
            .next()
            .is_some_and(|card| card.selected() == Some(true))
    });
    me.menu_of("DET-102");
    me.sees("Move to");
    me.key("shift-right");
    me.key("shift-left");
    let look = me.stands_still();
    assert!(
        look.says("Move to"),
        "board shortcut closed the menu{}",
        look.describe()
    );
    assert!(
        sent(tracker, "/transitions").is_empty(),
        "board shortcut moved a card behind the open menu"
    );
    me.sees("issue search (To Do)");
    me.key("escape");
    me.sees_no("Move to");
    me.key("shift-right");
    me.comes_to("DET-102 did not move once the menu closed", |_| {
        !sent(tracker, "/DET-102/transitions").is_empty()
    });
}

everywhere!(paging_keeps_prev_and_updates_detail, |place| {
    let add = |seed: &mut JiraSeed, count: usize| {
        for n in 1..=count {
            let mut more = seed.issues[1].clone();
            (more.key, more.summary) = (format!("DET-{}", 200 + n), format!("Small thing {n}."));
            more.updated = "2026-11-15T14:00:00.000+0000".into();
            if n >= 45 {
                more.description_adf = json!({
                    "version": 1,
                    "type": "doc",
                    "content": [{
                        "type": "paragraph",
                        "content": [{ "type": "text", "text": "On the second page." }]
                    }]
                });
            }
            seed.issues.push(more);
        }
    };
    let (me, tracker) = &mut issues(place, |seed| add(seed, 105));
    me.sees("Raise timeout");
    me.press("Next");
    me.sees("On the second page.");
    me.sees_no("Raise timeout");

    let mut two_pages = JiraSeed::sample();
    add(&mut two_pages, 55);
    tracker.seed_jira(two_pages);
    me.press("Next");
    me.sees("No issues found");
    me.sees_no("On the second page.");
    me.press("Prev");
    me.sees("On the second page.");
    me.press("Prev");
    me.sees("Fix login timeout");
    me.sees("Raise timeout");

    me.goes_into("Search by words, key or JQL");
    me.types("det-101");
    me.key("enter");
    me.sees("Fix login timeout");
    me.sees_no("Add keyboard shortcut");
});

everywhere!(
    home_from_an_issue_groups_every_tracker_and_shows_errors_with_retry,
    |place| {
        let (me, tracker) = &mut tracked(place, |sb, tracker, _| {
            let linear = plugin(sb, "linear", "Linear", &Scope::Global);
            plugins::set_on(&sb.state, &linear, true).unwrap();
            tracker.fail("/search");
        });
        me.sees("From an issue");
        me.stands_still();
        me.press("From an issue");
        me.sees("Jira Cloud");
        me.sees("Linear");
        me.sees("ENG-1 Fix PTY leak");
        me.sees("500");
        me.sees("Try again");

        tracker.fail("");
        me.press("Try again");
        me.stands_still();
        me.press("From an issue");
        me.sees("DET-101 Fix login timeout");
        me.sees("ENG-1 Fix PTY leak");
        assert_eq!(me.stands_still().times("500"), 0);
    }
);

#[test]
fn a_commit_issue_chip_recovers_after_a_lost_line_without_spinning() {
    let (me, _tracker) = &mut tracked(Place::OtherMachine, |sb, _, _| {
        let at = sb.path("repos/topic");
        let gitlab = sb.path("repos/gitlab");
        sb.git(
            &gitlab,
            &[
                "worktree",
                "add",
                "-qb",
                "topic",
                at.to_str().unwrap(),
                "main",
            ],
        );
        sb.commit(&at, "more.txt", "more\n", "DET-101 rewrite the login");
        let ws = common::mission::workspace(sb);
        detached_core::sessions::adopt(
            &sb.state,
            &ws,
            "Retry payments",
            &[at.display().to_string()],
        )
        .unwrap();
    });
    me.sees("Retry payments");
    common::wait_until(&mut me.cx, |cx| {
        cx.read(|cx| {
            let w = kernel::workspace::Workspace::get(cx);
            let path = w
                .sessions()
                .iter()
                .find(|s| s.name == "Retry payments")
                .and_then(|s| s.members.first())
                .map(|m| m.path.as_str());
            path.and_then(|p| kernel::repo::Repo::get_in(cx, w.scope().id(), p))
                .and_then(kernel::repo::Repo::status)
                .is_some()
        })
    });
    me.loses_the_line();
    me.press("Retry payments");
    let look = me.stands_still();
    assert_eq!(look.times("DET-101"), 0, "{}", look.describe());
    me.has_the_line_again();
    me.sees("DET-101 In Progress");
}

#[test]
fn a_late_board_transition_menu_does_not_pop_after_leaving_issues() {
    let (me, tracker) = &mut issues(Place::Here, |seed| {
        seed.boards[0].columns[1].status_ids = vec!["3".into(), "4".into()];
    });
    me.press("Board");
    me.sees("DET-102");
    me.key("left");
    me.comes_to("DET-102 is not marked", |look| {
        look.called("DET-102")
            .into_iter()
            .next()
            .is_some_and(|card| card.selected() == Some(true))
    });
    tracker.holds(Some("/transitions"));
    me.key("shift-right");
    me.goes_to("Home");
    me.sees("Nothing needs you");
    tracker.holds(None);
    me.sees("DET-102 was not moved: its board was left too early");
    let look = me.stands_still();
    assert_eq!(
        look.times("Move DET-102 to In Progress"),
        0,
        "late board transition menu popped over Home{}",
        look.describe()
    );
}

#[test]
fn arrow_steps_in_the_issue_list_load_only_where_selection_rests() {
    let (me, tracker) = &mut issues(Place::Here, |seed| {
        for n in 1..=4 {
            let mut more = seed.issues[1].clone();
            (more.key, more.summary) = (format!("DET-{}", 200 + n), format!("Row {n}"));
            more.updated = format!("2026-12-14T14:0{n}:00.000+0000");
            more.description_adf = json!({
                "version": 1,
                "type": "doc",
                "content": [{
                    "type": "paragraph",
                    "content": [{ "type": "text", "text": format!("Body of row {n}") }]
                }]
            });
            seed.issues.push(more);
        }
    });
    me.sees("Raise timeout");
    me.stands_still();
    let issue_reads = |tracker: &Forge| {
        tracker
            .requests()
            .into_iter()
            .filter(|r| r.path.contains("/issue/"))
            .map(|r| r.path)
            .collect::<Vec<_>>()
    };
    let before = issue_reads(tracker).len();

    for _ in 0..4 {
        me.key("down");
        let _ = crate::hand::Look::of(&mut me.cx);
    }
    let look = crate::hand::Look::of(&mut me.cx);
    assert!(
        look.called("Row 3")
            .into_iter()
            .next()
            .is_some_and(|row| row.selected() == Some(true)),
        "selection should mark the target row immediately{}",
        look.describe()
    );
    assert_eq!(
        issue_reads(tracker).len(),
        before,
        "stepping rapidly with arrows must not load intermediate issues"
    );

    me.waits(1);
    me.sees("Body of row 3");
    let loaded = &issue_reads(tracker)[before..];
    assert!(
        loaded.iter().any(|p| p.contains("/issue/DET-203")),
        "resting issue did not load: {loaded:?}"
    );
    for skipped in ["DET-102", "DET-201", "DET-202"] {
        assert!(
            !loaded.iter().any(|p| p.contains(skipped)),
            "skipped issue {skipped} was fetched: {loaded:?}"
        );
    }
}

#[test]
fn plugin_issues_without_web_url_hide_browser_actions_and_board_clear_and_scroll_work() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        on_branch(sb, "api", "ENG-1-pty");
        let p = plugin_with(sb, "linear", "Linear", &Scope::Global, "--no-web-url");
        plugins::set_on(&sb.state, &p, true).unwrap();
    });
    me.press("New chat");
    me.press("ENG-1 In Progress");
    me.sees("Open");
    me.sees_no("Open in browser");
    me.key("escape");

    me.goes_to("More");
    me.goes_to("Issues");
    me.sees("Fix PTY leak");
    me.sees("Steps to reproduce:");
    me.menu_of("Fix PTY leak");
    me.sees("Copy key");
    me.sees_no("Open in browser");
    me.key("escape");

    me.key("o");
    me.stands_still();
    me.sees_no("Link not opened");

    me.press("Board");
    me.sees("ENG-1");
    me.menu_of("ENG-1");
    me.sees("Copy key");
    me.sees_no("Open in browser");
    me.key("escape");

    // Clicking Clear restores focus to the board for keyboard navigation.
    me.press("Only mine");
    me.sees_no("ENG-2");
    me.press("Clear");
    me.sees("ENG-2");
    me.key("left");
    me.comes_to("board did not regain focus after Clear", |look| {
        look.called("ENG-2")
            .into_iter()
            .next()
            .is_some_and(|e| e.selected() == Some(true))
    });

    me.key("o");
    me.stands_still();
    me.sees_no("Link not opened");

    // Opening detail view and pressing `o` also stays silent without web_url.
    me.key("enter");
    me.sees("Filter cards by text.");
    me.sees_no("Open in browser");
    me.key("o");
    me.stands_still();
    me.sees_no("Link not opened");
}

#[test]
fn a_wide_board_can_scroll_back_to_earlier_columns() {
    let (me, _tracker) = &mut issues(Place::Here, |seed| {
        for n in 1..=5 {
            let mut more = seed.boards[0].columns[0].clone();
            (more.name, more.status_ids) = (format!("Extra {n}"), vec![format!("9{n}")]);
            seed.boards[0].columns.push(more);
        }
    });
    me.press("Board");
    me.sees_no("Earlier columns");
    me.press("More columns");
    me.sees("Earlier columns");
    while me.stands_still().buttons("Earlier columns") > 0 {
        me.press("Earlier columns");
    }
    me.sees_no("Earlier columns");
    me.sees("DET-102");
}

everywhere!(
    a_failed_transition_lookup_shows_its_error_instead_of_none_available,
    |place| {
        let (me, tracker) = &mut tracked(place, |_, tracker, _| tracker.fail("/transitions"));
        me.goes_to("More");
        me.goes_to("Issues");
        me.sees("Fix login timeout");
        me.sees("Raise timeout");
        me.sees("Transitions could not be read");
        me.sees("500");

        me.press("Board");
        me.sees("DET-101");
        me.drags_to("DET-101", "DET-102");
        me.sees("Could not move DET-101");
        me.sees("500");
        assert_eq!(me.stands_still().times("No available transition"), 0);

        tracker.fail("");
        me.press("List");
        me.press("Refresh");
        me.sees_no("Transitions could not be read");
    }
);

everywhere!(
    a_board_stays_quiet_when_hidden_and_loads_full_issue_on_work_start,
    |place| {
        let (me, tracker) = &mut issues(place, |seed| {
            seed.issues[1].comments = seed.issues[0].comments.clone();
        });
        me.press("Board");
        me.sees("DET-102");
        me.stands_still();
        let reqs = tracker.requests();
        assert!(
            !reqs.iter().any(|r| r.path.ends_with("/issue/DET-102")),
            "board fetched full DET-102 before work started"
        );

        if place != Place::OtherMachine {
            let jira_hits = |tracker: &Forge| {
                tracker
                    .requests()
                    .into_iter()
                    .filter(|r| r.path.starts_with("/jira-cloud/"))
                    .count()
            };
            me.goes_to("History");
            me.stands_still();
            let before = jira_hits(tracker);
            me.waits(65);
            me.comes_back();
            me.stands_still();
            assert_eq!(
                jira_hits(tracker),
                before,
                "hidden Issues board reloaded Jira on window activation"
            );
            me.goes_to("Issues");
            me.sees("DET-102");
            me.comes_to("Issues did not refresh on return", |_| {
                jira_hits(tracker) > before
            });
        }

        me.menu_of("DET-102");
        me.press_item("Ask agent");
        me.press_line("github");
        me.sees("What should we work on in github?");
        me.finds_written("Allow jumping straight");
        me.finds_written("staging");

        me.goes_to("Issues");
        me.sees("DET-102");
        me.menu_of("DET-102");
        me.press_item("Start a mission");
        me.sees("From an issue");
        me.finds_written("Allow jumping straight");
        me.finds_written("staging");
    }
);

everywhere!(a_cut_board_says_not_all_issues_are_shown, |place| {
    let (me, tracker) = &mut issues(place, |seed| {
        seed.agile_disabled = true;
        for n in 1..=205 {
            let mut more = seed.issues[1].clone();
            (more.key, more.summary) = (format!("DET-{}", 200 + n), format!("Backlog item {n}"));
            seed.issues.push(more);
        }
    });
    me.press("Board");
    me.sees("Not all issues are shown");

    let mut small = JiraSeed::sample();
    small.agile_disabled = true;
    tracker.seed_jira(small);
    me.press("Refresh");
    me.sees_no("Not all issues are shown");
});

#[test]
fn transitions_name_their_state_in_menus_notices_and_chats() {
    let mut seed = JiraSeed::sample();
    let trs = vec![
        detached_forge_fake::JiraTransitionSeed {
            id: "21".into(),
            name: "Start progress".into(),
            to_status: "In Progress".into(),
            to_status_id: "3".into(),
            to_category: "indeterminate".into(),
        },
        detached_forge_fake::JiraTransitionSeed {
            id: "31".into(),
            name: "Send to QA".into(),
            to_status: "In Review".into(),
            to_status_id: "4".into(),
            to_category: "indeterminate".into(),
        },
        detached_forge_fake::JiraTransitionSeed {
            id: "41".into(),
            name: "Done".into(),
            to_status: "Done".into(),
            to_status_id: "5".into(),
            to_category: "done".into(),
        },
    ];
    seed.issues[0].transitions = trs.clone();
    seed.issues[1].transitions = trs;
    seed.boards[0].columns[1].status_ids = vec!["3".into(), "4".into()];

    let (me, _tracker) = &mut tracked(Place::Here, |sb, tracker, mut fseed| {
        tracker.seed_jira(seed.clone());
        on_branch(sb, "gitlab", "DET-102-shortcut");
        fseed.projects.iter_mut().for_each(|p| p.mrs.clear());
        tracker.reset(fseed);
        fs::write(sb.path("claude/fake.json"), "{}").unwrap();
        common::step_by_step(sb);
    });

    // Issue detail menu and notice name the target state, with step beside it when different.
    me.goes_to("More");
    me.goes_to("Issues");
    me.sees("Fix login timeout");
    me.stands_still();
    me.press("In Progress");
    me.sees("In Review (Send to QA)");
    me.sees("Done");
    me.press("In Review (Send to QA)");
    me.sees("Moved DET-101 to In Review");
    me.sees_no("Moved DET-101 to Send to QA");

    // Board multi-transition chooser menu uses the same transition words.
    me.press("Board");
    me.sees("DET-102");
    me.drags_to("DET-102", "DET-101");
    me.sees("In Progress (Start progress)");
    me.sees("In Review (Send to QA)");
    me.press("In Progress (Start progress)");
    me.sees("issue search (In Progress)");

    // New MR sheet select and notice use the same words and resolved state.
    me.goes_to("Merge requests");
    me.press("github");
    me.press("gitlab");
    me.press("Create");
    me.press("Move DET-102 to");
    me.press("Next state");
    me.sees("In Review (Send to QA)");
    me.press_item("In Review (Send to QA)");
    me.press_by("Cancel", "Create");
    me.sees("Moved DET-102 to In Review");
    me.sees_no("Moved DET-102 to Send to QA");
    me.sees("Open as a page");
    me.key("escape");
    me.sees_no("Open as a page");

    // An agent transition by numeric id records the resolved state in the chat transcript.
    me.goes_to("Home");
    me.press("New chat");
    me.sees("What should we work on in ");
    me.press_field("Message");
    me.says(
        r#"Move it
fake: act {"action": "tracker", "args": {"op": "transition", "key": "DET-101", "to": "21"}}; say Moved"#,
    );
    me.sees("Move DET-101 from In Review to In Progress");
    me.press("Update");
    me.hears("Moved");
    me.sees("Moved DET-101 to In Progress");
    me.sees_no("Moved DET-101 to 21");
    me.sees_no("Moved DET-101 to Start progress");
}

everywhere!(
    the_chosen_tracker_is_kept_per_workspace_across_restarts,
    |place| {
        let (me, _tracker) = &mut tracked(place, |sb, _, _| {
            let linear = plugin(sb, "linear", "Linear", &Scope::Global);
            plugins::set_on(&sb.state, &linear, true).unwrap();
            let aside = sb.state.save_workspace("Aside".into(), None).unwrap();
            let repo = sb.clone_pair("aside").display().to_string();
            sb.state.add_folder(Some(aside), repo).unwrap();
        });
        let origin = me
            .cx
            .read(|cx| kernel::workspace::Workspace::get(cx).scope().id().clone());
        me.goes_to("More");
        me.goes_to("Issues");
        me.sees("Fix PTY leak");
        me.press("Linear");
        me.press("Jira Cloud");
        me.sees("Fix login timeout");
        me.sees_no("Fix PTY leak");

        me.restarts();
        me.tries("More");
        me.goes_to("Issues");
        me.sees("Fix login timeout");
        me.sees_no("Fix PTY leak");

        me.key("secondary-o");
        me.press_line("Aside");
        let cx = me.cx.clone();
        me.comes_to("switched to Aside", |_| {
            cx.read(|cx| kernel::workspace::Workspace::get(cx).scope().id() != &origin)
        });
        me.tries("More");
        me.goes_to("Issues");
        me.sees("Fix PTY leak");
        me.sees_no("Fix login timeout");

        me.cx.update(|_, cx| {
            kernel::workspace::Workspace::global(cx)
                .update(cx, |w, cx| w.switch_scope(&origin, cx));
        });
        let cx = me.cx.clone();
        me.comes_to("returned to origin workspace", |_| {
            cx.read(|cx| kernel::workspace::Workspace::get(cx).scope().id() == &origin)
        });
        me.tries("More");
        me.goes_to("Issues");
        me.sees("Fix login timeout");
        me.sees_no("Fix PTY leak");
    }
);
