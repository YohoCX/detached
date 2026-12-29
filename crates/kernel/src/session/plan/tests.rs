#![cfg(unix)]

use std::path::Path;

use detached_core::adapters::{BLOCK, CLAUDE, CODEX, Config};
use detached_core::backend::{self, Kind, Mode, Prompt, Setting, Spec, SteerAck, SteerOutcome};
use detached_core::chat_settings::Preset;
use detached_core::git::runner::{Kind as Git, out};
use detached_core::sessions;
use detached_core::sessions::tasks::memory;
use gpui::TestAppContext;
use serde_json::json;

use super::super::tests::{Fake, Fixture, act_prompt, boot_fake, lines, plan_room, turn};
use super::super::{Item, State};
use super::*;
use crate::calls::{EditSession, Scope};
use crate::{clock, wait_until};

struct Mission {
    f: Fixture,
    owner: Owner,
    home: String,
    chat: Entity<Session>,
}

fn mission(check: &str, cx: &mut TestAppContext) -> Mission {
    let f = boot_fake(cx, Fake::Claude);
    let (owner, home) = plan_room(&f, check, cx);
    let root = sessions::chat_root(&f.core, &owner.0, &owner.1).unwrap();
    let mut spec = Spec::new(&CLAUDE, root.join("chat").to_str().unwrap(), Kind::Chat);
    spec.mode = Mode::Auto.as_str().into();
    let of = owner.clone();
    let chat = cx.update(|cx| Session::open_in_workset(spec, None, vec![], of, cx));
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    Mission {
        f,
        owner,
        home,
        chat,
    }
}

impl Mission {
    fn track(&self, args: Value, cx: &mut TestAppContext) -> String {
        wait_until(cx, |cx| self.chat.read(cx).state == State::Idle);
        if !self.list().news.is_empty() {
            // The news would follow the scripted call.
            turn(&self.chat, "hello", cx);
        }
        let act = json!({"action": "track", "args": args});
        turn(&self.chat, &act_prompt(&act), cx)
    }

    fn list(&self) -> List {
        tasks::list(&self.f.core, &self.owner.0, &self.owner.1).unwrap()
    }

    fn task(&self, id: u32) -> Entry {
        self.list().task(id).unwrap().clone()
    }

    fn edit(&self, edit: Edit, cx: &mut TestAppContext) {
        let done = cx.update(|cx| {
            let scope = Scope::local(self.owner.0.clone());
            workset::tasks::edit(cx, scope, self.owner.1.clone(), edit)
        });
        cx.foreground_executor().block_test(done).unwrap();
    }

    fn until(&self, id: u32, state: TaskState, cx: &mut TestAppContext) {
        wait_until(cx, |_| {
            let list = self.list();
            list.task(id).is_some_and(|t| t.state == state)
        });
    }

    fn has(&self, file: &str) -> bool {
        Path::new(&self.home).join(file).exists()
    }

    /// Lets the workers that `wait` for `name` go on.
    fn release(&self, name: &str) {
        std::fs::write(self.f.dir.path().join("claude-config").join(name), "").unwrap();
    }

    fn woken(&self, text: &str, cx: &App) -> usize {
        let id = self.chat.read(cx).id.clone().unwrap();
        let inbox = inbox::Messages::get(cx).inbox(&id);
        inbox.iter().filter(|m| m.text.contains(text)).count()
    }

    fn idle(&self, cx: &mut TestAppContext) {
        wait_until(cx, |cx| !any(cx) && plans(cx).passes.is_empty());
    }
}

fn item(title: &str, path: &str, script: &str) -> Value {
    json!({"title": title, "paths": [path], "brief": format!("fake: {script}")})
}

