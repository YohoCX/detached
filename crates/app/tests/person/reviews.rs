//! A merge request is read, talked over and merged, on GitLab and on GitHub.

use detached_core::api;
use detached_core::types::{MergeRequest, MrAction, MrFilter};
use detached_forge_fake::{Forge, Kind, MrState, Seed, Status};
use kernel::forge::Listed;
use kernel::resource::find_named;
use serde_json::{Value, json};

use crate::common;
use crate::hand::{Person, Place, everywhere};

/// Two repositories on `feature`, one on each kind of server, each with a request of its own.
pub fn servers(place: Place, change: impl FnOnce(&mut Seed)) -> (Person, Forge, Seed) {
    let mut of = None;
    let me = Person::at(place, |sb| {
        let (forge, mut seed) = common::make_forge(sb, &sb.path("repos"));
        change(&mut seed);
        forge.reset(seed.clone());
        of = Some((forge, seed));
    });
    let (forge, seed) = of.unwrap();
    (me, forge, seed)
}

/// Goes to the requests of both repositories; they have the same number and title.
fn lists(me: &mut Person) {
    me.goes_to("More");
    shows_all(me);
}

fn shows_all(me: &mut Person) {
    me.goes_to("Merge requests");
    me.press("github");
    me.press("All repos");
}

/// What was sent to the server at the address that ends with `path`.
pub fn sent(forge: &Forge, path: &str) -> Vec<Value> {
    let writes = forge.writes().into_iter();
    let writes = writes.filter(|w| w.path.ends_with(path));
    writes.map(|w| w.body).collect()
}

everywhere!(a_request_is_merged_the_way_one_chooses, |place| {
    let (me, forge, _) = &mut servers(place, |_| ());
    lists(me);
    me.press("gitlab · !1");
    me.press("Approve");
    me.sees("Approved by");
    me.press("Unapprove");
    me.sees_no("Approved by");
    me.press("Merge…");
    me.press("Squash");
    me.press("Delete source branch");
    me.press("Merge");
    me.sees("Merged");
    me.sees_no("Ready to merge");
    me.goes_to("Merge requests");
    me.sees_no("gitlab · !1");
    me.press("github · #1");
    me.press("Merge…");
    me.press("Squash");
    me.press("Cancel");
    me.press("Merge…");
    me.press("Merge");
    me.sees("Merged");
    me.goes_to("Merge requests");
    me.sees("No merge requests");
    me.press("State");
    me.press("All states");
    me.comes_to("both are merged", |look| look.times("Merged") == 2);
    let how = sent(forge, "/merge");
    assert_eq!(how[0]["squash"], true);
    assert_eq!(how[0]["should_remove_source_branch"], true);
    assert_eq!(how[1]["merge_method"], "merge");
});

everywhere!(a_request_is_merged_as_its_author_asked, |place| {
    let (me, forge, _) = &mut servers(place, |_| ());
    forge.ask_tidy("group/app", 1, true);
    lists(me);
    me.press("gitlab · !1");
    me.press("Merge…");
    me.press("Merge");
    me.sees("Merged");
    let how = &sent(forge, "/merge")[0];
    assert_eq!(how["squash"], true);
    assert_eq!(how["should_remove_source_branch"], true);
});

everywhere!(words_under_a_line_are_answered_and_settled, |place| {
    let (me, forge, _) = &mut servers(place, |_| ());
    lists(me);
    me.press("gitlab · !1");
    me.press("Changes");
    me.press("README.md");
    me.press("Select old line 5");
    me.types("Why this");
    me.key("escape");
    me.press("Select old line 5");
    me.finds_written("Why this");
    me.press("Comment");
    me.press("Reply");
    me.types("Because");
    me.key("escape");
    me.press("Resume reply");
    me.press("Reply");
    me.sees("Because");
    me.press("Overview");
    me.sees("README.md:5");
    me.press("Resolve");
    me.sees_no("Because");
    me.press("Why this");
    me.press("Unresolve");
    me.sees("Resolve");
    me.goes_into("The comment");
    me.types("All in all, good");
    me.press("Comment");
    me.comes_to("the comment stands without a line", |look| {
        look.answers("All in all, good")
    });
    let line = &sent(forge, "/discussions")[0]["position"];
    let line = [&line["new_path"], &line["old_line"], &line["new_line"]];
    assert_eq!(line, [&json!("README.md"), &json!(5), &json!(5)]);
    let last = &sent(forge, "/notes")[1];
    assert_eq!(last, &json!({ "body": "All in all, good" }));
});

