//! Home: new work, what waits for the person, and what goes on.

use std::fs;

use detached_core::adapters::{BLOCK, CODEX, Config, PROVIDERS};
use detached_core::sessions;
use detached_core::sessions::tasks::{self, Edit, Goes, State};
use detached_core::store::{Kind, RepoStore, Scope};
use detached_forge_fake::Status;
use serde_json::json;

use crate::common;
use crate::common::mission::topic;
use crate::hand::{Person, Place, everywhere, no_free_thread};
use crate::work::{begins_over, begins_to};

everywhere!(work_begins_on_a_branch_of_ones_own_choice, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = common::pushed(sb, "api");
        common::pushed(sb, "web");
        sb.git(&api, &["switch", "-qc", "develop"]);
        sb.commit(&api, "late.txt", "late", "Late");
        sb.git(&api, &["switch", "-q", "main"]);
    });
    me.sees("Choose a repository first");
    me.press("api");
    me.press("web");
    me.key("secondary-n");
    me.types("Faster search\nfake: say Found it");
    me.press("New branch from main");
    me.press_by("api", "main");
    me.types("nowhere");
    me.press("Use “nowhere”");
    me.sees("There is no nowhere here");
    me.press("nowhere");
    me.types("develop");
    me.press_line("develop");
    me.sees_no("There is no nowhere here");
    me.press("Close");
    me.press("New branch from develop and main");
    me.key("secondary-a");
    me.types("two words");
    me.sees("Git takes no spaces");
    me.press("Close");
    me.cannot_as("Start", "Git takes no spaces");
    me.press("two words");
    me.finds_written("two words");
    me.key("secondary-a");
    me.types("fix/search");
    me.press("Done");
    me.sees("fix/search from develop and main");
    me.press("Start");
    me.comes_to("the agent works", |look| look.answers("Found it"));
    assert!(me.tree("fix/search").join("late.txt").exists());
    me.goes_to("Home");
    me.sees("New branch");
    me.cannot("Start");
    me.restarts();
    me.goes_to("Home");
    me.sees("New branch");
    me.goes_to("Faster search");
    me.sees("Found it");
});

everywhere!(the_agent_names_the_mission_and_its_branch, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = common::pushed(sb, "api");
        common::pushed(sb, "web");
        sb.git(&api, &["branch", "feature/faster-search"]);
    });
    me.press("api");
    me.press("web");
    me.key("secondary-n");
    let act = json!({"name": "Быстрый поиск", "branch": "faster search"});
    let act = json!({"action": "name", "args": act});
    me.types(&format!(
        "хочу чтобы ты поработал\nfake: wait gate; act {act}; say Named"
    ));
    me.sees("New branch from main");
    me.press("Start");
    me.sees("feature/mission-");
    fs::write(me.sb.path("claude/gate"), "").unwrap();
    me.hears("Named");
    me.sees("feature/faster-search-2");
    me.sees_no("feature/mission-");
    me.sees("Быстрый поиск");
    me.comes_to_rest();
    me.restarts();
    me.goes_to("Быстрый поиск");
    me.sees("feature/faster-search-2");
    me.sees_no("feature/mission-");
    me.says("And now\nfake: say Here");
    me.hears("Here");
});

everywhere!(a_mission_that_cannot_be_prepared_says_why, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        fs::write(sb.path("repos/api/.git/worktrees"), "").unwrap();
    });
    me.key("secondary-n");
    me.types("Look around\nfake: say Looked");
    me.key("enter");
    me.sees("Could not prepare api: ");
    me.sees("You: Look around");
    fs::remove_file(me.sb.path("repos/api/.git/worktrees")).unwrap();
    me.press("Try again");
    me.comes_to("the agent works", |look| look.answers("Looked"));
});

everywhere!(
    what_agents_of_two_missions_ask_is_answered_on_home,
    |place| {
        let words = "Look around\nfake: question multi; say Looked";
        let me = &mut begins_over(place, words, "{}", |sb, _| common::step_by_step(sb));
        me.sees("Which one?");
        me.key("secondary-n");
        me.types("Clean up\nfake: ask Bash {\"command\": \"git push origin main\", \"description\": \"Share it\"}; say Cleaned");
        me.key("enter");
        me.sees("git push origin main");
        me.goes_to("Home");
        me.sees("2 missions need you");
        me.key("secondary-o");
        me.sees("2 wait for you");
        me.key("escape");
        me.cannot("Send answer");
        me.press("Left");
        me.press("In my own words");
        me.types("Somewhere");
        me.press("Send answer");
        me.sees("1 mission needs you");
        me.sees("Others build on this branch");
        me.key("secondary-j");
        me.sees("git push origin main");
        me.sees_no("1 mission needs you");
        me.goes_to("Home");
        me.press("Allow once");
        me.sees("Nothing needs you");
        me.goes_to("Clean up");
        me.comes_to("the agent goes on", |look| look.answers("Cleaned"));
        me.goes_to("Look around");
        me.sees("Left, Somewhere");
    }
);

