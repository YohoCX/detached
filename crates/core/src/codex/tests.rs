use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::adapters::{self, CODEX};
use crate::backend::{
    self as seam, Answer, Event, Kind, Mode, Opened, Session, Setting, Spec, StopReason, Update,
};
use crate::chat_index;
use crate::git::testutil::Sandbox;

use super::backend;

#[cfg(unix)]
mod live;

#[test]
fn quota_windows_keep_the_reported_duration_or_weekly_name() {
    let windows = super::wire::limits(&json!({
        "rateLimitsByLimitId": {
            "codex": {
                "limitName": "Codex",
                "primary": {"usedPercent": 12, "windowDurationMins": 300},
                "secondary": {"usedPercent": 15, "windowDurationMins": 10080}
            },
            "spark": {
                "limitName": "Spark",
                "secondary": {"usedPercent": 90, "windowDurationMins": 10080, "resetsAt": 1800000000}
            }
        }
    }));
    assert_eq!(
        windows.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
        ["5h", "Week", "Spark"]
    );
    assert!(windows[..2].iter().all(|l| l.of.is_empty()));
    assert_eq!(windows[2].of, ["spark"]);
    assert_eq!(windows[2].used, 90.);
    assert_eq!(windows[2].resets, Some(1_800_000_000_000));
    assert!(windows[0].read_at != 0 && windows[0].read_at == windows[2].read_at);
}

fn history_home() -> (Sandbox, PathBuf) {
    let sb = Sandbox::new();
    let home = sb.path("codex");
    sb.state
        .env
        .write()
        .unwrap()
        .vars
        .push(("CODEX_HOME".into(), home.display().to_string()));
    (sb, home)
}

#[test]
fn archive_reads_rollouts_without_an_adapter_or_a_final_newline() {
    let (sb, home) = history_home();
    let dir = home.join("sessions/2026/11/23");
    std::fs::create_dir_all(&dir).unwrap();
    let repo = sb.dir.path().display().to_string();
    let id = "38d60b10-15d8-4def-a954-2ffb285421d1";
    let file = dir.join(format!("rollout-2026-11-23T12-00-00-{id}.jsonl"));
    let text = [
        json!({"type":"session_meta", "payload":{"id":id, "cwd":repo}}),
        json!({"type":"event_msg", "payload":{"type":"user_message", "message":"Earlier"}}),
        json!({"type":"response_item", "payload":{"type":"function_call", "name":"lookup", "call_id":"call"}}),
        json!({"type":"response_item", "payload":{"type":"function_call_output", "call_id":"call", "output":"recorded output"}}),
        json!({"type":"response_item", "payload":{"type":"message", "role":"assistant",
            "content":[{"type":"output_text", "text":"Replayed"}]}}),
    ].map(|line| line.to_string()).join("\n");
    std::fs::write(&file, &text).unwrap();
    let spec = Spec::new(&CODEX, &repo, Kind::Chat);
    let codex = backend();
    let check = || {
        let history = codex.archive_past(&sb.state, &CODEX, std::slice::from_ref(&repo));
        assert!(history.errors.is_empty());
        let past = history.chats;
        assert_eq!((&*past[0].id, &*past[0].title), (id, "Earlier"));
        let shown = codex.transcript(&sb.state, &spec, id).unwrap();
        assert!(
            matches!(&shown[..], [Update::User(a), Update::Break, Update::Tool(call), Update::Tool(result), Update::Text(b), Update::Break]
            if a == "Earlier" && call.id == result.id && result.output == Some(json!("recorded output")) && b == "Replayed")
        );
    };
    check();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    let compressed = zstd::encode_all(text.as_bytes(), 1).unwrap();
    std::fs::remove_file(&file).unwrap();
    let packed = file.with_extension("jsonl.zst");
    std::fs::write(&packed, &compressed).unwrap();
    check();
    assert_eq!(std::fs::read(packed).unwrap(), compressed);
    assert!(!file.exists());
    assert_eq!(std::fs::read_dir(dir).unwrap().count(), 1);
}

#[test]
fn a_past_message_keeps_its_name_and_its_pictures() {
    let (sb, home) = history_home();
    let dir = home.join("sessions/2026/11/23");
    std::fs::create_dir_all(&dir).unwrap();
    let repo = sb.dir.path().display().to_string();
    let id = "38d60b10-15d8-4def-a954-2ffb285421d1";
    let url = "data:image/jpeg;base64,AA==";
    let text = |text: &str| json!({"type": "input_text", "text": text});
    let rows = [
        json!({"type": "session_meta", "payload": {"id": id, "cwd": repo}}),
        json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": [
            text("\n  Fix it"), text("[Image 1]"), text("<image>"),
            {"type": "input_image", "image_url": url}, text("</image>")]}}),
        json!({"type": "event_msg", "payload": {"type": "user_message",
            "message": "\n  Fix it[Image 1]", "images": [url]}}),
        json!({"type": "event_msg", "payload": {"type": "user_message",
            "message": "And this", "images": [url]}}),
    ];
    let rows = rows.map(|row| row.to_string()).join("\n");
    std::fs::write(
        dir.join(format!("rollout-2026-11-23T12-00-00-{id}.jsonl")),
        rows,
    )
    .unwrap();
    let spec = Spec::new(&CODEX, &repo, Kind::Chat);
    let codex = backend();
    let past = codex.archive_past(&sb.state, &CODEX, &[repo]).chats;
    assert_eq!(past[0].title, "Fix it[Image 1]");
    let shown = codex.transcript(&sb.state, &spec, id).unwrap();
    let named = |name: &str| {
        Update::Attached(vec![
            seam::Chip::image("image/jpeg").named(Some(name.into())),
        ])
    };
    let unnamed = Update::Attached(vec![seam::Chip::image("image/jpeg")]);
    assert_eq!(
        shown,
        [
            Update::User("\n  Fix it".into()),
            named("Image 1"),
            Update::Break,
            Update::User("And this".into()),
            unnamed,
            Update::Break,
        ]
    );
}

#[test]
fn archive_scans_both_folders_and_reports_bad_rollouts_once() {
    let (sb, home) = history_home();
    let dir = home.join("archived_sessions");
    std::fs::create_dir_all(&dir).unwrap();
    let folders = ["one", "two"].map(|p| sb.path(p).display().to_string());
    let rollout = |n, ext| {
        dir.join(format!(
            "rollout-2026-11-23T12-00-00-00000000-0000-0000-0000-{n:012}.{ext}"
        ))
    };
    let meta =
        |cwd: &str| json!({"type": "session_meta", "payload": {"cwd": cwd}}).to_string() + "\n";

    std::fs::write(rollout(1, "jsonl"), meta(&folders[0])).unwrap();
    let second = zstd::encode_all(meta(&folders[1]).as_bytes(), 1).unwrap();
    std::fs::write(rollout(2, "jsonl.zst"), second).unwrap();
    let corrupt = rollout(3, "jsonl.zst");
    std::fs::write(&corrupt, "bad frame").unwrap();
    let codex = backend();
    let history = codex.archive_past(&sb.state, &CODEX, &folders);
    assert_eq!(history.chats.len(), 2);
    for folder in &folders {
        assert!(
            history
                .chats
                .iter()
                .any(|chat| chat.cwd.as_ref() == Some(folder))
        );
    }
    assert_eq!(history.errors.len(), 1);
    assert!(history.errors[0].contains(corrupt.file_name().unwrap().to_str().unwrap()));
}