everywhere!(words_on_a_request_wait_until_they_are_sent, |place| {
    let (me, _forge, _) = &mut servers(place, |_| ());
    lists(me);
    me.press("github · #1");
    me.goes_into("The comment");
    me.types("All in all");
    me.goes_into("Review summary");
    me.types("Not yet");
    me.press("Changes");
    me.press("README.md");
    me.press("Select old line 3");
    me.types("Why this");
    me.finds_written("Why this");
    me.press("new.ts");
    me.sees_no("Why this");
    me.press("README.md");
    me.press("Select old line 3");
    me.finds_written("Why this");
    me.restarts();
    shows_all(me);
    me.press("github · #1");
    me.finds_written("All in all");
    me.finds_written("Not yet");
    me.press("Changes");
    me.press("README.md");
    me.press("Select old line 3");
    me.finds_written("Why this");
    me.press("Comment");
    me.press("Reply");
    me.press("Overview");
    me.goes_into("The comment");
    me.press("Comment");
    me.comes_to("the comment stands", |look| look.answers("All in all"));
    me.restarts();
    shows_all(me);
    me.press("github · #1");
    me.finds_written("Not yet");
    let look = me.stands_still();
    assert!(!look.holds("All in all"), "{}", look.describe());
});

everywhere!(words_wait_while_a_request_is_changed, |place| {
    let (me, forge, _) = &mut servers(place, |_| ());
    lists(me);
    me.press("gitlab · !1");
    me.goes_into("The comment");
    me.types("All in all, good");
    forge.delay(700);
    me.press("Approve");
    me.cannot("Comment");
    forge.delay(0);
    me.press("Comment");
    me.comes_to("the comment does not stand", |look| {
        look.answers("All in all, good")
    });
});

everywhere!(words_on_a_whole_file_name_the_file_alone, |place| {
    let (me, _forge, seed) = &mut servers(place, |_| ());
    for (project, repo) in seed.projects.iter().zip(["gitlab", "github"]) {
        let mr = &project.mrs[0];
        let words = MrAction::LineComment {
            body: "Is this file needed".into(),
            path: "README.md".into(),
            old_path: "README.md".into(),
            old_line: None,
            new_line: Some(0),
            base_sha: mr.base_sha.clone(),
            start_sha: mr.base_sha.clone(),
            head_sha: mr.head_sha.clone(),
        };
        let repo = me.sb.path("repos").join(repo);
        api::mr_action(&me.sb.state, repo.to_str().unwrap(), 1, &words).unwrap();
    }
    lists(me);
    for request in ["gitlab · !1", "github · #1"] {
        me.press(request);
        me.sees("Is this file needed");
        me.sees("README.md");
        me.sees_no("README.md:0");
        me.press("Changes");
        me.press("README.md");
        me.sees("Select new line 3");
        me.goes_to("Merge requests");
    }
});