everywhere!(an_agent_that_died_is_started_again_from_home, |place| {
    // Left alone it would start again by itself.
    let words = "Look around\nfake: die";
    let me = &mut begins_over(place, words, "{}", |sb, _| common::step_by_step(sb));
    me.sees("The agent stopped unexpectedly");
    me.goes_to("Home");
    me.sees("1 mission needs you");
    me.press("Restart");
    me.sees("Nothing needs you");
    me.goes_to("Look around");
    me.types("Again\nfake: say Looked twice");
    me.key("enter");
    me.comes_to("the agent works", |look| look.answers("Looked twice"));
});

everywhere!(
    an_answer_that_failed_waits_on_home_with_its_reason,
    |place| {
        let words = "Look around\nfake: say Hi; fail out of credit";
        let me = &mut begins_to(place, words, "{}");
        me.sees("out of credit");
        me.goes_to("Home");
        me.sees("1 mission needs you");
        me.sees("The agent could not answer");
        me.sees("out of credit");
        me.sees_no("Restart");
        me.press("Open");
        me.press("Try again");
        me.sees("Hi");
    }
);

everywhere!(
    finished_work_goes_into_two_main_branches_from_home,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let topic = topic(sb, &["api", "web", "ui"]);
            for repo in &topic.repos {
                Goes::Main
                    .set(&sb.state, repo.display().to_string())
                    .unwrap();
            }
            sb.git(&topic.repos[1], &["merge", "-q", "--ff-only", "retry"]);
            sb.git(&topic.repos[1], &["push", "-q", "origin", "main"]);
            of = Some(topic);
        });
        let repos = of.unwrap().repos;
        me.sees("api, ui, web · can be merged");
        me.writes("ui", "src/retry.rs", "mine");
        me.sees("main has changes that are not committed");
        me.sb.git(&repos[2], &["checkout", "-q", "."]);
        me.sees_no("main has changes that are not committed");
        // What another mission has merged there.
        me.sb
            .commit(&repos[2], "other.txt", "other", "Another mission");
        me.sees("main, 1 to push");
        me.comes_to_rest();
        me.press("Merge");
        me.sees("Merge into the main branch of api, ui?");
        me.press("Not now");
        me.sees_no("Merge into the main branch");
        me.press("Merge");
        me.sees("Merge into the main branch of api, ui?");
        me.press("Merge");
        me.sees("Merged retry into main");
        me.sees_no("Ready to ship");
        let log = |at: usize| me.sb.git(&repos[at], &["log", "--format=%s", "main"]);
        assert_eq!(log(0), "Back off twice as long\nRetry with a delay");
        let on_top = "Back off twice as long\nAnother mission\nRetry with a delay";
        assert_eq!(log(2), on_top);
    }
);

everywhere!(
    repositories_that_have_something_to_do_stand_first,
    |place| {
        let me = &mut Person::at(place, |sb| {
            common::behind(sb, "api");
            common::behind(sb, "web");
            common::pushed(sb, "docs");
            fs::write(common::pushed(sb, "ui").join("new.txt"), "one\n").unwrap();
        });
        me.sees("1 up to date");
        me.press("Pull all 2");
        me.sees("3 up to date");
        me.sees_no("Pull all");
        me.press("main, 1 file not committed");
        me.sees("new.txt");
        me.goes_to("Home");
        me.press("Commit");
        me.sees("You: Commit the work that is not committed yet in ui.");
        me.goes_to("Home");
        me.press("Changes");
        me.sees("new.txt");
        me.sees("All repositories");
        me.goes_to("Home");
        me.press("Terminal");
        me.types(&crate::terminals::says_42("answer"));
        me.key("enter");
        me.sees("answer-42");
    }
);

everywhere!(tasks_that_wait_are_answered_from_home, |place| {
    let words = r#"Mend it
fake: wait gate; act {"action": "track", "args": {"items": [{"title": "Choose a color", "why": "The page is blue, the button is red", "state": "waiting", "brief": "fake: report-step Took it"}, {"title": "Choose a name", "why": "Two of the names are taken", "state": "waiting", "brief": "fake: report-step Took it"}]}}; say Tracked"#;
    let me = &mut begins_over(place, words, "{}", common::mark_trusted);
    me.sees("Thinking");
    common::start_alerts(&mut me.cx, false);
    me.cx.deactivate_window();
    fs::write(me.sb.path("claude/gate"), "").unwrap();
    me.comes_to("the agent works", |look| look.answers("Tracked"));
    common::wait_until(&mut me.cx, |cx| !cx.shown_system_notifications().is_empty());
    let told = me.cx.shown_system_notifications();
    assert!(told[0].body.contains("in Detached."), "{told:?}");
    me.goes_to("Home");
    me.sees("1 mission needs you");
    me.sees("The page is blue, the button is red");
    me.press_by("Changes", "Answer");
    me.sees("Waits for you");
    me.types("Call it Later");
    me.key("enter");
    me.sees("1 of 2");
    me.goes_to("Home");
    me.sees_no("Choose a name");
    me.press("Answer");
    me.types("Blue");
    me.key("enter");
    me.sees("2 of 2");
    me.sees("Call it Later");
    me.goes_to("Home");
    me.sees("Nothing needs you");
});

