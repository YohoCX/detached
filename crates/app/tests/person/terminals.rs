//! What a person types into a terminal reaches its shell, and everyone who works there sees it.

use crate::common;
use crate::common::mission::topic;
use crate::hand::{Person, Place, everywhere};
use crate::windows::three;
use crate::work::begins_to;

/// The line that says `word-42`, whose words are not in the line itself.
pub(crate) fn says_42(word: &str) -> String {
    match cfg!(windows) {
        true => format!("echo \"{word}-$(6*7)\""),
        false => format!("printf '{word}-%s\\n' 42"),
    }
}

#[test]
fn both_sides_of_the_line_have_the_same_terminals() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    me.press("Terminal");
    me.types(&says_42("mac"));
    me.key("enter");
    me.sees("mac-42");
    me.over_there(|me| {
        me.press("Terminal");
        me.sees("mac-42");
        me.press("New terminal");
        me.sees_no("mac-42");
        me.types(&says_42("home"));
        me.key("enter");
        me.sees("home-42");
        me.press("Search or run a command");
        me.types("Rename terminal tab");
        me.key("enter");
        me.types("server");
        me.key("enter");
        me.sees("server");
    });
    me.press_tab("server");
    me.sees("home-42");
    me.press("Close api");
    me.over_there(|me| {
        me.sees_no("Close api");
        me.press("Close server");
    });
    me.sees_no("server");
}

#[cfg(unix)]
#[test]
fn a_name_one_only_looked_at_is_not_given() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    me.press("Terminal");
    let named = |me: &mut Person| {
        me.press("Search or run a command");
        me.types("Rename terminal tab");
        me.key("enter");
    };
    named(me);
    me.key("enter");
    me.types("sleep 600");
    me.key("enter");
    me.sees("Close sleep");
    named(me);
    me.types("server");
    me.key("enter");
    me.sees("Close server");
}

everywhere!(
    the_terminal_in_sight_stays_when_another_is_closed,
    |place| {
        let me = &mut Person::at(place, |sb| _ = topic(sb, &["api", "web"]));
        me.press("Retry payments");
        me.press("Terminal");
        for repo in ["web", "api"] {
            me.press("New terminal");
            me.press(repo);
            me.types(&says_42(repo));
            me.key("enter");
            me.sees(&format!("{repo}-42"));
        }
        me.press_tab("web");
        me.sees("web-42");
        me.press("Close trees");
        me.sees_no("Close trees");
        me.sees("web-42");
    }
);

#[test]
fn a_workspace_of_another_machine_shows_its_own_terminals() {
    let me = &mut Person::at(Place::OtherMachine, three);
    me.press("Terminal");
    me.sees("Close api");
    me.press("Default");
    me.press_line("Other");
    me.press("Terminal");
    me.sees("Close web");
    me.sees_no("Close api");
}

everywhere!(a_terminal_closed_at_once_does_not_come_back, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    for _ in 0..3 {
        me.press("Terminal");
        me.press("Close api");
        me.press("Terminal");
        let tabs = me.stands_still().buttons("Close api");
        assert_eq!(tabs, 1);
        me.press("Close api");
    }
});

// Such a shell tells the terminal nothing of its commands.
#[cfg(unix)]
everywhere!(a_tab_says_what_runs_in_a_plain_shell, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    me.press("Terminal");
    me.types("sleep 60");
    me.key("enter");
    me.press_tab("sleep");
    me.key("ctrl-c");
    me.press_tab("api");
});

#[cfg(unix)]
#[test]
fn an_unopened_tab_of_another_machine_says_what_runs_and_asks_before_it_ends_it() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    me.press("Terminal");
    me.types("sleep 60");
    me.key("enter");
    me.press_tab("sleep");
    me.press("New terminal");
    me.press_item("api");
    me.press_tab("api");
    me.restarts();
    me.press("Terminal");
    me.press("Close sleep");
    me.sees("Close this tab and stop its work?");
    me.press("Cancel");
    me.press_tab("sleep");
}

#[cfg(unix)]
#[test]
fn a_job_behind_the_prompt_is_asked_about_too() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    me.press("Terminal");
    me.types("sleep 60 &");
    me.key("enter");
    me.press("Terminal");
    me.sees("Running in terminal");
    me.press("Terminal");
    me.press("Close api");
    me.sees("sleep runs in the background of api.");
    me.press("Cancel");
}

