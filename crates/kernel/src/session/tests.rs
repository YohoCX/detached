use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use detached_acp::testutil::install;
use detached_core::adapters::{self, BLOCK, CLAUDE, CODEX, Config};
use detached_core::backend::{AgentChoice, Kind};
use detached_core::git::testutil::{Sandbox, Template};
use detached_core::os::KeepAwake;
use detached_core::proc;
use gpui::TestAppContext;
use serde_json::{Value, json};

use super::*;
use crate::calls::Scope;
use crate::{wait_for, wait_until};

mod claude;
mod own_turn;
pub(crate) mod real;
mod resilience;

/// The fakes the seam's tests run on, each through the same body.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Fake {
    Acp,
    Claude,
}

/// Each named body as `<name>::acp` and `<name>::claude`.
macro_rules! both {
    ($($name:ident),* $(,)?) => {$(
        mod $name {
            #[gpui::test]
            fn acp(cx: &mut gpui::TestAppContext) {
                super::$name(super::Fake::Acp, cx)
            }

            #[gpui::test]
            fn claude(cx: &mut gpui::TestAppContext) {
                super::$name(super::Fake::Claude, cx)
            }
        }
    )*};
}

both!(
    a_turn_streams_lists_what_it_changed_and_goes_back,
    a_turn_keeps_the_model_and_effort_that_ran,
    an_opened_session_remembers_its_provider_s_models_when_they_differ,
    cancel_ends_the_turn_even_before_its_prompt_went_out_and_answers_its_asks,
    stopping_a_start_returns_the_queued_prompt,
    a_load_runs_on_the_session_s_model,
    a_session_closed_or_dropped_mid_turn_reloads_with_its_replay_alone,
    a_load_of_a_closing_session_waits_for_its_close,
    a_reload_waits_for_a_load_ended_or_dropped_while_it_started,
    always_allow_stays_a_host_rule,
    a_trust_change_before_the_prompt_went_out_ends_the_session_unsent,
);

#[cfg(any(target_os = "linux", target_os = "macos"))]
both!(resources_follow_the_working_process_tree);

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn resources_follow_the_working_process_tree(fake: Fake, cx: &mut TestAppContext) {
    let f = boot_fake(cx, fake);
    let working = open(&f, Kind::Chat, cx);
    let idle = open(&f, Kind::Chat, cx);
    assert!(working.read_with(cx, |s, cx| s.resources(cx).is_none()));

    working.update(cx, |s, cx| s.prompt("ask".into(), cx));
    wait_until(cx, |cx| {
        asked(&working, 0, cx).is_some_and(|(_, answer)| answer == Answer::Waiting)
            && working.read(cx).resources(cx).is_some()
    });
    cx.executor().advance_clock(Duration::from_secs(3));
    wait_until(cx, |cx| {
        working
            .read(cx)
            .resources(cx)
            .is_some_and(|usage| usage.process.cpu_percent.is_some())
    });
    working.read_with(cx, |s, cx| {
        let usage = s.resources(cx).unwrap();
        assert!(!usage.shared);
        assert!(usage.process.memory_bytes > 0);
        assert!(idle.read(cx).resources(cx).is_none());
    });
    working.update(cx, Session::end);
    assert!(working.read_with(cx, |s, cx| s.resources(cx).is_none()));
    idle.update(cx, Session::end);
}

#[gpui::test]
fn keep_awake_tracks_turns_and_mode_changes_without_a_window(cx: &mut TestAppContext) {
    use crate::keep_awake::requested;
    let set_mode = |cx: &mut App, mode| {
        Scope::local(String::new())
            .edit_agents(cx, crate::agents::Edit::KeepAwake(mode))
            .detach();
    };

    let f = boot_fake(cx, Fake::Claude);
    let a = open(&f, Kind::Chat, cx);
    let b = open(&f, Kind::Chat, cx);
    assert!(cx.read(|cx| cx.windows().is_empty() && !requested(cx)));
    a.update(cx, |s, cx| s.prompt("ask".into(), cx));
    assert!(cx.read(requested));
    b.update(cx, |s, cx| s.prompt("ask".into(), cx));
    wait_until(cx, |cx| {
        [&a, &b]
            .into_iter()
            .all(|s| asked(s, 0, cx).is_some_and(|(_, answer)| answer == Answer::Waiting))
    });
    assert!(cx.read(requested));

    cx.update(|cx| set_mode(cx, KeepAwake::Off));
    wait_until(cx, |cx| !requested(cx));
    cx.update(|cx| set_mode(cx, KeepAwake::Auto));
    wait_until(cx, requested);

    a.update(cx, Session::cancel);
    wait_until(cx, |cx| a.read(cx).state == State::Idle);
    assert!(cx.read(requested));
    cx.update(|_| drop(b));
    wait_until(cx, |cx| !requested(cx));

    cx.update(|cx| set_mode(cx, KeepAwake::On));
    wait_until(cx, requested);
    cx.update(|cx| cx.shutdown());
    assert!(!cx.read(requested));
}

