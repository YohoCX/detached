//! What a repository changed, file by file and line by line.

use std::fs;
use std::path::PathBuf;

use detached_core::git::runner::{Kind, Opts, run};
use detached_core::git::testutil::Sandbox;

use gpui_kit::test::ElementSnapshot;

use crate::common;
use crate::common::mission::topic;
use crate::hand::{Look, Person, Place, everywhere};
use crate::past;

/// A picture of one dot.
fn dot(color: [u8; 3]) -> Vec<u8> {
    [b"P6\n1 1\n255\n", &color[..]].concat()
}

fn numbers(changed: &[usize]) -> String {
    let line = |n| match changed.contains(&n) {
        true => format!("number {n} changed\n"),
        false => format!("number {n}\n"),
    };
    (1..=200).map(line).collect()
}

/// `api` on the branch `work`, over `main`, with a commit of its own and more not committed.
fn seed(sb: &Sandbox) -> PathBuf {
    let api = common::pushed(sb, "api");
    let git = |args: &[&str]| _ = sb.git(&api, args);
    fs::write(api.join("dot.ppm"), dot([255, 0, 0])).unwrap();
    let files = [
        ("gone.txt", "gone\n".into()),
        ("long.txt", numbers(&[])),
        ("old.txt", "one\ntwo\nthree\nfour\n".into()),
    ];
    common::write(&api, files);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "Begin"]);
    git(&["tag", "v1"]);
    git(&["checkout", "-qb", "work"]);
    sb.commit(&api, "first.txt", "first\n", "First");
    git(&["branch", "middle"]);
    git(&["mv", "old.txt", "new.txt"]);
    fs::remove_file(api.join("gone.txt")).unwrap();
    fs::write(api.join("dot.ppm"), dot([0, 0, 255])).unwrap();
    let files = [
        ("long.txt", &*numbers(&[5, 150])),
        ("part_10.txt", "ten\n"),
        ("part_2.txt", "two\n"),
    ];
    common::write(&api, files);
    api
}

fn opens(me: &mut Person) {
    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Changes");
}

everywhere!(changes_say_what_became_of_each_file, |place| {
    let me = &mut Person::at(place, |sb| _ = seed(sb));
    opens(me);
    me.sees_over("gone.txt", "long.txt");
    me.sees_over("part_2.txt", "part_10.txt");
    let says = |me: &mut Person, file: &str, words: &str| {
        me.press(file);
        me.sees(words);
    };
    says(me, "gone.txt", "gone.txt, 0 added, 1 removed");
    says(me, "long.txt", "long.txt, 2 added, 2 removed");
    says(me, "new.txt", "api / new.txt, was old.txt");
    says(me, "dot.ppm", "Before");
    me.sees("Now");
    me.key("j");
    me.sees("gone.txt, 0 added, 1 removed");
    me.key("k");
    me.sees("Before");
    me.key("escape");
    me.sees_no("Before");
});

everywhere!(changes_are_since_where_one_says, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = seed(sb);
        let tree = sb.git(&api, &["rev-parse", "HEAD^{tree}"]);
        let alone = sb.git(&api, &["commit-tree", &tree, "-m", "Alone"]);
        sb.git(&api, &["tag", "alone", &alone]);
    });
    opens(me);
    me.sees("part_2.txt");
    me.sees_no("first.txt");
    me.press("Against main");
    me.sees("first.txt");
    let with = |me: &mut Person, typed: &str| {
        me.press("Compare with another branch or commit");
        me.types(typed);
    };
    with(me, "nowhere");
    me.sees("There is no nowhere here");
    me.cannot("Compare with nowhere");
    me.key("escape");
    with(me, "alone");
    me.sees("alone has no commit in common with the work");
    me.key("escape");
    with(me, "middle");
    me.press_line("middle");
    me.sees("Against middle");
    me.sees_no("first.txt");
    with(me, "v1");
    me.press_line("Compare with v1");
    me.sees("Against v1");
    me.sees("first.txt");
    me.writes("api", "later.txt", "later\n");
    me.sees("later.txt");
});