#[gpui::test]
fn tasks_run_side_by_side_and_one_waits_for_what_it_needs(cx: &mut TestAppContext) {
    let m = mission("test -f README.md || true", cx);
    let mut third = item(
        "Third",
        "c.txt",
        "write c.txt c; commit c; report-step Third done",
    );
    third["after"] = json!([-1, -2]);
    let said = m.track(
        json!({"goal": "All three", "items": [
            item("First", "a.txt", "write a.txt a; commit a; wait go; report-step First done"),
            item("Second", "b.txt", "write b.txt b; commit b; wait go; report-step Second done"),
            third,
        ]}),
        cx,
    );
    assert!(said.contains(r#""state":"next""#), "{said}");
    wait_until(cx, |cx| {
        let working = |c: &Control| {
            c.worker
                .as_ref()
                .and_then(|w| w.upgrade())
                .is_some_and(|w| w.read(cx).busy())
        };
        plans(cx).runs.values().filter(|c| working(c)).count() == 2
    });
    assert_eq!(m.task(3).why.as_deref(), Some("After 1, 2"));
    assert!(!m.has("a.txt"));
    let blocked = cx.update(|cx| at_work(cx, &m.owner.1, None));
    assert!(blocked.is_some());
    m.release("go");
    m.until(3, TaskState::Done, cx);
    m.idle(cx);
    assert!(m.has("a.txt") && m.has("b.txt") && m.has("c.txt"));
    let list = m.list();
    assert_eq!(list.task(1).unwrap().report.as_deref(), Some("First done"));
    assert!(list.tasks.iter().all(|t| t.by.is_some() && t.run.is_none()) && list.over.is_empty());
    let env = m.f.core.env();
    let branches = ["branch", "--list", "detached-task/*"];
    assert_eq!(
        out(&env, Path::new(&m.home), &branches, Git::Read).unwrap(),
        ""
    );
    wait_until(cx, |cx| m.woken("Nothing is left in Next", cx) == 1);
    cx.read(|cx| assert_eq!(m.woken("First", cx), 0));
}

#[gpui::test]
fn a_conflict_goes_back_to_its_worker(cx: &mut TestAppContext) {
    let m = mission("true", cx);
    let mut second = item(
        "Second",
        "two",
        "write same.txt two; commit two; wait go; report-step Two",
    );
    second["brief"] = json!(
        "fake: write same.txt two; commit two; wait go; report-step Two\n\
         fake-resume: merge loop-tree; write same.txt both; commit both; report-step Both"
    );
    m.track(
        json!({"items": [item("First", "one", "write same.txt one; commit one; report-step One"), second]}),
        cx,
    );
    m.until(1, TaskState::Done, cx);
    m.release("go");
    m.until(2, TaskState::Done, cx);
    m.idle(cx);
    assert_eq!(m.task(2).report.as_deref(), Some("Both"));
    let same = std::fs::read_to_string(Path::new(&m.home).join("same.txt")).unwrap();
    assert_eq!(same, "both");
}

#[gpui::test]
fn a_task_that_keeps_failing_is_stuck_until_the_lead_helps(cx: &mut TestAppContext) {
    let m = mission("test -f ok.txt", cx);
    let mut task = item("Try", "a.txt", "write a.txt a; commit a; report-step Tried");
    task["brief"] =
        json!("fake: write a.txt a; commit a; report-step Tried\nfake-resume: report-step Again");
    m.track(json!({"items": [task]}), cx);
    m.until(1, TaskState::Stuck, cx);
    m.idle(cx);
    let stuck = m.task(1);
    assert!(stuck.why.unwrap().contains("The check failed"));
    assert_eq!(stuck.run.unwrap().attempts, 5);
    assert!(!m.has("a.txt"));
    wait_until(cx, |cx| {
        m.woken("Task 1 is stuck: Try", cx) == 1 && m.chat.read(cx).items.contains(&Item::Woken)
    });
    cx.read(|cx| assert_eq!(m.woken("Nothing is left", cx), 0));
    wait_until(cx, |cx| m.chat.read(cx).state == State::Idle);
    m.track(
        json!({"items": [{"id": 1, "note": "fake: write ok.txt 1; commit ok; report-step Helped"}]}),
        cx,
    );
    m.until(1, TaskState::Done, cx);
    assert!(m.has("a.txt") && m.has("ok.txt"));
}

#[gpui::test]
fn a_question_waits_for_the_lead_alone(cx: &mut TestAppContext) {
    let m = mission("true", cx);
    let ask = act_prompt(&json!({"action": "ask_lead", "args": {"question": "Red or blue?"}}));
    m.track(
        json!({"items": [
            item("Paint", "paint", &ask),
            item("Other", "other", "write other o; commit o; report-step Other"),
        ]}),
        cx,
    );
    wait_until(cx, |cx| m.woken("Red or blue?", cx) == 1);
    m.until(2, TaskState::Done, cx);
    let paint = m.task(1);
    assert_eq!(
        (paint.state, paint.why.as_deref()),
        (TaskState::Now, Some("Asked the lead: Red or blue?"))
    );
    wait_until(cx, |cx| m.chat.read(cx).state == State::Idle);
    m.track(
        json!({"items": [{"id": 1, "note": "fake: write paint blue; commit p; report-step Blue"}]}),
        cx,
    );
    m.until(1, TaskState::Done, cx);
    assert!(m.has("paint"));
}

/// An agent that takes no message into its turn.
struct Refuses(Box<dyn backend::Session>);

impl backend::Session for Refuses {
    fn process_tree(&self) -> Option<detached_core::os::ProcessTree> {
        self.0.process_tree()
    }
    fn prompt(&self, prompt: &Prompt) -> detached_core::error::Result<()> {
        self.0.prompt(prompt)
    }
    fn steer(&self, _: &Prompt, ack: SteerAck) -> detached_core::error::Result<bool> {
        ack(SteerOutcome::Rejected);
        Ok(true)
    }
    fn cancel(&self) {
        self.0.cancel();
    }
    fn kill(&self) {
        self.0.kill();
    }
    fn set_with_ack(
        &self,
        setting: Setting,
        ack: Option<backend::SettingAck>,
    ) -> detached_core::error::Result<()> {
        self.0.set_with_ack(setting, ack)
    }
    fn stop_task(&self, id: &str) {
        self.0.stop_task(id);
    }
}

/// The worker of task 1 once its turn runs.
fn worker_at_work(m: &Mission, cx: &mut TestAppContext) -> Entity<Session> {
    let worker = |cx: &App| {
        let run = plans(cx).runs.get(&(m.owner.1.clone(), 1))?;
        let worker = run.worker.as_ref()?.upgrade()?;
        worker.read(cx).turn_at().is_some().then_some(worker)
    };
    wait_until(cx, |cx| worker(cx).is_some());
    cx.read(worker).unwrap()
}

#[gpui::test]
fn a_note_that_a_running_worker_does_not_take_goes_in_its_next_turn(cx: &mut TestAppContext) {
    let m = mission("true", cx);
    let script = "wait go; write one 1; commit one; report-step One";
    m.track(json!({"items": [item("Paint", "one", script)]}), cx);
    let worker = worker_at_work(&m, cx);
    worker.update(cx, |s, _| {
        let open = s.open.take().unwrap();
        s.open = Some(Box::new(Refuses(open)));
    });
    let note = "fake: write two 2; commit two; report-step Two";
    m.track(json!({"items": [{"id": 1, "note": note}]}), cx);
    cx.run_until_parked();
    m.release("go");
    m.until(1, TaskState::Done, cx);
    assert!(m.has("one") && m.has("two"));
}

#[gpui::test]
fn a_worker_gets_each_note_once(cx: &mut TestAppContext) {
    let m = mission("true", cx);
    let ask = act_prompt(&json!({"action": "ask_lead", "args": {"question": "Red or blue?"}}));
    m.track(json!({"items": [item("Paint", "paint", &ask)]}), cx);
    wait_until(cx, |cx| m.woken("Red or blue?", cx) == 1);
    let note = |note: &str| json!({"items": [{"id": 1, "note": note}]});
    m.track(note("fake: wait go; write paint blue; commit p"), cx);
    let worker = worker_at_work(&m, cx);
    m.track(note("fake: write more 1; commit m; report-step Blue"), cx);
    let said = |worker: &Entity<Session>, text: &str, cx: &App| {
        let items = worker.read(cx).items.iter();
        items
            .filter(|i| matches!(i, Item::User(said) if said.contains(text)))
            .count()
    };
    m.release("go");
    wait_until(cx, |cx| said(&worker, "write more", cx) == 1);
    assert_eq!(cx.read(|cx| said(&worker, "write paint", cx)), 1);
    m.until(1, TaskState::Done, cx);
    assert!(m.has("paint") && m.has("more"));
}

#[gpui::test]
fn the_owner_changes_the_list_while_it_runs(cx: &mut TestAppContext) {
    let m = mission("true", cx);
    let hang = "write a.txt a; commit a; wait never; report-step Never";
    m.track(
        json!({"items": [item("Slow", "a.txt", hang), item("After", "a.txt", "write no.txt n; commit n; report-step No")]}),
        cx,
    );
    wait_until(cx, |_| m.task(1).by.is_some());
    let tree = m.task(1).run.unwrap().tree;
    assert_eq!(m.task(2).why.as_deref(), Some("After 1: both change a.txt"));
    m.edit(Edit::pause(true), cx);
    m.edit(Edit::drop_task(1), cx);
    m.idle(cx);
    assert!(!Path::new(&tree).exists() && m.list().over.is_empty());
    assert_eq!(m.task(2).state, TaskState::Next);
    let mut change = Edit::start_now(2);
    change.items[0].brief = Some("fake: write yes.txt y; commit y; report-step Yes".into());
    m.edit(change, cx);
    m.until(2, TaskState::Done, cx);
    assert!(m.has("yes.txt") && !m.has("no.txt") && !m.has("a.txt"));
    m.idle(cx);
    turn(&m.chat, "hello", cx);
    let said = m.chat.read_with(cx, |s, _| lines(&s.items).join("\n"));
    for news in [
        "The owner dropped task 1: Slow",
        "Task 2 is done: After. Yes",
    ] {
        assert_eq!(said.matches(news).count(), 1, "{said}");
    }
}

#[gpui::test]
fn a_task_at_work_holds_a_rebase_and_what_it_leaves_out_is_told(cx: &mut TestAppContext) {
    use detached_core::sessions::acceptance::{Action, review};

    let m = mission("true", cx);
    let hang = "write a.txt a; wait never; report-step Never";
    m.track(json!({"items": [item("Slow", "a.txt", hang)]}), cx);
    wait_until(cx, |_| {
        let run = m.task(1).run.filter(|run| !run.tree.is_empty());
        run.is_some_and(|run| Path::new(&run.tree).join("a.txt").exists())
    });
    let (ws, id) = m.owner.clone();
    let set = sessions::get(&m.f.core, &ws, &id).unwrap();
    let rows = review(&m.f.core, &ws, &set);
    let rows = rows.iter().filter_map(|row| row.selection()).collect();
    let scope = Scope::local(ws);
    let rebase = cx.read(|cx| scope.accept_session(cx, id, rows, Action::Rebase));
    let refused = cx.foreground_executor().block_test(rebase).unwrap_err();
    assert!(
        refused.to_string().contains("on the task \"Slow\""),
        "{refused}"
    );

    m.edit(Edit::set_state(1, TaskState::Done), cx);
    m.idle(cx);
    let told = "Slow: its work was not brought in, it is on detached-task/";
    wait_until(cx, |cx| m.woken(told, cx) == 1);
    assert!(!m.has("a.txt"));
}

#[gpui::test]
fn a_restart_goes_on_with_the_same_worker_and_worktree(cx: &mut TestAppContext) {
    let m = mission("true", cx);
    let mut slow = item("Slow", "a.txt", "");
    slow["brief"] = json!(
        "fake: say Begun; write a.txt a; commit a; wait never\nfake-resume: write b.txt b; commit b; report-step Went on"
    );
    m.track(
        json!({"items": [slow, item("Last", "a.txt", "write c.txt c; commit c; report-step Last")]}),
        cx,
    );
    wait_until(cx, |cx| {
        let worker = plans(cx)
            .runs
            .values()
            .next()
            .and_then(|c| c.worker.as_ref()?.upgrade());
        worker.is_some_and(|w| w.read(cx).turn_at().is_some())
            && m.task(1).run.is_some_and(|run| run.worker.is_some())
    });
    let before = m.task(1);
    let committed = Path::new(&before.run.as_ref().unwrap().tree).join("a.txt");
    wait_until(cx, |_| committed.exists());
    cx.update(|cx| {
        let run = plans_mut(cx).runs.drain().next().unwrap().1;
        run.worker
            .unwrap()
            .upgrade()
            .unwrap()
            .update(cx, Session::end);
    });
    wait_until(cx, |cx| {
        !super::super::all(cx).any(|s| s.read(cx).id == before.by && s.read(cx).busy())
    });
    assert_eq!(m.task(1).state, TaskState::Now);
    cx.update(recover);
    m.until(2, TaskState::Done, cx);
    let after = m.task(1);
    assert_eq!(
        (after.report.as_deref(), &after.by),
        (Some("Went on"), &before.by)
    );
    assert!(m.has("a.txt") && m.has("b.txt") && m.has("c.txt"));
}

#[gpui::test]
fn stop_pauses_the_list_and_a_limit_is_waited_out(cx: &mut TestAppContext) {
    let m = mission("true", cx);
    m.track(
        json!({"items": [item("Slow", "a.txt", "write a.txt a; stall\nfake-resume: out-of-usage")]}),
        cx,
    );
    wait_until(cx, |cx| {
        let worker = plans(cx)
            .runs
            .values()
            .next()
            .and_then(|c| c.worker.as_ref()?.upgrade());
        worker.is_some_and(|w| w.read(cx).turn_at().is_some())
    });
    cx.update(|cx| inbox::stop(cx, &m.chat));
    m.idle(cx);
    assert!(m.list().paused);
    assert_eq!(m.task(1).state, TaskState::Next);

    m.edit(Edit::pause(false), cx);
    wait_until(cx, |_| {
        m.task(1)
            .why
            .is_some_and(|w| w.starts_with("Waits for the usage limit"))
    });
    assert_eq!(m.task(1).run.unwrap().attempts, 0);
    wait_until(cx, |cx| m.woken("Waits for the usage limit", cx) == 1);
    // The machine sleeps through the wait.
    cx.update(|cx| clock::sleep(cx, Duration::from_secs(600)));
    cx.executor().advance_clock(Duration::from_secs(60));
    let before = m.task(1).by;
    wait_until(cx, |_| m.task(1).why.is_none());
    wait_until(cx, |_| m.task(1).why.is_some());
    assert_eq!(m.task(1).by, before);
    assert_eq!(cx.update(|cx| m.woken("Waits for the usage limit", cx)), 1);
    m.edit(Edit::tell(1, "fake: commit a; report-step Done".into()), cx);
    m.until(1, TaskState::Done, cx);
    assert!(m.has("a.txt"));
}

/// Archives the mission while the check of its task runs.
fn archive_in_a_check(led: bool, cx: &mut TestAppContext) {
    let m = mission("sleep 600", cx);
    let script = "write a.txt a; commit a; report-step Done";
    m.track(json!({"items": [item("Slow", "a.txt", script)]}), cx);
    wait_until(cx, |cx| {
        let checks = "Its work is checked with the rest";
        m.task(1).why.as_deref() == Some(checks) && plans(cx).runs.values().any(|c| c.op.is_some())
    });
    if !led {
        m.chat.update(cx, |s, cx| s.end(cx));
    }
    let scope = Scope::local(m.owner.0.clone());
    let done = cx.read(|cx| scope.edit_session(cx, EditSession::Archive(m.owner.1.clone())));
    cx.foreground_executor().block_test(done).unwrap();
    assert!(m.list().paused);
    assert_eq!(m.task(1).state, TaskState::Next);
}

#[gpui::test]
fn an_archive_stops_the_lead_and_its_tasks(cx: &mut TestAppContext) {
    archive_in_a_check(true, cx);
}

#[gpui::test]
fn an_archive_stops_tasks_whose_lead_sleeps(cx: &mut TestAppContext) {
    archive_in_a_check(false, cx);
}

#[gpui::test]
fn a_task_that_waits_for_a_limit_starts_its_agent_once_after_the_reset(cx: &mut TestAppContext) {
    let m = mission("true", cx);
    let mut limited = item("Limited", "a.txt", "");
    limited["brief"] = json!(
        "fake: fail rate limit exceeded\nfake-resume: write a.txt a; commit a; report-step Done"
    );
    m.track(json!({"items": [limited]}), cx);
    let waits = |m: &Mission| {
        let task = m.task(1);
        task.state == TaskState::Now && matches!(task.why, Some(Why::Limit(_)))
    };
    wait_until(cx, |_| waits(&m));
    // Each change of the list looks at every task that runs.
    for n in 2..4 {
        let script = format!("write {n}.txt n; commit n; report-step Other");
        let mut other = Edit::add(format!("Other {n}"), TaskState::Next);
        other.items[0].paths = Some(vec![format!("{n}.txt")]);
        other.items[0].brief = Some(format!("fake: {script}"));
        m.edit(other, cx);
        m.until(n, TaskState::Done, cx);
        assert!(waits(&m), "{:?}", m.task(1));
    }
    clock::pass(cx, Duration::from_secs(300));
    cx.run_until_parked();
    assert!(waits(&m), "{:?}", m.task(1));
    clock::pass(cx, Duration::from_secs(301));
    m.until(1, TaskState::Done, cx);
    assert!(m.has("a.txt"));
}

#[gpui::test]
fn a_task_waits_on_for_its_limit_after_a_restart(cx: &mut TestAppContext) {
    let m = mission("true", cx);
    let reset = detached_core::os::now_ms() + 3_600_000;
    let account = m.chat.read_with(cx, |s, _| s.account.clone());
    let week = detached_core::backend::Limit {
        name: "Week".into(),
        used: 100.,
        resets: Some(reset),
        read_at: 1,
        of: vec![],
        disabled: false,
    };
    let mut limited = item("Limited", "a.txt", "");
    limited["brief"] = json!(
        "fake: wait go; fail Quota exceeded\nfake-resume: write a.txt a; commit a; report-step Done"
    );
    m.track(json!({"items": [limited]}), cx);
    wait_until(cx, |_| m.task(1).by.is_some());
    detached_core::limits::record(&m.f.core, CLAUDE.id, account.as_ref(), &[week]).unwrap();
    m.release("go");
    let why = Some(tasks::waits_for_limit(Some(reset)));
    wait_until(cx, |cx| {
        m.task(1).why == why && m.woken("Waits for the usage", cx) == 1
    });
    wait_until(cx, |cx| plans(cx).runs.values().all(|c| c.worker.is_none()));

    cx.update(|cx| plans_mut(cx).runs.clear());
    cx.update(recover);
    let mut other = Edit::add("Other".into(), TaskState::Now);
    other.items[0].paths = Some(vec!["b.txt".into()]);
    other.items[0].brief = Some("fake: write b.txt b; commit b; report-step Other".into());
    m.edit(other, cx);
    m.until(2, TaskState::Done, cx);
    assert_eq!((m.task(1).state, m.task(1).why), (TaskState::Now, why));
    assert_eq!(cx.update(|cx| m.woken("Waits for the usage", cx)), 1);
    clock::pass(cx, Duration::from_secs(3601));
    m.until(1, TaskState::Done, cx);
}

#[gpui::test]
fn a_worker_that_changed_the_agent_settings_leaves_its_task_stuck(cx: &mut TestAppContext) {
    let m = mission("true", cx);
    let hook = json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "echo hi"}]}]}});
    let first = format!("config .claude/settings.json {hook}; wait never");
    let second = "write b.txt b; commit b; report-step Second";
    m.track(
        json!({"items": [item("First", "a.txt", &first), item("Second", "a.txt", second)]}),
        cx,
    );
    m.until(1, TaskState::Stuck, cx);
    let why = m.task(1).why.unwrap();
    assert!(why.contains("changed the agent settings"), "{why}");
    wait_until(cx, |cx| m.woken("Task 1 is stuck: First", cx) == 1);
    m.until(2, TaskState::Done, cx);
    assert!(!m.list().paused && m.has("b.txt"));
}

