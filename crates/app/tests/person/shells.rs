//! A terminal as one works in it: where it opens, what it shows and what its keys do.

use gpui_kit::{ClipboardItem, Modifiers, Pixels, Point};

use crate::common::{self, mission::topic};
use crate::hand::{Person, Place, everywhere};
use crate::terminals::says_42;
use crate::work::begins_to;

const fn os(unix: &'static str, windows: &'static str) -> &'static str {
    if cfg!(windows) { windows } else { unix }
}

/// Says the folder it runs in as `in-name`.
const FOLDER: &str = os(
    r#"printf 'in-%s\n' "$(basename "$PWD")""#,
    r#"echo "in-$(Split-Path -Leaf $pwd)""#,
);

fn runs(me: &mut Person, line: &str) {
    me.types(line);
    me.key("enter");
}

fn leader(me: &mut Person, key: &str) {
    me.key("secondary-shift-space");
    me.key(key);
}

everywhere!(a_shell_opens_in_the_folder_one_picks, |place| {
    let me = &mut Person::at(place, |sb| _ = topic(sb, &["api", "web"]));
    me.press("Retry payments");
    me.press("Terminal");
    runs(me, FOLDER);
    me.sees("in-trees");
    me.press("New terminal");
    me.press("web");
    runs(me, FOLDER);
    me.sees("in-web");
    if place == Place::OtherMachine {
        me.press("New terminal");
        me.press("Local terminal");
        me.sees_no("in-web");
        runs(me, FOLDER);
        me.sees("in-repos");
    }
});

everywhere!(a_shell_opens_where_no_repository_is, |place| {
    let me = &mut Person::at(place, |_| {});
    leader(me, "t");
    runs(me, &says_42("bare"));
    me.sees("bare-42");
});

everywhere!(what_a_shell_wrote_is_found_and_copied, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    me.press("Terminal");
    let lines = os(
        r"printf 'nee%s-top\n' dle; seq 1 200; printf 'nee%s-end\n' dle",
        "echo ('nee' + 'dle-top'); 1..200; echo ('nee' + 'dle-end')",
    );
    runs(me, lines);
    me.sees("needle-end");
    me.sees_no("needle-top");
    me.key("secondary-f");
    me.types("needle");
    me.sees("2 found");
    me.key("enter");
    me.sees("1 of 2");
    me.key("secondary-g");
    me.sees("2 of 2");
    me.sees("needle-top");
    me.key("shift-enter");
    me.sees("needle-end");
    me.key("secondary-f");
    me.types("haystack");
    me.sees("No matches");
    me.key("escape");
    runs(me, &says_42("typed"));
    me.sees("typed-42");
    let at = me.place_of("typed-42");
    me.clicks(at, true);
    me.cannot("Copy");
    me.key("escape");
    me.marks("typed-42");
    me.clicks(at, true);
    me.press("Copy");
    me.has_copied("typed-42");
    me.clicks(at, true);
    me.press("Select all");
    // A click that only brings the keyboard back leaves what is selected.
    me.press("Search or run a command");
    me.key("escape");
    me.clicks(at, true);
    me.press("Copy");
    me.has_copied("needle-top");
});

everywhere!(the_app_is_reached_from_a_shell, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    me.press("Terminal");
    runs(me, &says_42("first"));
    me.sees("first-42");
    for _ in 0..2 {
        me.cx.simulate_modifiers_change(Modifiers::shift());
        me.cx.simulate_modifiers_change(Modifiers::none());
    }
    me.sees("Go to");
    me.key("escape");
    runs(me, &says_42("second"));
    me.sees("second-42");
    leader(me, "t");
    me.sees_no("second-42");
    leader(me, "t");
    runs(me, &says_42("third"));
    me.sees("second-42");
    me.sees("third-42");
});

everywhere!(a_shell_that_ends_takes_its_tab_along, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    me.press("Terminal");
    runs(me, &says_42("first"));
    me.sees("first-42");
    me.press("New terminal");
    if place == Place::OtherMachine {
        me.press_item("api");
    }
    me.sees_no("first-42");
    runs(me, "exit");
    me.sees("first-42");
    runs(me, "exit");
    me.sees_no("Close api");
    me.sees_no("Hide terminal");
});

