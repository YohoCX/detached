//! Codex and Claude steering, limits, backend switching, and mode refusal.

use super::*;

#[gpui::test]
fn codex_uses_same_account_windows_for_turn_share_and_the_quota_resource(cx: &mut TestAppContext) {
    let f = boot_codex(cx);
    let quota =
        cx.update(|cx| resource::Interest::new(limits::get(cx, Scope::local(String::new())), cx));
    let chat = open(&f, Kind::Chat, cx);
    assert_eq!(turn(&chat, "say hi", cx), "hi");
    chat.read_with(cx, |s, _| {
        let shares = &s.last_run().unwrap().metrics.limit_share;
        assert_eq!((shares[0].window.as_str(), shares[0].percent), ("5h", 1.));
    });
    chat.update(cx, Session::end);
    wait_until(cx, |cx| {
        quota.read(cx).value.as_ref().is_some_and(|snapshot| {
            snapshot
                .current(CODEX.id)
                .first()
                .is_some_and(|l| l.used == 13.)
        })
    });
}

#[gpui::test]
fn codex_mid_turn_limit_update_is_kept_when_post_turn_reading_is_unchanged(
    cx: &mut TestAppContext,
) {
    let f = boot_codex(cx);
    let chat = open(&f, Kind::Chat, cx);
    assert_eq!(turn(&chat, "mid-turn limits", cx), "updated");
    chat.read_with(cx, |s, _| {
        let shares = &s.last_run().unwrap().metrics.limit_share;
        assert_eq!(shares.len(), 1);
        assert_eq!((shares[0].window.as_str(), shares[0].percent), ("5h", 1.));
    });
}