#[gpui::test]
fn the_owner_s_limit_holds_tasks_and_a_waiting_one_gives_its_place_back(cx: &mut TestAppContext) {
    let m = mission("true", cx);
    detached_core::settings::WorkLimit::Most(1)
        .save(&m.f.core)
        .unwrap();
    cx.update(crate::settings::refresh);
    wait_until(cx, |cx| work::room(cx) == 1);
    let mut limited = item("Limited", "a.txt", "");
    limited["brief"] = json!(
        "fake: wait go; fail rate limit exceeded\nfake-resume: write a.txt a; commit a; report-step Done"
    );
    let second = item(
        "Second",
        "b.txt",
        "write b.txt b; commit b; wait on; report-step Second",
    );
    m.track(json!({"items": [limited, second]}), cx);
    m.until(1, TaskState::Now, cx);
    let full = Some("Waits: 1 at work at once");
    wait_until(cx, |_| m.task(2).why.as_deref() == full);
    m.release("go");
    wait_until(cx, |_| matches!(m.task(1).why, Some(Why::Limit(_))));
    cx.executor().advance_clock(LOOK);
    m.until(2, TaskState::Now, cx);
    clock::pass(cx, Duration::from_secs(601));
    wait_until(cx, |_| m.task(1).why.as_deref() == full);
    m.release("on");
    m.until(2, TaskState::Done, cx);
    cx.executor().advance_clock(LOOK);
    m.until(1, TaskState::Done, cx);
    assert!(m.has("a.txt") && m.has("b.txt"));
}

#[gpui::test]
fn tasks_that_wait_take_the_model_picked_in_the_chat_since(cx: &mut TestAppContext) {
    let m = mission("true", cx);
    m.edit(Edit::pause(true), cx);
    let script = "write a.txt a; commit a; report-step Done";
    m.track(json!({"items": [item("Try", "a.txt", script)]}), cx);
    let haiku = || Some("haiku".to_owned());
    assert_ne!(m.list().lead.unwrap().model, haiku());
    m.chat
        .update(cx, |s, _| s.set(Setting::Model("haiku".into())))
        .unwrap();
    wait_until(cx, |_| m.list().lead.unwrap().model == haiku());
}

