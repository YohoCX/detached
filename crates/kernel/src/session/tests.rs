use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use detached_acp::testutil::install;
use detached_core::adapters::{self, BLOCK, CLAUDE, CODEX, Config, Provider};
use detached_core::api;
use detached_core::backend::{AgentChoice, Event, Kind, Part, Prompt};
use detached_core::chat_settings::Preset;
use detached_core::council::record as council_record;
use detached_core::git::testutil::{Sandbox, Template};
use detached_core::limits as quota;
use detached_core::os::KeepAwake;
use detached_core::proc;
use detached_core::processes::gate;
use detached_core::run_record::TurnOutcome;
use detached_core::sessions;
use detached_core::state::AppState;
use detached_core::types::RepoInfo;
use gpui::{AppContext, TestAppContext};
use serde_json::{Value, json};

use super::access::{Tree, blocked};
use super::events::deliver;
use super::*;
use crate::calls::Scope;
use crate::inbox;
use crate::settings::Settings;
use crate::waiting;
use crate::workspace::Workspace;
use crate::{wait_for, wait_until};

mod begin;
mod claude;
mod host_actions;
mod limit_out;
mod own_turn;
mod owner_asks;
pub(crate) mod real;
mod renew;
mod resilience;
mod restart;
mod room;
mod steering;
mod stop;
mod usage;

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

mod choice;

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
    a_stop_before_the_prompt_went_out_gives_it_back,
);