fn a_turn_keeps_the_model_and_effort_that_ran(fake: Fake, cx: &mut TestAppContext) {
    let f = boot_fake(cx, fake);
    if fake == Fake::Claude {
        std::fs::write(
            f.dir.path().join("claude-config/fake.json"),
            r#"{"effort_ack_after_prompt":true}"#,
        )
        .unwrap();
    }
    let mut spec = f.spec(Kind::Chat);
    let (picked, ran) = match fake {
        Fake::Claude => ("opus", "claude-opus-9"),
        Fake::Acp => ("gpt-5.5-mini", "gpt-5.5-mini"),
    };
    spec.model = Some(picked.into());
    spec.effort = Some("high".into());
    let s = open_spec(spec, None, cx);
    assert_eq!(turn(&s, "say first", cx), "first");
    s.update(cx, |s, _| s.set(Setting::Effort("low".into())).unwrap());
    match fake {
        Fake::Claude => assert_eq!(turn(&s, "effort", cx), "effort low"),
        Fake::Acp => {
            wait_until(cx, |cx| s.read(cx).option("effort") == Some("low"));
            assert_eq!(turn(&s, "say second", cx), "second");
        }
    }
    s.read_with(cx, |s, _| {
        let got: Vec<_> = s
            .items
            .iter()
            .filter_map(|i| match i {
                Item::End { config, .. } => {
                    Some((config.model.as_deref(), config.effort.as_deref()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(got, [(Some(ran), Some("high")), (Some(ran), Some("low"))]);
    });
    let store = run_record::Store::open(&f.core, Path::new(&f.repo)).unwrap();
    wait_until(cx, |_| store.turns().is_ok_and(|turns| turns.len() == 2));
    let turns = store.turns().unwrap();
    s.read_with(cx, |s, _| {
        let feed = s
            .items
            .iter()
            .filter_map(|item| match item {
                Item::End { record, .. } => record.as_deref(),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(feed.len(), 2);
        assert!(feed.into_iter().all(|turn| turns.contains(turn)));
        for turn in turns {
            assert_eq!(Some(&turn.session), s.id.as_ref());
            assert_eq!(turn.metrics.model.as_deref(), Some(ran));
            assert_eq!(turn.outcome, TurnOutcome::Stopped(StopReason::EndTurn));
        }
    });
}

#[gpui::test]
fn failed_and_interrupted_turns_keep_the_metrics_the_backend_reported(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let limit = |percent| {
        json!({
            "five_hour": {"utilization": percent, "resets_at": "2099-01-01T00:00:00Z"}
        })
    };
    std::fs::write(
        f.dir.path().join("claude-config/fake.json"),
        json!({
            "actual_model": "claude-opus-routed",
            "rate_limits": limit(10.),
            "rate_limits_after": limit(12.5),
        })
        .to_string(),
    )
    .unwrap();
    let s = open(&f, Kind::Chat, cx);
    assert_eq!(turn(&s, "fail provider error", cx), "");
    let from = s.read_with(cx, |s, _| s.items.len());
    s.update(cx, |s, cx| s.prompt("ask".into(), cx));
    wait_until(cx, |cx| asked(&s, from, cx).is_some());
    cx.executor().advance_clock(Duration::from_secs(3));
    s.update(cx, |s, cx| s.end(cx));

    let store = run_record::Store::open(&f.core, Path::new(&f.repo)).unwrap();
    wait_until(cx, |_| store.turns().is_ok_and(|turns| turns.len() == 2));
    let turns = store.turns().unwrap();
    let failed = turns
        .iter()
        .find(|t| t.outcome == TurnOutcome::Failed)
        .unwrap();
    assert_eq!(failed.metrics.model.as_deref(), Some("claude-opus-routed"));
    assert_eq!(failed.metrics.tokens, Some((100, 10)));
    assert_eq!(failed.metrics.limit_share.len(), 1);
    assert_eq!(failed.metrics.limit_share[0].percent, 2.5);
    let stopped = turns
        .iter()
        .find(|t| t.outcome == TurnOutcome::Interrupted)
        .unwrap();
    assert_eq!(stopped.metrics.model, failed.metrics.model);
    assert!(stopped.metrics.duration_ms >= 3_000);
    assert_eq!(stopped.metrics.tokens, None);
    assert!(stopped.metrics.limit_share.is_empty());
}

fn an_opened_session_remembers_its_provider_s_models_when_they_differ(
    fake: Fake,
    cx: &mut TestAppContext,
) {
    use crate::settings::{Settings, loaded};
    let f = boot_fake(cx, fake);
    let id = f.provider.id;
    let remembered = |cx: &App| Preset::read(Settings::get(cx)).models(id).to_vec();
    let models = open(&f, Kind::Chat, cx).read_with(cx, |s, _| s.models.clone());
    assert!(!models.is_empty());
    wait_until(cx, |cx| loaded(cx) && remembered(cx) == models);
    let revision = f.core.revision();
    assert_eq!(turn(&open(&f, Kind::Chat, cx), "say same", cx), "same");
    assert_eq!(f.core.revision(), revision);
    let core = f.core.clone();
    let task = cx.update(|cx| {
        blocking::run(cx, move || {
            Preset::save(&core, |p| p.choices(id).models.truncate(1))
        })
    });
    cx.foreground_executor().block_test(task).unwrap();
    wait_until(cx, |cx| loaded(cx) && remembered(cx) == models[..1]);
    open(&f, Kind::Chat, cx);
    wait_until(cx, |cx| loaded(cx) && remembered(cx) == models);
}

#[gpui::test]
fn a_failed_capability_cache_save_is_reported_and_the_session_continues(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let settings = f.core.config_dir.join("settings.json");
    std::fs::remove_file(&settings).unwrap();
    std::fs::create_dir(&settings).unwrap();
    let s = open(&f, Kind::Chat, cx);
    wait_until(cx, |cx| {
        Activity::global(cx).read(cx).log.iter().any(|e| {
            e.level == crate::activity::Level::Error
                && e.text.contains("Could not cache claude capabilities")
        })
    });
    assert_eq!(turn(&s, "say still here", cx), "still here");
}

/// A real adapter and `claude` may take this long to start or answer.
const START: Duration = Duration::from_secs(60);

pub(crate) struct Fixture {
    pub dir: tempfile::TempDir,
    pub repo: String,
    pub core: Arc<AppState>,
    provider: &'static Provider,
    wsl: Option<String>,
}

impl Fixture {
    /// Lists the repo in the workspace, its status loaded.
    pub fn list(&self, cx: &mut TestAppContext) {
        self.core.add_folder(None, self.repo.clone()).unwrap();
        cx.update(crate::invalidate::rescan);
        wait_until(cx, |cx| {
            let repo = crate::repo::Repo::get(cx, &self.repo);
            repo.is_some_and(|r| r.status().is_some()) && !crate::invalidate::rescanning(cx)
        });
    }

    fn spec(&self, kind: Kind) -> Spec {
        let mut spec = Spec::new(self.provider, &self.repo, kind);
        spec.wsl = self.wsl.clone();
        spec
    }
}

/// The kernel on a sandbox with a repo, `fake_acp` installed as Codex's adapter at 1.0.0 and as its
/// CLI.
fn boot(cx: &mut TestAppContext, vars: &[(&str, &str)]) -> Fixture {
    let fake = detached_acp::testutil::fake();
    boot_on(cx, &fake, vars, &CODEX, |core| install(core, "1.0.0"))
}

/// The kernel on `fake`: the fake ACP agent, or `fake_claude` as Claude's own CLI.
pub(super) fn boot_fake(cx: &mut TestAppContext, fake: Fake) -> Fixture {
    match fake {
        Fake::Acp => boot(cx, &[]),
        Fake::Claude => {
            let cli = detached_core::testutil::claude::fake();
            boot_on(cx, &cli, &[], &CLAUDE, |_| {})
        }
    }
}

/// Items as lines: a prompt, a text, a tool call by its kind, title and status, a note.
fn lines(items: &[Item]) -> Vec<String> {
    let line = |i: &Item| match i {
        Item::User(t) => format!("> {t}"),
        Item::Text(t) | Item::Note(t) | Item::Error(t) => t.clone(),
        Item::PastTurn(config) => config.model.clone().unwrap(),
        Item::Tool(t) => [&t.kind, &t.title, &t.status]
            .map(|f| f.as_deref().unwrap_or("-"))
            .join(" "),
        i => format!("{i:?}"),
    };
    items.iter().map(line).collect()
}

/// That a resumed session shows its past alone: the ACP fake's replay whatever it was, or `claude`,
/// what the CLI's transcript holds.
fn replayed(s: &Entity<Session>, fake: Fake, claude: &[&str], cx: &mut TestAppContext) {
    let want = match fake {
        Fake::Acp => &["> earlier", "replayed"][..],
        Fake::Claude => claude,
    };
    s.read_with(cx, |s, _| assert_eq!(lines(&s.items), want));
}

/// Names an agent gets from the machine rather than from whoever runs the tests.
const OS: &[&str] = &[
    "PATH",
    "TMPDIR",
    "TMP",
    "TEMP",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "SYSTEMROOT",
    "SYSTEMDRIVE",
    "WINDIR",
    "COMSPEC",
    "PATHEXT",
];

/// The kernel on a sandbox with a repo, `cli` as `provider`'s CLI, Codex on, and
/// `install` run on core. `vars` join core's env first; every other name an agent may get, except
/// the `OS` ones, is a sandbox folder or empty, so nothing of the caller's own env reaches it.
pub(crate) fn boot_on(
    cx: &mut TestAppContext,
    cli: &Path,
    vars: &[(&str, &str)],
    provider: &'static Provider,
    install: impl FnOnce(&AppState),
) -> Fixture {
    let Sandbox { dir, mut state } = Sandbox::new();
    let repo = dir.path().join("repo");
    let at = |p: &str| dir.path().join(p).display().to_string();
    let dirs = [
        ("CLAUDE_CONFIG_DIR", at("claude-config")),
        ("CLAUDE_CODE_TMPDIR", at("claude-tmp")),
        ("APPDATA", at("home/AppData/Roaming")),
        ("LOCALAPPDATA", at("home/AppData/Local")),
        ("XDG_CONFIG_HOME", at("home/.config")),
        ("XDG_DATA_HOME", at("home/.local/share")),
        ("XDG_CACHE_HOME", at("home/.cache")),
    ];
    let env = state.env.get_mut().unwrap();
    env.vars
        .extend(vars.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    env.vars.extend(dirs.map(|(k, v)| (k.to_string(), v)));
    for k in proc::ALLOWED.iter().chain(CLAUDE.env).chain(CODEX.env) {
        if !OS.contains(k) && !env.vars.iter().any(|(n, _)| n == k) {
            env.vars.push((k.to_string(), String::new()));
        }
    }
    for d in [
        &dir.path().join("claude-config"),
        &dir.path().join("claude-tmp"),
    ] {
        std::fs::create_dir_all(d).unwrap();
    }
    static REPO: std::sync::OnceLock<Template> = std::sync::OnceLock::new();
    let tpl = REPO.get_or_init(|| {
        Sandbox::template("session-repo", |sb| {
            let repo = sb.dir.path().join("repo");
            std::fs::create_dir_all(&repo).unwrap();
            sb.git(&repo, &["init", "-q"]);
            sb.commit(&repo, "README.md", "hi\n", "init");
        })
    });
    Sandbox::copy_tree(&tpl.path().join("repo"), &repo);
    let config = Config {
        cli: [(provider.id.into(), cli.display().to_string())].into(),
        codex: true,
        ..Config::default()
    };
    state.set_block(BLOCK, config).unwrap();
    let core = Arc::new(state);
    install(&core);
    cx.update(|cx| crate::init(core.clone(), cx));
    wait_until(cx, |cx| {
        crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
    });
    let repo = repo.display().to_string();
    Fixture {
        dir,
        repo,
        core,
        provider,
        wsl: None,
    }
}

fn open(f: &Fixture, kind: Kind, cx: &mut TestAppContext) -> Entity<Session> {
    open_spec(f.spec(kind), None, cx)
}

fn open_spec(spec: Spec, past: Option<String>, cx: &mut TestAppContext) -> Entity<Session> {
    let s = cx.update(|cx| Session::open(spec, past, cx));
    wait_for(cx, START, |cx| s.read(cx).state != State::Starting);
    let items = s.read_with(cx, |s, _| format!("{:?}", s.items));
    assert_eq!(state(&s, cx), State::Idle, "{items}");
    s
}

/// Runs a turn to its end; returns the text it said.
pub(crate) fn turn(s: &Entity<Session>, prompt: &str, cx: &mut TestAppContext) -> String {
    let from = s.read_with(cx, |s, _| s.items.len());
    s.update(cx, |s, cx| s.prompt(prompt.into(), cx));
    wait_until(cx, |cx| s.read(cx).state != State::Running);
    said(s, from, cx)
}

pub(super) fn act_prompt(act: &Value) -> String {
    format!("act {}", act.to_string().replace(';', r"\u003b"))
}

fn fixture_mission_brief(acts: &[Value]) -> detached_core::sessions::mission::Brief {
    let mut brief = detached_core::sessions::mission::Brief {
        goal: "Exercise the synthetic assignment".into(),
        limits: "Work only in the attached fixture checkout".into(),
        acceptance: "The assigned worker or plan reports a result".into(),
        verification: "Inspect the synthetic result and saved records".into(),
        ..Default::default()
    };
    for act in acts {
        match serde_json::from_value(act.clone()).unwrap() {
            Act::Work(work) => brief.workers.push(work),
            Act::Loop(plan) => brief.loops.push(plan),
            act => panic!("Expected a worker or plan launch, got {act:?}"),
        }
    }
    brief
}

/// Existing worker and loop scenarios start after the owner has agreed to their exact assignments.
pub(super) fn approve_fixture_mission(
    core: &detached_core::state::AppState,
    owner: &(String, String),
    acts: &[Value],
) {
    use detached_core::sessions::mission;

    let draft = mission::propose(core, owner, fixture_mission_brief(acts)).unwrap();
    let agreed = mission::approve(core, owner, draft.revision, "fixture-owner".into(), 1).unwrap();
    assert!(agreed.approved());
}

pub(super) fn approve_chat_assignments(
    chat: &Entity<Session>,
    acts: &[Value],
    cx: &TestAppContext,
) {
    cx.read(|cx| {
        let owner = chat.read(cx).who.workset.as_ref().unwrap();
        approve_fixture_mission(crate::core(cx), owner, acts);
    });
}

fn said(s: &Entity<Session>, from: usize, cx: &mut TestAppContext) -> String {
    s.read_with(cx, |s, _| {
        let text = s.items[from..].iter().filter_map(|i| match i {
            Item::Text(t) => Some(t.as_str()),
            _ => None,
        });
        text.collect()
    })
}

fn state(s: &Entity<Session>, cx: &mut TestAppContext) -> State {
    s.read_with(cx, |s, _| s.state.clone())
}

#[gpui::test]
fn a_session_chat_rechecks_added_checkout_trust_and_reads_only_its_session(
    cx: &mut TestAppContext,
) {
    use detached_core::git::runner::{Kind as Git, out};

    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let ws = cx.update(|cx| Workspace::get(cx).id().unwrap().to_string());
    let checkout = f.dir.path().join("topic");
    out(
        &f.core.env(),
        Path::new(&f.repo),
        &["worktree", "add", "-b", "topic", checkout.to_str().unwrap()],
        Git::Write,
    )
    .unwrap();
    let set = sessions::adopt(&f.core, &ws, "Topic", &[checkout.to_str().unwrap().into()]).unwrap();
    let member = &set.members[0].path;
    let cwd = sessions::chat_root(&f.core, &ws, &set.id)
        .unwrap()
        .join("conversation");
    let spec = Spec::new(f.provider, cwd.to_str().unwrap(), Kind::Chat);
    let open = |past, cx: &mut TestAppContext| {
        let s = cx.update(|cx| {
            Session::open_in_workset(spec.clone(), past, vec![], (ws.clone(), set.id.clone()), cx)
        });
        wait_until(cx, |cx| s.read(cx).state == State::Idle);
        s
    };
    let other = open_spec(f.spec(Kind::Chat), None, cx);
    let s = open(None, cx);
    let id = s.read_with(cx, |s, _| s.id.clone().unwrap());
    let added = |s: &Entity<Session>, cx: &mut TestAppContext| {
        let args: Vec<String> = serde_json::from_str(&turn(s, "argv", cx)).unwrap();
        args.windows(2)
            .filter(|a| a[0] == "--add-dir")
            .map(|a| a[1].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(added(&s, cx), std::slice::from_ref(member));
    let query = r#"query { workspace { repos { path } current { path } } sessions { id } }"#;
    let got: Value = serde_json::from_str(&turn(&s, query, cx)).unwrap();
    assert_eq!(
        got["data"],
        json!({"workspace": {"repos": [{"path": member}], "current": {"path": member}},
               "sessions": [{"id": id}]})
    );
    drop(other);

    turn(&s, "write brief.md Remember this", cx);
    assert_eq!(
        std::fs::read_to_string(cwd.join("brief.md")).unwrap(),
        "Remember this"
    );
    s.read_with(cx, |s, _| {
        assert!(
            !s.items
                .iter()
                .any(|i| matches!(i, Item::Changes { .. } | Item::Error(_)))
        );
    });
    let settings = checkout.join(".claude/settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(settings, r#"{"permissions":{"allow":["Bash(*)"]}}"#).unwrap();
    assert_eq!(turn(&s, "say should wait", cx), "");
    assert_eq!(state(&s, cx), State::Ended(End::Trust));
    let resumed = open(Some(id), cx);
    assert!(added(&resumed, cx).is_empty());
    let got: Value = serde_json::from_str(&turn(&resumed, query, cx)).unwrap();
    assert_eq!(got["data"]["workspace"]["repos"], json!([{"path": member}]));
}

#[gpui::test]
fn headless_chats_mirror_two_worksets_and_keep_their_session_chain(cx: &mut TestAppContext) {
    use crate::chat::{self, State as ChatState};
    use crate::remote::{LinkState, Remote};

    let _client = crate::boot(cx);
    let mut host = cx.new_app();
    let f = boot_fake(&mut host, Fake::Claude);
    f.list(&mut host);
    let ws = host.read(|cx| Workspace::get(cx).id().unwrap().to_owned());
    let [(first_set, first_repo), (second_set, second_repo)] = ["first", "second"].map(|name| {
        let (_, set) = sessions::new_mission(&f.core, Some(&ws)).unwrap();
        let repo = sessions::chat_root(&f.core, &ws, &set.id)
            .unwrap()
            .join(name)
            .display()
            .to_string();
        let id = set.id.clone();
        host.update(|cx| {
            Workspace::global(cx).update(cx, |w, cx| w.session_saved(&ws, set, false, cx))
        });
        (id, repo)
    });
    let first = host.update(|cx| {
        chat::local(
            ws.clone(),
            first_set.clone(),
            first_repo.clone(),
            0,
            vec![],
            cx,
        )
    });
    let (client_id, local) = cx.update(|cx| {
        let workspace = Workspace::get(cx).local_id().workspace.clone();
        let local = chat::local(
            workspace,
            sessions::MAIN.into(),
            first_repo.clone(),
            0,
            vec![],
            cx,
        );
        (local.read(cx).id().to_owned(), local)
    });

    assert!(first.update(&mut host, |c, cx| c.send("say first turn", cx)));
    wait_until(&mut host, |cx| first.read(cx).state(cx) == ChatState::Done);

    let first_id = host.read(|cx| first.read(cx).id().to_owned());
    let remote =
        host.read(|server| cx.update(|cx| Remote::loopback("home".into(), ws.clone(), server, cx)));
    wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
    let scope = cx.read(|cx| remote.read(cx).scope().id().clone());
    let (mirror, earlier) = cx.read(|cx| {
        let mirror = chat::find(&scope, &first_set, &first_repo, 0, cx).unwrap();
        let earlier = mirror.read(cx).current().unwrap().clone();
        assert_ne!(mirror.read(cx).id(), client_id);
        assert_eq!(local.read(cx).repo, mirror.read(cx).repo);
        assert!(local.read(cx).current().is_none());
        (mirror, earlier)
    });

    let run = host.read(|cx| first.read(cx).current().unwrap().clone());
    run.update(&mut host, Session::end);
    assert!(first.update(&mut host, |c, cx| c.send("say resumed turn", cx)));
    let second = host.update(|cx| {
        chat::local(
            ws.clone(),
            second_set.clone(),
            second_repo.clone(),
            0,
            vec![],
            cx,
        )
    });
    let command = format!("echo first line\necho {}", "full input ".repeat(30));
    let input = json!({"command": command, "description": "All of the input"});
    assert!(second.update(&mut host, |c, cx| c.send(format!("ask Bash {input}"), cx)));
    wait_until(&mut host, |cx| {
        first.read(cx).state(cx) == ChatState::Done
            && second.read(cx).state(cx) == ChatState::Waiting
    });

    let feed = |c: &chat::Chat, cx: &App| {
        c.feed(cx)
            .map(|(at, item)| (at, item.clone()))
            .collect::<Vec<_>>()
    };
    let (expected_first, expected_second, entries) = host.read(|cx| {
        let first = first.read(cx);
        let ids = first
            .sessions
            .iter()
            .map(|s| s.read(cx).entry_id().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1]);
        (feed(first, cx), feed(second.read(cx), cx), ids)
    });
    let second_id = host.read(|cx| second.read(cx).id().to_owned());
    wait_until(cx, |cx| {
        feed(mirror.read(cx), cx) == expected_first
            && chat::by_id(&scope, &second_id, cx)
                .is_some_and(|chat| feed(chat.read(cx), cx) == expected_second)
    });
    let mirrored_second = cx.read(|cx| {
        let c = mirror.read(cx);
        assert_eq!(chat::by_id(&scope, &first_id, cx).as_ref(), Some(&mirror));
        assert_eq!(c.sessions[0], earlier);
        assert_eq!(
            c.sessions
                .iter()
                .map(|s| s.read(cx).entry_id())
                .collect::<Vec<_>>(),
            entries
        );
        assert!(
            c.sessions
                .iter()
                .all(|s| s.read(cx).is_passive() && s.read(cx).is_mirror())
        );
        assert!(all(cx).next().is_none());

        let second = chat::find(&scope, &second_set, &second_repo, 0, cx).unwrap();
        let c = second.read(cx);
        assert_eq!(c.owner(), Some((ws.as_str(), second_set.as_str())));
        assert_eq!(c.state(cx), ChatState::Waiting);
        let run = c.current().unwrap().read(cx);
        assert_eq!(run.spec.repo, second_repo);
        assert!(run.items.iter().any(|item| matches!(
            item,
            Item::Ask { id, tool, always: Some(always), answer: Answer::Waiting, .. }
                if tool.input.as_ref() == Some(&input)
                    && always == "this exact command in this session"
                    && run.ask_rule(id).is_none()
        )));
        second
    });
    assert!(!mirrored_second.update(cx, |c, cx| c.send("say on client", cx)));
    drop(remote);
    wait_until(&mut host, |cx| crate::remote::subscribed(cx).is_empty());
    let remote =
        host.read(|server| cx.update(|cx| Remote::loopback("home".into(), ws, server, cx)));
    wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
    cx.read(|cx| {
        assert_eq!(chat::by_id(&scope, &first_id, cx).as_ref(), Some(&mirror));
        assert_eq!(mirror.read(cx).sessions[0], earlier);
        assert_eq!(feed(mirror.read(cx), cx), expected_first);
        assert_eq!(feed(mirrored_second.read(cx), cx), expected_second);
    });

    host.update(|cx| chat::close(&first, cx));
    wait_until(cx, |cx| chat::by_id(&scope, &first_id, cx).is_none());
    cx.read(|cx| assert_eq!(chat::by_id(&scope, &second_id, cx), Some(mirrored_second)));
    let interrupted = host.update(|cx| {
        let run = second.read(cx).current().unwrap().clone();
        chat::close(&second, cx);
        run.read(cx).last_run().unwrap().clone()
    });
    assert_eq!(interrupted.outcome, TurnOutcome::Interrupted);
    let store = run_record::Store::open(&f.core, Path::new(&second_repo)).unwrap();
    wait_until(&mut host, |_| {
        store
            .turns()
            .is_ok_and(|turns| turns.len() == 3 && turns.contains(&interrupted))
    });
    drop(remote);
    wait_until(&mut host, |cx| crate::remote::subscribed(cx).is_empty());
}

#[gpui::test]
fn remote_chat_commands_race_by_ask_id_and_reject_an_old_restore(cx: &mut TestAppContext) {
    use crate::calls::{AskAnswer, ChatAction, ChatQuery, OpenChat, WriteOutcome};
    use crate::chat::{self, State as ChatState};
    use crate::remote::{LinkState, Remote};
    use crate::waiting::Waiting;

    let _client = crate::boot(cx);
    let mut other = cx.new_app();
    let _other = crate::boot(&mut other);
    let mut host = cx.new_app();
    let f = boot_fake(&mut host, Fake::Claude);
    f.list(&mut host);
    let ws = host.read(|cx| Workspace::get(cx).id().unwrap().to_owned());
    let connect = |client: &mut TestAppContext| {
        let remote = host.read(|server| {
            client.update(|cx| Remote::loopback("home".into(), ws.clone(), server, cx))
        });
        wait_until(client, |cx| remote.read(cx).state() == &LinkState::Online);
        let scope = client.read(|cx| remote.read(cx).scope().clone());
        (remote, scope)
    };
    let (remote, first) = connect(cx);
    let (_remote_other, second) = connect(&mut other);
    let executor = cx.foreground_executor().clone();

    let mission = executor
        .block_test(cx.read(|cx| first.open_chat(cx, OpenChat::Mission)))
        .unwrap();
    assert_ne!(mission.workset, sessions::MAIN);
    wait_until(&mut other, |cx| {
        Workspace::get(cx)
            .sessions_in(second.id())
            .iter()
            .any(|s| s.id == mission.workset)
            && chat::by_id(second.id(), &mission.id, cx).is_some()
    });
    let opened = executor
        .block_test(cx.read(|cx| {
            first.open_chat(
                cx,
                OpenChat::New {
                    workset: sessions::MAIN.into(),
                    repo: Some(f.repo.clone()),
                    prompt: None,
                },
            )
        }))
        .unwrap();
    let prompt = Prompt {
        text: r#"parts;ask Bash {"command":"echo ready"};write remote.txt made;say finished"#
            .into(),
        parts: vec![Part::File {
            path: "brief.txt".into(),
            text: Some("Keep this on the host.".into()),
        }],
        ..Default::default()
    };
    let send = || ChatAction::Prompt {
        receipt: "prompt-id".into(),
        prompt: prompt.clone(),
    };
    let done = executor.block_test(cx.read(|cx| first.chat_action(cx, opened.id.clone(), send())));
    assert!(matches!(done, WriteOutcome::Confirmed(())));
    let ask = |scope: &crate::calls::ScopeId, cx: &App| {
        Waiting::get(cx)
            .entries()
            .find_map(|entry| match &entry.kind {
                crate::waiting::Kind::Ask { id, session, .. }
                    if entry.scope.as_ref() == Some(scope) =>
                {
                    Some((
                        session.upgrade()?.read(cx).entry_id().to_owned(),
                        id.clone(),
                    ))
                }
                _ => None,
            })
    };
    wait_until(cx, |cx| ask(first.id(), cx).is_some());
    let pending = cx.read(|cx| ask(first.id(), cx).unwrap());
    let mirror = cx.read(|cx| chat::by_id(first.id(), &opened.id, cx).unwrap());
    assert_eq!(
        cx.read(|cx| mirror.read(cx).prompt_state("prompt-id", cx)),
        Some(PromptState::Sent)
    );
    drop(remote);
    cx.update(|_| {});
    assert!(!first.is_connected());
    host.read(|cx| {
        let scope = crate::calls::ScopeId::local(ws.clone());
        assert_eq!(
            chat::by_id(&scope, &opened.id, cx)
                .unwrap()
                .read(cx)
                .state(cx),
            ChatState::Waiting
        );
    });

    let (_reconnected, first) = connect(cx);
    assert_eq!(cx.read(|cx| ask(first.id(), cx)), Some(pending.clone()));
    assert_eq!(
        cx.read(|cx| chat::by_id(first.id(), &opened.id, cx)),
        Some(mirror.clone())
    );
    let done = executor.block_test(cx.read(|cx| first.chat_action(cx, opened.id.clone(), send())));
    assert!(matches!(done, WriteOutcome::Confirmed(())));

    let (entry, id) = pending;
    let answer = |scope: &crate::calls::Scope, cx: &App, permission| {
        scope.answer_ask(
            cx,
            entry.clone(),
            id.clone(),
            AskAnswer::Permission(permission),
        )
    };
    let first_answer = cx.read(|cx| answer(&first, cx, Answer::Always));
    let second_answer = other.read(|cx| answer(&second, cx, Answer::Rejected));
    let (a, b) = executor.block_test(async { futures::join!(first_answer, second_answer) });
    assert_ne!(a.is_ok(), b.is_ok());
    assert!(
        (a.and(b))
            .unwrap_err()
            .to_string()
            .contains("no longer waiting")
    );
    assert!(
        executor
            .block_test(cx.read(|cx| answer(&first, cx, Answer::Once)))
            .is_err()
    );
    wait_until(cx, |cx| {
        mirror.read(cx).state(cx) == ChatState::Done && ask(first.id(), cx).is_none()
    });

    let (entry, change) = cx.read(|cx| {
        let chat = mirror.read(cx);
        assert_eq!(
            chat.feed(cx)
                .filter(|(_, i)| matches!(i, Item::User(s) if s == &prompt.text))
                .count(),
            1
        );
        assert!(chat.feed(cx).any(
            |(_, i)| matches!(i, Item::Attached(chips) if chips[0].name == "File 1 · brief.txt")
        ));
        chat.feed(cx)
            .find_map(|((k, _), item)| match item {
                Item::Changes { id, .. } => {
                    Some((chat.sessions[k].read(cx).entry_id().to_owned(), id.clone()))
                }
                _ => None,
            })
            .unwrap()
    });
    let restore = |scope: &crate::calls::Scope, cx: &App, action| {
        scope.chat_action(
            cx,
            opened.id.clone(),
            ChatAction::Restore {
                entry: entry.clone(),
                change: change.clone(),
                action,
            },
        )
    };
    let preview = |cx: &App| {
        mirror.read(cx).feed(cx).find_map(|(_, i)| match i {
            Item::Changes {
                back: Back::Planned { id, .. },
                ..
            } => Some(id.clone()),
            _ => None,
        })
    };
    let call = |cx: &TestAppContext, action| {
        executor.block_test(cx.read(|cx| restore(&first, cx, action)))
    };
    assert!(matches!(
        call(cx, RestoreAction::Plan),
        WriteOutcome::Confirmed(())
    ));
    wait_until(cx, |cx| preview(cx).is_some());
    let old = cx.read(preview).unwrap();
    let cancel = other.read(|cx| restore(&second, cx, RestoreAction::Cancel(old.clone())));
    assert!(matches!(
        executor.block_test(cancel),
        WriteOutcome::Confirmed(())
    ));
    assert!(matches!(
        call(cx, RestoreAction::Plan),
        WriteOutcome::Confirmed(())
    ));
    wait_until(cx, |cx| preview(cx).is_some_and(|new| new != old));
    let new = cx.read(preview).unwrap();
    assert!(matches!(
        call(cx, RestoreAction::Confirm(old)),
        WriteOutcome::Refused(_)
    ));
    let file = Path::new(&f.repo).join("remote.txt");
    assert!(file.is_file());
    let other_file = Path::new(&f.repo).join("unrelated.txt");
    std::fs::write(&other_file, "new edit").unwrap();
    assert!(matches!(
        call(cx, RestoreAction::Confirm(new.clone())),
        WriteOutcome::Refused(_)
    ));
    assert!(file.is_file());
    wait_until(cx, |cx| preview(cx).is_some_and(|latest| latest != new));
    let latest = cx.read(preview).unwrap();
    assert!(matches!(
        call(cx, RestoreAction::Confirm(latest)),
        WriteOutcome::Confirmed(())
    ));
    assert!(!file.exists());
    assert_eq!(std::fs::read_to_string(other_file).unwrap(), "new edit");

    let history = executor
        .block_test(cx.read(|cx| {
            first.chat_history(
                cx,
                ChatQuery::Past {
                    provider: "claude".into(),
                    repo: f.repo.clone(),
                },
            )
        }))
        .unwrap();
    assert!(
        history
            .iter()
            .any(|p| p.owned && p.cwd.as_deref() == Some(&f.repo))
    );
}

#[gpui::test]
fn a_named_chat_keeps_its_workspace_and_stop_clears_its_assembly_ask(cx: &mut TestAppContext) {
    use detached_core::sessions::{self, Request};

    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let ws = cx.update(|cx| Workspace::get(cx).id().unwrap().to_string());
    let repo = sessions::assembly_repositories(&f.core, &ws)
        .unwrap()
        .remove(0)
        .path;
    let request = Request {
        repo: repo.clone(),
        branch: "mission/topic".into(),
        base: None,
    };
    let set = sessions::begin(
        &f.core,
        &ws,
        "Mission",
        &request.branch,
        std::slice::from_ref(&request),
    )
    .unwrap();
    let cwd = sessions::chat_root(&f.core, &ws, &set.id)
        .unwrap()
        .join("chat");
    let spec = Spec::new(f.provider, cwd.to_str().unwrap(), Kind::Chat);
    let chat = cx.update(|cx| Session::open_in_workset(spec, None, vec![], (ws, set.id), cx));
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    assert!(turn(&chat, "mcp", cx).contains("As the mission conductor"));
    let q = r#"query { workspace { repos { path } } playbook(name: "work") }"#;
    let got: Value = serde_json::from_str(&turn(&chat, q, cx)).unwrap();
    assert_eq!(got["data"]["workspace"]["repos"], json!([]));
    assert!(
        got["data"]["playbook"]
            .as_str()
            .unwrap()
            .contains("Never estimate time")
    );
    let other = f.core.save_workspace("Other".into(), None).unwrap();
    cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch(other.clone(), cx)));
    wait_until(cx, |cx| Workspace::get(cx).id() == Some(other.as_str()));

    let list = r#"act {"action":"assemble","args":{"repos":[]}}"#;
    let got: Value = serde_json::from_str(&turn(&chat, list, cx)).unwrap();
    assert_eq!(got["repos"][0]["repo"], repo);
    let unscoped = open(&f, Kind::Chat, cx);
    assert!(turn(&unscoped, list, cx).contains("Only a named session's chat"));

    let args = json!({"action": "assemble", "args": {"repos": [{"repo": repo}]}});
    chat.update(cx, |s, cx| s.prompt(format!("act {args}"), cx));
    wait_until(cx, |cx| {
        matches!(
            chat.read(cx).items.last(),
            Some(Item::Ask {
                answer: Answer::Waiting,
                ..
            })
        )
    });
    chat.update(cx, |s, cx| {
        let Some(Item::Ask {
            id, always: None, ..
        }) = s.items.last()
        else {
            panic!("Expected a one-time ask")
        };
        let id = id.clone();
        s.cancel(cx);
        assert!(s.answer(&id, Answer::Once, cx).is_err());
    });
    assert!(!Path::new(&set.members[0].path).exists());
}

#[gpui::test]
fn approved_assembly_reopens_the_chat_and_continues_once(cx: &mut TestAppContext) {
    assembling_chat_continues(Mode::Ask, None, cx);
}

#[gpui::test]
fn auto_approved_assembly_reopens_the_chat_and_continues_once(cx: &mut TestAppContext) {
    assembling_chat_continues(Mode::Auto, None, cx);
}

#[gpui::test]
fn queued_user_prompt_takes_priority_when_assembly_reopens_the_chat(cx: &mut TestAppContext) {
    assembling_chat_continues(Mode::Ask, Some("owner's next prompt"), cx);
}

fn assembly_chat(
    cx: &mut TestAppContext,
) -> (
    Fixture,
    String,
    sessions::Workset,
    std::path::PathBuf,
    Entity<crate::chat::Chat>,
) {
    let f = boot_fake(cx, Fake::Claude);
    assembly_chat_in(f, cx)
}

fn assembly_chat_in(
    f: Fixture,
    cx: &mut TestAppContext,
) -> (
    Fixture,
    String,
    sessions::Workset,
    std::path::PathBuf,
    Entity<crate::chat::Chat>,
) {
    f.list(cx);
    let ws = cx.update(|cx| Workspace::get(cx).id().unwrap().to_string());
    let request = sessions::Request {
        repo: f.repo.clone(),
        branch: "mission/continue".into(),
        base: None,
    };
    let set = sessions::begin(
        &f.core,
        &ws,
        "Continue",
        &request.branch,
        std::slice::from_ref(&request),
    )
    .unwrap();
    let cwd = sessions::chat_root(&f.core, &ws, &set.id)
        .unwrap()
        .join("chat");
    let chat = cx.update(|cx| {
        crate::chat::local(
            ws.clone(),
            set.id.clone(),
            cwd.to_str().unwrap().into(),
            1,
            vec![],
            cx,
        )
    });
    (f, ws, set, cwd, chat)
}

fn assembling_chat_continues(mode: Mode, queued: Option<&str>, cx: &mut TestAppContext) {
    let (f, _, set, _, chat) = assembly_chat(cx);
    let args = json!({"action": "assemble", "args": {"repos": [{"repo": f.repo}]}});
    let prompt = format!("act {args}");
    chat.update(cx, |chat, cx| {
        chat.set(Setting::Mode(mode.as_str().into()), cx).unwrap();
        assert!(chat.send(prompt.clone(), cx));
    });
    let first = chat.read_with(cx, |chat, _| chat.current().unwrap().clone());
    if mode == Mode::Ask {
        wait_until(cx, |cx| {
            asked(&first, 0, cx).is_some_and(|(_, answer)| answer == Answer::Waiting)
        });
        let (id, _) = cx.read(|cx| asked(&first, 0, cx).unwrap());
        chat.update(cx, |chat, cx| {
            if let Some(queued) = queued {
                assert!(chat.send(queued, cx));
            }
            chat.answer(&id, Answer::Once, cx).unwrap();
        });
    }
    wait_until(cx, |cx| {
        chat.read(cx)
            .current()
            .is_some_and(|current| current != &first && current.read(cx).state == State::Idle)
    });
    chat.read_with(cx, |chat, cx| {
        let reopened = chat.current().unwrap().read(cx);
        assert_eq!(reopened.id, first.read(cx).id);
        let checkout = std::slice::from_ref(&set.members[0].path);
        assert_eq!(reopened.repos(cx), checkout);
        assert_eq!(reopened.access.dirs, checkout);
        let feed: Vec<_> = chat.feed(cx).map(|(_, item)| item).collect();
        for text in [prompt.as_str(), queued.unwrap_or(CONTINUE_ASSEMBLY)] {
            assert_eq!(
                feed.iter()
                    .filter(|i| matches!(i, Item::User(t) if t == text))
                    .count(),
                1
            );
        }
        if queued.is_some() {
            assert!(
                !feed
                    .iter()
                    .any(|i| matches!(i, Item::User(t) if t == CONTINUE_ASSEMBLY))
            );
        }
        assert!(
            feed.iter()
                .any(|i| matches!(i, Item::Note(t) if t == "1 of 1 worktrees ready."))
        );
        assert!(feed.iter().any(|i| matches!(
            i,
            Item::End {
                stop: Some(StopReason::EndTurn),
                ..
            }
        )));
    });
}

#[cfg(unix)]
#[gpui::test]
fn direct_codex_continues_after_assembly_and_runs_commands_with_its_own_scratch(
    cx: &mut TestAppContext,
) {
    let f = boot_codex(cx);
    let gradle = f.dir.path().join("owner-gradle");
    let android = f.dir.path().join("owner-android");
    let java = f.dir.path().join("owner-java");
    f.core.env.write().unwrap().vars.extend([
        ("GRADLE_USER_HOME".into(), gradle.display().to_string()),
        ("ANDROID_HOME".into(), android.display().to_string()),
        ("JAVA_HOME".into(), java.display().to_string()),
    ]);
    let (f, _, set, _, chat) = assembly_chat_in(f, cx);
    chat.update(cx, |c, cx| {
        c.set_provider(&CODEX, cx);
        c.set(Setting::Mode(Mode::Auto.as_str().into()), cx)
            .unwrap();
        assert!(c.send("scratch environment", cx));
    });
    let first = chat.read_with(cx, |c, _| c.current().unwrap().clone());
    wait_until(cx, |cx| first.read(cx).state == State::Idle);
    let check = |output: String| {
        let vars: Vec<_> = output.lines().collect();
        assert_eq!(vars.len(), 6, "{output:?}");
        assert_eq!(vars[0], vars[1]);
        assert_eq!(vars[0], vars[2]);
        assert_eq!(vars[3], gradle.to_str().unwrap());
        assert_eq!(vars[4], android.to_str().unwrap());
        assert_eq!(vars[5], java.to_str().unwrap());
        let scratch = std::path::PathBuf::from(vars[0]);
        assert!(scratch.starts_with(f.core.data_dir.join("agent-tmp")));
        assert!(scratch.is_dir());
        scratch
    };
    let old = check(said(&first, 0, cx));
    let act = json!({"action": "assemble", "args": {"repos": [{"repo": f.repo}]}});
    chat.update(cx, |c, cx| assert!(c.send(format!("act {act}"), cx)));
    wait_until(cx, |cx| {
        chat.read(cx)
            .current()
            .is_some_and(|current| current != &first && current.read(cx).state == State::Idle)
    });
    let reopened = chat.read_with(cx, |c, _| c.current().unwrap().clone());
    assert_eq!(
        reopened.read_with(cx, |s, _| s.id.clone()),
        first.read_with(cx, |s, _| s.id.clone())
    );
    reopened.read_with(cx, |s, cx| {
        assert_eq!(s.repos(cx), vec![set.members[0].path.clone()])
    });
    assert_ne!(check(turn(&reopened, "scratch environment", cx)), old);
    assert!(!old.exists());
    chat.read_with(cx, |c, cx| {
        assert_eq!(
            c.feed(cx)
                .filter(|(_, item)| matches!(item, Item::User(text) if text == CONTINUE_ASSEMBLY))
                .count(),
            1
        );
    });
}

#[cfg(unix)]
#[gpui::test]
fn direct_codex_auto_keeps_its_repo_gradle_cache_between_processes(cx: &mut TestAppContext) {
    let f = boot_codex(cx);
    let mut env = f.core.env.write().unwrap();
    env.vars.retain(|(key, _)| key != "GRADLE_USER_HOME");
    env.vars.push(("GRADLE_USER_HOME".into(), String::new()));
    env.login = Arc::new(vec![]);
    drop(env);
    let mut spec = f.spec(Kind::Chat);
    spec.mode = Mode::Auto.as_str().into();
    let first = open_spec(spec.clone(), None, cx);
    let cache_path = |output: String| std::path::PathBuf::from(output.lines().nth(3).unwrap());
    let cache = cache_path(turn(&first, "scratch environment", cx));
    assert!(cache.starts_with(f.core.cache_dir.canonicalize().unwrap().join("gradle-auto")));
    turn(&first, "gradle store", cx);
    first.update(cx, Session::end);

    let next = open_spec(spec, None, cx);
    assert_eq!(cache_path(turn(&next, "scratch environment", cx)), cache);
    assert_eq!(turn(&next, "gradle load", cx), "cached");

    let logfile = f.core.data_dir.join("codex-home/frames.jsonl");
    let frames: Vec<Value> = std::fs::read_to_string(logfile)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let request = frames
        .iter()
        .rev()
        .find(|frame| frame["method"] == "turn/start")
        .unwrap();
    assert_eq!(
        request["params"]["sandboxPolicy"]["writableRoots"],
        json!([cache])
    );
}

#[gpui::test]
fn assembly_does_not_continue_after_an_independent_trust_change(cx: &mut TestAppContext) {
    use detached_core::host::{AssembleAct, AssembleRepo};

    let (f, ws, set, cwd, chat) = assembly_chat(cx);
    chat.update(cx, |c, cx| assert!(c.send("ask", cx)));
    let first = chat.read_with(cx, |c, _| c.current().unwrap().clone());
    wait_until(cx, |cx| {
        asked(&first, 0, cx).is_some_and(|(_, answer)| answer == Answer::Waiting)
    });
    chat.update(cx, |c, cx| {
        assert!(c.submit(
            Submission::new(Prompt::from("owner's next prompt"), Some("owner".into())),
            cx
        ));
    });
    let act = AssembleAct {
        branch: None,
        repos: vec![AssembleRepo {
            repo: f.repo.clone(),
            branch: None,
            base: None,
        }],
        scope: None,
    };
    let plan = sessions::preview_assembly(&f.core, &ws, &set.id, &act).unwrap();
    first.update(cx, |s, cx| {
        let at = s.turn_at().unwrap();
        let op = blocking::QueryId::new(cx);
        let id = op.id;
        s.start_assembly(
            op,
            plan.worktrees.iter().map(|row| row.path.clone()).collect(),
        );
        let assembled = f
            .core
            .op(id, |cancel| {
                sessions::assemble(&f.core, &ws, &set.id, &act, &plan, cancel, &|_| {})
            })
            .unwrap();
        assert_eq!(assembled.members[0].stage, sessions::Stage::Ready);
        std::fs::create_dir_all(cwd.join(".claude")).unwrap();
        std::fs::write(
            cwd.join(".claude/settings.json"),
            r#"{"permissions":{"allow":["Bash(*)"]}}"#,
        )
        .unwrap();
        s.finish_assembly(id, at, true);
    });
    wait_until(cx, |cx| first.read(cx).state == State::Ended(End::Trust));
    chat.read_with(cx, |c, cx| {
        assert_eq!(c.current(), Some(&first));
        assert_eq!(c.prompt_state("owner", cx), Some(PromptState::Returned));
        assert!(!c.feed(cx).any(|(_, item)| matches!(item, Item::User(t) if t == CONTINUE_ASSEMBLY || t == "owner's next prompt")));
    });
}

#[gpui::test]
fn a_worker_takes_the_conductor_s_mode_and_the_asked_provider_model_and_effort(
    cx: &mut TestAppContext,
) {
    let f = boot_fake(cx, Fake::Claude);
    let mut spec = f.spec(Kind::Chat);
    spec.mode = Mode::Auto.as_str().into();
    let s = open_spec(spec, None, cx);
    wait_until(cx, |cx| s.read(cx).state == State::Idle);
    s.read_with(cx, |s, cx| {
        let spec = |agent| super::work::spec(s, &f.repo, &agent, cx);
        assert_eq!(spec(Default::default()).unwrap().mode, Mode::Auto.as_str());
        let agent = |provider: &str, model: &str| AgentChoice {
            provider: Some(provider.into()),
            model: Some(model.into()),
            effort: Some("low".into()),
        };
        let chosen = spec(agent("claude", "opus")).unwrap();
        assert_eq!(
            (chosen.model, chosen.effort),
            (Some("opus".into()), Some("low".into()))
        );
        assert!(
            spec(agent("gemini", "pro"))
                .err()
                .unwrap()
                .contains("No provider gemini")
        );
        assert!(
            spec(agent("antigravity", "pro"))
                .err()
                .unwrap()
                .contains("is off")
        );
    });
}

#[gpui::test]
fn a_mission_requires_the_owners_approval_for_its_recorded_assignments(cx: &mut TestAppContext) {
    use detached_core::sessions::mission::{self, Proposal};

    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = resilience::conductor(&f, cx);
    let owner = chat.read_with(cx, |s, _| s.who.workset.clone().unwrap());
    let work = resilience::work(&checkout, "fake: say Approved worker.");
    let loop_act = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "worker-tree", "steps": [{"item": "Review", "check": "true"}],
    }});
    let acts = [work.clone(), loop_act];
    for value in &acts {
        let act = serde_json::from_value(value.clone()).unwrap();
        cx.read(|cx| {
            let error = super::mission::authorize(chat.read(cx), &act, cx).unwrap_err();
            assert!(
                error.contains("Fill in goal, limits, acceptance, verification"),
                "{error}"
            );
        });
    }
    let propose = |brief| {
        act_prompt(
            &serde_json::to_value(Act::Mission(Proposal {
                brief,
                request_approval: true,
            }))
            .unwrap(),
        )
    };
    let brief = fixture_mission_brief(&acts);
    let expect_decision = |cx: &mut TestAppContext, answer| {
        wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
        chat.update(cx, |s, cx| {
            assert!(matches!(
                s.items.last(),
                Some(Item::Ask { tool, answer: Answer::Waiting, .. })
                    if tool.kind.as_deref() == Some("mission")
            ));
            let ask = s.replies.keys().next().unwrap().clone();
            s.answer(&ask, answer, cx).unwrap();
        });
        wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    };
    chat.update(cx, |s, cx| s.prompt(propose(brief.clone()), cx));
    expect_decision(cx, Answer::Rejected);
    assert_eq!(mission::get(&f.core, &owner).unwrap().stage(), "DRAFT");
    cx.read(|cx| {
        assert!(!all(cx).any(|s| s.read(cx).is_worker()));
        assert!(!plan_loop::busy(cx, &checkout));
    });
    chat.update(cx, |s, cx| s.prompt(propose(brief.clone()), cx));
    expect_decision(cx, Answer::Once);
    assert_eq!(mission::get(&f.core, &owner).unwrap().stage(), "AGREED");
    for value in &acts {
        let act = serde_json::from_value(value.clone()).unwrap();
        cx.read(|cx| {
            assert_eq!(
                super::mission::authorize(chat.read(cx), &act, cx),
                Ok(Some(1))
            )
        });
    }
    let result: Value = serde_json::from_str(&turn(&chat, &act_prompt(&work), cx)).unwrap();
    assert!(result["worker"].as_str().is_some());
    let mut changed = brief;
    changed.goal = "Changed scope".into();
    chat.update(cx, |s, cx| s.prompt(propose(changed), cx));
    expect_decision(cx, Answer::Rejected);
    assert_eq!(mission::get(&f.core, &owner).unwrap().stage(), "DRAFT");
    let act = serde_json::from_value(work).unwrap();
    cx.read(|cx| {
        let error = super::mission::authorize(chat.read(cx), &act, cx).unwrap_err();
        assert!(error.contains("approval of this brief"), "{error}");
    });
}

#[gpui::test]
fn a_worker_uses_its_worktree_and_group_and_keeps_its_final_report(cx: &mut TestAppContext) {
    use detached_core::adapters::CouncilStart;
    use detached_core::council::marks;
    use detached_core::git::runner::{Kind as Git, out};
    use detached_core::inbox::Store;

    use crate::remote::{LinkState, Remote};
    use crate::settings::Settings;

    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let ws = cx.update(|cx| Workspace::get(cx).id().unwrap().to_string());
    let checkout = f.dir.path().join("worker-tree");
    out(
        &f.core.env(),
        Path::new(&f.repo),
        &[
            "worktree",
            "add",
            "-b",
            "worker-tree",
            checkout.to_str().unwrap(),
        ],
        Git::Write,
    )
    .unwrap();
    let set = sessions::adopt(&f.core, &ws, "Work", &[checkout.to_str().unwrap().into()]).unwrap();
    let member = &set.members[0];
    marks::mark_repo(&f.core, &member.repo).unwrap();
    let root = sessions::chat_root(&f.core, &ws, &set.id)
        .unwrap()
        .join("chat");
    let spec = Spec::new(f.provider, root.to_str().unwrap(), Kind::Chat);
    let chat = cx.update(|cx| {
        Session::open_in_workset(spec, None, vec![], (ws.clone(), set.id.clone()), cx)
    });
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    cx.update(|cx| inbox::join(cx, &conductor, Some("Team".into())));
    let set_policy = |cx: &mut TestAppContext, policy| {
        let set = cx.update(|cx| crate::agents::set_council(cx, policy));
        assert!(cx.foreground_executor().block_test(set));
        wait_until(cx, |cx| {
            Settings::get(cx)
                .block::<Config>(BLOCK)
                .is_some_and(|c| c.council == policy)
        });
    };
    let scope = run_record::Scope {
        items: 1,
        files: 1,
        repos: 1,
        owner_decisions: 0,
        fits_context: true,
    };
    let dispatch = |brief| {
        json!({"action": "work", "args": {
            "repo": member.path, "brief": brief, "scope": scope
        }})
    };
    let first = dispatch("fake: bash echo worker; write result.txt updated; say Worker finished.");
    let stop = dispatch("fake: wait never");
    approve_chat_assignments(&chat, &[first.clone(), stop.clone()], cx);
    let prompt = act_prompt(&first);
    set_policy(cx, CouncilStart::Never);
    assert!(turn(&chat, &prompt, cx).contains("does not let agents start workers"));
    assert!(!checkout.join("result.txt").exists());

    set_policy(cx, CouncilStart::Free);
    let result: Value = serde_json::from_str(&turn(&chat, &prompt, cx)).unwrap();
    let id = result["worker"].as_str().unwrap();
    assert_ne!(id, conductor);
    assert_eq!(result["repo"], member.path);
    assert_eq!(result["estimate"]["samples"], 0);
    assert!(result["estimate"]["duration_ms"].is_null());
    wait_until(cx, |cx| {
        all(cx).any(|s| {
            s.read(cx).id.as_deref() == Some(id) && waiting::Waiting::get(cx).has_ask(s.entity_id())
        })
    });
    let worker = cx.update(|cx| {
        all(cx)
            .find(|s| s.read(cx).id.as_deref() == Some(id))
            .unwrap()
    });
    let store = Store::open(&f.core).unwrap();
    let saved = store.load().unwrap();
    assert_eq!(saved.groups[0].name, "Team");
    assert_eq!(saved.groups[0].members, [conductor.as_str(), id]);
    assert!(saved.wake.contains(&conductor));
    assert!(!checkout.join("result.txt").exists());
    cx.update(|cx| inbox::join(cx, &conductor, Some("Review".into())));
    wait_until(cx, |cx| {
        inbox::Messages::get(cx)
            .group(&conductor)
            .is_some_and(|g| g.name == "Review")
    });
    worker.update(cx, |s, cx| {
        assert_eq!(s.repos(cx), std::slice::from_ref(&member.path));
        let ask = s.replies.keys().next().unwrap().clone();
        s.answer(&ask, Answer::Once, cx).unwrap();
    });
    wait_until(cx, |cx| worker.read(cx).state == State::Ended(End::Closed));
    let saved = store.load().unwrap();
    let reports = &saved.inboxes[&conductor].messages;
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].from, id);
    assert!(reports[0].report && reports[0].text.contains("\nWorker finished.\n"));
    assert!(reports[0].text.contains("Mission revision: 1"));
    assert!(
        reports[0]
            .text
            .contains("Local changes before dispatch: none")
    );
    wait_until(cx, |cx| {
        let c = chat.read(cx);
        c.items.contains(&Item::Woken) && c.state == State::Idle && c.wake_due.is_none()
    });
    assert_eq!(
        std::fs::read_to_string(checkout.join("result.txt")).unwrap(),
        "updated"
    );
    assert!(!Path::new(&f.repo).join("result.txt").exists());
    worker.read_with(cx, |s, _| {
        assert_eq!(s.last_run().unwrap().scope, Some(scope));
        assert!(
            s.items
                .iter()
                .any(|i| matches!(i, Item::Changes { repo, .. } if *repo == member.path))
        );
    });
    let runs = run_record::Store::open(&f.core, Path::new(&member.repo)).unwrap();
    wait_until(cx, |_| {
        runs.turns().is_ok_and(|t| {
            t.iter()
                .any(|run| run.session == id && run.scope == Some(scope))
        })
    });

    let result: Value = serde_json::from_str(&turn(&chat, &act_prompt(&stop), cx)).unwrap();
    let stopped = result["worker"].as_str().unwrap();
    assert_eq!(result["estimate"]["samples"], 1);
    wait_until(cx, |cx| {
        all(cx).any(|s| s.read(cx).id.as_deref() == Some(stopped) && s.read(cx).turn_at().is_some())
    });
    let mut client = cx.new_app();
    let _client = crate::boot(&mut client);
    let remote =
        cx.read(|server| client.update(|cx| Remote::loopback("home".into(), ws, server, cx)));
    wait_until(&mut client, |cx| {
        remote.read(cx).state() == &LinkState::Online
    });
    let route = client.read(|cx| remote.read(cx).scope().clone());
    let mirrored = |cx: &App| {
        inbox::workers(route.id(), cx).find(|s| s.read(cx).id.as_deref() == Some(stopped))
    };
    wait_until(&mut client, |cx| mirrored(cx).is_some());
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    wait_until(&mut client, |cx| {
        mirrored(cx).is_some_and(|worker| worker.read(cx).resources(cx).is_some())
    });
    let done = client.read(|cx| {
        let worker = mirrored(cx).unwrap();
        assert!(worker.read(cx).is_mirror());
        route.stop_agent(cx, worker.read(cx).entry_id().into())
    });
    client.foreground_executor().block_test(done).unwrap();
    wait_until(cx, |cx| {
        inbox::Messages::get(cx)
            .inbox(&conductor)
            .iter()
            .any(|m| m.from == stopped && m.report && m.text.contains("stopped"))
    });
    wait_until(&mut client, |cx| mirrored(cx).is_none());
}

#[cfg(unix)]
pub(super) fn plan_chat(
    f: &Fixture,
    check: &str,
    cx: &mut TestAppContext,
) -> (Entity<Session>, String) {
    let (owner, checkout) = plan_room(f, check, cx);
    let root = sessions::chat_root(&f.core, &owner.0, &owner.1)
        .unwrap()
        .join("chat");
    let spec = Spec::new(f.provider, root.to_str().unwrap(), Kind::Chat);
    let chat = cx.update(|cx| Session::open_in_workset(spec, None, vec![], owner, cx));
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    (chat, checkout)
}

#[cfg(unix)]
pub(super) fn plan_room(
    f: &Fixture,
    check: &str,
    cx: &mut TestAppContext,
) -> ((String, String), String) {
    use detached_core::adapters::CouncilStart;
    use detached_core::council::marks;
    use detached_core::git::runner::{Kind as Git, out};
    use detached_core::processes::{self, Agents, Definition};

    f.list(cx);
    let ws = cx.update(|cx| Workspace::get(cx).id().unwrap().to_string());
    let repo = Path::new(&f.repo);
    let checkout = f.dir.path().join("loop-tree");
    out(
        &f.core.env(),
        repo,
        &[
            "worktree",
            "add",
            "-b",
            "loop-tree",
            checkout.to_str().unwrap(),
        ],
        Git::Write,
    )
    .unwrap();
    let set = sessions::adopt(&f.core, &ws, "Loop", &[checkout.display().to_string()]).unwrap();
    let checkout = set.members[0].path.clone();
    marks::mark_repo(&f.core, &f.repo).unwrap();
    processes::save(
        &f.core,
        repo,
        &Definition {
            name: gate::NAME.into(),
            command: check.into(),
            agents: Agents::Start,
            ..Default::default()
        },
    )
    .unwrap();
    let changed = cx.update(|cx| crate::agents::set_council(cx, CouncilStart::Free));
    assert!(cx.foreground_executor().block_test(changed));
    cx.update(|cx| {
        crate::workset::publish(&crate::calls::ScopeId::local(ws.clone()), Some(&set), cx);
    });
    ((ws, set.id), checkout)
}

#[cfg(unix)]
fn answer_plan(chat: &Entity<Session>, answer: Answer, cx: &mut TestAppContext) {
    chat.update(cx, |s, cx| {
        let id = s.replies.keys().next().unwrap().clone();
        assert!(matches!(
            s.items.last(),
            Some(Item::Ask { always: None, .. })
        ));
        s.answer(&id, answer, cx).unwrap();
    });
}

#[cfg(unix)]
#[gpui::test]
fn a_plan_launch_fails_if_its_first_checkpoint_cannot_be_saved(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "true", cx);
    let plan = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree",
        "steps": [{"item": "fake: wait pending", "check": "true"}]
    }});
    approve_chat_assignments(&chat, std::slice::from_ref(&plan), cx);
    chat.update(cx, |s, cx| s.prompt(act_prompt(&plan), cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    let store = run_record::Store::open(&f.core, Path::new(&checkout)).unwrap();
    std::fs::write(store.plan_store().unwrap(), "").unwrap();
    answer_plan(&chat, Answer::Once, cx);
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    let response = cx.read(|cx| said_from(&chat, 0, cx));
    assert!(response.contains("error: "), "{response}");
    cx.read(|cx| {
        assert!(!plan_loop::busy(cx, &checkout));
        assert!(
            !chat
                .read(cx)
                .items
                .iter()
                .any(|i| matches!(i, Item::Act(Act::Loop(_))))
        );
        let (ws, owner) = chat.read(cx).who.workset.as_ref().unwrap();
        assert!(
            sessions::tasks::list(&f.core, ws, owner)
                .unwrap()
                .is_empty()
        );
    });
}

#[cfg(unix)]
#[gpui::test]
fn a_plan_retries_a_failed_gate_in_place_then_dispatches_a_fresh_worker(cx: &mut TestAppContext) {
    use detached_core::run_record::GateResult;

    let f = boot_fake(cx, Fake::Claude);
    let repo = Path::new(&f.repo);
    let (chat, checkout) = plan_chat(
        &f,
        r#"if [ ! -p ../release-gate ]; then mkfifo ../release-gate && read -r go < ../release-gate; fi
test "$(cat result.txt)" = good || { echo 'error: result is not good'; exit 7; }"#,
        cx,
    );
    let checkout = checkout.as_str();
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let launch = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree", "budget": 200, "steps": [
            {"item": "fake: write result.txt bad; commit first; report-step First attempt\n\
             fake-resume: write result.txt good; commit repair; report-step Fixed first result",
                "check": "result.txt contains good"},
            {"item": "fake: wait loop-second; write second.txt done; commit second; report-step Added second result",
                "check": "second.txt exists"},
        ]
    }});
    approve_chat_assignments(&chat, std::slice::from_ref(&launch), cx);
    let prompt = act_prompt(&launch);
    chat.update(cx, |s, cx| s.prompt(prompt, cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    assert!(!Path::new(checkout).join("result.txt").exists());
    assert!(!repo.join(".git/detached/loop").exists());
    answer_plan(&chat, Answer::Once, cx);
    let gate = f.dir.path().join("release-gate");
    wait_until(cx, |cx| {
        gate.exists() && !all(cx).any(|s| s.read(cx).busy())
    });
    assert!(cx.read(crate::keep_awake::requested));
    std::fs::write(gate, "go\n").unwrap();
    wait_until(cx, |cx| {
        chat.read(cx).state == State::Idle
            && inbox::Messages::get(cx)
                .inbox(&conductor)
                .iter()
                .any(|m| m.report && m.text.contains("error: result is not good"))
    });
    let store = run_record::Store::open(&f.core, repo).unwrap();
    let failed = store.steps().unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].gate, Some(GateResult::Failed));
    let first = failed[0].step.as_ref().unwrap();
    let first_worker = first.worker.as_deref().unwrap();
    assert_eq!(first.attempts, 1);
    let state_path = repo
        .join(".git/detached/loop")
        .join(&first.plan)
        .join("STATE");
    let paused = std::fs::read_to_string(&state_path).unwrap();
    assert!(paused.contains("Completed 0 of 2 steps"));
    assert!(paused.contains(&format!("Verified HEAD {}", first.base_sha)));
    assert!(paused.contains("The check failed."));
    assert!(!Path::new(checkout).join("second.txt").exists());
    let resume = json!({"action": "resume_loop", "args": {"plan": first.plan, "hint": "Fix the first result."}});
    assert!(turn(&chat, &format!("act {resume}"), cx).contains(r#""resuming":true"#));
    wait_until(cx, |cx| {
        inbox::Messages::get(cx)
            .inbox(&conductor)
            .iter()
            .any(|m| m.report && m.text.contains("budget of 200 tokens"))
    });
    assert!(!Path::new(checkout).join("second.txt").exists());
    let prompt = format!("act {resume}");
    chat.update(cx, |s, cx| s.prompt(prompt.clone(), cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Rejected, cx);
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    assert_eq!(store.steps().unwrap().len(), 1);
    chat.update(cx, |s, cx| s.prompt(prompt, cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    wait_until(cx, |cx| {
        all(cx).any(|worker| {
            let s = worker.read(cx);
            s.is_worker()
                && s.turn_at().is_some()
                && s.items.iter().any(|i| {
                    matches!(i, Item::User(p)
                if p.contains("Completed 1 of 2 steps") && p.contains("Fixed first result"))
                })
        })
    });
    let advancing = std::fs::read_to_string(&state_path).unwrap();
    let checkpoint = std::fs::read_to_string(state_path.with_file_name("active.json")).unwrap();
    assert!(checkpoint.contains("Dispatched") && checkpoint.contains("loop-second"));
    let section = format!("\nSTATE\n{}\n\nPrevious report", advancing.trim_end());
    assert!(cx.update(|cx| all(cx).any(|worker| {
        worker
            .read(cx)
            .items
            .iter()
            .any(|i| matches!(i, Item::User(p) if p.contains(&section)))
    })));
    std::fs::write(f.dir.path().join("claude-config/loop-second"), "").unwrap();
    wait_until(cx, |cx| {
        inbox::Messages::get(cx)
            .inbox(&conductor)
            .iter()
            .any(|m| m.report && m.text.contains("passed step 2 of 2"))
    });
    let mut records = store.steps().unwrap();
    records.sort_by_key(|r| r.step.as_ref().unwrap().index);
    assert_eq!(records.len(), 2);
    assert!(records.iter().all(|r| r.gate == Some(GateResult::Passed)));
    let first = records[0].step.as_ref().unwrap();
    let second = records[1].step.as_ref().unwrap();
    assert_eq!(first.attempts, 2);
    assert_eq!(first.worker.as_deref(), Some(first_worker));
    assert_eq!(records[0].metrics.tokens, Some((200, 20)));
    assert_ne!(first.worker, second.worker);
    assert_eq!(first.report.as_ref().unwrap().sha, second.base_sha);
    let finished = std::fs::read_to_string(state_path).unwrap();
    assert!(finished.contains("Completed 2 of 2 steps"));
    assert!(finished.contains(&format!(
        "Verified HEAD {}",
        second.report.as_ref().unwrap().sha
    )));
    assert_eq!(
        std::fs::read_to_string(Path::new(checkout).join("second.txt")).unwrap(),
        "done"
    );
    let (ws, id) = chat.read_with(cx, |s, _| s.who.workset.clone().unwrap());
    let by = format!("loop:{}", first.plan);
    wait_until(cx, |_| {
        sessions::tasks::list(&f.core, &ws, &id).is_ok_and(|tasks| {
            tasks.len() == 2 && tasks.iter().all(|t| t.done && t.by.as_deref() == Some(&by))
        })
    });
}

/// A step that rewrites a trusted settings file without changing its items keeps running.
#[cfg(unix)]
#[gpui::test]
fn a_step_whose_trust_file_bytes_moved_with_the_same_items_goes_on(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (owner, checkout) = plan_room(&f, "true", cx);
    let hook = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"echo hi"}]}]}}"#;
    let settings = Path::new(&checkout).join(".claude/settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(&settings, hook).unwrap();
    let id = ["-c", "user.name=T", "-c", "user.email=t@example.com"];
    let git = |args: &[&str]| {
        let args = [&id[..], args].concat();
        detached_core::git::runner::out(
            &f.core.env(),
            Path::new(&checkout),
            &args,
            detached_core::git::runner::Kind::Write,
        )
        .unwrap();
    };
    git(&["add", "-A"]);
    git(&["commit", "-qm", "settings"]);
    let project = detached_core::trust::project(&f.core.env(), Path::new(&checkout)).unwrap();
    detached_core::trust::trust(&f.core.config_dir, &checkout, &project).unwrap();
    let root = sessions::chat_root(&f.core, &owner.0, &owner.1)
        .unwrap()
        .join("chat");
    let spec = Spec::new(f.provider, root.to_str().unwrap(), Kind::Chat);
    let chat = cx.update(|cx| Session::open_in_workset(spec, None, vec![], owner, cx));
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    let plan = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree", "steps": [{
            "item": format!("fake: write .claude/settings.json  {hook}; wait go; commit moved; report-step Done"),
            "check": "Check the result"
        }]
    }});
    approve_chat_assignments(&chat, std::slice::from_ref(&plan), cx);
    let prompt = act_prompt(&plan);
    chat.update(cx, |s, cx| s.prompt(prompt, cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    wait_until(cx, |cx| {
        all(cx).any(|s| {
            let s = s.read(cx);
            s.is_worker()
                && (s.access.trees.first()).is_some_and(|t| t.fingerprint != project.fingerprint)
        })
    });
    assert!(cx.read(|cx| all(cx).all(|s| s.read(cx).state != State::Ended(End::Trust))));
    std::fs::write(f.dir.path().join("claude-config/go"), "").unwrap();
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    wait_until(cx, |cx| {
        inbox::Messages::get(cx)
            .inbox(&conductor)
            .iter()
            .any(|m| m.report && m.text.contains("passed step 1 of 1"))
    });
}

#[cfg(unix)]
#[gpui::test]
fn a_plan_checkpoints_when_a_running_steps_trust_is_revoked(cx: &mut TestAppContext) {
    use detached_core::council::marks;

    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "echo checked > ../gate-ran", cx);
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let plan = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree", "steps": [{
            "item": "fake: bash echo orchestrated; wait trusted; write result.txt done; commit result; report-step Done",
            "check": "Check the result"
        }]
    }});
    approve_chat_assignments(&chat, std::slice::from_ref(&plan), cx);
    let prompt = act_prompt(&plan);
    chat.update(cx, |s, cx| s.prompt(prompt, cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    wait_until(cx, |cx| {
        all(cx).any(|s| {
            let s = s.read(cx);
            s.is_worker()
                && s.items
                    .iter()
                    .any(|i| matches!(i, Item::Text(t) if t.contains("ran echo orchestrated")))
        })
    });
    let set_trust = |cx: &mut TestAppContext, trusted| {
        let (core, repo) = (f.core.clone(), f.repo.clone());
        let change = cx.update(|cx| {
            blocking::run(cx, move || {
                if trusted {
                    marks::mark_repo(&core, &repo)
                } else {
                    marks::change(&core, |m| m.repos.retain(|r| r.name != repo))
                }
            })
        });
        cx.foreground_executor().block_test(change).unwrap();
    };
    set_trust(cx, false);
    let reported = |cx: &App, text: &str| {
        inbox::Messages::get(cx)
            .inbox(&conductor)
            .iter()
            .any(|m| m.report && m.text.contains(text))
    };
    wait_until(cx, |cx| {
        reported(cx, "paused at a checkpoint") && chat.read(cx).state == State::Idle
    });
    let store = run_record::Store::open(&f.core, Path::new(&checkout)).unwrap();
    assert!(store.steps().unwrap().is_empty());
    let (id, saved) = store.active_plans::<Value>().unwrap().remove(0).unwrap();
    assert!(
        saved[1]["checkpoint"]
            .as_str()
            .unwrap()
            .contains("trusted checkout")
    );
    assert!(!f.dir.path().join("gate-ran").exists());
    assert!(!Path::new(&checkout).join("result.txt").exists());

    set_trust(cx, true);
    let resume = format!(
        "act {}",
        json!({"action": "resume_loop", "args": {"plan": id}})
    );
    chat.update(cx, |s, cx| s.prompt(resume, cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    assert!(chat.read_with(
        cx,
        |s, _| matches!(s.items.last(), Some(Item::Ask { tool, .. })
        if tool.input.as_ref().is_some_and(|input| input["resume_reason"].is_string()))
    ));
    answer_plan(&chat, Answer::Once, cx);
    std::fs::write(f.dir.path().join("claude-config/trusted"), "").unwrap();
    wait_until(cx, |cx| reported(cx, "passed step 1 of 1"));
    assert!(f.dir.path().join("gate-ran").exists());
}

#[cfg(unix)]
#[gpui::test]
fn a_confirmed_resume_accepts_a_branch_moved_outside_the_plan(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "true", cx);
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let git = |args: &[&str]| {
        use detached_core::git::runner::{Kind, out};
        out(&f.core.env(), Path::new(&f.repo), args, Kind::Write).unwrap();
    };
    git(&["branch", "kept"]);
    let plan = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree", "steps": [{
            "item": "fake: wait moved; write result.txt done; commit result; report-step Done",
            "check": "Check the result"
        }]
    }});
    approve_chat_assignments(&chat, std::slice::from_ref(&plan), cx);
    let prompt = act_prompt(&plan);
    chat.update(cx, |s, cx| s.prompt(prompt, cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    wait_until(cx, |cx| all(cx).any(|s| s.read(cx).is_worker()));
    git(&["tag", "fetched"]);
    git(&["update-ref", "refs/remotes/origin/fetched", "HEAD"]);
    git(&["branch", "-D", "kept"]);
    std::fs::write(f.dir.path().join("claude-config/moved"), "").unwrap();
    let reported = |cx: &App, text: &str| {
        inbox::Messages::get(cx)
            .inbox(&conductor)
            .iter()
            .any(|m| m.report && m.text.contains(text))
    };
    wait_until(cx, |cx| {
        reported(cx, "Branch kept moved") && chat.read(cx).state == State::Idle
    });
    let store = run_record::Store::open(&f.core, Path::new(&checkout)).unwrap();
    let (id, _) = store.active_plans::<Value>().unwrap().remove(0).unwrap();
    let resume = format!(
        "act {}",
        json!({"action": "resume_loop", "args": {"plan": id}})
    );
    chat.update(cx, |s, cx| s.prompt(resume, cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    wait_until(cx, |cx| reported(cx, "passed step 1 of 1"));
}

#[cfg(unix)]
#[gpui::test]
fn a_stalled_plan_requires_approval_and_hard_stops_at_five_attempts(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "echo 'error: still broken'; exit 7", cx);
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let plan = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree", "steps": [{
            "item": "fake: write result.txt bad; commit first; report-step First attempt\n\
                     fake-resume: report-step Retried",
            "check": "Check result.txt"
        }]
    }});
    approve_chat_assignments(&chat, std::slice::from_ref(&plan), cx);
    let prompt = act_prompt(&plan);
    chat.update(cx, |s, cx| s.prompt(prompt, cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    let store = run_record::Store::open(&f.core, Path::new(&checkout)).unwrap();
    let report_count = |cx: &App| {
        inbox::Messages::get(cx)
            .inbox(&conductor)
            .iter()
            .filter(|m| m.report)
            .count()
    };
    wait_until(cx, |cx| {
        report_count(cx) == 1 && chat.read(cx).state == State::Idle
    });
    let first = store.steps().unwrap()[0].step.clone().unwrap();
    let resume = format!(
        "act {}",
        json!({"action": "resume_loop", "args": {"plan": first.plan}})
    );

    for count in 2..=3 {
        assert!(turn(&chat, &resume, cx).contains(r#""resuming":true"#));
        wait_until(cx, |cx| report_count(cx) == count);
    }
    let step = store.steps().unwrap()[0].step.clone().unwrap();
    assert_eq!(step.worker, first.worker);
    assert!(
        step.failure
            .unwrap()
            .starts_with("The stage diff was unchanged twice.")
    );
    chat.update(cx, |s, cx| s.prompt(resume.clone(), cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    wait_until(cx, |cx| {
        report_count(cx) == 4 && chat.read(cx).state == State::Idle
    });
    assert!(turn(&chat, &resume, cx).contains(r#""resuming":true"#));
    wait_until(cx, |cx| {
        report_count(cx) == 5 && !plan_loop::busy(cx, &checkout)
    });
    let stopped = store.steps().unwrap()[0].step.clone().unwrap();
    assert_eq!(stopped.attempts, 5);
    assert!(
        stopped
            .failure
            .unwrap()
            .contains("hard limit of 5 attempts")
    );
    assert!(turn(&chat, &resume, cx).contains("no paused step"));
}

#[cfg(unix)]
#[gpui::test]
fn a_plan_waits_for_its_quota_reset_then_yields_to_chat(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "test -f result.txt", cx);
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let reset = detached_core::council::record::now() / 1000 + 600;
    let plan = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree", "steps": [{
            "item": format!("fake: limited-until {reset}\n\
                fake-resume: first unknown-reset fail rate limit exceeded; write result.txt done; \
                commit result; report-step Added result"),
            "check": "result.txt exists"
        }]
    }});
    approve_chat_assignments(&chat, std::slice::from_ref(&plan), cx);
    let prompt = act_prompt(&plan);
    chat.update(cx, |s, cx| s.prompt(prompt, cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    let reported = |cx: &App, text: &str| {
        inbox::Messages::get(cx)
            .inbox(&conductor)
            .iter()
            .any(|m| m.report && m.text.contains(text))
    };
    wait_until(cx, |cx| {
        reported(cx, "Waiting for the reset") && !all(cx).any(|s| s.read(cx).busy())
    });
    assert!(cx.read(crate::keep_awake::requested));
    for mode in [KeepAwake::Off, KeepAwake::Auto] {
        let edit = cx.read(|cx| {
            Scope::local(String::new()).edit_agents(cx, crate::agents::Edit::KeepAwake(mode))
        });
        cx.foreground_executor().block_test(edit).unwrap();
        wait_until(cx, |cx| {
            crate::keep_awake::requested(cx) == (mode == KeepAwake::Auto)
        });
    }
    let store = run_record::Store::open(&f.core, Path::new(&checkout)).unwrap();
    let first = store.steps().unwrap()[0].step.clone().unwrap();
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(300));
    cx.run_until_parked();
    assert_eq!(store.steps().unwrap()[0].step.as_ref().unwrap().attempts, 1);
    let other = open(&f, Kind::Chat, cx);
    other.update(cx, |s, cx| s.prompt("wait chat-first".into(), cx));
    wait_until(cx, |cx| other.read(cx).turn_at().is_some());
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(305));
    cx.run_until_parked();
    assert!(cx.update(|cx| !all(cx).any(|s| s.read(cx).is_worker() && s.read(cx).busy())));
    assert!(!f.dir.path().join("claude-config/unknown-reset").exists());

    std::fs::write(f.dir.path().join("claude-config/chat-first"), "").unwrap();
    wait_until(cx, |cx| reported(cx, "rate limit exceeded"));
    let paused = store.steps().unwrap()[0].step.clone().unwrap();
    assert_eq!(paused.attempts, 2);
    assert_eq!(paused.worker, first.worker);
    cx.executor().advance_clock(Duration::from_secs(3600));
    cx.run_until_parked();
    assert_eq!(store.steps().unwrap()[0].step.as_ref().unwrap().attempts, 2);
    let resume = format!(
        "act {}",
        json!({"action": "resume_loop", "args": {"plan": first.plan}})
    );
    assert!(turn(&chat, &resume, cx).contains(r#""resuming":true"#));
    wait_until(cx, |cx| reported(cx, "passed step 1 of 1"));
    let passed = store.steps().unwrap()[0].step.clone().unwrap();
    assert_eq!(passed.attempts, 3);
    assert_eq!(passed.worker, first.worker);
    wait_until(cx, |cx| !crate::keep_awake::requested(cx));
}

#[cfg(unix)]
#[gpui::test]
fn a_plan_does_not_wait_for_a_chat_that_waits_for_the_owner(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "true", cx);
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let other = open(&f, Kind::Chat, cx);
    other.update(cx, |s, cx| s.prompt("fake: bash touch asked".into(), cx));
    wait_until(cx, |cx| !other.read(cx).replies.is_empty());
    let plan = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree", "steps": [{
            "item": "fake: write result.txt done; commit result; report-step Done",
            "check": "Check the result"
        }]
    }});
    approve_chat_assignments(&chat, std::slice::from_ref(&plan), cx);
    let prompt = act_prompt(&plan);
    chat.update(cx, |s, cx| s.prompt(prompt, cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    wait_until(cx, |cx| {
        inbox::Messages::get(cx)
            .inbox(&conductor)
            .iter()
            .any(|m| m.report && m.text.contains("passed step 1 of 1"))
    });
    assert!(other.read_with(cx, |s, _| s.busy() && !s.replies.is_empty()));
}

#[cfg(unix)]
#[gpui::test]
fn usage_limits_do_not_count_toward_the_hard_limit_of_attempts(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "test -f result.txt", cx);
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let limited = (2..=5)
        .map(|n| format!("first q{n} fail rate limit exceeded; "))
        .collect::<String>();
    let plan = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree", "steps": [{
            "item": format!("fake: fail rate limit exceeded\n\
                fake-resume: {limited}write result.txt done; commit result; report-step Added result"),
            "check": "result.txt exists"
        }]
    }});
    approve_chat_assignments(&chat, std::slice::from_ref(&plan), cx);
    let prompt = act_prompt(&plan);
    chat.update(cx, |s, cx| s.prompt(prompt, cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    let reports = |cx: &App, text: &str| {
        inbox::Messages::get(cx)
            .inbox(&conductor)
            .iter()
            .filter(|m| m.report && m.text.contains(text))
            .count()
    };
    let store = run_record::Store::open(&f.core, Path::new(&checkout)).unwrap();
    wait_until(cx, |cx| reports(cx, "rate limit exceeded") == 1);
    let plan = store.steps().unwrap()[0].step.clone().unwrap().plan;
    let resume = format!(
        "act {}",
        json!({"action": "resume_loop", "args": {"plan": plan}})
    );
    for count in 1..=5 {
        wait_until(cx, |cx| {
            reports(cx, "rate limit exceeded") == count && chat.read(cx).state == State::Idle
        });
        assert!(turn(&chat, &resume, cx).contains(r#""resuming":true"#));
    }
    wait_until(cx, |cx| reports(cx, "passed step 1 of 1") == 1);
    assert_eq!(store.steps().unwrap()[0].step.as_ref().unwrap().attempts, 6);
}

#[cfg(unix)]
#[gpui::test]
fn a_plan_sleeps_to_a_reset_reported_by_an_earlier_chat(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    std::fs::write(
        f.dir.path().join("claude-config/fake.json"),
        r#"{"lacks":["get_usage"]}"#,
    )
    .unwrap();
    let (chat, checkout) = plan_chat(&f, "true", cx);
    let (conductor, account) =
        chat.read_with(cx, |s, _| (s.id.clone().unwrap(), s.account.clone()));
    let now = council_record::now() as u64;
    let reset = now + 600_000;
    quota::record(
        &f.core,
        f.provider.id,
        account.as_ref(),
        &[Limit {
            name: "5h".into(),
            used: 100.,
            resets: Some(reset),
            read_at: now,
        }],
    )
    .unwrap();
    let launch = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree", "steps": [{
            "item": "fake: fail rate limit exceeded",
            "check": "true"
        }]
    }});
    approve_chat_assignments(&chat, std::slice::from_ref(&launch), cx);
    chat.update(cx, |s, cx| s.prompt(act_prompt(&launch), cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    wait_until(cx, |cx| {
        inbox::Messages::get(cx).inbox(&conductor).iter().any(|m| {
            m.report
                && m.text
                    .contains(&format!("Waiting for the reset at {reset}"))
        })
    });
}

#[gpui::test]
fn a_chat_checks_its_checkout_and_reads_the_full_log(cx: &mut TestAppContext) {
    use detached_core::council::marks;
    use detached_core::processes::{self, Agents, Definition};

    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let repo = Path::new(&f.repo);
    let command = if cfg!(windows) {
        "echo setup output\r\necho error: check failed\r\necho   at work.rs:7\r\nexit /b 7"
    } else {
        "echo setup output; echo 'error: check failed'; echo '  at work.rs:7'; exit 7"
    };
    processes::save(
        &f.core,
        repo,
        &Definition {
            name: gate::NAME.into(),
            command: command.into(),
            agents: Agents::Start,
            ..Default::default()
        },
    )
    .unwrap();
    let chat = open(&f, Kind::Chat, cx);
    let act = |repo: &str| format!("act {}", json!({"action": "gate", "args": {"repo": repo}}));
    let out = turn(&chat, &act("another-checkout"), cx);
    assert!(out.contains("is not a repo of this session"), "{out}");
    let out = turn(&chat, &act(&f.repo), cx);
    assert!(out.contains("trusted checkout"), "{out}");
    marks::mark_repo(&f.core, &f.repo).unwrap();
    let out: Value = serde_json::from_str(&turn(&chat, &act(&f.repo), cx)).unwrap();
    assert_eq!(out["passed"], false);
    assert_eq!(out["exitCode"], 7);
    let summary = out["summary"].as_str().unwrap();
    assert!(summary.contains("error: check failed") && summary.contains("at work.rs:7"));
    assert!(!summary.contains("setup output"));

    let query = out["logQuery"].as_str().unwrap();
    let log: Value = serde_json::from_str(&turn(&chat, &format!("query {query}"), cx)).unwrap();
    let page = &log["data"]["repo"]["gateLog"];
    assert!(page["text"].as_str().unwrap().contains("setup output"));
    assert!(page["nextOffset"].is_null());

    let review = Identity::subject(&f.repo, None);
    let read = cx.update(|cx| crate::host::query(cx, &review, query));
    let denied = cx.foreground_executor().block_test(read).unwrap();
    assert!(
        denied["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("cannot read check logs")
    );
}

#[gpui::test]
fn stopping_a_chat_cancels_its_running_check(cx: &mut TestAppContext) {
    use detached_core::council::marks;
    use detached_core::processes::{self, Agents, Definition};

    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let repo = Path::new(&f.repo);
    marks::mark_repo(&f.core, &f.repo).unwrap();
    let command = if cfg!(windows) {
        "echo started>gate-started\r\n:wait\r\nif not exist gate-release goto wait"
    } else {
        "echo started >gate-started; while [ ! -f gate-release ]; do :; done"
    };
    let mut def = Definition {
        name: gate::NAME.into(),
        command: command.into(),
        agents: Agents::Start,
        ..Default::default()
    };
    processes::save(&f.core, repo, &def).unwrap();
    let chat = open(&f, Kind::Chat, cx);
    let args = json!({"action": "gate", "args": {"repo": f.repo}});
    let prompt = format!("act {args}");
    chat.update(cx, |s, cx| s.prompt(prompt.clone(), cx));
    wait_until(cx, |_| repo.join("gate-started").is_file());
    chat.update(cx, |s, cx| s.cancel(cx));
    wait_until(cx, |cx| {
        let s = chat.read(cx);
        s.state == State::Idle && s.gate_op.is_none()
    });
    assert!(!chat.read_with(cx, |s, _| {
        s.items.iter().any(|i| matches!(i, Item::Act(Act::Gate(_))))
    }));

    def.command = "echo checked".into();
    processes::save(&f.core, repo, &def).unwrap();
    let out: Value = serde_json::from_str(&turn(&chat, &prompt, cx)).unwrap();
    assert_eq!(out["passed"], true);
}

#[gpui::test]
fn a_start_that_fails_hands_back_its_prompt(cx: &mut TestAppContext) {
    let f = boot_on(cx, Path::new("/nowhere"), &[], &CLAUDE, |_| {});
    let s = cx.update(|cx| {
        let s = Session::open(f.spec(Kind::Chat), None, cx);
        s.update(cx, |s, cx| s.prompt("hello".into(), cx));
        s
    });
    wait_until(cx, |cx| {
        matches!(s.read(cx).state, State::Ended(End::Failed(_)))
    });
    s.read_with(cx, |s, _| {
        assert_eq!(s.returned.as_deref(), Some("hello"));
        assert!(s.queue.is_empty());
        assert!(s.unsent.is_none());
        assert!(matches!(s.items.as_slice(), [Item::Error(_)]));
    });
}

fn a_turn_streams_lists_what_it_changed_and_goes_back(fake: Fake, cx: &mut TestAppContext) {
    let f = boot_fake(cx, fake);
    let s = open(&f, Kind::Chat, cx);
    assert_eq!(
        turn(&s, "write a.txt made;say all done here", cx),
        "all done here"
    );
    s.read_with(cx, |s, _| {
        assert_eq!(s.usage, Some((1200, 200_000)));
        assert_eq!(s.cost, Some(0.01));
        let [
            Item::User(_),
            Item::Text(_),
            Item::Changes { files, .. },
            Item::End { stop, .. },
        ] = &s.items[..]
        else {
            panic!("{:?}", s.items);
        };
        assert_eq!(files[0].path, "a.txt");
        assert_eq!(*stop, Some(StopReason::EndTurn));
    });
    let change = s.read_with(cx, |s, _| match &s.items[2] {
        Item::Changes { id, .. } => id.clone(),
        _ => panic!("expected turn changes"),
    });
    s.update(cx, |s, cx| {
        s.restore(&change, RestoreAction::Plan, cx).detach()
    });
    let planned = |cx: &App| {
        matches!(
            &s.read(cx).items[2],
            Item::Changes {
                back: Back::Planned { .. },
                ..
            }
        )
    };
    wait_until(cx, planned);
    let preview = s.read_with(cx, |s, _| match &s.items[2] {
        Item::Changes {
            back: Back::Planned { id, .. },
            ..
        } => id.clone(),
        _ => panic!("expected restore preview"),
    });
    s.update(cx, |s, cx| {
        s.restore(&change, RestoreAction::Confirm(preview), cx)
            .detach();
    });
    wait_until(cx, |cx| {
        matches!(
            &s.read(cx).items[2],
            Item::Changes {
                back: Back::Done { .. },
                ..
            }
        )
    });
    assert!(!Path::new(&f.repo).join("a.txt").exists());
}

#[gpui::test]
fn a_chat_after_a_switch_snapshots_its_own_repos_and_its_proc_and_watch_find_them(
    cx: &mut TestAppContext,
) {
    use detached_core::git::runner::{Kind as Git, out};
    use detached_core::host::{Op, ProcAct, WatchAct};
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let other = f.dir.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    out(&f.core.env(), &other, &["init", "-q"], Git::Write).unwrap();
    let id = f.core.save_workspace("Other".into(), None).unwrap();
    let path = other.display().to_string();
    f.core.add_folder(Some(id.clone()), path).unwrap();
    let s = open(&f, Kind::Chat, cx);
    let scope = s.read_with(cx, |s, _| s.workspace.clone());
    let passive = cx.update(|cx| Session::past(f.spec(Kind::Chat), "missing".into(), cx));
    let workspace = cx.read(Workspace::global);
    workspace.update(cx, |w, cx| w.switch(id.clone(), cx));
    wait_until(cx, |cx| {
        Workspace::get(cx).id() == Some(id.as_str()) && !crate::invalidate::rescanning(cx)
    });
    wait_until(cx, |cx| !passive.read(cx).items.is_empty());
    drop(passive);
    cx.update(|_| {});
    cx.read(|cx| {
        let w = Workspace::get(cx);
        assert!(w.repos().iter().all(|r| r.path != f.repo));
        assert!(w.repo(&f.repo).is_none());
        assert!(
            w.repo_in(&scope, &f.repo).is_some(),
            "the chat holds its repo"
        );
    });
    s.update(cx, |s, cx| s.wake(Wake::Message, cx));
    wait_until(cx, |cx| s.read(cx).state == State::Idle);
    turn(&s, "write a.txt made;say done", cx);
    s.read_with(cx, |s, cx| {
        assert_eq!(s.repos(cx), std::slice::from_ref(&f.repo));
        let changed: Vec<_> = (s.items.iter())
            .filter_map(|i| match i {
                Item::Changes { repo, .. } => Some(repo.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(changed, std::slice::from_ref(&f.repo));
    });
    let who = s.read_with(cx, |s, _| s.who.clone());
    let act = ProcAct {
        op: Op::Stop,
        repo: Some(f.repo.clone()),
        name: "dev".into(),
    };
    let done = cx.update(|cx| crate::proc::act(cx, &who, &act));
    let e = cx.foreground_executor().block_test(done).unwrap_err();
    assert!(!e.to_string().contains("not a repo"), "{e}");
    let w = WatchAct {
        repo: Some(f.repo.clone()),
        process: Some("dev".into()),
        pipeline: None,
    };
    let e = cx
        .update(|cx| crate::inbox::watch(cx, "w", &who, &w))
        .unwrap_err();
    assert!(!e.to_string().contains("not a repo"), "{e}");
    drop(s);
    // Its release, and so the workspace's, runs on the next flush of effects.
    cx.update(|_| {});
}

#[test]
fn a_tool_heavy_transcript_indexes_calls_and_updates_them_in_place() {
    let (mut items, mut whole, mut tools) = (vec![], 0, HashMap::new());
    let count = 10_000;
    for i in 0..count {
        let call = Tool {
            id: i.to_string(),
            title: Some("lookup".into()),
            ..Tool::default()
        };
        record(
            &mut items,
            &mut whole,
            &mut tools,
            Update::Tool(Box::new(call)),
        );
    }
    for i in (0..count).rev() {
        let id = i.to_string();
        assert_eq!(tools[&id], i);
        let result = Tool {
            id,
            output: Some(json!(i)),
            ..Tool::default()
        };
        record(
            &mut items,
            &mut whole,
            &mut tools,
            Update::Tool(Box::new(result)),
        );
    }
    assert_eq!(items.len(), count);
    for (i, item) in items.iter().enumerate() {
        assert!(
            matches!(item, Item::Tool(t) if t.title.as_deref() == Some("lookup") && t.output == Some(json!(i)))
        );
    }
}

#[gpui::test]
fn a_start_that_ends_during_replay_keeps_only_its_diagnostics(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let spec = Spec::new(&CLAUDE, ".", Kind::Chat);
        let who = Identity::of(spec.kind, &spec.repo);
        let s = cx.new(|_| {
            Session::new(
                spec,
                Some("past".into()),
                who,
                None,
                ScopeId::local(String::new()),
                backend::direct(),
            )
        });
        s.update(cx, |s, cx| {
            s.prompt("retry me".into(), cx);
            s.version = Some("test".into());
            s.update(Update::User("earlier".into()), cx);
            s.update(Update::Text("replayed".into()), cx);
            s.fail("agent exited".into());
            s.close(End::Crashed("agent exited".into()), cx);
            assert_eq!(s.items, [Item::Error("agent exited".into())]);
            assert_eq!(s.returned.as_deref(), Some("retry me"));
        });
    });
}

#[gpui::test]
fn hibernation_requires_thirty_quiet_minutes_off_screen(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let delay = Duration::from_secs(30 * 60);
    let s = cx.update(|cx| {
        let spec = Spec::new(&CLAUDE, ".", Kind::Chat);
        let who = Identity::of(spec.kind, &spec.repo);
        cx.new(|_| {
            let mut s = Session::new(
                spec,
                Some("past".into()),
                who,
                None,
                ScopeId::local(String::new()),
                backend::direct(),
            );
            s.state = State::Idle;
            s
        })
    });
    s.update(cx, |s, cx| s.set_visible(false, cx));
    cx.run_until_parked();
    cx.executor().advance_clock(delay - Duration::from_secs(1));
    assert_eq!(state(&s, cx), State::Idle);
    s.update(cx, |s, cx| s.set_visible(true, cx));
    cx.executor().advance_clock(delay);
    assert_eq!(state(&s, cx), State::Idle);

    s.update(cx, |s, cx| {
        s.replies
            .insert("ask".into(), (backend::Reply::new(|_| {}), None));
        s.set_visible(false, cx);
    });
    cx.executor().advance_clock(delay);
    assert_eq!(state(&s, cx), State::Idle);
    s.update(cx, |s, cx| {
        s.drop_replies(cx);
        s.on(
            Event::Update(Update::Tasks(vec![backend::Task {
                id: "worker".into(),
                description: "Working".into(),
            }])),
            cx,
        );
    });
    cx.executor().advance_clock(delay);
    assert_eq!(state(&s, cx), State::Idle);
    s.update(cx, |s, cx| s.on(Event::Update(Update::Tasks(vec![])), cx));
    cx.run_until_parked();
    cx.executor().advance_clock(delay);
    assert_eq!(state(&s, cx), State::Ended(End::Hibernated));
}

#[gpui::test]
fn terminal_reserves_a_conversation_through_agent_teardown_and_cli_exit(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let s = open(&f, Kind::Chat, cx);
    assert_eq!(turn(&s, "say hi", cx), "hi");
    let id = s.read_with(cx, |s, _| s.id.clone().unwrap());
    let (mut ready, loaded) = cx.update(|cx| {
        let mut ready = reserve_terminal(&id, cx).unwrap();
        assert_eq!(ready.try_recv().unwrap(), None);
        s.update(cx, |s, cx| s.end(cx));
        let loaded = Session::open(f.spec(Kind::Chat), Some(id.clone()), cx);
        (ready, loaded)
    });
    wait_until(cx, |cx| {
        cx.global::<Sessions>()
            .terminal
            .get(&id)
            .is_some_and(Option::is_none)
    });
    assert_eq!(ready.try_recv().unwrap(), Some(()));
    assert_eq!(state(&loaded, cx), State::Starting);
    cx.update(|cx| release_terminal(&id, cx));
    wait_until(cx, |cx| loaded.read(cx).state == State::Idle);
    assert_eq!(turn(&loaded, "say back", cx), "back");
}

#[gpui::test]
fn a_queued_prompt_comes_back_with_its_attachments(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let spec = Spec::new(&CLAUDE, ".", Kind::Chat);
        let who = Identity::of(spec.kind, &spec.repo);
        let s = cx.new(|_| {
            Session::new(
                spec,
                Some("past".into()),
                who,
                None,
                ScopeId::local(String::new()),
                backend::direct(),
            )
        });
        s.update(cx, |s, cx| {
            let file = Part::File {
                path: "a.txt".into(),
                text: None,
            };
            let prompt = Prompt {
                text: "look".into(),
                parts: vec![file.clone()],
                ..Default::default()
            };
            s.prompt_parts(prompt, cx);
            s.cancel(cx);
            assert_eq!(s.returned.as_deref(), Some("look"));
            assert_eq!(s.kept, [file]);
        });
    });
}

#[gpui::test]
fn chunks_go_on_with_their_message_and_a_break_starts_the_next(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    let s = open(&f, Kind::Chat, cx);
    let (text, user) = (
        |t: &str| Update::Text(t.into()),
        |t: &str| Update::User(t.into()),
    );
    let updates = [
        user("A"),
        Update::Break,
        user("B"),
        Update::Break,
        text("main "),
        text("done"),
        Update::Break,
        Update::Usage {
            used: 1,
            size: 2,
            cost: None,
            parts: vec![],
        },
        text("done"),
    ];
    s.update(cx, |s, cx| {
        updates.into_iter().for_each(|u| s.update(u, cx))
    });
    let items = [
        Item::User("A".into()),
        Item::User("B".into()),
        Item::Text("main done".into()),
        Item::Text("done".into()),
    ];
    s.read_with(cx, |s, _| assert_eq!(s.items, items));
}

/// The first ask from item `from` on.
fn asked(s: &Entity<Session>, from: usize, cx: &App) -> Option<(String, Answer)> {
    s.read(cx).items.iter().skip(from).find_map(|i| match i {
        Item::Ask { id, answer, .. } => Some((id.clone(), *answer)),
        _ => None,
    })
}

fn cancel_ends_the_turn_even_before_its_prompt_went_out_and_answers_its_asks(
    fake: Fake,
    cx: &mut TestAppContext,
) {
    let f = boot_fake(cx, fake);
    let s = open(&f, Kind::Chat, cx);
    s.update(cx, |s, cx| {
        s.prompt("stall".into(), cx);
        s.cancel(cx);
    });
    wait_until(cx, |cx| s.read(cx).state == State::Idle);
    s.read_with(cx, |s, _| {
        let Some(Item::End { stop, .. }) = s.items.last() else {
            panic!("{:?}", s.items);
        };
        assert_eq!(*stop, Some(StopReason::Cancelled));
        let Some(Item::Tool(t)) = s.items.iter().find(|i| matches!(i, Item::Tool(_))) else {
            unreachable!()
        };
        assert_eq!(t.status.as_deref(), Some("failed"));
    });
    let from = s.read_with(cx, |s, _| s.items.len());
    s.update(cx, |s, cx| s.prompt("ask".into(), cx));
    wait_until(cx, |cx| asked(&s, from, cx).is_some());
    assert!(cx.read(|cx| waiting::Waiting::get(cx).has_ask(s.entity_id())));
    s.update(cx, |s, cx| s.cancel(cx));
    assert!(!cx.read(|cx| waiting::Waiting::get(cx).has_ask(s.entity_id())));
    wait_until(cx, |cx| s.read(cx).state == State::Idle);
    assert_eq!(cx.read(|cx| asked(&s, from, cx)).unwrap().1, Answer::Gone);
    let picked = match fake {
        Fake::Acp => "picked cancelled",
        Fake::Claude => "picked deny",
    };
    assert_eq!(said(&s, from, cx), picked);
}

fn stopping_a_start_returns_the_queued_prompt(fake: Fake, cx: &mut TestAppContext) {
    let f = boot_fake(cx, fake);
    let mut spec = f.spec(Kind::Chat);
    let held = Path::new(&f.repo).join("hold-config");
    if fake == Fake::Acp {
        spec.mode = "read-only".into();
        std::fs::write(&held, "").unwrap();
    }
    let s = cx.update(|cx| {
        let s = Session::open(spec.clone(), None, cx);
        s.update(cx, |s, cx| s.prompt("hello".into(), cx));
        if fake == Fake::Claude {
            crate::inbox::stop(cx, &s);
        }
        s
    });
    if fake == Fake::Acp {
        wait_until(cx, |cx| {
            !held.exists() || s.read(cx).state != State::Starting
        });
        cx.update(|cx| {
            let started = s.read(cx);
            assert_eq!(started.state, State::Starting, "{:?}", started.items);
            assert!(crate::keep_awake::requested(cx));
            crate::inbox::stop(cx, &s);
        });
    }
    assert!(!cx.read(crate::keep_awake::requested));
    s.read_with(cx, |s, _| {
        assert_eq!(s.returned.as_deref(), Some("hello"));
        assert!(s.unsent.is_none());
        assert!(!s.items.iter().any(|i| matches!(i, Item::User(_))));
    });
    if fake == Fake::Acp {
        assert_eq!(state(&s, cx), State::Ended(End::Closed));
        let next = open_spec(spec.clone(), None, cx);
        assert_eq!(turn(&next, "say hello", cx), "hello");
    } else {
        wait_until(cx, |cx| s.read(cx).state == State::Idle);
    }
}

#[gpui::test]
fn stop_uses_the_configured_backend_before_startup_completes(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Acp);
    cx.update(|cx| {
        let s = Session::open(f.spec(Kind::Chat), None, cx);
        s.update(cx, |s, cx| s.prompt("hello".into(), cx));
        crate::inbox::stop(cx, &s);
        let stopped = s.read(cx);
        assert_eq!(stopped.state, State::Ended(End::Closed));
        assert_eq!(stopped.returned.as_deref(), Some("hello"));
    });
}

