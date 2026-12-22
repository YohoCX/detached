#![cfg(unix)]

use std::fs;
use std::path::Path;

use crate::common::*;
use detached_app::{dock, files};
use detached_core::adapters::{self, CLAUDE, CouncilStart};
use detached_core::backend::{Mode, Setting};
use detached_core::inbox::{Message, Store, WorkerOutcome};
use detached_core::sessions::finish::{self, Job, Outcome, Target};
use detached_core::store::{Kind as ItemKind, RepoStore};
use detached_core::{api, processes, sessions};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{ElementId, TestAppContext, VisualTestContext, px, size};
use kernel::calls::ScopeId;
use kernel::doc::Doc;
use kernel::session::State;
use serde_json::json;

const PROCESS: &str = "finish-scope-probe";
const DIRTY_TEXT: &str = "Tracked local change\n";
const DRAFT_TEXT: &str = "Unsaved draft: Tracked local change\n";

fn switch_workspace(app: &mut VisualTestContext, name: &str, id: &str) {
    app.click("workspaces");
    let row = (0..4usize)
        .find(|i| label(app, ("places.row", *i)).as_deref() == Some(name))
        .expect("workspace is listed in Places");
    app.click(("places.row", row));
    wait_until(app, |app| app.workspace(|w, _| w.id() == Some(id)));
}

fn label(app: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    app.find(id)
        .and_then(|element| element.label().map(str::to_owned))
}

fn editor_text(app: &mut VisualTestContext) -> Option<String> {
    app.update(|w, cx| {
        w.render_frame(cx);
        w.find_all("input-state")
            .into_iter()
            .find(|element| element.path().contains(&ElementId::from("viewer.code")))?
            .value()
            .map(str::to_owned)
    })
}