everywhere!(
    a_task_of_a_workspace_not_opened_yet_waits_on_home,
    |place| {
        let me = &mut Person::at(place, |sb| {
            common::pushed(sb, "api");
            let ws = sb.state.save_workspace("Another".into(), None).unwrap();
            let set = sessions::new_mission(&sb.state, Some(&ws)).unwrap().1;
            let mut waits = Edit::add("Choose a color".into(), State::Waiting);
            waits.items[0].why = Some("Red or blue".into());
            tasks::edit(&sb.state, &ws, &set.id, &waits).unwrap();
        });
        common::start_alerts(&mut me.cx, false);
        me.sees("1 mission needs you");
        me.press("Answer");
        me.press_field("A task");
        me.types("Red");
        me.key("enter");
        me.sees_no("Waits for you");
        me.goes_to("Home");
        me.sees("Nothing needs you");
    }
);

#[test]
fn what_ended_while_one_was_away_is_told_until_it_is_read() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        let left = detached_core::os::now() - 3600;
        let left = format!(r#"{{"today.left": {left}}}"#);
        fs::write(sb.state.config_dir.join("ui.json"), left).unwrap();
    });
    for errand in ["Mend the first thing", "Try another one"] {
        me.press("New");
        me.key("secondary-n");
        me.types(&format!("{errand}\nfake: wait gate; say Done with it"));
        me.key("enter");
        me.sees("Thinking");
    }
    me.goes_to("Home");
    me.sees("Working now");
    me.key("secondary-o");
    me.sees("2 at work");
    me.key("escape");
    fs::write(me.sb.path("claude/gate"), "").unwrap();
    me.sees("While you were away");
    me.sees_no("Working now");
    me.press_by("Mark as read", "Mend the first thing");
    me.sees("You: Mend the first thing");
    me.goes_to("Home");
    me.comes_to("only the other is news", |look| {
        look.called("Try another one").len() == 2 && look.called("Mend the first thing").len() == 1
    });
    me.press("Mark as read");
    me.sees_no("While you were away");
}

everywhere!(a_new_check_is_looked_at_from_home, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api", "web"]);
        for repo in &topic.repos {
            Goes::Main
                .set(&sb.state, repo.display().to_string())
                .unwrap();
        }
        sb.git(&topic.repos[0], &["merge", "-q", "--ff-only", "retry"]);
        sb.git(&topic.repos[0], &["push", "-q", "origin", "main"]);
        common::mark_trusted(sb, &topic.repos[1]);
        let store = RepoStore::open(&sb.state, &topic.repos[1]).unwrap();
        store
            .set_default(&sb.state, Kind::Processes, Scope::Shared)
            .unwrap();
        let check = [(".detached/processes/check.toml", r#"command = "true""#)];
        common::write(&topic.trees[1], check);
        sb.git(&topic.trees[1], &["add", "-f", ".detached"]);
        sb.git(&topic.trees[1], &["commit", "-qm", "A check"]);
        of = Some(topic);
    });
    me.sees("api, web · Its check is new: look at it first");
    me.press("Look at the check");
    me.sees("Agents get it once you accept this version");
    me.press_by("Read again", "Look");
    me.press("Accept this version");
    me.sees_no("Agents get it once you accept this version");
    me.press("Close");
    me.sees("api, web · Run the repository check");
    me.sees_no("Look at the check");
    me.press("api, web · Run the repository check");
    me.shows_the_panel();
    me.press("Run all");
    me.sees("passed");
    me.sb.commit(
        &of.unwrap().repos[1],
        "other.txt",
        "other",
        "Another mission",
    );
    me.goes_to("Home");
    me.sees("main, 1 to push");
    me.press("Merge");
    me.sees("retry is on top of main now. Run its check again, then merge it");
    me.sees("api, web · Run the repository check");
});

everywhere!(finished_work_in_a_request_says_how_it_stands, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let mut topic = topic(sb, &["api"]);
        topic.open_mr(sb, 0, 142, &[("lint", Status::Failed)]);
        of = Some(topic);
    });
    let mut topic = of.unwrap();
    // Long enough for what was read of the server to be old.
    let looks_again = |me: &mut Person| {
        me.goes_to("History");
        me.waits(21);
        me.goes_to("Home");
    };
    me.sees("retry · 1 repo · clean");
    looks_again(me);
    me.sees("retry · 1 repo · clean");
    topic.open_mr(&me.sb, 0, 142, &[("lint", Status::Running)]);
    looks_again(me);
    me.sees("Working now");
    me.sees_no("Ready to ship");
    topic.open_mr(&me.sb, 0, 142, &[("lint", Status::Success)]);
    looks_again(me);
    me.sees("api · Checks passed, ready to merge");
    me.press("Merge");
    me.sees("Pipeline passed");
    me.sees("Merge…");
});