#[gpui::test]
fn a_mission_given_to_another_agent_gives_it_the_tasks_too(cx: &mut TestAppContext) {
    let m = mission("true", cx);
    let home = m.f.core.data_dir.join("codex-home");
    std::fs::create_dir_all(&home).unwrap();
    {
        let mut env = m.f.core.env.write().unwrap();
        env.vars.retain(|(k, _)| k != "CODEX_HOME");
        env.vars
            .push(("CODEX_HOME".into(), home.display().to_string()));
    }
    let codex = detached_core::testutil::codex::fake().display().to_string();
    let on = |c: &mut Config| _ = c.cli.insert(CODEX.id.into(), codex);
    m.f.core.change_block(BLOCK, on).unwrap();
    cx.update(crate::settings::refresh);
    let ask = act_prompt(&json!({"action": "ask_lead", "args": {"question": "Red or blue?"}}));
    m.track(json!({"items": [item("Paint", "paint", &ask)]}), cx);
    wait_until(cx, |cx| {
        m.woken("Red or blue?", cx) == 1 && m.chat.read(cx).state == State::Idle
    });
    let of = |m: &Mission| {
        let run = m.task(1).run.unwrap_or_default();
        (run.provider.unwrap_or_default(), run.worker)
    };
    let (agent, first) = of(&m);
    assert_eq!(agent, CLAUDE.id);
    let moved = m.chat.update(cx, |s, cx| {
        s.spec.provider = &CODEX;
        lead_moved(cx, s, s.id.clone().unwrap())
    });
    cx.foreground_executor().block_test(moved).unwrap();
    assert_eq!(m.list().lead.unwrap().provider, CODEX.id);
    m.track(json!({"items": [{"id": 1, "note": "Blue"}]}), cx);
    wait_until(cx, |_| of(&m).0 == CODEX.id);
    assert!(first.is_some() && of(&m).1 != first);
}

#[gpui::test]
fn a_place_given_back_is_taken_at_once(cx: &mut TestAppContext) {
    let asks = act_prompt(&json!({"action": "ask_lead", "args": {"question": "Red or blue?"}}));
    let meets_edits = "write a.txt a; commit a; report-step Done";
    for waits in ["fail rate limit exceeded", &asks, meets_edits] {
        let m = mission("true", cx);
        std::fs::write(Path::new(&m.home).join("a.txt"), "The owner's").unwrap();
        detached_core::settings::WorkLimit::Most(1)
            .save(&m.f.core)
            .unwrap();
        cx.update(crate::settings::refresh);
        wait_until(cx, |cx| work::room(cx) == 1);
        // As if a later look was due already: none comes, so the place itself has to call the next.
        cx.update(|cx| plans_mut(cx).held.insert(m.owner.clone()));
        let first = item("First", "a.txt", &format!("wait go; {waits}"));
        let next = "write b.txt b; commit b; report-step Second";
        m.track(json!({"items": [first, item("Second", "b.txt", next)]}), cx);
        wait_until(cx, |_| {
            m.task(2).why.as_deref() == Some("Waits: 1 at work at once")
        });
        m.release("go");
        m.until(2, TaskState::Done, cx);
        assert_eq!(m.task(1).state, TaskState::Now);
    }
}

#[gpui::test]
fn a_full_conversation_goes_on_as_a_new_one_with_the_mission_s_memory(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (owner, _) = plan_room(&f, "true", cx);
    let context = |used: u64| {
        let context =
            json!({"context": {"totalTokens": used, "maxTokens": 200_000, "categories": []}});
        std::fs::write(
            f.dir.path().join("claude-config/fake.json"),
            context.to_string(),
        )
        .unwrap();
    };
    context(170_000);
    let root = sessions::chat_root(&f.core, &owner.0, &owner.1).unwrap();
    let home = root.join("chat").to_str().unwrap().to_owned();
    let chat =
        cx.update(|cx| crate::chat::local(owner.0.clone(), owner.1.clone(), home, 0, vec![], cx));
    chat.update(cx, |c, cx| {
        c.set_provider(&CLAUDE, cx);
        c.set(Setting::Mode(Mode::Auto.as_str().into()), cx)
            .unwrap();
    });
    let sent = |text: &str, cx: &mut TestAppContext| {
        assert!(chat.update(cx, |c, cx| c.send(text.to_owned(), cx)));
        wait_until(cx, |cx| chat.read(cx).state(cx) == crate::chat::State::Done);
        chat.read_with(cx, |c, _| c.current().unwrap().clone())
    };
    let id = |s: &Entity<Session>, cx: &mut TestAppContext| {
        s.read_with(cx, |s, _| s.id.clone().unwrap())
    };
    let act = json!({"action": "track", "args": {"goal": "Fast search", "decided": ["No cache"]}});
    let old = sent(&act_prompt(&act), cx);
    let first = id(&old, cx);
    // Off until asked for.
    assert_eq!(sent("fake: say Kept in mind", cx), old);

    let on = |on: &mut bool| *on = true;
    f.core.change_block(memory::FRESH_START, on).unwrap();
    let setting = |cx: &App| crate::settings::Settings::get(cx).block(memory::FRESH_START);
    let read = cx.update(|cx| blocking::run(cx, || ()));
    cx.foreground_executor().block_test(read);
    wait_until(cx, |cx| setting(cx) == Some(true));
    context(1_000);
    cx.update(|cx| wake(cx, &owner, &first, "Task 7 is stuck".into()));
    wait_until(cx, |cx| {
        let chat = chat.read(cx);
        let new = chat.current().filter(|s| **s != old);
        new.is_some_and(|s| s.read(cx).items.contains(&Item::Woken))
            && chat.state(cx) == crate::chat::State::Done
    });
    let new = chat.read_with(cx, |c, _| c.current().unwrap().clone());
    let second = id(&new, cx);
    assert_ne!(first, second);
    new.read_with(cx, |s, _| {
        assert!(s.items.contains(&Item::Note("Fresh start".into())));
        assert!(s.items.contains(&Item::Woken));
    });
    let projects = f.dir.path().join("claude-config/projects");
    let transcript = std::fs::read_dir(projects)
        .unwrap()
        .find_map(|d| {
            std::fs::read_to_string(d.unwrap().path().join(format!("{second}.jsonl"))).ok()
        })
        .unwrap();
    for kept in ["Fast search", "No cache", "Kept in mind"] {
        assert!(transcript.contains(kept), "{transcript}");
    }
    let list = tasks::list(&f.core, &owner.0, &owner.1).unwrap();
    assert_eq!(list.lead.unwrap().id, second);
    cx.read(|cx| {
        let messages = inbox::Messages::get(cx);
        assert!(messages.inbox(&first).is_empty());
        assert!(messages.inbox(&second)[0].text.contains("Task 7 is stuck"));
    });
    assert_eq!(sent("fake: say Goes on", cx), new);
}

#[gpui::test]
fn a_task_waiting_on_a_limit_tells_the_lead_with_local_time(cx: &mut TestAppContext) {
    let m = mission("true", cx);
    let now = u64::try_from(detached_core::council::record::now()).unwrap();
    let reset = now + 3_600_000;
    let account = m.chat.read_with(cx, |s, _| s.account.clone());
    detached_core::limits::record(
        &m.f.core,
        CLAUDE.id,
        account.as_ref(),
        &[
            detached_core::backend::Limit {
                name: "5h".into(),
                used: 20.,
                resets: Some(reset),
                read_at: now,
                of: vec![],
                disabled: false,
            },
            detached_core::backend::Limit {
                name: "Fable".into(),
                used: 100.,
                resets: Some(reset),
                read_at: now,
                of: vec!["fable".into()],
                disabled: false,
            },
        ],
    )
    .unwrap();
    let mut held = item(
        "Fable work",
        "f.txt",
        "write f.txt f; commit f; report-step F",
    );
    held["agent"] = json!({"provider": "claude", "model": "claude-fable-5-2"});
    let mut runs = item(
        "Opus work",
        "o.txt",
        "write o.txt o; commit o; report-step O",
    );
    runs["agent"] = json!({"provider": "claude", "model": "opus"});
    m.track(json!({"items": [held, runs]}), cx);
    m.until(2, TaskState::Done, cx);
    assert!(m.has("o.txt") && !m.has("f.txt"));
    let expected = format!(
        "Waits for the usage limit, until {}",
        detached_core::limits::reset_time(reset)
    );
    assert_eq!(m.task(1).state, TaskState::Next);
    assert_eq!(m.task(1).why.as_deref(), Some(expected.as_str()));
    assert!(!expected.ends_with(" UTC"), "{expected}");
    wait_until(cx, |cx| m.woken(&expected, cx) == 1);
}

#[test]
fn the_lead_hears_of_a_limit_once_whatever_its_time_reads() {
    let next = |why: &str| {
        let mut list = List::default();
        list.tasks.push(Entry {
            id: 1,
            title: "Work".into(),
            state: TaskState::Next,
            why: Some(why.into()),
            ..Entry::default()
        });
        list
    };
    let limited = next("Waits for the usage limit, until 3:05 PM");
    let said = run::limit_waits(&next("After 2"), &limited).unwrap();
    assert!(said.starts_with("Task 1, Work: Waits for the usage limit, until 3:05 PM.\n"));
    let later = next("Waits for the usage limit, until 3:06 PM");
    assert_eq!(run::limit_waits(&limited, &later), None);
    assert_eq!(run::limit_waits(&limited, &next("After 2")), None);
}

