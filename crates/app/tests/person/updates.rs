//! A new version of the app: here, and on a machine that serves others.

use std::sync::{Arc, Mutex};

use detached_core::error::{Error, Result};
use detached_core::state::Cancel;
use detached_core::update::Install;
use detached_core::update::testutil::{Server, keys};
use kernel::update::{HostInstaller, Update, serve_host};
use tempfile::TempDir;

use crate::common;
use crate::hand::{Person, Place};
use crate::work::begins_to;

const NOT_A_ZIP: &[u8] = &[7; 256 << 10];

/// The app of `me` as one that was installed and gets version 9.9.9 from the server.
fn installed(me: &mut Person) -> (Server, TempDir) {
    let (key, sign) = keys();
    let server = Server::start(&sign, "9.9.9", NOT_A_ZIP, &sign(NOT_A_ZIP));
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("Detached.app");
    std::fs::create_dir(&app).unwrap();
    from(me, &server, key, Install::Mac(app), &dir);
    (server, dir)
}

fn from(me: &mut Person, server: &Server, key: String, install: Install, dir: &TempDir) {
    me.cx.update(|_, cx| {
        Update::global(cx).update(cx, |u, cx| {
            u.install = Some(install);
            (u.feed.base, u.feed.key) = (server.base.clone(), key);
            (u.feed.version, u.feed.dir) = ("0.3.0".into(), dir.path().into());
            cx.notify();
        });
    });
}

#[test]
fn an_update_comes_when_one_says_so_and_tells_what_it_ends() {
    let me = &mut begins_to(Place::Here, "Mend it\nfake: hang", "{}");
    me.sees("Thinking");
    let (server, dir) = installed(me);
    me.opens_settings("General", "Updates");
    me.sees("Not checked yet");
    let git = detached_core::api::env_info(&me.sb.state);
    me.sees(&git.git_path);
    me.sees(&git.git_version.replace("git version", "Git"));
    me.press("Check now");
    me.sees("Detached 9.9.9 is available.");
    me.press("Back");
    me.sees("Update to 9.9.9");
    let hold = server.hold();
    me.press("Update to 9.9.9");
    me.press("Download");
    me.sees("Downloading 9.9.9: 50%");
    me.press("Back");
    me.sees("Updating 50%");
    me.press("Updating 50%");
    me.press("Cancel");
    drop(hold);
    me.sees("Detached 9.9.9 is available.");
    me.press("Download");
    me.sees("Detached 9.9.9 is ready and installs on Restart now.");
    me.press("Restart now");
    me.sees("Restarting ends Mend it · Mend it.");
    me.press("Not now");
    me.press("Back");
    me.sees("Version 9.9.9 is ready");
    me.press("Restart");
    me.sees("Restarting ends Mend it · Mend it.");
    me.press("Cancel");
    me.press("Restart");
    me.press("Restart anyway");
    me.press("Update to 9.9.9");
    me.sees("Download");
    let left = std::fs::read_dir(dir.path()).unwrap();
    let left: Vec<_> = left.map(|e| e.unwrap().file_name()).collect();
    assert!(
        left.contains(&"Detached.app".into()) && left.len() < 3,
        "{left:?}"
    );
}

#[test]
fn an_update_asks_about_what_is_not_saved() {
    let me = &mut Person::at(Place::Here, |sb| {
        let api = common::pushed(sb, "api");
        sb.commit(&api, "notes.txt", "orig", "Add notes");
    });
    let _served = installed(me);
    me.goes_to("Repositories");
    me.press("api");
    me.press("notes.txt");
    me.press("Edit");
    me.press_field("Text of the file");
    me.types("X");
    me.opens_settings("General", "Updates");
    me.press("Check now");
    me.press("Download");
    me.press("Restart now");
    me.sees("Save changes before closing?");
    me.press("Cancel");
    me.press("Restart now");
    me.press("Discard");
    // It could not be installed, so what one wrote is still there.
    me.press("Download");
    let file = me.sb.path("repos/api/notes.txt");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "orig");
    me.press("Restart now");
    me.press("Save");
    me.press("Download");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "origX");
    me.press("Restart now");
    me.sees("Download");
}

#[test]
fn what_the_system_installs_is_only_told_of() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    me.opens_settings("General", "Updates");
    me.sees("Updates are off: this build was not installed from a release package.");
    let (key, sign) = keys();
    let dir = tempfile::tempdir().unwrap();
    from(me, &Server::empty(), key.clone(), Install::Deb, &dir);
    me.press("Check now");
    me.sees("/latest.json");
    let server = Server::start(&sign, "9.9.9", b"deb", &sign(b"deb"));
    from(me, &server, key, Install::Deb, &dir);
    me.press("Check now");
    me.sees("Detached 9.9.9 is out. The package manager updates it.");
    me.sees("Open releases page");
    let look = me.stands_still();
    assert_eq!(look.buttons("Download"), 0);
    me.press("Back");
    me.sees("Version 9.9.9 is out");
}

