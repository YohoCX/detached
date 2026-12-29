//! Merge requests and merges are asked for where git is, not by the panel itself.

use std::path::PathBuf;

use detached_core::git::testutil::Sandbox;
use detached_forge_fake::{Seed, Status, Write};

use crate::common::mission::{Topic, topic};
use crate::hand::{Person, Place, everywhere};
use crate::reviews;

/// Before the changes of a mission in two repositories; its server is there while the topic is kept.
fn changes(place: Place) -> (Person, Topic) {
    changes_with(place, |_, _| ())
}

fn changes_with(place: Place, more: impl FnOnce(&Topic, &Sandbox)) -> (Person, Topic) {
    let mut of = None;
    let mut me = Person::at(place, |sb| {
        let topic = topic(sb, &["api", "web"]);
        more(&topic, sb);
        of = Some(topic);
    });
    me.press("Retry payments");
    me.sees("2 repositories, 2 files");
    (me, of.unwrap())
}

fn asks(me: &mut Person) {
    me.press("What to do with the changes");
    me.press("Open merge request…");
    me.sees("New merge requests");
}

everywhere!(
    the_work_goes_into_a_merge_request_from_its_changes,
    |place| {
        let (me, _server) = &mut changes(place);
        me.sees_no("erge request");
        asks(me);
        me.types("Payments wait longer");
        me.press("Create");
        me.sees_no("New merge requests");
        me.sees("!1");
    }
);

everywhere!(the_words_of_a_request_wait_until_it_opens, |place| {
    let (me, _server) = &mut changes(place);
    asks(me);
    me.types("Payments wait longer");
    me.press("Close");
    me.sees_no("New merge requests");
    me.restarts();
    me.press("Retry payments");
    asks(me);
    me.finds_written("Payments wait longer");
});

everywhere!(home_tells_of_finished_work_and_opens_it, |place| {
    let (me, _server) = &mut changes(place);
    me.goes_to("Home");
    me.sees("2 files in api, web");
    me.press("2 files in api, web");
    me.sees("2 repositories, 2 files");
});

everywhere!(home_tells_whose_request_waits_for_my_review, |place| {
    let mut of = None;
    let mut me = Person::at(place, |sb| {
        let mut topic = topic(sb, &["api"]);
        topic.open_mr(sb, 0, 7, &[]);
        topic.more_mrs(0, &["Refund twice", "Round the total"]);
        let path = topic.seed.projects[0].path.clone();
        let forge = topic.seed.projects[0].forge;
        topic.forge.ask_review(forge, &path, 9, "tester");
        of = Some(topic);
    });
    let _server = of;
    me.goes_to("Home");
    me.sees("Waiting for your review");
    me.sees("api !9 by maria");
    me.sees_no("Refund twice");
    me.press("Round the total");
    me.sees("Approve");
});

everywhere!(
    work_that_cannot_be_compared_is_not_called_unchanged,
    |place| {
        let mut server = None;
        let me = &mut Person::at(place, |sb| {
            let topic = topic(sb, &["api"]);
            let repo = &topic.repos[0];
            sb.git(repo, &["remote", "remove", "origin"]);
            sb.git(repo, &["branch", "-qM", "trunk"]);
            // As a mission of 0.11.2 kept it.
            let kept = sb.state.data_dir.join("workspaces").join(&topic.ws);
            let kept = kept
                .join("sessions")
                .join(&topic.set.id)
                .join("manifest.json");
            let mut set = serde_json::to_value(&topic.set).unwrap();
            let base = serde_json::json!({"reference": "origin/HEAD", "sha": {"Err": "unknown"}});
            set["members"][0]["comparison_base"] = serde_json::json!({"Selected": base});
            std::fs::write(kept, set.to_string()).unwrap();
            server = Some(topic);
        });
        me.press("Retry payments");
        me.press("Show the panel");
        me.sees("The changes could not be read");
    }
);

everywhere!(a_request_goes_into_the_branch_one_chooses, |place| {
    let (me, topic) = &mut changes_with(place, |topic, sb| {
        let next = ["update-ref", "refs/remotes/origin/next", "HEAD"];
        sb.git(&topic.repos[0], &next);
    });
    asks(me);
    me.press("web");
    me.press_by("api", "main");
    me.press_line("next");
    me.types("Payments wait longer");
    me.press("Create");
    me.sees("!1");
    let writes = topic.forge.writes();
    let into = writes
        .iter()
        .filter_map(|w| w.body["target_branch"].as_str());
    assert_eq!(into.collect::<Vec<_>>(), ["next"]);
});

