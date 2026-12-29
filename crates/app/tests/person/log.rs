//! The commits of a repository.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use detached_core::git::testutil::Sandbox;
use detached_forge_fake::Seed;
use gpui_kit::{Modifiers, Role, point, px};

use crate::common;
use crate::hand::{Look, Person, Place, everywhere};

/// `api` with commits of two people on two branches.
fn seed(sb: &Sandbox) -> PathBuf {
    let api = common::pushed(sb, "api");
    let git = |args: &[&str]| _ = sb.git(&api, args);
    std::fs::create_dir(api.join("src")).unwrap();
    sb.commit(&api, "src/old.rs", "one\ntwo\nthree\n", "Add retries");
    sb.commit(
        &api,
        "src/old.rs",
        "one\n2\nthree\n",
        "Mend the second line",
    );
    git(&["mv", "src/old.rs", "src/new.rs"]);
    git(&["rm", "-q", "README.md"]);
    std::fs::write(api.join("notes.txt"), "a\n").unwrap();
    git(&["add", "-A"]);
    let who = "--author=Ann Lee <ann@example.com>";
    git(&["commit", "-qm", "Tidy up", "-m", "Why it was untidy.", who]);
    git(&["checkout", "-qb", "cap"]);
    git(&["commit", "-q", "--allow-empty", "-m", "Cap the delay"]);
    git(&["checkout", "-q", "main"]);
    api
}

fn opens(me: &mut Person) {
    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Log");
    me.sees("Tidy up");
}

fn sha(me: &Person, rev: &str) -> String {
    me.sb.git(&me.sb.path("repos/api"), &["rev-parse", rev])
}

everywhere!(the_log_is_narrowed_by_what_one_types_or_picks, |place| {
    let me = &mut Person::at(place, |sb| _ = seed(sb));
    opens(me);
    me.sees("5 commits");
    let mut only = |field, words: &str, commit| {
        me.press_field(field);
        me.types(words);
        me.sees("1 commit");
        me.sees(commit);
        me.key("secondary-a");
        me.key("backspace");
        me.sees("5 commits");
    };
    only("Text or hash", "UNTIDY", "Tidy up");
    only("Author", "ann", "Tidy up");
    only("Path", "notes.txt", "Tidy up");
    let mended = sha(me, "HEAD~1");
    me.press_field("Text or hash");
    me.types(&mended[..9]);
    me.sees("1 commit");
    me.sees("Mend the second line");
    me.types("no such");
    me.press("Clear filters");
    me.sees("5 commits");
    me.press("All branches");
    me.press_line("HEAD");
    me.sees_no("Cap the delay");
    me.press("HEAD");
    me.press_line("cap");
    me.sees("Cap the delay");
    me.press_field("Author");
    me.types("ann");
    me.sees("1 commit");
    me.goes_to("Home");
    me.goes_to("Repositories");
    me.press("api");
    me.finds_written("ann");
    me.sees("1 commit");
    me.sees("cap");
});

everywhere!(a_commit_tells_what_it_is_and_shows_its_files, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = seed(sb);
        let merge = ["merge", "-q", "--no-ff", "cap", "-m", "Take the cap"];
        sb.git(&api, &merge);
    });
    opens(me);
    me.press("Take the cap");
    me.sees("Parents");
    me.press("Tidy up");
    me.sees("Why it was untidy.");
    me.sees("Ann Lee");
    me.sees("3 files");
    me.sees("renamed");
    me.press("Show branches containing this commit");
    me.sees("main");
    let tidy = sha(me, "HEAD~1");
    me.press(&tidy);
    me.has_copied(&tidy);
    me.press("src/new.rs");
    me.sees("From src/old.rs");
    me.sees("No lines changed");
    me.key("escape");
    me.press("README.md");
    me.sees("hello");
});

everywhere!(commits_are_compared_with_each_other_and_the_disk, |place| {
    let me = &mut Person::at(place, |sb| _ = seed(sb));
    opens(me);
    me.press("Tidy up");
    me.holding(Modifiers::shift(), |me| me.press("Mend the second line"));
    me.sees(" → ");
    me.menu_of("Tidy up");
    me.press("Compare the two");
    me.sees("3 files");
    me.menu_of("Mend the second line");
    me.press("Compare with the working tree");
    me.sees("changed since, in the working tree");
    me.press("notes.txt");
    me.sees("a");
    me.writes("api", "notes.txt", "Written since\n");
    me.sees("Written since");
    me.key("escape");
    me.menu_of("Tidy up");
    me.press("Compare with the working tree");
    me.sees_no("src/new.rs");
    me.writes("api", "src/new.rs", "new\n");
    me.sees("src/new.rs");
});