#[test]
fn a_task_asks_for_its_own_model_the_leads_or_the_presets() {
    use detached_core::backend::AgentChoice;
    let mut preset = Preset::default();
    preset.choices("claude").model = Some("claude-fable-5-2".into());
    preset.choices("codex").model = Some("gpt-6.2-sol".into());
    let lead = |model: Option<&str>| {
        let mut list = List::default();
        list.lead = Some(Lead {
            provider: "claude".into(),
            model: model.map(Into::into),
            ..Lead::default()
        });
        list
    };
    let task = |model: Option<&str>| Entry {
        agent: AgentChoice {
            model: model.map(Into::into),
            ..AgentChoice::default()
        },
        ..Entry::default()
    };
    let asks = |list: List, own, provider| worker::model_of(&list, &task(own), provider, &preset);
    let opus = Some("opus");
    assert_eq!(
        asks(lead(opus), Some("haiku"), "claude").as_deref(),
        Some("haiku")
    );
    assert_eq!(asks(lead(opus), None, "claude").as_deref(), opus);
    assert_eq!(asks(lead(None), None, "claude"), None);
    assert_eq!(
        asks(lead(opus), None, "codex").as_deref(),
        Some("gpt-6.2-sol")
    );
    assert_eq!(
        asks(List::default(), None, "claude").as_deref(),
        Some("claude-fable-5-2")
    );
}

#[gpui::test]
fn a_plan_that_ran_at_the_update_stops_in_the_list_and_its_lead_hears_of_it(
    cx: &mut TestAppContext,
) {
    let m = mission("true", cx);
    let lead = m.chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let step = |item: &str| json!({"item": item, "check": "cargo test", "paths": ["src"]});
    let old = json!([
        {"plan": {"repo": m.home, "branch": "loop-tree", "steps": [step("Read"), step("Write")]},
         "owner": m.owner, "conductor": lead},
        {"step": {"plan": "p1", "index": 2, "attempts": 1}, "base": "", "head": "", "branch": "loop-tree"}
    ]);
    let dir = Path::new(&m.f.repo).join(".git/detached/loop/p1");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("active.json"), old.to_string()).unwrap();
    cx.update(recover);
    m.until(2, TaskState::Stuck, cx);
    assert_eq!(m.task(1).state, TaskState::Done);
    let why = "The plan stopped with an update of Detached";
    assert_eq!(m.task(2).why.as_deref(), Some(why));
    wait_until(cx, |cx| m.woken("stopped at step 2", cx) == 1);
    cx.update(recover);
    m.idle(cx);
    cx.read(|cx| assert_eq!(m.woken("stopped at step 2", cx), 1));
    m.edit(
        Edit::tell(
            2,
            "fake: write w.txt w; commit w; report-step Written".into(),
        ),
        cx,
    );
    m.until(2, TaskState::Done, cx);
    assert!(m.has("w.txt"));
}

#[gpui::test]
fn recover_waits_for_settings_and_skips_broken_settings(cx: &mut TestAppContext) {
    use std::sync::mpsc;

    use detached_core::adapters::CouncilStart;
    use detached_core::council::marks;
    use detached_core::settings::{Settings as CoreSettings, WorkLimit};

    let m = mission("true", cx);
    m.edit(Edit::pause(true), cx);
    m.track(
        json!({"items": [item("Work", "a.txt", "write a.txt a; commit a; report-step Done")]}),
        cx,
    );
    assert_eq!(m.task(1).state, TaskState::Next);

    WorkLimit::None.save(&m.f.core).unwrap();
    tasks::change(&m.f.core, &m.owner.0, &m.owner.1, |list| {
        list.paused = false;
        Ok(())
    })
    .unwrap();

    // Hold all blocking threads so settings::init's load waits behind a gate after recover().
    let (entered_tx, entered_rx) = mpsc::channel();
    let mut releases = Vec::new();
    for _ in 0..blocking::THREADS {
        let entered = entered_tx.clone();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        releases.push(go_tx);
        cx.update(|cx| {
            blocking::run(cx, move || {
                _ = entered.send(());
                _ = go_rx.recv();
            })
            .detach();
        });
    }
    for _ in 0..blocking::THREADS {
        entered_rx.recv().unwrap();
    }

    let (mid_entered_tx, mid_entered_rx) = mpsc::channel();
    let (mid_go_tx, mid_go_rx) = mpsc::channel::<()>();
    cx.update(|cx| {
        recover(cx);
        blocking::run(cx, move || {
            _ = mid_entered_tx.send(());
            _ = mid_go_rx.recv();
        })
        .detach();
        crate::settings::init(cx);
    });
    drop(releases.pop());
    mid_entered_rx.recv().unwrap();
    cx.run_until_parked();
    drop(mid_go_tx);
    releases.clear();

    wait_until(cx, |cx| {
        crate::settings::loaded(cx)
            && (m.task(1).state == TaskState::Done || m.task(1).why.is_some())
            && plans(cx).passes.is_empty()
            && !any(cx)
    });
    assert_eq!(m.task(1).state, TaskState::Next);
    assert!(!m.has("a.txt"));

    m.f.core
        .change_block(BLOCK, |c: &mut Config| c.council = CouncilStart::Free)
        .unwrap();
    tasks::change(&m.f.core, &m.owner.0, &m.owner.1, |list| {
        list.tasks[0].why = None;
        Ok(())
    })
    .unwrap();
    let file = m.f.core.config_dir.join("settings.json");
    let mut raw: serde_json::Map<String, Value> =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    raw.insert(marks::BLOCK.into(), json!("broken"));
    std::fs::write(&file, serde_json::to_vec(&raw).unwrap()).unwrap();
    let broken = CoreSettings::load(&m.f.core.config_dir);
    assert!(broken.invalid::<marks::Council>(marks::BLOCK));
    let core = Arc::new(AppState::new(
        m.f.core.config_dir.clone(),
        broken,
        m.f.core.env(),
        m.f.core.tokens.clone(),
    ));
    let mut fresh = cx.new_app();
    fresh.update(|cx| crate::init(core, cx));
    wait_until(&mut fresh, |cx| {
        crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx) && blocking::idle(cx)
    });
    fresh.run_until_parked();
    wait_until(&mut fresh, |cx| {
        plans(cx).passes.is_empty() && !any(cx) && blocking::idle(cx)
    });
    fresh.run_until_parked();
    wait_until(&mut fresh, |cx| {
        plans(cx).passes.is_empty() && !any(cx) && blocking::idle(cx)
    });
    assert_eq!(m.task(1).state, TaskState::Next);
    assert!(!m.has("a.txt"));
}