everywhere!(
    a_request_leaves_the_branch_its_work_follows_alone,
    |place| {
        let (me, topic) = &mut changes_with(place, |topic, sb| {
            for tree in &topic.trees {
                sb.git(tree, &["push", "-q", "origin", "main:next"]);
                sb.git(tree, &["branch", "-q", "--set-upstream-to=origin/next"]);
            }
        });
        asks(me);
        me.types("Payments wait longer");
        me.press("Create");
        let opened = |w: &Write| w.body["title"].is_string();
        me.comes_to("a request of each repository", |_| {
            topic.forge.writes().iter().filter(|w| opened(w)).count() == 2
        });
        let servers = ["api.git", "web.git"].map(|name| me.sb.path(name));
        for (server, tree) in servers.iter().zip(&topic.trees) {
            let at = |dir: &PathBuf, branch: &str| me.sb.git(dir, &["rev-parse", branch]);
            assert_eq!(at(server, "next"), at(server, "main"));
            assert_eq!(at(server, "retry"), at(tree, "HEAD"));
        }
    }
);

everywhere!(a_request_the_server_refuses_is_sent_again, |place| {
    let (me, topic) = &mut changes(place);
    let server = me.sb.path("web.git");
    let gone = server.with_extension("gone");
    std::fs::rename(&server, &gone).unwrap();
    asks(me);
    me.types("Payments wait longer");
    me.press("Create");
    me.sees("Could not read from remote repository");
    me.sees_no("Could not open");
    std::fs::rename(&gone, &server).unwrap();
    me.press("Create");
    me.sees_no("New merge request");
    let writes = topic.forge.writes();
    let titles = writes.iter().filter_map(|w| w.body["title"].as_str());
    assert_eq!(titles.collect::<Vec<_>>(), ["Payments wait longer"; 2]);
});

everywhere!(a_server_added_past_the_app_shows_its_requests, |place| {
    let mut of = None;
    let mut me = Person::at(place, |sb| {
        let mut topic = topic(sb, &["api"]);
        topic.open_mr(sb, 0, 7, &[]);
        let url = sb.git(&topic.repos[0], &["remote", "get-url", "origin"]);
        sb.git(&topic.repos[0], &["remote", "remove", "origin"]);
        of = Some((topic, url));
    });
    let (server, url) = of.unwrap();
    me.press("More");
    me.press("Merge requests");
    me.sees("has no remote");
    me.sb
        .git(&server.repos[0], &["remote", "add", "origin", &url]);
    me.sees("!7");
});

everywhere!(
    a_server_that_does_not_answer_makes_no_work_without_a_request,
    |place| {
        // The server is gone with the topic.
        let me = &mut Person::at(place, |sb| {
            topic(sb, &["api"]).open_mr(sb, 0, 7, &[]);
        });
        me.press("Retry payments");
        me.sees("Merge requests could not be read");
        me.press("What to do with the changes");
        me.cannot("Open merge request…");
    }
);

everywhere!(home_says_when_it_cannot_know_of_a_request, |place| {
    let (mut me, server) = changes(place);
    me.goes_to("Home");
    me.sees("2 files in api, web");
    let trees = server.trees.clone();
    drop(server);
    for step in [
        "push -q origin retry",
        "branch -q --set-upstream-to=origin/retry",
    ] {
        let args: Vec<_> = step.split(' ').collect();
        for tree in &trees {
            me.sb.git(tree, &args);
        }
        me.stands_still();
    }
    me.sees("Merge requests could not be read");
    me.sees_no("2 files in api, web");
});

everywhere!(
    a_repository_whose_requests_cannot_be_read_is_told,
    |place| {
        let (me, topic) = &mut changes(place);
        let mut seed = topic.seed.clone();
        seed.projects.truncate(1);
        topic.forge.reset(seed);
        me.goes_to("More");
        me.goes_to("Merge requests");
        me.sees("web: 404");
    }
);