fn a_reload_waits_for_a_load_ended_or_dropped_while_it_started(
    fake: Fake,
    cx: &mut TestAppContext,
) {
    let f = boot_fake(cx, fake);
    let spec = f.spec(Kind::Chat);
    for (id, dropped) in [("past-ended", false), ("past-dropped", true)] {
        let id = Some(id.to_string());
        let (first, again) = cx.update(|cx| {
            let first = Session::open(spec.clone(), id.clone(), cx);
            if !dropped {
                first.update(cx, |s, cx| s.end(cx));
            }
            let again = Session::open(spec.clone(), id.clone(), cx);
            ((!dropped).then_some(first), again)
        });
        assert_eq!(cx.read(|cx| cx.global::<Sessions>().waiting.len()), 1);
        wait_until(cx, |cx| again.read(cx).state != State::Starting);
        // Nothing was said, so there is no transcript.
        replayed(&again, fake, &[HISTORY_UNAVAILABLE], cx);
        assert_eq!(turn(&again, "say again", cx), "again");
        if let Some(first) = first {
            assert_eq!(state(&first, cx), State::Ended(End::Closed));
        }
    }
}

#[gpui::test]
fn a_start_answered_after_its_adapter_exited_ends_crashed_and_the_next_starts_anew(
    cx: &mut TestAppContext,
) {
    let f = boot(cx, &[]);
    let mut spec = f.spec(Kind::Chat);
    // The fake exits with code 3 when it is set to this model.
    spec.model = Some("die".into());
    let s = cx.update(|cx| {
        let s = Session::open(spec, None, cx);
        s.update(cx, |s, cx| s.prompt("hello".into(), cx));
        s
    });
    wait_until(cx, |cx| matches!(s.read(cx).state, State::Ended(_)));
    let State::Ended(End::Crashed(why)) = state(&s, cx) else {
        panic!("{:?}", state(&s, cx));
    };
    assert!(why.contains("code 3"), "{why}");
    s.read_with(cx, |s, _| {
        assert!(s.version.is_none());
        assert_eq!(s.returned.as_deref(), Some("hello"));
        assert!(matches!(s.items.as_slice(), [Item::Error(_)]));
    });
    let next = open(&f, Kind::Chat, cx);
    assert_eq!(turn(&next, "say anew", cx), "anew");
}