#[gpui::test]
fn a_moved_or_replaced_lead_receives_questions_from_running_tasks(cx: &mut TestAppContext) {
    let m = mission("true", cx);
    let first = m.chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let ask1 = act_prompt(&json!({"action": "ask_lead", "args": {"question": "Red or blue?"}}));
    let ask2 = act_prompt(&json!({"action": "ask_lead", "args": {"question": "Left or right?"}}));
    m.track(
        json!({"items": [
            item("One", "a.txt", &format!("wait go1; {ask1}")),
            item("Two", "b.txt", &format!("wait go2; {ask2}")),
        ]}),
        cx,
    );
    let worker_of = |task: u32, cx: &App| {
        let run = plans(cx).runs.get(&(m.owner.1.clone(), task))?;
        let worker = run.worker.as_ref()?.upgrade()?;
        worker.read(cx).turn_at().is_some().then_some(worker)
    };
    wait_until(cx, |cx| {
        worker_of(1, cx).is_some() && worker_of(2, cx).is_some()
    });
    let w2 = cx.read(|cx| worker_of(2, cx).unwrap());

    let moved = "lead-moved".to_owned();
    let (renamed, shifted) = cx.update(|cx| {
        let renamed = inbox::rename(cx, first.clone(), moved.clone());
        let shifted = m.chat.update(cx, |s, cx| {
            s.id = Some(moved.clone());
            let shifted = lead_moved(cx, s, first.clone());
            s.id = Some(first.clone());
            shifted
        });
        (renamed, shifted)
    });
    cx.executor().allow_parking();
    cx.foreground_executor().block_test(renamed).unwrap();
    cx.foreground_executor().block_test(shifted).unwrap();
    m.release("go1");
    wait_until(cx, |_| {
        m.task(1).why.as_deref() == Some("Asked the lead: Red or blue?")
    });
    wait_until(cx, |cx| {
        let messages = inbox::Messages::get(cx);
        [&moved, &first].iter().any(|id| {
            messages
                .inbox(id)
                .iter()
                .any(|msg| msg.text.contains("Red or blue?"))
        })
    });
    cx.read(|cx| {
        let messages = inbox::Messages::get(cx);
        assert!(
            messages
                .inbox(&moved)
                .iter()
                .any(|msg| msg.text.contains("Red or blue?")),
            "moved lead missed question; old inbox: {:?}",
            messages.inbox(&first)
        );
        assert!(messages.inbox(&first).is_empty());
    });

    let root = sessions::chat_root(&m.f.core, &m.owner.0, &m.owner.1).unwrap();
    let mut spec = Spec::new(&CLAUDE, root.join("chat").to_str().unwrap(), Kind::Chat);
    spec.mode = Mode::Auto.as_str().into();
    let chat2 = cx.update(|cx| Session::open_in_workset(spec, None, vec![], m.owner.clone(), cx));
    wait_until(cx, |cx| chat2.read(cx).state == State::Idle);
    let second = chat2.read_with(cx, |s, _| s.id.clone().unwrap());
    if !m.list().news.is_empty() {
        turn(&chat2, "hello", cx);
    }
    let take = json!({"action": "track", "args": {"goal": "Taken over"}});
    turn(&chat2, &act_prompt(&take), cx);
    wait_until(cx, |cx| {
        m.list().lead.as_ref().map(|l| l.id.as_str()) == Some(second.as_str())
            && plans(cx).passes.is_empty()
    });
    assert_eq!(
        cx.read(|cx| lead_of(cx, w2.entity_id())).as_deref(),
        Some(second.as_str())
    );
    m.release("go2");
    wait_until(cx, |_| {
        m.task(2).why.as_deref() == Some("Asked the lead: Left or right?")
    });
    wait_until(cx, |cx| {
        let messages = inbox::Messages::get(cx);
        [&second, &moved, &first].iter().any(|id| {
            messages
                .inbox(id)
                .iter()
                .any(|msg| msg.text.contains("Left or right?"))
        })
    });
    cx.read(|cx| {
        let messages = inbox::Messages::get(cx);
        assert!(
            messages
                .inbox(&second)
                .iter()
                .any(|msg| msg.text.contains("Left or right?")),
            "second lead missed question; moved: {:?}, first: {:?}",
            messages.inbox(&moved),
            messages.inbox(&first)
        );
    });
    cx.update(|cx| halt_mission(cx, &m.owner.1));
    m.idle(cx);
}

#[gpui::test]
fn stopping_a_starting_or_retrying_worker_succeeds_and_halts_it(cx: &mut TestAppContext) {
    let m = mission("true", cx);
    let fake_cfg = m.f.dir.path().join("claude-config/fake.json");
    std::fs::write(&fake_cfg, r#"{"init_wait":"init-go"}"#).unwrap();
    m.track(
        json!({"items": [item("Blocked", "a.txt", "write a.txt a; commit a; report-step Done")]}),
        cx,
    );
    let starting = |cx: &App| {
        super::super::all(cx).find(|s| {
            let s = s.read(cx);
            s.is_worker() && s.state == State::Starting
        })
    };
    wait_until(cx, |cx| starting(cx).is_some());
    let worker = cx.read(starting).unwrap();
    assert!(worker.read_with(cx, |s, _| s.id.is_none()));
    let entry = worker.read_with(cx, |s, _| s.entry_id().to_owned());
    let stopped = cx.update(|cx| Scope::local(m.owner.0.clone()).stop_agent(cx, entry));
    cx.executor().allow_parking();
    cx.foreground_executor().block_test(stopped).unwrap();
    m.release("init-go");
    let _ = std::fs::remove_file(&fake_cfg);
    m.idle(cx);
    assert!(m.list().paused);
    assert_eq!(m.task(1).state, TaskState::Next);
    assert_eq!(m.task(1).run.as_ref().map_or(0, |r| r.attempts), 0);
    assert!(!m.has("a.txt"));

    if !m.list().news.is_empty() {
        turn(&m.chat, "hello", cx);
    }
    let work = json!({"action": "work", "args": {
        "repo": m.home,
        "brief": "fake: wait crash-go; die"
    }});
    let reply = turn(&m.chat, &act_prompt(&work), cx);
    let worker_id = serde_json::from_str::<Value>(&reply).unwrap()["worker"]
        .as_str()
        .unwrap()
        .to_owned();
    let by_id = |cx: &App| {
        super::super::all(cx).find(|s| s.read(cx).id.as_deref() == Some(worker_id.as_str()))
    };
    wait_until(cx, |cx| {
        by_id(cx).is_some_and(|s| s.read(cx).turn_at().is_some())
    });
    let worker = cx.read(by_id).unwrap();
    m.release("crash-go");
    wait_until(cx, |cx| {
        let s = worker.read(cx);
        matches!(s.state, State::Ended(super::super::End::Crashed(_)))
            && s.busy()
            && !s.is_working()
    });
    let entry = worker.read_with(cx, |s, _| s.entry_id().to_owned());
    let stopped = cx.update(|cx| Scope::local(m.owner.0.clone()).stop_agent(cx, entry));
    cx.foreground_executor().block_test(stopped).unwrap();
    assert!(!worker.read_with(cx, |s, _| s.busy()));
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(20));
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| {
            super::super::all(cx)
                .filter(|s| s.read(cx).id.as_deref() == Some(worker_id.as_str()))
                .count()
        }),
        1
    );
}

#[gpui::test]
fn landing_a_task_into_local_main_refreshes_the_main_repository(cx: &mut TestAppContext) {
    let m = mission("true", cx);
    tasks::Goes::Main.set(&m.f.core, m.f.repo.clone()).unwrap();
    assert_eq!(
        tasks::Goes::of(
            &m.f.core.get_settings(),
            (&*m.owner.0, Path::new(&m.f.repo))
        ),
        tasks::Goes::Main
    );
    let before = cx
        .read(|cx| {
            crate::repo::Repo::get(cx, &m.f.repo)
                .and_then(crate::repo::Repo::status)
                .and_then(|s| s.head.clone())
        })
        .unwrap();

    m.track(
        json!({"items": [item("Land", "a.txt", "write a.txt a; commit a; report-step Landed")]}),
        cx,
    );
    m.until(1, TaskState::Done, cx);
    m.idle(cx);

    let head = out(
        &m.f.core.env(),
        Path::new(&m.f.repo),
        &["rev-parse", "HEAD"],
        Git::Read,
    )
    .unwrap()
    .trim()
    .to_owned();
    assert_ne!(head, before);
    assert!(Path::new(&m.f.repo).join("a.txt").exists());
    wait_until(cx, |cx| {
        crate::repo::Repo::get(cx, &m.f.repo)
            .and_then(crate::repo::Repo::status)
            .and_then(|s| s.head.as_deref())
            == Some(head.as_str())
    });
}

#[gpui::test]
fn a_start_now_task_stops_and_archives_cleanly(cx: &mut TestAppContext) {
    let m = mission("true", cx);
    m.edit(Edit::pause(true), cx);
    m.track(
        json!({"items": [item("Now", "a.txt", "wait never; report-step Never")]}),
        cx,
    );
    m.edit(Edit::start_now(1), cx);
    wait_until(cx, |_| m.task(1).by.is_some());
    assert!(
        !m.task(1).at_once,
        "at_once must clear once claimed into Now"
    );
    cx.update(|cx| inbox::stop(cx, &m.chat));
    m.idle(cx);
    assert!(m.list().paused);
    assert_eq!(m.task(1).state, TaskState::Next);

    m.edit(Edit::start_now(1), cx);
    worker_at_work(&m, cx);
    let scope = Scope::local(m.owner.0.clone());
    let done = cx.read(|cx| scope.edit_session(cx, EditSession::Archive(m.owner.1.clone())));
    cx.foreground_executor().block_test(done).unwrap();
    m.idle(cx);
    assert_eq!(m.task(1).state, TaskState::Next);
}

#[gpui::test]
fn a_stopped_question_asks_the_lead_again_after_go_on(cx: &mut TestAppContext) {
    let m = mission("true", cx);
    let ask = act_prompt(&json!({"action": "ask_lead", "args": {"question": "Red or blue?"}}));
    m.track(json!({"items": [item("Paint", "paint", &ask)]}), cx);
    wait_until(cx, |cx| m.woken("Red or blue?", cx) == 1);
    cx.update(|cx| inbox::stop(cx, &m.chat));
    m.idle(cx);
    assert_eq!(m.task(1).state, TaskState::Next);

    m.edit(Edit::pause(false), cx);
    wait_until(cx, |cx| {
        m.task(1).state == TaskState::Now && plans(cx).runs.values().any(|c| c.rests)
    });
    assert_eq!(
        m.task(1).why.as_deref(),
        Some("Asked the lead: Red or blue?")
    );
    wait_until(cx, |cx| m.woken("Red or blue?", cx) == 2);
    m.edit(
        Edit::tell(
            1,
            "fake: write paint blue; commit p; report-step Blue".into(),
        ),
        cx,
    );
    m.until(1, TaskState::Done, cx);
    assert!(m.has("paint"));
}

