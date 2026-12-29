//! What one does with missions from the menu and History.

use std::fs;

use detached_core::git::worktree::RECIPE;
use detached_core::sessions::tasks::State;
use detached_core::store::{Kind, RepoStore};
use detached_core::{api, sessions};
use detached_forge_fake::Status;
use kernel::workspace::Workspace;

use crate::common;
use crate::common::mission::{topic, workspace};
use crate::hand::{Look, Person, Place, everywhere};
use crate::work::{begins_over, begins_to};

everywhere!(
    a_repository_is_taken_out_of_a_mission_by_its_menu,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| of = Some(topic(sb, &["api", "web"])));
        me.press("Retry payments");
        me.sees("2 repositories, 2 files");
        me.menu_of("Retry payments");
        me.press("Take a repository out of the mission");
        me.press("web");
        me.press("Keep the worktree, take it out of the mission");
        me.sees("1 file");
        me.sees_no("web");
    }
);

everywhere!(history_opens_a_mission_of_another_workspace, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = common::pushed(sb, "api");
        let tree = sb.path("theirs").display().to_string();
        sb.git(&api, &["worktree", "add", "-qb", "theirs", &tree]);
        let other = api::save_workspace(&sb.state, "Another".into(), None).unwrap();
        let repos = sb.path("repos").display().to_string();
        api::add_folder(&sb.state, Some(other.clone()), repos).unwrap();
        sessions::adopt(&sb.state, &other, "Their work", &[tree]).unwrap();
    });
    me.goes_to("History");
    me.press("Their work");
    me.sees("api · theirs");
    me.sees("What should we work on in Their work?");
});

everywhere!(finish_names_a_process_that_runs, |place| {
    let words = "Mend it\nfake: write a.txt one; say Mended";
    let me = &mut begins_to(place, words, "{}");
    me.sees("Mended");
    me.goes_to("More");
    me.goes_to("Processes");
    me.press("New process");
    me.types("serve");
    me.key("tab");
    me.types("sleep 600");
    me.press("Save");
    me.goes_to("Mend it");
    me.shows_the_panel();
    me.press_tab("Mission");
    me.key("secondary-6");
    me.press("Start");
    me.sees("Running");
    me.key("escape");
    me.menu_of("Mend it");
    me.press("Finish…");
    me.sees("serve runs");
});

everywhere!(a_task_is_moved_down_by_its_menu, |place| {
    let words = r#"Mend it
fake: act {"action": "track", "args": {"items": [{"title": "Mend the page", "brief": "fake: wait never"}, {"title": "Test the page", "brief": "fake: say Tested", "after": [1]}, {"title": "Tell of it", "brief": "fake: say Told", "after": [1]}]}}; say Tracked"#;
    let me = &mut begins_over(place, words, "{}", common::mark_trusted);
    me.sees("Test the page");
    me.menu_of("Test the page");
    me.press("Move down");
    me.sees_over("Tell of it", "Test the page");
});

everywhere!(worktrees_made_past_the_app_become_a_mission, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = common::pushed(sb, "api");
        for name in ["topic", "other"] {
            let at = sb.path(name).display().to_string();
            sb.git(&api, &["worktree", "add", "-qb", name, &at]);
        }
        fs::write(sb.path("other/draft.txt"), "Mine").unwrap();
    });
    me.press("Repositories");
    me.press_by("Add", "More");
    me.press("Adopt worktrees…");
    me.sees("1 file not committed");
    me.types("Release");
    me.press("api · topic");
    me.press("api · other");
    me.press("Make mission");
    me.sees("draft.txt");
    me.sees("What should we work on in Release?");
    me.menu_of("Release");
    me.press("Rename");
    me.key("secondary-a");
    me.types("Next release");
    me.key("enter");
    me.sees("Next release");
});