/// How tall a line is that the shell says now. After another size bash may wipe an older one.
fn tall(me: &mut Person, name: &str) -> f32 {
    runs(me, &says_42(name));
    let words = format!("{name}-42");
    me.until(&format!("no line of a shell is {words:?}"), |look| {
        let mut rows = look.things.iter();
        let row = rows.find(|e| e.visible() && e.label().is_some_and(|l| l.trim() == words))?;
        Some(row.bounds().size.height.as_f32())
    })
}

#[test]
fn each_shell_has_its_size_of_text_after_a_restart_too() {
    let me = &mut Person::at(Place::Here, |sb| _ = topic(sb, &["api", "web"]));
    me.press("Retry payments");
    me.press("Terminal");
    let usual = tall(me, "usual");
    me.key("secondary-=");
    me.key("secondary-=");
    let large = tall(me, "large");
    assert!(large > usual);
    me.press("New terminal");
    me.press("web");
    assert_eq!(tall(me, "other"), usual);
    me.restarts();
    me.press("Retry payments");
    me.press_tab("trees");
    assert_eq!(tall(me, "again"), large);
    me.key("secondary-0");
    assert_eq!(tall(me, "back"), usual);
}

everywhere!(tabs_of_shells_are_named_and_moved, |place| {
    let me = &mut Person::at(place, |sb| _ = topic(sb, &["api", "web"]));
    me.press("Retry payments");
    me.press("Terminal");
    me.press("New terminal");
    me.press("web");
    let names = |me: &mut Person, name: &str| {
        me.menu_of("Close web");
        me.press("Rename");
        me.types(name);
    };
    names(me, "dropped");
    me.key("escape");
    names(me, "server");
    me.key("enter");
    me.press_tab("server");
    let left = |me: &mut Person, name: &str| {
        let look = me.stands_still();
        look.called(name)[0].bounds().left()
    };
    assert!(left(me, "Close trees") < left(me, "Close server"));
    me.drags_to("server", "trees");
    assert!(left(me, "Close server") < left(me, "Close trees"));
    me.restarts();
    me.press("Retry payments");
    assert!(left(me, "Close server") < left(me, "Close trees"));
});

/// Where the link to `target` is.
fn link(me: &mut Person, target: &str) -> Point<Pixels> {
    let look = me.stands_still();
    let mut all = look.things.iter();
    let one = all.find(|e| e.label() == Some(target)).unwrap();
    one.bounds().center()
}

#[test]
fn a_link_in_a_shell_opens_unless_it_is_not_safe() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    me.press("Terminal");
    let lines = os(
        r"for at in one two; do printf '\033]8;;https://example.com/%s\007%s\033]8;;\007 ' $at $at; done; printf '\033]8;;javascript:go()\007bad%s\033]8;;\007\n' ly",
        r#"$e = [char]27; $b = [char]7; foreach ($n in "one", "two") { $l += "$e]8;;https://example.com/$n$b$n$e]8;;$b " }; echo "$l$e]8;;javascript:go()${b}bad$('ly')$e]8;;$b""#,
    );
    runs(me, lines);
    me.sees("badly");
    let bad = link(me, "javascript:go()");
    me.clicks(bad, true);
    me.press("Open link");
    me.sees("Link not opened");
    let one = link(me, "https://example.com/one");
    me.clicks(one, false);
    assert_eq!(me.cx.opened_url(), None);
    let held = me.cx.update(|_, cx| Modifiers::secondary_key(cx));
    me.cx.simulate_click(one, held);
    assert_eq!(me.cx.opened_url().unwrap(), "https://example.com/one");
    me.cx.update(|w, cx| w.blur(cx));
    me.key("f");
    let look = me.stands_still();
    let mut hints = look.things.iter();
    let hint = hints.find(|e| e.description() == Some("https://example.com/two"));
    for key in hint.unwrap().label().unwrap().chars() {
        me.key(&key.to_string());
    }
    assert_eq!(me.cx.opened_url().unwrap(), "https://example.com/two");
}