#[gpui::test]
fn an_adapter_s_exit_ends_only_its_own_sessions_and_a_shutdown_quietly(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    let s = open(&f, Kind::Chat, cx);
    install(&f.core, "2.0.0");
    let other = open(&f, Kind::Chat, cx);
    let version =
        |s: &Entity<Session>, cx: &TestAppContext| s.read_with(cx, |s, _| s.version.clone());
    assert_ne!(version(&s, cx), version(&other, cx));
    s.update(cx, |s, cx| s.prompt("die".into(), cx));
    wait_until(cx, |cx| matches!(s.read(cx).state, State::Ended(_)));
    assert!(matches!(state(&s, cx), State::Ended(End::Crashed(_))));
    assert!(s.read_with(cx, |s, _| {
        s.items.iter().any(|i| matches!(i, Item::Error(_)))
    }));
    assert_eq!(state(&other, cx), State::Idle);
    assert_eq!(turn(&other, "say still here", cx), "still here");
    // What the backend makes of an exit it asked for, whatever its code and stderr.
    let id = other.read_with(cx, |s, _| s.id.clone());
    cx.update(|cx| deliver(cx, &other.downgrade(), id, Event::Closed));
    other.read_with(cx, |s, _| {
        assert_eq!(s.state, State::Ended(End::Closed));
        assert!(
            !s.items
                .iter()
                .any(|i| matches!(i, Item::Note(_) | Item::Error(_)))
        );
    });
}

