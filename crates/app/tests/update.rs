//! The updater's marker on Settings in the menu and its Updates page in Settings.

use std::path::PathBuf;

use crate::common::*;
use detached_app::chat;
use detached_app::{files, pages, settings, terminal};
use detached_core::adapters::Version;
use detached_core::os::canonical;
use detached_core::update::testutil::{Server, keys};
use detached_core::update::{Install, Release};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{ElementId, SharedString, TestAppContext, VisualTestContext};
use kernel::update::{State, Update};
use tempfile::TempDir;

const BUTTONS: [&str; 5] = ["check", "download", "cancel", "restart", "releases"];

fn set(cx: &mut VisualTestContext, f: impl FnOnce(&mut Update)) {
    cx.update(|_, cx| {
        Update::global(cx).update(cx, |u, cx| {
            f(u);
            cx.notify();
        })
    });
    settle(cx);
}

fn release() -> Release {
    Release {
        version: Version::new(9, 9, 9),
        url: String::new(),
        signature: String::new(),
    }
}

fn offer(cx: &mut VisualTestContext, install: Install) -> Option<String> {
    set(cx, |u| {
        (u.install, u.release, u.state) = (Some(install), Some(release()), State::Offered)
    });
    label(cx, "update")
}

fn label(cx: &mut VisualTestContext, id: &'static str) -> Option<String> {
    cx.find(id).and_then(|e| e.label().map(String::from))
}

fn page(cx: &mut VisualTestContext) -> (String, Vec<&'static str>) {
    cx.update(|_, cx| settings::open(cx, "updates"));
    settle(cx);
    let buttons = BUTTONS.into_iter();
    let shown = buttons.filter(|b| cx.find(format!("settings.update.{b}")).is_some());
    let shown = shown.collect();
    (label(cx, "settings.update.state").unwrap(), shown)
}

fn state(cx: &mut VisualTestContext) -> State {
    cx.update(|_, cx| Update::global(cx).read(cx).state.clone())
}

/// The app as an install fed by `server`, with packages downloading to the returned dir.
fn feed(cx: &mut VisualTestContext, server: &Server, key: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let (base, key, path) = (server.base.clone(), key.to_string(), dir.path().into());
    set(cx, |u| {
        u.install = Some(Install::Windows);
        (u.feed.base, u.feed.key, u.feed.version, u.feed.dir) = (base, key, "0.3.0".into(), path);
    });
    dir
}

#[gpui_kit::test]
fn an_offered_update_shows_at_the_foot_of_the_menu(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    assert!(cx.find("update").is_none(), "nothing is offered by default");
    assert_eq!(
        offer(cx, Install::Windows).as_deref(),
        Some("Update to 9.9.9")
    );
    let deb = offer(cx, Install::Deb);
    assert_eq!(deb.as_deref(), Some("Version 9.9.9 is out"));
}

#[gpui_kit::test]
fn the_marker_shows_the_percent_and_opens_the_updates_page(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    offer(cx, Install::Windows);
    let at = |received, total| State::Downloading { received, total };
    set(cx, |u| u.state = at(42, Some(100)));
    assert_eq!(label(cx, "update").as_deref(), Some("Updating 42%"));
    set(cx, |u| u.state = at(42, None));
    assert_eq!(label(cx, "update").as_deref(), Some("Update to 9.9.9"));
    set(cx, |u| u.state = State::Ready);
    assert_eq!(
        label(cx, "update").as_deref(),
        Some("Version 9.9.9 is ready")
    );
    cx.click("update");
    let tab = cx.find("settings.nav.updates").unwrap();
    assert_eq!(tab.selected(), Some(true));
    assert!(cx.find("settings.update.restart").is_some());
}