everywhere!(a_file_path_in_a_shell_opens_at_its_line, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = common::pushed(sb, "api");
        sb.commit(&api, "src/main.rs", "first line\nsecond line\n", "main");
        sb.commit(&api, "scripts/run.sh", "#!/bin/sh\necho second\n", "run");
        sb.git(&api, &["push", "-q"]);
        let tool = sb.path("home/tool.sh");
        std::fs::write(&tool, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let exec = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(api.join("scripts/run.sh"), exec.clone()).unwrap();
            std::fs::set_permissions(&tool, exec).unwrap();
        }
        std::fs::write(sb.path("home/notes.txt"), "home note\n").unwrap();
        let body = format!(
            "at {}:2\nat {}:2\nat ~/notes.txt\nat ~/tool.sh\nlinks-ready\n",
            sb.path("repos/api/src/main.rs").display(),
            sb.path("repos/api/scripts/run.sh").display(),
        );
        std::fs::write(sb.path("paths.txt"), body).unwrap();
    });
    let main_link = format!("{}:2", me.sb.path("repos/api/src/main.rs").display());
    let script_link = format!("{}:2", me.sb.path("repos/api/scripts/run.sh").display());
    me.press("Terminal");
    let show = os("cat ../../paths.txt", r"Get-Content ..\..\paths.txt");
    runs(me, show);
    me.sees("links-ready");

    let held = me.cx.update(|_, cx| Modifiers::secondary_key(cx));
    let main = link(me, &main_link);
    me.cx.simulate_click(main, held);
    me.press_tab("main.rs");
    me.finds_written("second line");
    me.press_tab("main.rs");
    me.key("shift-end");
    me.key("secondary-c");
    me.has_copied("second line");

    let script = link(me, &script_link);
    me.clicks(script, true);
    me.press("Open link");
    me.press_tab("run.sh");
    me.finds_written("echo second");
    me.press_tab("run.sh");
    me.key("shift-end");
    me.key("secondary-c");
    me.has_copied("echo second");

    for (target, file, text) in [
        ("~/notes.txt", "notes.txt", "home note"),
        ("~/tool.sh", "tool.sh", "exit 0"),
    ] {
        let at = link(me, target);
        me.cx.simulate_click(at, held);
        if place == Place::OtherMachine {
            me.press_tab(file);
            me.finds_written(text);
        } else {
            me.finder_shows(file);
        }
    }

    if place == Place::OtherMachine {
        let (local, shown) = {
            let own = me.own.as_ref().unwrap();
            let local = own.path("repos/note.txt");
            std::fs::write(&local, "local note\n").unwrap();
            let line = format!("at {}\nlocal-ready\n", local.display());
            std::fs::write(own.path("repos/local.txt"), line).unwrap();
            (local, own.path("shown"))
        };
        me.press("New terminal");
        me.press("Local terminal");
        me.sees_no("links-ready");
        runs(me, os("cat local.txt", "Get-Content local.txt"));
        me.sees("local-ready");
        let at = link(me, &local.display().to_string());
        me.cx.simulate_click(at, held);
        me.comes_to("local file did not open", |_| {
            std::fs::read_to_string(&shown)
                .is_ok_and(|s| s.replace('\\', "/").ends_with("note.txt"))
        });
    }
});

#[test]
fn a_shell_of_a_machine_goes_on_where_the_line_broke() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    me.press("Terminal");
    let copies = os(
        r"printf '\033]52;c;b2xk\007'",
        r#"[Console]::Write("$([char]27)]52;c;b2xk$([char]7)")"#,
    );
    runs(me, copies);
    me.has_copied("old");
    runs(me, &says_42("before"));
    me.sees("before-42");
    me.pastes_in_a_shell("new");
    me.key("ctrl-c");
    me.loses_the_line();
    me.waits(15);
    me.sees("Terminal input is paused.");
    runs(me, os("echo lost > lost", "echo lost > lost"));
    me.has_the_line_again();
    me.sees_no("Terminal input is paused.");
    runs(me, &says_42("after"));
    me.sees("after-42");
    me.sees("before-42");
    me.has_copied("new");
    assert!(!me.sb.path("repos/api/lost").exists());
    me.over_there(|me| {
        me.press("Terminal");
        me.sees("after-42");
        me.press("Take terminal control");
        runs(me, &says_42("there"));
        me.sees("there-42");
    });
    me.press("Take terminal control");
    me.sees_no("Take terminal control");
    runs(me, &says_42("mine"));
    me.sees("mine-42");
}