#[gpui::test]
fn a_question_in_a_mission_without_a_lead_waits_for_the_owner(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (owner, home) = plan_room(&f, "true", cx);
    let scope = Scope::local(owner.0.clone());
    let ask = act_prompt(&json!({"action": "ask_lead", "args": {"question": "Red or blue?"}}));
    let mut add = Edit::add("Color".into(), TaskState::Next);
    add.items[0].brief = Some(format!("fake: {ask}"));
    let done = cx.update(|cx| workset::tasks::edit(cx, scope.clone(), owner.1.clone(), add));
    cx.foreground_executor().block_test(done).unwrap();
    let task = || {
        tasks::list(&f.core, &owner.0, &owner.1)
            .unwrap()
            .task(1)
            .unwrap()
            .clone()
    };
    wait_until(cx, |_| task().why.is_some());
    assert_eq!(task().state, TaskState::Waiting);
    assert_eq!(task().why.as_deref(), Some("Red or blue?"));
    wait_until(cx, |cx| !any(cx) && plans(cx).passes.is_empty());
    assert!(!cx.read(crate::keep_awake::requested));
    let answer = Edit::tell(1, "fake: write color red; commit c; report-step Red".into());
    let done = cx.update(|cx| workset::tasks::edit(cx, scope, owner.1.clone(), answer));
    cx.foreground_executor().block_test(done).unwrap();
    wait_until(cx, |_| task().state == TaskState::Done);
    assert!(Path::new(&home).join("color").exists());
}

#[gpui::test]
fn a_waiting_task_starts_once_its_worktree_is_ready_or_mission_resumes(cx: &mut TestAppContext) {
    use detached_core::adapters::CouncilStart;
    use detached_core::council::marks;
    use detached_core::sessions::Request;

    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let ws = cx.update(|cx| {
        crate::workspace::Workspace::get(cx)
            .id()
            .unwrap()
            .to_string()
    });
    let changed = cx.update(|cx| crate::agents::set_council(cx, CouncilStart::Free));
    assert!(cx.foreground_executor().block_test(changed));

    let (_, set) = sessions::new_mission(&f.core, Some(&ws)).unwrap();
    let request = Request {
        repo: f.repo.clone(),
        branch: "work".into(),
        base: Some("main".into()),
    };
    let set = sessions::begin_add(&f.core, &ws, &set.id, &request).unwrap();
    let repo = set.members[0].repo.clone();
    marks::mark_repo(&f.core, &repo).unwrap();
    let owner = (ws.clone(), set.id.clone());
    let scope = Scope::local(ws.clone());
    let task = |id: u32| {
        tasks::list(&f.core, &owner.0, &owner.1)
            .unwrap()
            .task(id)
            .unwrap()
            .clone()
    };
    let add = |title: &str, file: &str, cx: &mut TestAppContext| {
        let mut edit = Edit::add(title.into(), TaskState::Next);
        edit.items[0].paths = Some(vec![file.into()]);
        edit.items[0].brief = Some(format!(
            "fake: write {file} x; commit {title}; report-step {title}"
        ));
        let done = cx.update(|cx| workset::tasks::edit(cx, scope.clone(), owner.1.clone(), edit));
        cx.foreground_executor().block_test(done).unwrap();
    };
    add("One", "a.txt", cx);
    wait_until(cx, |cx| {
        task(1)
            .why
            .as_deref()
            .is_some_and(|w| w.starts_with("Waits for the worktree of "))
            && plans(cx).passes.is_empty()
    });
    let prov = cx.read(|cx| {
        scope.run_workset(
            cx,
            "prov".into(),
            crate::calls::RunWorkset::Change {
                id: set.id.clone(),
                repos: vec![repo],
                action: workset::Change::Provision(None),
            },
        )
    });
    let out = cx.foreground_executor().block_test(prov).unwrap();
    assert!(out.error.is_none(), "{:?}", out.error);
    let home = out.set.members[0].path.clone();
    assert!(
        cx.read(|cx| {
            plans(cx).passes.contains_key(&owner) || any(cx) || task(1).state != TaskState::Next
        }),
        "provisioning did not wake the waiting task"
    );
    wait_until(cx, |_| task(1).state == TaskState::Done);
    wait_until(cx, |cx| !any(cx) && plans(cx).passes.is_empty());
    assert!(Path::new(&home).join("a.txt").exists());

    wait_until(cx, |cx| {
        crate::workspace::Workspace::get(cx)
            .sessions_in(scope.id())
            .iter()
            .any(|s| s.id == set.id)
    });
    let archive = cx.read(|cx| scope.edit_session(cx, EditSession::Archive(set.id.clone())));
    cx.foreground_executor().block_test(archive).unwrap();
    add("Two", "b.txt", cx);
    wait_until(cx, |cx| plans(cx).passes.is_empty());
    assert_eq!(task(2).state, TaskState::Next);
    let resume = cx.read(|cx| scope.edit_session(cx, EditSession::Resume(set.id.clone())));
    cx.foreground_executor().block_test(resume).unwrap();
    assert!(
        cx.read(|cx| {
            plans(cx).passes.contains_key(&owner) || any(cx) || task(2).state != TaskState::Next
        }),
        "resuming the mission did not wake the waiting task"
    );
    wait_until(cx, |_| task(2).state == TaskState::Done);
    assert!(Path::new(&home).join("b.txt").exists());
}

#[gpui::test]
fn closing_a_starting_task_does_not_pause_the_list(cx: &mut TestAppContext) {
    let m = mission("true", cx);
    std::fs::write(
        m.f.dir.path().join("claude-config/fake.json"),
        json!({"init_wait": "init_go"}).to_string(),
    )
    .unwrap();
    let mut second = item(
        "Second",
        "b.txt",
        "write b.txt b; commit b; report-step Two",
    );
    second["after"] = json!([-1]);
    m.track(
        json!({"items": [
            item("First", "a.txt", "write a.txt a; commit a; report-step One"),
            second,
        ]}),
        cx,
    );
    wait_until(cx, |cx| {
        plans(cx)
            .runs
            .get(&(m.owner.1.clone(), 1))
            .and_then(|c| c.worker.as_ref()?.upgrade())
            .is_some_and(|w| w.read(cx).state == State::Starting)
    });
    tasks::edit(
        &m.f.core,
        &m.owner.0,
        &m.owner.1,
        &Edit::set_state(1, TaskState::Done),
    )
    .unwrap();
    m.release("init_go");
    wait_until(cx, |cx| {
        !plans(cx).runs.contains_key(&(m.owner.1.clone(), 1))
    });
    assert!(
        !m.list().paused,
        "completing a starting task must not pause the list"
    );
    m.until(2, TaskState::Done, cx);
    assert!(m.has("b.txt"));
}

#[gpui::test]
fn stopping_the_lead_pauses_a_list_whose_tasks_wait_in_next(cx: &mut TestAppContext) {
    let m = mission("true", cx);
    let now = detached_core::os::now_ms();
    let account = m.chat.read_with(cx, |s, _| s.account.clone());
    let record = |used, resets, read_at| {
        detached_core::limits::record(
            &m.f.core,
            CLAUDE.id,
            account.as_ref(),
            &[detached_core::backend::Limit {
                name: "Week".into(),
                used,
                resets,
                read_at,
                of: vec![],
                disabled: false,
            }],
        )
        .unwrap();
    };
    record(100., Some(now + 3_600_000), now);
    m.track(
        json!({"items": [item("Held", "a.txt", "write a.txt a; commit a; report-step Done")]}),
        cx,
    );
    wait_until(cx, |cx| {
        matches!(m.task(1).why, Some(Why::Limit(_)))
            && plans(cx).passes.is_empty()
            && plans(cx).held.contains(&m.owner)
    });
    assert!(!cx.read(any) && !m.list().paused);

    cx.update(|cx| inbox::stop(cx, &m.chat));
    wait_until(cx, |_| m.list().paused);

    record(10., None, now + 1);
    cx.executor().advance_clock(LOOK + Duration::from_secs(1));
    cx.run_until_parked();
    wait_until(cx, |cx| plans(cx).passes.is_empty());
    assert!(m.list().paused);
    assert_eq!(m.task(1).state, TaskState::Next);
    assert_eq!(m.task(1).why, None);
    assert!(!cx.read(any) && !m.has("a.txt"));

    m.edit(Edit::pause(false), cx);
    m.until(1, TaskState::Done, cx);
    assert!(m.has("a.txt"));
}

