#![cfg(unix)]

use std::fs;
use std::path::Path;

use crate::archive::{history, row};
use crate::common::*;
use detached_app::{dock, files, panel};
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
    pick_place(app, name);
    wait_until(app, |app| {
        app.workspace(|w, cx| w.view(cx).id() == Some(id))
    });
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
        app.workspace(|w, cx| w.view(cx).session_id() == busy.id)
    });
    start_process(&mut app, checkout_path);

    let brief = "fake: wait finish-workspace; say Worker should stay stopped";
    let request = json!({"action": "work", "args": {"repo": checkout_path, "brief": brief}});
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
    act(&mut app, "file.edit");
    app.press("secondary-a");
    app.input(DRAFT_TEXT);
    wait_until(&mut app, |app| {
        editor_text(app).as_deref() == Some(DRAFT_TEXT)
    });
    assert_eq!(fs::read_to_string(&edited).unwrap(), DIRTY_TEXT);

    act(&mut app, "work.finishAll");
    wait_until(&mut app, |app| app.find("work.finish.start").is_some());
    let left: Vec<_> = (0..16usize)
        .map_while(|i| label(&mut app, ("work.finish.left", i)))
        .collect();
    for expected in [
        "notes.txt is not saved",
        " works",
        "finish-scope-probe runs",
        "Busy session",
        &empty.name,
    ] {
        assert!(left.iter().any(|row| row.contains(expected)), "{left:?}");
    }
    assert!(left.iter().all(|row| !row.contains("neighbor")), "{left:?}");
    app.click("work.finish.words");
    app.click(("work.finish.summary", 0usize));
    app.input("Finish this workspace");
    app.click("work.finish.back");
    assert!(app.find("work.finish.sheet").is_none());
    assert!(finish::list(&app.sb.state, &ws).unwrap().is_empty());
    assert!(app.update(|_, cx| worker.read(cx).busy()));
    assert!(running(&mut app, &scope, checkout_path));
    assert!(running(&mut app, &neighbor_scope, neighbor_path));

    act(&mut app, "work.finishAll");
    wait_until(&mut app, |app| {
        summary_fields(app)[0] == "Finish this workspace"
    });
    wait_until(&mut app, |app| ready(app, "work.finish.start"));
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
    let note = scope.ui_key("finish.note", &[sessions::MAIN]);
    assert!(app.update(|_, cx| kernel::ui_state::value(&note, cx).is_none()));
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
            .all(|doc| matches!(doc, Doc::SessionOverview | Doc::NewTab | Doc::Tool { .. })),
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

    switch_workspace(&mut app, "Neighbor", &other);
    open_all(&mut app);
    app.update(|w, cx| panel::open_tool("project", w, cx));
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
    history(&mut app);
    wait_until(&mut app, |app| row(app, &busy.name).is_some());
    let at = row(&mut app, &busy.name).unwrap();
    app.click(("history.mission", at));
    wait_until(&mut app, |app| {
        label(app, "history.reader").as_deref() == Some(busy.name.as_str())
            && app.find("history.bringBack").is_some()
    });
    wait_until(&mut app, |app| {
        label(app, "history.note").is_some_and(|note| note.contains("Finish this workspace"))
    });
    assert_eq!(report(), Some(before_restart));

    app.update(|_, cx| files::open_paths(cx, vec![edited]));
    wait_until(&mut app, |app| {
        editor_text(app).as_deref() == Some(DRAFT_TEXT)
    });
}