everywhere!(a_diff_is_walked_and_shown_in_one_column_or_two, |place| {
    let me = &mut Person::at(place, |sb| _ = seed(sb));
    me.sizes(1600., 900.);
    opens(me);
    me.press("long.txt");
    me.sees("number 5 changed");
    me.key("f7");
    me.sees("number 150 changed");
    me.key("f7");
    me.sees("number 5 changed");
    me.press("Open in a tab of its own");
    me.sees("1 of 2");
    me.key("shift-f7");
    me.sees("2 of 2");
    me.sees("number 150 changed");
    me.writes("api", "long.txt", &numbers(&[5, 150, 152]));
    me.sees("number 152 changed");
    me.sees("2 of 3");
    let columns = |me: &mut Person, line, n| {
        me.comes_to(&format!("not {n} columns"), |look| {
            let same = |e: &&ElementSnapshot| e.label() == Some(line);
            look.things.iter().filter(same).count() == n
        });
    };
    columns(me, "number 149", 2);
    me.press("Unified");
    columns(me, "number 149", 1);
    me.restarts();
    opens(me);
    me.press("long.txt");
    me.press("Open in a tab of its own");
    columns(me, "number 7", 1);
});

everywhere!(changes_that_cannot_be_read_say_why, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| of = Some(topic(sb, &["api", "web"])));
    let tree = &of.unwrap().trees[1];
    me.press("Retry payments");
    me.press_tab("Changes");
    me.sees("Against main");
    let index = me.sb.git(tree, &["rev-parse", "--git-path", "index"]);
    let index = tree.join(index);
    let was = fs::read(&index).unwrap();
    fs::write(&index, "broken").unwrap();
    me.sees("web: ");
    fs::write(&index, was).unwrap();
    me.tries("Try again");
    me.sees_no("web: ");
    let back = |look: &Look| look.called("src/retry.rs").len() == 2;
    me.comes_to("its changes are not back", back);
});

everywhere!(a_file_that_conflicts_shows_both_sides, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = common::pushed(sb, "api");
        sb.git(&api, &["checkout", "-qb", "side"]);
        sb.commit(&api, "README.md", "side\n", "Side");
        sb.git(&api, &["checkout", "-q", "main"]);
        sb.commit(&api, "README.md", "main\n", "Main");
        // Exits 1 on the conflict.
        let merge = ["merge", "side"];
        run(&sb.state.env(), &api, &merge, Kind::Write, Opts::default()).unwrap();
    });
    opens(me);
    me.sees("conflict");
    me.press("README.md");
    me.sees("It has conflicts to resolve.");
    me.press("Open it");
    me.sees("This file has merge conflicts.");
    me.finds_written(">>>>>>> side");
});

everywhere!(a_conflict_says_what_there_is_to_decide, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = common::pushed(sb, "api");
        let on = |branch: &str, svg: &str| {
            sb.git(&api, &["checkout", "-q", "-B", branch, "main"]);
            sb.commit(&api, "drawn.svg", &format!("<svg>{svg}</svg>\n"), "Draw");
        };
        sb.commit(&api, "left.txt", "one\n", "Leave");
        on("side", "side");
        sb.commit(&api, "left.txt", "two\n", "Change");
        on("work", "work");
        sb.git(&api, &["rm", "-q", "left.txt"]);
        sb.git(&api, &["commit", "-qm", "Delete"]);
        // Exits 1 on the conflicts.
        let merge = ["merge", "side"];
        run(&sb.state.env(), &api, &merge, Kind::Write, Opts::default()).unwrap();
    });
    opens(me);
    me.press("drawn.svg");
    me.sees("It has conflicts to resolve.");
    me.press("left.txt");
    me.sees("One side changed it and the other deleted it.");
    me.press("Open it");
    me.sees("One side changed this file and the other deleted it.");
});

everywhere!(a_change_of_no_line_is_said_in_words, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = common::pushed(sb, "api");
        sb.commit(&api, "run.sh", "echo\n", "Run");
        sb.git(&api, &["update-index", "--chmod=+x", "run.sh"]);
        common::write(&api, [("empty.txt", "")]);
    });
    opens(me);
    me.press("empty.txt");
    me.sees("A new empty file.");
    me.press("run.sh");
    me.sees("Only its mode or line endings changed");
    me.press("Open in a tab of its own");
    me.sees("No lines changed");
});