#[test]
fn codex_past_lists_rollouts_without_an_adapter() {
    let (sb, home) = history_home();
    let repo = sb.dir.path().display().to_string();
    let other = sb.path("other").display().to_string();
    let id = |n| format!("00000000-0000-0000-0000-{n:012}");
    for (n, folder, cwd, known) in [
        (1, "sessions/2026/11/23", &repo, true),
        (2, "sessions/2026/11/23", &repo, true),
        (3, "sessions/2026/11/23", &repo, false),
        (4, "sessions/2026/11/23", &other, true),
        (5, "archived_sessions", &repo, true),
    ] {
        let sid = id(n);
        let dir = home.join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        let mut file =
            std::fs::File::create(dir.join(format!("rollout-2026-11-23T12-00-00-{sid}.jsonl")))
                .unwrap();
        let meta = json!({"type":"session_meta", "payload":{"id":sid, "cwd":cwd}});
        let event =
            json!({"type":"event_msg", "payload":{"type":"user_message", "message":"Earlier"}});
        writeln!(file, "{meta}\n{event}").unwrap();
        file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + n))
            .unwrap();
        if known {
            chat_index::created(&sb.state, &sid, CODEX.id).unwrap();
        }
    }

    let spec = Spec::new(&CODEX, &repo, Kind::Chat);
    let codex = backend();
    assert!(
        adapters::installed(&sb.state.data_dir, CODEX.adapter().unwrap())
            .current
            .is_none()
    );
    let past = codex.past(&sb.state, &spec).unwrap();
    let ids: Vec<_> = past.iter().map(|chat| chat.id.clone()).collect();
    assert_eq!(ids, [id(2), id(1)]);
    assert_eq!(past[0].title, "Earlier");
    assert_eq!(past[0].cwd.as_deref(), Some(repo.as_str()));
    assert!(past[0].modified > past[1].modified);
    let archived = codex.transcript(&sb.state, &spec, &id(5)).unwrap();
    assert!(matches!(&archived[..], [Update::User(text), Update::Break] if text == "Earlier"));
}

#[test]
fn codex_past_reports_failed_scans_and_keeps_partial_results() {
    let (sb, home) = history_home();
    let repo = sb.dir.path().display().to_string();
    let spec = Spec::new(&CODEX, &repo, Kind::Chat);
    let codex = backend();
    let good = "00000000-0000-0000-0000-000000000001";
    let bad = "00000000-0000-0000-0000-000000000002";
    let sessions = home.join("sessions");
    let rollout = |id| sessions.join(format!("rollout-2026-11-23T12-00-00-{id}.jsonl"));
    let past = || codex.past(&sb.state, &spec);
    chat_index::created(&sb.state, good, CODEX.id).unwrap();

    assert!(past().unwrap().is_empty());
    std::fs::write(&home, "").unwrap();
    assert!(past().unwrap_err().to_string().contains("not a directory"));
    std::fs::remove_file(&home).unwrap();
    std::fs::create_dir(&home).unwrap();
    std::fs::write(&sessions, "").unwrap();
    assert!(past().unwrap_err().to_string().contains("sessions"));
    std::fs::remove_file(&sessions).unwrap();
    std::fs::create_dir(&sessions).unwrap();

    std::fs::write(rollout(bad).with_extension("jsonl.zst"), "bad frame").unwrap();
    assert!(past().unwrap().is_empty());
    let archived = codex.archive_past(&sb.state, &CODEX, std::slice::from_ref(&repo));
    assert!(archived.errors[0].contains(bad));
    chat_index::created(&sb.state, bad, CODEX.id).unwrap();
    assert!(past().unwrap_err().to_string().contains(bad));
    let meta = json!({"type": "session_meta", "payload": {"cwd": repo}});
    std::fs::write(rollout(good), format!("{meta}\n")).unwrap();
    let chats = past().unwrap();
    assert_eq!(chats.len(), 1);
    assert_eq!(chats[0].id, good);
}

#[test]
fn a_message_too_long_to_read_hides_neither_its_chat_nor_the_rest_of_it() {
    let (sb, home) = history_home();
    let repo = sb.dir.path().display().to_string();
    let spec = Spec::new(&CODEX, &repo, Kind::Chat);
    let codex = backend();
    let id = "00000000-0000-0000-0000-000000000001";
    chat_index::created(&sb.state, id, CODEX.id).unwrap();
    let dir = home.join("sessions");
    std::fs::create_dir_all(&dir).unwrap();
    let meta = json!({"type": "session_meta", "payload": {"cwd": repo}});
    let answer = |text| {
        json!({"type": "response_item", "payload": {"type": "message", "role": "assistant",
            "content": [{"type": "output_text", "text": text}]}})
    };
    let long = "x".repeat(crate::proc::MAX_LINE + 1);
    std::fs::write(
        dir.join(format!("rollout-2026-11-23T12-00-00-{id}.jsonl")),
        format!(
            "{meta}\n{}\n{long}\n{}\n",
            answer("Before"),
            answer("After")
        ),
    )
    .unwrap();

    let archived = codex.archive_past(&sb.state, &CODEX, &[repo]);
    assert!(archived.errors.is_empty(), "{:?}", archived.errors);
    for chats in [codex.past(&sb.state, &spec).unwrap(), archived.chats] {
        assert_eq!(chats.len(), 1);
        assert_eq!((&*chats[0].id, &*chats[0].title), (id, "Untitled"));
    }
    let shown = codex.transcript(&sb.state, &spec, id).unwrap();
    let said = shown.iter().filter_map(|update| match update {
        Update::Text(text) => Some(&**text),
        _ => None,
    });
    assert_eq!(said.collect::<Vec<_>>(), ["Before", "After"]);
}

fn setup() -> (Sandbox, PathBuf, Spec) {
    let (sb, home) = history_home();
    std::fs::create_dir_all(&home).unwrap();
    let cli = crate::testutil::codex::fake();
    sb.state
        .set_block(
            adapters::BLOCK,
            adapters::Config {
                cli: [(CODEX.id.into(), cli.display().to_string())].into(),
                codex: true,
                ..adapters::Config::default()
            },
        )
        .unwrap();
    let repo = sb.dir.path().display().to_string();
    let mut spec = Spec::new(&CODEX, &repo, Kind::Chat);
    spec.trusted = true;
    (sb, home, spec)
}

fn open(
    sb: &Sandbox,
    spec: &Spec,
    past: Option<&str>,
) -> (Box<dyn Session>, Receiver<Event>, Opened) {
    let (tx, rx) = mpsc::channel();
    let events = Box::new(move |event| _ = tx.send(event));
    let open = match past {
        Some(id) => backend().resume(&sb.state, spec, id, events),
        None => backend().open(&sb.state, spec, events),
    }
    .unwrap();
    let Event::Opened(opened) = rx.recv_timeout(wait()).unwrap() else {
        panic!("Opened was not the first event");
    };
    (open, rx, opened)
}

fn wait() -> Duration {
    crate::testutil::scaled(Duration::from_secs(30))
}

fn until<T>(rx: &Receiver<Event>, mut found: impl FnMut(Event) -> Option<T>) -> T {
    let end = Instant::now() + wait();
    loop {
        if let Some(v) = found(
            rx.recv_timeout(end.saturating_duration_since(Instant::now()))
                .unwrap(),
        ) {
            return v;
        }
    }
}

fn turn(rx: &Receiver<Event>) -> (String, seam::Turn, seam::TurnConfig) {
    let mut text = String::new();
    let (ended, config) = until(rx, |event| match event {
        Event::Update(Update::Text(chunk)) => {
            text.push_str(&chunk);
            None
        }
        Event::Ended(r, config) => Some((r.unwrap(), config)),
        _ => None,
    });
    (text, ended, config)
}