everywhere!(
    a_multi_repo_list_shows_every_error_and_setup_instead_of_empty,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let topic = topic(sb, &["api", "web", "ui"]);
            let mut seed = topic.seed.clone();
            seed.projects.truncate(1);
            topic.forge.reset(seed);
            of = Some(topic);
        });
        let mut topic = of.unwrap();
        me.press("Retry payments");
        me.sees("3 repositories, 3 files");
        me.goes_to("More");
        for (page, empty) in [
            ("Merge requests", "No merge requests"),
            ("Pipelines", "No pipelines"),
        ] {
            me.goes_to(page);
            if page == "Pipelines" {
                me.sees("This branch is not pushed");
                me.press("All branches");
            }
            me.sees("web: 404");
            me.sees("ui: 404");
            assert_eq!(me.stands_still().times(empty), 0);
        }
        me.sb.git(&topic.repos[0], &["remote", "remove", "origin"]);
        me.sb.git(&topic.repos[2], &["remote", "remove", "origin"]);
        for page in ["Pipelines", "Merge requests"] {
            me.goes_to(page);
            me.sees_no("ui: 404");
            me.sees("web: 404");
            assert_eq!(me.stands_still().times("has no remote"), 0);
        }
        topic.forge.reset(topic.seed.clone());
        let other = "https://code.example/team/ui.git";
        me.sb
            .git(&topic.repos[2], &["remote", "add", "origin", other]);
        me.press("Refresh");
        me.sees("Connect GitLab or GitHub to see merge requests of ui");
        assert_eq!(me.stands_still().times("No merge requests"), 0);
        me.sees("Create");
        me.goes_to("Pipelines");
        me.press("Refresh");
        me.sees("Connect GitLab or GitHub to see pipelines of ui");
        assert_eq!(me.stands_still().times("No pipelines"), 0);
        me.sees("Run…");
        topic.open_mr(&me.sb, 1, 142, &[("test", Status::Success)]);
        me.goes_to("Merge requests");
        me.waits(60);
        me.sees("!142");
        me.sees("ui: No account");
        me.goes_to("Pipelines");
        me.waits(60);
        me.sees("Back off twice as long");
        me.sees("ui: No account");
    }
);

everywhere!(search_finds_the_requests_of_every_repository, |place| {
    let (me, _server) = &mut changes_with(place, |_, _| ());
    asks(me);
    me.types("Payments wait longer");
    me.press("Create");
    me.sees_no("New merge requests");
    me.press("Search or run a command");
    me.types("wait longer");
    me.comes_to("a request of each repository", |look| {
        look.called("!1 Payments wait longer").len() == 2
    });
});

everywhere!(a_repository_on_no_server_says_so, |place| {
    let mut me = Person::at(place, |sb| {
        let topic = topic(sb, &["api"]);
        let url = "https://code.example/team/api.git";
        sb.git(&topic.repos[0], &["remote", "set-url", "origin", url]);
    });
    me.goes_to("More");
    me.goes_to("Merge requests");
    me.sees("Connect GitLab or GitHub to see merge requests");
    me.goes_to("Pipelines");
    me.press("Connect…");
    me.sees("Connections");
});

#[test]
fn a_place_without_repositories_leads_to_them() {
    let me = &mut Person::at(Place::Here, |_| ());
    me.goes_to("More");
    for page in ["Merge requests", "Pipelines"] {
        me.goes_to(page);
        me.sees("No repository");
        me.press("Add a repository");
        me.sees("Agents read them and never write there");
        me.press("Close");
    }
}

everywhere!(
    a_refused_token_leads_to_accounts_and_marks_settings,
    |place| {
        let (mut me, _forge, _seed) = reviews::servers(place, |_| ());
        let accounts = detached_core::api::list_accounts(&me.sb.state).unwrap();
        let gitlab = accounts
            .iter()
            .find(|a| a.provider == detached_core::types::Provider::GitlabSelfHosted)
            .unwrap()
            .id
            .clone();
        me.goes_to("More");
        me.goes_to("Merge requests");
        me.press("github");
        me.press("gitlab");
        me.press("Add feature");
        me.sees("Approve");

        me.sb.state.tokens.set(&gitlab, "dead").unwrap();
        me.press("Refresh");
        me.sees("401");
        me.sees("Open Accounts");

        me.goes_to("Merge requests");
        me.press("Refresh");
        me.sees("401");
        me.sees("Open Accounts");

        me.goes_to("Pipelines");
        me.press("github");
        me.press("gitlab");
        me.sees("401");
        me.sees("Open Accounts");

        // Settings is marked before the Accounts page itself has opened.
        me.press("Settings");
        me.sees("A token no longer works");
        me.key("escape");

        me.press("Open Accounts");
        me.sees("Fake GitLab");
        me.sees("The token no longer works");
    }
);