everywhere!(
    a_mission_starts_with_the_model_and_the_effort_one_picks,
    |place| {
        let model = |(family, version): (&str, &str)| {
            let id = format!("claude-{family}-{}", version.replace('.', "-"));
            json!({"value": id, "resolvedModel": id, "displayName": format!("{family} {version}"),
            "supportedEffortLevels": ["low", "high"], "supportsAutoMode": true})
        };
        let families = ["opus", "sonnet", "haiku"].into_iter();
        let models = families.flat_map(|f| ["4.3", "4.2", "4.1"].map(|version| (f, version)));
        let models: Vec<_> = models.map(model).collect();
        let agent = json!({"models": models}).to_string();
        let me = &mut begins_to(place, "Look around\nfake: say Looked", &agent);
        me.comes_to("the agent works", |look| look.answers("Looked"));
        me.key("secondary-n");
        me.press("Default model");
        me.press("Older models");
        me.press("opus 4.1");
        me.press("Effort");
        me.press("Low");
        me.types("Try it\nfake: say Tried");
        me.key("enter");
        me.comes_to("the agent works", |look| look.answers("Tried"));
        me.restarts();
        me.goes_to("Try it");
        me.sees("opus 4.1");
        me.sees("Low");
        me.key("secondary-n");
    }
);

#[test]
fn an_app_begun_anew_asks_for_a_repository_and_an_agent() {
    let me = &mut Person::at(Place::Here, |sb| {
        let nowhere = PROVIDERS.map(|p| (p.id.into(), "/nowhere/agent".into()));
        let mut config = Config {
            cli: nowhere.into(),
            ..Config::default()
        };
        let codex = detached_core::testutil::codex::fake();
        config
            .cli
            .insert(CODEX.id.into(), codex.display().to_string());
        sb.state.set_block(BLOCK, config).unwrap();
    });
    me.press("Add a repository");
    me.press("Choose…");
    let api = common::repo(&me.sb, "api");
    me.cx.simulate_path_prompt_response(|_| Some(vec![api]));
    me.press("Add 1");
    me.goes_to("Home");
    me.sees_no("Add a repository");
    me.key("secondary-n");
    me.types("Fix the readme");
    me.finds_written("Fix the readme");
    me.cannot("Start");
    me.sees("It starts once an agent is set up");
    me.press("Turn on Codex");
    me.sees("Default model");
    me.finds_written("Fix the readme");
    me.comes_to("it can start", |look| {
        look.called("Start")[0].disabled() != Some(true)
    });
}

everywhere!(
    a_repository_without_commits_says_so_before_the_start,
    |place| {
        let me = &mut Person::at(place, |sb| {
            let api = common::repo(sb, "api");
            sb.git(&api, &["switch", "-q", "--orphan", "empty"]);
        });
        me.key("secondary-n");
        me.types("say hi");
        me.sees("api has no commits to start from yet");
        me.cannot_as("Start", "no commits to start from");
    }
);

everywhere!(
    a_fixed_merge_conflict_clears_from_home_and_merge_spins_cleanly,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let topic = topic(sb, &["api"]);
            Goes::Main
                .set(&sb.state, topic.repos[0].display().to_string())
                .unwrap();
            sb.commit(&topic.repos[0], "src/retry.rs", "other\n", "Conflict");
            of = Some(topic);
        });
        let topic = of.unwrap();
        me.sees("api · can be merged");
        let lock = match place {
            Place::OtherMachine => {
                let mut lock = None;
                me.over_there(|me| {
                    lock = Some(me.cx.read(|cx| kernel::core(cx).locks.get(&topic.repos[0])));
                });
                lock.unwrap()
            }
            _ => me.cx.read(|cx| kernel::core(cx).locks.get(&topic.repos[0])),
        };
        let held = lock.lock().unwrap();
        me.press("Merge");
        me.cannot_as("Merge", "Busy");
        drop(held);
        me.sees("Rebase conflict in src/retry.rs");
        if place != Place::OtherMachine {
            me.press("Dismiss");
        }
        me.sees("Rebase conflict in src/retry.rs");
        me.sb
            .git(&topic.trees[0], &["reset", "--hard", "-q", "main"]);
        me.sb
            .commit(&topic.trees[0], "src/retry.rs", "resolved\n", "Resolved");
        me.sees("api · can be merged");
        me.sees_no("Rebase conflict");
        me.press("Merge");
        me.sees("Merged retry into main");
    }
);

everywhere!(a_mission_begun_offline_says_what_it_started_from, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = common::pushed(sb, "api");
        let gone = sb.path("gone.git").display().to_string();
        sb.git(&api, &["remote", "set-url", "origin", &gone]);
    });
    me.key("secondary-n");
    me.types("Look around\nfake: say Looked");
    me.key("enter");
    me.hears("Looked");
    me.sees("api: could not fetch, started from main as of ");
});