everywhere!(
    a_line_that_reads_as_a_head_or_differs_in_its_ending,
    |place| {
        let me = &mut Person::at(place, |sb| {
            let api = common::pushed(sb, "api");
            sb.commit(&api, "odd.txt", "last\r\nsame\n-- /dev/null\n", "Odd");
            common::write(&api, [("odd.txt", "last\nsame\n")]);
        });
        me.sizes(1600., 900.);
        opens(me);
        me.press("odd.txt");
        me.press("Open in a tab of its own");
        me.press("Split");
        me.comes_to("not two columns", |look| {
            look.things
                .iter()
                .filter(|e| e.label() == Some("same"))
                .count()
                == 2
        });
        me.press("Unified");
        me.sees("Ends with LF");
    }
);

/// What one saw last stays while the machine is away.
#[test]
fn changes_stay_while_their_machine_is_away() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = seed(sb));
    opens(me);
    me.press("long.txt");
    me.sees("number 5 changed");
    me.loses_the_line();
    me.sees("Reconnecting to Home");
    me.sees("number 5 changed");
    me.sees("part_2.txt");
    me.writes("api", "later.txt", "later\n");
    me.has_the_line_again();
    me.sees("later.txt");
}

everywhere!(changed_files_open_beside_each_other, |place| {
    let me = &mut Person::at(place, |sb| _ = topic(sb, &["api", "web"]));
    me.sizes(1500., 900.);
    let tree = me.tree("retry");
    for n in [1, 2, 3] {
        fs::write(tree.join(format!("part_{n}.txt")), "new\n").unwrap();
    }
    me.press("Retry payments");
    me.shows_the_panel();
    me.press_tab("Changes");
    me.sees("part_3.txt");
    let tabs = |me: &mut Person, want: &[&str]| {
        me.comes_to(&format!("the tabs are not {want:?}"), |look| {
            let is = |e: &&ElementSnapshot| e.label().is_some_and(|l| l.starts_with("part_"));
            let mut all: Vec<_> = (look.things.iter())
                .filter(|e| e.role() == Some(gpui_kit::Role::Tab))
                .filter(is)
                .collect();
            all.sort_by_key(|e| e.bounds().origin.x);
            all.iter()
                .filter_map(|e| e.label())
                .eq(want.iter().copied())
        });
    };
    me.press("part_1.txt");
    tabs(me, &["part_1.txt"]);
    me.press("part_2.txt");
    tabs(me, &["part_2.txt"]);
    me.press_twice("part_1.txt");
    me.press("part_3.txt");
    tabs(me, &["part_1.txt", "part_3.txt"]);
    me.press("Hide the list");
    me.sees_no("part_2.txt");
    me.drags_to("part_3.txt", "part_1.txt");
    tabs(me, &["part_3.txt", "part_1.txt"]);
    me.press("Close part_1.txt");
    me.press("Close part_3.txt");
    tabs(me, &[]);
});

everywhere!(a_file_is_compared_with_what_was_committed, |place| {
    let me = &mut Person::at(place, |sb| _ = seed(sb));
    me.goes_to("Repositories");
    me.press("api");
    me.press("new.txt");
    me.key("secondary-d");
    me.sees("new.txt (diff)");
    me.sees("From old.txt · HEAD ↔ Working tree");
});

everywhere!(a_changed_file_is_opened_copied_and_followed_back, |place| {
    let me = &mut Person::at(place, |sb| _ = seed(sb));
    opens(me);
    me.menu_of("long.txt");
    me.press("Copy path");
    me.has_copied("long.txt");
    me.menu_of("long.txt");
    me.press("Edit");
    me.finds_written("number 5 changed");
    me.press_tab("Changes");
    me.menu_of("long.txt");
    me.press("File history");
    me.sees("1 commit");
    me.sees("Begin");
});

everywhere!(
    without_a_main_branch_one_says_what_to_compare_with,
    |place| {
        let me = &mut Person::at(place, |sb| {
            let api = common::repo(sb, "api");
            sb.git(&api, &["branch", "-m", "trunk"]);
        });
        opens(me);
        me.press("Against the base");
        me.sees("api: no default branch found");
        me.press("Compare with another branch or commit");
        me.press_line("trunk");
        me.sees("Nothing has changed yet.");
        me.sees_no("no default branch found");
    }
);

