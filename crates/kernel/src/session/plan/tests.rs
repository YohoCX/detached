#![cfg(unix)]

use std::path::Path;

use detached_core::adapters::CLAUDE;
use detached_core::backend::{Kind, Mode, Setting, Spec};
use detached_core::git::runner::{Kind as Git, out};
use detached_core::sessions;
use detached_core::sessions::tasks::memory;
use gpui::TestAppContext;
use serde_json::json;

use super::super::tests::{Fake, Fixture, act_prompt, boot_fake, lines, plan_room, turn};
use super::super::{Item, State};
use super::*;
use crate::calls::Scope;
use crate::wait_until;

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
fn a_restart_goes_on_with_the_same_worker_and_worktree(cx: &mut TestAppContext) {
    let m = mission("true", cx);
    let mut slow = item("Slow", "a.txt", "");
    slow["brief"] = json!(
        "fake: write a.txt a; commit a; wait never\nfake-resume: write b.txt b; commit b; report-step Went on"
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
        worker.is_some_and(|w| w.read(cx).turn_at().is_some()) && m.task(1).by.is_some()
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
    cx.executor().advance_clock(Duration::from_secs(601));
    let before = m.task(1).by;
    wait_until(cx, |_| m.task(1).why.is_none());
    wait_until(cx, |_| m.task(1).why.is_some());
    assert_eq!(m.task(1).by, before);
    assert_eq!(cx.update(|cx| m.woken("Waits for the usage limit", cx)), 1);
    m.edit(Edit::tell(1, "fake: commit a; report-step Done".into()), cx);
    m.until(1, TaskState::Done, cx);
    assert!(m.has("a.txt"));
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
    let said = limit_waits(&next("After 2"), &limited).unwrap();
    assert!(said.starts_with("Task 1, Work: Waits for the usage limit, until 3:05 PM.\n"));
    let later = next("Waits for the usage limit, until 3:06 PM");
    assert_eq!(limit_waits(&limited, &later), None);
    assert_eq!(limit_waits(&limited, &next("After 2")), None);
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