everywhere!(
    base_picker_lists_local_branches_beside_remote_and_keeps_manual_pick,
    |place| {
        let me = &mut Person::at(place, |sb| {
            let api = common::pushed(sb, "api");
            sb.git(&api, &["tag", "v1"]);
            sb.git(&api, &["switch", "-qc", "develop"]);
            sb.git(&api, &["push", "-q", "origin", "develop"]);
            sb.commit(&api, "local.txt", "unpushed\n", "Local only");
            sb.git(&api, &["switch", "-q", "main"]);
        });
        me.key("secondary-n");
        me.types("Use local base\nfake: say Started");
        me.press("New branch from main");
        me.types("fix/local");
        me.press_by("api", "main");
        me.types("v1");
        me.press("Use “v1”");
        me.press("v1");
        me.comes_to(
            "manual base and both local and remote branches are listed",
            |look| {
                let has = |name: &str| {
                    look.things.iter().any(|e| {
                        e.visible()
                            && e.role() == Some(gpui_kit::Role::ListBoxOption)
                            && (e.label() == Some(name) || look.words(e) == name)
                    })
                };
                has("v1") && has("develop") && has("origin/develop")
            },
        );
        me.press_line("develop");
        me.press("Done");
        me.sees("fix/local from develop");
        me.press("Start");
        me.hears("Started");
        assert!(me.tree("fix/local").join("local.txt").exists());
    }
);

everywhere!(half_a_task_waits_with_its_repositories, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        common::pushed(sb, "web");
    });
    me.press("web");
    me.key("secondary-n");
    me.types("Look around\nfake: say Looked");
    me.finds_written("Look around");
    me.restarts();
    me.goes_to("Home");
    me.finds_written("Look around");
    me.sees("New branch from main");
    me.press("Start");
    me.comes_to("the agent works", |look| look.answers("Looked"));
    me.goes_to("Home");
    me.sees("Choose a repository first");
});

#[test]
fn half_a_task_goes_along_to_another_machine() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    common::pushed(me.own.as_ref().unwrap(), "web");
    me.press_field("Message");
    me.types("Half a task");
    me.finds_written("Half a task");
    me.press_by("New branch from main", "Home");
    me.press_item(common::HERE);
    me.finds_written("Half a task");
    me.restarts();
    me.finds_written("Half a task");
}

#[test]
fn next_waiting_goes_on_after_the_shown_ask_is_answered() {
    let ask = |n: usize| {
        format!("Mission {n}\nfake: ask Bash {{\"command\": \"echo {n}\"}}; say Done {n}")
    };
    let me = &mut begins_over(Place::Here, &ask(1), "{}", |sb, _| common::step_by_step(sb));
    me.sees("echo 1");
    for n in [2, 3] {
        me.key("secondary-n");
        me.types(&ask(n));
        me.key("enter");
        me.sees(&format!("echo {n}"));
    }
    me.goes_to("Home");
    me.sees("3 missions need you");
    let goes_on = |me: &mut Person, seen: &[usize]| {
        me.key("secondary-j");
        me.until("no other ask is shown", |look| {
            let shown = |n: &usize| look.times(&format!("echo {n}")) > 0;
            let mut shown = (1..=3).filter(shown);
            let one = shown.next().filter(|n| !seen.contains(n))?;
            shown.next().is_none().then_some(one)
        })
    };
    let first = goes_on(me, &[]);
    let second = goes_on(me, &[first]);
    me.press("Allow once");
    me.hears(&format!("Done {second}"));
    goes_on(me, &[first, second]);
}

everywhere!(enter_closes_the_sheet_of_a_branch_that_can_be, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    me.press("New branch from main");
    me.types("two words");
    me.sees("Git takes no spaces");
    me.key("enter");
    me.stands_still();
    me.sees("Branch of the new mission");
    me.key("secondary-a");
    me.types("fix/search");
    me.sees_no("Git takes no spaces");
    me.key("enter");
    me.sees_no("Branch of the new mission");
    me.sees("fix/search from main");
});

everywhere!(
    a_mission_with_an_unreadable_repository_is_not_ready,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let topic = topic(sb, &["api", "web"]);
            let at = ["rev-parse", "--path-format=absolute", "--git-path", "index"];
            let index = sb.git(&topic.trees[1], &at);
            let whole = fs::read(&index).unwrap();
            fs::write(&index, "no index").unwrap();
            of = Some((topic, index, whole));
        });
        let (_topic, index, whole) = of.unwrap();
        me.sees("1/2 checked · Unavailable");
        assert_eq!(me.stands_still().times("Ready to ship"), 0);
        fs::write(index, whole).unwrap();
        me.sees("Ready to ship");
    }
);