everywhere!(
    search_everywhere_loads_merge_requests_and_keeps_github_sign,
    |place| {
        let more = |seed: &mut Seed, project: usize, number, title: &str| {
            let mut mr = seed.projects[project].mrs[0].clone();
            (mr.number, mr.title, mr.author, mr.source_branch) = (
                number,
                title.into(),
                "maria".into(),
                format!("work-{number}"),
            );
            seed.projects[project].mrs.push(mr);
        };
        let mut server = None;
        let me = &mut Person::at(place, |sb| {
            let (forge, mut seed) = crate::common::make_forge(sb, &sb.path("repos"));
            more(&mut seed, 0, 2, "Fix billing");
            more(&mut seed, 1, 2, "Sync ledger");
            more(&mut seed, 1, 3, "Check quota");
            forge.reset(seed.clone());
            forge.ask_review(seed.projects[1].forge, &seed.projects[1].path, 3, "tester");
            server = Some(forge);
        });
        let _forge = server.unwrap();
        me.goes_to("Home");
        me.sees("github #3 by maria");
        me.press("Check quota");
        me.sees("Your review");
        me.sees("#3");
        let look = me.stands_still();
        assert_eq!(look.times("!3"), 0);
        assert!(look.called("!3").is_empty());
        me.key("escape");
        me.taps_shift_twice();
        me.types("billing");
        me.sees("!2 Fix billing");
        me.key("secondary-a");
        me.types("#2");
        me.press_line("#2 Sync ledger");
        me.sees("Sync ledger");
        me.sees("#2");
        let look = me.stands_still();
        assert_eq!(look.times("!2"), 0);
        assert!(look.called("!2").is_empty());
    }
);

everywhere!(a_new_request_form_says_what_holds_it_back, |place| {
    let (me, topic) = &mut changes(place);
    asks(me);
    me.press_field("Title");
    me.key("secondary-a");
    me.key("backspace");
    me.cannot_as("Create", "Write a title first");
    me.press("api");
    me.press("web");
    me.cannot_as("Create", "No repository is ready and chosen");
    me.press("Cancel");

    let at = ["rev-parse", "--path-format=absolute", "--git-path", "index"];
    let index = me.sb.git(&topic.trees[1], &at);
    let whole = std::fs::read(&index).unwrap();
    std::fs::write(&index, "no index").unwrap();
    me.press_tab("Changes");
    me.sees("web: ");
    me.press_tab("Mission");
    me.press("What to do with the changes");
    me.press("Open merge request…");
    me.sees("New merge request");
    assert_eq!(me.stands_still().times("Reading…"), 0);
    me.press("Cancel");
    std::fs::write(&index, whole).unwrap();
    me.press_tab("Changes");
    me.sees_no("web: ");

    let manifest = me
        .sb
        .state
        .data_dir
        .join("workspaces")
        .join(&topic.ws)
        .join("sessions")
        .join(&topic.set.id)
        .join("manifest.json");
    let mut set = serde_json::to_value(&topic.set).unwrap();
    set["archived"] = serde_json::json!(1);
    std::fs::write(&manifest, set.to_string()).unwrap();
    me.sb.commit(&topic.trees[0], "more.txt", "more\n", "More");
    me.sees("more.txt");
    me.goes_to("More");
    me.goes_to("Merge requests");
    me.sees("No merge requests");
    me.press("Create");
    me.press_line("api");
    me.sees("Session is no longer open");
    assert_eq!(me.stands_still().times("Push this branch first"), 0);
});

everywhere!(
    pushed_work_stays_on_home_when_the_forge_cannot_be_read,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let topic = topic(sb, &["api"]);
            sb.git(&topic.trees[0], &["push", "-q", "-u", "origin", "retry"]);
            topic.forge.fail("/merge_requests");
            of = Some(topic);
        });
        let mut topic = of.unwrap();
        me.sees("Ready to ship");
        me.sees("Merge requests could not be read");
        assert_eq!(me.stands_still().buttons("Merge"), 0);

        topic.forge.fail("");
        me.waits(31);
        me.comes_back();
        me.sees("1 file changed");
        topic.forge.fail("/merge_requests");
        me.waits(31);
        me.comes_back();
        me.sees("Merge requests could not be read");
        assert_eq!(me.stands_still().times("1 file changed"), 0);

        topic.forge.fail("");
        me.sb.commit(&topic.trees[0], "more.txt", "more\n", "More");
        topic.open_mr(&me.sb, 0, 142, &[("lint", Status::Success)]);
        topic.forge.fail("/pipelines");
        me.waits(31);
        me.comes_back();
        me.sees("The checks could not be read");
        me.sees("Ready to ship");
        assert_eq!(me.stands_still().buttons("Merge"), 0);

        topic.forge.fail("");
        me.waits(31);
        me.comes_back();
        me.sees("Checks passed, ready to merge");
        assert_eq!(me.stands_still().buttons("Merge"), 1);
    }
);