everywhere!(a_mission_takes_one_more_repository, |place| {
    let mut of = None;
    let mut ready = std::path::PathBuf::new();
    let me = &mut Person::at(place, |sb| {
        of = Some(topic(sb, &["api"]));
        let web = common::pushed(sb, "web");
        ready = sb.path("ready");
        let recipe = web.join(".detached/recipes");
        fs::create_dir_all(&recipe).unwrap();
        let copy = if cfg!(windows) { "copy" } else { "cp" };
        let install = format!("install = '{copy} \"{}\" made.txt'\n", ready.display());
        fs::write(recipe.join(RECIPE), install).unwrap();
    });
    me.press("Retry payments");
    me.menu_of("Retry payments");
    me.press("Add a repository…");
    me.press("web");
    me.cannot("Add web");
    me.press("Trust…");
    me.press("Look");
    me.press("Accept this version");
    me.sees_no("waits for your yes");
    me.key("escape");
    me.press("Options");
    me.press_field("Another branch here");
    me.types("bad branch");
    me.cannot("Add web");
    me.key("secondary-a");
    me.types("retry-web");
    me.press("Add web");
    me.sees("web: install incomplete");
    me.sees_no("payments is ready.");
    fs::write(&ready, "one").unwrap();
    me.press("Retry install");
    me.sees("made.txt");
    me.sees("2 repositories");
});

#[test]
fn a_base_picked_for_one_mission_is_not_given_to_another() {
    let me = &mut Person::at(Place::Here, |sb| {
        let [api, docs, _web] = ["api", "docs", "web"].map(|name| common::pushed(sb, name));
        let ws = workspace(sb);
        let tree = |repo: &std::path::Path, branch: &str| {
            let path = sb.path(branch).display().to_string();
            sb.git(repo, &["worktree", "add", "-qb", branch, &path]);
            path
        };
        let alpha = [tree(&api, "alpha")];
        sessions::adopt(&sb.state, &ws, "Alpha", &alpha).unwrap();
        let beta = [tree(&api, "beta-api"), tree(&docs, "beta-docs")];
        sessions::adopt(&sb.state, &ws, "Beta", &beta).unwrap();
    });
    // Alpha can take docs and web, Beta only web: the first row of one and none of the other.
    for repo in ["docs", "web"] {
        me.press("Alpha");
        me.menu_of("Alpha");
        me.press("Add a repository…");
        me.press(repo);
        me.press("Options");
        me.press("The main checkout");
        me.cx.update(|w, cx| {
            let sessions = Workspace::get(cx).sessions();
            let beta = sessions.iter().find(|s| s.name == "Beta");
            let beta = beta.unwrap().id.clone();
            Workspace::global(cx).update(cx, |w, cx| w.switch_session(&beta, cx));
            detached_app::actions::dispatch(w, cx, "session.addRepo");
        });
        common::settle(&me.cx);
        me.press_line("origin/main");
        me.press("web");
        me.press("Options");
        me.sees("The main checkout");
        me.sees_no("origin/main");
        me.press("Cancel");
    }
}
everywhere!(
    a_worktree_that_is_being_made_is_not_told_as_a_fault,
    |place| {
        let mut of = None;
        let mut ready = std::path::PathBuf::new();
        let me = &mut Person::at(place, |sb| {
            of = Some(topic(sb, &["api"]));
            let web = common::pushed(sb, "web");
            ready = sb.path("ready");
            let at = ready.display();
            let wait = match cfg!(windows) {
                true => format!("powershell -c \"while (!(Test-Path '{at}')) {{ sleep 1 }}\""),
                false => format!("until [ -e \"{at}\" ]; do sleep 0.1; done"),
            };
            let recipe = format!("install = '''{wait}'''\n").into_bytes();
            let files = [(std::path::PathBuf::new(), recipe)].into();
            let store = RepoStore::open(&sb.state, &web).unwrap();
            store
                .write(&sb.state, Kind::Recipes, RECIPE, &files)
                .unwrap();
        });
        me.press("Retry payments");
        me.shows_the_panel();
        me.menu_of("Retry payments");
        me.press("Add a repository…");
        me.press("web");
        me.press("Add web");
        me.sees("Running ");
        match place {
            Place::OtherMachine => me.over_there(Person::comes_back),
            _ => me.comes_back(),
        }
        me.sees("web: making the worktree");
        me.sees_no("install incomplete");
        fs::write(&ready, "").unwrap();
        me.sees_no("making the worktree");
    }
);