#[cfg(unix)]
#[test]
fn what_runs_out_of_sight_is_marked() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    me.press("Terminal");
    me.types("sleep 60");
    me.key("enter");
    me.press_tab("sleep");
    me.press("New terminal");
    me.press_tab("api");
    me.press("Terminal");
    me.sees("Running in terminal");
}

#[test]
fn what_is_typed_before_the_shell_of_another_machine_answers_reaches_it() {
    let line = says_42("answer");
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    me.shells_keep_silent(true);
    me.press("Terminal");
    me.sees("Connecting to the shell…");
    let (first, rest) = line.split_at(4);
    me.types(first);
    me.types(rest);
    me.key("enter");
    me.shells_keep_silent(false);
    me.sees("answer-42");
}

everywhere!(terminals_stand_side_by_side_after_a_restart_too, |place| {
    let me = &mut begins_to(place, "Mend it\nfake: say Mended", "{}");
    me.sees("Mended");
    me.press("Terminal");
    me.press("Split");
    me.line("terminal.beside");
    me.sees_no("Connecting to the shell…");
    me.restarts();
    me.goes_to("Mend it");
    me.line("terminal.beside");
});

#[cfg(unix)]
#[test]
fn a_terminal_with_a_command_asks_before_it_ends_it() {
    let me = &mut begins_to(Place::Here, "Mend it\nfake: say Mended", "{}");
    me.sees("Mended");
    me.press("Terminal");
    let tree = me.tree("feature/mission");
    me.types("sleep 60 & echo $! > pid; fg");
    me.key("enter");
    me.press_tab("sleep");
    let pid = tree.join("pid");
    let runs = || {
        let pid = std::fs::read_to_string(&pid).unwrap();
        let mut kill = std::process::Command::new("/bin/kill");
        kill.args(["-0", pid.trim()]);
        kill.output().unwrap().status.success()
    };
    me.press("Close sleep");
    me.press("Cancel");
    assert!(runs());
    me.press("Close sleep");
    me.press_by("Cancel", "Close");
    me.comes_to("the command still runs", |_| !runs());
}

#[cfg(unix)]
#[test]
fn a_terminal_of_another_version_still_opens_when_older_output_is_gone() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    let ready = me.sb.path("terminal-ready");
    let script = format!(
        "dd if=/dev/zero bs=16384 count=530 2>/dev/null; \
         printf 'KEPT-TAIL\\n'; touch {:?}; exec /bin/sh",
        ready
    );
    me.over_there(|me| {
        me.cx.update(|_, cx| {
            let ptys = kernel::pty::Ptys::get(cx);
            ptys.set_snapshot_version("old-v1".into());
            let w = kernel::workspace::Workspace::get(cx);
            let mut place = kernel::pty::Place::new(
                w.local_id().workspace.clone(),
                w.repos()[0].path.clone().into(),
            )
            .of_session(Some(detached_core::sessions::MAIN.into()));
            place.name = Some("long-lived".into());
            let mut cmd = detached_core::proc::pty::CommandBuilder::new("/bin/sh");
            cmd.args(["-c", &script]);
            ptys.open_shell(place, Some(cmd), None).unwrap();
        });
    });
    me.until("the shell rolled past its history", |_| {
        ready.exists().then_some(())
    });
    me.press("Terminal");
    me.press_tab("long-lived");
    me.sees("KEPT-TAIL");
    me.sees("Older output is not shown");
    me.types(&says_42("alive"));
    me.key("enter");
    me.sees("alive-42");
}

#[test]
fn what_is_typed_while_connecting_to_a_controlled_terminal_is_not_dropped_silently() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    me.press("Terminal");
    me.types(&says_42("first"));
    me.key("enter");
    me.sees("first-42");
    let next = me.closes();
    me.over_there(|me| {
        me.press("Terminal");
        me.sees("first-42");
        me.types(&says_42("host"));
        me.key("enter");
        me.sees("host-42");
    });
    me.shells_keep_silent(true);
    me.opens(next);
    me.press("Terminal");
    me.sees("Connecting to the shell…");
    me.sees("What you type waits for it.");
    me.press_tab("api");
    me.types(&says_42("dropped"));
    me.key("enter");
    me.shells_keep_silent(false);
    me.sees("Not sent: another window controls this terminal");
    me.sees("host-42");
    me.sees("Take terminal control");
    assert_eq!(me.stands_still().times("dropped-42"), 0);
}