#[gpui::test]
fn codex_steering_records_the_message_once_even_when_the_turn_ends_first(cx: &mut TestAppContext) {
    let f = boot_codex(cx);
    let chat = open(&f, Kind::Chat, cx);
    chat.update(cx, |s, cx| s.prompt("steer stall".into(), cx));
    wait_until(cx, |cx| chat.read(cx).turn.is_some());
    chat.update(cx, |s, cx| {
        s.submit(
            Submission::new("finish with steer".into(), Some("follow-up".into())),
            cx,
        );
    });
    wait_until(cx, |cx| {
        let s = chat.read(cx);
        s.state == State::Idle && s.prompt_state("follow-up") == Some(PromptState::Sent)
    });
    chat.read_with(cx, |s, _| {
        let conversation: Vec<_> = s
            .items
            .iter()
            .filter_map(|item| match item {
                Item::User(text) => Some(("user", text.as_str())),
                Item::Text(text) => Some(("assistant", text.as_str())),
                Item::End { .. } => Some(("end", "")),
                _ => None,
            })
            .collect();
        assert_eq!(
            conversation,
            [
                ("user", "steer stall"),
                ("user", "finish with steer"),
                ("assistant", "finish with steer"),
                ("end", "")
            ]
        );
        let at = s
            .items
            .iter()
            .position(|item| matches!(item, Item::User(text) if text == "finish with steer"))
            .unwrap();
        assert_eq!(s.prompt_state_at(at), Some(PromptState::Sent));
    });
    let log = std::fs::read_to_string(f.core.data_dir.join("codex-home/frames.jsonl")).unwrap();
    assert_eq!(log.matches(r#""turn/start""#).count(), 1);
    assert_eq!(log.matches(r#""turn/steer""#).count(), 1);
    assert!(!log.contains(r#""turn/interrupt""#));
}

#[gpui::test]
fn codex_steering_falls_back_in_order_after_confirmed_rejection(cx: &mut TestAppContext) {
    let f = boot_codex(cx);
    let chat = open(&f, Kind::Chat, cx);
    chat.update(cx, |s, cx| s.prompt("steer stall".into(), cx));
    wait_until(cx, |cx| chat.read(cx).turn.is_some());
    chat.update(cx, |s, cx| {
        s.submit(
            Submission::new("finish then reject steer".into(), Some("first".into())),
            cx,
        );
        s.submit(Submission::new("say last".into(), Some("last".into())), cx);
    });
    wait_until(cx, |cx| {
        let s = chat.read(cx);
        s.state == State::Idle && s.prompt_state("last") == Some(PromptState::Sent)
    });
    chat.read_with(cx, |s, _| {
        assert_eq!(s.prompt_state("first"), Some(PromptState::Sent));
        let user: Vec<_> = s
            .items
            .iter()
            .filter_map(|item| match item {
                Item::User(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            user,
            ["steer stall", "finish then reject steer", "say last"]
        );
        assert_eq!(
            s.items
                .iter()
                .filter(|item| matches!(item, Item::End { .. }))
                .count(),
            3
        );
    });
    let log = std::fs::read_to_string(f.core.data_dir.join("codex-home/frames.jsonl")).unwrap();
    assert_eq!(log.matches(r#""turn/start""#).count(), 3);
    assert_eq!(log.matches(r#""turn/steer""#).count(), 1);
    assert!(!log.contains(r#""turn/interrupt""#));
}

/// The user messages the fake `claude` read from its stdin.
fn claude_reads(f: &Fixture) -> usize {
    let log = std::fs::read_to_string(f.dir.path().join("claude-config/fake.log")).unwrap();
    log.lines().filter(|l| *l == "user").count()
}

#[gpui::test]
fn claude_steering_sends_one_message_at_a_time_and_skips_edited_and_removed_ones(
    cx: &mut TestAppContext,
) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = open(&f, Kind::Chat, cx);
    chat.update(cx, |s, cx| {
        s.prompt("wait go; queued 2; say done".into(), cx)
    });
    wait_until(cx, |cx| chat.read(cx).turn.is_some());
    let keys = chat.update(cx, |s, cx| {
        ["a", "b", "c"].map(|id| {
            let submission = Submission::new(format!("say {id}").into(), Some(id.into()));
            let key = submission.queue_key;
            s.submit(submission, cx);
            key
        })
    });
    chat.update(cx, |s, cx| {
        assert!(s.is_steering());
        assert_eq!(s.queued_text(), ["say a", "say b", "say c"]);
        assert!(s.edit_queue(keys[1], QueueEdit::Remove, cx));
        assert!(!s.edit_queue(keys[1], QueueEdit::Send, cx), "it is gone");
        assert_eq!(s.take_removed(keys[1]).unwrap().prompt.text, "say b");
        assert!(s.take_removed(keys[1]).is_none());
        assert!(s.take_queued(keys[2], cx));
        let mut edited = s.editing.take().unwrap();
        edited.prompt.text = "say edited".into();
        s.reinsert_queued(edited, cx);
        assert_eq!(s.queued_text(), ["say a", "say edited"]);
    });
    std::fs::write(f.dir.path().join("claude-config/go"), "").unwrap();
    wait_until(cx, |cx| {
        let s = chat.read(cx);
        s.state == State::Idle && s.prompt_state("c") == Some(PromptState::Sent)
    });
    chat.read_with(cx, |s, _| {
        assert_eq!(s.prompt_state("a"), Some(PromptState::Sent));
        assert_eq!(s.prompt_state("b"), Some(PromptState::Returned));
        assert_eq!(
            users(s),
            ["wait go; queued 2; say done", "say a", "say edited"]
        );
        assert_eq!(ends(s), 1);
        assert!(s.queue.is_empty() && !s.is_steering());
    });
    assert_eq!(claude_reads(&f), 3);
}

#[gpui::test]
fn claude_stop_with_a_message_in_flight_records_it_once_and_returns_the_queue(
    cx: &mut TestAppContext,
) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = open(&f, Kind::Chat, cx);
    chat.update(cx, |s, cx| s.prompt("queued stall".into(), cx));
    wait_until(cx, |cx| chat.read(cx).turn.is_some());
    chat.update(cx, |s, cx| {
        s.submit(Submission::new("stall".into(), Some("flight".into())), cx);
        s.submit(
            Submission::new("say queued".into(), Some("queued".into())),
            cx,
        );
    });
    wait_until(cx, |cx| {
        let s = chat.read(cx);
        s.items
            .iter()
            .any(|i| matches!(i, Item::Tool(t) if t.id == "t-stall"))
    });
    chat.update(cx, |s, cx| s.cancel(cx));
    wait_until(cx, |cx| {
        let s = chat.read(cx);
        s.state == State::Idle && !s.is_steering()
    });
    chat.read_with(cx, |s, _| {
        assert_eq!(s.prompt_state("flight"), Some(PromptState::Sent));
        assert_eq!(s.prompt_state("queued"), Some(PromptState::Returned));
        assert_eq!(users(s), ["queued stall", "stall"]);
        assert_eq!(ends(s), 1);
        assert!(s.queue.is_empty());
    });
    assert_eq!(claude_reads(&f), 2);
}

#[gpui::test]
fn claude_steering_leaves_an_unconfirmed_message_unsent_after_the_cli_exits(
    cx: &mut TestAppContext,
) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = open(&f, Kind::Chat, cx);
    chat.update(cx, |s, cx| s.prompt("queued die".into(), cx));
    wait_until(cx, |cx| chat.read(cx).turn.is_some());
    chat.update(cx, |s, cx| {
        s.submit(Submission::new("say lost".into(), Some("lost".into())), cx);
    });
    wait_until(cx, |cx| {
        let s = chat.read(cx);
        matches!(s.state, State::Ended(_)) && !s.is_steering()
    });
    chat.read_with(cx, |s, _| {
        assert_eq!(s.prompt_state("lost"), Some(PromptState::Unconfirmed));
        assert_eq!(users(s), ["queued die", "say lost"]);
        assert!(s.queue.is_empty() && s.returned.is_empty());
    });
    assert_eq!(claude_reads(&f), 2);
}

#[gpui::test]
fn codex_steering_keeps_uncertain_delivery_in_history_without_replaying_it(
    cx: &mut TestAppContext,
) {
    let f = boot_codex(cx);
    let chat = open(&f, Kind::Chat, cx);
    chat.update(cx, |s, cx| s.prompt("steer stall".into(), cx));
    wait_until(cx, |cx| chat.read(cx).turn.is_some());
    chat.update(cx, |s, cx| {
        s.submit(
            Submission::new("disconnect steer".into(), Some("uncertain".into())),
            cx,
        );
    });
    wait_until(cx, |cx| {
        let s = chat.read(cx);
        matches!(s.state, State::Ended(_))
            && s.prompt_state("uncertain") == Some(PromptState::Unconfirmed)
    });
    chat.read_with(cx, |s, _| {
        let at = s
            .items
            .iter()
            .position(|item| matches!(item, Item::User(text) if text == "disconnect steer"))
            .unwrap();
        assert_eq!(s.prompt_state_at(at), Some(PromptState::Unconfirmed));
        assert!(s.queue.is_empty());
        assert!(s.returned.is_empty());
    });
    let log = std::fs::read_to_string(f.core.data_dir.join("codex-home/frames.jsonl")).unwrap();
    assert_eq!(log.matches(r#""turn/start""#).count(), 1);
    assert_eq!(log.matches(r#""turn/steer""#).count(), 1);
}

#[gpui::test]
fn stop_keeps_a_direct_codex_chat_open_and_clears_its_background_tasks(cx: &mut TestAppContext) {
    let f = boot_codex(cx);
    let mut spec = f.spec(Kind::Chat);
    spec.mode = Mode::Auto.as_str().into();
    let s = open_spec(spec.clone(), None, cx);
    let id = s.read_with(cx, |s, _| s.id.clone().unwrap());
    s.update(cx, |s, cx| s.prompt("bg".into(), cx));
    wait_until(cx, |cx| s.read(cx).tasks.len() == 1);
    cx.update(|cx| crate::inbox::stop(cx, &s));
    wait_until(cx, |cx| s.read(cx).state == State::Idle);
    s.read_with(cx, |s, _| {
        assert!(s.tasks.is_empty());
        assert!(s.can_stop_tasks());
        assert_eq!(s.option("mode"), Some("auto"));
    });
    assert_eq!(turn(&s, "say on", cx), "on");
    let past = listed(&f.core, &spec).unwrap();
    assert_eq!(past[0].id, id);
    assert_eq!(past[0].provider, "codex");
    let log = std::fs::read_to_string(f.core.data_dir.join("codex-home/frames.jsonl")).unwrap();
    assert_eq!(log.matches(r#""thread/start""#).count(), 1);
    assert!(!log.contains(r#""thread/resume""#));
}

/// A link in Codex's layer stops Codex there, and Claude, which never reads it, runs.
#[cfg(unix)]
#[gpui::test]
fn a_link_in_codex_s_layer_refuses_a_codex_session_and_no_claude_one(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let codex = Path::new(&f.repo).join(".codex");
    std::fs::create_dir_all(&codex).unwrap();
    std::os::unix::fs::symlink("/dev/zero", codex.join("hooks.json")).unwrap();
    let s = open(&f, Kind::Chat, cx);
    assert_eq!(turn(&s, "hello", cx), "said hello");
    let spec = Spec::new(&CODEX, &f.repo, Kind::Chat);
    let c = cx.update(|cx| Session::open(spec, None, cx));
    wait_until(cx, |cx| c.read(cx).state != State::Starting);
    let State::Ended(End::Failed(why)) = state(&c, cx) else {
        panic!("{:?}", state(&c, cx));
    };
    assert!(
        why.starts_with("Codex cannot run here") && why.contains("link"),
        "{why}"
    );
}

#[gpui::test]
fn a_past_codex_session_takes_the_configured_backend(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Acp);
    let past = |acp: bool, cx: &mut TestAppContext| {
        let mut cfg: Config = f.core.get_settings().block(BLOCK).unwrap_or_default();
        cfg.codex_acp = acp;
        f.core.set_block(BLOCK, cfg).unwrap();
        cx.update(crate::settings::refresh);
        wait_until(cx, |cx| {
            Settings::get(cx)
                .block::<Config>(BLOCK)
                .is_some_and(|c| c.codex_acp == acp)
        });
        let s = cx.update(|cx| {
            let scope = Workspace::get(cx).local_id().clone();
            Session::past(scope, f.spec(Kind::Chat), "missing".into(), cx)
        });
        s.read_with(cx, |s, _| s.supports_limits())
    };
    assert!(past(false, cx));
    assert!(!past(true, cx));
}

#[gpui::test]
fn switching_antigravity_to_full_mid_session_is_refused_with_a_note(cx: &mut TestAppContext) {
    use detached_core::adapters::ANTIGRAVITY;
    let f = boot_fake(cx, Fake::Acp);
    let fake = detached_acp::testutil::fake().display().to_string();
    let mut cfg: Config = f.core.get_settings().block(BLOCK).unwrap_or_default();
    cfg.cli.insert(ANTIGRAVITY.id.into(), fake);
    cfg.antigravity = true;
    f.core.set_block(BLOCK, cfg).unwrap();

    let mut spec = Spec::new(&ANTIGRAVITY, &f.repo, Kind::Chat);
    spec.mode = Mode::Auto.as_str().into();
    let s = open_spec(spec, None, cx);
    let err = s
        .update(cx, |s, _| s.set(Setting::Mode(Mode::Full.as_str().into())))
        .unwrap_err()
        .to_string();
    assert!(err.contains("only supports Full access"), "{err}");
    s.read_with(cx, |s, _| {
        assert!(s.refused);
        assert_eq!(s.option("mode"), Some(Mode::Auto.as_str()));
        assert!(
            s.items
                .iter()
                .any(|i| matches!(i, Item::Note(n) if n.contains("only supports Full access"))),
            "{:?}",
            s.items
        );
    });
}

#[gpui::test]
fn a_mirror_has_the_keys_of_its_hosts_queue_and_none_of_an_older_host(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let host = cx.new(|_| {
        let mut s = Session::new(
            Spec::new(&CODEX, ".", Kind::Chat),
            None,
            Identity::owner(),
            None,
            ScopeId::local("ws".into()),
            backend::Name::Direct,
        );
        let queue = ["say a", "say b"].map(|t| Submission::from(Prompt::from(t)));
        s.queue.extend(queue);
        s
    });
    let keys: Vec<_> = host.read_with(cx, |s, _| {
        s.queue.iter().map(|s| Some(s.queue_key)).collect()
    });
    let snap = cx.read(|cx| Snapshot::capture(host.read(cx), None, cx));
    let new = serde_json::to_value(&snap).unwrap();
    let mut old = new.clone();
    old.as_object_mut().unwrap().remove("queue_keys").unwrap();
    for (snap, keys) in [(new, keys), (old, vec![None, None])] {
        let snap: Snapshot = serde_json::from_value(snap).unwrap();
        let remote = ScopeId {
            machine: crate::calls::Machine::Host("host".into()),
            workspace: "ws".into(),
        };
        let mirror = cx.update(|cx| snap.project(&remote, None, cx)).unwrap();
        mirror.read_with(cx, |s, _| {
            let shown = s.queue_shown();
            assert_eq!(shown.iter().map(|q| q.key).collect::<Vec<_>>(), keys);
            assert_eq!([&shown[0].text, &shown[1].text], ["say a", "say b"]);
            assert!(!s.is_steering());
        });
    }
}

#[gpui::test]
fn a_remote_mirror_uses_the_hosts_backend_and_caps_from_the_snapshot(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let remote = ScopeId {
        machine: crate::calls::Machine::Host("host".into()),
        workspace: "ws".into(),
    };
    let host_session = cx.new(|_| {
        let mut s = Session::new(
            Spec::new(&CODEX, ".", Kind::Chat),
            Some("conv-1".into()),
            Identity::owner(),
            None,
            ScopeId::local("ws".into()),
            backend::Name::Acp,
        );
        s.state = State::Running;
        s
    });
    let snap = cx.read(|cx| Snapshot::capture(host_session.read(cx), None, cx));
    let wire = serde_json::to_vec(&snap).unwrap();
    let decoded: Snapshot = serde_json::from_slice(&wire).unwrap();
    let mirror = cx.update(|cx| decoded.project(&remote, None, cx)).unwrap();
    mirror.read_with(cx, |s, _| {
        assert!(s.is_mirror());
        assert_eq!(s.backend_name, backend::Name::Acp);
        assert_eq!(s.send_mode(), SendMode::Queue);
        assert!(!s.can_stop_tasks());
        assert!(!s.supports_limits());
    });

    host_session.update(cx, |s, _| s.set_backend(backend::Name::Direct));
    let snap = cx.read(|cx| Snapshot::capture(host_session.read(cx), None, cx));
    let mirror = cx
        .update(|cx| snap.project(&remote, Some(&mirror), cx))
        .unwrap();
    mirror.read_with(cx, |s, _| {
        assert_eq!(s.backend_name, backend::Name::Direct);
        assert_eq!(s.send_mode(), SendMode::Steer);
        assert!(s.can_stop_tasks());
        assert!(s.supports_limits());
    });
}

#[gpui::test]
fn a_queued_message_waits_for_the_next_turn_until_it_is_given_now(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = open(&f, Kind::Chat, cx);
    chat.update(cx, |s, cx| {
        s.prompt("wait go; queued 1; say done".into(), cx)
    });
    wait_until(cx, |cx| chat.read(cx).turn.is_some());
    chat.update(cx, |s, cx| {
        for text in ["say a", "say b", "say c"] {
            s.submit(Submission::from(Prompt::from(text)).waits(true), cx);
        }
        assert!(!s.is_steering());
        let c = s.queue[2].queue_key;
        s.move_queued(c, 0, cx);
        assert_eq!(s.queued_text(), ["say c", "say a", "say b"]);
        let a = s.queue[1].queue_key;
        assert!(s.take_queued(a, cx));
        let edited = s.editing.take().unwrap();
        s.reinsert_queued(edited, cx);
        assert_eq!(s.queued_text(), ["say c", "say a", "say b"]);
        assert!(!s.is_steering());
        let b = s.queue[2].queue_key;
        s.send_queued(b, cx);
        assert!(s.is_steering());
        assert_eq!(s.queued_text(), ["say b", "say c", "say a"]);
    });
    std::fs::write(f.dir.path().join("claude-config/go"), "").unwrap();
    wait_until(cx, |cx| {
        let s = chat.read(cx);
        s.state == State::Idle && s.queue.is_empty()
    });
    chat.read_with(cx, |s, _| {
        assert_eq!(
            users(s),
            ["wait go; queued 1; say done", "say b", "say c", "say a"]
        );
        assert_eq!(ends(s), 3);
    });
}