#[cfg(unix)]
everywhere!(
    worktrees_are_added_while_another_workspace_installs,
    |place| {
        let mut of = None;
        let mut held = std::path::PathBuf::new();
        let me = &mut Person::at(place, |sb| {
            of = Some(topic(sb, &["api"]));
            let web = common::pushed(sb, "web");
            held = sb.path("held");
            fs::write(&held, "").unwrap();
            let recipe = web.join(".detached/recipes");
            fs::create_dir_all(&recipe).unwrap();
            let wait = format!("while [ -e {} ]; do sleep 0.05; done", held.display());
            fs::write(recipe.join(RECIPE), format!("install = '{wait}'\n")).unwrap();
            let store = RepoStore::open(&sb.state, &web).unwrap();
            let shared = detached_core::store::Scope::Shared;
            let item = store.item(&sb.state, Kind::Recipes, shared, RECIPE);
            store.accept(&sb.state, &item.unwrap()).unwrap();
            let other = sb.path("other");
            fs::create_dir(&other).unwrap();
            for repo in ["docs", "site"] {
                fs::rename(common::pushed(sb, repo), other.join(repo)).unwrap();
            }
            let id = api::save_workspace(&sb.state, "Family".into(), None).unwrap();
            api::add_folder(&sb.state, Some(id), other.display().to_string()).unwrap();
        });
        me.press("Retry payments");
        me.menu_of("Retry payments");
        me.press("Add a repository…");
        me.press("web");
        me.press("Add web");
        me.sees("Running while");
        me.key("secondary-o");
        me.types("Family");
        me.key("enter");
        me.key("secondary-n");
        me.press_by("New branch", "docs");
        me.goes_into("Message");
        me.types("Write it\nfake: say Written");
        me.key("enter");
        me.hears("Written");
        me.menu_of("Write it");
        me.press("Add a repository…");
        me.sees("Add a repository to");
        fs::remove_file(&held).unwrap();
    }
);

everywhere!(a_mission_put_away_comes_back_as_it_was, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api"]);
        fs::write(topic.trees[0].join("notes.txt"), "As it was").unwrap();
        of = Some(topic);
    });
    me.sizes(1600., 1000.);
    me.press("Retry payments");
    me.press_tab("Files");
    me.press("notes.txt");
    me.finds_written("As it was");
    me.press_field("Message");
    me.types("fake: say It waits longer; wait never");
    me.key("enter");
    me.sees("It waits longer");
    let back = |me: &mut Person| {
        me.sees("It waits longer");
        me.finds_written("As it was");
    };
    me.menu_of("Retry payments");
    me.press("Archive");
    me.sees("Retry payments is in History");
    me.press("Undo");
    back(me);
    me.stands_still();
    me.menu_of("Retry payments");
    me.press("Archive");
    me.sees("Nothing needs you");
    me.sees_no("retry · 1 repo");
    me.key("secondary-k");
    me.types("Retry");
    me.key("enter");
    back(me);
});

everywhere!(every_mission_keeps_its_own_tabs, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let mut topic = topic(sb, &["api"]);
        topic.open_mr(sb, 0, 142, &[]);
        let times: String = (1..200).map(|n| format!("retry {n}\n")).collect();
        fs::write(topic.trees[0].join("times.txt"), times).unwrap();
        let (_, other) = crate::past::mission(sb, "web");
        fs::write(other.join("plan.txt"), "Of the plan\n").unwrap();
        of = Some(topic);
    });
    me.sizes(1600., 1000.);
    let opens = |me: &mut Person, mission: &str, file: &str, text: &str| {
        me.press(mission);
        me.press_tab("Files");
        me.press(file);
        me.finds_written(text);
    };
    opens(me, "Retry payments", "times.txt", "retry 130");
    me.key("secondary-l");
    me.types("130:3");
    me.key("enter");
    opens(me, "web", "plan.txt", "Of the plan");
    me.sees_no("times.txt");
    me.key("secondary-k");
    me.types("!142");
    me.press_line("Retry payments");
    me.finds_written("retry 130");
    me.key("secondary-p");
    me.types("plan.txt");
    me.sees("Nothing found");
    me.key("escape");
    me.key("secondary-shift-f");
    me.types("plan");
    me.sees("No matches");
    me.key("escape");
    me.key("ctrl-tab");
    me.press_line("Mission");
    me.sees("Tasks");
    me.restarts();
    me.goes_to("Retry payments");
    me.press_tab("Files");
    me.press("Edit");
    me.press_tab("times.txt");
    me.types("X");
    me.finds_written("reXtry 130");
    me.press("web");
    me.finds_written("Of the plan");
    me.key("secondary-k");
    me.types("Another plan");
    me.press("New mission “Another plan”");
    me.sees("New branch");
});