everywhere!(
    from_a_file_that_was_committed_one_goes_to_those_beside_it,
    |place| {
        let me = &mut Person::at(place, |sb| _ = seed(sb));
        opens(me);
        let commits = |me: &mut Person, file: &str| {
            let api = me.sb.path("repos/api");
            me.sb.git(&api, &["add", file]);
            me.sb.git(&api, &["commit", "-qm", "Keep it", "--", file]);
            let row = |e: &ElementSnapshot| {
                e.role() == Some(gpui_kit::Role::ListItem) && e.label() == Some(file)
            };
            let gone = |look: &Look| !look.things.iter().any(row);
            me.comes_to("it is still in the list", gone);
        };
        me.press("part_2.txt");
        me.sees("api / part_2.txt");
        commits(me, "part_2.txt");
        me.key("j");
        me.sees("api / part_10.txt");
        commits(me, "part_10.txt");
        me.key("k");
        me.sees("api / new.txt, was old.txt");
    }
);

#[test]
fn j_and_k_from_a_gone_file_step_into_the_next_repository() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        let topic = topic(sb, &["api", "web"]);
        common::write(&topic.trees[0], [("y.txt", "y\n"), ("z.txt", "z\n")]);
        common::write(&topic.trees[1], [("first.txt", "1\n"), ("last.txt", "2\n")]);
        of = Some(topic);
    });
    let [api, web] = &of.unwrap().trees[..] else {
        panic!("two worktrees");
    };
    me.sizes(1600., 900.);
    me.press("Retry payments");
    me.shows_the_panel();
    me.press_tab("Changes");
    me.press("Uncommitted");
    let commits = |me: &mut Person, tree: &std::path::Path, file: &str| {
        me.sb.git(tree, &["add", file]);
        me.sb.git(tree, &["commit", "-qm", "Keep it", "--", file]);
        me.comes_to("it is still in the list", |look| {
            let row = |e: &&ElementSnapshot| e.role() == Some(gpui_kit::Role::ListItem);
            !(look.things.iter().filter(row)).any(|e| e.label() == Some(file))
        });
    };
    me.press("z.txt");
    me.sees("api / z.txt");
    commits(me, api, "z.txt");
    me.key("j");
    me.sees("web / first.txt");
    commits(me, web, "first.txt");
    me.key("k");
    me.sees("api / y.txt");
}

#[test]
fn edit_from_a_removed_line_opens_the_file_at_its_new_place() {
    let lines = |of: &str, from: usize, to: usize| -> String {
        (from..=to).map(|n| format!("{of} {n}\n")).collect()
    };
    let me = &mut Person::at(Place::Here, |sb| {
        let api = common::pushed(sb, "api");
        sb.commit(&api, "shifted.txt", &lines("old", 1, 30), "Begin");
        let text = lines("added", 1, 15) + &lines("old", 1, 4) + &lines("old", 6, 30);
        fs::write(api.join("shifted.txt"), text).unwrap();
    });
    me.sizes(1600., 900.);
    opens(me);
    me.press("shifted.txt");
    me.press("Select old line 5");
    me.press("Edit");
    me.finds_written("old 6");
    me.stands_still();
    me.key("shift-end");
    me.key("secondary-c");
    me.has_copied("old 6");
}
everywhere!(
    a_diff_says_which_file_it_is_of_while_the_next_is_read,
    |place| {
        let me = &mut Person::at(place, |sb| {
            let api = seed(sb);
            fs::write(api.join("first.txt"), "first words\n").unwrap();
            fs::write(api.join("second.txt"), "second words\n").unwrap();
        });
        opens(me);
        me.press("first.txt");
        me.sees("api / first.txt");
        me.sees_no("Reading");
        let held = me.work_waits();
        me.press("second.txt");
        me.sees("Reading second.txt…");
        me.sees("api / first.txt");
        drop(held);
        me.sees("api / second.txt");
        me.sees_no("Reading");
    }
);