#[test]
fn what_is_typed_before_the_work_is_read_outlives_the_app() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    let next = me.closes();
    let mut busy = None;
    me.opens_and(next, |cx| busy = Some(no_free_thread(cx)));
    me.key("secondary-n");
    me.types("Half a task");
    drop(busy);
    me.restarts();
    me.finds_written("Half a task");
    me.restarts();
    me.finds_written("Half a task");
}

#[test]
fn work_that_waits_for_the_agents_is_given_back() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    let next = me.closes();
    let mut busy = None;
    me.opens_and(next, |cx| busy = Some(no_free_thread(cx)));
    me.key("secondary-n");
    me.types("Refund\nfake: say Refunds wait");
    me.press("Start");
    me.press("Starting");
    me.types(", then stop");
    me.finds_written("Refunds wait, then stop");
    me.press("Start");
    drop(busy);
    me.hears("Refunds wait, then stop");
}

everywhere!(home_tells_how_long_a_turn_goes_on, |place| {
    let words = "Mend it\nfake: say Working; wait gate";
    let me = &mut begins_to(place, words, "{}");
    me.hears("Working");
    me.goes_to("Home");
    me.sees("Working now");
    let edge = me.line("menu.edge").at.left();
    me.comes_to("its time is not told", |look| {
        let rows = look.called("Mend it").into_iter();
        let mut on_home = rows.filter(|e| e.bounds().left() > edge);
        on_home.any(|e| {
            let words = look.words(e);
            let mut last = words.split_whitespace().filter_map(|w| w.strip_suffix('s'));
            last.any(|n| n.parse::<u32>().is_ok())
        })
    });
});

everywhere!(
    a_branch_without_a_repository_says_when_it_is_used,
    |place| {
        let me = &mut Person::at(place, |sb| {
            common::pushed(sb, "api");
            common::pushed(sb, "web");
        });
        me.sees("Choose a repository first");
        assert_eq!(
            me.stands_still()
                .times("The branch is used when a repository is picked"),
            0
        );
        me.press("api");
        me.press("New branch from main");
        me.types("fix/search");
        me.press("Done");
        me.sees("fix/search from main");
        me.press("api");
        me.sees("Choose a repository first");
        let look = me.stands_still();
        assert!(look.times("fix/search") > 0, "{}", look.describe());
        assert!(
            look.times("The branch is used when a repository is picked") > 0,
            "{}",
            look.describe()
        );
        me.press("web");
        me.sees("fix/search from main");
        assert_eq!(
            me.stands_still()
                .times("The branch is used when a repository is picked"),
            0
        );
    }
);

everywhere!(work_does_not_begin_on_a_branch_git_refuses, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    me.sees("New branch from main");
    // Where the work is, nobody looks at the branch yet.
    let mut busy = None;
    let mut holds = |me: &mut Person| busy = Some(me.has_no_free_thread());
    match place {
        Place::OtherMachine => me.over_there(holds),
        _ => holds(me),
    }
    me.press("New branch from main");
    me.types("two words");
    me.press("Done");
    me.key("secondary-n");
    me.types("Look around");
    me.press("Start");
    drop(busy);
    me.cannot_as("Start", "Git takes no spaces");
    me.sees_no("You: Look around");
    me.finds_written("Look around");
});

everywhere!(usual_work_starts_at_once_on_a_slow_machine, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        common::pushed(sb, "web");
    });
    me.key("secondary-n");
    me.sees("New branch");
    let mut busy = None;
    let mut holds = |me: &mut Person| busy = Some(me.has_no_free_thread());
    match place {
        Place::OtherMachine => me.over_there(holds),
        _ => holds(me),
    }
    me.press("api");
    me.types("Look around\nfake: say Looked");
    me.key("enter");
    // One that only waits can be pressed to take the words back.
    me.cannot("Starting");
    drop(busy);
    me.hears("Looked");
});

#[test]
fn work_whose_answer_was_lost_begins_once() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    me.sees("New branch from main");
    me.key("secondary-n");
    me.types("Look around\nfake: say Looked");
    me.answers_are_lost(true);
    me.press("Start");
    me.sees("The host did not confirm the outcome");
    me.answers_are_lost(false);
    me.press("Start");
    me.hears("Looked");
    me.comes_to_rest();
    let missions = me.sb.git(&me.sb.path("repos/api"), &["worktree", "list"]);
    assert_eq!(missions.lines().count(), 2, "{missions}");
}

everywhere!(
    an_unpushed_branch_is_not_folded_into_up_to_date_while_a_local_only_repo_is,
    |place| {
        let me = &mut Person::at(place, |sb| {
            let api = common::pushed(sb, "api");
            sb.git(&api, &["switch", "-qc", "feat"]);
            sb.commit(&api, "local.txt", "hi\n", "Unpushed");
            let local = common::repo(sb, "local");
            sb.commit(&local, "note.txt", "only here\n", "Local only");
            common::pushed(sb, "docs");
        });
        me.sees("feat, not pushed");
        me.sees("2 up to date");
        me.comes_to("Push button shown for unpushed branch", |look| {
            look.buttons("Push") == 1
        });
    }
);