everywhere!(a_mission_drops_a_repository_that_is_gone, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api", "web"]);
        topic.add_task(sb, "Back off", State::Done);
        topic.add_task(sb, "Tell the person", State::Later);
        fs::remove_dir_all(&topic.trees[1]).unwrap();
        of = Some(topic);
    });
    me.sees("1 of 2 tasks done");
    me.menu_of("Retry payments");
    me.press("Drop the missing repositories");
    me.sees_no("2 repos");
    me.goes_to("Retry payments");
    me.sees("api · retry");
});

everywhere!(an_agent_gives_its_mission_a_name, |place| {
    let words = "Look around\nfake: act {\"action\": \"name\", \"args\": {\"name\": \"Faster search\"}}; say Named";
    let me = &mut begins_to(place, words, "{}");
    me.comes_to("the agent works", |look| look.answers("Named"));
    me.goes_to("Faster search");
    me.sees_no("Look around, unread");
});

everywhere!(a_check_that_dirties_the_worktree_says_so, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api"]);
        common::mark_trusted(sb, &topic.repos[0]);
        let def = detached_core::processes::Definition {
            name: detached_core::processes::gate::NAME.into(),
            command: "echo dirty>made.txt".into(),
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
    me.sees("changed files in the worktree");
    me.sees("made.txt");
});

everywhere!(
    stopping_a_check_keeps_its_earlier_verdict_without_an_error,
    |place| {
        let mut hold = std::path::PathBuf::new();
        let mut started = std::path::PathBuf::new();
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let topic = topic(sb, &["api"]);
            common::mark_trusted(sb, &topic.repos[0]);
            hold = sb.path("hold");
            started = sb.path("started");
            let command = if cfg!(windows) {
                format!(
                    "if exist \"{}\" (echo 1>\"{}\" & ping -n 60 127.0.0.1 >NUL)",
                    hold.display(),
                    started.display()
                )
            } else {
                format!(
                    "if [ -f '{}' ]; then : > '{}' && sleep 60; fi",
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
        me.sees("1 passed");
        fs::write(&hold, "").unwrap();
        me.press("Checks");
        me.points_at("Repository's check");
        me.press("Run it");
        let running = started.clone();
        me.comes_to("the check did not start", |_| running.exists());
        me.press_by("Run check api", "Stop");
        me.sees_no("Run check api");
        let look = me.stands_still();
        assert_eq!(
            look.times("Could not run the check"),
            0,
            "{}",
            look.describe()
        );
        assert_eq!(look.times("cancelled"), 0, "{}", look.describe());
        assert_eq!(look.times("not run"), 0, "{}", look.describe());
        me.sees("1 passed");
    }
);

everywhere!(home_starts_once_a_worktree_recipe_is_accepted, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = common::pushed(sb, "api");
        let recipe = api.join(".detached/recipes");
        fs::create_dir_all(&recipe).unwrap();
        fs::write(recipe.join(RECIPE), "base = 'main'\n").unwrap();
    });
    me.key("secondary-n");
    me.types("Look around\nfake: say Looked");
    me.sees("Accept the worktree recipe");
    me.cannot("Start");
    me.press("Trust…");
    me.press("Look");
    me.press("Accept this version");
    me.sees_no("waits for your yes");
    me.key("escape");
    me.sees_no("Accept the worktree recipe");
    me.press("Start");
    me.hears("Looked");
});