#[gpui_kit::test]
fn the_page_shows_each_state_with_its_buttons(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    offer(cx, Install::Windows);
    let states = [
        (State::Idle, "Not checked yet", &["check"][..]),
        (State::Checking, "Checking…", &["check"]),
        (State::UpToDate, "Up to date", &["check"]),
        (
            State::Offered,
            "Detached 9.9.9 is available.",
            &["check", "download"],
        ),
        (
            State::Downloading {
                received: 50,
                total: Some(200),
            },
            "Downloading 9.9.9: 25%",
            &["check", "cancel"],
        ),
        (
            State::Downloading {
                received: 2_500_000,
                total: None,
            },
            "Downloading 9.9.9: 2.4 MB",
            &["check", "cancel"],
        ),
        (State::Verifying, "Verifying 9.9.9…", &["check"]),
        (
            State::Ready,
            "Detached 9.9.9 is ready and installs on Restart now.",
            &["check", "restart"],
        ),
        (State::Installing, "Installing 9.9.9…", &["check"]),
        (State::Failed("boom".into()), "boom", &["check", "download"]),
    ];
    for (s, text, buttons) in states {
        set(cx, |u| u.state = s.clone());
        assert_eq!(page(cx), (text.to_string(), buttons.to_vec()), "{s:?}");
    }
    let version = label(cx, "settings.update.version").unwrap();
    assert_eq!(version, format!("Detached {}", env!("CARGO_PKG_VERSION")));
}

#[gpui_kit::test]
fn the_page_names_the_git_it_runs(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    cx.update(|_, cx| settings::open(cx, "updates"));
    let git = detached_core::api::env_info(&cx.sb.state);
    let version = git.git_version.replace("git version", "Git");
    wait_until(cx, |cx| {
        label(cx, "settings.git").as_ref() == Some(&version)
    });
    assert_eq!(label(cx, "settings.git.path"), Some(git.git_path));
}

#[gpui_kit::test]
fn a_build_that_is_not_an_install_says_updates_are_off(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let off = "Updates are off: this build was not installed from a release package.";
    assert_eq!(page(cx), (off.to_string(), vec![]));
}

#[gpui_kit::test]
fn a_deb_offers_the_releases_page_and_never_a_download(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    offer(cx, Install::Deb);
    let text = "Detached 9.9.9 is out. The package manager updates it.";
    assert_eq!(page(cx), (text.to_string(), vec!["check", "releases"]));
}

#[gpui_kit::test]
fn a_failed_background_check_says_nothing_and_is_shown_on_the_page(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let (key, _) = keys();
    let server = Server::empty();
    let _dir = feed(cx, &server, &key);
    cx.update(|_, cx| kernel::update::start(cx));
    wait_until(cx, |cx| matches!(state(cx), State::Failed(_)));
    assert!(cx.find("update").is_none());
    assert!(cx.find("notices").is_none());
    let (text, buttons) = page(cx);
    assert!(text.contains("/latest.json"), "{text}");
    assert_eq!(buttons, ["check"]);
}

#[gpui_kit::test]
fn the_page_cancels_a_download_and_offers_it_again(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let (key, sign) = keys();
    let package = vec![7; 256 << 10];
    let server = Server::start(&sign, "9.9.9", &package, &sign(&package));
    let dir = feed(cx, &server, &key);
    page(cx);
    cx.click("settings.update.check");
    wait_until(cx, |cx| state(cx) == State::Offered);
    let hold = server.hold();
    cx.click("settings.update.download");
    let half = package.len() as u64 / 2;
    wait_until(
        cx,
        |cx| matches!(state(cx), State::Downloading { received, .. } if received == half),
    );
    // Settings stand in the menu's place.
    cx.update(|_, cx| settings::close(cx));
    assert_eq!(label(cx, "update").as_deref(), Some("Updating 50%"));
    page(cx);
    assert!(
        cx.activity(|a, _| a.ops.is_empty()),
        "the download is no job"
    );
    cx.click("settings.update.cancel");
    let (text, buttons) = page(cx);
    assert_eq!(text, "Downloading 9.9.9: 50%", "it runs until it ends");
    assert_eq!(buttons, ["check", "cancel"]);
    drop(hold);
    wait_until(cx, |cx| state(cx) == State::Offered);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    assert_eq!(page(cx).1, ["check", "download"]);
}

#[gpui_kit::test]
fn restart_now_names_the_live_chats_and_shells_first(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    offer(cx, Install::Windows);
    set(cx, |u| u.state = State::Ready);
    cx.update(|_, cx| {
        let talked = chat::session("/x/api", 0, cx);
        talked.update(cx, |s, _| s.topic = Some("fix the login".into()));
        chat::session("/x/web", 0, cx);
    });
    cx.press("secondary-t");
    wait_until(cx, |cx| cx.update(|_, cx| !terminal::live(cx).is_empty()));
    page(cx);
    // PowerShell retitles its tab after it starts; the warning names the shells at the click.
    let shell = cx.update(|_, cx| terminal::live(cx)).join(", ");
    cx.click("settings.update.restart");
    let warning = format!("Restarting ends api/ · fix the login, {shell}.");
    assert_eq!(label(cx, "settings.update.warning"), Some(warning));
    assert_eq!(state(cx), State::Ready);
    cx.click("settings.update.keep");
    assert!(cx.find("settings.update.warning").is_none());
    assert_eq!(state(cx), State::Ready);
}