fn enable_process(sb: &Sandbox, checkout: &Path) {
    processes::save(
        &sb.state,
        checkout,
        &processes::Definition {
            name: PROCESS.into(),
            command: "sleep 90".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let store = RepoStore::open(&sb.state, checkout).unwrap();
    let definition = store
        .list(&sb.state, ItemKind::Processes)
        .unwrap()
        .remove(0);
    store.accept(&sb.state, &definition).unwrap();
}

fn start_process(app: &mut VisualTestContext, checkout: &str) {
    let done = app.update(|_, cx| kernel::proc::start(cx, checkout, PROCESS, false));
    app.foreground_executor().block_test(done).unwrap();
}

fn running(app: &mut VisualTestContext, scope: &ScopeId, checkout: &str) -> bool {
    app.update(|_, cx| {
        kernel::proc::get_in(cx, scope, checkout, PROCESS)
            .is_some_and(|process| process.read(cx).running())
    })
}

#[gpui_kit::test]
fn workspace_finish_keeps_the_other_workspace_running_and_preserves_its_own_report(
    cx: &mut TestAppContext,
) {
    let mut fixture = None;
    let mut app = open_app_with(cx, |sb| {
        let main = repo(sb, "target");
        sb.commit(&main, "notes.txt", "Original text\n", "track notes");
        let checkout = sb.path("selected-checkout");
        sb.git(
            &main,
            &[
                "worktree",
                "add",
                "-b",
                "selected",
                checkout.to_str().unwrap(),
            ],
        );
        fs::write(checkout.join("notes.txt"), DIRTY_TEXT).unwrap();
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let busy = sessions::adopt(
            &sb.state,
            &ws,
            "Busy session",
            &[checkout.display().to_string()],
        )
        .unwrap();
        let empty = sessions::new_mission(&sb.state, Some(&ws)).unwrap().1;

        let other_path = sb.path("neighbor");
        fs::create_dir(&other_path).unwrap();
        sb.git(&other_path, &["init", "-q"]);
        sb.commit(&other_path, "neighbor.txt", "Neighbor file\n", "initial");
        let other = api::save_workspace(&sb.state, "Neighbor".into(), None).unwrap();
        api::add_folder(
            &sb.state,
            Some(other.clone()),
            other_path.display().to_string(),
        )
        .unwrap();
        enable_process(sb, &checkout);
        enable_process(sb, &other_path);

        claude(sb, &detached_core::testutil::claude::fake());
        detached_core::council::marks::mark_repo(&sb.state, main.to_str().unwrap()).unwrap();
        sb.state
            .change_block(adapters::BLOCK, |cfg: &mut adapters::Config| {
                cfg.council = CouncilStart::Free;
            })
            .unwrap();
        fixture = Some((ws, busy, empty, checkout, other, other_path));
    });
    app.simulate_resize(size(px(1440.), px(1200.)));
    let (ws, busy, empty, checkout, other, other_path) = fixture.unwrap();
    let scope = ScopeId::local(ws.clone());
    let neighbor_scope = ScopeId::local(other.clone());
    let checkout_path = checkout.to_str().unwrap();
    let neighbor_path = other_path.to_str().unwrap();

    switch_workspace(&mut app, "Neighbor", &other);
    let neighbor_file = other_path.join("neighbor.txt");
    app.update(|_, cx| files::open_paths(cx, vec![neighbor_file]));
    wait_until(&mut app, |app| app.find("doc.file.neighbor.txt").is_some());
    start_process(&mut app, neighbor_path);
    wait_until(&mut app, |app| running(app, &neighbor_scope, neighbor_path));
    switch_workspace(&mut app, "Default", &ws);
    app.click(format!("sessions.row.{}", busy.id));
    wait_until(&mut app, |app| {
        app.workspace(|w, _| w.session_id() == busy.id)
    });
    start_process(&mut app, checkout_path);

    let brief = "fake: wait finish-workspace; say Worker should stay stopped";
    let request = json!({"action": "work", "args": {"repo": checkout_path, "brief": brief}});
    let owner = (ws.clone(), busy.id.clone());
    let approved = sessions::mission::propose(
        &app.sb.state,
        &owner,
        mission_fixture(std::slice::from_ref(&request)),
    )
    .unwrap();
    sessions::mission::approve(
        &app.sb.state,
        &owner,
        approved.revision,
        "Test owner".into(),
        1,
    )
    .unwrap();
    let scratch = sessions::chat_root(&app.sb.state, &ws, &busy.id)
        .unwrap()
        .join("conductor");
    let conductor = app.update(|_, cx| {
        let chat = kernel::chat::local(
            ws.clone(),
            busy.id.clone(),
            scratch.to_str().unwrap().into(),
            0,
            vec![],
            cx,
        );
        chat.update(cx, |chat, cx| {
            chat.set_provider(&CLAUDE, cx);
            chat.set(Setting::Mode(Mode::Auto.as_str().into()), cx)
                .unwrap();
            assert!(chat.send(
                format!("act {}", request.to_string().replace(';', r"\u003b")),
                cx,
            ));
            chat.current().cloned().unwrap()
        })
    });
    let worker = |app: &mut VisualTestContext| {
        app.update(|_, cx| kernel::inbox::workers(&scope, cx).find(|run| run.read(cx).busy()))
    };
    wait_until(&mut app, |app| {
        worker(app).is_some()
            && running(app, &scope, checkout_path)
            && app.update(|_, cx| conductor.read(cx).state == State::Idle)
    });
    let conductor_id = app.update(|_, cx| conductor.read(cx).id.clone().unwrap());
    let worker = worker(&mut app).unwrap();
    let (worker_id, entry) = app.update(|_, cx| {
        let worker = worker.read(cx);
        (worker.id.clone().unwrap(), worker.entry_id().to_owned())
    });

    let edited = checkout.join("notes.txt");
    app.update(|_, cx| files::open_paths(cx, vec![edited.clone()]));
    wait_until(&mut app, |app| {
        editor_text(app).as_deref() == Some(DIRTY_TEXT)
    });
    app.press("secondary-a");
    app.input(DRAFT_TEXT);
    wait_until(&mut app, |app| {
        editor_text(app).as_deref() == Some(DRAFT_TEXT)
    });
    assert_eq!(fs::read_to_string(&edited).unwrap(), DIRTY_TEXT);

    app.click("rail.overview");
    app.click("overview.finish");
    wait_until(&mut app, |app| app.find("work.finish.wait").is_some());
    assert_eq!(
        label(&mut app, "work.finish.title").as_deref(),
        Some("Finish Workspace Default")
    );
    let jobs: Vec<_> = (0..16usize)
        .map_while(|i| label(&mut app, ("work.finish.job", i)))
        .collect();
    assert_eq!(jobs.len(), 8, "{jobs:?}");
    for expected in [
        "Unsaved file · notes.txt",
        "Active agent ·",
        "Process finish-scope-probe",
        "Archive session Busy session",
        &format!("Archive session {}", empty.name),
    ] {
        assert!(jobs.iter().any(|job| job.starts_with(expected)), "{jobs:?}");
    }
    assert!(jobs.iter().all(|job| !job.contains(neighbor_path)));
    wait_until(&mut app, |app| {
        (0..4usize).any(|i| {
            label(app, ("work.finish.checkout", i)).is_some_and(|line| {
                line.contains(checkout_path) && line.ends_with("1 changed file(s)")
            })
        })
    });
    app.click("work.finish.back");
    assert!(app.find("work.finish.sheet").is_none());
    assert!(finish::list(&app.sb.state, &ws).unwrap().is_empty());
    assert!(app.update(|_, cx| worker.read(cx).busy()));
    assert!(running(&mut app, &scope, checkout_path));
    assert!(running(&mut app, &neighbor_scope, neighbor_path));

    app.click("overview.finish");
    wait_until(&mut app, |app| app.find("work.finish.wait").is_some());
    app.click(("work.finish.summary", 0usize));
    app.input("Finish this workspace");
    app.click("work.finish.start");
    let store = Store::open(&app.sb.state).unwrap();
    let report = || -> Option<Message> {
        let saved = store.load().unwrap();
        let inbox = saved.inboxes.get(&conductor_id)?;
        let mut reports = inbox
            .messages
            .iter()
            .filter(|m| m.from == worker_id && m.report);
        let report = reports.next()?.clone();
        assert!(reports.next().is_none());
        Some(report)
    };
    let core = app.update(|_, cx| kernel::core(cx).clone());
    wait_until(&mut app, |app| {
        assert_eq!(label(app, "work.finish.error"), None);
        app.find("work.finish.start").is_none()
    });
    wait_until(&mut app, |_| report().is_some());
    let [record]: [_; 1] = finish::list(&core, &ws).unwrap().try_into().unwrap();
    assert_eq!(record.target, Target::Workspace);
    assert!(record.completed.is_some() && record.stopped_work);
    assert_eq!(record.summary.goal, "Finish this workspace");
    for id in [&busy.id, &empty.id] {
        assert!(sessions::get(&core, &ws, id).unwrap().archived.is_some());
    }
    assert!(
        record
            .jobs
            .iter()
            .any(|job| matches!(job, Job::Agent { entry: id, .. } if id == &entry))
    );
    assert!(
        matches!(record.results.get(&format!("agent:{entry}")), Some(Outcome::Confirmed(status)) if status == finish::AGENT_STOPPED_BY_OWNER)
    );
    assert!(
        record
            .jobs
            .iter()
            .all(|job| matches!(record.results.get(&job.key()), Some(Outcome::Confirmed(_))))
    );
    assert!(
        matches!(record.jobs.iter().find(|job| matches!(job, Job::Draft { .. })), Some(job) if matches!(record.results.get(&job.key()), Some(Outcome::Confirmed(status)) if status == "Draft saved"))
    );
    let tabs = app.update(|_, cx| {
        dock::tabs_of(&ws, cx)
            .into_iter()
            .map(|tab| tab.read(cx).doc.clone())
            .collect::<Vec<_>>()
    });
    assert!(
        tabs.iter()
            .all(|doc| matches!(doc, Doc::SessionOverview | Doc::NewTab)),
        "work tabs remained open: {tabs:?}"
    );
    wait_until(&mut app, |app| !running(app, &scope, checkout_path));
    assert!(finish::list(&core, &other).unwrap().is_empty());
    assert_eq!(fs::read_to_string(&edited).unwrap(), DIRTY_TEXT);
    assert_eq!(
        app.sb.git(&checkout, &["branch", "--show-current"]),
        "selected"
    );
    assert_eq!(
        app.sb.git(&checkout, &["status", "--porcelain"]),
        "M notes.txt"
    );
    let draft_key = scope.draft_key(edited.clone());
    assert_eq!(draft_key.load(&core.data_dir).unwrap().text, DRAFT_TEXT);

    app.click("overlay.close");
    assert!(app.find("work.finish.sheet").is_none());
    switch_workspace(&mut app, "Neighbor", &other);
    app.click("sessions.row.main");
    assert!(app.find("doc.file.neighbor.txt").is_some());
    assert!(running(&mut app, &neighbor_scope, neighbor_path));
    let stopped = app.update(|_, cx| kernel::proc::stop(cx, neighbor_path, PROCESS, false));
    app.foreground_executor().block_test(stopped).unwrap();
    switch_workspace(&mut app, "Default", &ws);
    let before_restart = report().unwrap();
    let worker_report = before_restart.worker.as_ref().unwrap();
    assert_eq!(worker_report.outcome, WorkerOutcome::Cancelled);
    assert!(worker_report.wake_suppressed);
    assert!(app.update(|_, cx| {
        conductor
            .read(cx)
            .items
            .iter()
            .all(|item| !matches!(item, kernel::session::Item::Woken))
    }));
    assert!(
        before_restart
            .text
            .contains("Stop requested by the owner from Finish work")
    );
    assert!(
        before_restart
            .text
            .contains("No commits between the recorded revisions.")
    );
    assert!(before_restart.text.contains("pre-existing, unchanged"));

    let TestApp { cx: window, sb } = app;
    drop(window);
    let mut next = cx.new_app();
    let mut app = boot_app(&mut next, &sb);
    app.click("rail.overview");
    app.click("overview.history");
    let link = format!("work.history.archive.{}", busy.id);
    wait_until(&mut app, |app| app.find(link.clone()).is_some());
    let worker_index = record
        .jobs
        .iter()
        .position(|job| matches!(job, Job::Agent { entry: id, .. } if id == &entry))
        .unwrap();
    let worker_job = format!("work.history.job.{}.{worker_index}", record.id);
    assert!(
        label(&mut app, worker_job).is_some_and(|row| row.starts_with("Active agent ·")
            && row.ends_with(finish::AGENT_STOPPED_BY_OWNER))
    );
    app.click(link);
    wait_until(&mut app, |app| {
        (0..2usize).any(|i| {
            app.find(("sessions.archive.expand", i)).is_some_and(|row| {
                row.label() == Some(busy.name.as_str()) && row.expanded() == Some(true)
            })
        })
    });
    assert_eq!(report(), Some(before_restart));

    app.update(|_, cx| files::open_paths(cx, vec![edited]));
    wait_until(&mut app, |app| {
        editor_text(app).as_deref() == Some(DRAFT_TEXT)
    });
}

fn summary_fields(app: &mut VisualTestContext) -> Vec<String> {
    app.update(|w, cx| {
        w.render_frame(cx);
        (0..4usize)
            .map(|i| {
                let id = ElementId::from(("work.finish.summary", i));
                w.find_all("input-state")
                    .into_iter()
                    .find(|e| e.path().contains(&id))
                    .and_then(|e| e.value().map(str::to_owned))
                    .unwrap_or_default()
            })
            .collect()
    })
}

#[gpui_kit::test]
fn a_conductor_s_finish_fills_the_form_and_waits_for_the_owner(cx: &mut TestAppContext) {
    let mut fixture = None;
    let mut app = open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let (_, session) = sessions::new_mission(&sb.state, Some(&ws)).unwrap();
        let owner = (ws.clone(), session.id.clone());
        let brief = sessions::mission::Brief {
            goal: "Faster search".into(),
            ..Default::default()
        };
        sessions::mission::propose(&sb.state, &owner, brief).unwrap();
        let item = |title: &str| sessions::tasks::Item {
            title: Some(title.into()),
            ..Default::default()
        };
        let items = vec![item("Parse"), item("Test")];
        let edit = sessions::tasks::Edit {
            items,
            ..Default::default()
        };
        sessions::tasks::edit(&sb.state, &ws, &session.id, &edit).unwrap();
        let done = sessions::tasks::Item {
            id: Some(1),
            done: Some(true),
            ..Default::default()
        };
        let edit = sessions::tasks::Edit {
            items: vec![done],
            ..Default::default()
        };
        sessions::tasks::edit(&sb.state, &ws, &session.id, &edit).unwrap();
        claude(sb, &detached_core::testutil::claude::fake());
        let other = api::save_workspace(&sb.state, "Neighbor".into(), None).unwrap();
        fixture = Some((ws, session, other));
    });
    app.simulate_resize(size(px(1440.), px(1200.)));
    let (ws, session, other) = fixture.unwrap();

    switch_workspace(&mut app, "Neighbor", &other);
    let scratch = sessions::chat_root(&app.sb.state, &ws, &session.id)
        .unwrap()
        .join("conductor");
    let finish =
        json!({"action": "finish", "args": {"result": "Index built", "checks": "make check"}});
    let prompt = format!("act {finish}");
    let conductor = app.update(|_, cx| {
        let chat = kernel::chat::local(
            ws.clone(),
            session.id.clone(),
            scratch.to_str().unwrap().into(),
            0,
            vec![],
            cx,
        );
        chat.update(cx, |chat, cx| {
            chat.set_provider(&CLAUDE, cx);
            chat.set(Setting::Mode(Mode::Full.as_str().into()), cx)
                .unwrap();
            assert!(chat.send(prompt.clone(), cx));
            chat.current().cloned().unwrap()
        })
    });
    wait_until(&mut app, |app| {
        app.update(|_, cx| conductor.read(cx).state == State::Running)
    });
    app.update(|w, cx| w.render_frame(cx));
    assert!(app.find("work.finish.start").is_none());
    switch_workspace(&mut app, "Default", &ws);
    wait_until(&mut app, |app| app.find("work.finish.start").is_some());
    wait_until(&mut app, |app| {
        summary_fields(app) == ["Faster search", "Index built", "make check", "- Test"]
    });
    app.click("work.finish.back");
    wait_until(&mut app, |app| {
        app.update(|_, cx| conductor.read(cx).state == State::Idle)
    });
    assert!(app.update(|_, cx| {
        conductor
            .read(cx)
            .items
            .iter()
            .any(|item| format!("{item:?}").contains("declined"))
    }));
    assert!(finish::list(&app.sb.state, &ws).unwrap().is_empty());

    app.update(|_, cx| conductor.update(cx, |run, cx| run.prompt(prompt.clone(), cx)));
    wait_until(&mut app, |app| app.find("work.finish.start").is_some());
    wait_until(&mut app, |app| summary_fields(app)[1] == "Index built");
    app.click("work.finish.start");
    wait_until(&mut app, |app| {
        assert_eq!(label(app, "work.finish.error"), None);
        app.find("work.finish.start").is_none()
    });
    let [record]: [_; 1] = finish::list(&app.sb.state, &ws)
        .unwrap()
        .try_into()
        .unwrap();
    assert_eq!(record.target, Target::Session(session.id.clone()));
    assert_eq!(record.summary.outcome, "Index built");
    assert!(
        sessions::get(&app.sb.state, &ws, &session.id)
            .unwrap()
            .archived
            .is_some()
    );
}