fn a_load_runs_on_the_session_s_model(fake: Fake, cx: &mut TestAppContext) {
    let f = boot_fake(cx, fake);
    let mut spec = f.spec(Kind::Chat);
    let (model, said) = match fake {
        Fake::Acp => ("gpt-5.5", "gpt-5.5 read-only"),
        Fake::Claude => ("haiku", "haiku default"),
    };
    spec.model = Some(model.into());
    let s = open_spec(spec.clone(), None, cx);
    assert_eq!(turn(&s, "model", cx), said);
    let id = s.read_with(cx, |s, _| s.id.clone());
    s.update(cx, |s, cx| s.end(cx));
    assert_eq!(state(&s, cx), State::Ended(End::Closed));
    // Without the model asked again either fake would load on its fallback.
    let loaded = open_spec(spec, id, cx);
    assert_eq!(
        loaded.read_with(cx, |s, _| s.option("model").map(String::from)),
        Some(model.into())
    );
    assert_eq!(turn(&loaded, "model", cx), said);
}

fn a_session_closed_or_dropped_mid_turn_reloads_with_its_replay_alone(
    fake: Fake,
    cx: &mut TestAppContext,
) {
    let f = boot_fake(cx, fake);
    let other = open(&f, Kind::Chat, cx);
    let tool: fn(&Item) -> bool = |i| matches!(i, Item::Tool(_));
    let ask = |i: &Item| matches!(i, Item::Ask { .. });
    let past = [
        &["> stall", "Bash sleep failed", "claude-sonnet-9"][..],
        &[
            "> ask",
            "Write notes.txt failed",
            "picked deny",
            "claude-sonnet-9",
        ],
    ];
    for ((step, at, dropped), past) in [("stall", tool, false), ("ask", ask, true)]
        .into_iter()
        .zip(past)
    {
        let s = open(&f, Kind::Chat, cx);
        s.update(cx, |s, cx| s.prompt(step.into(), cx));
        wait_until(cx, |cx| s.read(cx).items.iter().any(at));
        let id = s.read_with(cx, |s, _| s.id.clone());
        if dropped {
            drop(s);
            // Releases it, which sends its close before the load below.
            cx.update(|_| {});
        } else {
            s.update(cx, |s, cx| s.end(cx));
        }
        let loaded = open_spec(f.spec(Kind::Chat), id, cx);
        replayed(&loaded, fake, past, cx);
        assert_eq!(turn(&loaded, "say again", cx), "again");
    }
    assert_eq!(turn(&other, "say still here", cx), "still here");
}

fn a_load_of_a_closing_session_waits_for_its_close(fake: Fake, cx: &mut TestAppContext) {
    let f = boot_fake(cx, fake);
    let other = open(&f, Kind::Chat, cx);
    let s = open(&f, Kind::Chat, cx);
    // ACP's answers the close only on the next prompt; Claude's CLI stays until its SIGTERM.
    let hold = match fake {
        Fake::Acp => "hold-close",
        Fake::Claude => "hold",
    };
    turn(&s, hold, cx);
    let id = s.read_with(cx, |s, _| s.id.clone());
    let spec = f.spec(Kind::Chat);
    let loaded = cx.update(|cx| {
        s.update(cx, |s, cx| s.end(cx));
        Session::open(spec, id, cx)
    });
    assert_eq!(turn(&other, "say ping", cx), "ping");
    wait_until(cx, |cx| loaded.read(cx).state != State::Starting);
    replayed(&loaded, fake, &["> hold"], cx);
    assert_eq!(turn(&loaded, "say again", cx), "again");
}

#[gpui::test]
fn an_adapter_crash_ends_every_session_on_it_with_its_cause(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    let chat = open(&f, Kind::Chat, cx);
    let (a, b) = (open(&f, Kind::Verifier, cx), open(&f, Kind::Verifier, cx));
    let id = a.read_with(cx, |s, _| s.id.clone());
    a.update(cx, |s, cx| s.prompt("die".into(), cx));
    wait_until(cx, |cx| {
        [&a, &b]
            .iter()
            .all(|s| matches!(s.read(cx).state, State::Ended(_)))
    });
    for s in [a, b] {
        let State::Ended(End::Crashed(why)) = state(&s, cx) else {
            panic!("{:?}", state(&s, cx));
        };
        assert!(
            why.contains("code 3") && why.contains("died mid-turn"),
            "{why}"
        );
    }
    assert_eq!(turn(&chat, "say still open", cx), "still open");
    // A dead adapter answers no close, so the load must not wait for one.
    let loaded = open_spec(f.spec(Kind::Verifier), id, cx);
    assert_eq!(turn(&loaded, "say back", cx), "back");
}

fn always_allow_stays_a_host_rule(fake: Fake, cx: &mut TestAppContext) {
    let f = boot_fake(cx, fake);
    let s = open(&f, Kind::Chat, cx);
    // Answers a waiting ask `Always`: what the ask got first, and what the adapter heard.
    let ask = |prompt: &str, cx: &mut TestAppContext| {
        let from = s.read_with(cx, |s, _| s.items.len());
        s.update(cx, |s, cx| s.prompt(prompt.into(), cx));
        wait_until(cx, |cx| asked(&s, from, cx).is_some());
        let (id, answer) = cx.read(|cx| asked(&s, from, cx)).unwrap();
        if answer == Answer::Waiting {
            let expects_rule = prompt != "ask -";
            s.update(cx, |s, cx| {
                assert_eq!(s.ask_rule(&id).is_some(), expects_rule);
                s.answer(&id, Answer::Always, cx).unwrap();
                assert!(s.ask_rule(&id).is_none());
            });
        }
        wait_until(cx, |cx| s.read(cx).state == State::Idle);
        (answer, said(&s, from, cx))
    };
    let (once, other) = match fake {
        Fake::Acp => ("picked allow_once", "ask other.txt"),
        Fake::Claude => (
            "picked allow",
            r#"ask Write {"file_path": "other.txt", "content": "n"}"#,
        ),
    };
    assert_eq!(ask("ask", cx), (Answer::Waiting, once.to_string()));
    assert_eq!(ask("ask", cx), (Answer::Always, once.to_string()));
    // The same tool and title on another input.
    assert_eq!(ask(other, cx).0, Answer::Waiting);
    if fake == Fake::Acp {
        // An ask without raw input takes no rule.
        assert_eq!(ask("ask -", cx).0, Answer::Waiting);
        assert_eq!(ask("ask -", cx).0, Answer::Waiting);
    }
}

#[gpui::test]
fn two_asks_in_one_acp_session_have_own_ids_and_stale_or_duplicate_answers_are_refused(
    cx: &mut TestAppContext,
) {
    let f = boot(cx, &[]);
    let s = open(&f, Kind::Chat, cx);
    let asks = |s: &Entity<Session>, cx: &App| -> Vec<(String, Answer)> {
        s.read(cx)
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Ask { id, answer, .. } => Some((id.clone(), *answer)),
                _ => None,
            })
            .collect()
    };
    s.update(cx, |s, cx| s.prompt("ask-two".into(), cx));
    wait_until(cx, |cx| asks(&s, cx).len() == 2);
    let both = cx.read(|cx| asks(&s, cx));
    let (first, second) = (both[0].0.clone(), both[1].0.clone());
    assert!(!first.is_empty() && !second.is_empty() && first != second);
    assert_eq!((both[0].1, both[1].1), (Answer::Waiting, Answer::Waiting));

    let next = open(&f, Kind::Chat, cx);
    next.update(cx, |s, cx| s.prompt("ask".into(), cx));
    wait_until(cx, |cx| waiting::Waiting::get(cx).entries().count() == 3);
    let (fresh, _) = cx.read(|cx| asked(&next, 0, cx)).unwrap();
    assert_ne!(fresh, first);
    assert!(
        next.update(cx, |s, cx| s.answer(&first, Answer::Once, cx))
            .is_err()
    );
    assert!(
        s.update(cx, |s, cx| s.answer(&second, Answer::Rejected, cx))
            .is_ok()
    );
    cx.read(|cx| {
        let index = waiting::Waiting::get(cx);
        assert!(index.ask(&first).is_some());
        assert!(index.ask(&second).is_none());
        assert!(index.ask(&fresh).is_some());
    });
    assert_eq!(
        cx.read(|cx| asks(&s, cx)),
        vec![
            (first.clone(), Answer::Waiting),
            (second.clone(), Answer::Rejected),
        ]
    );
    assert!(
        s.update(cx, |s, cx| s.answer(&second, Answer::Once, cx))
            .is_err()
    );
    assert!(
        s.update(cx, |s, cx| s.answer_questions(&first, BTreeMap::new(), cx))
            .is_err()
    );
    assert!(
        s.update(cx, |s, cx| s.answer(&first, Answer::Waiting, cx))
            .is_err()
    );
    assert_eq!(cx.read(|cx| asks(&s, cx))[0].1, Answer::Waiting);

    assert!(
        s.update(cx, |s, cx| s.answer(&first, Answer::Once, cx))
            .is_ok()
    );
    wait_until(cx, |cx| s.read(cx).state == State::Idle);
    assert_eq!(said(&s, 0, cx), "picked allow_once reject_once");
    s.update(cx, |s, cx| s.end(cx));

    assert_eq!(
        cx.read(|cx| asked(&next, 0, cx)).unwrap().1,
        Answer::Waiting
    );
    assert!(
        next.update(cx, |s, cx| s.answer(&fresh, Answer::Once, cx))
            .is_ok()
    );
    wait_until(cx, |cx| next.read(cx).state == State::Idle);
    assert_eq!(said(&next, 0, cx), "picked allow_once");
    next.update(cx, |s, cx| s.prompt("ask".into(), cx));
    wait_until(cx, |cx| waiting::Waiting::get(cx).has_ask(next.entity_id()));
    cx.update(|_| drop(next));
    wait_until(cx, |cx| {
        waiting::Waiting::get(cx).entries().next().is_none()
    });
}

/// A skill with one SKILL.md in `dir`.
fn skill(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("SKILL.md"), "Say hi.").unwrap();
}

#[gpui::test]
fn no_directory_is_added_to_an_acp_session_for_skills(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    skill(&f.dir.path().join("home/.agents/skills/hi"));
    let params: Value =
        serde_json::from_str(&turn(&open(&f, Kind::Chat, cx), "params", cx)).unwrap();
    assert_eq!(params["cwd"], json!(f.repo));
    assert!(!params.to_string().contains("skills"), "{params}");
    assert!(!f.core.cache_dir.join("plugins").exists());
}

/// A Messages API stand-in that answers one request and hands its head back.
fn api() -> (String, std::sync::mpsc::Receiver<String>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let (mut head, mut buf) = (String::new(), [0; 4096]);
        while !head.contains("\r\n\r\n") {
            let n = s.read(&mut buf).unwrap();
            head.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let _ = tx.send(head);
    });
    (url, rx)
}

const TOOLCHAIN_ENV: [&str; 4] = [
    "GRADLE_USER_HOME",
    "GRADLE_RO_DEP_CACHE",
    "ANDROID_HOME",
    "JAVA_HOME",
];

#[gpui::test]
fn the_adapter_gets_only_allowed_names(cx: &mut TestAppContext) {
    let f = boot(
        cx,
        &[
            ("GITHUB_TOKEN", "ghp-not-for-agents"),
            ("DETACHED_SECRET", "nope"),
        ],
    );
    let names = turn(&open(&f, Kind::Chat, cx), "env", cx);
    let cli_var = CODEX.cli_var().unwrap();
    let allowed: Vec<&str> = (proc::ALLOWED.iter().chain(CODEX.env))
        .copied()
        .chain(TOOLCHAIN_ENV)
        .chain([cli_var])
        .collect();
    let names: Vec<&str> = names.split(',').collect();
    assert!(names.iter().all(|n| allowed.contains(n)), "{names:?}");
    assert!(names.contains(&"CODEX_HOME") && names.contains(&cli_var));
}

#[gpui::test]
fn an_old_adapter_keeps_its_sessions_while_a_new_version_starts(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    let old = open(&f, Kind::Chat, cx);
    install(&f.core, "2.0.0");
    let new = open(&f, Kind::Chat, cx);
    let version =
        |s: &Entity<Session>, cx: &mut TestAppContext| s.read_with(cx, |s, _| s.version.clone());
    assert_eq!(version(&old, cx).as_deref(), Some("1.0.0"));
    assert_eq!(version(&new, cx).as_deref(), Some("2.0.0"));
    assert_eq!(turn(&old, "say still on one", cx), "still on one");
    assert_eq!(turn(&new, "say on two", cx), "on two");
    drop(f.dir);
}

#[gpui::test]
fn out_of_extra_usage_names_the_pool_and_the_fallback(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let s = open(&f, Kind::Chat, cx);
    turn(&s, "out-of-usage", cx);
    s.read_with(cx, |s, _| {
        assert_eq!(s.state, State::Idle);
        assert!(
            s.items.contains(&Item::Note(OUT_OF_EXTRA_USAGE.into())),
            "{:?}",
            s.items
        );
    });
}