everywhere!(words_for_a_request_that_is_open_already_stay, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| of = Some(topic(sb, &["api"])));
    let topic = &mut of.unwrap();
    me.press("Retry payments");
    me.sees("1 file");
    me.press("What to do with the changes");
    me.press("Open merge request…");
    me.sees("New merge request");
    topic.open_mr(&me.sb, 0, 7, &[]);
    me.types("Payments wait longer");
    me.press("Create");
    me.sees("!7 is open already for this branch");
    me.finds_written("Payments wait longer");
});

everywhere!(
    home_shows_failed_review_fetches_with_retry_and_keeps_unconfigured_repos_silent,
    |place| {
        let mut of = None;
        let mut me = Person::at(place, |sb| {
            let mut topic = topic(sb, &["api"]);
            topic.open_mr(sb, 0, 7, &[]);
            topic.more_mrs(0, &["Refund twice", "Round the total"]);
            let path = topic.seed.projects[0].path.clone();
            let forge = topic.seed.projects[0].forge;
            topic.forge.ask_review(forge, &path, 9, "tester");
            topic.forge.fail("/gitlab/api");
            crate::common::repo(sb, "plain");
            of = Some(topic);
        });
        let topic = of.unwrap();
        me.goes_to("Home");
        me.sees("Waiting for your review");
        me.sees("api could not be read");
        me.sees("Try again");
        assert_eq!(me.stands_still().times("plain could not be read"), 0);

        topic.forge.fail("");
        me.press("Try again");
        me.sees("Round the total");
        me.sees_no("api could not be read");
    }
);

#[test]
fn a_hidden_request_failure_notifies_without_reopening_and_names_its_workspace_repo() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        let topic = topic(sb, &["api", "web"]);
        let extra = sb.path("extra/api");
        std::fs::create_dir_all(&extra).unwrap();
        sb.git(&extra, &["init", "-q"]);
        sb.commit(&extra, "README.md", "extra\n", "Extra");
        let extra_dir = sb.path("extra").display().to_string();
        detached_core::api::add_folder(&sb.state, None, extra_dir).unwrap();
        let third = detached_core::api::save_workspace(&sb.state, "Third".into(), None).unwrap();
        let plain = sb.path("third/plain");
        std::fs::create_dir_all(&plain).unwrap();
        sb.git(&plain, &["init", "-q"]);
        sb.commit(&plain, "README.md", "plain\n", "Plain");
        let third_dir = sb.path("third").display().to_string();
        detached_core::api::add_folder(&sb.state, Some(third), third_dir).unwrap();
        of = Some(topic);
    });
    let topic = of.unwrap();
    me.press("Retry payments");
    me.sees("2 repositories, 2 files");
    asks(me);
    me.types("Payments wait longer");
    topic.forge.holds(Some("/merge_requests"));
    topic.forge.fail("/merge_requests");
    me.press("Create");
    me.press("Hide");
    me.sees_no("New merge requests");
    topic.forge.holds(None);
    me.sees("Could not create merge request in repos/api");
    me.sees("Could not create merge request in web");
    assert_eq!(me.stands_still().times("New merge requests"), 0);
    me.press_by("Could not create merge request in repos/api", "Dismiss");
    me.press_by("Could not create merge request in web", "Dismiss");

    topic.forge.fail("");
    me.press("What else can be done");
    me.press("Look again");
    me.sees_no("Merge requests could not be read");
    asks(me);
    me.finds_written("Payments wait longer");
    topic.forge.holds(Some("/merge_requests"));
    me.press("Create");
    me.press("Hide");
    me.sees_no("New merge requests");
    me.key("secondary-o");
    me.press_line("Third");
    crate::common::wait_until(&mut me.cx, |cx| {
        cx.read(|cx| kernel::workspace::Workspace::get(cx).name(cx) == Some("Third"))
    });
    me.sees("Nothing needs you");
    topic.forge.holds(None);
    me.sees("Merge request !1 created in repos/api");
    me.press_by("Merge request !1 created in repos/api", "Open !1");
    me.sees("Payments wait longer");
    me.sees("Approve");
    me.sees("Retry payments");
}