#[test]
fn no_tip_comes_over_the_menu_of_a_mission() {
    let me = &mut Person::at(Place::Here, |sb| _ = topic(sb, &["api"]));
    let has_tip = |look: &Look| {
        let is_tip = |words: &str| words.starts_with("Retry payments\n");
        let mut texts = look.texts.iter();
        texts.any(|t| t.visible() && is_tip(t.text()))
    };
    me.points_at("Retry payments, unread");
    me.comes_to("its tip", has_tip);
    me.menu_of("Retry payments, unread");
    me.sees("Archive");
    me.waits(1);
    assert!(!has_tip(&Look::of(&mut me.cx)));
}

#[test]
fn a_failed_check_in_add_repository_stops_checking_and_clears_when_mended() {
    let mut of = None;
    let me = &mut Person::at(Place::OtherMachine, |sb| {
        of = Some(topic(sb, &["api"]));
        common::pushed(sb, "web");
    });
    me.press("Retry payments");
    me.menu_of("Retry payments");
    me.press("Add a repository…");
    me.sees("Add a repository to Retry payments");
    me.stands_still();
    me.loses_the_line();
    me.press("web");
    me.sees("cannot be reached");
    me.sees_no("Checking…");
    me.cannot("Add web");
    me.has_the_line_again();
    me.press_field("Branch");
    me.key("secondary-a");
    me.types("retry-web");
    me.sees_no("cannot be reached");
    me.sees_no("Checking…");
    me.press("Add web");
    me.sees("2 repositories");
}

everywhere!(services_of_a_mission_run_where_it_is, |place| {
    let mut ready = std::path::PathBuf::new();
    let me = &mut Person::at(place, |sb| {
        let tree = topic(sb, &["api"]).trees.remove(0);
        ready = sb.path("ready");
        let at = ready.display();
        let command = if cfg!(windows) {
            format!("if exist \"{at}\" (ping -n 60 127.0.0.1 >NUL) else (exit 2)")
        } else {
            format!("test -f '{at}' && sleep 60 || exit 2")
        };
        let worker = detached_core::processes::Definition {
            name: "worker".into(),
            command,
            ..Default::default()
        };
        detached_core::processes::save(&sb.state, &tree, &worker).unwrap();
    });
    me.press("Retry payments");
    me.shows_the_panel();
    me.press_tab("Mission");
    me.key("secondary-6");
    me.press("Start");
    me.sees("Failed with code 2");
    me.key("escape");
    me.sees("1 failed");
    fs::write(&ready, "").unwrap();
    me.points_at("worker");
    me.press_by("worker", "Start again");
    me.sees("1 running");
    me.points_at("worker");
    me.press_by("worker", "Stop");
    me.sees_no("1 running");
});

#[test]
fn a_mission_on_a_slow_machine_opens_when_it_comes() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    me.news_is_late();
    me.press("api");
    me.key("secondary-n");
    me.types("Retry payments\nfake: first begun say ok; say Payments wait");
    me.key("enter");
    me.agent_makes("begun");
    me.waits(13);
    me.sees("The mission has started on Home");
    me.news_comes();
    me.sees("Payments wait");
}

