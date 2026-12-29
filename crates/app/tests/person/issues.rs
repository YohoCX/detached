//! The issues of a tracker.

use std::env::consts::EXE_SUFFIX;
use std::fs;

use detached_core::git::testutil::Sandbox;
use detached_core::jira::{self, JiraAccountInput, JiraFlavor};
use detached_core::plugins::{self, Plugin, Scope};
use detached_core::testutil::fake_tracker;
use detached_forge_fake::{Forge, JiraSeed, Seed};
use gpui_kit::{point, px};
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
    me.goes_to("Issues");
    me.press_by("Branch", "Start a mission");
    me.sees("From an issue");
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
    a_non_tracker_plugin_does_not_show_from_an_issue_on_home,
    |place| {
        let me = &mut Person::at(place, |sb| {
            common::pushed(sb, "api");
            let dir = sb.path("plain");
            let toml = "detached = 3\nid = \"plain\"\nname = \"Plain\"\n\n[[files]]\nextensions = [\"demo\"]\nrun = [\"true\"]\n";
            common::write(&dir, [("plugin.toml", toml)]);
            let p = plugins::install(&sb.state, &dir, &Scope::Global).unwrap();
            plugins::accept(&sb.state, &p).unwrap();
            plugins::set_on(&sb.state, &p, true).unwrap();
        });
        let look = me.stands_still();
        assert_eq!(
            look.buttons("From an issue"),
            0,
            "non-tracker plugin must not show From an issue{}",
            look.describe()
        );
    }
);

#[test]
fn a_dev_tracker_plugin_shows_on_home_and_on_branches() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        on_branch(sb, "api", "ENG-1-pty");
        let dir = sb.path("dev-tracker");
        let bin = format!("fake_tracker{EXE_SUFFIX}");
        let toml = format!(
            "detached = 2\nid = \"dev-tracker\"\nname = \"Dev Tracker\"\nversion = \"0.1.0\"\n\n[tracker]\nrun = [\"./{bin}\"]\n"
        );
        common::write(&dir, [("plugin.toml", toml)]);
        fs::copy(fake_tracker(), dir.join(&bin)).unwrap();
    });
    me.press("Settings");
    me.press_tab("Plugins");
    me.press("Open the Catalog");
    me.press("Choose its folder");
    me.picks_file(me.sb.path("dev-tracker"));
    me.sees("On, 0.1.0, works from its folder");
    me.press("Back");
    me.goes_to("Home");
    me.sees("From an issue");
    me.press("From an issue");
    me.sees("ENG-1 Fix PTY leak");
    me.key("escape");
    me.press("New chat");
    me.sees("ENG-1 In Progress");
}

everywhere!(
    plugin_transition_with_empty_to_status_works_in_ui_and_agent,
    |place| {
        let (me, tracker) = &mut tracked(place, |sb, tracker, _| {
            fs::write(sb.path("claude/fake.json"), "{}").unwrap();
            common::step_by_step(sb);
            let dir = sb.path("strict-tracker");
            let avatar = format!("{}/avatar/alice.png", tracker.jira_cloud());
            let script = r#"import json, sys
status, avatar = "In Progress", sys.argv[1]
trs = [
    {"id": "st_review", "name": "Review", "toStatus": "In Review", "toCategory": "inProgress"},
    {"id": "st_ship", "name": "Ship", "toStatus": "", "toCategory": "done"},
]
def issue():
    return {"key": "ENG-1", "summary": "Fix leak", "status": status, "statusCategory": "inProgress", "issueType": "Task", "project": "ENG", "assignee": "Alice", "assigneeAvatarUrl": avatar, "description": "", "comments": [], "webUrl": "", "updated": 0}
for line in sys.stdin:
    req = json.loads(line)
    rid, m, p = req.get("id"), req.get("method"), req.get("params", {})
    if m == "tracker/projects":
        out = {"result": {"projects": [{"key": "ENG", "name": "Eng", "issueTypes": ["Task"]}]}}
    elif m == "tracker/search":
        out = {"result": {"issues": [issue()], "nextCursor": None}}
    elif m == "tracker/issue":
        out = {"result": {"issue": issue(), "transitions": trs}}
    elif m == "tracker/transition":
        to = p.get("to", "")
        if to in ("In Review", "Ship"):
            status = to
            out = {"result": {"key": "ENG-1", "status": status, "statusCategory": "done" if to == "Ship" else "inProgress"}}
        else:
            out = {"error": {"code": -32000, "message": f"bad target {to!r}"}}
    else:
        out = {"result": {"ok": True, "user": "Alice"}}
    print(json.dumps({"jsonrpc": "2.0", "id": rid, **out}), flush=True)
"#;
            let toml = format!(
                "detached = 2\nid = \"strict\"\nname = \"Strict\"\nversion = \"0.1.0\"\n\n[tracker]\nrun = [\"python3\", \"{{plugin_dir}}/tracker.py\", {avatar:?}]\n"
            );
            common::write(&dir, [("tracker.py", script), ("plugin.toml", &toml)]);
            let p = plugins::install(&sb.state, &dir, &Scope::Global).unwrap();
            plugins::accept(&sb.state, &p).unwrap();
            plugins::set_on(&sb.state, &p, true).unwrap();
        });
        me.goes_to("More");
        me.goes_to("Issues");
        me.sees("Fix leak");
        me.press("In Progress");
        me.press("Review");
        me.comes_to("moved to In Review", |l| l.buttons("In Review") == 1);
        me.key("secondary-n");
        me.press("gitlab");
        me.key("secondary-n");
        me.types(
            r#"Ship it
fake: act {"action": "tracker", "args": {"op": "transition", "key": "ENG-1", "to": "Ship"}}; say Shipped"#,
        );
        me.key("enter");
        me.sees("Move ENG-1 from In Review to Ship");
        me.press("Update");
        me.sees("Shipped");
        me.goes_to("Issues");
        me.comes_to("status is Ship", |l| l.buttons("Ship") == 1);
        assert!(
            !tracker
                .requests()
                .iter()
                .any(|r| r.path.ends_with("/avatar/alice.png")),
            "plugin issue must not fetch avatars through Jira"
        );
    }
);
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