everywhere!(
    changes_name_their_base_branch_and_keep_to_the_shown_repositories,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let docs = common::repo(sb, "docs");
            sb.git(&docs, &["branch", "-m", "master"]);
            sb.git(&docs, &["switch", "-qc", "work"]);
            sb.commit(&docs, "note.txt", "note\n", "Note");
            let topic = topic(sb, &["api", "web"]);
            let ws = common::mission::workspace(sb);
            let (_, empty) = detached_core::sessions::new_mission(&sb.state, Some(&ws)).unwrap();
            detached_core::sessions::rename(&sb.state, &ws, &empty.id, "Empty mission").unwrap();
            // With so many files the mission lists its repositories instead.
            for n in 10..22 {
                fs::write(topic.trees[0].join(format!("new_{n}.rs")), "one\n").unwrap();
            }
            of = Some(topic);
        });
        let topic = of.unwrap();
        me.goes_to("Repositories");
        me.press("docs");
        me.press_tab("Changes");
        me.sees("Against master");
        assert_eq!(me.stands_still().times("Against main"), 0);

        me.goes_to("Retry payments");
        me.sees("2 repositories, 14 files");
        let at = ["rev-parse", "--path-format=absolute", "--git-path", "index"];
        let index = me.sb.git(&topic.trees[1], &at);
        let was = fs::read(&index).unwrap();
        fs::write(&index, "broken").unwrap();
        me.press_tab("Changes");
        me.sees("web: ");
        me.press_tab("Mission");
        me.press("api");
        me.sees("Show the other repositories");
        assert_eq!(me.stands_still().times("web: "), 0);
        me.press("Compare with another branch or commit");
        me.sees("Compare api with");
        me.key("escape");
        fs::write(&index, was).unwrap();

        me.goes_to("Empty mission");
        me.key("secondary-3");
        me.sees("Nothing has changed yet.");
        assert!(
            me.stands_still()
                .called("Compare with another branch or commit")
                .is_empty()
        );

        if place == Place::Here {
            let scope = kernel::calls::Scope::remote("ghost".into(), "ws".into(), || async {
                Err(detached_core::error::Error::Other("offline".into()))
            });
            me.cx.update(|_, cx| {
                kernel::workspace::Workspace::global(cx)
                    .update(cx, |w, cx| w.open_scope(scope, cx));
            });
            me.stands_still();
            me.cx.update(|window, cx| {
                detached_app::pages::open(detached_app::pages::MISSION, window, cx);
                detached_app::panel::open_tool("changes", window, cx);
            });
            me.sees("Reading the changes…");
            assert_eq!(me.stands_still().times("Nothing has changed yet."), 0);
        }
    }
);

everywhere!(changes_show_a_worktree_and_keep_what_is_open, |place| {
    let me = &mut Person::at(place, |sb| {
        for name in ["api", "docs"] {
            let (_, tree) = past::mission(sb, name);
            std::fs::write(tree.join(format!("{name}.txt")), "new\n").unwrap();
        }
        let api = sb.path("repos/api");
        let side = sb.path("side").display().to_string();
        sb.git(&api, &["worktree", "add", "-qb", "side", &side]);
        std::fs::write(sb.path("side/loose.txt"), "loose\n").unwrap();
    });
    me.goes_to("api work");
    me.shows_the_panel();
    me.press_tab("Changes");
    me.press("api.txt");
    me.sees("Close api.txt");
    me.goes_to("docs work");
    me.sees_no("Close api.txt");
    me.goes_to("api work");
    me.sees("Close api.txt");

    me.goes_to("Repositories");
    me.press_by("api", "2 worktrees");
    me.press("side");
    me.press_tab("Changes");
    me.sees("loose.txt");
});

everywhere!(
    a_comparison_chosen_in_changes_leaves_the_mission_alone,
    |place| {
        let me = &mut Person::at(place, |sb| _ = topic(sb, &["api"]));
        me.press("Retry payments");
        me.sees("1 file");
        me.press_tab("Changes");
        me.sees("src/retry.rs");
        me.press("Compare with another branch or commit");
        me.types("HEAD");
        me.press_line("Compare with HEAD");
        me.sees("Nothing has changed yet.");
        me.press_tab("Mission");
        me.sees("1 file");
        me.sees("src/retry.rs");
        me.press("What to do with the changes");
        me.press("Open merge request…");
        me.sees("New merge request");
        me.press("Cancel");
        me.press_tab("Changes");
        me.sees("Against HEAD");
        me.sees("Nothing has changed yet.");
    }
);