#[test]
fn a_renewed_package_tells_the_person_to_restart() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    let (key, sign) = keys();
    let server = Server::start(&sign, "9.9.9", b"deb", &sign(b"deb"));
    let dir = tempfile::tempdir().unwrap();
    from(me, &server, key, Install::Deb, &dir);
    me.opens_settings("General", "Updates");
    me.press("Check now");
    me.sees("Detached 9.9.9 is out. The package manager updates it.");
    me.press("Back");
    me.sees("Version 9.9.9 is out");

    let display = detached_core::owner::DisplayEnv {
        version: Some("9.9.9".into()),
        ..Default::default()
    };
    let shown = me.cx.update(|_, cx| detached_app::owner::show(display, cx));
    me.cx.foreground_executor().block_test(shown).unwrap();

    me.sees("Version 9.9.9 is installed");
    me.sees("Restart");
    me.press("Version 9.9.9 is installed");
    me.sees("Detached 9.9.9 is installed. Restart to use it.");
    me.sees("Restart now");
    assert_eq!(me.stands_still().buttons("Open releases page"), 0);
}

struct Refuses(Arc<Mutex<Vec<String>>>);

impl HostInstaller for Refuses {
    fn install(&self, version: &str, _: &Cancel) -> Result<()> {
        self.0.lock().unwrap().push(version.into());
        Err(Error::Other(
            "The package manager refused the update".into(),
        ))
    }

    fn restart(&self) -> Result<()> {
        self.0.lock().unwrap().push("restart".into());
        Ok(())
    }
}

#[test]
fn a_machine_that_serves_is_updated_and_restarted_only_after_a_yes() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    let (key, sign) = keys();
    let server = Server::start(&sign, "9.9.9", b"deb", &sign(b"deb"));
    let dir = tempfile::tempdir().unwrap();
    from(me, &server, key, Install::Deb, &dir);
    let done = Arc::new(Mutex::new(vec![]));
    me.cx.update(|_, cx| serve_host(Refuses(done.clone()), cx));
    me.goes_to("Machines");
    me.press("Update");
    me.press("Cancel");
    me.sees_no("Update and restart");
    assert!(done.lock().unwrap().is_empty());
    me.press("Update");
    me.press_and_at_once("Update and restart", &["secondary-n"]);
    me.sees("The package manager refused the update");
    me.goes_to("Machines");
    assert_eq!(*done.lock().unwrap(), ["9.9.9"]);
    me.press("Restart");
    me.press("Cancel");
    me.press("Restart");
    me.press_by("Cancel", "Restart");
    let both = done.clone();
    me.comes_to("it does not restart", |_| {
        *both.lock().unwrap() == ["9.9.9", "restart"]
    });
}

#[test]
fn a_restart_names_only_chats_that_are_working() {
    let me = &mut begins_to(Place::Here, "Done task\nfake: say All done", "{}");
    me.hears("All done");
    me.goes_to("Home");
    me.press("New chat");
    me.sees("What should we work on");
    me.says("Busy task\nfake: wait gate; say Finished");
    me.sees("Thinking");
    let _served = installed(me);
    me.opens_settings("General", "Updates");
    me.press("Check now");
    me.press("Download");
    me.press("Restart now");
    me.sees("Restarting ends");
    let look = me.stands_still();
    assert!(
        look.times("Busy task") > 0 && look.times("Done task") == 0,
        "{}",
        look.describe()
    );
    me.press("Not now");
    me.press("Back");
    std::fs::write(me.sb.path("claude/gate"), "").unwrap();
    me.hears("Finished");
    me.opens_settings("General", "Updates");
    me.press("Restart now");
    me.sees_no("Restarting ends");
    me.sees("Download");
}