everywhere!(comments_on_lines_wait_to_go_as_one_review, |place| {
    let (me, forge, _) = &mut servers(place, |_| ());
    lists(me);
    me.press("github · #1");
    me.cannot("Request changes");
    me.press("Changes");
    me.press("README.md");
    for (line, words) in [("new line 3", "Name it well"), ("old line 6", "And this")] {
        me.press(&format!("Select {line}"));
        me.types(words);
        me.press("Add to review");
    }
    me.sees("Review (2)");
    me.press("Select new line 20");
    me.sees_no("Add to review");
    me.restarts();
    me.goes_to("Merge requests");
    me.press("Add feature");
    me.sees("Inline comments in this review (2)");
    me.cannot("Submit review");
    me.goes_into("Review summary");
    me.types("Two things");
    me.press("Submit review");
    me.sees_no("Inline comments in this review");
    me.sees("README.md:3");
    me.goes_into("Review summary");
    me.types("Not yet");
    me.press("Request changes");
    me.sees("Not yet");
    let reviews = sent(forge, "/reviews");
    let on = |at: usize| {
        let c = &reviews[0]["comments"][at];
        (c["body"].clone(), c["line"].clone(), c["side"].clone())
    };
    assert_eq!(
        reviews.len(),
        2,
        "one for both comments, one for the words after"
    );
    assert_eq!(on(0), (json!("Name it well"), json!(3), json!("RIGHT")));
    assert_eq!(on(1), (json!("And this"), json!(6), json!("LEFT")));
});

everywhere!(a_review_that_did_not_go_is_sent_again, |place| {
    let (me, forge, _) = &mut servers(place, |_| ());
    lists(me);
    me.press("github · #1");
    let comments = |me: &mut Person, line: &str, words: &str| {
        me.press("Changes");
        me.press("README.md");
        me.press(&format!("Select {line}"));
        me.types(words);
        me.press("Add to review");
        me.press("Overview");
    };
    comments(me, "new line 3", "Name it well");
    me.goes_into("Review summary");
    me.types("Two things");
    forge.breaks(true);
    me.press("Submit review");
    me.sees("502");
    me.sees("It may have arrived");
    forge.breaks(false);
    comments(me, "old line 6", "And this");
    me.sees("Inline comments in this review (2)");
    me.press("Send again");
    me.sees_no("Inline comments in this review");
    let reviews = sent(forge, "/reviews");
    assert_eq!(reviews.len(), 1);
    assert_eq!(reviews[0]["body"], "Two things");
    assert_eq!(reviews[0]["comments"].as_array().unwrap().len(), 2);
});

everywhere!(a_request_closed_by_another_is_opened_again, |place| {
    let (me, forge, seed) = &mut servers(place, |_| ());
    lists(me);
    me.press("gitlab · !1");
    me.sees("Ready to merge");
    seed.projects[0].mrs[0].state = MrState::Closed;
    forge.reset(seed.clone());
    me.press("Merge…");
    me.press("Merge");
    me.sees("405");
    me.press("Dismiss");
    me.sees_no("405");
    me.sees("Closed");
    me.press("Changes");
    me.press("README.md");
    me.press("Select new line 3");
    me.sees_no("Cancel");
    me.press("Overview");
    me.press("Reopen");
    me.press("More");
    me.press("Mark as draft");
    me.sees("Cannot merge: it is a draft");
    me.cannot("Merge…");
    me.press("More");
    me.press("Mark as ready");
    me.sees("Ready to merge");
    me.goes_to("Merge requests");
    me.sees("gitlab · !1");
});

everywhere!(the_list_shows_the_requests_one_looks_for, |place| {
    let more = |seed: &mut Seed, number, title: &str, author: &str, state| {
        let mut mr = seed.projects[0].mrs[0].clone();
        (mr.number, mr.title, mr.author, mr.state) = (number, title.into(), author.into(), state);
        seed.projects[0].mrs.push(mr);
    };
    let (me, forge, seed) = &mut servers(place, |seed| {
        more(seed, 2, "Refund twice", "maria", MrState::Open);
        more(seed, 3, "Round the total", "maria", MrState::Closed);
    });
    lists(me);
    me.sees("Refund twice");
    me.goes_into("Search merge requests");
    me.types("refund");
    me.sees_no("Add feature");
    me.types("zzz");
    me.sees("No merge requests match");
    me.press("Clear search");
    me.sees("Add feature");
    me.press("State");
    me.press("Mine");
    me.sees_no("Refund twice");
    me.sees("github · #1");
    me.press("State");
    me.press("All states");
    me.sees("Closed");
    me.press("All repos");
    me.press("github");
    me.sees_no("Round the total");
    me.press("github");
    me.press("gitlab");
    more(seed, 4, "Count the days", "maria", MrState::Open);
    forge.reset(seed.clone());
    me.waits(60);
    me.sees("Count the days");
    me.press("Refund twice");
    me.sees("!2");
});