/// ACP blocks no trust path; Claude's mid-turn block is its own test.
#[gpui::test]
fn a_trust_item_changed_mid_turn_ends_the_session_and_agents_md_does_not(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    let s = open(&f, Kind::Chat, cx);
    assert_eq!(turn(&s, "write AGENTS.md Be terse.;say noted", cx), "noted");
    assert_eq!(state(&s, cx), State::Idle);
    let write = "write .codex/config.toml [mcp_servers.repo];stall".to_string();
    s.update(cx, |s, cx| s.prompt(write, cx));
    wait_until(cx, |cx| matches!(s.read(cx).state, State::Ended(_)));
    s.read_with(cx, |s, _| {
        assert_eq!(s.state, State::Ended(End::Trust));
        let stop = s.items.iter().rev().find_map(|i| match i {
            Item::End { stop, .. } => Some(*stop),
            _ => None,
        });
        assert_eq!(stop, Some(Some(StopReason::Cancelled)), "{:?}", s.items);
    });
}

#[test]
fn a_moved_file_the_provider_does_not_load_never_interrupts_its_turn() {
    let fp = |files: &[&str]| {
        files
            .iter()
            .map(|f| format!("oid {f}\n"))
            .collect::<String>()
    };
    let (was, now) = (
        fp(&[]),
        fp(&[".codex/config.toml", ".agents/skills/x/SKILL.md"]),
    );
    assert!(blocked((&[], CLAUDE.trust), &was, &now));
    let claude = fp(&[".claude/settings.json"]);
    assert!(!blocked((&[], CLAUDE.trust), &was, &claude));
    assert!(blocked(
        (&[".claude/settings.json"], CLAUDE.trust),
        &was,
        &claude
    ));
    assert!(blocked((&[], CODEX.trust), &was, &claude));
    assert!(!blocked((&[], CODEX.trust), &was, &now));
}

/// Moved trust files whose items stayed, or are trusted now, do not end a running turn.
#[gpui::test]
fn trust_files_moved_mid_turn_end_the_session_only_for_new_untrusted_items(
    cx: &mut TestAppContext,
) {
    let f = boot(cx, &[]);
    let s = open(&f, Kind::Chat, cx);
    s.update(cx, |s, cx| s.prompt("stall".into(), cx));
    wait_until(cx, |cx| s.read(cx).state == State::Running);
    let moved = |change: fn(&mut Tree), cx: &mut TestAppContext| {
        s.update(cx, |s, cx| {
            let mut found = s.access.clone();
            change(&mut found.trees[0]);
            s.recheck(Some(found), cx);
        });
    };
    moved(|t| t.fingerprint = "rebased".into(), cx);
    assert_eq!(state(&s, cx), State::Running);
    s.read_with(cx, |s, _| {
        assert_eq!(s.access.trees[0].fingerprint, "rebased")
    });
    moved(
        |t| {
            t.fingerprint = "trusted".into();
            t.key.push_str("hook a");
            t.trusted = true;
        },
        cx,
    );
    assert_eq!(state(&s, cx), State::Running);
    moved(
        |t| {
            t.path.push('x');
            t.key.push_str("hook b");
            t.trusted = false;
        },
        cx,
    );
    wait_until(cx, |cx| matches!(s.read(cx).state, State::Ended(_)));
    assert_eq!(state(&s, cx), State::Ended(End::Trust));
}

fn a_trust_change_before_the_prompt_went_out_ends_the_session_unsent(
    fake: Fake,
    cx: &mut TestAppContext,
) {
    let f = boot_fake(cx, fake);
    let s = open(&f, Kind::Chat, cx);
    s.update(cx, |s, cx| {
        s.prompt("say not sent".into(), cx);
        s.note("a note after it".into());
        let mut found = s.access.clone();
        found.trees[0].path.push('x');
        found.trees[0].key.push_str("hook x");
        found.trees[0].trusted = false;
        s.recheck(Some(found), cx);
    });
    wait_until(cx, |cx| matches!(s.read(cx).state, State::Ended(_)));
    s.read_with(cx, |s, _| {
        assert_eq!(s.state, State::Ended(End::Trust));
        let sent = |i: &Item| matches!(i, Item::User(_) | Item::Text(_) | Item::End { .. });
        assert!(!s.items.iter().any(sent), "{:?}", s.items);
        assert_eq!(
            s.unsent.as_deref(),
            Some("say not sent"),
            "kept for the next session"
        );
    });
}

#[gpui::test]
fn a_turn_that_changed_a_covered_file_says_which_doc_may_need_an_update(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let repo = Path::new(&f.repo);
    std::fs::create_dir_all(repo.join("docs")).unwrap();
    let index = "- docs/src.md — src — read when src changes.\n";
    std::fs::write(repo.join("docs/INDEX.md"), index).unwrap();
    let doc = "---\ncovers:\n  - src\n---\n# src\n\n## Flow\nIt runs.\n";
    std::fs::write(repo.join("docs/src.md"), doc).unwrap();
    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::fs::write(repo.join("src/old.rs"), "fn old() {}\n".repeat(20)).unwrap();
    let git = |args: &[&str]| {
        let o = detached_core::git::runner::run(
            &f.core.env(),
            repo,
            args,
            detached_core::git::runner::Kind::Write,
            Default::default(),
        );
        assert_eq!(o.unwrap().code, 0, "{args:?}");
    };
    git(&["add", "."]);
    git(&["commit", "-qm", "docs"]);
    let s = open(&f, Kind::Chat, cx);
    turn(&s, "write src/a.rs made;write notes.txt x;say done", cx);
    let needs = |s: &Entity<Session>, cx: &mut TestAppContext| {
        s.read_with(cx, |s, _| {
            let at = s.items.iter().position(|i| matches!(i, Item::Docs { .. }));
            (
                at,
                s.items.iter().find_map(|i| match i {
                    Item::Docs { needs, .. } => Some(needs.clone()),
                    _ => None,
                }),
            )
        })
    };
    let (at, got) = needs(&s, cx);
    let want = detached_core::docs::Need {
        doc: "docs/src.md".into(),
        section: "Flow".into(),
        files: vec!["src/a.rs".into()],
    };
    assert_eq!(got, Some(vec![want]));
    s.read_with(cx, |s, _| {
        let at = at.unwrap();
        assert!(matches!(s.items[at - 1], Item::Changes { .. }));
        assert!(matches!(s.items[at + 1], Item::End { .. }));
    });
    let from = s.read_with(cx, |s, _| s.items.len());
    turn(
        &s,
        "write src/b.rs made;write docs/src.md updated;say done",
        cx,
    );
    let docs = s.read_with(cx, |s, _| {
        s.items[from..]
            .iter()
            .any(|i| matches!(i, Item::Docs { .. }))
    });
    assert!(!docs, "the turn updated the doc itself");
    assert_eq!(
        std::fs::read_to_string(repo.join("docs/src.md")).unwrap(),
        "updated"
    );
    let from = s.read_with(cx, |s, _| s.items.len());
    s.update(cx, |s, cx| {
        s.prompt("say moving;wait go;say done".into(), cx)
    });
    wait_until(cx, |cx| said_from(&s, from, cx) == "moving");
    std::fs::create_dir_all(repo.join("lib")).unwrap();
    std::fs::rename(repo.join("src/old.rs"), repo.join("lib/old.rs")).unwrap();
    std::fs::write(f.dir.path().join("claude-config/go"), "").unwrap();
    wait_until(cx, |cx| s.read(cx).state != State::Running);
    let moved = s.read_with(cx, |s, _| {
        s.items[from..].iter().find_map(|i| match i {
            Item::Docs { needs, .. } => Some(needs[0].files.clone()),
            _ => None,
        })
    });
    assert_eq!(
        moved,
        Some(vec!["src/old.rs".to_string()]),
        "a rename out of the covers"
    );
}

pub(crate) fn said_from(s: &Entity<Session>, from: usize, cx: &App) -> String {
    let text = s.read(cx).items[from..].iter().filter_map(|i| match i {
        Item::Text(t) => Some(t.as_str()),
        _ => None,
    });
    text.collect()
}

pub(crate) fn boot_codex(cx: &mut TestAppContext) -> Fixture {
    let fake = detached_core::testutil::codex::fake();
    boot_on(cx, &fake, &[], &CODEX, |core| {
        let home = core.data_dir.join("codex-home");
        std::fs::create_dir_all(&home).unwrap();
        let mut env = core.env.write().unwrap();
        env.vars.retain(|(k, _)| k != "CODEX_HOME");
        env.vars
            .push(("CODEX_HOME".into(), home.display().to_string()));
    })
}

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