everywhere!(
    seen_ticks_follow_each_comparison_and_clear_when_a_file_changes,
    |place| {
        let words = "Mend it\nfake: in api; write a.txt one; say Mended";
        let me = &mut crate::work::begins_over(place, words, "{}", |sb, api| {
            fs::write(api.join("dot.ppm"), dot([255, 0, 0])).unwrap();
            sb.commit(api, "note.txt", "old\n", "Base");
            sb.git(api, &["add", "dot.ppm"]);
            sb.git(api, &["commit", "-qm", "Dot"]);
            sb.git(api, &["push", "-q", "origin", "main"]);
        });
        me.sizes(1600., 900.);
        me.sees("Mended");
        let tree = me.tree("feature/mission");
        fs::write(tree.join("note.txt"), "one\n").unwrap();
        fs::write(tree.join("dot.ppm"), dot([0, 0, 255])).unwrap();
        me.shows_the_panel();
        me.press_tab("Changes");
        me.sees("note.txt");

        let is_seen = |look: &Look, file: &str, want: bool| {
            let button = if want {
                "Mark as not seen"
            } else {
                "Mark as seen"
            };
            let row = look
                .things
                .iter()
                .find(|e| e.role() == Some(gpui_kit::Role::ListItem) && e.label() == Some(file));
            row.is_some_and(|row| {
                look.things
                    .iter()
                    .any(|e| e.path().starts_with(row.path()) && e.label() == Some(button))
            })
        };

        me.press("Last turn");
        me.sees("a.txt");
        me.press("a.txt");
        me.sees("api / a.txt");
        me.comes_to("a.txt is not ticked in Last turn", |l| {
            is_seen(l, "a.txt", true)
        });
        me.key("escape");
        me.press("Against main");
        me.sees("a.txt");
        assert!(is_seen(&me.stands_still(), "a.txt", false));

        me.press("note.txt");
        me.sees("api / note.txt");
        me.comes_to("note.txt is not ticked", |l| is_seen(l, "note.txt", true));
        me.press("dot.ppm");
        me.sees("Before");
        me.comes_to("dot.ppm is not ticked", |l| is_seen(l, "dot.ppm", true));
        me.key("escape");

        fs::write(tree.join("note.txt"), "two changed\n").unwrap();
        let wide = [b"P6\n2 1\n255\n".as_slice(), &[0, 255, 0, 0, 255, 0]].concat();
        fs::write(tree.join("dot.ppm"), wide).unwrap();
        me.comes_to("same-line edit kept note.txt ticked", |l| {
            is_seen(l, "note.txt", false)
        });
        me.comes_to("binary overwrite kept dot.ppm ticked", |l| {
            is_seen(l, "dot.ppm", false)
        });

        let held = me.work_waits();
        me.press("note.txt");
        me.sees("Reading note.txt…");
        assert!(is_seen(&me.stands_still(), "note.txt", false));
        drop(held);
        me.sees("two changed");
        me.comes_to("note.txt is not ticked once read", |l| {
            is_seen(l, "note.txt", true)
        });
    }
);

#[test]
fn n_p_and_find_action_walk_changes_in_changes_view() {
    let me = &mut Person::at(Place::Here, |sb| _ = seed(sb));
    me.sizes(1600., 900.);
    opens(me);
    me.press("long.txt");
    me.sees("number 5 changed");
    me.key("n");
    me.sees("number 150 changed");
    me.key("p");
    me.sees("number 5 changed");
    me.orders("Next change");
    me.sees("number 150 changed");
    me.orders("Previous change");
    me.sees("number 5 changed");

    me.menu_of("long.txt");
    me.press("Find in the diff");
    me.key("n");
    me.key("p");
    me.finds_written("np");
    me.key("escape");
    me.key("n");
    me.sees("number 150 changed");

    me.press_tab("Files");
    me.sees("README.md");
    me.press_tab("Changes");
    me.sees("number 150 changed");
    me.orders("Previous change");
    me.sees("number 5 changed");
}