#[test]
fn a_hidden_failed_request_tells_without_popping_and_several_created_are_told() {
    let (me, _topic) = &mut changes(Place::Here);
    asks(me);
    me.types("Payments wait longer");
    me.press("Create");
    me.sees_no("New merge requests");
    me.sees("Merge request !1 created in api");
    me.sees("Merge request !1 created in web");

    let (me, topic) = &mut changes(Place::Here);
    asks(me);
    me.types("Keep these words");
    topic.forge.holds(Some("/merge_requests"));
    topic.forge.fail("/merge_requests");
    me.press("Create");
    me.press("Hide");
    me.sees_no("New merge requests");
    me.press_field("Message");
    me.types("still in chat");
    topic.forge.holds(None);
    me.sees("Could not create merge request");
    let look = me.stands_still();
    assert_eq!(
        look.times("New merge requests"),
        0,
        "hidden failed MR form popped over chat{}",
        look.describe()
    );
    me.finds_written("still in chat");

    topic.forge.fail("");
    me.press("What else can be done");
    me.press("Look again");
    me.sees_no("Merge requests could not be read");
    asks(me);
    me.finds_written("Keep these words");
}

everywhere!(
    all_repos_scope_in_a_single_repo_mission_shows_its_repository,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let mut topic = topic(sb, &["api"]);
            topic.open_mr(sb, 0, 7, &[("lint", Status::Success)]);
            crate::common::pushed(sb, "web");
            of = Some(topic);
        });
        let _server = of;
        let pick_all = |me: &mut Person| {
            let current = me.until("no repository picker", |look| {
                ["api", "web"].into_iter().find(|r| look.buttons(r) > 0)
            });
            me.press(current);
            me.press_item("All repos");
            me.sees("All repos");
        };
        me.goes_to("More");
        for page in ["Merge requests", "Pipelines"] {
            me.goes_to(page);
            pick_all(me);
        }

        me.goes_to("Retry payments");
        me.sees("1 file");

        for page in ["Pipelines", "Merge requests"] {
            me.goes_to(page);
            me.sees("Refresh");
            me.sees_no("All repos");
            me.press_by("Refresh", "api");
            let look = me.stands_still();
            let checked: Vec<_> = look
                .things
                .iter()
                .filter(|e| {
                    e.role() == Some(gpui_kit::Role::MenuItemCheckBox) && e.checked() == Some(true)
                })
                .filter_map(|e| e.label())
                .collect();
            assert_eq!(checked, ["api"], "on {page}{}", look.describe());
            let mission = look.times("Mission repos");
            assert_eq!(mission, 0, "on {page}{}", look.describe());
            me.key("escape");
        }

        me.press_by("Refresh", "All");
        me.sees("All repos");
        me.press_by("Refresh", "All");
        me.sees_no("All repos");
    }
);

#[test]
fn non_current_repo_opens_existing_mr_and_closing_window_still_finishes_creation() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        let mut topic = topic(sb, &["api", "web"]);
        topic.open_mr(sb, 1, 88, &[]);
        let other = detached_core::api::save_workspace(&sb.state, "Other".into(), None).unwrap();
        let docs = sb.clone_pair("docs");
        detached_core::api::add_folder(&sb.state, Some(other), docs.display().to_string()).unwrap();
        of = Some(topic);
    });
    let topic = of.unwrap();
    me.goes_to("More");
    me.goes_to("Merge requests");
    me.press_by("Refresh", "api");
    me.press_item("All repos");
    me.sees("!88");
    me.goes_to("Retry payments");
    me.sees("2 repositories, 2 files");
    me.orders("Create merge request…");
    me.press_line("web");
    me.sees("Approve");

    me.key("secondary-shift-n");
    me.is_taken_to("Other");
    me.goes_to_the_window_of("Default");
    me.press_tab("Mission");
    me.press("What to do with the changes");
    me.press("Open merge request…");
    me.sees("New merge request");
    me.types("Ship after close");
    let draft_key = me.cx.read(|cx| {
        kernel::workspace::Workspace::get(cx)
            .scope()
            .id()
            .ui_key("mission.request", &[&topic.set.id])
    });
    assert!(
        me.cx
            .read(|cx| kernel::ui_state::value(&draft_key, cx).is_some())
    );
    topic.forge.holds(Some("/merge_requests"));
    me.press("Create");
    me.closes_the_window();
    me.goes_to_the_window_of("Other");
    topic.forge.holds(None);
    me.sees("Merge request !1 created");
    assert!(
        me.cx
            .read(|cx| kernel::ui_state::value(&draft_key, cx).is_none()),
        "draft stayed after closed-window MR creation"
    );
}