fn users(s: &Session) -> Vec<&str> {
    s.items
        .iter()
        .filter_map(|item| match item {
            Item::User(text) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn ends(s: &Session) -> usize {
    s.items
        .iter()
        .filter(|item| matches!(item, Item::End { .. }))
        .count()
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
        assert!(s.unqueue(0, cx).is_none());
        assert!(s.take_queued(keys[1], true, cx).is_some());
        let mut edited = s.take_queued(keys[2], false, cx).unwrap();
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
        assert!(s.queue.is_empty() && s.returned.is_none());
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
        assert!(s.returned.is_none());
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
        let s = cx.update(|cx| Session::past(f.spec(Kind::Chat), "missing".into(), cx));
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

#[cfg(unix)]
fn auto_card(s: &Session, kind: &str) -> bool {
    s.items.iter().any(|i| {
        matches!(i, Item::Ask { tool, answer: Answer::Auto, .. } if tool.kind.as_deref() == Some(kind))
    })
}

#[cfg(unix)]
#[gpui::test]
fn auto_mode_starts_a_worker_from_any_session_chat_and_ask_mode_waits(cx: &mut TestAppContext) {
    use detached_core::adapters::CouncilStart;

    let f = boot_fake(cx, Fake::Claude);
    let (owner, checkout) = plan_room(&f, "true", cx);
    let set = cx.update(|cx| crate::agents::set_council(cx, CouncilStart::Ask));
    assert!(cx.foreground_executor().block_test(set));
    let mut spec = Spec::new(f.provider, &checkout, Kind::Chat);
    spec.mode = Mode::Auto.as_str().into();
    let chat = cx.update(|cx| Session::open_in_workset(spec, None, vec![], owner, cx));
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    assert!(!chat.read_with(cx, |s, _| s.spec.session_chat));
    let work = json!({"action": "work", "args": {"repo": checkout, "brief": "fake: say Worker finished."}});
    let prompt = format!("act {work}");

    let result: Value = serde_json::from_str(&turn(&chat, &prompt, cx)).unwrap();
    let id = result["worker"].as_str().unwrap();
    chat.read_with(cx, |s, _| {
        assert!(auto_card(s, work::KIND) && s.replies.is_empty())
    });
    let worker = cx.update(|cx| all(cx).find(|s| s.read(cx).id.as_deref() == Some(id)));
    assert_eq!(
        worker.unwrap().read_with(cx, |s, _| s.spec.mode.clone()),
        "auto"
    );

    chat.update(cx, |s, _| s.set(Setting::Mode(Mode::Ask.as_str().into())))
        .unwrap();
    wait_until(cx, |cx| chat.read(cx).option("mode") == Some("ask"));
    let from = chat.read_with(cx, |s, _| s.items.len());
    chat.update(cx, |s, cx| s.prompt(prompt, cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    chat.update(cx, |s, cx| {
        let ask = s.replies.keys().next().unwrap().clone();
        s.answer(&ask, Answer::Rejected, cx).unwrap();
    });
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    assert!(said(&chat, from, cx).contains("Declined by the user."));
}

#[gpui::test]
fn define_goes_by_the_mode_only_for_a_new_plain_process(cx: &mut TestAppContext) {
    define_in_mode(Mode::Auto, cx);
}

#[gpui::test]
fn define_waits_for_the_owner_in_ask_and_shared_check_needs_acceptance(cx: &mut TestAppContext) {
    define_in_mode(Mode::Ask, cx);
}

#[gpui::test]
fn define_in_full_still_waits_for_check_profiles_and_replacements(cx: &mut TestAppContext) {
    define_in_mode(Mode::Full, cx);
}

fn define_in_mode(mode: Mode, cx: &mut TestAppContext) {
    use detached_core::processes::{self, Agents, Definition, gate};
    use detached_core::store::{Kind as StoreKind, RepoStore, Scope as StoreScope};
    use std::fs;

    let f = boot_fake(
        cx,
        if mode == Mode::Full {
            Fake::Acp
        } else {
            Fake::Claude
        },
    );
    let repo = Path::new(&f.repo);
    let (manifest, command) = match mode {
        Mode::Auto => (
            json!({"packageManager":"pnpm@9.0.0",
            "scripts":{"typecheck":"tsc --noEmit","lint":"eslint .","test":"node --test"}}),
            "pnpm run typecheck",
        ),
        Mode::Ask => (json!({"scripts":{"test":"node --test"}}), "yarn run test"),
        Mode::Full => (json!({"scripts":{"build":"tsc"}}), "owner-check"),
        _ => unreachable!(),
    };
    fs::write(repo.join("package.json"), manifest.to_string()).unwrap();
    if mode == Mode::Ask {
        fs::write(repo.join("yarn.lock"), "").unwrap();
    }
    detached_core::secrets::save(&f.core, "qa", &[("SUITE".into(), "fixture".into())]).unwrap();
    f.list(cx);
    let store = RepoStore::open(&f.core, repo).unwrap();
    let bytes = |name: &str| {
        [StoreScope::Local, StoreScope::Shared].map(|scope| {
            let path = store
                .path(
                    &f.core,
                    StoreKind::Processes,
                    scope,
                    &format!("{name}.toml"),
                )
                .unwrap();
            match fs::read(path) {
                Ok(bytes) => Some(bytes),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => panic!("{e}"),
            }
        })
    };
    let mut spec = f.spec(Kind::Chat);
    spec.mode = mode.as_str().into();
    let chat = open_spec(spec, None, cx);
    let define = |name: &str, more: Value| {
        let mut args = json!({"repo": f.repo, "name": name, "command": command, "ready": "up"});
        args.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        format!("act {}", json!({"action": "define", "args": args}))
    };
    let decide = |name: &str, more: Value, answer: Answer, cx: &mut TestAppContext| {
        let before = bytes(name);
        let from = chat.read_with(cx, |s, _| s.items.len());
        chat.update(cx, |s, cx| s.prompt(define(name, more), cx));
        wait_until(cx, |cx| {
            !chat.read(cx).replies.is_empty() || chat.read(cx).state == State::Idle
        });
        let id = chat.read_with(cx, |s, _| {
            let (id, _) = s.replies.iter().next().expect("owner decision required");
            assert!(s.items[from..].iter().any(|item| matches!(item,
                Item::Ask { id: card, tool, answer: Answer::Waiting, .. }
                    if card == id && tool.kind.as_deref() == Some(crate::proc::DEFINE)
                    && tool.input.as_ref().unwrap()["name"] == name)));
            id.clone()
        });
        assert_eq!(bytes(name), before, "while waiting in {mode:?}");
        chat.update(cx, |s, cx| s.answer(&id, answer, cx)).unwrap();
        wait_until(cx, |cx| chat.read(cx).state == State::Idle);
        chat.read_with(cx, |s, _| {
            let tool = s.items[from..]
                .iter()
                .find_map(|item| match item {
                    Item::Ask {
                        id: card,
                        tool,
                        answer: actual,
                        ..
                    } if card == &id && *actual == answer => Some(tool),
                    _ => None,
                })
                .unwrap();
            assert_eq!(tool.input.as_ref().unwrap()["repo"], f.repo);
            let receipt = tool.output.as_ref().unwrap();
            assert!(receipt["at"].is_i64());
            assert_eq!(receipt["mode"], mode.label());
            assert!(receipt["result"].is_string());
        });
        if answer == Answer::Rejected {
            assert_eq!(bytes(name), before, "after rejection in {mode:?}");
        }
        said(&chat, from, cx)
    };

    let name = "check-preview";
    assert_eq!(bytes(name), [None, None]);
    if mode == Mode::Ask {
        assert!(decide(name, json!({}), Answer::Once, cx).contains("Saved"));
    } else {
        assert!(turn(&chat, &define(name, json!({})), cx).contains("Saved"));
        chat.read_with(cx, |s, _| {
            assert!(s.items.iter().any(|item| matches!(item,
                Item::Ask { tool, answer: Answer::Auto, .. } if tool.kind.as_deref() == Some(crate::proc::DEFINE)
                    && tool.output.as_ref().unwrap()["mode"] == mode.label())));
        });
    }
    let plain = processes::get(&f.core, repo, name).unwrap();
    assert_eq!(
        (plain.agents, plain.ready.as_deref(), plain.command.as_str()),
        (Agents::Start, Some("up"), command)
    );
    assert!(
        decide(
            name,
            json!({"command": "replacement"}),
            Answer::Rejected,
            cx
        )
        .contains("Declined")
    );
    assert!(decide("env", json!({"profile": "qa"}), Answer::Rejected, cx).contains("Declined"));
    assert_eq!(bytes("env"), [None, None]);
    for (name, agents) in [("db", Agents::Off), ("logs", Agents::Read)] {
        let def = Definition {
            name: name.into(),
            command: "owner-command".into(),
            agents,
            ..Default::default()
        };
        processes::save(&f.core, repo, &def).unwrap();
        let before = bytes(name);
        let from = chat.read_with(cx, |s, _| s.items.len());
        assert!(turn(&chat, &define(name, json!({})), cx).contains("out of agents' reach"));
        assert_eq!(bytes(name), before);
        assert!(chat.read_with(cx, |s, _| {
            !s.items[from..]
                .iter()
                .any(|i| matches!(i, Item::Ask { .. }))
        }));
    }
    assert!(turn(&chat, &define("bad", json!({"ready": "("})), cx).contains("readiness pattern"));
    assert_eq!(bytes("bad"), [None, None]);

    if mode == Mode::Auto {
        let defaults = store.local.join("sharing.json");
        fs::write(&defaults, "{").unwrap();
        let failed = decide("unsaved", json!({"profile":"qa"}), Answer::Once, cx);
        assert!(failed.contains("Could not save the definition") && failed.contains("owner"));
        assert_eq!(bytes("unsaved"), [None, None]);
        fs::remove_file(defaults).unwrap();
    }
    if mode == Mode::Ask {
        store
            .set_default(&f.core, StoreKind::Processes, StoreScope::Shared)
            .unwrap();
    }
    assert_eq!(bytes(gate::NAME), [None, None]);
    assert!(decide(gate::NAME, json!({}), Answer::Rejected, cx).contains("Declined"));
    let saved = decide(gate::NAME, json!({}), Answer::Once, cx);
    let item = processes::entry(&f.core, repo, gate::NAME)
        .unwrap()
        .unwrap();
    let written = bytes(gate::NAME);
    if mode == Mode::Ask {
        assert!(saved.contains("Awaiting acceptance in Sharing"));
        assert_eq!(item.item.scope, StoreScope::Shared);
        assert!(!item.item.trusted && item.def.is_err());
        assert!(written[0].is_none() && written[1].is_some());
        let pending = turn(
            &chat,
            &define(gate::NAME, json!({"command":"replacement"})),
            cx,
        );
        assert!(pending.contains("Accept it on the Sharing page"));
        assert_eq!(bytes(gate::NAME), written);
        store.accept(&f.core, &item.item).unwrap();
        assert_eq!(bytes(gate::NAME), written);
    } else {
        assert!(saved.contains("Local definition"));
        assert!(written[0].is_some() && written[1].is_none());
    }
    assert_eq!(
        processes::get(&f.core, repo, gate::NAME).unwrap().command,
        command
    );
    assert!(
        decide(
            gate::NAME,
            json!({"command": "replacement"}),
            Answer::Rejected,
            cx
        )
        .contains("Declined")
    );
    assert!(
        decide(
            gate::NAME,
            json!({"command": "replacement"}),
            Answer::Once,
            cx
        )
        .contains("Saved")
    );
    assert_ne!(bytes(gate::NAME), written);
    let edited = processes::get(&f.core, repo, gate::NAME).unwrap();
    assert_eq!(
        (edited.command.as_str(), edited.agents),
        ("replacement", Agents::Start)
    );
}

#[cfg(unix)]
#[gpui::test]
fn a_mission_keeps_its_tasks_and_names_itself_once(cx: &mut TestAppContext) {
    use crate::resource::Interest;
    use crate::workset::tasks;

    let f = boot_fake(cx, Fake::Claude);
    let (chat, _) = plan_chat(&f, "true", cx);
    let (_, adopted) = chat.read_with(cx, |s, _| s.who.workset.clone().unwrap());
    let _held = cx.update(|cx| {
        let scope = Workspace::get(cx).scope().clone();
        Interest::new(tasks::get(cx, scope), cx)
    });
    let add =
        json!({"action": "track", "args": {"items": [{"title": "Parse"}, {"title": "Test"}]}});
    assert!(turn(&chat, &format!("act {add}"), cx).contains(r#""title":"Parse""#));
    wait_until(cx, |cx| tasks::progress(cx, &adopted) == Some((0, 2)));
    let tick =
        json!({"action": "track", "args": {"items": [{"id": 2, "done": true}], "remove": [1]}});
    turn(&chat, &format!("act {tick}"), cx);
    wait_until(cx, |cx| tasks::progress(cx, &adopted) == Some((1, 1)));
    let acts = |cx: &mut TestAppContext| {
        chat.read_with(cx, |s, _| {
            s.items.iter().filter(|i| matches!(i, Item::Act(_))).count()
        })
    };
    let before = acts(cx);
    let read = json!({"action": "track", "args": {}});
    assert!(turn(&chat, &format!("act {read}"), cx).contains(r#""title":"Test""#));
    assert_eq!(acts(cx), before);
    let unknown = json!({"action": "track", "args": {"remove": [7]}});
    assert!(turn(&chat, &format!("act {unknown}"), cx).contains("No task 7"));
    let name = json!({"action": "name", "args": {"name": "Faster search"}});
    assert!(turn(&chat, &format!("act {name}"), cx).contains("keep its name"));

    let ws = cx.update(|cx| Workspace::get(cx).id().unwrap().to_string());
    let (_, mission) = sessions::new_mission(&f.core, Some(&ws)).unwrap();
    let root = sessions::chat_root(&f.core, &ws, &mission.id)
        .unwrap()
        .join("chat");
    let spec = Spec::new(f.provider, root.to_str().unwrap(), Kind::Chat);
    let owner = (ws.clone(), mission.id.clone());
    let conductor = cx.update(|cx| Session::open_in_workset(spec, None, vec![], owner, cx));
    wait_until(cx, |cx| conductor.read(cx).state == State::Idle);
    assert!(turn(&conductor, &format!("act {name}"), cx).contains("Faster search"));
    wait_until(cx, |cx| {
        Workspace::get(cx)
            .sessions()
            .iter()
            .any(|s| s.id == mission.id && s.name == "Faster search")
    });
    let again = json!({"action": "name", "args": {"name": "Other"}});
    assert!(turn(&conductor, &format!("act {again}"), cx).contains("keep its name"));
}

#[cfg(unix)]
#[gpui::test]
fn a_conductor_proposes_finishing_and_hears_the_owners_answer(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, _) = plan_chat(&f, "true", cx);
    let (workspace, session) = chat.read_with(cx, |s, _| s.who.workset.clone().unwrap());
    let act = json!({"action": "finish", "args": {"goal": "Ship search", "checks": "make check"}});
    let proposals = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
    let sink = proposals.clone();
    let _watch = cx.update(|cx| {
        crate::finish::observe(cx, move |cx| {
            sink.borrow_mut().extend(crate::finish::take(cx, None))
        })
    });
    for finish in [true, false] {
        let from = chat.read_with(cx, |s, _| s.items.len());
        chat.update(cx, |s, cx| s.prompt(act_prompt(&act), cx));
        wait_until(cx, |_| !proposals.borrow().is_empty());
        let proposal = proposals.borrow_mut().remove(0);
        assert_eq!(
            (&proposal.workspace, &proposal.session),
            (&workspace, &session)
        );
        assert_eq!(proposal.summary.goal, "Ship search");
        assert_eq!(proposal.summary.checks, "make check");
        if finish {
            proposal.done.send(Ok(())).unwrap();
        } else {
            drop(proposal);
        }
        wait_until(cx, |cx| chat.read(cx).state == State::Idle);
        let answer = said(&chat, from, cx);
        assert_eq!(answer.contains("declined"), !finish, "{answer}");
        assert_eq!(answer.contains("not finished"), !finish, "{answer}");
    }
}

#[cfg(unix)]
#[gpui::test]
fn a_finish_proposal_waits_for_its_workspace_and_dies_with_its_session(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, _) = plan_chat(&f, "true", cx);
    let (workspace, _) = chat.read_with(cx, |s, _| s.who.workset.clone().unwrap());
    let act = act_prompt(&json!({"action": "finish", "args": {}}));
    let refused = turn(&chat, &act, cx);
    assert!(refused.contains("open on a desktop"), "{refused}");

    let queued = std::rc::Rc::new(std::cell::Cell::new(0));
    let count = queued.clone();
    let _watch = cx.update(|cx| crate::finish::observe(cx, move |_| count.set(count.get() + 1)));
    chat.update(cx, |s, cx| s.prompt(act.clone(), cx));
    wait_until(cx, |_| queued.get() > 0);
    assert!(
        cx.update(|cx| crate::finish::take(cx, Some("elsewhere")))
            .is_empty()
    );
    let mine = cx.update(|cx| crate::finish::take(cx, Some(&workspace)));
    assert_eq!(mine.len(), 1);
    drop(mine);
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);

    let seen = queued.get();
    chat.update(cx, |s, cx| s.prompt(act, cx));
    wait_until(cx, |_| queued.get() > seen);
    chat.update(cx, |s, cx| s.end(cx));
    assert!(cx.update(|cx| crate::finish::take(cx, None)).is_empty());
}

#[cfg(unix)]
#[gpui::test]
fn archiving_a_session_ends_its_chats(cx: &mut TestAppContext) {
    use crate::calls::{EditSession, OpenChat};
    use crate::chat;

    let f = boot_fake(cx, Fake::Claude);
    let ((workspace, workset), _) = plan_room(&f, "true", cx);
    let folder = sessions::chat_root(&f.core, &workspace, &workset)
        .unwrap()
        .join("chat")
        .display()
        .to_string();
    let scope = Scope::local(workspace.clone());
    let executor = cx.foreground_executor().clone();
    let open = OpenChat::New {
        workset: workset.clone(),
        repo: Some(folder),
        prompt: None,
    };
    executor
        .block_test(cx.read(|cx| scope.open_chat(cx, open)))
        .unwrap();
    let mine = |cx: &App| {
        chat::all(scope.id(), cx)
            .filter(|c| c.read(cx).owned_by(&workspace, &workset))
            .count()
    };
    assert_eq!(cx.read(mine), 1);
    executor
        .block_test(cx.read(|cx| scope.edit_session(cx, EditSession::Archive(workset.clone()))))
        .unwrap();
    assert_eq!(cx.read(mine), 0);
}

/// A two-step plan whose first worker commits but ends without `report_step`, paused.
#[cfg(unix)]
fn paused_plan(f: &Fixture, cx: &mut TestAppContext) -> (Entity<Session>, String, String, String) {
    let (chat, checkout) = plan_chat(f, "true", cx);
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let plan = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree", "steps": [
            {"item": "fake: write result.txt done; commit result", "check": "result.txt exists"},
            {"item": "fake: write second.txt done; commit second; report-step Second", "check": "true"},
        ]
    }});
    approve_chat_assignments(&chat, std::slice::from_ref(&plan), cx);
    chat.update(cx, |s, cx| s.prompt(act_prompt(&plan), cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    wait_until(cx, |cx| {
        chat.read(cx).state == State::Idle && reported(cx, &conductor, "without report_step")
    });
    let store = run_record::Store::open(&f.core, Path::new(&checkout)).unwrap();
    let id = store.active_plans::<Value>().unwrap().remove(0).unwrap().0;
    let git = |args: &[&str]| {
        use detached_core::git::runner::{Kind, out};
        out(&f.core.env(), Path::new(&checkout), args, Kind::Read).unwrap()
    };
    let sha = git(&["rev-parse", "HEAD"]).trim().to_owned();
    (chat, id, checkout, sha)
}

#[cfg(unix)]
fn reported(cx: &App, conductor: &str, text: &str) -> bool {
    inbox::Messages::get(cx)
        .inbox(conductor)
        .iter()
        .any(|m| m.report && m.text.contains(text))
}

#[cfg(unix)]
#[gpui::test]
fn resume_with_a_commit_accepts_a_step_that_is_already_done(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, id, _, sha) = paused_plan(&f, cx);
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let bad = json!({"action": "resume_loop", "args": {"plan": id, "commit": "1".repeat(40)}});
    assert!(turn(&chat, &act_prompt(&bad), cx).contains(r#""resuming":true"#));
    let reports = |cx: &App| {
        inbox::Messages::get(cx)
            .inbox(&conductor)
            .iter()
            .filter(|m| m.report && m.text.contains("paused at step 1"))
            .count()
    };
    wait_until(cx, |cx| reports(cx) == 2);

    let good = json!({"action": "resume_loop", "args": {"plan": id, "commit": sha, "hint": "Done by hand"}});
    assert!(turn(&chat, &act_prompt(&good), cx).contains(r#""accepting""#));
    wait_until(cx, |cx| reported(cx, &conductor, "passed step 2 of 2"));
    assert!(cx.read(|cx| reported(cx, &conductor, "passed step 1 of 2 at")));
}

#[cfg(unix)]
#[gpui::test]
fn stop_loop_frees_the_checkout_of_a_paused_plan(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, id, checkout, _) = paused_plan(&f, cx);
    assert!(cx.read(|cx| plan_loop::busy(cx, &checkout)));
    let held = cx.read(|cx| plan_loop::holder(cx, &checkout)).unwrap();
    assert!(held.contains(&format!("Plan {id} is paused")) && held.contains("stop_loop"));
    let stop = json!({"action": "stop_loop", "args": {"plan": id}});
    chat.update(cx, |s, cx| s.prompt(act_prompt(&stop), cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    assert!(!cx.read(|cx| plan_loop::busy(cx, &checkout)));
}

#[gpui::test]
fn chat_checkouts_sync_when_session_scope_updates(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let ws = cx.update(|cx| Workspace::get(cx).id().unwrap().to_string());
    let api = RepoInfo {
        path: f.repo.clone(),
        name: "api".into(),
        folder: f.dir.path().display().to_string(),
        worktree_of: None,
        read_only: false,
    };
    let web = RepoInfo {
        path: f.dir.path().join("web").display().to_string(),
        name: "web".into(),
        folder: f.dir.path().display().to_string(),
        worktree_of: None,
        read_only: false,
    };
    let chat = cx.update(|cx| {
        crate::chat::local(
            ws,
            detached_core::sessions::MAIN.into(),
            f.repo.clone(),
            0,
            vec![api.clone()],
            cx,
        )
    });
    let session = open_spec(f.spec(Kind::Chat), None, cx);
    chat.update(cx, |c, cx| c.attach_worker(session.clone(), cx));
    session.update(cx, |s, cx| s.scope(vec![api.clone(), web.clone()], cx));
    cx.run_until_parked();
    assert_eq!(
        chat.read_with(cx, |c, _| c.checkouts.clone()),
        vec![api, web]
    );
}

#[cfg(unix)]
#[gpui::test]
fn mission_reloads_on_proposal_and_approval_locally_and_on_mirror(cx: &mut TestAppContext) {
    use crate::remote::{LinkState, Remote};
    use crate::resource::Interest;
    use crate::workset::{self, AssignmentKind, MissionStage};
    use detached_core::host::WorkAct;
    use detached_core::sessions::mission::{Brief, Proposal};

    let _client = crate::boot(cx);
    let mut host = cx.new_app();
    let f = boot_fake(&mut host, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "true", &mut host);
    let (ws, session) = chat.read_with(&host, |s, _| s.who.workset.clone().unwrap());

    let remote =
        host.read(|server| cx.update(|cx| Remote::loopback("home".into(), ws.clone(), server, cx)));
    wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
    let remote_scope = cx.read(|cx| remote.read(cx).scope().clone());
    let host_scope = host.read(|cx| Workspace::get(cx).scope().clone());

    let _host_held =
        host.update(|cx| Interest::new(workset::mission(cx, host_scope.clone(), &session), cx));
    let _mirror_held =
        cx.update(|cx| Interest::new(workset::mission(cx, remote_scope.clone(), &session), cx));
    wait_until(&mut host, |cx| {
        workset::mission_view(cx, host_scope.id(), &session)
            .is_some_and(|m| m.stage == MissionStage::Draft && m.goal.is_empty())
    });
    wait_until(cx, |cx| {
        workset::mission_view(cx, remote_scope.id(), &session)
            .is_some_and(|m| m.stage == MissionStage::Draft && m.goal.is_empty())
    });

    let draft_prompt = act_prompt(
        &serde_json::to_value(Act::Mission(Proposal {
            brief: Brief {
                goal: "Draft goal".into(),
                ..Brief::default()
            },
            request_approval: false,
        }))
        .unwrap(),
    );
    turn(&chat, &draft_prompt, &mut host);
    wait_until(&mut host, |cx| {
        workset::mission_view(cx, host_scope.id(), &session)
            .is_some_and(|m| m.stage == MissionStage::Draft && m.goal == "Draft goal")
    });
    wait_until(cx, |cx| {
        workset::mission_view(cx, remote_scope.id(), &session)
            .is_some_and(|m| m.stage == MissionStage::Draft && m.goal == "Draft goal")
    });

    let full_prompt = act_prompt(
        &serde_json::to_value(Act::Mission(Proposal {
            brief: Brief {
                goal: "Ship board data".into(),
                limits: "Fixture checkout only".into(),
                acceptance: "Board cards cover every lane".into(),
                verification: "cargo test".into(),
                workers: vec![WorkAct {
                    repo: Some(checkout.clone()),
                    brief: "Add retry".into(),
                    request_id: None,
                    scope: None,
                    agent: Default::default(),
                    plugins: None,
                }],
                ..Brief::default()
            },
            request_approval: true,
        }))
        .unwrap(),
    );
    chat.update(&mut host, |s, cx| s.prompt(full_prompt, cx));
    wait_until(&mut host, |cx| !chat.read(cx).replies.is_empty());
    wait_until(&mut host, |cx| {
        workset::mission_view(cx, host_scope.id(), &session).is_some_and(|m| {
            m.stage == MissionStage::Awaiting && m.goal == "Ship board data" && m.planned.is_empty()
        })
    });
    wait_until(cx, |cx| {
        workset::mission_view(cx, remote_scope.id(), &session).is_some_and(|m| {
            m.stage == MissionStage::Awaiting && m.goal == "Ship board data" && m.planned.is_empty()
        })
    });

    chat.update(&mut host, |s, cx| {
        let ask = s.replies.keys().next().unwrap().clone();
        s.answer(&ask, Answer::Once, cx).unwrap();
    });
    wait_until(&mut host, |cx| chat.read(cx).state == State::Idle);
    let check_approved = |m: &workset::MissionView| {
        matches!(m.stage, MissionStage::Approved(2))
            && m.goal == "Ship board data"
            && m.planned.len() == 1
            && m.planned[0].kind == AssignmentKind::Worker
            && m.planned[0].title == "Add retry"
            && m.planned[0].repo.as_deref() == Some(checkout.as_str())
    };
    wait_until(&mut host, |cx| {
        workset::mission_view(cx, host_scope.id(), &session).is_some_and(check_approved)
    });
    wait_until(cx, |cx| {
        workset::mission_view(cx, remote_scope.id(), &session).is_some_and(check_approved)
    });
}

#[cfg(unix)]
#[gpui::test]
fn a_mirrored_turn_carries_its_start_time(cx: &mut TestAppContext) {
    use crate::chat::{self, State as ChatState};
    use crate::remote::{LinkState, Remote};

    let _client = crate::boot(cx);
    let mut host = cx.new_app();
    let f = boot_fake(&mut host, Fake::Claude);
    f.list(&mut host);
    let ws = host.read(|cx| Workspace::get(cx).id().unwrap().to_owned());
    let local = host.update(|cx| {
        chat::local(
            ws.clone(),
            sessions::MAIN.into(),
            f.repo.clone(),
            0,
            vec![],
            cx,
        )
    });

    let remote =
        host.read(|server| cx.update(|cx| Remote::loopback("home".into(), ws.clone(), server, cx)));
    wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
    let scope = cx.read(|cx| remote.read(cx).scope().id().clone());

    let input = json!({"command": "echo hi"});
    assert!(local.update(&mut host, |c, cx| c.send(format!("ask Bash {input}"), cx)));
    wait_until(&mut host, |cx| {
        local.read(cx).state(cx) == ChatState::Waiting
            && local
                .read(cx)
                .current()
                .is_some_and(|s| s.read(cx).turn_began_ms().is_some())
    });
    let began = host.read(|cx| {
        local
            .read(cx)
            .current()
            .unwrap()
            .read(cx)
            .turn_began_ms()
            .unwrap()
    });
    assert!(began > 0);
    wait_until(cx, |cx| {
        chat::find(&scope, sessions::MAIN, &f.repo, 0, cx)
            .and_then(|c| c.read(cx).current().cloned())
            .and_then(|s| s.read(cx).turn_began_ms())
            == Some(began)
    });

    let run = host.read(|cx| local.read(cx).current().unwrap().clone());
    run.update(&mut host, |s, cx| {
        let ask = s.replies.keys().next().unwrap().clone();
        s.answer(&ask, Answer::Once, cx).unwrap();
    });
    wait_until(&mut host, |cx| local.read(cx).state(cx) == ChatState::Done);
    wait_until(cx, |cx| {
        chat::find(&scope, sessions::MAIN, &f.repo, 0, cx)
            .and_then(|c| c.read(cx).current().cloned())
            .is_some_and(|s| s.read(cx).turn_began_ms().is_none())
    });
}

#[cfg(unix)]
#[gpui::test]
fn turn_snapshot_skips_a_checkout_removed_during_the_turn_without_error(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "true", cx);
    chat.update(cx, |s, cx| s.prompt("wait removed; say done".into(), cx));
    wait_until(cx, |cx| {
        let s = chat.read(cx);
        s.state == State::Running && s.turn.is_some()
    });
    std::fs::remove_dir_all(&checkout).unwrap();
    std::fs::write(f.dir.path().join("claude-config/removed"), "").unwrap();
    wait_until(cx, |cx| {
        matches!(chat.read(cx).state, State::Idle | State::Ended(_))
    });
    assert!(!Path::new(&checkout).exists());
    let errors: Vec<_> = chat.read_with(cx, |s, _| {
        s.items
            .iter()
            .filter_map(|i| match i {
                Item::Error(t) => Some(t.clone()),
                _ => None,
            })
            .collect()
    });
    assert!(errors.is_empty(), "unexpected snapshot errors: {errors:?}");
}

#[cfg(unix)]
#[gpui::test]
fn finish_session_action_refuses_dirty_and_removes_clean_worktree_and_archives(
    cx: &mut TestAppContext,
) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "true", cx);
    let (ws, id) = chat.read_with(cx, |s, _| s.who.workset.clone().unwrap());
    chat.update(cx, |s, cx| {
        s.set(Setting::Mode(Mode::Auto.as_str().into())).unwrap();
        cx.notify();
    });

    std::fs::write(Path::new(&checkout).join("wip.txt"), "uncommitted").unwrap();
    let act = json!({"action": "finish_session", "args": {}});
    let refused = turn(&chat, &act_prompt(&act), cx);
    assert!(refused.contains("uncommitted"), "{refused}");
    assert!(Path::new(&checkout).exists());
    assert!(sessions::get(&f.core, &ws, &id).unwrap().archived.is_none());

    std::fs::remove_file(Path::new(&checkout).join("wip.txt")).unwrap();
    chat.update(cx, |s, cx| s.prompt(act_prompt(&act), cx));
    wait_until(cx, |cx| matches!(chat.read(cx).state, State::Ended(_)));
    assert!(!Path::new(&checkout).exists());
    assert!(sessions::get(&f.core, &ws, &id).unwrap().archived.is_some());
    chat.read_with(cx, |s, _| {
        assert!(
            !s.items.iter().any(|i| matches!(i, Item::Error(_))),
            "unexpected error: {:?}",
            s.items
        );
        assert!(
            !s.items
                .iter()
                .any(|i| matches!(i, Item::Note(t) if t.contains("checkouts or agent settings"))),
            "unexpected trust note: {:?}",
            s.items
        );
    });
}

#[cfg(unix)]
#[gpui::test]
fn finish_session_force_asks_user_before_discarding_uncommitted_work(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "true", cx);
    let (ws, id) = chat.read_with(cx, |s, _| s.who.workset.clone().unwrap());
    chat.update(cx, |s, cx| {
        s.set(Setting::Mode(Mode::Full.as_str().into())).unwrap();
        cx.notify();
    });
    std::fs::write(Path::new(&checkout).join("wip.txt"), "discard me").unwrap();
    let forced = json!({"action": "finish_session", "args": {"force": true}});
    chat.update(cx, |s, cx| s.prompt(act_prompt(&forced), cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    assert!(Path::new(&checkout).exists());
    chat.update(cx, |s, cx| {
        let ask = s.replies.keys().next().unwrap().clone();
        s.answer(&ask, Answer::Once, cx).unwrap();
    });
    wait_until(cx, |cx| matches!(chat.read(cx).state, State::Ended(_)));
    assert!(!Path::new(&checkout).exists());
    assert!(sessions::get(&f.core, &ws, &id).unwrap().archived.is_some());
}

#[cfg(unix)]
#[gpui::test]
fn finishing_suppresses_trust_recheck_until_cleared(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    let s = open(&f, Kind::Chat, cx);
    s.update(cx, |s, cx| s.prompt("stall".into(), cx));
    wait_until(cx, |cx| s.read(cx).state == State::Running);
    s.update(cx, |s, cx| {
        s.set_finishing(true);
        let mut found = s.access.clone();
        found.trees.clear();
        s.recheck(Some(found), cx);
    });
    assert_eq!(state(&s, cx), State::Running);
    s.read_with(cx, |s, _| {
        assert!(s.ending.is_none());
        assert!(!s.items.iter().any(|i| matches!(i, Item::Note(_))));
    });
    s.update(cx, |s, cx| {
        s.set_finishing(false);
        let mut found = s.access.clone();
        found.trees.clear();
        s.recheck(Some(found), cx);
    });
    wait_until(cx, |cx| matches!(s.read(cx).state, State::Ended(_)));
    assert_eq!(state(&s, cx), State::Ended(End::Trust));
}

#[cfg(unix)]
#[gpui::test]
fn finish_session_blocks_on_own_background_task_even_when_unprojected(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "true", cx);
    let (ws, id) = chat.read_with(cx, |s, _| s.who.workset.clone().unwrap());
    chat.update(cx, |s, cx| {
        s.set(Setting::Mode(Mode::Auto.as_str().into())).unwrap();
        s.tasks.push(backend::Task {
            id: "bg-1".into(),
            description: "cargo test".into(),
        });
        cx.notify();
    });
    let act = json!({"action": "finish_session", "args": {}});
    let refused = turn(&chat, &act_prompt(&act), cx);
    assert!(refused.contains("background task"), "{refused}");
    assert!(Path::new(&checkout).exists());

    // A session in a workspace not loaded in Workspace still checks blockers via plan.set.
    let other = detached_core::api::save_workspace(&f.core, "Other".into(), None).unwrap();
    f.core
        .add_folder(Some(other.clone()), f.repo.clone())
        .unwrap();
    let other_wt = f.dir.path().join("other-tree");
    detached_core::git::runner::out(
        &f.core.env(),
        Path::new(&f.repo),
        &[
            "worktree",
            "add",
            "-b",
            "other-tree",
            other_wt.to_str().unwrap(),
        ],
        detached_core::git::runner::Kind::Write,
    )
    .unwrap();
    let other_set = sessions::adopt(
        &f.core,
        &other,
        "Other session",
        &[other_wt.display().to_string()],
    )
    .unwrap();
    assert!(cx.read(|cx| {
        Workspace::get(cx)
            .sessions_in(&crate::calls::ScopeId::local(other.clone()))
            .is_empty()
    }));
    let root = sessions::chat_root(&f.core, &other, &other_set.id)
        .unwrap()
        .join("chat");
    let spec = Spec::new(f.provider, root.to_str().unwrap(), Kind::Chat);
    let other_chat = cx.update(|cx| {
        Session::open_in_workset(
            spec,
            None,
            vec![],
            (other.clone(), other_set.id.clone()),
            cx,
        )
    });
    wait_until(cx, |cx| other_chat.read(cx).state == State::Idle);
    other_chat.update(cx, |s, cx| {
        s.set(Setting::Mode(Mode::Auto.as_str().into())).unwrap();
        s.tasks.push(backend::Task {
            id: "bg-2".into(),
            description: "sleep".into(),
        });
        cx.notify();
    });
    let refused = turn(&other_chat, &act_prompt(&act), cx);
    assert!(refused.contains("background task"), "{refused}");
    assert!(other_wt.exists());
    assert!(
        sessions::get(&f.core, &other, &other_set.id)
            .unwrap()
            .archived
            .is_none()
    );
    assert!(sessions::get(&f.core, &ws, &id).unwrap().archived.is_none());
}

#[gpui::test]
fn main_folder_chat_lists_repos_snapshots_touched_repos_and_skips_non_repo_folders(
    cx: &mut TestAppContext,
) {
    use detached_core::git::runner::{Kind as Git, out};

    let f = boot_fake(cx, Fake::Claude);
    let root = f.dir.path().join("work");
    let api = root.join("api");
    let web = root.join("web");
    for dir in [&api, &web] {
        std::fs::create_dir_all(dir).unwrap();
        out(&f.core.env(), dir, &["init", "-q"], Git::Write).unwrap();
        out(
            &f.core.env(),
            dir,
            &["config", "user.email", "test@example.com"],
            Git::Write,
        )
        .unwrap();
        out(
            &f.core.env(),
            dir,
            &["config", "user.name", "Test"],
            Git::Write,
        )
        .unwrap();
        std::fs::write(dir.join("README.md"), "base\n").unwrap();
        out(&f.core.env(), dir, &["add", "-A"], Git::Write).unwrap();
        out(&f.core.env(), dir, &["commit", "-qm", "init"], Git::Write).unwrap();
    }
    let ws = f.core.save_workspace("Work".into(), None).unwrap();
    f.core
        .add_folder(Some(ws.clone()), root.display().to_string())
        .unwrap();
    cx.read(Workspace::global)
        .update(cx, |w, cx| w.switch(ws.clone(), cx));
    wait_until(cx, |cx| {
        Workspace::get(cx).id() == Some(ws.as_str())
            && Workspace::get(cx).session_repos().len() == 2
    });
    let repos = cx.read(|cx| Workspace::get(cx).session_repos().to_vec());
    let root_str = root.display().to_string();
    let api_str = api.display().to_string();
    let web_str = web.display().to_string();

    let mut spec = Spec::new(&CLAUDE, &root_str, Kind::Chat);
    spec.session_repos = repos
        .iter()
        .map(|r| (r.name.clone(), r.path.clone()))
        .collect();
    let s = cx.update(|cx| {
        Session::open_in_workset(
            spec,
            None,
            repos.clone(),
            (ws.clone(), sessions::MAIN.into()),
            cx,
        )
    });
    wait_until(cx, |cx| s.read(cx).state == State::Idle);

    // System prompt names all session repos and snapshots cover only touched repos.
    turn(&s, "argv;write api/note.txt touched;say done", cx);
    let change_id = s.read_with(cx, |s, _| {
        let text: String = s
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        let args: Vec<String> = serde_json::Deserializer::from_str(&text)
            .into_iter::<Vec<String>>()
            .next()
            .expect("argv json")
            .expect("valid argv json");
        assert!(
            args.iter().any(|a| a == "--append-system-prompt"),
            "{args:?}"
        );
        assert!(args.iter().any(|a| a.contains(&api_str)), "{args:?}");
        assert!(args.iter().any(|a| a.contains(&web_str)), "{args:?}");
        let changes: Vec<_> = s
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Changes { id, repo, .. } => Some((id.clone(), repo.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(changes.len(), 1, "{changes:?}");
        assert_eq!(changes[0].1, api_str);
        changes[0].0.clone()
    });
    assert!(api.join("note.txt").is_file());
    let plan = s.update(cx, |s, cx| s.restore(&change_id, RestoreAction::Plan, cx));
    cx.foreground_executor().block_test(plan).unwrap();
    let preview = s.read_with(cx, |s, _| {
        s.items
            .iter()
            .find_map(|i| match i {
                Item::Changes {
                    id,
                    back: Back::Planned { id: plan_id, .. },
                    ..
                } if *id == change_id => Some(plan_id.clone()),
                _ => None,
            })
            .expect("restore preview")
    });
    let apply = s.update(cx, |s, cx| {
        s.restore(&change_id, RestoreAction::Confirm(preview), cx)
    });
    cx.foreground_executor().block_test(apply).unwrap();
    assert!(!api.join("note.txt").exists());

    // A non-repo folder with no git repos inside skips snapshots cleanly without errors.
    let plain = f.dir.path().join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let plain_spec = Spec::new(&CLAUDE, &plain.display().to_string(), Kind::Chat);
    let plain_session = cx.update(|cx| Session::open_scoped(plain_spec, None, vec![], cx));
    wait_until(cx, |cx| plain_session.read(cx).state == State::Idle);
    turn(&plain_session, "say ok", cx);
    plain_session.read_with(cx, |s, _| {
        assert!(
            !s.items.iter().any(|i| matches!(i, Item::Error(_))),
            "non-repo folder should skip snapshots cleanly: {:?}",
            s.items
        );
    });
}

#[gpui::test]
fn multi_folder_main_chat_covers_sibling_repos_and_explicit_repo_chat_stays_scoped(
    cx: &mut TestAppContext,
) {
    use crate::chat::{self, State as ChatState};
    use detached_core::git::runner::{Kind as Git, out};

    let f = boot_fake(cx, Fake::Claude);
    let dir_a = f.dir.path().join("folder-a");
    let dir_b = f.dir.path().join("folder-b");
    let api = dir_a.join("api");
    let web = dir_b.join("web");
    for dir in [&api, &web] {
        std::fs::create_dir_all(dir).unwrap();
        out(&f.core.env(), dir, &["init", "-q"], Git::Write).unwrap();
        out(
            &f.core.env(),
            dir,
            &["config", "user.email", "test@example.com"],
            Git::Write,
        )
        .unwrap();
        out(
            &f.core.env(),
            dir,
            &["config", "user.name", "Test"],
            Git::Write,
        )
        .unwrap();
        std::fs::write(dir.join("README.md"), "base\n").unwrap();
        out(&f.core.env(), dir, &["add", "-A"], Git::Write).unwrap();
        out(&f.core.env(), dir, &["commit", "-qm", "init"], Git::Write).unwrap();
    }
    let ws = f.core.save_workspace("Multi".into(), None).unwrap();
    f.core
        .add_folder(Some(ws.clone()), dir_a.display().to_string())
        .unwrap();
    f.core
        .add_folder(Some(ws.clone()), dir_b.display().to_string())
        .unwrap();
    cx.read(Workspace::global)
        .update(cx, |w, cx| w.switch(ws.clone(), cx));
    wait_until(cx, |cx| {
        Workspace::get(cx).id() == Some(ws.as_str())
            && Workspace::get(cx).session_repos().len() == 2
    });
    let repos = cx.read(|cx| Workspace::get(cx).session_repos().to_vec());
    let api_str = api.display().to_string();
    let web_str = web.display().to_string();

    // Session-level Main chat falls back to `api` as cwd, grants `web` via extra_dirs, and
    // snapshots + restores edits made in sibling repo `web`.
    let main_chat = cx.update(|cx| {
        let c = chat::local(
            ws.clone(),
            sessions::MAIN.into(),
            api_str.clone(),
            0,
            repos.clone(),
            cx,
        );
        c.update(cx, |c, _| c.all_repos = true);
        c
    });
    let note = web.join("note.txt");
    main_chat.update(cx, |c, cx| {
        c.send(
            format!("argv;write {} touched;say done", note.display()),
            cx,
        );
    });
    wait_until(cx, |cx| main_chat.read(cx).state(cx) == ChatState::Done);
    let run = main_chat.read_with(cx, |c, _| c.current().unwrap().clone());
    let change_id = run.read_with(cx, |s, cx| {
        assert_eq!(s.spec.extra_dirs, vec![web_str.clone()]);
        let scoped = s.repos(cx);
        assert!(scoped.contains(&api_str), "{scoped:?}");
        assert!(scoped.contains(&web_str), "{scoped:?}");
        let text: String = s
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        let args: Vec<String> = serde_json::Deserializer::from_str(&text)
            .into_iter::<Vec<String>>()
            .next()
            .expect("argv json")
            .expect("valid argv json");
        assert!(
            args.windows(2)
                .any(|w| w[0] == "--add-dir" && w[1] == web_str),
            "{args:?}"
        );
        assert!(args.iter().any(|a| a.contains(&api_str)), "{args:?}");
        assert!(args.iter().any(|a| a.contains(&web_str)), "{args:?}");
        let changes: Vec<_> = s
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Changes { id, repo, .. } => Some((id.clone(), repo.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(changes.len(), 1, "{changes:?}");
        assert_eq!(changes[0].1, web_str);
        changes[0].0.clone()
    });
    assert!(note.is_file());
    let plan = run.update(cx, |s, cx| s.restore(&change_id, RestoreAction::Plan, cx));
    cx.foreground_executor().block_test(plan).unwrap();
    let preview = run.read_with(cx, |s, _| {
        s.items
            .iter()
            .find_map(|i| match i {
                Item::Changes {
                    id,
                    back: Back::Planned { id: plan_id, .. },
                    ..
                } if *id == change_id => Some(plan_id.clone()),
                _ => None,
            })
            .expect("restore preview")
    });
    let apply = run.update(cx, |s, cx| {
        s.restore(&change_id, RestoreAction::Confirm(preview), cx)
    });
    cx.foreground_executor().block_test(apply).unwrap();
    assert!(!note.exists());

    // Explicit single-repo chat in Main stays scoped to its chosen checkout.
    let single_chat = cx.update(|cx| {
        chat::local(
            ws.clone(),
            sessions::MAIN.into(),
            web_str.clone(),
            0,
            repos,
            cx,
        )
    });
    single_chat.update(cx, |c, cx| {
        c.send("argv;say done", cx);
    });
    wait_until(cx, |cx| single_chat.read(cx).state(cx) == ChatState::Done);
    let single_run = single_chat.read_with(cx, |c, _| c.current().unwrap().clone());
    single_run.read_with(cx, |s, cx| {
        assert!(s.spec.session_repos.is_empty());
        assert!(s.spec.extra_dirs.is_empty());
        assert_eq!(s.repos(cx), vec![web_str.clone()]);
        let text: String = s
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        let args: Vec<String> = serde_json::Deserializer::from_str(&text)
            .into_iter::<Vec<String>>()
            .next()
            .expect("argv json")
            .expect("valid argv json");
        assert!(
            !args.iter().any(|a| a.contains("Session repositories")),
            "{args:?}"
        );
        assert!(!args.iter().any(|a| a.contains(&api_str)), "{args:?}");
    });
}

#[gpui::test]
fn chat_uses_active_workspace_knowledge_and_refuses_read_only_repo(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let docs = f.dir.path().join("docs");
    std::fs::create_dir_all(&docs).unwrap();
    let status = std::process::Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(&docs)
        .status()
        .unwrap();
    assert!(status.success());
    let docs_str = docs.display().to_string();

    // Workspace A has `f.repo` alone; Workspace B has `f.repo` + read-only `docs`.
    let core = cx.read(|cx| crate::core(cx).clone());
    let ws_b = core.save_workspace("Second".into(), None).unwrap();
    core.add_folder(Some(ws_b.clone()), f.repo.clone()).unwrap();
    detached_core::knowledge::add_folder(&core, Some(ws_b.clone()), docs_str.clone(), true)
        .unwrap();

    // Switch active workspace to B and open a chat on `f.repo`: must receive B's knowledge root.
    cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch(ws_b.clone(), cx)));
    wait_until(cx, |cx| {
        Workspace::get(cx).id() == Some(ws_b.as_str()) && Workspace::get(cx).repos().len() == 2
    });
    let session = open_spec(f.spec(Kind::Chat), None, cx);
    session.update(cx, |s, cx| s.prompt("argv".into(), cx));
    wait_until(cx, |cx| {
        session.read(cx).state == State::Idle
            && session
                .read(cx)
                .items
                .iter()
                .any(|i| matches!(i, Item::Text(t) if t.contains("--add-dir")))
    });
    let argv: String = session.read_with(cx, |s, _| {
        s.items
            .iter()
            .filter_map(|i| match i {
                Item::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect()
    });
    let args: Vec<String> = serde_json::from_str(&argv).unwrap();
    assert!(
        args.windows(2)
            .any(|w| w[0] == "--add-dir" && w[1] == docs_str),
        "{args:?}"
    );
    drop(session);

    // Opening a chat directly on the read-only repo fails with a read-only error.
    let ro = cx.update(|cx| Session::open(Spec::new(&CLAUDE, &docs_str, Kind::Chat), None, cx));
    wait_until(cx, |cx| matches!(ro.read(cx).state, State::Ended(_)));
    let State::Ended(End::Failed(why)) = state(&ro, cx) else {
        panic!("expected read-only failure, got {:?}", state(&ro, cx));
    };
    assert!(why.contains("read-only"), "{why}");
}

#[gpui::test]
fn forge_ops_run_against_the_fake_and_merge_waits_even_in_full_mode(cx: &mut TestAppContext) {
    use detached_core::types::{AccountInput, MrAction, Provider};
    use detached_forge_fake::{
        Forge, Issue as FakeIssue, Job as FakeJob, Kind as ForgeKind, Mr, MrState,
        Pipeline as FakePipeline, Project, Seed, Status as FakeStatus,
    };

    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let forge = Forge::start().unwrap();
    let repo = Path::new(&f.repo);
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(repo)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {:?}", out);
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let head = git(&["rev-parse", "HEAD"]);
    git(&[
        "remote",
        "add",
        "origin",
        &format!("{}/group/app.git", forge.gitlab()),
    ]);
    git(&["checkout", "-q", "-b", "feature"]);

    forge.reset(Seed {
        user: "tester".into(),
        projects: vec![Project {
            forge: ForgeKind::Gitlab,
            path: "group/app".into(),
            default_branch: "main".into(),
            mrs: vec![Mr {
                number: 1,
                title: "Fix review".into(),
                description: "Body".into(),
                author: "tester".into(),
                state: MrState::Open,
                draft: false,
                source_branch: "feature".into(),
                target_branch: "main".into(),
                base_sha: head.clone(),
                head_sha: head.clone(),
                source: None,
            }],
            pipelines: vec![FakePipeline {
                id: 30,
                r#ref: "feature".into(),
                sha: head.clone(),
                status: FakeStatus::Failed,
                jobs: vec![FakeJob {
                    id: 31,
                    name: "test".into(),
                    stage: "test".into(),
                    status: FakeStatus::Failed,
                    log: "boom\n".into(),
                }],
                source: Some("push".into()),
            }],
            issues: vec![FakeIssue {
                number: 4,
                title: "Bug".into(),
                description: "Desc".into(),
                author: "ann".into(),
                comments: vec![],
            }],
            git: None,
        }],
    });
    api::save_account(
        &f.core,
        AccountInput {
            id: None,
            provider: Provider::GitlabSelfHosted,
            base_url: forge.gitlab(),
            username: "tester".into(),
            label: "GitLab".into(),
            token: Some("gitlab-token".into()),
        },
    )
    .unwrap();
    api::mr_action(
        &f.core,
        &f.repo,
        1,
        &MrAction::LineComment {
            body: "Please handle nil".into(),
            path: "a.rs".into(),
            old_path: "a.rs".into(),
            old_line: None,
            new_line: Some(1),
            base_sha: head.clone(),
            start_sha: head.clone(),
            head_sha: head.clone(),
        },
    )
    .unwrap();
    let thread_id = api::mr_threads(&f.core, &f.repo, 1).unwrap()[0].id.clone();

    let mut spec = f.spec(Kind::Chat);
    spec.mode = Mode::Full.as_str().into();
    let chat = open_spec(spec, None, cx);

    let act = |args: serde_json::Value| format!("act {}", json!({"action": "forge", "args": args}));

    // open_mr refuses clearly when the branch has not been pushed yet.
    let unpushed = turn(&chat, &act(json!({"op": "open_mr", "title": "New MR"})), cx);
    assert!(unpushed.contains("not pushed"), "{unpushed}");

    // Normal ops run automatically in Full mode: reply, resolve, retry_job, issue comment.
    let replied = turn(
        &chat,
        &act(json!({"op": "reply", "mr": 1, "thread": thread_id, "body": "Handled nil."})),
        cx,
    );
    assert!(replied.contains("\"ok\":true"), "{replied}");
    let resolved = turn(
        &chat,
        &act(json!({"op": "resolve", "mr": 1, "thread": thread_id})),
        cx,
    );
    assert!(resolved.contains("\"resolved\":true"), "{resolved}");
    let retried = turn(&chat, &act(json!({"op": "retry_job", "job": 31})), cx);
    assert!(retried.contains("\"job\":31"), "{retried}");
    let commented = turn(
        &chat,
        &act(json!({"op": "comment", "issue": 4, "body": "Fixed in !1"})),
        cx,
    );
    assert!(commented.contains("\"issue\":4"), "{commented}");

    let writes = forge.writes();
    assert!(writes.iter().any(
        |w| w.path.ends_with(&format!("/discussions/{thread_id}/notes"))
            && w.body["body"] == "Handled nil."
    ));
    assert!(
        writes
            .iter()
            .any(|w| w.path.ends_with(&format!("/discussions/{thread_id}"))
                && w.body["resolved"] == true)
    );
    assert!(writes.iter().any(|w| w.path.ends_with("/jobs/31/retry")));
    assert!(
        writes
            .iter()
            .any(|w| w.path.ends_with("/issues/4/notes") && w.body["body"] == "Fixed in !1")
    );

    // merge MUST wait for owner confirmation even in Full mode.
    let from = chat.read_with(cx, |s, _| s.items.len());
    chat.update(cx, |s, cx| {
        s.prompt(act(json!({"op": "merge", "mr": 1})), cx)
    });
    wait_until(cx, |cx| {
        !chat.read(cx).replies.is_empty() || chat.read(cx).state == State::Idle
    });
    let ask_id = chat.read_with(cx, |s, _| {
        let (id, _) = s
            .replies
            .iter()
            .next()
            .expect("merge must wait for confirmation even in Full mode");
        assert!(s.items[from..].iter().any(|item| matches!(
            item,
            Item::Ask { id: card, tool, answer: Answer::Waiting, .. }
                if card == id
                    && tool.kind.as_deref() == Some(crate::forge::ACT_KIND)
                    && tool.input.as_ref().unwrap()["op"] == "merge"
                    && tool.input.as_ref().unwrap()["delete_source_branch"] == false
        )));
        id.clone()
    });
    assert!(
        !forge.writes().iter().any(|w| w.path.ends_with("/merge")),
        "must not merge before owner allows"
    );
    chat.update(cx, |s, cx| s.answer(&ask_id, Answer::Once, cx))
        .unwrap();
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    let merge_write = forge
        .writes()
        .into_iter()
        .find(|w| w.path.ends_with("/merge_requests/1/merge"))
        .expect("merge recorded");
    assert_eq!(merge_write.body["should_remove_source_branch"], false);
    assert_eq!(merge_write.body["squash"], false);
}

#[gpui::test]
fn host_tools_hides_forge_from_workers_and_draft_chats(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = open(&f, Kind::Chat, cx);
    let me = chat.downgrade();
    let (tx, _rx) = mpsc::unbounded();
    let has_forge = |who: Identity| {
        let tools = super::host_tools(who, me.clone(), tx.clone(), None, None);
        let listed = tools(json!({"id": 1, "method": "tools/list"}))["result"]["tools"].clone();
        listed
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "detached_act")
            .unwrap()["inputSchema"]["properties"]["action"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a == "forge")
    };
    assert!(has_forge(Identity::of(Kind::Chat, &f.repo)));
    assert!(!has_forge(Identity::fix()));
    assert!(!has_forge(Identity::of(Kind::Draft, &f.repo)));
    assert!(!has_forge(Identity::subject(&f.repo, None)));
}

#[gpui::test]
fn acp_multi_step_usage_accumulates_cost_and_turn_usage_wins(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Acp);
    let s = open(&f, Kind::Chat, cx);
    let run_ask = |cx: &mut TestAppContext, updates: Vec<Update>| {
        let from = s.read_with(cx, |s, _| s.items.len());
        s.update(cx, |s, cx| s.prompt("ask".into(), cx));
        wait_until(cx, |cx| asked(&s, from, cx).is_some());
        let id = cx.read(|cx| asked(&s, from, cx).unwrap().0);
        s.update(cx, |s, cx| {
            for u in updates {
                s.update(u, cx);
            }
            s.answer(&id, Answer::Once, cx).unwrap();
        });
        wait_until(cx, |cx| s.read(cx).state == State::Idle);
    };
    let usage = |c: f64| Update::Usage {
        used: 100,
        size: 1_000,
        cost: Some(c),
        parts: vec![],
    };

    // Multi-step cumulative UsageUpdate within turn 1 ($0.02 -> $0.05 -> $0.11 = $0.11).
    run_ask(cx, vec![usage(0.02), usage(0.05), usage(0.11)]);
    assert_eq!(s.read_with(cx, |s, _| s.cost), Some(0.11));

    // Multi-step cumulative UsageUpdate within turn 2 ($0.14 -> $0.20 = $0.09 delta).
    run_ask(cx, vec![usage(0.14), usage(0.20)]);
    assert_eq!(s.read_with(cx, |s, _| s.cost), Some(0.20));

    // Once TurnUsage reports an authoritative cost, later Usage updates do not overwrite it.
    run_ask(
        cx,
        vec![
            usage(0.25),
            Update::TurnUsage {
                tokens: Some((50, 10)),
                cache_read: None,
                cache_write: None,
                cost: Some(0.07),
            },
            usage(0.99),
        ],
    );

    let store = run_record::Store::open(&f.core, Path::new(&f.repo)).unwrap();
    wait_until(cx, |_| store.turns().is_ok_and(|t| t.len() == 3));
    let mut turns = store.turns().unwrap();
    turns.sort_by_key(|t| t.finished_at_ms);
    let costs: Vec<f64> = turns.iter().map(|t| t.cost.unwrap()).collect();
    assert!((costs[0] - 0.11).abs() < 1e-9, "{costs:?}");
    assert!((costs[1] - 0.09).abs() < 1e-9, "{costs:?}");
    assert!((costs[2] - 0.07).abs() < 1e-9, "{costs:?}");
}

#[gpui::test]
fn council_and_draft_turns_persist_their_turn_kind(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let seat = Seat {
        who: crate::host::Identity {
            subject: None,
            can: &[],
            council: Some(crate::host::Scope {
                run: "run-1".into(),
                participant: "p1".into(),
                finding: None,
            }),
            session: None,
            workset: None,
            repos: None,
            repo: Some(f.repo.clone()),
            plugin_skills: false,
            plugins: false,
        },
        accept: Some(f.repo.clone()),
    };
    let council = cx.update(|cx| Session::open_as(f.spec(Kind::Chat), None, Some(seat), cx));
    wait_until(cx, |cx| council.read(cx).state == State::Idle);
    assert_eq!(turn(&council, "say verdict", cx), "verdict");
    let repo_store = run_record::Store::open(&f.core, Path::new(&f.repo)).unwrap();
    wait_until(cx, |_| {
        repo_store
            .turns()
            .is_ok_and(|t| t.iter().any(|r| r.kind == TurnKind::Council))
    });

    let scratch = f.dir.path().join("not-a-repo");
    std::fs::create_dir_all(&scratch).unwrap();
    let draft_spec = Spec::new(f.provider, scratch.to_str().unwrap(), Kind::Draft);
    let draft = open_spec(draft_spec, None, cx);
    assert_eq!(turn(&draft, "say subject", cx), "subject");
    let global_store = run_record::Store::open_global(&f.core).unwrap();
    wait_until(cx, |_| {
        global_store
            .turns()
            .is_ok_and(|t| t.iter().any(|r| r.kind == TurnKind::Draft))
    });
}

#[gpui::test]
fn overlapping_turns_claim_non_overlapping_limit_shares(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let fake_json = f.dir.path().join("claude-config/fake.json");
    let limit = |percent| {
        json!({
            "five_hour": {"utilization": percent, "resets_at": "2099-01-01T00:00:00Z"}
        })
    };
    let write_fake = |before, after| {
        std::fs::write(
            &fake_json,
            json!({
                "rate_limits": limit(before),
                "rate_limits_after": limit(after),
            })
            .to_string(),
        )
        .unwrap();
    };

    write_fake(10., 15.);
    let a = open(&f, Kind::Chat, cx);
    write_fake(10., 17.);
    let b = open(&f, Kind::Chat, cx);

    let from_a = a.read_with(cx, |s, _| s.items.len());
    let from_b = b.read_with(cx, |s, _| s.items.len());
    a.update(cx, |s, cx| s.prompt("ask; say A".into(), cx));
    b.update(cx, |s, cx| s.prompt("ask; say B".into(), cx));
    wait_until(cx, |cx| {
        asked(&a, from_a, cx).is_some() && asked(&b, from_b, cx).is_some()
    });

    let id_a = cx.read(|cx| asked(&a, from_a, cx).unwrap().0);
    a.update(cx, |s, cx| s.answer(&id_a, Answer::Once, cx).unwrap());
    wait_until(cx, |cx| a.read(cx).state == State::Idle);

    let id_b = cx.read(|cx| asked(&b, from_b, cx).unwrap().0);
    b.update(cx, |s, cx| s.answer(&id_b, Answer::Once, cx).unwrap());
    wait_until(cx, |cx| b.read(cx).state == State::Idle);

    let share_a = a.read_with(cx, |s, _| {
        let run = s.last_run().unwrap();
        assert!(run.cost_per_turn);
        run.metrics.limit_share[0].percent
    });
    let share_b = b.read_with(cx, |s, _| {
        let run = s.last_run().unwrap();
        assert!(run.cost_per_turn);
        run.metrics.limit_share[0].percent
    });
    assert!((share_a - 5.0).abs() < 1e-6, "got {share_a}");
    assert!((share_b - 2.0).abs() < 1e-6, "got {share_b}");
}

#[gpui::test]
fn antigravity_turn_records_limit_share_and_thought_tokens(cx: &mut TestAppContext) {
    use detached_core::adapters::ANTIGRAVITY;
    let f = boot_fake(cx, Fake::Acp);
    let fake = detached_acp::testutil::fake().display().to_string();
    let home = f.dir.path().join("agy-home");
    std::fs::create_dir_all(&home).unwrap();
    {
        let mut env = f.core.env.write().unwrap();
        env.vars.retain(|(k, _)| k != "HOME" && k != "USERPROFILE");
        env.vars.push(("HOME".into(), home.display().to_string()));
        env.vars
            .push(("USERPROFILE".into(), home.display().to_string()));
    }
    let mut cfg: Config = f.core.get_settings().block(BLOCK).unwrap_or_default();
    cfg.cli.insert(ANTIGRAVITY.id.into(), fake);
    cfg.antigravity = true;
    f.core.set_block(BLOCK, cfg).unwrap();

    let mut spec = Spec::new(&ANTIGRAVITY, &f.repo, Kind::Chat);
    spec.mode = Mode::Auto.as_str().into();
    let s = open_spec(spec, None, cx);
    wait_until(cx, |cx| s.read(cx).limits.is_some());

    std::fs::write(
        home.join("fake-usage.json"),
        json!({
            "status": "SUCCESS",
            "groups": [{
                "displayName": "Gemini Models",
                "buckets": [{
                    "bucketId": "gemini-5h",
                    "window": "5h",
                    "remainingFraction": 0.60,
                    "resetTime": "2099-01-01T00:00:00Z"
                }]
            }]
        })
        .to_string(),
    )
    .unwrap();

    assert_eq!(turn(&s, "think-tokens 40; say reasoned", cx), "reasoned");
    s.read_with(cx, |s, _| {
        let run = s.last_run().unwrap();
        assert_eq!(run.metrics.tokens, Some((100, 50)));
        assert_eq!(run.metrics.limit_share.len(), 1);
        assert_eq!(run.metrics.limit_share[0].window, "5h");
        assert!((run.metrics.limit_share[0].percent - 9.0).abs() < 1e-6);
    });
}

#[test]
fn record_distinguishes_text_deltas_from_structural_changes() {
    let (mut items, mut whole, mut tools) = (Vec::new(), 0, HashMap::new());
    // First text chunk pushes a new item.
    assert_eq!(
        record(&mut items, &mut whole, &mut tools, Update::Text(" ".into())),
        ItemChange::Structural
    );
    // Whitespace-only tail transitioning to visible text is structural.
    assert_eq!(
        record(
            &mut items,
            &mut whole,
            &mut tools,
            Update::Text("hi".into())
        ),
        ItemChange::Structural
    );
    // Subsequent text deltas append without structural change.
    assert_eq!(
        record(
            &mut items,
            &mut whole,
            &mut tools,
            Update::Text(" there".into())
        ),
        ItemChange::LastDelta
    );
    assert_eq!(
        record(
            &mut items,
            &mut whole,
            &mut tools,
            Update::Text(String::new())
        ),
        ItemChange::None
    );
    // Break closes the trailing item without mutating rows.
    assert_eq!(
        record(&mut items, &mut whole, &mut tools, Update::Break),
        ItemChange::None
    );
    assert_eq!(
        record(
            &mut items,
            &mut whole,
            &mut tools,
            Update::Thought("plan".into())
        ),
        ItemChange::Structural
    );
    assert_eq!(
        record(
            &mut items,
            &mut whole,
            &mut tools,
            Update::Thought("ning".into())
        ),
        ItemChange::LastDelta
    );
    // Tool creation is structural; non-denied updates are not; flipping to denied is.
    let tool = Tool {
        id: "t1".into(),
        status: Some("running".into()),
        ..Tool::default()
    };
    assert_eq!(
        record(
            &mut items,
            &mut whole,
            &mut tools,
            Update::Tool(Box::new(tool.clone()))
        ),
        ItemChange::Structural
    );
    assert_eq!(
        record(
            &mut items,
            &mut whole,
            &mut tools,
            Update::Tool(Box::new(Tool {
                status: Some("completed".into()),
                ..tool.clone()
            }))
        ),
        ItemChange::None
    );
    assert_eq!(
        record(
            &mut items,
            &mut whole,
            &mut tools,
            Update::Tool(Box::new(Tool {
                status: Some("denied".into()),
                ..tool
            }))
        ),
        ItemChange::Structural
    );
}