#[test]
fn a_terminal_controlled_elsewhere_leaves_my_clipboard_alone() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    me.press("Terminal");
    runs(me, &says_42("ready"));
    me.sees("ready-42");
    me.over_there(|me| {
        me.press("Terminal");
        me.sees("ready-42");
        me.press("Take terminal control");
        me.sees_no("Take terminal control");
    });
    me.sees("Take terminal control");
    me.cx
        .update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("mine".into())));
    let copies = os(
        r"printf '\033]52;c;dGhlaXJz\007'",
        r#"[Console]::Write("$([char]27)]52;c;dGhlaXJz$([char]7)")"#,
    );
    me.over_there(|me| {
        runs(me, copies);
        me.has_copied("theirs");
        runs(me, &says_42("copied"));
        me.sees("copied-42");
    });
    me.sees("copied-42");
    assert_eq!(
        me.cx
            .read_from_clipboard()
            .and_then(|c| c.text())
            .as_deref(),
        Some("mine")
    );
}

#[test]
fn shells_of_a_machine_are_there_after_a_restart_unless_they_ended() {
    let me = &mut Person::at(Place::OtherMachine, |sb| {
        for name in ["api", "web", "docs"] {
            common::pushed(sb, name);
        }
    });
    me.press("Terminal");
    runs(me, &says_42("first"));
    me.sees("first-42");
    for name in ["web", "docs"] {
        me.press("New terminal");
        me.press_item(name);
        runs(me, &says_42(name));
        me.sees(&format!("{name}-42"));
    }
    let next = me.closes();
    me.over_there(|me| {
        me.press("Terminal");
        me.press("Close docs");
        me.sees_no("Close docs");
    });
    me.opens(next);
    me.press("Terminal");
    me.press_tab("web");
    me.sees("web-42");
    me.sees_no("Close docs");
    // One that was not opened since then ends all the same.
    me.press("Close repos");
    me.sees_no("Close repos");
    me.over_there(|me| {
        me.sees_no("Close repos");
        me.press_tab("web");
        me.sees("web-42");
    });
}

everywhere!(a_shell_grows_over_the_page_and_the_keys_stay, |place| {
    let me = &mut begins_to(place, "Mend it\nfake: say Mended", "{}");
    me.sees("Mended");
    me.press("Terminal");
    let rows = os(
        r"printf 'has-%s\n' $(stty size | cut -d' ' -f1)",
        r#"echo "has-$($Host.UI.RawUI.WindowSize.Height)""#,
    );
    let has = |me: &mut Person, name: &str| {
        runs(me, &rows.replace("has-", name));
        me.until("the shell does not say its size", |look| {
            let mut labels = look.things.iter().filter_map(|e| e.label());
            labels.find_map(|l| l.trim().strip_prefix(name)?.parse::<u32>().ok())
        })
    };
    let few = has(me, "few-");
    me.press("Expand terminal");
    assert!(has(me, "more-") > few + 5);
    me.press("Restore terminal size");
    assert_eq!(has(me, "again-"), few);
});

#[cfg(unix)]
#[test]
fn a_shell_that_ignores_its_end_is_ended() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    me.press("Terminal");
    runs(me, "trap '' HUP; echo $$ > pid; sleep 60");
    let pid = me.sb.path("repos/api/pid");
    me.comes_to("no shell", |_| pid.exists());
    let pid = std::fs::read_to_string(&pid)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    me.press("Close sleep");
    me.press_by("Cancel", "Close");
    me.comes_to("the shell still runs", |_| {
        !detached_core::testutil::alive(pid)
    });
}

#[test]
fn an_unfocused_shell_drags_a_selection_and_opens_a_link() {
    let me = &mut Person::at(Place::Here, |sb| _ = crate::past::mission(sb, "api"));
    me.goes_to("api work");
    me.press("Terminal");
    let lines = os(
        r"printf 'err%s-42\nhttps://example.com/%s\n' or one",
        r#"echo ('err' + 'or-42'); echo ('https://example.com/' + 'one')"#,
    );
    runs(me, lines);
    me.sees("error-42");
    me.sees("https://example.com/one");
    let at = me.place_of("error-42");
    me.press_field("Message");
    me.marks("error-42");
    me.clicks(at, true);
    me.press("Copy");
    me.has_copied("error-42");
    me.cx
        .update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("other".into())));
    me.press_field("Message");
    me.clicks(at, false);
    me.clicks(at, true);
    me.press("Copy");
    me.has_copied("error-42");
    let url = link(me, "https://example.com/one");
    me.press_field("Message");
    let held = me.cx.update(|_, cx| Modifiers::secondary_key(cx));
    me.cx.simulate_click(url, held);
    assert_eq!(
        me.cx.opened_url().as_deref(),
        Some("https://example.com/one")
    );
}