#[test]
fn a_local_service_update_names_running_work_and_asks_about_unsaved_files() {
    let me = &mut begins_to(Place::Here, "Mend it\nfake: hang", "{}");
    me.sees("Thinking");
    me.goes_to("Repositories");
    me.press("api");
    me.press("README.md");
    me.press("Edit");
    me.types("My ");
    me.sees("not saved");

    let (key, sign) = keys();
    let server = Server::start(&sign, "9.9.9", b"deb", &sign(b"deb"));
    let dir = tempfile::tempdir().unwrap();
    from(me, &server, key, Install::Deb, &dir);
    let done = Arc::new(Mutex::new(vec![]));
    me.cx.update(|_, cx| serve_host(Refuses(done.clone()), cx));
    let file = me.sb.path("repos/api/README.md");

    me.goes_to("Machines");
    me.press("Update");
    me.sees("This closes the window and ends Mend it · Mend it.");
    me.press("Update and restart");
    me.sees("Save changes before closing?");
    me.press("Cancel");
    me.sees_no("Save changes before closing?");
    assert!(done.lock().unwrap().is_empty());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "hello\n");

    me.press("Update");
    me.press("Update and restart");
    me.sees("Save changes before closing?");
    me.press("Discard");
    me.sees("The package manager refused the update");
    assert_eq!(*done.lock().unwrap(), ["9.9.9"]);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "hello\n");

    me.press("Restart");
    me.sees("This closes the window and ends Mend it · Mend it.");
    me.press_by("Cancel", "Restart");
    me.sees("Save changes before closing?");
    me.press_by("Cancel", "Save");
    let both = done.clone();
    me.comes_to("it does not restart", |_| {
        *both.lock().unwrap() == ["9.9.9", "restart"]
    });
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "My hello\n");
}

#[test]
fn a_failed_update_install_from_the_menu_tells_the_person() {
    let me = &mut Person::at(Place::Here, |_| {});
    let _served = installed(me);
    me.opens_settings("General", "Updates");
    me.press("Check now");
    me.press("Download");
    me.sees("Restart now");
    me.press("Back");
    me.sees("Version 9.9.9 is ready");
    me.press("Restart");
    me.sees("Update to 9.9.9 failed");
    me.sees("Update failed:");
    me.sees("Stays until dismissed");
}

#[cfg(unix)]
#[test]
fn an_update_names_a_running_terminal_command_and_not_an_idle_prompt() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    me.press("Terminal");
    me.types(&crate::terminals::says_42("ok"));
    me.key("enter");
    me.sees("ok-42");
    let _served = installed(me);
    me.opens_settings("General", "Updates");
    me.press("Check now");
    me.press("Download");
    me.sees("Detached 9.9.9 is ready and installs on Restart now.");
    me.press("Restart now");
    // Idle prompt asks nothing; the fake zip fails to install and offers Download again.
    me.sees("Download");
    me.sees_no("Restarting ends");
    me.press("Download");
    me.sees("Detached 9.9.9 is ready and installs on Restart now.");
    me.press("Back");
    me.press_tab("api");
    me.types("sleep 60");
    me.key("enter");
    me.press_tab("sleep");
    me.opens_settings("General", "Updates");
    me.press("Restart now");
    me.sees("Restarting ends");
    me.sees("sleep");
    me.press("Not now");
    me.press("Back");
    me.press_tab("sleep");
    me.key("ctrl-c");
    me.press_tab("api");
}

#[test]
fn work_and_edits_begun_during_an_update_are_asked_about() {
    let me = &mut Person::at(Place::Here, |sb| {
        let api = common::pushed(sb, "api");
        common::write(&api, [("notes.txt", "orig\n"), ("other.txt", "other\n")]);
        sb.git(&api, &["add", "-A"]);
        sb.git(&api, &["commit", "-qm", "Add files"]);
    });
    me.goes_to("Repositories");
    me.press("api");
    me.press("notes.txt");
    me.press("Edit");
    me.types("A");
    me.finds_written("Aorig");

    let (tx, rx) = futures::channel::oneshot::channel::<bool>();
    me.cx.update(|w, cx| {
        detached_app::dock::confirm_restart(
            move |_, cx| cx.spawn(async move |_| rx.await.unwrap_or(false)),
            w,
            cx,
        );
    });
    me.sees("Save changes before closing?");
    me.press("Discard");

    // More typing in the discarded file and a newly edited file while the update installs.
    me.press_field("Text of the file");
    me.types("MORE ");
    me.finds_written("MORE");
    me.press("other.txt");
    me.press("Edit");
    me.types("NEW ");
    me.finds_written("NEW");

    tx.send(true).unwrap();
    me.sees("Save changes before closing?");
    me.sees("notes.txt");
    me.sees("other.txt");
    me.press("Cancel");
    me.press_tab("notes.txt");
    me.finds_written("MORE");

    me.key("secondary-s");
    me.sees_no("notes.txt, not saved");
    me.press_tab("other.txt");
    me.key("secondary-s");
    me.sees_no("other.txt, not saved");

    let (tx, rx) = futures::channel::oneshot::channel::<bool>();
    me.cx.update(|w, cx| {
        detached_app::dock::confirm_restart(
            move |_, cx| cx.spawn(async move |_| rx.await.unwrap_or(false)),
            w,
            cx,
        );
    });
    me.key("secondary-n");
    me.types("Work during update\nfake: wait gate; say Done");
    me.key("enter");
    me.sees("Working 1");
    tx.send(true).unwrap();
    me.sees("Restart");
    me.press("Cancel");
    std::fs::write(me.sb.path("claude/gate"), "").unwrap();
    me.sees("Done");
}