everywhere!(one_form_opens_a_request_in_each_repository, |place| {
    let (me, forge, seed) = &mut servers(place, |seed| {
        seed.projects.iter_mut().for_each(|p| p.mrs.clear());
    });
    let create = |me: &mut Person| me.press_by("Cancel", "Create");
    me.key("secondary-shift-space");
    me.key("m");
    me.sees("No merge requests");
    me.key("c");
    me.sees("owner/app:feature");
    me.press("Cancel");
    me.press("github");
    me.press("gitlab");
    me.sees("No merge requests");
    me.press("Create");
    me.sees("group/app:feature");
    me.finds_written("feature work");
    me.goes_into("Description");
    me.types("Half a thought");
    me.key("escape");
    me.press("Create");
    me.finds_written("Half a thought");
    me.press("Cancel");
    me.press("Create");
    me.sees("group/app:feature");
    me.goes_into("Description");
    me.types("Why");
    me.press("Draft");
    me.press_by("Cancel", "github");
    me.sees("New merge requests");
    me.sees("owner/app:feature into");
    let gone = seed.projects.remove(0);
    forge.reset(seed.clone());
    create(me);
    me.sees("404");
    me.sees_no("owner/app:feature");
    let first = sent(forge, "owner/app/pulls");
    seed.projects.insert(0, gone);
    forge.reset(seed.clone());
    create(me);
    me.sees_no("New merge request");
    me.sees("!1");
    let second = sent(forge, "group/app/merge_requests");
    assert_eq!(first.len(), 1);
    assert_eq!(
        (&first[0]["body"], &first[0]["draft"]),
        (&json!("Why"), &json!(true))
    );
    let gitlab = json!({
        "source_branch": "feature", "target_branch": "main",
        "title": "Draft: feature work", "description": "Why",
    });
    assert_eq!(second, [gitlab]);
    let repo = me.sb.path("repos/gitlab");
    me.sb.git(&repo, &["switch", "-qc", "topic"]);
    me.sb.commit(&repo, "topic.txt", "topic\n", "topic work");
    me.key("escape");
    me.goes_to("Repositories");
    me.sees("topic");
    me.goes_to("More");
    me.goes_to("Merge requests");
    me.press("Create");
    me.sees("Push this branch first");
});

everywhere!(what_another_pushed_is_fetched_to_be_read, |place| {
    let (me, forge, seed) = &mut servers(place, |_| ());
    let (work, bare) = (me.sb.path("work"), me.sb.path("app.git"));
    let path = |p: &std::path::Path| p.display().to_string();
    let from = path(&me.sb.path("repos/gitlab"));
    (me.sb).git(
        me.sb.dir.path(),
        &["clone", "-q", "--bare", &from, &path(&bare)],
    );
    (me.sb).git(
        me.sb.dir.path(),
        &["clone", "-q", &path(&bare), &path(&work)],
    );
    let head = me.sb.commit(&work, "late.txt", "late\n", "one more thing");
    let to = "HEAD:refs/merge-requests/1/head";
    me.sb.git(&work, &["push", "-q", "origin", to]);
    me.sb.git(&bare, &["update-server-info"]);
    seed.projects[0].mrs[0].head_sha = head;
    forge.reset(seed.clone());
    lists(me);
    me.press("gitlab · !1");
    me.press("Commits");
    me.sees("the remote is unreachable");
    seed.projects[0].git = Some(path(&bare));
    forge.reset(seed.clone());
    me.press("Refresh");
    me.sees("one more thing");
    me.press("feature work");
    me.sees("src/new.ts");
    me.press("Changes");
    me.press("late.txt");
    me.sees("4 files");
});