everywhere!(a_commit_is_checked_out_or_begins_a_branch, |place| {
    let mut server = None;
    let me = &mut Person::at(place, |sb| {
        let api = seed(sb);
        let (user, projects) = ("ann".into(), vec![]);
        let forge = common::forge(sb, Seed { user, projects });
        let page = format!("{}/gitlab/team/api", forge.url());
        sb.git(
            &api,
            &["remote", "set-url", "origin", &format!("{page}.git")],
        );
        server = Some((forge, page));
    });
    let mended = sha(me, "HEAD~1");
    opens(me);
    me.menu_of("Mend the second line");
    me.press("New branch from here…");
    me.sees(&format!("New branch from {}", &mended[..8]));
    me.types("main");
    me.key("enter");
    me.sees("already exists");
    me.key("escape");
    me.menu_of("Mend the second line");
    me.press("New branch from here…");
    // What was typed is kept, and goes with the next word.
    me.finds_written("main");
    me.types("again");
    me.press("Create");
    me.comes_to("it is not checked out", |look| look.buttons("again") == 1);
    me.comes_to_rest();
    assert_eq!(sha(me, "again"), mended);
    me.menu_of("Mend the second line");
    me.press("Open in browser");
    let page = format!("{}/-/commit/{mended}", server.unwrap().1);
    common::wait_until(&mut me.cx, |cx| cx.opened_url().as_ref() == Some(&page));
    me.menu_of("Mend the second line");
    me.press("Copy hash");
    me.has_copied(&mended);
    me.menu_of("Mend the second line");
    me.press("Checkout");
    me.sees(&format!("Checked out {}", &mended[..10]));
    assert_eq!(sha(me, "HEAD"), mended);
});

everywhere!(the_history_of_a_file_and_of_its_lines_is_read, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = seed(sb);
        sb.commit(&api, "src/new.rs", "one\n2\n3\n", "Mend the third line");
    });
    me.goes_to("Repositories");
    me.press("api");
    me.press("src");
    me.press("new.rs");
    me.finds_written("one\n2\n3");
    me.key("down");
    me.key("shift-end");
    me.key("shift-f10");
    me.press("Show history for selected lines");
    me.sees("Lines 2–2");
    me.sees("Mend the second line");
    me.sees_no("Mend the third line");
    me.press("Mend the second line");
    me.press("old.rs");
    me.sees("1 of 1");

    let tree_menu = |me: &mut Person, name: &str| {
        let mut was = None;
        let at = me.until(&format!("no {name:?} in the tree"), |look| {
            let row = look.things.iter().find(|e| {
                e.visible() && e.role() == Some(Role::TreeItem) && e.label() == Some(name)
            })?;
            let at = row.bounds().center();
            (was.replace(at) == Some(at)).then_some(at)
        });
        me.clicks(at, true);
    };

    me.press_tab("Files");
    tree_menu(me, "new.rs");
    me.press("File history");
    me.sees("Add retries");
    me.sees("Mend the second line");
    me.sees("Tidy up");
    me.sees("Mend the third line");
    me.press_field("Path");
    me.key("secondary-a");
    me.key("backspace");
    me.sees("Cap the delay");

    let api = me.sb.path("repos/api");
    me.sb.git(&api, &["mv", "src/new.rs", "src/newer.rs"]);
    me.press_tab("Files");
    me.sees("newer.rs");
    common::wait_until(&mut me.cx, |cx| {
        cx.read(|cx| {
            let w = kernel::workspace::Workspace::get(cx);
            w.repos().iter().any(|r| {
                kernel::repo::Repo::get(cx, &r.path)
                    .and_then(|r| r.status())
                    .is_some_and(|s| {
                        s.changes
                            .iter()
                            .any(|c| c.path == "src/newer.rs" && c.orig_path.is_some())
                    })
            })
        })
    });
    tree_menu(me, "newer.rs");
    me.press("File history");
    me.sees("Add retries");
    me.sees_no("Cap the delay");
});

/// A lost line leaves nothing on the screen that says so once it is back.
#[test]
fn a_commit_is_read_once_the_line_is_back() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = seed(sb));
    opens(me);
    me.loses_the_line();
    me.press("Tidy up");
    me.press_field("Text or hash");
    me.types("tidy");
    me.sees("Home cannot be reached now");
    me.sb
        .git(&me.sb.path("repos/api"), &["branch", "meanwhile"]);
    me.has_the_line_again();
    me.sees("Why it was untidy.");
    me.sees("1 commit");
    me.press("All branches");
    me.press_line("meanwhile");
    me.sees("Tidy up");
}