everywhere!(
    unpushed_commits_on_a_request_wait_to_be_pushed_before_checks_pass,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let mut topic = topic(sb, &["api"]);
            topic.open_mr(sb, 0, 142, &[("lint", Status::Success)]);
            of = Some(topic);
        });
        let topic = &mut of.unwrap();
        me.press("Retry payments");
        me.sees("Checks passed, ready to merge");

        let new_head = me.sb.commit(&topic.trees[0], "more.txt", "more\n", "More");
        me.comes_to("card asks to push", |look| look.buttons("Push") == 1);
        me.sees("1 commit to push");
        assert_eq!(me.stands_still().times("ready to merge"), 0);
        me.goes_to("Home");
        assert_eq!(me.stands_still().times("Ready to ship"), 0);
        assert_eq!(me.stands_still().times("ready to merge"), 0);

        me.goes_to("Retry payments");
        let asked = |part: &str| {
            topic
                .forge
                .requests()
                .iter()
                .filter(|r| r.path.contains(part))
                .count()
        };
        let (mrs, pipes) = (asked("/merge_requests"), asked("/pipelines"));
        me.press("Push");
        me.comes_to("the forge is asked again after push", |_| {
            asked("/merge_requests") > mrs && asked("/pipelines") > pipes
        });
        me.sees("Reading the checks");
        assert_eq!(me.stands_still().times("ready to merge"), 0);
        let server = me.sb.git(&me.sb.path("api.git"), &["rev-parse", "retry"]);
        assert_eq!(server, new_head);

        topic.seed.projects[0].mrs[0].head_sha = new_head;
        topic.seed.projects[0].pipelines[0].r#ref = "refs/merge-requests/142/merge".into();
        topic.seed.projects[0].pipelines[0].sha = "merge-commit-sha".into();
        topic.forge.reset(topic.seed.clone());
        me.press("What else can be done");
        me.press("Look again");
        me.sees("Checks passed, ready to merge");
        me.goes_to("Home");
        me.sees("Ready to ship");
        me.sees("Checks passed, ready to merge");
    }
);

everywhere!(
    multi_repo_mission_with_different_targets_does_not_say_ready_while_held,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let topic = topic(sb, &["api", "web"]);
            for repo in &topic.repos {
                detached_core::sessions::tasks::Goes::Main
                    .set(&sb.state, repo.display().to_string())
                    .unwrap();
            }
            sb.git(&topic.repos[1], &["branch", "-m", "main", "develop"]);
            sb.git(&topic.repos[1], &["push", "-q", "-u", "origin", "develop"]);
            sb.git(
                &topic.repos[1],
                &["remote", "set-head", "origin", "develop"],
            );
            fs::write(topic.repos[0].join("dirty.txt"), "wip\n").unwrap();
            of = Some(topic);
        });
        let topic = of.unwrap();
        me.press("Retry payments");
        me.shows_the_panel();
        me.press_tab("Mission");
        me.sees("Waits before merge");
        assert_eq!(me.stands_still().times("Ready to merge"), 0);
        fs::remove_file(topic.repos[0].join("dirty.txt")).unwrap();
        match place {
            Place::OtherMachine => me.over_there(Person::comes_back),
            _ => me.comes_back(),
        }
        me.sees("Ready to merge");
    }
);

#[test]
fn mission_menus_disable_host_actions_offline_and_background_archive_keeps_page() {
    let me = &mut Person::at(Place::OtherMachine, |sb| {
        topic(sb, &["api"]);
        crate::past::mission(sb, "web");
    });
    me.goes_to("web work");
    me.sees("What should we work on in web work?");
    me.menu_of("Retry payments");
    me.press("Archive");
    me.sees("Retry payments is in History");
    me.sees("What should we work on in web work?");
    me.sees_no("Nothing needs you");

    me.goes_to("Repositories");
    me.press("api");
    me.key("secondary-1");
    me.sees("All repositories");
    me.loses_the_line();
    me.waits(15);

    me.menu_of("web work");
    for label in [
        "Rename",
        "Add a repository…",
        "Finish…",
        "Archive",
        "Delete…",
    ] {
        me.cannot_as(label, "Its machine is not connected");
    }
    me.key("escape");

    me.press_by("All repositories", "More");
    for label in [
        "New chat",
        "New mission here",
        "Add repositories…",
        "Adopt worktrees…",
    ] {
        me.cannot_as(label, "Its machine is not connected");
    }
    me.key("escape");
}

#[test]
fn mission_git_menu_gives_honest_disabled_reasons() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        let mut topic = topic(sb, &["api"]);
        topic.open_mr(sb, 0, 142, &[("lint", Status::Success)]);
        let shared = topic.trees[0].join(".detached/processes");
        fs::create_dir_all(&shared).unwrap();
        fs::write(shared.join("check.toml"), "command = \"true\"\n").unwrap();
        of = Some(topic);
    });
    let _topic = of;
    me.press("Retry payments");
    me.shows_the_panel();
    me.sees("Checks passed, ready to merge");
    me.press("What to do with the changes");
    me.cannot_as("Open merge request…", "already open");
    me.cannot_as("Run the repository's check", "check not accepted yet");
    me.key("escape");
}