everywhere!(
    changes_filter_clears_on_escape_and_enter_picks_first_match,
    |place| {
        let me = &mut Person::at(place, |sb| {
            let api = seed(sb);
            for n in 1..=10 {
                fs::write(api.join(format!("a_{n:02}.txt")), "x\n").unwrap();
            }
            fs::write(api.join("z_last.txt"), "z\n").unwrap();
        });
        me.sizes(1600., 1000.);
        opens(me);
        me.press("z_last.txt");
        me.sees("api / z_last.txt");
        me.press_field("Find a file");
        me.types("a_0");
        me.sees("a_01.txt");
        me.comes_to("z_last.txt stayed in the list", |l| {
            let listed = |e: &ElementSnapshot| {
                e.role() == Some(gpui_kit::Role::ListItem) && e.label() == Some("z_last.txt")
            };
            !l.things.iter().any(listed)
        });
        me.key("enter");
        me.sees("api / a_01.txt");
        me.sees_no("z_last.txt");
        me.press_field("Find a file");
        me.key("escape");
        me.sees("z_last.txt");
        me.sees("api / a_01.txt");
    }
);

#[test]
fn escape_closes_only_the_active_tab_and_clicks_keep_arrows_in_changes() {
    use gpui_kit::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Role};

    let me = &mut Person::at(Place::Here, |sb| _ = seed(sb));
    me.sizes(1600., 900.);
    opens(me);

    me.press("part_2.txt");
    me.sees("api / part_2.txt");
    // Double-click the tab to keep it open while another file is inspected.
    let tab = me
        .stands_still()
        .things
        .iter()
        .find(|e| e.role() == Some(Role::Tab) && e.label() == Some("part_2.txt"))
        .unwrap()
        .bounds()
        .center();
    let (button, modifiers) = (MouseButton::Left, Modifiers::none());
    me.cx.simulate_event(MouseDownEvent {
        position: tab,
        button,
        modifiers,
        click_count: 2,
        first_mouse: false,
    });
    me.cx.simulate_event(MouseUpEvent {
        position: tab,
        button,
        modifiers,
        click_count: 2,
    });
    common::settle(&me.cx);

    me.press("part_10.txt");
    me.sees("api / part_10.txt");
    // Up/Down keep stepping right after clicking a file row.
    me.key("up");
    me.sees("api / part_2.txt");
    me.key("down");
    me.sees("api / part_10.txt");

    // Escape closes only the active tab, keeps pinned part_2.txt, and focuses the list.
    me.key("escape");
    me.sees("api / part_2.txt");
    me.sees_no("api / part_10.txt");
    me.key("down");
    me.sees("api / part_10.txt");

    // Closing the remaining tabs returns focus to the list so arrows still step into files.
    me.key("escape");
    me.sees("api / part_2.txt");
    me.key("escape");
    me.sees_no("api / part_2.txt");
    me.key("down");
    me.sees("api / ");
}

everywhere!(
    goto_line_works_on_deleted_file_diffs_and_says_when_missing,
    |place| {
        let me = &mut Person::at(place, |sb| {
            let api = common::pushed(sb, "api");
            sb.commit(&api, "removed.txt", &numbers(&[]), "Add");
            fs::remove_file(api.join("removed.txt")).unwrap();
        });
        me.sizes(1600., 900.);
        opens(me);
        me.press("removed.txt");
        me.press("Open in a tab of its own");
        me.sees("1 of 1");
        me.sees("number 1");
        me.sees_no("number 150");
        me.key("secondary-l");
        me.stands_at("Line and column");
        me.types("150");
        me.key("enter");
        me.sees("number 150");
        me.key("secondary-l");
        me.stands_at("Line and column");
        me.types("999");
        me.key("enter");
        me.sees("Line 999 is not in this diff");
    }
);