#[gpui_kit::test]
fn restart_now_installs_the_package_and_a_failure_shows_on_the_page(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let (key, sign) = keys();
    let server = Server::start(&sign, "9.9.9", b"not a zip", &sign(b"not a zip"));
    let dir = feed(cx, &server, &key);
    let app = dir.path().join("Detached.app");
    std::fs::create_dir(&app).unwrap();
    let mac = Install::Mac(app.clone());
    set(cx, |u| u.install = Some(mac));
    page(cx);
    cx.click("settings.update.check");
    wait_until(cx, |cx| state(cx) == State::Offered);
    cx.click("settings.update.download");
    wait_until(cx, |cx| state(cx) == State::Ready);
    cx.click("settings.update.restart");
    wait_until(cx, |cx| matches!(state(cx), State::Failed(_)));
    let (text, buttons) = page(cx);
    assert!(!text.is_empty());
    assert_eq!(buttons, ["check", "download"]);
    assert!(app.is_dir());
    let expected = if cfg!(target_os = "macos") {
        vec![dir.path().join(".Detached.app.update.lock"), app]
    } else {
        vec![app]
    };
    let mut left: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    left.sort();
    assert_eq!(left, expected, "unexpected files after the failed update");
}

fn editor_text(cx: &mut VisualTestContext) -> Option<String> {
    let code = ElementId::from("viewer.code");
    cx.update(|w, cx| {
        w.render_frame(cx);
        let all = w.find_all("input-state").into_iter();
        let mut editors = all.filter(|e| e.path().contains(&code));
        editors.next()?.value().map(Into::into)
    })
}

fn edit_loose(cx: &mut TestApp, name: &str, text: &str) -> (PathBuf, SharedString) {
    let file = cx.sb.path(name);
    std::fs::write(&file, text).unwrap();
    let path = file.clone();
    cx.update(|_, cx| files::open_paths(cx, vec![path]));
    settle(cx);
    wait_until(cx, |cx| editor_text(cx).as_deref() == Some(text));
    let tab = SharedString::from(format!("doc.loose.{}", canonical(&file).unwrap().display()));
    act(cx, "file.edit");
    cx.input("X");
    wait_until(cx, |cx| {
        cx.find(tab.clone())
            .and_then(|t| t.label().map(|l| l.ends_with(", not saved")))
            == Some(true)
    });
    (file, tab)
}

#[gpui_kit::test]
fn restart_now_asks_about_unsaved_edits_before_installing(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let (file, tab) = edit_loose(cx, "notes.txt", "orig");
    // Settings stand in the file's place.
    let dirty = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| settings::close(cx));
        let tab = cx.find(tab.clone()).unwrap();
        tab.label().is_some_and(|l| l.ends_with(", not saved"))
    };
    let (key, sign) = keys();
    let server = Server::start(&sign, "9.9.9", b"not a zip", &sign(b"not a zip"));
    let dir = feed(cx, &server, &key);
    let app = dir.path().join("Detached.app");
    std::fs::create_dir(&app).unwrap();
    set(cx, |u| u.install = Some(Install::Mac(app)));
    page(cx);
    cx.click("settings.update.check");
    wait_until(cx, |cx| state(cx) == State::Offered);
    cx.click("settings.update.download");
    wait_until(cx, |cx| state(cx) == State::Ready);

    cx.click("settings.update.restart");
    assert!(cx.find("closing").is_some());
    assert_eq!(state(cx), State::Ready);
    cx.click("closing.cancel");
    settle(cx);
    assert_eq!(state(cx), State::Ready);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "orig");

    cx.click("settings.update.restart");
    assert!(cx.find("closing").is_some());
    cx.click("closing.go");
    wait_until(cx, |cx| matches!(state(cx), State::Failed(_)));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "orig");
    assert!(dirty(cx), "a failed install keeps unsaved edits");
    page(cx);

    cx.click("settings.update.download");
    wait_until(cx, |cx| state(cx) == State::Ready);
    cx.click("settings.update.restart");
    assert!(cx.find("closing").is_some());
    cx.click("closing.main");
    wait_until(cx, |cx| matches!(state(cx), State::Failed(_)));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "Xorig");
    assert!(!dirty(cx));
}