everywhere!(an_account_is_connected_where_it_is_missed, |place| {
    let mut of = None;
    let mut me = Person::at(place, |sb| {
        of = Some(common::make_forge(sb, &sb.path("repos")).0);
        for account in api::list_accounts(&sb.state).unwrap() {
            api::remove_account(&sb.state, &account.id).unwrap();
        }
    });
    let (me, forge) = (&mut me, of.unwrap());
    let connects = |me: &mut Person, name: &str| {
        me.press("Add account");
        me.press("Service");
        me.press("GitLab self-hosted");
        me.goes_into("Address");
        me.types(&forge.gitlab());
        me.goes_into("Token");
        me.types("gitlab-token");
        me.goes_into("Name");
        me.types(name);
        me.press("Connect");
        me.sees("Signed in as tester");
        me.sees_no("New account");
    };
    me.goes_to("More");
    me.goes_to("Merge requests");
    me.press("github");
    me.press("gitlab");
    me.press("Connect…");
    connects(me, "Mine");
    me.press("Back");
    me.sees("!1");
    me.press("Settings");
    me.press("Connections");
    connects(me, "Second");
    me.press("Back");
    me.goes_to("Pipelines");
    me.press("github");
    me.press("gitlab");
    me.press("Settings…");
    me.press_by("Remove", "Account");
    me.press("Second");
    me.goes_to("Merge requests");
    me.sees("!1");
});

everywhere!(
    a_kept_merge_request_page_reloads_when_shown_again,
    |place| {
        let (me, forge, seed) = &mut servers(place, |_| ());
        lists(me);
        me.press("gitlab · !1");
        me.sees("Ready to merge");
        me.goes_to("Merge requests");
        seed.projects[0].mrs[0].draft = true;
        forge.reset(seed.clone());
        me.press("gitlab · !1");
        me.sees("Cannot merge: it is a draft");
        me.cannot("Merge…");
    }
);

#[test]
fn opening_a_page_inside_a_list_keeps_its_menu_item_picked() {
    let (me, _forge, _) = &mut servers(Place::Here, |_| ());
    let picked = |me: &mut Person, name: &str| {
        let look = me.stands_still();
        look.called(name).into_iter().any(|e| {
            e.visible() && e.role() == Some(gpui_kit::Role::ListItem) && e.selected() == Some(true)
        })
    };
    me.goes_to("Repositories");
    me.press("gitlab");
    me.sees("Worktrees");
    assert!(picked(me, "Repositories"), "Repositories stays picked");

    me.goes_to("More");
    me.goes_to("Merge requests");
    me.goes_to("Less");
    assert!(picked(me, "Merge requests"), "Merge requests is picked");
    me.press("Add feature");
    me.sees("Adds the feature.");
    assert!(
        picked(me, "Merge requests"),
        "Merge requests stays visible and picked behind folded More"
    );
}

everywhere!(a_failed_refresh_keeps_an_open_request_on_screen, |place| {
    let (me, forge, _) = &mut servers(place, |_| ());
    lists(me);
    me.press("gitlab · !1");
    me.sees("Ready to merge");
    me.goes_into("The comment");
    me.types("Still reading");
    forge.fail("/merge_requests/1");
    me.press("Refresh");
    me.sees("500");
    assert_eq!(me.stands_still().buttons("Approve"), 1);
    me.finds_written("Still reading");
    forge.fail("");
    me.press("Try again");
    me.sees_no("500");
    me.press("Changes");
    me.sees("README.md");
    forge.fail("/merge_requests/1");
    me.press("Refresh");
    me.sees("500");
    assert!(me.stands_still().times("README.md") > 0);
    forge.fail("");
    me.press("Try again");
    me.sees_no("500");
    me.sees("README.md");
});