#[test]
fn reopening_the_window_keeps_remote_terminals_controllable_and_forgets_exited_ones() {
    let docked = |app: &gpui_kit::TestAppContext| {
        app.update(|cx| {
            detached_app::terminal::Terminals::global(cx)
                .read(cx)
                .docked
                .len()
        })
    };
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    me.press("Terminal");
    me.types(&says_42("before"));
    me.key("enter");
    me.sees("before-42");
    assert_eq!(docked(&me.cx.cx), 1);

    // Close the last window while the app stays alive in the background, then open a window again.
    let app = me.cx.cx.clone();
    me.cx.update(|w, _| w.remove_window());
    app.run_until_parked();
    assert!(app.read(|cx| cx.windows().is_empty()));

    let reopened = app.update(|cx| detached_app::shell::open(cx).unwrap());
    me.cx = gpui_kit::VisualTestContext::from_window(reopened, &app);
    me.press("Terminal");
    me.sees("before-42");
    me.sees_no("Take terminal control");
    assert_eq!(docked(&app), 1);
    me.press_tab("api");
    me.types(&says_42("after"));
    me.key("enter");
    me.sees("after-42");

    // A shell that exits while no window is open is released rather than leaked.
    me.cx.update(|w, _| w.remove_window());
    app.run_until_parked();
    assert!(app.read(|cx| cx.windows().is_empty()));
    me.over_there(|me| {
        me.press("Terminal");
        me.press("Close api");
        me.sees_no("Close api");
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while docked(&app) > 0 {
        assert!(std::time::Instant::now() < deadline, "exited shell leaked");
        let tick = app.executor().timer(std::time::Duration::from_millis(20));
        app.foreground_executor().block_test(tick);
    }
    let reopened = app.update(|cx| detached_app::shell::open(cx).unwrap());
    me.cx = gpui_kit::VisualTestContext::from_window(reopened, &app);
}

#[cfg(unix)]
#[test]
fn a_command_that_fails_keeps_its_tab_open_while_a_clean_exit_closes_it() {
    use std::os::unix::fs::PermissionsExt;

    let me = &mut begins_to(Place::Here, "Mend it\nfake: say Done", "{}");
    me.hears("Done");
    let set_cli = |me: &mut Person, name: &str, body: &str| {
        let path = me.sb.path(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        me.another_saves(|core| {
            core.set_block(
                detached_core::adapters::BLOCK,
                detached_core::adapters::Config {
                    cli: [(
                        detached_core::adapters::CLAUDE.id.into(),
                        path.display().to_string(),
                    )]
                    .into(),
                    codex: false,
                    ..Default::default()
                },
            )
            .unwrap();
        });
    };

    set_cli(me, "bad-cli", "printf 'cli-boom-err\\n'; exit 1");
    me.press_by("/", "More");
    me.press("Continue in a terminal");
    me.sees("cli-boom-err");
    me.press("Close bad-cli");
    me.sees_no("Close this tab and stop its work?");
    me.sees_no("Close bad-cli");

    let done = me.sb.path("good-done");
    set_cli(me, "good-cli", &format!("touch {:?}; exit 0", done));
    me.press_by("/", "More");
    me.press("Continue in a terminal");
    me.until("good-cli ran", |_| done.exists().then_some(()));
    me.sees_no("Close good-cli");
}

#[test]
fn closing_a_remote_terminal_offline_says_so_and_keeps_the_tab() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    me.press("Terminal");
    me.types(&says_42("alive"));
    me.key("enter");
    me.sees("alive-42");
    me.orders("Rename terminal tab");
    me.types("server");
    me.key("enter");
    me.sees("server");
    me.over_there(|me| {
        common::wait_until(&mut me.cx, |cx| cx.read(kernel::blocking::idle));
    });
    common::settle(&me.cx);

    me.loses_the_line();
    me.waits(15);
    me.cannot_as("Close server", "Home is not connected");
    me.menu_of("server");
    me.cannot_as("Close", "Home is not connected");
    me.key("escape");
    me.orders("Close tab");
    me.sees("Cannot close tab: Home is not connected");
    me.sees("alive-42");

    me.has_the_line_again();
    me.press("Close server");
    me.sees_no("alive-42");
}

#[cfg(unix)]
everywhere!(a_large_paste_arrives_whole_and_in_order, |place| {
    let body = "0123456789abcdef".repeat(19 * 1024);
    let total = 6 + body.len() + 6 + 5;
    let script = format!(
        "stty raw -echo\n\
         printf '\\033[?2004hREADY\\r\\n'\n\
         head -c {total} > \"$1\"\n\
         stty sane\n\
         printf '\\033[?2004lPASTE-DONE\\r\\n'\n"
    );
    let me = &mut Person::at(place, |sb| {
        _ = common::pushed(sb, "api");
        std::fs::write(sb.path("recv.sh"), script).unwrap();
    });
    let sh = me.sb.path("recv.sh");
    let out = me.sb.path("pasted.bin");
    me.press("Terminal");
    me.types(&format!("/bin/sh '{}' '{}'", sh.display(), out.display()));
    me.key("enter");
    me.sees("READY");
    me.pastes_in_a_shell(&body);
    me.types("after");
    me.sees("PASTE-DONE");
    assert_eq!(me.stands_still().times("Terminal input queue is full"), 0);
    let got = std::fs::read(&out).unwrap();
    assert!(got.starts_with(b"\x1b[200~"));
    assert!(got.ends_with(b"\x1b[201~after"));
    assert_eq!(&got[6..got.len() - 11], body.as_bytes());
});

#[test]
fn terminal_tab_rename_handles_pre_open_offline_and_workspace_switch_blur() {
    let me = &mut Person::at(Place::OtherMachine, three);
    let start_rename = |me: &mut Person| {
        me.press("Search or run a command");
        me.types("Rename terminal tab");
        me.key("enter");
    };

    // Rename while the remote shell is still opening: the host receives it once opened.
    let held = me.work_waits();
    me.press("Terminal");
    me.sees("Close api");
    start_rename(me);
    me.types("early");
    me.key("enter");
    me.sees("Close early");
    drop(held);
    me.over_there(|me| {
        me.press("Terminal");
        me.sees("Close early");
    });

    // Renaming while offline shows an error and reverts to the previous title.
    let remote = me.cx.read(|cx| {
        let w = kernel::workspace::Workspace::get(cx);
        w.scope().id().clone()
    });
    me.loses_the_line();
    start_rename(me);
    me.types("offline");
    me.key("enter");
    me.sees("Could not rename terminal");
    me.sees("Close early");
    me.sees_no("Close offline");
    me.has_the_line_again();
    common::wait_until(&mut me.cx, |cx| common::linked(cx, &remote));

    // Blurring an active rename by switching workspaces still renames the tab in its own scope.
    start_rename(me);
    me.types("kept");
    me.finds_written("kept");
    me.cx.update(|window, cx| {
        let local = kernel::workspace::Workspace::get(cx).local_id().clone();
        kernel::workspace::Workspace::global(cx).update(cx, |w, cx| w.switch_scope(&local, cx));
        window.blur(cx);
    });
    common::settle(&me.cx);
    me.over_there(|me| {
        me.sees("Close kept");
    });
}

everywhere!(
    closing_a_split_terminal_shows_its_neighbour_alone,
    |place| {
        let me = &mut Person::at(place, |sb| _ = topic(sb, &["api", "web"]));
        me.press("Retry payments");
        me.press("Terminal");
        me.types(&says_42("trees"));
        me.key("enter");
        me.sees("trees-42");
        for repo in ["web", "api"] {
            me.press("New terminal");
            me.press(repo);
            me.types(&says_42(repo));
            me.key("enter");
            me.sees(&format!("{repo}-42"));
        }
        me.press_tab("trees");
        me.press("Split");
        me.line("terminal.beside");
        me.press_tab("web");
        me.sees("trees-42");
        me.sees("web-42");
        me.sees_no("api-42");

        me.press("Close web");
        me.sees_no("Close web");
        me.sees("trees-42");
        me.sees_no("api-42");
        me.comes_to("split did not end", |look| {
            !look
                .lines()
                .into_iter()
                .any(|(name, _)| name == "terminal.beside")
        });
        me.types(&says_42("kept"));
        me.key("enter");
        me.sees("kept-42");
    }
);