#[test]
fn a_long_log_is_walked_with_the_keys() {
    let me = &mut Person::at(Place::Here, |sb| {
        let api = sb.path("repos/api");
        std::fs::create_dir(&api).unwrap();
        sb.git(&api, &["init", "-q"]);
        let mut all = String::new();
        for n in 1..=1200 {
            let who = "committer Ann <ann@example.com>";
            let at = 1_700_000_000 + n;
            let says = format!("data <<END\nStep {n}\nEND\n\n");
            write!(all, "commit refs/heads/main\n{who} {at} +0000\n{says}").unwrap();
        }
        let mut git = Command::new(sb.state.env().git);
        let git = git.args(["fast-import", "--quiet"]).current_dir(&api);
        let mut git = git.stdin(Stdio::piped()).spawn().unwrap();
        git.stdin.take().unwrap().write_all(all.as_bytes()).unwrap();
        assert!(git.wait().unwrap().success());
    });
    let picked = |look: &Look| {
        let some = look.things.iter().filter(|e| e.selected() == Some(true));
        let some = some.filter(|e| e.visible()).filter_map(|e| e.label());
        some.filter(|l| l.starts_with("Step"))
            .map(String::from)
            .collect::<Vec<_>>()
    };
    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Log");
    me.sees("1,200 commits");
    // A narrow one has the commit under the list.
    me.sizes(760., 700.);
    me.press("Step 1190");
    for _ in 0..30 {
        me.key("down");
    }
    me.comes_to("it went out of sight", |l| picked(l) == ["Step 1160"]);
    let api = me.sb.path("repos/api");
    me.sb
        .git(&api, &["commit", "-q", "--allow-empty", "-m", "Latest"]);
    me.sees("1,201 commits");
    me.key("up");
    me.comes_to("another is picked", |l| picked(l) == ["Step 1161"]);
}

everywhere!(a_commit_that_is_gone_leaves_another_picked, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = seed(sb);
        sb.git(&api, &["branch", "-qD", "cap"]);
    });
    opens(me);
    me.press("Tidy up");
    me.sees("Why it was untidy.");
    let api = me.sb.path("repos/api");
    me.sb.git(
        &api,
        &["commit", "-q", "--amend", "-m", "Tidy", "-m", "Said anew."],
    );
    me.sees("Said anew.");
});

everywhere!(a_repository_without_commits_or_a_page_says_so, |place| {
    let me = &mut Person::at(place, |sb| {
        common::repo(sb, "api");
        let at = sb.path("repos/new");
        std::fs::create_dir(&at).unwrap();
        sb.git(&at, &["init", "-q"]);
    });
    me.goes_to("Repositories");
    me.press("new");
    me.press_tab("Log");
    me.sees("No commits yet.");
    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Log");
    me.menu_of("initial");
    me.press("Open in browser");
    me.sees("No web page is known for this repository");
});

everywhere!(the_log_updates_when_another_branch_advances, |place| {
    let mut wt = PathBuf::new();
    let me = &mut Person::at(place, |sb| {
        let api = seed(sb);
        sb.git(&api, &["push", "-q", "origin", "cap"]);
        sb.git(&api, &["fetch", "-q"]);
        wt = sb.path("cap-wt");
        let at = wt.display().to_string();
        sb.git(&api, &["worktree", "add", "-q", &at, "cap"]);
        let peer = sb.path("peer");
        let bare = sb.path("api.git").display().to_string();
        sb.git(
            sb.dir.path(),
            &["clone", "-q", &bare, &peer.display().to_string()],
        );
        sb.git(&peer, &["checkout", "-q", "cap"]);
        sb.git(
            &peer,
            &["commit", "-q", "--allow-empty", "-m", "Fetched on cap"],
        );
        sb.git(&peer, &["push", "-q", "origin", "cap"]);
    });
    opens(me);
    me.sees("Cap the delay");
    me.orders("Fetch");
    me.sees("Fetched on cap");
    me.press("All branches");
    me.press_line("cap");
    me.sb.git(
        &wt,
        &["commit", "-q", "--allow-empty", "-m", "Worktree on cap"],
    );
    me.sees("Worktree on cap");
});