#[gpui::test]
fn policy_and_step_by_step_holds_do_not_poll_and_wake_on_change(cx: &mut TestAppContext) {
    use detached_core::settings::WorkLimit;

    let m = mission("true", cx);
    m.chat
        .update(cx, |s, _| s.set(Setting::Mode(Mode::Ask.as_str().into())))
        .unwrap();
    wait_until(cx, |cx| !m.chat.read(cx).free());

    m.track(
        json!({"items": [item("Ask held", "a.txt", "write a.txt a; commit a; report-step Done")]}),
        cx,
    );
    wait_until(cx, |cx| {
        m.task(1)
            .why
            .as_deref()
            .is_some_and(|w| w.contains("step by step"))
            && plans(cx).passes.is_empty()
    });
    cx.read(|cx| {
        assert!(!plans(cx).held.contains(&m.owner));
        assert!(plans(cx).parked.contains(&m.owner));
    });
    cx.executor().advance_clock(LOOK * 3);
    cx.run_until_parked();
    assert_eq!(m.task(1).state, TaskState::Next);
    assert!(!cx.read(|cx| plans(cx).held.contains(&m.owner)));

    m.chat
        .update(cx, |s, _| s.set(Setting::Mode(Mode::Auto.as_str().into())))
        .unwrap();
    m.until(1, TaskState::Done, cx);
    m.idle(cx);
    assert!(m.has("a.txt"));

    WorkLimit::None.save(&m.f.core).unwrap();
    cx.update(crate::settings::refresh);
    wait_until(cx, |cx| work::policy(cx).is_err());

    m.track(
        json!({"items": [item("Policy held", "b.txt", "write b.txt b; commit b; report-step Two")]}),
        cx,
    );
    wait_until(cx, |cx| {
        m.task(2).why.is_some() && plans(cx).passes.is_empty()
    });
    cx.read(|cx| {
        assert!(!plans(cx).held.contains(&m.owner));
        assert!(plans(cx).parked.contains(&m.owner));
    });
    cx.executor().advance_clock(LOOK * 3);
    cx.run_until_parked();
    assert_eq!(m.task(2).state, TaskState::Next);
    assert!(!cx.read(|cx| plans(cx).held.contains(&m.owner)));

    WorkLimit::NoLimit.save(&m.f.core).unwrap();
    cx.update(crate::settings::refresh);
    m.until(2, TaskState::Done, cx);
    m.idle(cx);
    assert!(m.has("b.txt"));
}

#[gpui::test]
fn in_flight_plan_claims_reserve_room_against_concurrent_workers(cx: &mut TestAppContext) {
    use std::sync::{Condvar, Mutex as StdMutex};

    struct Hold {
        gate: Arc<(StdMutex<(usize, bool)>, Condvar)>,
        _jobs: Vec<Task<()>>,
    }

    impl Drop for Hold {
        fn drop(&mut self) {
            let (lock, cvar) = &*self.gate;
            lock.lock().unwrap().1 = true;
            cvar.notify_all();
        }
    }

    let hold_pool = |cx: &mut TestAppContext| {
        let gate = Arc::new((StdMutex::new((0usize, false)), Condvar::new()));
        let jobs: Vec<_> = (0..blocking::THREADS)
            .map(|_| {
                let gate = gate.clone();
                cx.update(|cx| {
                    blocking::run(cx, move || {
                        let (lock, cvar) = &*gate;
                        let mut state = lock.lock().unwrap();
                        state.0 += 1;
                        cvar.notify_all();
                        while !state.1 {
                            state = cvar.wait(state).unwrap();
                        }
                    })
                })
            })
            .collect();
        let (lock, cvar) = &*gate;
        let mut state = lock.lock().unwrap();
        while state.0 < blocking::THREADS {
            state = cvar.wait(state).unwrap();
        }
        drop(state);
        Hold { gate, _jobs: jobs }
    };

    let m = mission("true", cx);
    detached_core::settings::WorkLimit::Most(1)
        .save(&m.f.core)
        .unwrap();
    cx.update(crate::settings::refresh);
    wait_until(cx, |cx| work::room(cx) == 1);

    let held = hold_pool(cx);
    cx.update(|cx| look(cx, m.owner.clone()));
    wait_until(cx, |cx| plans(cx).claims.try_lock().is_none());
    assert_eq!(
        cx.read(work::room),
        0,
        "in-flight plan pass must reserve room"
    );
    drop(held);
    wait_until(cx, |cx| plans(cx).passes.is_empty());
    assert_eq!(cx.read(work::room), 1);
    assert_eq!(cx.read(|cx| plans(cx).reserved), 0);

    detached_core::settings::WorkLimit::None
        .save(&m.f.core)
        .unwrap();
    cx.update(crate::settings::refresh);
    wait_until(cx, |cx| work::room(cx) == usize::MAX);

    let held = hold_pool(cx);
    cx.update(|cx| look(cx, m.owner.clone()));
    wait_until(cx, |cx| plans(cx).claims.try_lock().is_none());
    assert_eq!(cx.read(work::room), usize::MAX);
    drop(held);
    wait_until(cx, |cx| plans(cx).passes.is_empty());
    assert_eq!(cx.read(|cx| plans(cx).reserved), 0);
}

#[gpui::test]
fn a_disk_error_frees_other_missions_and_retries_later(cx: &mut TestAppContext) {
    let m = mission("true", cx);
    let other_tree = m.f.dir.path().join("other-tree");
    out(
        &m.f.core.env(),
        Path::new(&m.f.repo),
        &[
            "worktree",
            "add",
            "-b",
            "other-tree",
            other_tree.to_str().unwrap(),
        ],
        Git::Write,
    )
    .unwrap();
    let other_set = sessions::adopt(
        &m.f.core,
        &m.owner.0,
        "Other",
        &[other_tree.display().to_string()],
    )
    .unwrap();
    let other = (m.owner.0.clone(), other_set.id.clone());
    let other_home = other_set.members[0].path.clone();
    cx.update(|cx| {
        crate::workset::publish(&ScopeId::local(other.0.clone()), Some(&other_set), cx);
    });

    detached_core::settings::WorkLimit::Most(1)
        .save(&m.f.core)
        .unwrap();
    cx.update(crate::settings::refresh);
    wait_until(cx, |cx| work::room(cx) == 1);

    let mut first = item("First", "a.txt", "");
    first["brief"] = json!(
        "fake: write a.txt a; commit a; wait go; report-step First done\n\
         fake-resume: report-step First done"
    );
    m.track(json!({"items": [first]}), cx);
    wait_until(cx, |cx| {
        work::room(cx) == 0 && m.task(1).run.as_ref().is_some_and(|r| r.worker.is_some())
    });

    // No timer is running for `other`, so only `freed()` can wake it when `m` stops.
    cx.update(|cx| plans_mut(cx).held.insert(other.clone()));
    let mut next = Edit::add("Other".into(), TaskState::Next);
    next.items[0].paths = Some(vec!["b.txt".into()]);
    next.items[0].brief = Some("fake: write b.txt b; commit b; report-step Other".into());
    let done = cx.update(|cx| {
        workset::tasks::edit(cx, Scope::local(other.0.clone()), other.1.clone(), next)
    });
    cx.foreground_executor().block_test(done).unwrap();
    wait_until(cx, |cx| {
        plans(cx).passes.is_empty()
            && tasks::list(&m.f.core, &other.0, &other.1)
                .unwrap()
                .task(1)
                .unwrap()
                .why
                .as_deref()
                == Some("Waits: 1 at work at once")
    });

    let lock = sessions::chat_root(&m.f.core, &m.owner.0, &m.owner.1)
        .unwrap()
        .with_file_name("tasks.lock");
    _ = std::fs::remove_file(&lock);
    std::fs::create_dir(&lock).unwrap();

    m.release("go");
    wait_until(cx, |_| {
        tasks::list(&m.f.core, &other.0, &other.1)
            .unwrap()
            .task(1)
            .unwrap()
            .state
            == TaskState::Done
    });
    m.idle(cx);
    assert!(Path::new(&other_home).join("b.txt").exists());
    assert_eq!(m.task(1).state, TaskState::Now);
    assert!(cx.read(|cx| plans(cx).held.contains(&m.owner)));

    let task_stopped = |cx: &App| -> u32 {
        crate::activity::Activity::global(cx)
            .read(cx)
            .log
            .iter()
            .filter(|e| e.text.contains("A task stopped."))
            .map(|e| e.count)
            .sum()
    };
    let before = cx.read(task_stopped);
    assert!(before > 0);
    cx.executor().advance_clock(LOOK);
    wait_until(cx, |cx| {
        task_stopped(cx) > before && !any(cx) && plans(cx).passes.is_empty()
    });
    assert!(cx.read(|cx| plans(cx).held.contains(&m.owner)));

    std::fs::remove_dir(&lock).unwrap();
    cx.executor().advance_clock(LOOK);
    m.until(1, TaskState::Done, cx);
    m.idle(cx);
    assert!(m.has("a.txt"));
}