fn close(session: Box<dyn Session>, rx: &Receiver<Event>) {
    drop(session);
    until(rx, |e| matches!(e, Event::Closed).then_some(()));
}

fn frames(home: &std::path::Path) -> Vec<Value> {
    std::fs::read_to_string(home.join("frames.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn a_turn_failed_on_a_usage_limit_carries_the_window_s_reset() {
    let (sb, _, spec) = setup();
    let (session, rx, _) = open(&sb, &spec, None);
    session.prompt(&"limit".into()).unwrap();
    let failed = until(&rx, |e| match e {
        Event::Ended(r, _) => Some(r.unwrap_err()),
        _ => None,
    });
    let resets = 1_800_000_000_000;
    assert_eq!(failed.cause, Some(seam::Cause::RateLimited { resets }));
    close(session, &rx);
}

#[test]
fn a_turn_failed_on_an_overloaded_model_is_transient() {
    let (sb, _, spec) = setup();
    let (session, rx, _) = open(&sb, &spec, None);
    session.prompt(&"overloaded".into()).unwrap();
    let failed = until(&rx, |e| match e {
        Event::Ended(r, _) => Some(r.unwrap_err()),
        _ => None,
    });
    assert_eq!(failed.cause, Some(seam::Cause::Transient));
    close(session, &rx);
}

#[test]
fn codex_error_info_decides_which_failures_pass() {
    let cause = |info: Value, message: &str| {
        let turn =
            json!({"status": "failed", "error": {"message": message, "codexErrorInfo": info}});
        super::wire::turn(&turn, None, None).unwrap_err().cause
    };
    let transient = Some(seam::Cause::Transient);
    assert_eq!(cause(json!("internalServerError"), "x"), transient);
    assert_eq!(
        cause(
            json!({"httpConnectionFailed": {"httpStatusCode": 502}}),
            "x"
        ),
        transient
    );
    assert_eq!(
        cause(
            json!({"httpConnectionFailed": {"httpStatusCode": null}}),
            "x"
        ),
        transient
    );
    assert_eq!(
        cause(
            json!({"httpConnectionFailed": {"httpStatusCode": 404}}),
            "x"
        ),
        None
    );
    assert_eq!(
        cause(
            json!({"responseTooManyFailedAttempts": {"httpStatusCode": 429}}),
            "x"
        ),
        None
    );
    assert_eq!(cause(json!("unauthorized"), "stream disconnected"), None);
    assert_eq!(cause(json!("badRequest"), "x"), None);
    assert_eq!(cause(json!("contextWindowExceeded"), "x"), None);
    assert_eq!(cause(json!("other"), "Request timed out"), transient);
    assert_eq!(cause(Value::Null, "boom"), None);
}

#[test]
fn a_session_chat_passes_writable_roots_when_starting_resuming_and_prompting() {
    let (sb, home, mut spec) = setup();
    spec.session_chat = true;
    spec.mode = Mode::Edits.as_str().into();
    spec.extra_dirs = ["api", "web"]
        .map(|p| sb.path(p).display().to_string())
        .into();
    let (session, rx, opened) = open(&sb, &spec, None);
    session.prompt(&"say first".into()).unwrap();
    assert_eq!(turn(&rx).0, "first");
    close(session, &rx);

    spec.extra_dirs.clear();
    let (session, rx, _) = open(&sb, &spec, Some(&opened.id));
    until(&rx, |e| {
        matches!(e, Event::Update(Update::PastTurn(_))).then_some(())
    });
    session.prompt(&"say resumed".into()).unwrap();
    assert_eq!(turn(&rx).0, "resumed");
    close(session, &rx);

    let frames = frames(&home);
    let params = |method: &'static str| {
        frames
            .iter()
            .filter(move |f| f["method"] == method)
            .map(|f| &f["params"])
    };
    let start = params("thread/start").next().unwrap();
    assert_eq!(start["developerInstructions"], spec.instructions().unwrap());
    assert_eq!(
        start["config"]["sandbox_workspace_write"]["writable_roots"],
        json!([sb.path("api"), sb.path("web")])
    );
    let resume = params("thread/resume").next().unwrap();
    assert_eq!(
        resume["config"]["sandbox_workspace_write"]["writable_roots"],
        json!(spec.extra_dirs)
    );
    let roots: Vec<_> = params("turn/start")
        .map(|p| &p["sandboxPolicy"]["writableRoots"])
        .collect();
    assert_eq!(
        roots,
        [
            &json!([sb.path("api"), sb.path("web")]),
            &json!(spec.extra_dirs)
        ]
    );
}

#[test]
fn a_direct_turn_streams_resumes_and_archives() {
    let (sb, _, spec) = setup();
    let (session, rx, opened) = open(&sb, &spec, None);
    assert_eq!(opened.version, "0.166.0");
    assert_eq!(opened.models.len(), 2);
    assert_eq!(opened.account.unwrap().plan, "Pro");
    assert!(opened.images);
    session.prompt(&"run hi".into()).unwrap();
    let mut outputs = vec![];
    let mut limits = vec![];
    let mut context = None;
    let (ended, config) = until(&rx, |e| match e {
        Event::Update(Update::Limits { windows, .. }) => {
            limits = windows;
            None
        }
        Event::Update(Update::Usage { used, size, .. }) => {
            context = Some((used, size));
            None
        }
        Event::Update(Update::Tool(t)) => {
            outputs.push(t.output_text());
            None
        }
        Event::Ended(r, c) => Some((r.unwrap(), c)),
        _ => None,
    });
    assert_eq!(outputs, ["", "hi", "hi\nhi\n"]);
    assert_eq!(context, Some((16, 200)));
    assert_eq!(ended.tokens, Some((12, 4)));
    assert_eq!(config.model.as_deref(), Some("gpt-5.5-mini"));
    assert_eq!(limits[0].used, 13.);
    assert_eq!(limits[0].resets, Some(1800000000000));
    assert!(limits[0].read_at > 0);
    close(session, &rx);

    let id = opened.id;
    chat_index::created(&sb.state, &id, CODEX.id).unwrap();
    assert_eq!(backend().past(&sb.state, &spec).unwrap()[0].title, "run hi");
    let (session, rx, resumed) = open(&sb, &spec, Some(&id));
    assert_eq!(resumed.id, id);
    assert!(!resumed.unread);
    until(&rx, |e| {
        matches!(e, Event::Update(Update::PastTurn(_))).then_some(())
    });
    session.prompt(&"say continuing".into()).unwrap();
    assert_eq!(turn(&rx).0, "continuing");
    close(session, &rx);

    backend().delete(&sb.state, &spec, &id).unwrap();
    backend().delete(&sb.state, &spec, &id).unwrap();
    assert!(backend().past(&sb.state, &spec).unwrap().is_empty());
    assert!(
        backend()
            .transcript(&sb.state, &spec, &id)
            .unwrap()
            .contains(&Update::Text("continuing".into()))
    );
}

#[test]
fn a_chat_whose_replay_ends_codex_shows_its_file_and_goes_on() {
    let (sb, home, spec) = setup();
    let (session, rx, opened) = open(&sb, &spec, None);
    session.prompt(&"say earlier".into()).unwrap();
    turn(&rx);
    close(session, &rx);
    std::fs::write(home.join("crash-replay"), "").unwrap();
    let (session, rx, resumed) = open(&sb, &spec, Some(&opened.id));
    assert!(!resumed.unread);
    until(&rx, |e| {
        matches!(e, Event::Update(Update::Text(t)) if t == "earlier").then_some(())
    });
    session.prompt(&"say continuing".into()).unwrap();
    assert_eq!(turn(&rx).0, "continuing");
    close(session, &rx);
}

#[test]
fn steering_adds_user_input_to_the_running_turn_without_interrupting_it() {
    let (sb, home, spec) = setup();
    let (session, rx, opened) = open(&sb, &spec, None);
    let (ack, outcomes) = mpsc::channel();
    let send_steer = |prompt: seam::Prompt| {
        let ack = ack.clone();
        assert!(
            session
                .steer(
                    &prompt,
                    Box::new(move |outcome| {
                        ack.send(outcome).unwrap();
                    })
                )
                .unwrap()
        );
    };
    let outcome = || outcomes.recv_timeout(wait()).unwrap();
    session.prompt(&"steer stall".into()).unwrap();
    send_steer("refuse steer".into());
    assert_eq!(outcome(), seam::SteerOutcome::Rejected);
    send_steer(seam::Prompt {
        text: "keep going".into(),
        parts: vec![seam::Part::Image {
            mime: "image/png".into(),
            data: vec![1, 2, 3],
        }],
        chips: vec![],
    });
    assert_eq!(outcome(), seam::SteerOutcome::Accepted);
    send_steer("finish with steer".into());
    let mut echoed = Vec::new();
    let stop = until(&rx, |event| match event {
        Event::Update(Update::User(text)) => {
            echoed.push(text);
            None
        }
        Event::Ended(outcome, _) => Some(outcome.unwrap().stop),
        _ => None,
    });
    assert_eq!(stop, StopReason::EndTurn);
    assert!(echoed.is_empty());
    assert_eq!(outcome(), seam::SteerOutcome::Accepted);
    send_steer("arrived late".into());
    assert_eq!(outcome(), seam::SteerOutcome::Rejected);
    close(session, &rx);

    let frames = frames(&home);
    let turns: Vec<_> = frames
        .iter()
        .filter(|frame| {
            frame["method"]
                .as_str()
                .is_some_and(|method| method.starts_with("turn/"))
        })
        .collect();
    assert_eq!(turns.len(), 4);
    assert_eq!(turns[0]["method"], "turn/start");
    for (frame, text) in turns[1..]
        .iter()
        .zip(["refuse steer", "keep going", "finish with steer"])
    {
        assert_eq!(frame["method"], "turn/steer");
        assert_eq!(frame["params"]["threadId"], opened.id);
        assert_eq!(frame["params"]["expectedTurnId"], "turn-1");
        assert_eq!(frame["params"]["input"][0]["text"], text);
    }
    assert_eq!(
        turns[2]["params"]["input"][1]["url"],
        "data:image/png;base64,AQID"
    );
}

#[test]
fn a_disconnect_after_sending_steer_leaves_delivery_unknown() {
    let (sb, _, spec) = setup();
    let (session, rx, _) = open(&sb, &spec, None);
    let (ack, outcomes) = mpsc::channel();
    session.prompt(&"steer stall".into()).unwrap();
    assert!(
        session
            .steer(
                &"disconnect steer".into(),
                Box::new(move |outcome| {
                    ack.send(outcome).unwrap();
                })
            )
            .unwrap()
    );
    assert_eq!(
        outcomes.recv_timeout(wait()).unwrap(),
        seam::SteerOutcome::Unknown
    );
    until(&rx, |e| matches!(e, Event::Exited(_)).then_some(()));
}

#[test]
fn interrupt_cleans_background_commands_and_keeps_the_thread_open() {
    let (sb, home, spec) = setup();
    let (session, rx, _) = open(&sb, &spec, None);
    session.prompt(&"bg".into()).unwrap();
    let pid: u32 = until(&rx, |e| match e {
        Event::Update(Update::Tasks(tasks)) => tasks.first().map(|t| t.id.parse().unwrap()),
        _ => None,
    });
    assert!(crate::testutil::alive(pid));
    session.cancel();
    assert_eq!(turn(&rx).1.stop, StopReason::Cancelled);
    assert!(!crate::testutil::alive(pid));
    session.prompt(&"say after Stop".into()).unwrap();
    assert_eq!(turn(&rx).0, "after Stop");

    session.prompt(&"task".into()).unwrap();
    let task = until(&rx, |e| match e {
        Event::Update(Update::Tasks(tasks)) => tasks.into_iter().next(),
        _ => None,
    });
    session.stop_task(&task.id);
    until(&rx, |e| {
        matches!(e, Event::Update(Update::Tasks(t)) if t.is_empty()).then_some(())
    });

    close(session, &rx);
    let frames = frames(&home);
    let methods: Vec<_> = frames.iter().filter_map(|f| f["method"].as_str()).collect();
    assert_eq!(methods.iter().filter(|m| **m == "thread/start").count(), 1);
    let interrupt = methods.iter().position(|m| *m == "turn/interrupt").unwrap();
    let clean = methods
        .iter()
        .position(|m| *m == "thread/backgroundTerminals/clean")
        .unwrap();
    assert!(interrupt < clean);
    assert!(methods.contains(&"thread/backgroundTerminals/terminate"));
}

#[test]
fn a_kill_closes_the_session_and_ends_its_background_command() {
    let (sb, _, spec) = setup();
    let (session, rx, _) = open(&sb, &spec, None);
    session.prompt(&"bg".into()).unwrap();
    let pid: u32 = until(&rx, |e| match e {
        Event::Update(Update::Tasks(tasks)) => tasks.first().map(|t| t.id.parse().unwrap()),
        _ => None,
    });
    session.kill();
    let end = until(&rx, |e| {
        matches!(e, Event::Closed | Event::Exited(_)).then_some(e)
    });
    assert!(matches!(end, Event::Closed));
    crate::testutil::eventually("the command ends", || !crate::testutil::alive(pid));
}

#[test]
fn settings_are_confirmed_before_prompts_and_a_missing_ack_expires() {
    let (sb, home, mut spec) = setup();
    spec.mode = "agent".into();
    spec.effort = Some("high".into());
    let (session, rx, opened) = open(&sb, &spec, None);
    assert!(
        opened
            .config
            .iter()
            .any(|c| c.id == "mode" && c.value == "auto")
    );
    session.set(Setting::Model("gpt-5.5".into())).unwrap();
    session.set(Setting::Effort("xhigh".into())).unwrap();
    session.set(Setting::Mode("edits".into())).unwrap();
    session.prompt(&"model".into()).unwrap();
    let (said, _, config) = turn(&rx);
    assert_eq!(said, "gpt-5.5 xhigh workspaceWrite");
    assert_eq!(config.effort.as_deref(), Some("xhigh"));

    std::fs::write(home.join("ignore-setting"), "").unwrap();
    session.set(Setting::Mode("ask".into())).unwrap();
    session
        .prompt_in_mode(&"say this must not be sent".into(), Mode::Ask)
        .unwrap();
    let refused = until(&rx, |e| match e {
        Event::Update(Update::Refused(why)) => Some(why),
        _ => None,
    });
    assert_eq!(refused, "Codex did not answer in time.");
    until(&rx, |e| matches!(e, Event::Ended(Err(_), _)).then_some(()));
    std::fs::remove_file(home.join("ignore-setting")).unwrap();
    session.prompt(&"model".into()).unwrap();
    assert_eq!(turn(&rx).0, "gpt-5.5 xhigh workspaceWrite");
    close(session, &rx);
    assert_eq!(
        frames(&home)
            .iter()
            .filter(|f| f["method"] == "turn/start")
            .count(),
        2
    );
}

#[test]
fn a_turn_start_may_wait_longer_than_other_requests() {
    use super::session::wait;
    assert!(wait("turn/start") >= Duration::from_secs(60));
    assert_eq!(wait("model/list"), super::transport::WAIT);
}

#[test]
fn a_refused_clean_is_a_note_and_the_session_goes_on() {
    let (sb, home, spec) = setup();
    let (session, rx, _) = open(&sb, &spec, None);
    std::fs::write(home.join("refuse-clean"), "").unwrap();
    session.cancel();
    let note = until(&rx, |e| match e {
        Event::Update(Update::Note(n)) => Some(n),
        _ => None,
    });
    assert!(note.contains("clean refused"), "{note}");
    session.prompt(&"say two".into()).unwrap();
    assert_eq!(turn(&rx).0, "two");
    close(session, &rx);
}

#[test]
fn a_turn_ends_without_waiting_out_the_limits_read() {
    let (sb, home, spec) = setup();
    let (session, rx, _) = open(&sb, &spec, None);
    let opening = until(&rx, |e| match e {
        Event::Update(Update::Limits { before_turn, .. }) => Some(before_turn),
        _ => None,
    });
    assert!(opening);

    let hold_one = std::fs::File::create(home.join("hold-limits-1")).unwrap();
    hold_one.lock().unwrap();
    std::fs::write(home.join("fail-limits"), "").unwrap();
    session.prompt(&"say one".into()).unwrap();
    assert_eq!(turn(&rx).0, "one");

    // While turn 1's late limits read is still in flight, turn 2 starts without waiting out WAIT.
    std::fs::remove_file(home.join("fail-limits")).unwrap();
    session.prompt(&"say two".into()).unwrap();
    let mut lacked = false;
    let mut turn_two_limits = None;
    let mut said = String::new();
    until(&rx, |e| match e {
        Event::Update(Update::Lacks(seam::Piece::Limits)) => {
            lacked = true;
            None
        }
        Event::Update(Update::Limits { before_turn, .. }) => {
            turn_two_limits = Some(before_turn);
            None
        }
        Event::Update(Update::Text(t)) => {
            said.push_str(&t);
            None
        }
        Event::Ended(r, _) => {
            r.unwrap();
            Some(())
        }
        _ => None,
    });
    assert_eq!(said, "two");
    assert_eq!(turn_two_limits, Some(false));

    // Turn 1's late failure drops its sample without disabling limits for later turns.
    drop(hold_one);
    crate::testutil::eventually("turn 1 failed limits sent", || {
        home.join("limits-1-sent").exists()
    });
    let hold_three = std::fs::File::create(home.join("hold-limits-3")).unwrap();
    hold_three.lock().unwrap();
    session.prompt(&"say three".into()).unwrap();
    assert_eq!(turn(&rx).0, "three");
    drop(hold_three);
    let late_before = until(&rx, |e| match e {
        Event::Update(Update::Lacks(seam::Piece::Limits)) => {
            lacked = true;
            None
        }
        Event::Update(Update::Limits { before_turn, .. }) => Some(before_turn),
        _ => None,
    });
    assert!(!late_before);
    assert!(!lacked);
    close(session, &rx);

    // An opening read failure still turns limits off for the session.
    std::fs::write(home.join("fail-limits"), "").unwrap();
    let (session, rx, _) = open(&sb, &spec, None);
    until(&rx, |e| {
        matches!(e, Event::Update(Update::Lacks(seam::Piece::Limits))).then_some(())
    });
    close(session, &rx);
}

#[test]
fn a_refused_setting_keeps_the_confirmed_mode() {
    let (sb, home, spec) = setup();
    let (session, rx, _) = open(&sb, &spec, None);
    std::fs::write(home.join("refuse-setting"), "").unwrap();
    session.set(Setting::Mode("edits".into())).unwrap();
    session.prompt(&"model".into()).unwrap();
    let reason = until(&rx, |e| match e {
        Event::Update(Update::Refused(reason)) => Some(reason),
        _ => None,
    });
    assert_eq!(reason, "setting refused");
    assert_eq!(turn(&rx).0, "gpt-5.5-mini medium readOnly");
    close(session, &rx);
}

#[cfg(unix)]
#[test]
fn host_exit_ends_codex_and_its_background_command() {
    crate::testutil::check_agent_host_exit(|| {
        let (sb, _, spec) = setup();
        let (session, rx, _) = open(&sb, &spec, None);
        session.prompt(&"orphan".into()).unwrap();
        let pids = turn(&rx)
            .0
            .split_whitespace()
            .map(|p| p.parse().unwrap())
            .collect();
        ((session, sb), pids)
    });
}

#[test]
fn the_cli_holds_its_exit_guard_until_shutdown() {
    struct OnExit(mpsc::Sender<()>);
    impl Drop for OnExit {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }

    let (sb, _, mut spec) = setup();
    let (tx, exited) = mpsc::channel();
    spec.exit_guard = Some(Arc::new(OnExit(tx)));
    let (session, rx, _) = open(&sb, &spec, None);
    drop(spec);
    assert_eq!(exited.try_recv(), Err(mpsc::TryRecvError::Empty));
    close(session, &rx);
    exited.recv_timeout(wait()).unwrap();
}

#[test]
fn a_prompt_keeps_its_files_and_images_in_the_resumed_turn() {
    let (sb, home, spec) = setup();
    let (session, rx, opened) = open(&sb, &spec, None);
    let prompt = seam::Prompt {
        text: "say attached".into(),
        parts: vec![
            seam::Part::File {
                path: sb.path("notes.txt"),
                text: Some("the notes".into()),
            },
            seam::Part::Image {
                mime: "image/png".into(),
                data: vec![0, 1, 2],
            },
        ],
        ..Default::default()
    };
    session.prompt(&prompt).unwrap();
    assert_eq!(turn(&rx).0, "attached");
    close(session, &rx);
    let prompt_frame = frames(&home)
        .into_iter()
        .find(|f| f["method"] == "turn/start")
        .unwrap();
    let input = &prompt_frame["params"]["input"];
    assert_eq!(input[1]["text"], prompt.parts[0].as_text().unwrap());
    assert_eq!(input[2]["url"], "data:image/png;base64,AAEC");

    let (session, rx, _) = open(&sb, &spec, Some(&opened.id));
    let attached = until(&rx, |e| match e {
        Event::Update(Update::Attached(parts)) => Some(parts),
        _ => None,
    });
    assert_eq!(attached, prompt.chips());
    close(session, &rx);
}

#[test]
fn a_command_approval_and_a_question_use_the_server_request_ids() {
    let (sb, _, spec) = setup();
    let (session, rx, _) = open(&sb, &spec, None);
    for (prompt, answer, said) in [
        ("ask", Answer::Allow, "accept"),
        ("ask", Answer::Reject, "decline"),
        (
            "question",
            Answer::Answers([("What color?".into(), "Blue".into())].into()),
            "Blue",
        ),
    ] {
        session.prompt(&prompt.into()).unwrap();
        let (ask, reply) = until(&rx, |e| match e {
            Event::Ask(ask, reply) => Some((ask, reply)),
            _ => None,
        });
        if prompt == "ask" {
            assert_eq!(ask.tool.input.as_ref().unwrap()["command"], "echo ask");
            assert!(ask.always.as_deref().unwrap().contains("echo ask"));
        } else {
            assert_eq!(ask.questions[0].options[0].label, "Blue");
        }
        reply.send(answer);
        assert_eq!(turn(&rx).0, said);
    }
    close(session, &rx);
}

#[test]
fn a_guarded_chat_with_full_rights_still_asks_its_host_about_commands() {
    let (sb, home, mut spec) = setup();
    spec.mode = "full".into();
    let guard = crate::asks::Guard::new(
        Arc::new(crate::state::AppState::new(
            sb.state.config_dir.clone(),
            Default::default(),
            sb.state.env(),
            sb.state.tokens.clone(),
        )),
        Default::default(),
        "mission".into(),
    );
    spec.guard = Some(Arc::new(guard));
    let (session, rx, _) = open(&sb, &spec, None);
    session.prompt(&"run make deploy".into()).unwrap();
    let (ask, reply) = until(&rx, |e| match e {
        Event::Ask(ask, reply) => Some((ask, reply)),
        _ => None,
    });
    assert_eq!(ask.tool.input.as_ref().unwrap()["command"], "make deploy");
    reply.send(Answer::Allow);
    assert_eq!(turn(&rx).0, "accept");
    close(session, &rx);
    let frames = frames(&home);
    for method in ["thread/start", "turn/start"] {
        let sent = frames.iter().find(|f| f["method"] == method).unwrap();
        assert_eq!(sent["params"]["approvalPolicy"], "untrusted");
    }
}

#[test]
fn trusted_codex_loads_only_the_hosts_tools() {
    let (sb, home, mut spec) = setup();
    let (tx, calls) = mpsc::channel();
    spec.tools = Some(crate::host::server(move |call| {
        tx.send(call).unwrap();
        Ok(json!("recorded"))
    }));
    let dir = sb.path(".codex");
    std::fs::create_dir_all(&dir).unwrap();
    let config = |name| format!("[mcp_servers.{name}]\ncommand = \"unused\"\n");
    std::fs::write(home.join("config.toml"), config("user")).unwrap();
    std::fs::write(dir.join("config.toml"), config("repo")).unwrap();
    let (session, rx, _) = open(&sb, &spec, None);
    session.prompt(&"host".into()).unwrap();
    assert_eq!(turn(&rx).0, "called host");
    assert!(matches!(
        calls.try_recv().unwrap(),
        crate::host::Call::Act(crate::host::Act::Done(_))
    ));
    close(session, &rx);

    let log = frames(&home);
    let started = log.iter().find(|f| f["method"] == "thread/start").unwrap();
    let servers = started["params"]["config"]["mcp_servers"]
        .as_object()
        .unwrap();
    assert_eq!(servers.len(), 3);
    let (_, host) = servers
        .iter()
        .find(|(name, _)| name.starts_with("detached-host-"))
        .unwrap();
    assert_eq!(host["tool_timeout_sec"], 3600);
    for name in ["user", "repo"] {
        assert_eq!(servers[name], json!({"enabled":false}));
    }
    assert_eq!(
        std::fs::read_to_string(home.join("config.toml")).unwrap(),
        config("user")
    );

    spec.tools = None;
    let (session, rx, _) = open(&sb, &spec, None);
    close(session, &rx);
    let frames = frames(&home);
    let open = frames
        .iter()
        .rfind(|f| f["method"] == "thread/start")
        .unwrap();
    assert_eq!(
        open["params"]["config"]["mcp_servers"]
            .as_object()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn start_refuses_untrusted_chat_and_says_why_a_process_exited() {
    let (sb, home, mut spec) = setup();
    spec.trusted = false;
    let error = |spec: &Spec| {
        backend()
            .open(&sb.state, spec, Box::new(|_| {}))
            .err()
            .unwrap()
            .to_string()
    };
    assert!(error(&spec).contains("once you trust"));
    assert!(!home.join("frames.jsonl").exists());
    spec.trusted = true;
    std::fs::write(home.join("crash-start"), "").unwrap();
    assert!(error(&spec).contains("died opening its thread"));
    std::fs::remove_file(home.join("crash-start")).unwrap();

    let (session, rx, _) = open(&sb, &spec, None);
    session.prompt(&"crash".into()).unwrap();
    let exit = until(&rx, |e| match e {
        Event::Exited(exit) => Some(exit),
        _ => None,
    });
    assert_eq!(exit.code, Some(9));
    assert!(exit.stderr.contains("died in its turn"));
}

#[test]
fn an_untrusted_participant_uses_its_own_login_home_and_never_switches_out_of_the_profile() {
    let (sb, home, mut spec) = setup();
    std::fs::write(home.join("auth.json"), "{}").unwrap();
    std::fs::write(
        home.join("config.toml"),
        "[mcp_servers.user]\ncommand = \"unused\"\n",
    )
    .unwrap();

    let tmp = sb.path("isolated");
    spec.kind = Kind::Untrusted;
    spec.mode = "full".into();
    spec.sandbox = Some(seam::Sandbox {
        deny_read: vec![sb.path(".env")],
        tmp: Some(tmp.clone()),
        ..seam::Sandbox::default()
    });
    let (session, rx, opened) = open(&sb, &spec, None);
    let mode = opened.config.iter().find(|c| c.id == "mode").unwrap();
    assert_eq!(mode.value, "ask");
    assert_eq!(mode.values, ["ask"]);
    session.set(Setting::Mode("full".into())).unwrap();
    until(&rx, |e| {
        matches!(e, Event::Update(Update::Refused(_))).then_some(())
    });
    session.prompt(&"say review".into()).unwrap();
    assert_eq!(turn(&rx).0, "review");
    close(session, &rx);

    let isolated = tmp.join("codex-home");
    assert!(isolated.join("auth.json").is_file());
    assert!(!isolated.join("config.toml").exists());
    let profile = std::fs::read_to_string(sb.path(".codex/config.toml")).unwrap();
    assert!(profile.contains("extends = \":read-only\""));
    assert!(profile.contains(".env"));
    let frames = frames(&isolated);
    let start = frames
        .iter()
        .find(|f| f["method"] == "thread/start")
        .unwrap();
    assert_eq!(start["params"]["permissions"], "detached-reviewer");
    assert_eq!(start["params"]["approvalPolicy"], "never");
    assert!(
        start["params"]["config"]["mcp_servers"]
            .as_object()
            .unwrap()
            .is_empty()
    );
    let turn = frames.iter().find(|f| f["method"] == "turn/start").unwrap();
    assert!(turn["params"].get("sandboxPolicy").is_none());
}

#[test]
fn knowledge_roots_stay_out_of_writable_roots_and_keep_full_read_access() {
    let (sb, home, mut spec) = setup();
    let kb = sb.path("specs").display().to_string();
    let api = sb.path("api").display().to_string();
    spec.mode = Mode::Edits.as_str().into();
    spec.extra_dirs = vec![api.clone(), kb.clone()];
    spec.knowledge = vec![seam::KnowledgeRoot {
        name: "specs".into(),
        path: kb.clone(),
    }];
    let (session, rx, _) = open(&sb, &spec, None);
    session.prompt(&"say ok".into()).unwrap();
    assert_eq!(turn(&rx).0, "ok");
    close(session, &rx);

    let frames = frames(&home);
    let start = frames
        .iter()
        .find(|f| f["method"] == "thread/start")
        .unwrap();
    assert!(
        start["params"]["developerInstructions"]
            .as_str()
            .unwrap()
            .contains(&format!("Knowledge base, read only: specs — {kb}"))
    );
    assert_eq!(
        start["params"]["config"]["sandbox_workspace_write"]["writable_roots"],
        json!([api])
    );
    let turn = frames.iter().find(|f| f["method"] == "turn/start").unwrap();
    assert_eq!(
        turn["params"]["sandboxPolicy"]["writableRoots"],
        json!([api])
    );
    assert!(
        turn["params"]["sandboxPolicy"]
            .get("readOnlyAccess")
            .is_none()
    );
}

#[test]
fn ask_mode_with_knowledge_roots_keeps_full_read_only_sandbox_access() {
    let (sb, home, mut spec) = setup();
    let kb = sb.path("specs").display().to_string();
    spec.mode = Mode::Ask.as_str().into();
    spec.knowledge = vec![seam::KnowledgeRoot {
        name: "specs".into(),
        path: kb.clone(),
    }];
    let (session, rx, _) = open(&sb, &spec, None);
    session.prompt(&"say ok".into()).unwrap();
    assert_eq!(turn(&rx).0, "ok");
    close(session, &rx);

    let frames = frames(&home);
    let start = frames
        .iter()
        .find(|f| f["method"] == "thread/start")
        .unwrap();
    assert!(
        start["params"]["developerInstructions"]
            .as_str()
            .unwrap()
            .contains(&format!("Knowledge base, read only: specs — {kb}"))
    );
    let turn = frames.iter().find(|f| f["method"] == "turn/start").unwrap();
    assert_eq!(turn["params"]["sandboxPolicy"]["type"], "readOnly");
    assert!(turn["params"]["sandboxPolicy"].get("access").is_none());
}

#[test]
fn usage_splits_cached_input_tokens_without_double_counting() {
    for key in ["cachedInputTokens", "cached_input_tokens"] {
        let mut prev = None;
        // Turn 1: initial update falls back to `last`, subtracting cached input from inputTokens.
        let (mut tokens, mut cache_read) = (None, None);
        super::session::apply_usage(
            &mut prev,
            &mut tokens,
            &mut cache_read,
            &json!({
                "last": {"inputTokens": 12, "outputTokens": 4, key: 5},
                "total": {"inputTokens": 12, "outputTokens": 4, key: 5},
            }),
        );
        assert_eq!((tokens, cache_read), (Some((7, 4)), Some(5)), "key={key}");

        // Turn 2: two updates within one turn accumulate deltas from `total`.
        let (mut tokens, mut cache_read) = (None, None);
        super::session::apply_usage(
            &mut prev,
            &mut tokens,
            &mut cache_read,
            &json!({
                "last": {"inputTokens": 20, "outputTokens": 6, key: 15},
                "total": {"inputTokens": 32, "outputTokens": 10, key: 20},
            }),
        );
        super::session::apply_usage(
            &mut prev,
            &mut tokens,
            &mut cache_read,
            &json!({
                "last": {"inputTokens": 10, "outputTokens": 2, key: 3},
                "total": {"inputTokens": 42, "outputTokens": 12, key: 23},
            }),
        );
        assert_eq!((tokens, cache_read), (Some((12, 8)), Some(18)), "key={key}");
    }

    // Without cached fields, inputTokens stays intact and cache_read remains None.
    let (mut prev, mut tokens, mut cache_read) = (None, None, None);
    super::session::apply_usage(
        &mut prev,
        &mut tokens,
        &mut cache_read,
        &json!({
            "last": {"inputTokens": 12, "outputTokens": 4},
            "total": {"inputTokens": 12, "outputTokens": 4},
        }),
    );
    assert_eq!((tokens, cache_read), (Some((12, 4)), None));
}

#[test]
fn codex_delta_stream_and_wire_tool_keep_a_64k_tail() {
    let (sb, _, spec) = setup();
    let (session, rx, _) = open(&sb, &spec, None);
    session.prompt(&"run long".into()).unwrap();
    let mut outputs = vec![];
    until(&rx, |e| match e {
        Event::Update(Update::Tool(t)) => {
            outputs.push(t.output_text());
            None
        }
        Event::Ended(r, _) => Some(r.unwrap()),
        _ => None,
    });
    assert!(outputs.len() >= 3, "{outputs:?}");
    for output in &outputs {
        assert!(output.len() <= seam::TOOL_OUTPUT);
    }
    let last = outputs.last().unwrap();
    assert!(last.len() >= seam::TOOL_OUTPUT - 2);
    assert!(last.ends_with("TAIL!"));
    assert!(!last.contains("HEAD"));
    close(session, &rx);

    let big_output = format!("HEAD{}TAIL", "é".repeat(seam::TOOL_OUTPUT));
    let cmd = super::wire::tool(&json!({
        "type": "commandExecution",
        "id": "cmd",
        "status": "completed",
        "command": "echo",
        "aggregatedOutput": big_output,
    }))
    .unwrap();
    let cmd_out = cmd.output_text();
    assert!(cmd_out.len() <= seam::TOOL_OUTPUT);
    assert!(cmd_out.ends_with("TAIL") && !cmd_out.contains("HEAD"));

    let big_diff = format!("+first\n{}\n+last", "+line\n".repeat(seam::TOOL_OUTPUT / 4));
    let edit = super::wire::tool(&json!({
        "type": "fileChange",
        "id": "edit",
        "status": "completed",
        "changes": [{"path": "a.rs", "diff": big_diff}],
    }))
    .unwrap();
    assert_eq!(edit.lines, Some((seam::TOOL_OUTPUT / 4 + 2, 0)));
    let Some(Value::String(edit_out)) = &edit.output else {
        panic!("expected string diff output");
    };
    assert!(edit_out.len() <= seam::TOOL_OUTPUT);
    assert!(edit_out.capacity() <= seam::TOOL_OUTPUT);
    assert!(edit_out.ends_with("+last") && !edit_out.contains("+first"));

    let mcp = super::wire::tool(&json!({
        "type": "mcpToolCall",
        "id": "mcp",
        "status": "completed",
        "tool": "read",
        "result": {"content": [{"text": format!("HEAD{}TAIL", "x".repeat(seam::TOOL_OUTPUT))}]},
    }))
    .unwrap();
    let Some(Value::String(mcp_out)) = &mcp.output else {
        panic!("expected string mcp output");
    };
    assert_eq!(mcp_out.len(), seam::TOOL_OUTPUT);
    assert!(mcp_out.capacity() <= seam::TOOL_OUTPUT);
    assert!(mcp_out.ends_with("TAIL") && !mcp_out.contains("HEAD"));

    let big_err = super::wire::tool(&json!({
        "type": "mcpToolCall",
        "id": "mcp-err",
        "status": "failed",
        "tool": "read",
        "error": {"message": format!("HEAD{}TAIL", "z".repeat(seam::TOOL_OUTPUT))},
    }))
    .unwrap();
    let Some(Value::String(err_out)) = &big_err.output else {
        panic!("expected truncated string for oversized error object");
    };
    assert!(err_out.len() <= seam::TOOL_OUTPUT);
    assert!(err_out.capacity() <= seam::TOOL_OUTPUT);
    assert!(err_out.ends_with("TAIL\"}") && !err_out.contains("HEAD"));

    let small_collab = super::wire::tool(&json!({
        "type": "collabAgentToolCall",
        "id": "collab",
        "status": "completed",
        "tool": "wait",
        "agentsStates": {"a1": "done"},
    }))
    .unwrap();
    assert_eq!(small_collab.output, Some(json!({"a1": "done"})));
}

#[test]
fn invalid_utf8_in_codex_output_does_not_end_the_session() {
    let (sb, _, spec) = setup();
    let (session, rx, _) = open(&sb, &spec, None);
    session.prompt(&"bad utf8".into()).unwrap();
    assert_eq!(turn(&rx).0, "survived");
    session.prompt(&"say still alive".into()).unwrap();
    assert_eq!(turn(&rx).0, "still alive");
    close(session, &rx);
}

#[test]
fn a_refused_stop_task_is_a_note_and_the_session_goes_on() {
    let (sb, home, spec) = setup();
    let (session, rx, _) = open(&sb, &spec, None);
    session.prompt(&"task".into()).unwrap();
    let mut task = None;
    until(&rx, |e| match e {
        Event::Update(Update::Tasks(tasks)) => {
            task = tasks.into_iter().next();
            None
        }
        Event::Ended(r, _) => {
            r.unwrap();
            Some(())
        }
        _ => None,
    });
    let task = task.unwrap_or_else(|| {
        until(&rx, |e| match e {
            Event::Update(Update::Tasks(tasks)) => tasks.into_iter().next(),
            _ => None,
        })
    });
    std::fs::write(home.join("refuse-terminate"), "").unwrap();
    session.stop_task(&task.id);
    session.prompt(&"say ok".into()).unwrap();
    let mut text = String::new();
    let mut notes = Vec::new();
    until(&rx, |e| match e {
        Event::Update(Update::Text(chunk)) => {
            text.push_str(&chunk);
            None
        }
        Event::Update(Update::Note(note)) => {
            notes.push(note);
            None
        }
        Event::Ended(r, _) => {
            r.unwrap();
            Some(())
        }
        _ => None,
    });
    assert_eq!(text, "ok");
    assert!(
        notes.iter().any(|n| n.contains("terminate refused")),
        "{notes:?}"
    );
    close(session, &rx);
}

#[test]
fn a_question_asked_twice_has_two_answers() {
    let method = "item/tool/requestUserInput";
    let question = |id: &str| json!({"id": id, "header": "", "question": "Which?", "options": []});
    let params = json!({"questions": [question("q1"), question("q2")]});
    let ask = super::wire::ask(&json!("q"), method, &params, None).unwrap();
    let asked = ask.questions.into_iter().map(|q| q.question);
    let picked = asked.zip(["A", "B"].map(String::from)).collect();
    assert_eq!(
        super::wire::answer(method, &params, Answer::Answers(picked)),
        json!({"answers": {"q1": {"answers": ["A"]}, "q2": {"answers": ["B"]}}})
    );
}

#[test]
fn codex_is_told_of_the_skills_it_does_not_find_itself() {
    let (sb, home, mut spec) = setup();
    let repo = sb.clone_pair("main");
    for name in ["deploy", "silent"] {
        let dir = repo.join(".claude/skills").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), "---\ndescription: Ships it\n---\n").unwrap();
    }
    spec.repo = repo.display().to_string();
    spec.skills = crate::skills::Skills::load(&sb.state, Some(&spec.repo))
        .unwrap()
        .all;
    for skill in &mut spec.skills {
        (skill.trusted, skill.disabled) = (true, skill.name == "silent");
    }
    let told = |spec: &Spec| {
        let (session, rx, _) = open(&sb, spec, None);
        close(session, &rx);
        let start = frames(&home)
            .into_iter()
            .rfind(|f| f["method"] == "thread/start");
        start.unwrap()["params"]["developerInstructions"].to_string()
    };
    assert!(
        !told(&spec).contains("deploy"),
        "it has no tool to read them"
    );
    spec.tools = Some(Arc::new(|_| Value::Null));
    let said = told(&spec);
    assert!(
        said.contains("detached_read") && said.contains("- deploy: Ships it"),
        "{said}"
    );
    assert!(!said.contains("silent"), "{said}");
}

#[test]
fn a_codex_below_the_floor_or_blocked_warns_a_chat_and_refuses_a_participant() {
    use crate::adapters::CliRule;
    use crate::adapters::testutil::Fixture;

    let (sb, _, spec) = setup();
    let catalog = Fixture::new();
    let rule = |min: &str, blocked: &[&str]| CliRule {
        name: CODEX.cli.into(),
        min_cli: Some(min.parse().unwrap()),
        blocked_cli: blocked.iter().map(|v| v.parse().unwrap()).collect(),
    };
    let fetch = || adapters::fetch(&catalog.url(), &catalog.key, &sb.state.data_dir).unwrap();

    catalog.publish_cli(1, &[rule("0.200.0", &[])]);
    fetch();
    let (session, rx, opened) = open(&sb, &spec, None);
    let note = opened.note.unwrap();
    assert!(
        note.contains("0.200.0 or newer")
            && note.contains("0.166.0")
            && note.contains("Installed agents"),
        "{note}"
    );
    close(session, &rx);
    let verifier = Spec::new(&CODEX, &spec.repo, Kind::Verifier);
    let e = backend()
        .open(&sb.state, &verifier, Box::new(|_| {}))
        .err()
        .unwrap()
        .to_string();
    assert!(e.contains("0.200.0 or newer"), "{e}");

    catalog.publish_cli(2, &[rule("0.100.0", &["0.166.0"])]);
    fetch();
    let (session, rx, opened) = open(&sb, &spec, None);
    assert!(opened.note.is_some_and(|n| n.contains("0.166.0")));
    close(session, &rx);
    let mut participant = Spec::new(&CODEX, &spec.repo, Kind::Untrusted);
    participant.sandbox = Some(seam::Sandbox {
        tmp: Some(sb.path("isolated-blocked")),
        ..seam::Sandbox::default()
    });
    let e = backend()
        .open(&sb.state, &participant, Box::new(|_| {}))
        .err()
        .unwrap()
        .to_string();
    assert!(e.contains("blocked"), "{e}");
}

#[test]
fn server_request_resolved_emits_ask_gone_and_sends_no_response() {
    let (sb, home, spec) = setup();
    let (session, rx, _) = open(&sb, &spec, None);
    let resolve = std::fs::File::create(home.join("resolve")).unwrap();
    resolve.lock().unwrap();
    let done = std::fs::File::create(home.join("done")).unwrap();
    done.lock().unwrap();
    session.prompt(&"resolve-ask".into()).unwrap();
    let (ask, reply) = until(&rx, |e| match e {
        Event::Ask(ask, reply) => Some((ask, reply)),
        _ => None,
    });
    drop(resolve);
    let gone = until(&rx, |e| match e {
        Event::AskGone(id) => Some(id),
        Event::Ended(..) | Event::Closed | Event::Exited(_) => panic!("ended before ask_gone"),
        _ => None,
    });
    assert_eq!(gone, ask.tool.id);
    drop(reply);
    drop(done);
    assert_eq!(turn(&rx).0, "resolved");
    close(session, &rx);
    assert!(
        !frames(&home).iter().any(|f| f["id"] == "permission"),
        "sent response for resolved request"
    );
}

#[test]
fn rapid_command_output_deltas_coalesce_and_complete_with_full_output() {
    let (sb, _, spec) = setup();
    let (session, rx, _) = open(&sb, &spec, None);
    session.prompt(&"run burst".into()).unwrap();
    let mut outputs = vec![];
    until(&rx, |e| match e {
        Event::Update(Update::Tool(t)) => {
            outputs.push(t.output_text());
            None
        }
        Event::Ended(r, _) => Some(r.unwrap()),
        _ => None,
    });
    assert_eq!(outputs[0], "");
    assert_eq!(outputs[1], "0\n");
    assert!(outputs.len() < 20, "expected coalescing: {}", outputs.len());
    let expected: String = (0..40).map(|i| format!("{i}\n")).collect();
    assert_eq!(outputs.last().map(String::as_str), Some(expected.as_str()));
    close(session, &rx);
}