everywhere!(
    commit_from_home_targets_that_repository_not_another_repo_s_chat,
    |place| {
        let me = &mut Person::at(place, |sb| {
            common::pushed(sb, "api");
            let web = common::pushed(sb, "web");
            fs::write(web.join("new.txt"), "one\n").unwrap();
        });
        let api = me.cx.read(|cx| {
            kernel::workspace::Workspace::get(cx)
                .repos()
                .iter()
                .find(|r| r.name == "api")
                .unwrap()
                .path
                .clone()
        });
        me.cx.update(|_, cx| detached_app::chat::new_chat(api, cx));
        me.sees("What should we work on");
        me.press_field("Message");
        me.says("Api question\nfake: say Api answer");
        me.hears("Api answer");

        me.goes_to("Home");
        me.press("Commit");
        me.sees("You: Commit the work that is not committed yet in web.");
        // the menu shows each chat's last answer too
        me.press("Hide the menu");
        assert_eq!(me.stands_still().times("Api answer"), 0);
        me.press("Show the menu");
        me.goes_to("Api question");
        me.press("Hide the menu");
        me.hears("Api answer");
        assert_eq!(
            me.stands_still()
                .times("Commit the work that is not committed yet in web."),
            0
        );
        me.press("Show the menu");

        me.goes_to("Home");
        me.press("New chat");
        me.sees("What should we work on");
        me.press_field("Message");
        me.says("All repos note\nfake: say All repos ready");
        me.hears("All repos ready");
        me.goes_to("Home");
        me.press("Commit");
        me.press("Hide the menu");
        me.sees("All repos ready");
        me.sees("You: Commit the work that is not committed yet in web.");
    }
);

everywhere!(
    out_of_extra_usage_shows_its_reason_on_home_instead_of_an_earlier_error,
    |place| {
        let words = "Look around\nfake: fail earlier error";
        let me = &mut begins_to(place, words, "{}");
        me.sees("earlier error");
        me.says("Try again\nfake: out-of-usage");
        me.sees("Claude Agent is out of extra usage");
        me.goes_to("Home");
        me.sees("1 mission needs you");
        me.sees("The agent could not answer");
        me.sees("out of extra usage");
        assert_eq!(me.stands_still().times("earlier error"), 0);
    }
);

everywhere!(
    a_mission_with_a_failed_check_stays_not_ready_while_rechecking_or_away,
    |place| {
        let mut hold = std::path::PathBuf::new();
        let mut started = std::path::PathBuf::new();
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let topic = topic(sb, &["api"]);
            Goes::Main
                .set(&sb.state, topic.repos[0].display().to_string())
                .unwrap();
            common::mark_trusted(sb, &topic.repos[0]);
            hold = sb.path("hold");
            started = sb.path("started");
            let command = if cfg!(windows) {
                format!(
                    "if exist \"{}\" (echo 1>\"{}\" & ping -n 60 127.0.0.1 >NUL) else (exit 1)",
                    hold.display(),
                    started.display()
                )
            } else {
                format!(
                    "if [ -f '{}' ]; then : > '{}' && sleep 60; else exit 1; fi",
                    hold.display(),
                    started.display()
                )
            };
            let def = detached_core::processes::Definition {
                name: detached_core::processes::gate::NAME.into(),
                command,
                agents: detached_core::processes::Agents::Start,
                ..Default::default()
            };
            detached_core::processes::save(&sb.state, &topic.repos[0], &def).unwrap();
            of = Some(topic);
        });
        let _topic = of;
        me.press("Retry payments");
        me.shows_the_panel();
        me.press("Run all");
        me.sees("1 failed");

        me.goes_to("History");
        me.sees("Ready 0");
        assert_eq!(me.stands_still().times("Ready for review"), 0);

        me.goes_to("Retry payments");
        fs::write(&hold, "").unwrap();
        me.points_at("Repository's check");
        me.press("Run it");
        let running = started.clone();
        me.comes_to("the check did not start", |_| running.exists());

        me.goes_to("Home");
        let look = me.stands_still();
        assert_eq!(look.times("Ready to ship"), 0, "{}", look.describe());
        me.sees("Ready 0");

        me.goes_to("Retry payments");
        me.press_by("Run check api", "Stop");
        me.sees_no("Run check api");
    }
);