fn act(app: &mut VisualTestContext, id: &'static str) {
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, id));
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
        let item = |title: &str| sessions::tasks::Item {
            title: Some(title.into()),
            ..Default::default()
        };
        let items = vec![item("Parse"), item("Test")];
        let edit = sessions::tasks::Edit {
            goal: Some("Faster search".into()),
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
    app.click(("work.finish.summary", 2usize));
    app.press("secondary-a");
    app.input("Tried by hand");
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
    wait_until(&mut app, |app| {
        summary_fields(app) == ["Faster search", "Index built", "Tried by hand", "- Test"]
    });
    wait_until(&mut app, |app| ready(app, "work.finish.start"));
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
fn a_workspace_without_missions_has_nothing_to_finish(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.click("page.history");
    app.click("history.more");
    app.click("work.finishAll");
    let says = "There are no missions to finish.".to_owned();
    wait_until(app, |app| {
        row_texts(app, "work.finish.sheet").contains(&says)
    });
    assert!(!ready(app, "work.finish.start"));
    assert!(app.find("work.finish.words").is_none());
}

#[gpui_kit::test]
fn finish_sheet_pins_its_actions_in_a_short_window(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        for _ in 0..6 {
            sessions::new_mission(&sb.state, Some(&ws)).unwrap();
        }
    });
    app.simulate_resize(size(px(900.), px(460.)));
    act(&mut app, "work.finishAll");
    wait_until(&mut app, |app| app.find("work.finish.start").is_some());

    let panel = app.find("work.finish.sheet").unwrap().bounds();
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
}

#[gpui_kit::test]
fn cancel_lets_a_stopped_finish_go(cx: &mut TestAppContext) {
    let mut fixture = None;
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let set = sessions::new_mission(&sb.state, Some(&ws)).unwrap().1;
        let begin = finish::Edit::Begin {
            target: Target::Session(set.id.clone()),
            summary: finish::Summary::default(),
            jobs: vec![Job::Tabs {
                session: set.id.clone(),
            }],
        };
        let record = finish::edit(&sb.state, &ws, begin).unwrap();
        let failed = finish::Edit::Record {
            id: record.id,
            key: record.jobs[0].key(),
            outcome: Outcome::Failed("The tabs did not close".into()),
        };
        finish::edit(&sb.state, &ws, failed).unwrap();
        fixture = Some((ws, set.id));
    });
    let (ws, set) = fixture.unwrap();
    app.workspace(|w, cx| w.switch_session(&set, cx));
    settle(app);
    let core = app.update(|_, cx| kernel::core(cx).clone());
    act(app, "work.finish");
    wait_until(app, |app| {
        label(app, "work.finish.start").as_deref() == Some("Go on")
    });
    app.click("work.finish.back");
    wait_until(app, |app| app.find("work.finish.sheet").is_none());
    wait_until(app, |_| finish::list(&core, &ws).unwrap().is_empty());
    act(app, "work.finish");
    wait_until(app, |_| {
        sessions::get(&core, &ws, &set).unwrap().archived.is_some()
    });
}

#[gpui_kit::test]
fn a_mission_whose_worktree_is_gone_says_so_and_is_archived_or_finished(cx: &mut TestAppContext) {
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

    let removed = |app: &mut TestApp, id: &str, tree: &std::path::Path| {
        app.workspace(|w, cx| w.switch_session(id, cx));
        std::fs::remove_dir_all(tree).unwrap();
        app.update(|w, cx| {
            detached_app::panel::open_tool("mission", w, cx);
            kernel::invalidate::rescan(cx);
        });
        wait_until(app, |app| app.find("mission.trees").is_some());
        assert!(app.find("mission.drop").is_some());
        assert!(app.find("mission.recover").is_some());
    };
    let core = app.update(|_, cx| kernel::core(cx).clone());
    let archived = |id: &str| {
        let set = sessions::get(&core, &ws, id).unwrap();
        set.archived.is_some()
    };
    removed(&mut app, &set.id, &wt);
    app.click("mission.archive");
    wait_until(&mut app, |app| {
        archived(&set.id) && app.workspace(|w, cx| w.view(cx).session_id() == sessions::MAIN)
    });

    removed(&mut app, &set2.id, &wt2);
    act(&mut app, "work.finish");
    wait_until(&mut app, |app| {
        assert!(app.find("work.finish.sheet").is_none());
        archived(&set2.id)
    });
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
        app.workspace(|w, cx| w.view(cx).session_id().to_owned()),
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