#[gpui_kit::test]
fn finish_sheet_scrolls_long_history_and_pins_actions_in_short_viewport(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        for i in 0..6 {
            let set = sessions::new_mission(&sb.state, Some(&ws)).unwrap().1;
            let record = finish::edit(
                &sb.state,
                &ws,
                finish::Edit::Begin {
                    target: Target::Session(set.id.clone()),
                    summary: finish::Summary {
                        goal: format!("Goal {i} with a long summary line"),
                        outcome: format!("Outcome {i} completed cleanly"),
                        checks: "cargo test -p detached-app".into(),
                        remaining: String::new(),
                    },
                    jobs: vec![Job::Tabs {
                        session: set.id.clone(),
                    }],
                },
            )
            .unwrap();
            finish::edit(
                &sb.state,
                &ws,
                finish::Edit::Record {
                    id: record.id,
                    key: format!("tabs:{}", set.id),
                    outcome: Outcome::Confirmed("Tabs closed".into()),
                },
            )
            .unwrap();
        }
    });
    app.simulate_resize(size(px(900.), px(460.)));
    app.click("rail.overview");
    app.click("overview.finish");
    wait_until(&mut app, |app| app.find("work.finish.start").is_some());

    let panel = app.find("overlay.panel").unwrap().bounds();
    let back = app.find("work.finish.back").unwrap().bounds();
    let start = app.find("work.finish.start").unwrap().bounds();
    assert!(
        panel.size.height <= px(460.),
        "sheet clamped to viewport: {panel:?}"
    );
    assert!(
        back.bottom() <= panel.bottom() + px(1.) && start.bottom() <= panel.bottom() + px(1.),
        "finish actions pinned inside panel: back={back:?} start={start:?} panel={panel:?}"
    );
    assert!(
        back.right() <= panel.right() + px(1.) && start.right() <= panel.right() + px(1.),
        "finish actions stay within panel width: back={back:?} start={start:?} panel={panel:?}"
    );

    app.click("work.finish.back");
    assert!(app.find("work.finish.sheet").is_none());

    app.click("overview.history");
    wait_until(&mut app, |app| app.find("work.finish.sheet").is_some());
    let panel = app.find("overlay.panel").unwrap().bounds();
    let sheet = app.find("work.finish.sheet").unwrap().bounds();
    assert!(
        panel.size.height <= px(460.),
        "history sheet clamped to viewport: {panel:?}"
    );
    assert!(
        sheet.bottom() <= panel.bottom() + px(1.),
        "history body scrolls within panel: sheet={sheet:?} panel={panel:?}"
    );
}