everywhere!(
    waiting_task_on_all_repositories_appears_in_menu_and_matches_home,
    |place| {
        let mut file = std::path::PathBuf::new();
        let me = &mut Person::at(place, |sb| {
            common::pushed(sb, "api");
            let ws = common::mission::workspace(sb);
            file = sb
                .state
                .data_dir
                .join("workspaces")
                .join(&ws)
                .join("sessions")
                .join(sessions::MAIN)
                .join("tasks.json");
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            let saved = json!({
                "next": 1,
                "tasks": [{
                    "id": 1,
                    "title": "Pick a target",
                    "state": "waiting",
                    "why": "Staging or production",
                }],
            });
            fs::write(&file, saved.to_string()).unwrap();
        });
        me.sees("1 mission needs you");
        me.sees("Staging or production");
        me.goes_to("History");
        me.sees("Needs you 1");
        me.sees("All repositories");
        me.sees("1 task waits for you");
        me.key("secondary-o");
        me.sees("1 waits for you");
        me.key("escape");
        me.press("Needs you 1");
        me.sees("All repositories");
        me.press("Needs you 1");
        me.goes_to("Home");

        fs::remove_file(&file).unwrap();
        me.cx.update(|_, cx| {
            let scope = kernel::workspace::Workspace::get(cx).scope().clone();
            kernel::workset::tasks::get(cx, scope).update(cx, |r, cx| r.refresh(cx));
        });
        me.sees("Nothing needs you");
        let look = me.stands_still();
        assert_eq!(look.times("All repositories"), 0, "{}", look.describe());
        assert_eq!(look.times("Needs you 1"), 0, "{}", look.describe());
    }
);

everywhere!(
    home_shows_loading_repos_and_offers_no_actions_for_read_only_ones,
    |place| {
        let me = &mut Person::at(place, |sb| {
            common::pushed(sb, "api");
            let docs = common::pushed(sb, "docs");
            fs::write(docs.join("README.md"), "dirty\n").unwrap();
            common::behind(sb, "guide");
            let guide = sb.path("repos/guide");
            let ws = common::mission::workspace(sb);
            for path in [&docs, &guide] {
                detached_core::api::set_repo_read_only(
                    &sb.state,
                    ws.clone(),
                    path.display().to_string(),
                    true,
                )
                .unwrap();
            }
        });
        me.sees("1 up to date");
        me.sees("1 file not committed");
        me.sees("1 to pull");
        let look = me.stands_still();
        for action in ["Commit", "Push", "Pull"] {
            assert_eq!(
                look.buttons(action),
                0,
                "read-only repo offered {action}{}",
                look.describe()
            );
        }

        let api = me.cx.read(|cx| {
            kernel::workspace::Workspace::get(cx)
                .repos()
                .iter()
                .find(|r| r.name == "api")
                .unwrap()
                .path
                .clone()
        });
        me.cx.update(|_, cx| {
            kernel::repo::Repo::update(cx, &api, |r, cx| {
                r.status = None;
                cx.notify();
            });
            kernel::workspace::Workspace::global(cx).update(cx, |_, cx| cx.notify());
        });
        me.sees("Reading…");
        let look = me.stands_still();
        assert!(look.says("api"), "loading repo vanished{}", look.describe());
        assert_eq!(look.times("up to date"), 0, "{}", look.describe());
    }
);

#[test]
fn ready_to_ship_reports_preview_errors_instead_of_looking_forever() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        let topic = topic(sb, &["api"]);
        Goes::Main
            .set(&sb.state, topic.repos[0].display().to_string())
            .unwrap();
        of = Some(topic);
    });
    let topic = of.unwrap();
    me.sees("Ready to ship");
    me.sees("api · can be merged");

    let manifest = me
        .sb
        .state
        .data_dir
        .join("workspaces")
        .join(&topic.ws)
        .join("sessions")
        .join(&topic.set.id)
        .join("manifest.json");
    fs::write(&manifest, "{bad").unwrap();
    let repo = me.cx.read(|cx| {
        kernel::workspace::Workspace::get(cx)
            .sessions()
            .iter()
            .find(|s| s.id == topic.set.id)
            .unwrap()
            .members[0]
            .repo
            .clone()
    });
    me.cx
        .update(|_, cx| kernel::invalidate::status(cx, &repo).detach());
    me.sees("api · its branches could not be read");
    me.cannot_as("Merge", "Its branches could not be read");
    assert_eq!(me.stands_still().times("looking at its branches"), 0);
}

everywhere!(the_only_repository_stays_unticked_when_unticked, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    me.sees("New branch from main");
    me.press("api");
    me.sees("Choose a repository first");
    me.cx.update(|_, cx| {
        kernel::workspace::Workspace::global(cx).update(cx, |_, cx| cx.notify());
    });
    me.key("secondary-n");
    me.sees("Choose a repository first");
    assert_eq!(me.stands_still().times("New branch from main"), 0);
    me.types("Look around\nfake: say Looked");
    me.restarts();
    me.goes_to("Home");
    me.finds_written("Look around");
    me.sees("Choose a repository first");
    me.press("Start");
    me.hears("Looked");
    me.comes_to_rest();
    let trees = me.sb.git(&me.sb.path("repos/api"), &["worktree", "list"]);
    assert_eq!(trees.lines().count(), 1, "{trees}");
    me.goes_to("Home");
    me.sees("New branch from main");
});