#[test]
fn disabled_buttons_give_a_reason() {
    let grey = |me: &mut Person, name: &str| {
        me.comes_to(&format!("{name:?} is not grey with a reason"), |l| {
            let found = l.called(name);
            !found.is_empty()
                && found.iter().all(|e| {
                    e.disabled() == Some(true)
                        && e.description().is_some_and(|d| {
                            !d.is_empty() && d != "Start a Council on this repository"
                        })
                })
        });
    };

    let empty = &mut Person::at(Place::Here, |_| ());
    empty.key("secondary-shift-p");
    empty.types("Council");
    empty.key("enter");
    empty.sees("Pick a repository.");
    for name in ["Start", "Statistics of roles", "Refresh rounds"] {
        grey(empty, name);
    }

    let (me, forge, seed) = &mut servers(Place::Here, |_| ());
    me.goes_to("Repositories");
    me.press("github");
    me.press_tab("Worktrees");
    grey(me, "New worktree");
    me.press_field("Branch");
    me.types("feat");
    me.comes_to("New worktree did not enable", |l| {
        l.called("New worktree")
            .iter()
            .any(|e| e.disabled() != Some(true))
    });

    lists(me);
    me.press("github · #1");
    me.press("Changes");
    me.press("README.md");
    me.press("Select new line 3");
    me.types("Name it well");
    me.press("Add to review");
    me.press("Overview");
    me.goes_into("Review summary");
    me.types("Two things");
    seed.projects[1].mrs[0].state = MrState::Closed;
    forge.reset(seed.clone());
    me.press("Refresh");
    me.sees("Closed");
    grey(me, "Submit review");
}

#[test]
fn running_pipeline_does_not_clear_conflicts_or_draft_holds() {
    let (me, forge, _) = &mut servers(Place::Here, |seed| {
        seed.projects[0].mrs[0].draft = true;
        for project in &mut seed.projects {
            project.pipelines[0].status = Status::Running;
            project.pipelines[0].jobs[0].status = Status::Running;
        }
    });
    forge.set_mr_meta(Kind::Ghe, "owner/app", 1, vec![], true, None);
    lists(me);

    me.press("gitlab · !1");
    me.sees("Cannot merge: it is a draft");
    me.cannot("Merge…");

    me.goes_to("Merge requests");
    me.press("github · #1");
    me.sees("Cannot merge: it has conflicts");
    me.cannot("Merge…");

    forge.set_mr_meta(Kind::Ghe, "owner/app", 1, vec![], false, None);
    me.press("Refresh");
    me.sees("Ready to merge");
    me.press("Merge…");
    me.press("Wait for the pipeline to pass");
    me.press("Merge when it passes");
    me.sees("Merges when the pipeline passes");
}

everywhere!(a_branch_that_can_have_no_request_says_why, |place| {
    let mut with_mr = None;
    let (me, forge, _) = &mut servers(place, |seed| {
        with_mr = Some(seed.clone());
        seed.projects[0].mrs.clear();
    });
    me.goes_to("More");
    me.goes_to("Merge requests");
    me.press("github");
    me.press("gitlab");
    me.sees("No merge requests");
    let repo = me.sb.path("repos/gitlab");
    let wait_ahead = |me: &mut Person, ahead: u32| {
        common::wait_until(&mut me.cx, |cx| {
            cx.read(|cx| {
                let w = kernel::workspace::Workspace::get(cx);
                w.repos().iter().any(|r| {
                    w.name_of(&r.path) == "gitlab"
                        && kernel::repo::Repo::get(cx, &r.path)
                            .and_then(|r| r.status())
                            .is_some_and(|s| s.ahead == ahead)
                })
            })
        });
    };
    me.sb.commit(&repo, "late.txt", "late\n", "late work");
    wait_ahead(me, 1);
    me.press("Create");
    me.sees("1 commit is not pushed");
    me.sees_no("New merge request");
    me.sb.git(&repo, &["reset", "--hard", "-q", "HEAD~1"]);
    wait_ahead(me, 0);
    // let watch setup finish reloading the empty list before seeding !1 on the forge
    if place == Place::OtherMachine {
        me.over_there(|host| {
            common::wait_until(&mut host.cx, |cx| cx.read(kernel::invalidate::watching));
        });
        me.waits(1);
        common::wait_until(&mut me.cx, |cx| {
            cx.read(|cx| {
                let w = kernel::workspace::Workspace::get(cx);
                let found = w.repos().iter().find(|r| w.name_of(&r.path) == "gitlab");
                let Some(info) = found else {
                    return false;
                };
                let scope = w.scope().id();
                let mrs = format!("mrs\0{}\0{:?}", info.path, MrFilter::Open);
                let mr = kernel::repo::Repo::get(cx, &info.path)
                    .and_then(|r| r.status())
                    .and_then(|s| {
                        let (b, u) = (s.branch.as_ref()?, s.upstream.as_ref()?);
                        Some(format!("mr\0{}\0{b}\0{u}", info.path))
                    });
                let mrs_done =
                    find_named::<Listed>(cx, scope, &mrs).is_some_and(|r| !r.read(cx).loading());
                let mr_done = mr.as_deref().is_none_or(|key| {
                    find_named::<Option<MergeRequest>>(cx, scope, key)
                        .is_none_or(|r| !r.read(cx).loading())
                });
                mrs_done && mr_done
            })
        });
    }
    forge.reset(with_mr.unwrap());
    me.press("Create");
    me.sees("!1 is open already for this branch");
    me.sees_no("New merge request");
    assert!(forge.writes().is_empty());
});