#[test]
fn an_update_in_an_unwritable_folder_offers_releases_instead_of_download() {
    let me = &mut Person::at(Place::Here, |_| {});
    let (key, sign) = keys();
    let server = Server::start(&sign, "9.9.9", NOT_A_ZIP, &sign(NOT_A_ZIP));
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("missing/Detached.app");
    from(me, &server, key, Install::Mac(app), &dir);
    me.opens_settings("General", "Updates");
    me.press("Check now");
    me.sees("Move Detached to Applications, or ask an administrator.");
    me.sees("Open releases page");
    me.sees_no("Download");
    me.press("Back");
    me.sees("Version 9.9.9 is out");
    me.sees_no("Update to 9.9.9");
}

#[test]
fn the_restart_warning_updates_as_live_work_ends() {
    let me = &mut begins_to(
        Place::Here,
        "Wait task\nfake: wait gate; say Finished",
        "{}",
    );
    me.sees("Thinking");
    let _served = installed(me);
    me.opens_settings("General", "Updates");
    me.press("Check now");
    me.press("Download");
    me.press("Restart now");
    me.sees("Restarting ends Wait task · Wait task.");
    std::fs::write(me.sb.path("claude/gate"), "").unwrap();
    me.sees_no("Restarting ends");
    me.press("Restart now");
    me.sees("Download");
}

#[test]
fn quitting_while_installing_asks_and_an_undone_update_is_told_at_start() {
    let me = &mut Person::at(Place::Here, |sb| {
        detached_core::update::mark_undone(&sb.state.data_dir);
    });
    me.sees("The last update did not finish, so the previous version started instead.");
    assert!(!detached_core::update::take_undone(&me.sb.state.data_dir));
    let _served = installed(me);
    me.opens_settings("General", "Updates");
    me.press("Check now");
    me.press("Download");
    let held = me.work_waits();
    me.press("Restart now");
    me.sees("Installing 9.9.9…");
    me.cx.update(|_, cx| detached_app::dock::quit(cx));
    me.sees("Quit Detached and stop live work?");
    me.sees("the update to 9.9.9, being installed");
    me.press("Cancel");
    me.sees_no("Quit Detached and stop live work?");
    drop(held);
    me.sees("Download");
}

#[test]
fn restarting_for_an_update_names_paired_machines_to_update_first() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    let _served = installed(me);
    me.opens_settings("General", "Updates");
    me.press("Check now");
    me.press("Download");
    me.sees("Detached 9.9.9 is ready and installs on Restart now.");
    me.press("Restart now");
    me.sees("Update Home first");
    me.press("Not now");
    me.press("Back");
    me.sees("Version 9.9.9 is ready");
    me.press("Restart");
    me.sees("Update Home first");
    me.press("Cancel");
}

#[test]
fn a_host_service_hides_desktop_updates_in_the_sidebar() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    let (key, sign) = keys();
    let server = Server::start(&sign, "9.9.9", b"deb", &sign(b"deb"));
    let dir = tempfile::tempdir().unwrap();
    from(me, &server, key, Install::Deb, &dir);
    me.opens_settings("General", "Updates");
    me.press("Check now");
    me.sees("Detached 9.9.9 is out. The package manager updates it.");
    me.press("Back");
    me.sees("Version 9.9.9 is out");

    let done = Arc::new(Mutex::new(vec![]));
    me.cx.update(|_, cx| serve_host(Refuses(done), cx));
    me.sees_no("Version 9.9.9 is out");

    let display = detached_core::owner::DisplayEnv {
        version: Some("9.9.9".into()),
        ..Default::default()
    };
    let shown = me.cx.update(|_, cx| detached_app::owner::show(display, cx));
    me.cx.foreground_executor().block_test(shown).unwrap();
    me.stands_still();
    me.sees_no("Version 9.9.9 is installed");

    me.opens_settings("General", "Updates");
    me.sees("Detached runs here as a service");
    me.sees("Its version, update and restart are on Machines");
}