#[test]
fn quick_look_keeps_inline_keys_and_steps_by_identity() {
    let me = &mut Person::at(Place::Here, |sb| _ = seed(sb));
    opens(me);
    me.press("Tidy up");
    me.sees("Why it was untidy.");
    me.key("space");
    me.sees("1 of 1");
    for field in ["secondary-l", "secondary-f"] {
        me.key(field);
        for key in ["j", "k", "space"] {
            me.key(key);
        }
        me.finds_written("jk ");
        me.sees("Why it was untidy.");
        me.key("escape");
    }

    let api = me.sb.path("repos/api");
    me.sb
        .git(&api, &["commit", "-q", "--allow-empty", "-m", "Newer"]);
    me.sees("6 commits");
    me.press("Next");
    me.key("escape");
    me.sees_no("Open in a tab");
    me.sees("src/old.rs");
    me.sees_no("Why it was untidy.");

    me.menu_of("Mend the second line");
    me.press("Compare with the working tree");
    me.press("notes.txt");
    me.key("space");
    me.sees("Open in a tab");
    std::fs::remove_file(api.join("notes.txt")).unwrap();
    me.sees("2 files changed since, in the working tree");
    me.press("Next");
    me.key("escape");
    me.comes_to("README.md is not picked", |look| {
        let mut files = look
            .things
            .iter()
            .filter(|e| e.label() == Some("README.md"));
        files.any(|e| e.selected() == Some(true))
    });
}

#[test]
fn a_long_log_keeps_its_place_when_new_commits_arrive() {
    let me = &mut Person::at(Place::Here, |sb| {
        let api = common::repo(sb, "api");
        let mut all = String::new();
        for n in 1..=1500 {
            let who = format!("Ann <ann@example.com> {} +0000", 1_700_000_000 + n);
            let says = format!("data <<END\nStep {n}\nEND\n\n");
            write!(all, "commit refs/heads/long\ncommitter {who}\n{says}").unwrap();
        }
        let mut git = Command::new(sb.state.env().git);
        let git = git.args(["fast-import", "--quiet"]).current_dir(&api);
        let mut git = git.stdin(Stdio::piped()).spawn().unwrap();
        git.stdin.take().unwrap().write_all(all.as_bytes()).unwrap();
        assert!(git.wait().unwrap().success());
        sb.git(&api, &["checkout", "-q", "long"]);
    });
    // The step on top, and how high it stands.
    let top = |me: &mut Person| {
        let look = me.stands_still();
        let steps = look.things.iter().filter(|e| e.visible()).filter_map(|e| {
            let step = e.label()?.strip_prefix("Step ")?;
            Some((e.bounds().top(), step.to_owned()))
        });
        steps.min_by(|a, b| a.0.partial_cmp(&b.0).unwrap()).unwrap()
    };
    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Log");
    me.sees("Step 1495");
    let at = me.place_of("Step 1495");
    for _ in 0..5 {
        me.rolls(at, point(px(0.), px(-6_000.)));
    }
    let before = top(me);
    assert!(before.1.parse::<usize>().unwrap() < 900, "{before:?}");
    let api = me.sb.path("repos/api");
    me.sb
        .git(&api, &["commit", "-q", "--allow-empty", "-m", "Newer"]);
    me.sees("1,502 commits");
    assert_eq!(top(me), before);
}

#[test]
fn commits_that_a_filter_hides_are_no_longer_picked() {
    let me = &mut Person::at(Place::Here, |sb| _ = seed(sb));
    opens(me);
    let more = me.cx.read(Modifiers::secondary_key);
    me.press("Cap the delay");
    me.holding(more, |me| me.press("Tidy up"));
    me.press("All branches");
    me.press_line("HEAD");
    me.sees_no("Cap the delay");
    me.menu_of("Tidy up");
    assert_eq!(me.stands_still().buttons("Compare the two"), 0);
    me.key("escape");

    me.press("Mend the second line");
    me.press_field("Text or hash");
    me.types("untidy");
    me.sees("1 commit");
    assert_eq!(me.stands_still().buttons("Close commit details"), 0);
}

#[test]
fn commits_are_ranged_with_the_keyboard() {
    let me = &mut Person::at(Place::Here, |sb| {
        let api = common::pushed(sb, "api");
        for n in 1..=3 {
            sb.commit(&api, "a.txt", &n.to_string(), &format!("Step {n}"));
        }
    });
    let picked = |look: &Look| {
        let some = look.things.iter().filter(|e| e.selected() == Some(true));
        let some = some
            .filter_map(|e| e.label())
            .filter(|l| l.starts_with("Step"));
        some.map(String::from).collect::<Vec<_>>()
    };
    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Log");
    me.press("Step 3");
    for (key, all) in [
        ("shift-down", &["Step 3", "Step 2"][..]),
        ("shift-down", &["Step 3", "Step 2", "Step 1"]),
        ("shift-up", &["Step 3", "Step 2"]),
        ("down", &["Step 1"]),
    ] {
        me.key(key);
        me.comes_to(&format!("{key} does not pick {all:?}"), |l| {
            picked(l) == all
        });
    }
}