#[gpui_kit::test]
fn session_with_deleted_worktree_shows_plain_state_and_archive_session_archives_it(
    cx: &mut TestAppContext,
) {
    let mut fixture = None;
    let mut app = open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let main = repo(sb, "api");
        let wt = sb.path("api-review");
        let checkout = wt.display().to_string();
        sb.git(
            &main,
            &["worktree", "add", "-qb", "review/mr-169", &checkout],
        );
        let set = sessions::adopt(&sb.state, &ws, "Review MR 169", &[checkout]).unwrap();
        let wt2 = sb.path("api-finish");
        let checkout2 = wt2.display().to_string();
        sb.git(
            &main,
            &["worktree", "add", "-qb", "review/mr-170", &checkout2],
        );
        let set2 = sessions::adopt(&sb.state, &ws, "Review MR 170", &[checkout2]).unwrap();
        fixture = Some((ws, set, wt, set2, wt2));
    });
    app.simulate_resize(size(px(1440.), px(900.)));
    let (ws, set, wt, set2, wt2) = fixture.unwrap();

    app.click(gpui_kit::SharedString::from(format!(
        "sessions.row.{}",
        set.id
    )));
    app.click("sessions.fold");
    std::fs::remove_dir_all(&wt).unwrap();
    app.update(|_, cx| kernel::invalidate::rescan(cx));
    wait_until(&mut app, |app| {
        label(app, "tree.session.state").as_deref() == Some("Worktree removed")
    });
    assert_eq!(
        label(&mut app, "title.session").as_deref(),
        Some("Review MR 169 Worktree removed")
    );
    assert!(app.find("tree.session.archive").is_some());
    assert!(app.find("tree.session.drop").is_some());
    assert_eq!(
        label(&mut app, "overview.worktreeState").as_deref(),
        Some("Worktree removed")
    );
    assert!(app.find("overview.archiveSession").is_some());
    assert!(app.find("overview.dropMember").is_some());

    app.update(|w, cx| {
        w.right_click(
            gpui_kit::SharedString::from(format!("sessions.row.{}", set.id)),
            cx,
        );
        assert!(ui::menu::pick("Remove worktrees…", w, cx));
    });
    wait_until(&mut app, |app| {
        app.find(("sessions.cleanup.gone", 0usize)).is_some()
    });
    assert_eq!(
        label(&mut app, ("sessions.cleanup.gone", 0usize)).as_deref(),
        Some("Worktree removed")
    );
    assert!(app.find(("sessions.cleanup.error", 0usize)).is_none());
    app.click("sessions.provision.cancel");
    wait_until(&mut app, |app| app.find("sessions.provision").is_none());

    app.click("tree.session.archive");
    wait_until(&mut app, |app| {
        app.update(|_, cx| {
            kernel::workspace::Workspace::get(cx)
                .sessions()
                .iter()
                .any(|s| s.id == set.id && s.archived.is_some())
        })
    });
    assert!(
        sessions::get(&app.sb.state, &ws, &set.id)
            .unwrap()
            .archived
            .is_some()
    );
    assert_eq!(
        app.workspace(|w, _| w.session_id().to_owned()),
        sessions::MAIN
    );

    app.click(gpui_kit::SharedString::from(format!(
        "sessions.row.{}",
        set2.id
    )));
    std::fs::remove_dir_all(&wt2).unwrap();
    app.update(|_, cx| kernel::invalidate::rescan(cx));
    wait_until(&mut app, |app| {
        label(app, "tree.session.state").as_deref() == Some("Worktree removed")
    });
    app.click("session.more");
    let finish_row = (0usize..)
        .map_while(|i| app.find(("menu.item", i)))
        .position(|item| item.label() == Some("Finish Review MR 170…"))
        .expect("finish menu item");
    app.click(("menu.item", finish_row));
    wait_until(&mut app, |app| app.find("work.finish.start").is_some());
    app.click("work.finish.start");
    wait_until(&mut app, |app| {
        assert_eq!(label(app, "work.finish.error"), None);
        app.update(|_, cx| {
            kernel::workspace::Workspace::get(cx)
                .sessions()
                .iter()
                .any(|s| s.id == set2.id && s.archived.is_some())
        })
    });
    assert!(
        sessions::get(&app.sb.state, &ws, &set2.id)
            .unwrap()
            .archived
            .is_some()
    );
}