everywhere!(
    a_busy_github_repository_finds_my_requests_and_tells_when_the_list_is_cut,
    |place| {
        let (me, forge, _) = &mut servers(place, |seed| {
            for (idx, who) in [(0, "tester"), (1, "TESTER")] {
                let mrs = &mut seed.projects[idx].mrs;
                let mut mine = mrs[0].clone();
                (mine.number, mine.title, mine.author) = (1, "My old request".into(), who.into());
                mrs.clear();
                mrs.push(mine.clone());
                for n in 2..=61 {
                    let mut other = mine.clone();
                    (other.number, other.title, other.author) =
                        (n, format!("Other {n}"), "maria".into());
                    other.source_branch = format!("other-{n}");
                    mrs.push(other);
                }
            }
        });
        me.goes_to("More");
        me.goes_to("Merge requests");
        me.sees("The 50 changed last");
        me.goes_into("Search merge requests");
        me.types("My old request");
        me.sees("Only the 50 changed last were searched.");
        me.press("Open on the web");
        let gh_web = format!("{}/ghe/owner/app/pulls", forge.url());
        common::wait_until(&mut me.cx, |cx| cx.opened_url().as_ref() == Some(&gh_web));
        me.press("Clear search");
        me.press("State");
        me.press("Mine");
        me.sees("My old request");
        me.sees_no("The 50 changed last");
        me.press("State");
        me.press("All states");
        me.sees("The 50 changed last");

        me.press("github");
        me.press("gitlab");
        me.press("State");
        me.press("Open");
        me.sees("The 50 changed last");
        me.goes_into("Search merge requests");
        me.types("My old request");
        me.sees("Only the 50 changed last were searched.");
        me.press("Open on the web");
        let gl_web = format!("{}/gitlab/group/app/-/merge_requests", forge.url());
        common::wait_until(&mut me.cx, |cx| cx.opened_url().as_ref() == Some(&gl_web));
        me.press("Clear search");
        me.sees("Other 61");
        me.press("State");
        me.press("Mine");
        me.sees("My old request");
        me.sees_no("The 50 changed last");
    }
);