#[gpui_kit::test]
fn restart_at_the_foot_of_the_menu_says_what_it_ends(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    offer(cx, Install::Windows);
    assert!(cx.find("update.restart").is_none());
    set(cx, |u| u.state = State::Ready);
    cx.update(|_, cx| {
        let talked = chat::session("/x/api", 0, cx);
        talked.update(cx, |s, _| s.topic = Some("work".into()));
    });
    cx.click("update.restart");
    assert!(cx.find("update.live").is_some());
    cx.click("update.live.cancel");
    assert!(cx.find("update.live").is_none());
    assert_eq!(state(cx), State::Ready);
}

#[gpui_kit::test]
fn restart_anyway_asks_about_unsaved_edits_after_the_live_warning(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let (file, _) = edit_loose(cx, "notes.txt", "orig");
    offer(cx, Install::Windows);
    set(cx, |u| u.state = State::Ready);
    cx.update(|_, cx| {
        let talked = chat::session("/x/api", 0, cx);
        talked.update(cx, |s, _| s.topic = Some("work".into()));
    });
    page(cx);
    cx.click("settings.update.restart");
    assert!(cx.find("settings.update.warning").is_some());
    assert!(cx.find("closing").is_none());

    cx.click("settings.update.anyway");
    assert!(cx.find("closing").is_some());
    assert_eq!(state(cx), State::Ready);
    cx.click("closing.cancel");
    settle(cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "orig");

    cx.click("settings.update.restart");
    cx.click("settings.update.anyway");
    cx.click("closing.main");
    wait_until(cx, |_| {
        std::fs::read_to_string(&file).is_ok_and(|s| s == "Xorig")
    });
}

#[gpui_kit::test]
fn downloading_update_percent_keeps_stable_width_at_130_percent(cx: &mut TestAppContext) {
    use gpui_kit::{px, size};

    let cx = &mut open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
    });
    cx.simulate_resize(size(px(1300.), px(700.)));
    offer(cx, Install::Windows);

    set(cx, |u| {
        u.state = State::Downloading {
            received: 1,
            total: Some(100),
        }
    });
    let at_1 = cx.find("update").unwrap().bounds();

    for pct in [42, 100] {
        set(cx, |u| {
            u.state = State::Downloading {
                received: pct,
                total: Some(100),
            }
        });
        assert_eq!(cx.find("update").unwrap().bounds(), at_1);
    }
}

#[gpui_kit::test]
fn host_update_confirm_sheet_pins_footer_at_720x480_with_large_text(cx: &mut TestAppContext) {
    use detached_core::error::Result;
    use detached_core::state::Cancel;
    use kernel::update::{HostInstaller, serve_host};

    struct Installer;
    impl HostInstaller for Installer {
        fn install(&self, _: &str, _: &Cancel) -> Result<()> {
            Ok(())
        }
        fn restart(&self) -> Result<()> {
            Ok(())
        }
    }

    let (key, sign) = keys();
    let server = Server::start(&sign, "9.9.9", b"deb", &sign(b"deb"));
    let cx = &mut open_app(cx);
    compact_large_text(cx);
    cx.update(|_, cx| {
        Update::global(cx).update(cx, |update, _| {
            update.install = Some(Install::Deb);
            update.feed.base = server.base.clone();
            update.feed.key = key;
        });
        serve_host(Installer, cx);
    });
    cx.update(|w, cx| pages::open(pages::MACHINES, w, cx));
    wait_until(cx, |cx| cx.find("settings.hostUpdate.install").is_some());
    reveal(cx, "body", "settings.hostUpdate.install");
    cx.click("settings.hostUpdate.install");
    wait_until(cx, |cx| cx.find("settings.hostUpdate.accept").is_some());
    assert_reachable(cx, "settings.hostUpdate.cancel");
    assert_reachable(cx, "settings.hostUpdate.accept");
}