#[test]
fn adopting_worktrees_on_a_slow_machine_opens_files_in_the_new_mission() {
    let me = &mut Person::at(Place::OtherMachine, |sb| {
        let topic = topic(sb, &["api"]);
        let at = sb.path("other").display().to_string();
        sb.git(&topic.repos[0], &["worktree", "add", "-qb", "other", &at]);
        fs::write(sb.path("other/draft.txt"), "Mine").unwrap();
    });
    me.press("Retry payments");
    me.shows_the_panel();
    me.press_tab("Mission");
    me.sees("What to do with the changes");
    me.news_is_late();
    me.sees("What to do with the changes");

    me.goes_to("Repositories");
    me.press_by("Add", "More");
    me.press("Adopt worktrees…");
    me.sees("1 file not committed");
    me.types("Release");
    me.press("api · other");
    me.press("Make mission");
    me.sees_no("Adopt worktrees");
    assert_eq!(me.stands_still().times("Pick a file in the tree."), 0);

    me.news_comes();
    me.sees("draft.txt");
    me.sees("What should we work on in Release?");

    me.goes_to("Retry payments");
    me.sees("What to do with the changes");
    assert_eq!(me.stands_still().times("Pick a file in the tree."), 0);
}

#[test]
fn switching_mission_or_workspace_while_a_local_mission_starts_stays_there() {
    let me = &mut Person::at(Place::Here, |sb| {
        crate::past::mission(sb, "api");
        let other = api::save_workspace(&sb.state, "Other".into(), None).unwrap();
        let web = sb.clone_pair("web");
        api::add_folder(&sb.state, Some(other), web.display().to_string()).unwrap();
    });
    let default = me.cx.read(|cx| Workspace::get(cx).scope().id().clone());
    // Cache Other and api work so switching while blocking threads are held does not wait on disk.
    me.goes_to("api work");
    me.sees("What should we work on in api work?");
    me.key("secondary-o");
    me.press_line("Other");
    me.sees("web");
    me.key("secondary-o");
    me.press_line("Default");
    me.sees("api work");

    let start_late = |me: &mut Person, name: &str, answer: &str| {
        me.key("secondary-n");
        me.press("api");
        me.key("secondary-n");
        me.types(&format!("{name}\nfake: say {answer}"));
        let held = me.work_waits();
        me.key("enter");
        held
    };
    let created = |me: &mut Person, extra: usize| {
        let cx = me.cx.clone();
        let scope = default.clone();
        me.comes_to("late local mission did not finish starting", |_| {
            cx.read(|cx| {
                let list: Vec<_> = Workspace::get(cx)
                    .sessions_in(&scope)
                    .iter()
                    .filter(|s| s.name != "api work")
                    .collect();
                list.len() >= extra
                    && list.iter().all(|set| {
                        kernel::chat::all(&scope, cx)
                            .any(|c| c.read(cx).owner().is_some_and(|(_, id)| id == set.id))
                    })
            })
        });
        me.stands_still();
    };

    let held = start_late(me, "First late", "First answer");
    me.goes_to("api work");
    me.sees("What should we work on in api work?");
    drop(held);
    created(me, 1);
    let current = me
        .cx
        .read(|cx| Workspace::get(cx).session_name().to_owned());
    assert_eq!(current, "api work");
    me.sees("What should we work on in api work?");
    // the sidebar row for First late previews its last answer
    let edge = me.line("menu.edge").at.center().x;
    let look = me.stands_still();
    let shown = look
        .texts
        .iter()
        .any(|t| t.visible() && t.bounds().left() >= edge && t.text().contains("First answer"));
    assert!(!shown, "{}", look.describe());

    let held = start_late(me, "Second late", "Second answer");
    me.key("secondary-o");
    me.press_line("Other");
    me.sees("web");
    drop(held);
    created(me, 2);
    assert_ne!(
        me.cx.read(|cx| Workspace::get(cx).scope().id().clone()),
        default
    );
    assert_eq!(me.stands_still().times("Second answer"), 0);
}