everywhere!(
    a_review_carries_its_verdict_and_comments_after_a_push,
    |place| {
        let (me, forge, seed) = &mut servers(place, |_| ());
        lists(me);
        me.press("github · #1");
        let add_comment = |me: &mut Person, line: &str, words: &str| {
            me.press("Changes");
            me.press("README.md");
            me.press(&format!("Select {line}"));
            me.types(words);
            me.press("Add to review");
            me.press("Overview");
        };
        add_comment(me, "new line 3", "Name it well");
        add_comment(me, "old line 6", "And this");
        me.sees("Inline comments in this review (2)");
        me.goes_into("Review summary");
        me.types("Fix both");
        forge.breaks(true);
        me.press("Request changes");
        me.sees("502");
        me.sees("Inline comments in this review (2)");
        me.sees("It may have arrived");
        forge.breaks(false);
        me.press("Send again");
        me.sees_no("Inline comments in this review");
        me.sees("Fix both");
        me.sees("README.md:3");
        let reviews = sent(forge, "/reviews");
        assert_eq!(reviews.len(), 1);
        assert_eq!(reviews[0]["event"], "REQUEST_CHANGES");
        assert_eq!(reviews[0]["body"], "Fix both");
        let on = |at: usize| {
            let c = &reviews[0]["comments"][at];
            (c["body"].clone(), c["line"].clone(), c["side"].clone())
        };
        assert_eq!(on(0), (json!("Name it well"), json!(3), json!("RIGHT")));
        assert_eq!(on(1), (json!("And this"), json!(6), json!("LEFT")));

        add_comment(me, "old line 5", "Minor nit");
        me.sees("Inline comments in this review (1)");
        let old_head = seed.projects[1].mrs[0].head_sha.clone();
        let repo = me.sb.path("repos/github");
        let new_head = me.sb.commit(&repo, "late.txt", "late\n", "Author push");
        seed.projects[1].mrs[0].head_sha = new_head;
        forge.reset(seed.clone());
        me.press("Refresh");
        me.sees("The pull request moved since these comments were written.");
        me.goes_into("Review summary");
        me.types("Looks good overall");
        me.press("Approve");
        me.sees_no("Inline comments in this review");
        me.sees("Approved by");
        me.sees("Looks good overall");
        let reviews = sent(forge, "/reviews");
        assert_eq!(reviews.len(), 1);
        assert_eq!(reviews[0]["event"], "APPROVE");
        assert_eq!(reviews[0]["commit_id"], old_head);
        assert_eq!(reviews[0]["body"], "Looks good overall");
        assert_eq!(reviews[0]["comments"][0]["body"], "Minor nit");
    }
);

everywhere!(
    mr_changes_filter_stays_when_files_shrink_and_clears_on_escape,
    |place| {
        let (me, forge, seed) = &mut servers(place, |_| ());
        let old_head = seed.projects[0].mrs[0].head_sha.clone();
        let repo = me.sb.path("repos/gitlab");
        let extra: Vec<_> = (1..=14)
            .map(|n| (format!("part_{n:02}.txt"), format!("part {n}\n")))
            .collect();
        common::write(&repo, extra);
        me.sb.git(&repo, &["add", "-A"]);
        me.sb.git(&repo, &["commit", "-qm", "Many files"]);
        let many_head = me.sb.git(&repo, &["rev-parse", "HEAD"]);
        seed.projects[0].mrs[0].head_sha = many_head;
        forge.reset(seed.clone());

        lists(me);
        me.press("gitlab · !1");
        me.press("Changes");
        me.sees("part_01.txt");
        me.press_field("Find a file");
        me.types("zzz");
        me.sees("No changed file has these words.");
        me.key("escape");
        me.sees("part_01.txt");
        me.sees_no("No changed file has these words.");

        me.press_field("Find a file");
        me.types("part_01");
        me.sees("part_01.txt");
        me.sees_no("part_02.txt");
        seed.projects[0].mrs[0].head_sha = old_head;
        forge.reset(seed.clone());
        me.press("Refresh");
        me.sees("3 files");
        me.sees("No changed file has these words.");
        me.press_field("Find a file");
        me.key("escape");
        me.sees("README.md");
    }
);

everywhere!(
    a_fast_forward_gitlab_project_offers_fast_forward_not_merge_commit,
    |place| {
        let (me, forge, _) = &mut servers(place, |_| ());
        forge.set_merge_method("group/app", "ff");
        forge.set_allow_rebase_merge("owner/app", true);
        lists(me);
        me.press("gitlab · !1");
        me.press("Merge…");
        me.sees("Fast-forward");
        me.sees("Squash");
        me.sees_no("Merge commit");
        me.press("Fast-forward");
        me.press("Merge");
        me.sees("Merged");
        let how = sent(forge, "/merge");
        assert_eq!(how[0]["squash"], false);

        me.goes_to("Merge requests");
        me.press("github · #1");
        me.press("Merge…");
        me.sees("Merge commit");
        me.sees("Rebase");
        me.sees_no("Fast-forward");
        me.press("Cancel");
    }
);
