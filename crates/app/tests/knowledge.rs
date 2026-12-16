use std::path::Path;

use crate::common::*;
use detached_app::{actions, settings};
use detached_core::adapters::{self, CLAUDE};
use detached_core::backend::{Kind, Spec};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{ElementId, Role, TestAppContext, VisualTestContext};
use kernel::doc::{Doc, Location};
use kernel::session::{Item, Session, State};
use kernel::workspace::Workspace;
use ui::menu;

fn path(p: impl AsRef<Path>) -> String {
    p.as_ref().display().to_string()
}

fn find_repo_row(cx: &mut VisualTestContext, repo: &str) -> ElementId {
    cx.update(|w, cx| {
        w.render_frame(cx);
        (0usize..)
            .map_while(|i| {
                let id = ElementId::from(("sidebar.row", i));
                let row = w.try_find(id.clone())?;
                Some((id, row))
            })
            .find_map(|(id, row)| {
                (row.role() == Some(Role::ListItem)
                    && row
                        .description()
                        .is_some_and(|d| d.lines().next() == Some(repo)))
                .then_some(id)
            })
            .unwrap_or_else(|| panic!("no sidebar row for {repo}"))
    })
}

fn setup_two_repos(sb: &Sandbox) {
    let api = sb.path("ws/api");
    let docs = sb.path("ws/docs");
    for (dir, file, body) in [
        (&api, "lib.rs", "pub fn x() {}\n"),
        (&docs, "guide.md", "# Guide\n"),
    ] {
        std::fs::create_dir_all(dir).unwrap();
        sb.git(dir, &["init", "-q", "-b", "main"]);
        sb.commit(dir, file, body, "init");
    }
    let folder = sb.path("ws").display().to_string();
    sb.state.add_folder(None, folder).unwrap();
    let fake = detached_core::testutil::claude::fake();
    let cfg = adapters::Config {
        cli: [(CLAUDE.id.into(), fake.display().to_string())].into(),
        ..Default::default()
    };
    sb.state.set_block(adapters::BLOCK, cfg).unwrap();
}

#[gpui_kit::test]
fn ui_marks_repo_read_only_hides_write_actions_excludes_from_sessions_and_passes_to_chat(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, setup_two_repos);
    let api = path(cx.sb.path("ws/api"));
    let docs = path(cx.sb.path("ws/docs"));

    open_tab(cx, "tab.repos");
    wait_until(cx, |cx| cx.workspace(|w, _| w.repos().len() == 2));

    // Mark docs read-only via sidebar context menu.
    let docs_row = find_repo_row(cx, &docs);
    cx.update(|w, cx| w.right_click(docs_row, cx));
    cx.update(|w, cx| assert!(menu::pick("Use as knowledge base", w, cx)));
    wait_until(cx, |cx| cx.workspace(|w, _| w.is_read_only(&docs)));

    // Sidebar shows the "Knowledge base" group header.
    wait_until(cx, |cx| cx.find("sidebar.knowledge").is_some());

    // Write actions disappear from the read-only repo's context menu; Fetch/Update/Make writable stay.
    let docs_row = find_repo_row(cx, &docs);
    cx.update(|w, cx| w.right_click(docs_row.clone(), cx));
    cx.update(|w, cx| {
        assert!(!menu::pick("New chat here", w, cx));
        assert!(!menu::pick("Branches…", w, cx));
        assert!(!menu::pick("New Branch…", w, cx));
        assert!(!menu::pick("Worktrees…", w, cx));
        assert!(!menu::pick("Prune Remote Branches", w, cx));
        assert!(menu::pick("Copy Path", w, cx));
    });

    // Opening a file in the read-only repo shows the "Read only" note in the viewer header.
    cx.update(|_, cx| {
        Workspace::global(cx).update(cx, |w, cx| {
            w.show(
                Doc::File(Location {
                    repo: docs.clone(),
                    rev: None,
                    path: "guide.md".into(),
                    line: None,
                    doc: None,
                }),
                cx,
            );
        });
    });
    wait_until(cx, |cx| cx.find("viewer.readOnly").is_some());
    assert_eq!(
        cx.find("viewer.readOnly")
            .and_then(|e| e.label().map(String::from)),
        Some("Read only".into())
    );

    // Repository settings page shows the knowledge base toggle and entry.
    cx.update(|_, cx| settings::open_repo(cx, "repository", docs.clone()));
    wait_until(cx, |cx| cx.find("settings.repo.knowledge").is_some());
    assert_eq!(
        cx.find("settings.repo.knowledge")
            .and_then(|e| e.label().map(String::from)),
        Some("Make writable".into())
    );
    // Worktrees page disables worktrees on read-only repo.
    cx.update(|_, cx| settings::open_repo(cx, "worktrees", docs.clone()));
    wait_until(cx, |cx| cx.find("worktrees.readOnly").is_some());
    assert!(cx.find("worktrees.create").is_none());

    // New session picker excludes the read-only repo (only `api` appears).
    cx.update(|w, cx| {
        actions::dispatch(w, cx, "session.new");
    });
    wait_until(cx, |cx| cx.find("sessions.provision").is_some());
    assert!(cx.find(("sessions.repository", 0usize)).is_some());
    assert!(cx.find(("sessions.repository", 1usize)).is_none());

    // Starting a chat directly on the read-only repo is refused by the UI.
    cx.update(|_, cx| detached_app::chat::new_chat(docs.clone(), cx));
    settle(cx);
    assert!(cx.update(|_, cx| detached_app::chat::find(&docs, 0, cx).is_none()));

    // A chat on the writable repo gets the knowledge root read-only in fake_claude's args/prompt.
    let chat = cx.update(|_, cx| Session::open(Spec::new(&CLAUDE, &api, Kind::Chat), None, cx));
    wait_until(cx, |cx| {
        cx.update(|_, cx| chat.read(cx).state == State::Idle)
    });
    cx.update(|_, cx| chat.update(cx, |s, cx| s.prompt("argv".into(), cx)));
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            chat.read(cx).state == State::Idle
                && chat
                    .read(cx)
                    .items
                    .iter()
                    .any(|i| matches!(i, Item::Text(t) if t.contains("--add-dir")))
        })
    });
    let argv: String = cx.update(|_, cx| {
        chat.read(cx)
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect()
    });
    let args: Vec<String> = serde_json::from_str(&argv).expect("argv json");
    assert!(
        args.windows(2).any(|w| w[0] == "--add-dir" && w[1] == docs),
        "{args:?}"
    );
    assert!(
        args.windows(2).any(|w| {
            w[0] == "--append-system-prompt"
                && w[1].contains(&format!("Knowledge base, read only: docs — {docs}"))
        }),
        "{args:?}"
    );
    let disallowed = args
        .iter()
        .find(|a| a.starts_with("--disallowedTools="))
        .expect("disallowedTools");
    assert!(
        disallowed.contains("Edit(") && disallowed.contains("Write("),
        "{disallowed}"
    );
    drop(chat);

    // Toggle back to writable from Repository settings page.
    cx.update(|_, cx| settings::open_repo(cx, "repository", docs.clone()));
    wait_until(cx, |cx| cx.find("settings.repo.knowledge").is_some());
    cx.click("settings.repo.knowledge");
    wait_until(cx, |cx| cx.workspace(|w, _| !w.is_read_only(&docs)));
    assert!(cx.find("sidebar.knowledge").is_none());
}