#[cfg(any(target_os = "linux", target_os = "macos"))]
both!(what_agents_use_is_read_when_asked_for_and_told_only_to_an_older_detached);

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn what_agents_use_is_read_when_asked_for_and_told_only_to_an_older_detached(
    fake: Fake,
    cx: &mut TestAppContext,
) {
    use crate::calls::{Pipe, Request, serve_local};
    use crate::remote::Version;

    let f = boot_fake(cx, fake);
    let agents = [open(&f, Kind::Chat, cx), open(&f, Kind::Chat, cx)];
    let ask = |cx: &mut TestAppContext| {
        let load = cx.read(|cx| resources::load(cx, Default::default(), &agents));
        let load = load();
        let each = agents.each_ref().map(|s| {
            let entry = s.read_with(cx, |s, _| s.entry_id().to_owned());
            load.of.get(&entry).map(|usage| usage.unwrap().process)
        });
        (each, load.all)
    };
    let (each, all) = ask(cx);
    let most = each.map(|usage| usage.unwrap().memory_bytes);
    assert!(most.iter().all(|bytes| *bytes > 0));
    assert_eq!(all.unwrap().cpu_percent, None);
    let (each, all) = ask(cx);
    assert!(each[1].unwrap().cpu_percent.is_some());
    assert!(all.unwrap().cpu_percent.is_some());

    let [working, _] = &agents;
    working.update(cx, |s, cx| s.prompt("ask".into(), cx));
    wait_until(cx, |cx| {
        asked(working, 0, cx).is_some_and(|(_, answer)| answer == Answer::Waiting)
    });
    cx.executor().advance_clock(Duration::from_secs(9));
    cx.run_until_parked();
    let told = |cx: &App| working.read(cx).resources(cx).is_some();
    assert!(!cx.read(told));

    let (mut older, host) = Pipe::pair();
    let _server = cx.update(|cx| serve_local(cx, host));
    let hello = Request::Subscribe {
        workspace: cx.read(|cx| Workspace::get(cx).local_id().workspace.clone()),
        version: Version {
            level: 0,
            ..Version::current()
        },
    };
    cx.foreground_executor()
        .block_test(older.send(&hello))
        .unwrap();
    wait_until(cx, told);
    drop(older);
    wait_until(cx, |cx| crate::remote::subscribed(cx).is_empty());
    cx.executor().advance_clock(Duration::from_secs(3));
    wait_until(cx, |cx| !told(cx));

    working.update(cx, Session::end);
    assert_eq!(ask(cx).0[0], None);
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
        crate::activity::quiet(cx, "Could not cache claude capabilities")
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

pub(crate) fn returned(s: &Session) -> Vec<&str> {
    s.returned.iter().map(|m| &*m.prompt.text).collect()
}

/// Items as lines: a prompt, a text, a tool call by its kind, title and status, a note.
pub(super) fn lines(items: &[Item]) -> Vec<String> {
    let line = |i: &Item| match i {
        Item::User(t) => format!("> {t}"),
        Item::Text(t) | Item::Note(t) | Item::Error(t) => t.clone(),
        Item::PastTurn(config) => config.model.clone().unwrap_or_default(),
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
    for k in proc::ALLOWED
        .iter()
        .chain(proc::NETWORK)
        .chain(CLAUDE.env)
        .chain(CODEX.env)
    {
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

/// The first JSON value a turn said; a worker's report may wake another turn right after it.
pub(super) fn turn_json(s: &Entity<Session>, prompt: &str, cx: &mut TestAppContext) -> Value {
    let said = turn(s, prompt, cx);
    let mut values = serde_json::Deserializer::from_str(&said).into_iter::<Value>();
    values.next().unwrap().unwrap()
}

/// Holds every session made from now on: a quick worker is gone before the turn of its lead ends.
pub(super) fn hold_sessions(cx: &mut TestAppContext) -> gpui::Subscription {
    let held = std::cell::RefCell::new(vec![]);
    cx.update(|cx| {
        cx.observe_new(move |_: &mut Session, _, cx| held.borrow_mut().push(cx.entity()))
    })
}

pub(super) fn act_prompt(act: &Value) -> String {
    format!("act {}", act.to_string().replace(';', r"\u003b"))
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
pub(crate) fn plan_room(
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
    assert!(out.contains("Agents may not work here"), "{out}");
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
        assert_eq!(returned(s), ["hello"]);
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
    let git = Path::new(&f.repo).join(".git");
    std::fs::rename(&git, f.dir.path().join("away")).unwrap();
    let undo = s.update(cx, |s, cx| s.restore(&change, RestoreAction::Plan, cx));
    assert!(cx.foreground_executor().block_test(undo).is_err());
    s.read_with(cx, |s, _| {
        let Item::Changes { back, .. } = &s.items[2] else {
            panic!("{:?}", s.items);
        };
        assert!(
            matches!(back, Back::Done { .. }),
            "still restored: {back:?}"
        );
    });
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
    let passive =
        cx.update(|cx| Session::past(scope.clone(), f.spec(Kind::Chat), "missing".into(), cx));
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
        ..WatchAct::default()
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
                backend::Name::Direct,
            )
        });
        s.update(cx, |s, cx| {
            s.prompt("retry me".into(), cx);
            s.version = Some("test".into());
            s.update(Update::User("earlier".into()), cx);
            s.update(Update::Text("replayed".into()), cx);
            s.fail("agent exited".into());
            s.close(End::Crashed("agent exited".into()), cx);
            assert_eq!(*s.items, [Item::Error("agent exited".into())]);
            assert_eq!(returned(s), ["retry me"]);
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
                backend::Name::Direct,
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
                backend::Name::Direct,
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
            assert_eq!(returned(s), ["look"]);
            assert_eq!(s.returned.last().unwrap().prompt.parts, [file]);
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
    s.read_with(cx, |s, _| assert_eq!(*s.items, items));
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
        assert_eq!(returned(s), ["hello"]);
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
        assert_eq!(returned(stopped), ["hello"]);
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
    assert!(why.contains("died at its model"), "{why}");
    s.read_with(cx, |s, _| {
        assert!(s.version.is_none());
        assert_eq!(returned(s), ["hello"]);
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
            why.contains("stopped unexpectedly") && why.contains("died mid-turn"),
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
    // By title: each is checked on its own, so the second may come up first.
    let asks = |s: &Entity<Session>, cx: &App| -> Vec<(String, Answer)> {
        let items = s.read(cx).items.iter();
        let mut asks: Vec<_> = items
            .filter_map(|i| match i {
                Item::Ask {
                    id, answer, tool, ..
                } => Some((tool.title.clone(), id.clone(), *answer)),
                _ => None,
            })
            .collect();
        asks.sort_by(|a, b| a.0.cmp(&b.0));
        asks.into_iter().map(|(_, id, a)| (id, a)).collect()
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
    let allowed: Vec<&str> = (proc::ALLOWED.iter().chain(proc::NETWORK).chain(CODEX.env))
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
            s.items.contains(&Item::Note(CLAUDE.out_of_extra_usage())),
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
            s.unsent.as_ref().map(|p| &*p.prompt.text),
            Some("say not sent"),
            "kept for the next session"
        );
    });
}

fn a_stop_before_the_prompt_went_out_gives_it_back(fake: Fake, cx: &mut TestAppContext) {
    let f = boot_fake(cx, fake);
    let s = open(&f, Kind::Chat, cx);
    s.update(cx, |s, cx| {
        s.prompt("say not sent".into(), cx);
        s.cancel_and_end(cx);
        s.prompt("say it waits".into(), cx);
    });
    wait_until(cx, |cx| matches!(s.read(cx).state, State::Ended(_)));
    s.read_with(cx, |s, _| {
        assert_eq!(s.state, State::Ended(End::Closed));
        assert!(!s.items.iter().any(|i| matches!(i, Item::User(_))));
        assert!(s.unsent.is_none(), "no session takes it up by itself");
        assert_eq!(returned(s), ["say not sent", "say it waits"]);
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

#[gpui::test]
fn two_live_sessions_cannot_share_or_evict_one_conversation_id(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let first = open(&f, Kind::Chat, cx);
    let id = first.read_with(cx, |s, _| s.id.clone().unwrap());
    assert_eq!(
        cx.read(|cx| cx.global::<Sessions>().open.get(&id).copied()),
        Some(first.entity_id())
    );

    // Resuming an id already held by a live non-ending session fails immediately.
    let dup_resume = cx.update(|cx| Session::open(f.spec(Kind::Chat), Some(id.clone()), cx));
    assert!(matches!(
        state(&dup_resume, cx),
        State::Ended(End::Failed(_))
    ));
    assert!(dup_resume.read_with(cx, |s, _| s.id.is_none()));
    assert!(cx.read(|cx| cx.global::<Sessions>().waiting.is_empty()));
    assert_eq!(
        cx.read(|cx| all(cx)
            .filter(|s| s.read(cx).id.as_deref() == Some(id.as_str()))
            .count()),
        1
    );

    // Resuming an id whose owner already finished `started()` before `Event::Opened` also fails immediately.
    let dup_before_opened = cx.update(|cx| {
        cx.global_mut::<Sessions>().open.remove(&id);
        first.update(cx, |s, _| s.state = State::Starting);
        let dup = Session::open(f.spec(Kind::Chat), Some(id.clone()), cx);
        first.update(cx, |s, _| s.state = State::Idle);
        cx.global_mut::<Sessions>()
            .open
            .insert(id.clone(), first.entity_id());
        dup
    });
    assert!(matches!(
        state(&dup_before_opened, cx),
        State::Ended(End::Failed(_))
    ));
    assert!(dup_before_opened.read_with(cx, |s, _| s.id.is_none()));
    assert!(cx.read(|cx| cx.global::<Sessions>().waiting.is_empty()));

    // A provider reusing an open id on Event::Opened is rejected and its close does not evict the owner.
    let dup_open = cx.update(|cx| {
        let who = Identity::of(Kind::Chat, &f.repo);
        let ws = Workspace::get(cx).local_id().clone();
        let s = cx.new(|_| {
            Session::new(
                f.spec(Kind::Chat),
                None,
                who,
                None,
                ws,
                backend::Name::Direct,
            )
        });
        cx.global_mut::<Sessions>().all.push(s.downgrade());
        let weak = s.downgrade();
        super::events::deliver(
            cx,
            &weak,
            Some(id.clone()),
            Event::Opened(detached_core::backend::Opened {
                id: id.clone(),
                version: "1".into(),
                config: vec![],
                note: None,
                models: vec![],
                commands: None,
                account: None,
                unread: false,
                images: false,
            }),
        );
        super::events::deliver(cx, &weak, Some(id.clone()), Event::Closed);
        s
    });
    assert!(matches!(state(&dup_open, cx), State::Ended(End::Failed(_))));
    assert!(dup_open.read_with(cx, |s, _| s.id.is_none()));
    assert_eq!(
        cx.read(|cx| cx.global::<Sessions>().open.get(&id).copied()),
        Some(first.entity_id())
    );
    assert_eq!(
        cx.read(|cx| all(cx)
            .filter(|s| s.read(cx).id.as_deref() == Some(id.as_str()))
            .count()),
        1
    );
    assert_eq!(turn(&first, "say still alive", cx), "still alive");
}

#[gpui::test]
fn take_over_after_duplicate_open_rejection_clears_previous_without_leaving_self_busy(
    cx: &mut TestAppContext,
) {
    let f = boot_fake(cx, Fake::Claude);
    let holder = open(&f, Kind::Chat, cx);
    let id = holder.read_with(cx, |s, _| s.id.clone().unwrap());

    let previous = cx.update(|cx| {
        let scope = Workspace::get(cx).local_id().clone();
        let prev = Session::past(scope, f.spec(Kind::Chat), id.clone(), cx);
        let now = cx.background_executor().now();
        prev.update(cx, |s, _| {
            s.state = State::Ended(End::Crashed("exited".into()));
            s.restart_at = Some(now);
            s.resume = true;
            s.resume_at = Some(999);
            s.retry_at = Some(Retry {
                due: 999,
                wake: false,
            });
            s.wake_due = Some(Wake::Report);
            s.queue.push_back(Prompt::from("queued prompt").into());
        });
        cx.global_mut::<Sessions>().all.push(prev.downgrade());
        prev
    });

    let dup = cx.update(|cx| {
        let dup = Session::open(f.spec(Kind::Chat), Some(id.clone()), cx);
        dup.update(cx, |s, cx| s.take_over(&previous, cx));
        dup
    });

    dup.read_with(cx, |s, _| {
        assert!(matches!(s.state, State::Ended(End::Failed(_))));
        assert!(!s.busy());
        assert!(!s.wake_requested());
        assert!(s.queue.is_empty());
        assert!(s.wake_due.is_none());
        assert!(!s.resume);
        assert!(s.resume_at.is_none());
        assert!(s.assembly_resume.is_none());
    });
    previous.read_with(cx, |s, _| {
        assert!(!s.busy());
        assert!(!s.wake_requested());
        assert!(s.queue.is_empty());
        assert_eq!(returned(s), ["queued prompt"]);
        assert!(s.restart_at.is_none());
        assert!(!s.resume);
        assert!(s.resume_at.is_none());
        assert!(s.retry_at.is_none());
        assert!(s.wake_due.is_none());
    });
    assert_eq!(
        cx.read(|cx| all(cx)
            .filter(|s| s.read(cx).id.as_deref() == Some(id.as_str()))
            .count()),
        1
    );
    drop(holder);
}

#[gpui::test]
fn stopping_a_starting_worker_reports_cancelled_outcome(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let worker = cx.update(|cx| {
        let who = Identity::of(Kind::Chat, &f.repo);
        let ws = Workspace::get(cx).local_id().clone();
        let s = cx.new(|_| {
            let mut s = Session::new(
                f.spec(Kind::Chat),
                Some("worker-starting".into()),
                who,
                None,
                ws,
                backend::Name::Direct,
            );
            s.worker = Some(Worker::Brief);
            s.resume = true;
            s
        });
        cx.global_mut::<Sessions>().all.push(s.downgrade());
        s
    });
    cx.update(|cx| inbox::stop(cx, &worker));
    worker.read_with(cx, |s, _| {
        assert_eq!(s.state, State::Ended(End::Closed));
        assert!(!s.busy());
        assert_eq!(
            s.worker_outcome(),
            detached_core::inbox::WorkerOutcome::Cancelled
        );
    });
}

pub(crate) fn push_for_test(s: &Entity<Session>, front: bool, cx: &mut App) {
    let all = &mut cx.global_mut::<Sessions>().all;
    if front {
        all.insert(0, s.downgrade());
    } else {
        all.push(s.downgrade());
    }
}

#[gpui::test]
fn a_multi_repo_chat_shares_one_trust_watcher_across_sixty_trees(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    let mut spec = f.spec(Kind::Chat);
    let mut last = std::path::PathBuf::new();
    for i in 0..59 {
        let dir = f.dir.path().join(format!("extra/r-{i:02}"));
        std::fs::create_dir_all(&dir).unwrap();
        spec.session_repos
            .push((format!("r-{i:02}"), dir.display().to_string()));
        last = dir;
    }
    let s = open_spec(spec, None, cx);
    s.read_with(cx, |s, _| {
        assert_eq!(s.access.trees.len(), 60);
        assert!(s._watch.is_some());
    });
    let codex = last.join(".codex");
    std::fs::create_dir_all(&codex).unwrap();
    std::fs::write(codex.join("config.toml"), "[mcp_servers.repo]\n").unwrap();
    crate::wait_watched(cx, |cx| s.read(cx).state == State::Ended(End::Trust));
}

#[gpui::test]
fn turn_snapshots_run_concurrently_without_losing_errors_or_starting_early(
    cx: &mut TestAppContext,
) {
    let f = boot_fake(cx, Fake::Claude);
    let r1 = f.dir.path().join("r1");
    Sandbox::copy_tree(Path::new(&f.repo), &r1);
    let bad = f.dir.path().join("bad");
    std::fs::create_dir_all(&bad).unwrap();
    std::fs::write(bad.join(".git"), "").unwrap();

    let (r1_str, bad_str) = (r1.display().to_string(), bad.display().to_string());
    let mut spec = f.spec(Kind::Chat);
    spec.session_repos = vec![
        ("repo".into(), f.repo.clone()),
        ("r1".into(), r1_str.clone()),
        ("bad".into(), bad_str.clone()),
    ];
    let repos: Vec<RepoInfo> = spec
        .session_repos
        .iter()
        .map(|(name, path)| RepoInfo {
            path: path.clone(),
            name: name.clone(),
            folder: path.clone(),
            worktree_of: None,
            read_only: false,
            held: false,
        })
        .collect();
    let s = cx
        .update(|cx| Session::open_scoped_with_plugins(spec, None, repos, Default::default(), cx));
    wait_for(cx, START, |cx| s.read(cx).state == State::Idle);

    let refs = |dir: &Path| {
        std::fs::read_dir(dir.join(".git/refs/detached/turns")).map_or(0, |d| d.count())
    };
    fn poll(cx: &mut TestAppContext, mut ready: impl FnMut() -> bool) -> bool {
        let limit = detached_core::testutil::scaled(Duration::from_secs(2));
        let start = std::time::Instant::now();
        while !ready() {
            if start.elapsed() >= limit {
                return false;
            }
            let tick = cx.executor().timer(Duration::from_millis(10));
            cx.foreground_executor().block_test(tick);
        }
        true
    }

    let lock = f.core.locks.get(Path::new(&f.repo));
    let guard = lock.lock().unwrap();
    s.update(cx, |s, cx| s.prompt("wait gate; say done".into(), cx));
    let concurrent_before = poll(cx, || refs(&r1) >= 1);
    let waited = s.read_with(cx, |s, _| s.turn.is_none());
    drop(guard);
    assert!(concurrent_before, "r1 should snapshot while repo is locked");
    assert!(waited, "prompt must wait until every snapshot finishes");

    wait_until(cx, |cx| s.read(cx).turn.is_some());
    s.read_with(cx, |s, _| {
        let starts: Vec<&str> = s
            .turn
            .as_ref()
            .unwrap()
            .starts
            .iter()
            .map(|(r, _)| r.as_str())
            .collect();
        assert!(starts.contains(&f.repo.as_str()), "{starts:?}");
        assert!(starts.contains(&r1_str.as_str()), "{starts:?}");
        assert!(
            s.items
                .iter()
                .any(|i| matches!(i, Item::Error(t) if t.contains("No snapshot of"))),
            "{:?}",
            s.items
        );
    });

    std::fs::write(r1.join("changed.txt"), "edited\n").unwrap();
    let guard = lock.lock().unwrap();
    std::fs::write(f.dir.path().join("claude-config/gate"), "").unwrap();
    let concurrent_after = poll(cx, || refs(&r1) >= 2);
    drop(guard);
    assert!(
        concurrent_after,
        "r1 should snapshot after turn while repo is locked"
    );
    wait_until(cx, |cx| s.read(cx).state == State::Idle);
    assert_eq!(said(&s, 0, cx), "done");
}

#[gpui::test]
fn an_unchanged_turn_skips_duplicate_refs_and_status_refreshes(cx: &mut TestAppContext) {
    use detached_core::git::runner::{Kind as Git, out};

    use crate::repo::Repo;

    let f = boot_fake(cx, Fake::Claude);
    let repo = Path::new(&f.repo);
    std::fs::create_dir_all(repo.join("docs")).unwrap();
    std::fs::write(
        repo.join("docs/INDEX.md"),
        "- docs/src.md — src — read when src changes.\n",
    )
    .unwrap();
    std::fs::write(
        repo.join("docs/src.md"),
        "---\ncovers:\n  - src\n---\n# src\n\n## Flow\nRuns.\n",
    )
    .unwrap();
    out(&f.core.env(), repo, &["add", "."], Git::Write).unwrap();
    out(&f.core.env(), repo, &["commit", "-qm", "docs"], Git::Write).unwrap();

    let r1 = f.dir.path().join("r1");
    Sandbox::copy_tree(repo, &r1);
    let r1_str = r1.display().to_string();
    api::snapshot(&f.core, &r1_str).unwrap();
    out(&f.core.env(), &r1, &["pack-refs", "--all"], Git::Write).unwrap();

    f.list(cx);
    let ws = cx.read(|cx| Workspace::get(cx).id().unwrap().to_owned());
    f.core.add_folder(Some(ws), r1_str.clone()).unwrap();
    cx.update(crate::invalidate::rescan);
    let ready = |cx: &App, p: &str| Repo::get(cx, p).is_some_and(|r| r.status().is_some());
    wait_until(cx, |cx| {
        !crate::invalidate::rescanning(cx) && ready(cx, &f.repo) && ready(cx, &r1_str)
    });

    let mut spec = f.spec(Kind::Chat);
    spec.session_repos = vec![
        ("repo".into(), f.repo.clone()),
        ("r1".into(), r1_str.clone()),
    ];
    let repos = cx.read(|cx| Workspace::get(cx).repos().to_vec());
    let s = cx
        .update(|cx| Session::open_scoped_with_plugins(spec, None, repos, Default::default(), cx));
    wait_for(cx, START, |cx| s.read(cx).state == State::Idle);
    cx.run_until_parked();

    let trace = f.dir.path().join("git.trace");
    let trace_str = trace.display().to_string();
    let mut env = f.core.env.write().unwrap();
    env.vars.push(("GIT_TRACE".into(), trace_str));
    drop(env);
    let gits = || -> Vec<String> {
        let bytes = std::fs::read(&trace).unwrap_or_default();
        String::from_utf8_lossy(&bytes)
            .lines()
            .filter_map(|l| l.split_once("built-in: ").map(|(_, c)| c.to_owned()))
            .collect()
    };
    let refs = |dir: &Path| {
        std::fs::read_dir(dir.join(".git/refs/detached/turns")).map_or(0, |d| d.count())
    };
    let count = |ran: &[String], cmd: &str| ran.iter().filter(|c| c.starts_with(cmd)).count();
    let status_events = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let seen = status_events.clone();
    let workspace = cx.read(Workspace::global);
    let _sub = cx.update(|cx| {
        cx.subscribe(&workspace, move |_, e: &crate::workspace::Event, _| {
            if let crate::workspace::Event::Status(path) = e {
                seen.borrow_mut().push(path.clone());
            }
        })
    });

    assert_eq!(turn(&s, "say just answering", cx), "just answering");
    wait_until(cx, |cx| {
        !crate::invalidate::status_loading(cx, &f.repo)
            && !crate::invalidate::status_loading(cx, &r1_str)
    });
    cx.run_until_parked();

    let ran = gits();
    let all = ran.join("\n");
    assert_eq!(refs(repo), 1, "unexpected end ref in repo:\n{all}");
    assert_eq!(refs(&r1), 1, "unexpected end ref in r1:\n{all}");
    assert!(
        status_events.borrow().is_empty(),
        "unchanged turn emitted status events: {:?}\n{all}",
        status_events.borrow()
    );
    assert_eq!(count(&ran, "git status"), 0, "ran git status:\n{all}");
    assert_eq!(count(&ran, "git diff"), 0, "ran git diff:\n{all}");
    assert_eq!(count(&ran, "git update-ref"), 2, "duplicate refs:\n{all}");
    assert_eq!(count(&ran, "git for-each-ref"), 1, "pruned:\n{all}");

    let before = ran.len();
    assert_eq!(turn(&s, "write src/a.rs fn a() {};say ok", cx), "ok");
    wait_until(cx, |cx| {
        !crate::invalidate::status_loading(cx, &f.repo)
            && !crate::invalidate::status_loading(cx, &r1_str)
            && !status_events.borrow().is_empty()
    });
    cx.run_until_parked();

    let ran = gits().split_off(before);
    let all = ran.join("\n");
    let key = |p: &str| cx.read(|cx| Workspace::get(cx).path_key(p).to_owned());
    let (repo_key, r1_key) = (key(&f.repo), key(&r1_str));
    let emitted: Vec<_> = status_events.borrow().iter().map(|p| key(p)).collect();
    assert!(emitted.contains(&repo_key), "{emitted:?}");
    assert!(!emitted.contains(&r1_key), "{emitted:?}");
    assert_eq!(refs(repo), 3, "edited repo end ref:\n{all}");
    assert_eq!(refs(&r1), 2, "untouched r1 gets start ref only:\n{all}");
    assert_eq!(count(&ran, "git status"), 1, "edited status:\n{all}");
    assert_eq!(count(&ran, "git update-ref"), 3, "edited refs:\n{all}");
    assert_eq!(count(&ran, "git for-each-ref"), 1, "r1 pruned:\n{all}");
    cx.read(|cx| {
        let w = Workspace::get(cx);
        let s = s.read(cx);
        let changed: Vec<_> = s
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Changes { repo, .. } => Some(w.path_key(repo)),
                _ => None,
            })
            .collect();
        assert_eq!(changed, [repo_key.as_str()]);
        assert!(
            s.items
                .iter()
                .any(|i| matches!(i, Item::Docs { repo, .. } if w.path_key(repo) == repo_key))
        );
    });
}