everywhere!(
    deleted_files_grey_edit_and_omit_reveal_in_changes,
    |place| {
        let me = &mut Person::at(place, |sb| _ = seed(sb));
        me.sizes(1600., 900.);
        opens(me);

        me.menu_of("gone.txt");
        me.cannot_as("Edit", "The file is deleted");
        me.sees_no(detached_app::files::REVEAL_LABEL);
        me.key("escape");

        me.press("gone.txt");
        me.sees("gone.txt, 0 added, 1 removed");
        me.cannot_as("Edit", "The file is deleted");

        me.press("long.txt");
        me.sees("long.txt, 2 added, 2 removed");
        me.press("Edit");
        me.finds_written("number 5 changed");
    }
);

everywhere!(
    typing_a_commit_in_compare_checks_merge_base_without_status_or_diff,
    |place| {
        let me = &mut Person::at(place, |sb| _ = seed(sb));
        opens(me);
        me.sees("part_2.txt");
        me.comes_to_rest();

        let before = me.gits().len();
        me.press("Compare with another branch or commit");
        me.types("v1");
        me.sees("Compare with v1");
        me.sees_no("Checking…");
        me.comes_to_rest();
        let ran = me.gits().split_off(before);
        let all = ran.join("\n");
        assert!(
            ran.iter().any(|c| c.starts_with("git merge-base")),
            "expected merge-base check:\n{all}"
        );
        let heavy = |c: &String| c.starts_with("git status") || c.starts_with("git diff");
        assert!(
            !ran.iter().any(heavy),
            "typing in Compare ran status or diff:\n{all}"
        );
        me.press_line("Compare with v1");
        me.sees("Against v1");
        me.sees("first.txt");

        if place == Place::OtherMachine {
            me.is_older_there(Some(1));
            me.press("Compare with another branch or commit");
            me.types("v1~1");
            me.press_line("Compare with v1~1");
            me.sees("Against v1~1");
        }
    }
);

everywhere!(
    show_diff_from_changes_keeps_active_comparison_and_mission,
    |place| {
        let me = &mut Person::at(place, |sb| {
            _ = topic(sb, &["api"]);
            past::mission(sb, "web");
        });
        me.press("Retry payments");
        me.press_tab("Changes");
        me.press("src/retry.rs");
        me.sees("Close retry.rs");
        me.press_tab("Mission");
        me.key("secondary-d");
        me.sees("retry.rs (diff)");
        me.sees("1 of 1");
        assert_eq!(me.stands_still().times("No changes"), 0);

        me.goes_to("web work");
        me.key("secondary-d");
        assert_eq!(me.stands_still().times("retry.rs (diff)"), 0);
    }
);

everywhere!(
    notes_and_compare_on_a_repository_page_stay_on_that_repository,
    |place| {
        let me = &mut Person::at(place, |sb| {
            let api = seed(sb);
            let web = common::pushed(sb, "web");
            common::write(&api, [("api_note.txt", "api line\n")]);
            common::write(&web, [("web_note.txt", "web line\n")]);
        });
        me.sizes(1600., 900.);
        me.goes_to("Repositories");
        me.press("web");
        me.press_tab("Changes");
        me.press("web_note.txt");
        me.moves_over("web line", "Write a note");
        me.press("Write a note");
        me.types("Check web");
        me.key("escape");
        me.sees("Send 1 note");

        opens(me);
        me.sees_no("Send 1 note");
        me.press("api_note.txt");
        me.moves_over("api line", "Write a note");
        me.press("Write a note");
        me.types("Check api");
        me.key("escape");
        me.sees("Send 1 note");
        me.press("part_2.txt");
        me.sees("api / part_2.txt");
        me.press("The notes");
        me.sees("api_note.txt:1 Check api");
        me.sees_no("web_note.txt");
        me.press("api_note.txt:1 Check api");
        me.sees("api / api_note.txt");
        me.sees("Branches");

        me.press("Compare with another branch or commit");
        me.sees("The main branch");
        me.sees_no("Where the work began");
        me.press_line("The main branch");
        me.sees("Against main");
        me.sees("first.txt");
        me.goes_to("Repositories");
        me.press("web");
        me.sees("web_note.txt");
        me.goes_to("Repositories");
        me.cx.update(|w, cx| {
            detached_app::pages::forget(detached_app::pages::REPOSITORY, w, cx);
        });
        me.press("api");
        me.sees("part_2.txt");
        me.sees_no("first.txt");
    }
);