#[test]
fn a_diff_in_the_log_keeps_its_keys_after_visiting_files() {
    let lines = |a: &str, b: &str| -> String {
        (1..=200)
            .map(|n| match n {
                5 => format!("{a}\n"),
                180 => format!("{b}\n"),
                _ => format!("line {n}\n"),
            })
            .collect()
    };
    let me = &mut Person::at(Place::Here, |sb| {
        let api = common::pushed(sb, "api");
        sb.commit(&api, "work.txt", &lines("old 5", "old 180"), "Begin");
        sb.commit(&api, "work.txt", &lines("new 5", "new 180"), "Change two");
    });
    me.goes_to("Repositories");
    me.press("api");
    me.press("work.txt");
    me.finds_written("new 5");
    me.press_tab("Log");
    me.press("Change two");
    me.press("work.txt");
    me.sees("1 of 2");

    // Returning to Files: Cmd+L goes to Files, not the hidden Log diff.
    me.press_tab("Files");
    me.finds_written("new 5");
    me.key("secondary-l");
    me.types("180");
    assert!(
        me.stands_still().holds("180"),
        "Go to line did not open in Files"
    );
    me.key("enter");
    me.key("shift-end");
    me.key("secondary-c");
    me.has_copied("new 180");

    // Another file raises Viewer's handlers; returning to Log must still run diff keys.
    me.press("README.md");
    me.sees("hello");
    me.press_tab("Log");
    me.sees("1 of 2");
    me.key("f7");
    assert!(
        me.stands_still().says("2 of 2"),
        "F7 did not step the Log diff"
    );
    me.key("shift-f7");
    me.sees("1 of 2");
    me.key("secondary-l");
    me.types("178");
    assert!(
        me.stands_still().holds("178"),
        "Go to line did not open in Log diff"
    );
    me.key("enter");
    me.sees("new 180");
    me.key("n");
    me.sees("2 of 2");
    me.key("p");
    me.sees("1 of 2");
}

everywhere!(a_commit_range_names_its_ends, |place| {
    let me = &mut Person::at(place, |sb| _ = seed(sb));
    opens(me);
    let tidy = sha(me, "HEAD");
    let add = sha(me, "HEAD~2");
    let more = me.cx.read(Modifiers::secondary_key);
    me.press("Tidy up");
    me.holding(more, |me| me.press("Add retries"));
    me.sees(&format!("From {} to {}", &add[..8], &tidy[..8]));
    me.sees_no("2 commits");
});

#[test]
fn commit_details_branches_and_load_errors_can_be_retried() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = seed(sb));
    opens(me);
    me.press("Tidy up");
    me.sees("Why it was untidy.");

    me.loses_the_line();
    me.press("Show branches containing this commit");
    me.comes_to("Branches error did not stay retryable", |look| {
        look.called("Show branches containing this commit")
            .into_iter()
            .any(|e| {
                e.disabled() != Some(true)
                    && e.description()
                        .is_some_and(|d| d.contains("Home cannot be reached now"))
            })
    });
    me.has_the_line_again();
    me.press("Show branches containing this commit");
    me.sees("main");

    me.loses_the_line();
    me.press("Mend the second line");
    me.sees("Home cannot be reached now");
    me.sees("Try again");
    me.has_the_line_again();
    me.sees("src/old.rs");
}

#[test]
fn modified_navigation_keys_pass_through_log_and_commit_details() {
    let me = &mut Person::at(Place::Here, |sb| {
        _ = seed(sb);
        crate::past::mission(sb, "web");
    });
    opens(me);
    me.press("Tidy up");
    me.sees("Why it was untidy.");

    // Modified Space and Alt+Down in the commit list pass through instead of acting on commits.
    me.key("shift-space");
    assert_eq!(me.stands_still().times("Open in a tab"), 0);
    me.key("alt-down");
    me.sees("web · topic-web");

    // Modified Space, Cmd/Ctrl+Down, and Alt+Down in commit details pass through too.
    opens(me);
    me.press("notes.txt");
    me.key("shift-space");
    assert_eq!(me.stands_still().times("Open in a tab"), 0);
    me.key("secondary-down");
    let look = me.stands_still();
    assert!(
        look.things
            .iter()
            .any(|e| e.label() == Some("notes.txt") && e.selected() == Some(true)),
        "{}",
        look.describe()
    );
    me.key("alt-down");
    me.sees("web · topic-web");
}