#[gpui_kit::test]
fn agent_finish_session_action_removes_worktree_and_archives(cx: &mut TestAppContext) {
    let mut fixture = None;
    let mut app = open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let main = repo(sb, "api");
        let wt = sb.path("api-finish-act");
        let checkout = wt.display().to_string();
        sb.git(
            &main,
            &["worktree", "add", "-qb", "review/mr-171", &checkout],
        );
        let set = sessions::adopt(&sb.state, &ws, "Review MR 171", &[checkout]).unwrap();
        claude(sb, &detached_core::testutil::claude::fake());
        fixture = Some((ws, set, wt));
    });
    app.simulate_resize(size(px(1440.), px(900.)));
    let (ws, set, wt) = fixture.unwrap();
    app.click(gpui_kit::SharedString::from(format!(
        "sessions.row.{}",
        set.id
    )));

    let scratch = sessions::chat_root(&app.sb.state, &ws, &set.id)
        .unwrap()
        .join("conductor");
    let finish = json!({"action": "finish_session", "args": {}});
    let conductor = app.update(|_, cx| {
        let chat = kernel::chat::local(
            ws.clone(),
            set.id.clone(),
            scratch.to_str().unwrap().into(),
            0,
            vec![],
            cx,
        );
        chat.update(cx, |chat, cx| {
            chat.set_provider(&CLAUDE, cx);
            chat.set(Setting::Mode(Mode::Auto.as_str().into()), cx)
                .unwrap();
            assert!(chat.send(format!("act {finish}"), cx));
            chat.current().cloned().unwrap()
        })
    });
    wait_until(&mut app, |app| {
        !wt.exists()
            && app.update(|_, cx| {
                matches!(conductor.read(cx).state, State::Ended(_))
                    && kernel::workspace::Workspace::get(cx)
                        .sessions()
                        .iter()
                        .any(|s| s.id == set.id && s.archived.is_some())
            })
    });
    assert!(
        sessions::get(&app.sb.state, &ws, &set.id)
            .unwrap()
            .archived
            .is_some()
    );
    assert_eq!(
        app.workspace(|w, _| w.session_id().to_owned()),
        sessions::MAIN
    );
    assert!(app.update(|_, cx| {
        !conductor
            .read(cx)
            .items
            .iter()
            .any(|item| matches!(item, kernel::session::Item::Error(_)))
    }));
}
