use std::path::Path;

use super::tree::{Check, Delivery, Joined, Landed};
use super::*;
use crate::backend::Limit;
use crate::council::marks;
use crate::git::testutil::Sandbox;
use crate::limits;
use crate::processes::{self, Agents, Definition, gate};
use crate::sessions::{MAIN, Workset, adopt, new_mission};
use crate::state::Cancel;

fn add(title: &str) -> Item {
    Item {
        title: Some(title.into()),
        ..Item::default()
    }
}

fn items(items: Vec<Item>) -> Edit {
    Edit {
        items,
        ..Edit::default()
    }
}

fn lead() -> Lead {
    Lead {
        id: "lead".into(),
        ..Lead::default()
    }
}

/// A trusted repository and a mission on its `topic` worktree.
fn mission(sb: &Sandbox) -> (PathBuf, String, Workset) {
    let repo = crate::os::canonical(&sb.clone_pair("api")).unwrap();
    let ws = sb.state.save_workspace("Work".into(), None).unwrap();
    sb.state
        .add_folder(Some(ws.clone()), repo.display().to_string())
        .unwrap();
    marks::mark_repo(&sb.state, repo.to_str().unwrap()).unwrap();
    let tree = sb.path("topic");
    let at = tree.to_str().unwrap();
    sb.git(&repo, &["worktree", "add", "-qb", "topic", at]);
    let set = adopt(&sb.state, &ws, "Topic", &[at.into()]).unwrap();
    (repo, ws, set)
}

fn free(_: &List, _: &Task) -> Option<Why> {
    None
}

#[test]
fn tasks_are_added_ticked_and_removed_with_ids_never_reused() {
    let sb = Sandbox::new();
    let (ws, set) = new_mission(&sb.state, None).unwrap();
    let core = &sb.state;
    assert!(list(core, &ws, &set.id).unwrap().tasks.is_empty());
    let edited = |e: Edit| edit(core, &ws, &set.id, &e).map(|l| l.tasks);
    let both = edited(items(vec![add(" Write the parser "), add("Test it")])).unwrap();
    let named: Vec<_> = both.iter().map(|t| (t.id, t.title.as_str())).collect();
    assert_eq!(named, [(1, "Write the parser"), (2, "Test it")]);
    let ticked = Item {
        id: Some(1),
        done: Some(true),
        by: Some("loop:p1".into()),
        ..Item::default()
    };
    let after = edited(Edit {
        items: vec![ticked, add("Ship it")],
        remove: vec![2],
        ..Edit::default()
    })
    .unwrap();
    assert_eq!(after.len(), 2);
    assert!(after[0].done() && after[0].by.as_deref() == Some("loop:p1"));
    assert_eq!((after[1].id, after[1].state), (3, State::Later));
    edited(Edit::drop_task(3)).unwrap();
    let next = edited(items(vec![add("Again")])).unwrap();
    assert_eq!(next.last().unwrap().id, 4);
    assert_eq!(list(core, &ws, &set.id).unwrap().tasks, next);
    assert_eq!(all(core, &ws).unwrap()[&set.id].tasks, next);

    let blank = Item {
        id: Some(4),
        by: Some("  ".into()),
        ..Item::default()
    };
    let trimmed = Item {
        by: Some(" loop:p1 ".into()),
        ..add("Trim")
    };
    let after = edited(items(vec![blank, trimmed])).unwrap();
    let by: Vec<_> = after[1..].iter().map(|t| t.by.as_deref()).collect();
    assert_eq!(by, [None, Some("loop:p1")]);

    let (_, broken) = new_mission(core, Some(&ws)).unwrap();
    fs::write(file(core, &ws, &broken.id).unwrap(), "{").unwrap();
    let listed = all(core, &ws).unwrap();
    assert!(listed.contains_key(&set.id) && !listed.contains_key(&broken.id));
}

#[test]
fn a_bad_edit_changes_nothing() {
    let sb = Sandbox::new();
    let (ws, set) = new_mission(&sb.state, None).unwrap();
    let core = &sb.state;
    let one = Edit::add("One".into(), State::Later);
    edit(core, &ws, &set.id, &one).unwrap();
    let ring = Item {
        id: Some(1),
        after: Some(vec![-2]),
        ..Item::default()
    };
    let after = |after| Item {
        after: Some(vec![after]),
        ..add("Two")
    };
    for bad in [
        items(vec![
            add("Two"),
            Item {
                id: Some(9),
                ..Item::default()
            },
        ]),
        items(vec![add("  ")]),
        Edit::drop_task(5),
        items(vec![after(9)]),
        items(vec![after(-1)]),
        items(vec![ring, after(1)]),
    ] {
        assert!(edit(core, &ws, &set.id, &bad).is_err(), "{bad:?}");
    }
    assert_eq!(list(core, &ws, &set.id).unwrap().tasks.len(), 1);
    for session in [MAIN, "..", "missing"] {
        assert!(edit(core, &ws, session, &one).is_err(), "{session}");
    }
    assert!(list(core, &ws, MAIN).is_err());
    assert!(edit(core, "../x", &set.id, &one).is_err());
}

#[test]
fn task_titles_longer_than_80_characters_are_refused() {
    let sb = Sandbox::new();
    let (ws, set) = new_mission(&sb.state, None).unwrap();
    let core = &sb.state;
    let exact = "a".repeat(80);
    let padded = format!("  {exact}  ");
    let wide = "é".repeat(80);
    let made = edit_as_lead(core, &ws, &set.id, &items(vec![add(&padded)]), lead()).unwrap();
    assert_eq!(made.tasks[0].title, exact);
    let made = edit(core, &ws, &set.id, &items(vec![add(&wide)])).unwrap();
    assert_eq!(made.tasks[1].title, wide);

    let long = "a".repeat(81);
    for res in [
        edit(core, &ws, &set.id, &items(vec![add(&long)])),
        edit_as_lead(core, &ws, &set.id, &items(vec![add(&long)]), lead()),
        edit(
            core,
            &ws,
            &set.id,
            &items(vec![Item {
                id: Some(1),
                ..add(&long)
            }]),
        ),
    ] {
        let msg = res.unwrap_err().to_string();
        assert!(msg.contains("80") && msg.contains("brief"), "{msg}");
    }
    let updated = edit(
        core,
        &ws,
        &set.id,
        &items(vec![Item {
            id: Some(1),
            brief: Some("Details go in brief.".into()),
            ..Item::default()
        }]),
    )
    .unwrap();
    assert_eq!(updated.tasks[0].title, exact);
    assert_eq!(updated.tasks[0].brief, "Details go in brief.");
}

#[test]
fn a_list_of_0_10_opens_and_starts_nothing_by_itself() {
    let sb = Sandbox::new();
    let (ws, set) = new_mission(&sb.state, None).unwrap();
    let saved = r#"{"next": 2, "tasks": [
        {"id": 1, "title": "Parse", "done": true, "by": "loop:p1"},
        {"id": 2, "title": "Test", "done": false, "by": null}], "receipts": ["r"]}"#;
    fs::write(file(&sb.state, &ws, &set.id).unwrap(), saved).unwrap();
    let list = edit(&sb.state, &ws, &set.id, &items(vec![add("Ship")])).unwrap();
    let states: Vec<_> = list.tasks.iter().map(|t| (t.id, t.state)).collect();
    assert_eq!(
        states,
        [(1, State::Done), (2, State::Later), (3, State::Later)]
    );
    let sent: Vec<Task> =
        serde_json::from_str(r#"[{"id": 7, "title": "Old", "done": true}]"#).unwrap();
    assert!(List::from(sent).tasks[0].done());
}

#[test]
fn the_lead_hears_of_the_owner_s_edits_once() {
    let sb = Sandbox::new();
    let (ws, set) = new_mission(&sb.state, None).unwrap();
    let core = &sb.state;
    let mine = Edit {
        goal: Some("Ship".into()),
        decided: vec!["No flags".into()],
        ..items(vec![
            add("Parse"),
            Item {
                after: Some(vec![-1]),
                ..add("Test")
            },
        ])
    };
    assert_eq!(mine.summary().as_deref(), Some("2 tasks added, 1 decided"));
    let made = edit_as_lead(core, &ws, &set.id, &mine, lead()).unwrap();
    assert!(made.tasks.iter().all(|t| t.state == State::Next) && made.news.is_empty());
    assert_eq!(
        (made.tasks[1].after.as_slice(), made.decided.len()),
        (&[1][..], 1)
    );
    edit(core, &ws, &set.id, &Edit::add("Docs".into(), State::Next)).unwrap();
    edit(core, &ws, &set.id, &Edit::place(3, Some(1))).unwrap();
    let list = edit(core, &ws, &set.id, &Edit::drop_task(1)).unwrap();
    let left: Vec<_> = list.tasks.iter().map(|t| (t.id, t.after.len())).collect();
    assert_eq!(left, [(3, 0), (2, 0)]);
    let news = take_news(core, &ws, &set.id).unwrap();
    assert_eq!(
        news,
        [
            "The owner added a task: Docs",
            "The owner moved task 3: Docs",
            "The owner dropped task 1: Parse"
        ]
    );
    assert!(take_news(core, &ws, &set.id).unwrap().is_empty());
    let memory = file(core, &ws, &set.id)
        .unwrap()
        .with_file_name("memory.md");
    assert_eq!(
        fs::read_to_string(memory).unwrap(),
        "## Goal\n\nShip\n\n## Decided\n\n- No flags\n\n## Next\n\n- 3: Docs\n- 2: Test\n"
    );
}

#[test]
fn what_can_start_starts_and_the_rest_says_why() {
    let sb = Sandbox::new();
    let (_, ws, set) = mission(&sb);
    let core = &sb.state;
    let on = |title: &str, path: &str| Item {
        paths: Some(vec![path.into()]),
        ..add(title)
    };
    let plan = items(vec![
        on("Parser", "src/parse/**"),
        on("Docs", "docs"),
        on("Lexer", "src/parse/lex.rs"),
        Item {
            after: Some(vec![-1]),
            ..on("Tests", "tests")
        },
        on("Site", "site"),
    ]);
    edit_as_lead(core, &ws, &set.id, &plan, lead()).unwrap();
    let held = |_: &List, t: &Task| (t.title == "Site").then(|| "Memory is short".into());
    let (list, started) = claim(core, &ws, &set.id, held).unwrap();
    assert_eq!(ids(&started), [1, 2]);
    assert_eq!(started[0].run.as_ref().unwrap().home, set.members[0].path);
    let why: Vec<_> = list.tasks.iter().map(|t| t.why.as_deref()).collect();
    assert_eq!(
        why,
        [
            None,
            None,
            Some("After 1: both change src/parse/lex.rs"),
            Some("After 1"),
            Some("Memory is short")
        ]
    );
    assert!(claim(core, &ws, &set.id, held).unwrap().1.is_empty());
    let refused = Item {
        id: Some(1),
        ..add("Another parser")
    };
    let error = edit(core, &ws, &set.id, &items(vec![refused])).unwrap_err();
    assert!(error.to_string().contains("running"));

    edit(core, &ws, &set.id, &Edit::pause(true)).unwrap();
    edit(core, &ws, &set.id, &Edit::set_state(1, State::Done)).unwrap();
    assert!(claim(core, &ws, &set.id, free).unwrap().1.is_empty());
    edit(core, &ws, &set.id, &Edit::start_now(5)).unwrap();
    assert_eq!(ids(&claim(core, &ws, &set.id, free).unwrap().1), [5]);
    edit(core, &ws, &set.id, &Edit::pause(false)).unwrap();
    assert_eq!(ids(&claim(core, &ws, &set.id, free).unwrap().1), [3, 4]);

    assert!(idle_news(core, &ws, &set.id).unwrap().is_none());
    for id in 2..=5 {
        edit(core, &ws, &set.id, &Edit::set_state(id, State::Done)).unwrap();
    }
    assert!(idle_news(core, &ws, &set.id).unwrap().is_some());
    assert!(idle_news(core, &ws, &set.id).unwrap().is_none());
}

fn ids(tasks: &[Task]) -> Vec<u32> {
    tasks.iter().map(|t| t.id).collect()
}

#[test]
fn a_task_says_which_of_two_repositories_of_one_name_it_is_in() {
    let sb = Sandbox::new();
    let core = &sb.state;
    let ws = core.save_workspace("Work".into(), None).unwrap();
    let trees = ["billing", "shop"].map(|folder| {
        let repo = crate::os::canonical(&sb.clone_pair(&format!("{folder}/api"))).unwrap();
        let path = repo.display().to_string();
        core.add_folder(Some(ws.clone()), path.clone()).unwrap();
        marks::mark_repo(core, &path).unwrap();
        let tree = sb.path(&format!("{folder}-tree")).display().to_string();
        sb.git(&repo, &["worktree", "add", "-qb", "topic", &tree]);
        tree
    });
    let set = adopt(core, &ws, "Topic", &trees).unwrap();
    let on = |repo: &str| Item {
        repo: Some(repo.into()),
        ..add(repo)
    };
    let plan = items(vec![on("api"), on("shop/api")]);
    edit_as_lead(core, &ws, &set.id, &plan, lead()).unwrap();
    let (list, started) = claim(core, &ws, &set.id, free).unwrap();
    assert_eq!(ids(&started), [2]);
    assert_eq!(started[0].run.as_ref().unwrap().home, set.members[1].path);
    let why = list.tasks[0].why.as_deref();
    assert_eq!(why, Some("Say which api, with its folder"));
}

/// Task `id` with its worktree open and `file` committed in it.
fn worked(sb: &Sandbox, ws: &str, set: &Workset, file: &str, text: &str) -> (Run, StepReport) {
    let core = &sb.state;
    let list = edit(
        core,
        ws,
        &set.id,
        &Edit::add(format!("Write {file}"), State::Now),
    )
    .unwrap();
    let id = list.tasks.last().unwrap().id;
    let (_, started) = claim(core, ws, &set.id, free).unwrap();
    let task = started.iter().find(|t| t.id == id).unwrap();
    let run = tree::open(core, (ws, &set.id), task, &Cancel::default()).unwrap();
    change_task(core, (ws, &set.id), id, |t| t.run = Some(run.clone())).unwrap();
    let sha = sb.commit(Path::new(&run.tree), file, text, "Work");
    let report = StepReport {
        sha,
        summary: "Done".into(),
    };
    (run, report)
}

#[test]
fn finished_work_goes_into_the_mission_s_branch_one_after_the_other() {
    let sb = Sandbox::new();
    let (repo, ws, set) = mission(&sb);
    let core = &sb.state;
    let home = Path::new(&set.members[0].path);
    let command = if cfg!(windows) {
        "if exist a.txt if exist b.txt exit /b 1"
    } else {
        "test ! -f a.txt || test ! -f b.txt"
    };
    let check = Definition {
        name: gate::NAME.into(),
        command: command.into(),
        agents: Agents::Start,
        ..Definition::default()
    };
    let (a, a_done) = worked(&sb, &ws, &set, "a.txt", "a");
    let (b, b_done) = worked(&sb, &ws, &set, "b.txt", "b");
    let Joined::At(sha) = tree::join(core, &a, "A", &a_done).unwrap() else {
        panic!("nothing clashes");
    };
    let cancel = Cancel::default();
    assert_eq!(
        tree::check(core, &a, &sha, "a1", &cancel).unwrap(),
        Check::None
    );
    processes::save(core, &repo, &check).unwrap();
    assert_eq!(
        tree::check(core, &a, &sha, "a2", &cancel).unwrap(),
        Check::Passed
    );
    assert_eq!(tree::land(core, &a, &sha).unwrap(), Landed::Yes);
    assert!(home.join("a.txt").exists());

    assert_eq!(tree::land(core, &b, &b_done.sha).unwrap(), Landed::Moved);
    let Joined::At(sha) = tree::join(core, &b, "B", &b_done).unwrap() else {
        panic!("nothing clashes");
    };
    assert!(matches!(
        tree::check(core, &b, &sha, "b1", &cancel).unwrap(),
        Check::Failed { .. }
    ));
    assert!(!home.join("b.txt").exists());

    tree::remove(core, &a).unwrap();
    tree::remove(core, &b).unwrap();
    assert!(!Path::new(&a.tree).exists() && !Path::new(&b.tree).exists());
    let left = sb.git(
        &repo,
        &[
            "branch",
            "--list",
            "--format=%(refname:short)",
            "detached-task/*",
        ],
    );
    assert_eq!(left.trim(), b.branch);
}

#[test]
fn work_that_clashes_goes_back_and_the_owner_s_edits_stay() {
    let sb = Sandbox::new();
    let (_, ws, set) = mission(&sb);
    let core = &sb.state;
    let home = Path::new(&set.members[0].path);
    let (a, a_done) = worked(&sb, &ws, &set, "a.txt", "one");
    let (b, b_done) = worked(&sb, &ws, &set, "a.txt", "two");
    fs::write(home.join("a.txt"), "mine").unwrap();
    let Landed::Blocked(why) = tree::land(core, &a, &a_done.sha).unwrap() else {
        panic!("the owner's file is in the way");
    };
    assert!(why.contains("a.txt"), "{why}");
    assert_eq!(fs::read_to_string(home.join("a.txt")).unwrap(), "mine");
    fs::remove_file(home.join("a.txt")).unwrap();
    fs::write(home.join("notes.txt"), "mine").unwrap();
    assert_eq!(tree::land(core, &a, &a_done.sha).unwrap(), Landed::Yes);
    assert!(home.join("notes.txt").exists());

    let Joined::Conflict(with, files) = tree::join(core, &b, "B", &b_done).unwrap() else {
        panic!("both changed a.txt");
    };
    assert_eq!((with, files), (a_done.sha, vec!["a.txt".to_owned()]));
    let clean = sb.git(Path::new(&b.tree), &["status", "--porcelain"]);
    assert!(clean.is_empty());

    fs::write(Path::new(&b.tree).join("left.txt"), "?").unwrap();
    assert!(tree::join(core, &b, "B", &b_done).is_err());
}

#[test]
fn work_goes_into_the_local_main_when_the_owner_said_so() {
    let sb = Sandbox::new();
    let (repo, ws, set) = mission(&sb);
    let core = &sb.state;
    let name = repo.display().to_string();
    assert_eq!(Goes::of(&core.get_settings(), &name), Goes::MergeRequest);
    Goes::Main.set(core, name.clone()).unwrap();
    assert_eq!(Goes::of(&core.get_settings(), &name), Goes::Main);

    let (a, a_done) = worked(&sb, &ws, &set, "a.txt", "a");
    let own = sb.commit(&repo, "own.txt", "own", "The owner's");
    let Joined::At(sha) = tree::join(core, &a, "A", &a_done).unwrap() else {
        panic!("nothing clashes");
    };
    assert_eq!(tree::land(core, &a, &sha).unwrap(), Landed::Yes);
    assert_eq!(sb.git(&repo, &["rev-parse", "HEAD"]).trim(), sha);
    assert!(repo.join("a.txt").exists());
    assert!(!sb.git(&repo, &["merge-base", &own, &sha]).is_empty());
    let there = sb.git(&repo, &["rev-parse", "origin/HEAD"]);
    assert_ne!(there.trim(), sha);
    tree::remove_all(core, &ws, &set.id, None).unwrap();
    assert!(!Path::new(&a.tree).exists());
}

#[test]
fn a_dropped_task_keeps_its_unfinished_work_on_its_branch() {
    let sb = Sandbox::new();
    let (repo, ws, set) = mission(&sb);
    let (a, _) = worked(&sb, &ws, &set, "a.txt", "a");
    fs::write(Path::new(&a.tree).join("half.txt"), "half").unwrap();
    tree::remove(&sb.state, &a).unwrap();
    assert!(!Path::new(&a.tree).exists());
    let half = format!("{}:half.txt", a.branch);
    assert_eq!(sb.git(&repo, &["show", &half]).trim(), "half");
    let list = List {
        over: vec![a.clone()],
        ..Default::default()
    };
    change(&sb.state, &ws, &set.id, |l| {
        *l = list;
        Ok(())
    })
    .unwrap();
    assert!(all(&sb.state, &ws).unwrap().contains_key(&set.id));
    tree::remove(&sb.state, &a).unwrap();
}

#[test]
fn work_on_a_detached_head_stays_on_a_branch() {
    let sb = Sandbox::new();
    let (repo, ws, set) = mission(&sb);
    let core = &sb.state;
    let (a, _) = worked(&sb, &ws, &set, "a.txt", "a");
    let tree = Path::new(&a.tree);
    sb.git(tree, &["switch", "-q", "--detach"]);
    // A person without an identity in git loses nothing either.
    sb.git(&repo, &["config", "user.name", ""]);
    fs::write(tree.join("half.txt"), "half").unwrap();
    let kept = tree::remove(core, &a).unwrap();
    assert!(!tree.exists());
    assert_eq!(kept.len(), 1, "one branch holds all: {kept:?}");
    for (file, text) in [("a.txt", "a"), ("half.txt", "half")] {
        let at = format!("{}:{file}", kept[0]);
        assert_eq!(sb.git(&repo, &["show", &at]).trim(), text);
    }
}

#[test]
fn worktrees_of_tasks_go_with_the_worktree_they_worked_for_and_stay_with_it() {
    use crate::sessions::{Job, archive, delete_checkouts, delete_preview, remove_checked};
    let sb = Sandbox::new();
    let (repo, ws, set) = mission(&sb);
    let core = &sb.state;
    let cancel = Cancel::default();
    let (a, _) = worked(&sb, &ws, &set, "a.txt", "a");
    let home = Path::new(&set.members[0].path);
    fs::write(home.join("draft.txt"), "mine").unwrap();
    archive(core, &ws, &set.id).unwrap();
    let plan = delete_preview(core, &ws, std::slice::from_ref(&set.id)).unwrap();
    assert_eq!(plan[0].tasks, 1);
    let left = delete_checkouts(core, &ws, &set.id, &cancel).unwrap();
    assert!(left.keeps_record() && Path::new(&a.tree).exists());

    fs::remove_file(home.join("draft.txt")).unwrap();
    let job = Job {
        ws: &ws,
        id: &set.id,
        repo: &set.members[0].repo,
        cancel: &cancel,
        progress: &|_| {},
    };
    let (_, kept) = remove_checked(core, job, false, false, None).unwrap();
    assert!(!home.exists() && !Path::new(&a.tree).exists());
    assert_eq!(kept, [a.branch.as_str()]);
    let file = format!("{}:a.txt", a.branch);
    assert_eq!(sb.git(&repo, &["show", &file]).trim(), "a");
}

#[test]
fn nothing_starts_while_the_limit_is_out() {
    let sb = Sandbox::new();
    let core = &sb.state;
    let now = u64::try_from(crate::council::record::now()).unwrap();
    let window = |used| Limit {
        name: "5h".into(),
        used,
        resets: Some(now + 3_600_000),
        read_at: now,
        of: vec![],
        disabled: false,
    };
    limits::record(core, "claude", None, &[window(99.)]).unwrap();
    assert_eq!(short(core, "claude", None, false, false), None);
    limits::record(core, "claude", None, &[window(100.)]).unwrap();
    let why = short(core, "claude", None, false, false).unwrap();
    assert!(
        why.starts_with("Waits for the usage limit, until "),
        "{why}"
    );
    assert!(!why.ends_with(" UTC"), "{why}");
    assert_eq!(short(core, "codex", None, false, false), None);
}

#[test]
fn antigravity_1_6_3_and_claude_fable_only_hold_their_own_models() {
    let sb = Sandbox::new();
    let core = &sb.state;
    let raw = br#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.3,"reset_time":"2026-12-25T09:31:08Z"},{"id":"gemini-5h","window":"5h","remaining_fraction":0.99,"reset_time":"2026-12-23T23:34:43Z"}]},{"name":"Claude and GPT models","buckets":[{"id":"3p-weekly","window":"weekly","remaining_fraction":0,"reset_time":"2026-12-25T09:03:16Z"},{"id":"3p-5h","window":"5h","disabled":true,"remaining_fraction":1}]}]}}}"#;
    let now = u64::try_from(crate::council::record::now()).unwrap();
    let mut agy = crate::adapters::parse_antigravity_limits(raw, now).unwrap();
    assert_eq!(agy.iter().filter(|w| !w.disabled).count(), 3);
    for w in &mut agy {
        w.resets = Some(now + 3_600_000);
    }
    limits::record(core, "antigravity", None, &agy).unwrap();
    assert_eq!(
        limits::Snapshot::load(core)
            .unwrap()
            .windows("antigravity", None)
            .len(),
        3
    );
    assert_eq!(
        short(core, "antigravity", Some("gemini-4-neon"), false, false),
        None
    );
    assert_eq!(short(core, "antigravity", None, false, false), None);
    let why = short(core, "antigravity", Some("claude-opus-5-6"), false, false).unwrap();
    assert!(
        why.starts_with("Waits for the usage limit, until "),
        "{why}"
    );
    assert!(!why.ends_with(" UTC"), "{why}");

    let claude = [
        Limit {
            name: "5h".into(),
            used: 30.,
            resets: Some(now + 3_600_000),
            read_at: now,
            of: vec![],
            disabled: false,
        },
        Limit {
            name: "Fable".into(),
            used: 100.,
            resets: Some(now + 7_200_000),
            read_at: now,
            of: vec!["fable".into()],
            disabled: false,
        },
    ];
    limits::record(core, "claude", None, &claude).unwrap();
    assert_eq!(
        short(core, "claude", Some("claude-opus-5-6"), false, false),
        None
    );
    assert!(short(core, "claude", Some("claude-fable-5-2"), false, false).is_some());
}

/// What 0.11.2 left of a plan that ran when it was updated: three steps, the first one done.
fn old_plan(sb: &Sandbox, repo: &Path, owner: (&str, &str), id: &str, tasks: Option<&[u32]>) {
    let dir = repo.join(".git/detached/loop").join(id);
    fs::create_dir_all(&dir).unwrap();
    let step = |item: &str| serde_json::json!({"item": item, "check": "make", "paths": ["src"]});
    let tree = sb.path("topic").display().to_string();
    let saved = serde_json::json!([
        {"plan": {"repo": tree, "branch": "topic", "budget": 900,
            "steps": [step("Parse"), step("Print"), step("Document")]},
         "owner": owner, "conductor": "lead", "provider": "claude", "start": "1".repeat(40)},
        {"step": {"plan": id, "index": 2, "item": "Print", "attempts": 1}, "spent": 5,
         "phase": {"Ready": {"hint": null, "reset": null}}, "tasks": tasks},
    ]);
    fs::write(dir.join("active.json"), saved.to_string()).unwrap();
}

#[test]
fn a_plan_that_ran_at_the_update_stops_in_the_list_and_says_so_once() {
    let sb = Sandbox::new();
    let (repo, ws, set) = mission(&sb);
    let core = &sb.state;
    let by = |title: &str, done: bool| Item {
        by: Some("loop:p1".into()),
        done: Some(done),
        ..add(title)
    };
    let steps = vec![by("Parse", true), by("Print", false), by("Document", false)];
    edit(core, &ws, &set.id, &items(steps)).unwrap();
    old_plan(&sb, &repo, (&ws, &set.id), "p1", Some(&[1, 2, 3]));
    old_plan(&sb, &repo, (&ws, "gone"), "p2", None);

    let stopped = stop_old_plans(core);
    assert_eq!(stopped.len(), 1);
    assert_eq!(
        (stopped[0].lead.as_str(), &stopped[0].owner.1),
        ("lead", &set.id)
    );
    assert!(stopped[0].text.contains("on topic stopped at step 2"));
    let said = |list: &List| -> Vec<(State, Option<String>, Vec<u32>, String)> {
        let row = |t: &Task| {
            (
                t.state,
                t.why.clone().map(String::from),
                t.after.clone(),
                t.check.clone(),
            )
        };
        list.tasks.iter().map(row).collect()
    };
    let why = Some("The plan stopped with an update of Detached".to_owned());
    let left = [
        (State::Stuck, why, vec![], "make".to_owned()),
        (State::Later, None, vec![2], "make".to_owned()),
    ];
    let after = list(core, &ws, &set.id).unwrap();
    assert_eq!(said(&after)[0].0, State::Done);
    assert_eq!(said(&after)[1..], left);

    assert!(stop_old_plans(core).is_empty());
    assert!(repo.join(".git/detached/loop/p1/ended").is_file());
    assert!(repo.join(".git/detached/loop/p2/ended").is_file());
}

#[test]
fn a_plan_the_list_never_had_is_written_into_it() {
    let sb = Sandbox::new();
    let (repo, ws, set) = mission(&sb);
    old_plan(&sb, &repo, (&ws, &set.id), "p1", None);
    // A list that cannot be changed keeps the plan for the next start.
    let file = file(&sb.state, &ws, &set.id).unwrap();
    fs::write(&file, "{").unwrap();
    assert!(stop_old_plans(&sb.state).is_empty());
    fs::remove_file(&file).unwrap();
    assert_eq!(stop_old_plans(&sb.state).len(), 1);
    let list = list(&sb.state, &ws, &set.id).unwrap();
    let rows: Vec<_> = list.tasks.iter().map(|t| (&*t.title, t.state)).collect();
    let want = [
        ("Parse", State::Done),
        ("Print", State::Stuck),
        ("Document", State::Later),
    ];
    assert_eq!(rows, want);
}

#[cfg(unix)]
#[test]
fn landing_into_main_holds_the_main_checkout_lock() {
    use std::io::Read;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;
    use std::sync::Arc;

    let sb = Sandbox::new();
    let (repo, ws, set) = mission(&sb);
    Goes::Main
        .set(&sb.state, repo.display().to_string())
        .unwrap();
    let (a, a_done) = worked(&sb, &ws, &set, "a.txt", "a");
    let Joined::At(sha) = tree::join(&sb.state, &a, "A", &a_done).unwrap() else {
        panic!("nothing clashes");
    };

    let enter = sb.path("enter.fifo");
    let go = sb.path("go.fifo");
    let status = Command::new("mkfifo").args([&enter, &go]).status().unwrap();
    assert!(status.success());

    let probe = sb.path("git-probe");
    let script = "#!/bin/sh\n\
if [ \"$1\" = \"-C\" ] && [ \"$(cd \"$2\" && pwd -P)\" = \"$PROBE_REPO\" ]; then\n\
  case \"$*\" in\n\
    *\"merge --ff-only\"*)\n\
      printf x > \"$PROBE_ENTER\"\n\
      read _ < \"$PROBE_GO\"\n\
      ;;\n\
  esac\n\
fi\n\
exec \"$PROBE_GIT\" \"$@\"\n";
    fs::write(&probe, script).unwrap();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o755)).unwrap();

    let real_git = sb.state.env().git.clone();
    {
        let mut env = sb.state.env.write().unwrap();
        env.git = probe;
        env.vars.extend([
            ("PROBE_GIT".into(), real_git.display().to_string()),
            ("PROBE_REPO".into(), repo.display().to_string()),
            ("PROBE_ENTER".into(), enter.display().to_string()),
            ("PROBE_GO".into(), go.display().to_string()),
        ]);
    }

    let Sandbox { dir: _dir, state } = sb;
    let core = Arc::new(state);
    let worker = {
        let (core, run, sha) = (core.clone(), a, sha);
        std::thread::spawn(move || tree::land(&core, &run, &sha))
    };

    let mut byte = [0u8; 1];
    fs::File::open(&enter)
        .unwrap()
        .read_exact(&mut byte)
        .unwrap();
    let held = core.locks.get(&repo).try_lock().is_err();
    fs::write(&go, "\n").unwrap();

    assert_eq!(worker.join().unwrap().unwrap(), Landed::Yes);
    assert!(held, "landing into main must hold the main checkout lock");
}

#[test]
fn an_owner_task_longer_than_80_characters_goes_into_brief() {
    let sb = Sandbox::new();
    let (ws, set) = new_mission(&sb.state, None).unwrap();
    let core = &sb.state;

    let long = "Migrate the authentication middleware to validate refresh tokens across all workspaces and keep sessions alive";
    assert!(long.chars().count() > 80);
    let list = edit(core, &ws, &set.id, &Edit::add(long.into(), State::Next)).unwrap();
    assert!(list.tasks[0].title.chars().count() <= 80);
    assert!(!list.tasks[0].title.is_empty());
    assert_eq!(list.tasks[0].brief, long);

    let wide = format!("  {}  ", "é".repeat(90));
    let list = edit(core, &ws, &set.id, &Edit::add(wide.clone(), State::Next)).unwrap();
    assert!(list.tasks[1].title.chars().count() <= 80);
    assert!(!list.tasks[1].title.is_empty());
    assert_eq!(list.tasks[1].brief, wide.trim());

    let short = Edit::add("Short task".into(), State::Next);
    let list = edit(core, &ws, &set.id, &short).unwrap();
    assert_eq!(list.tasks[2].title, "Short task");
    assert!(list.tasks[2].brief.is_empty());
}

#[test]
fn a_change_is_told_as_saved_though_the_notes_of_it_are_not() {
    let sb = Sandbox::new();
    let (_, ws, set) = mission(&sb);
    let file = file(&sb.state, &ws, &set.id).unwrap();
    // No file can be written where a folder stands.
    fs::create_dir_all(file.with_file_name("memory.md").join("in the way")).unwrap();
    edit(&sb.state, &ws, &set.id, &items(vec![add("Parse")])).unwrap();
    assert_eq!(list(&sb.state, &ws, &set.id).unwrap().tasks.len(), 1);
}

#[test]
fn a_call_made_again_links_to_the_task_it_made_before() {
    let sb = Sandbox::new();
    let (ws, set) = new_mission(&sb.state, None).unwrap();
    let new = |title, receipt: &str, after: &[i64]| Item {
        receipt: Some(receipt.into()),
        after: Some(after.to_vec()),
        ..add(title)
    };
    let first = new("Parse", "r1", &[]);
    edit(&sb.state, &ws, &set.id, &items(vec![first.clone()])).unwrap();
    let again = items(vec![first, new("Test", "r2", &[-1])]);
    let list = edit(&sb.state, &ws, &set.id, &again).unwrap();
    assert_eq!(ids(&list.tasks), [1, 2]);
    assert_eq!(list.task(2).unwrap().after, [1]);
    assert!(list.for_lead().tasks.iter().all(|t| t.receipt.is_none()));
}

#[test]
fn a_started_task_does_not_restart_past_a_pause() {
    let sb = Sandbox::new();
    let (_, ws, set) = mission(&sb);
    let core = &sb.state;
    edit(core, &ws, &set.id, &Edit::pause(true)).unwrap();
    edit(core, &ws, &set.id, &Edit::add("One".into(), State::Later)).unwrap();
    edit(core, &ws, &set.id, &Edit::start_now(1)).unwrap();
    let (list, started) = claim(core, &ws, &set.id, free).unwrap();
    assert_eq!(ids(&started), [1]);
    assert!(!list.task(1).unwrap().at_once);
    change_task(core, (&ws, &set.id), 1, |t| {
        (t.state, t.why) = (State::Next, None);
    })
    .unwrap();
    assert!(claim(core, &ws, &set.id, free).unwrap().1.is_empty());
}

#[test]
fn a_task_moved_to_another_repository_opens_a_fresh_worktree() {
    let sb = Sandbox::new();
    let core = &sb.state;
    let ws = core.save_workspace("Work".into(), None).unwrap();
    let repos = ["api", "web"].map(|name| {
        let repo = crate::os::canonical(&sb.clone_pair(name)).unwrap();
        let path = repo.display().to_string();
        core.add_folder(Some(ws.clone()), path.clone()).unwrap();
        marks::mark_repo(core, &path).unwrap();
        let tree = sb.path(&format!("{name}-tree")).display().to_string();
        sb.git(&repo, &["worktree", "add", "-qb", "topic", &tree]);
        (repo, tree)
    });
    let trees: Vec<String> = repos.iter().map(|(_, tree)| tree.clone()).collect();
    let set = adopt(core, &ws, "Topic", &trees).unwrap();
    let first = Item {
        repo: Some("api".into()),
        state: Some(State::Now),
        ..add("Move me")
    };
    edit(core, &ws, &set.id, &items(vec![first])).unwrap();
    let (_, started) = claim(core, &ws, &set.id, free).unwrap();
    let old = tree::open(core, (&ws, &set.id), &started[0], &Cancel::default()).unwrap();
    change_task(core, (&ws, &set.id), 1, |t| t.run = Some(old.clone())).unwrap();
    sb.commit(Path::new(&old.tree), "draft.txt", "draft", "Draft");

    edit(core, &ws, &set.id, &Edit::set_state(1, State::Later)).unwrap();
    edit(core, &ws, &set.id, &Edit::set_state(1, State::Next)).unwrap();
    let (same, started) = claim(core, &ws, &set.id, free).unwrap();
    assert_eq!(started[0].run.as_ref().unwrap().tree, old.tree);
    assert!(same.over.is_empty());

    edit(core, &ws, &set.id, &Edit::set_state(1, State::Later)).unwrap();
    let moved = Item {
        id: Some(1),
        repo: Some("web".into()),
        state: Some(State::Next),
        ..Item::default()
    };
    edit(core, &ws, &set.id, &items(vec![moved])).unwrap();
    let (list, started) = claim(core, &ws, &set.id, free).unwrap();
    let next = started[0].run.as_ref().unwrap();
    assert_eq!(next.home, set.members[1].path);
    assert!(next.tree.is_empty(), "old worktree stayed: {}", next.tree);
    assert_eq!(list.over, std::slice::from_ref(&old));

    let kept = tree::remove(core, &list.over[0]).unwrap();
    assert_eq!(kept, [old.branch.as_str()]);
    let file = format!("{}:draft.txt", old.branch);
    assert_eq!(sb.git(&repos[0].0, &["show", &file]).trim(), "draft");

    let fresh = tree::open(core, (&ws, &set.id), &started[0], &Cancel::default()).unwrap();
    let common = crate::git::git_common_dir(&core.env(), Path::new(&fresh.tree)).unwrap();
    let web_common = crate::git::git_common_dir(&core.env(), &repos[1].0).unwrap();
    assert_eq!(crate::os::real(&common), crate::os::real(&web_common));
}

#[test]
fn a_retried_check_runs_again_and_a_rebase_in_the_mission_waits() {
    let sb = Sandbox::new();
    let (repo, ws, set) = mission(&sb);
    let core = &sb.state;
    let home = Path::new(&set.members[0].path);
    let marker = sb.path("db-ok");
    let command = if cfg!(windows) {
        format!("if not exist \"{}\" exit /b 1", marker.display())
    } else {
        format!("test -f '{}'", marker.display())
    };
    let check = Definition {
        name: gate::NAME.into(),
        command,
        agents: Agents::Start,
        ..Definition::default()
    };
    processes::save(core, &repo, &check).unwrap();
    let (run, report) = worked(&sb, &ws, &set, "a.txt", "a");
    let cancel = Cancel::default();
    let task = list(core, &ws, &set.id).unwrap().task(1).unwrap().clone();
    assert!(matches!(
        tree::deliver(core, &task, &run, &report, &cancel).unwrap(),
        Delivery::Again(Stuck::Check { .. })
    ));

    fs::write(&marker, "ok").unwrap();
    change_task(core, (&ws, &set.id), 1, |t| {
        t.state = State::Stuck;
        t.run.as_mut().unwrap().attempts = 1;
    })
    .unwrap();
    edit(core, &ws, &set.id, &Edit::start_now(1)).unwrap();
    let (_, started) = claim(core, &ws, &set.id, free).unwrap();
    let retried = &started[0];
    let retried_run = retried.run.as_ref().unwrap();
    match tree::deliver(core, retried, retried_run, &report, &cancel).unwrap() {
        Delivery::Done(_) => {}
        Delivery::Again(why) => panic!("check did not run again: {why:?}"),
        Delivery::Blocked(why) => panic!("unexpectedly blocked: {why}"),
    }
    assert!(home.join("a.txt").exists());

    let (run2, report2) = worked(&sb, &ws, &set, "b.txt", "b");
    let task2 = list(core, &ws, &set.id).unwrap().task(2).unwrap().clone();
    sb.commit(&repo, "clash.txt", "main", "Main change");
    sb.commit(home, "clash.txt", "topic", "Topic change");
    let out = crate::git::runner::run(
        &core.env(),
        home,
        &["rebase", "main"],
        crate::git::runner::Kind::Write,
        crate::git::runner::Opts::default(),
    )
    .unwrap();
    assert_ne!(out.code, 0, "expected rebase conflict");
    assert!(
        crate::git::status::status(&core.env(), home)
            .unwrap()
            .in_progress
            .is_some()
    );
    match tree::deliver(core, &task2, &run2, &report2, &cancel).unwrap() {
        Delivery::Blocked(why) => assert!(why.contains("Git operation"), "{why}"),
        Delivery::Again(why) => panic!("sent back to worker during rebase: {why:?}"),
        Delivery::Done(_) => panic!("landed during rebase"),
    }
    sb.git(home, &["rebase", "--abort"]);
    match tree::deliver(core, &task2, &run2, &report2, &cancel).unwrap() {
        Delivery::Done(_) => {}
        Delivery::Again(why) => panic!("failed after rebase abort: {why:?}"),
        Delivery::Blocked(why) => panic!("still blocked after rebase abort: {why}"),
    }
    assert!(home.join("b.txt").exists());
}

#[test]
fn idle_news_waits_while_tasks_are_waiting_stuck_or_blocked_in_next() {
    let sb = Sandbox::new();
    let (_, ws, set) = mission(&sb);
    let core = &sb.state;
    let plan = items(vec![
        add("Ask owner"),
        Item {
            after: Some(vec![-1]),
            ..add("Follow up")
        },
        add("Independent"),
        Item {
            state: Some(State::Later),
            ..add("Maybe later")
        },
    ]);
    edit_as_lead(core, &ws, &set.id, &plan, lead()).unwrap();
    edit(core, &ws, &set.id, &Edit::set_state(1, State::Waiting)).unwrap();
    edit(core, &ws, &set.id, &Edit::set_state(3, State::Now)).unwrap();
    edit(core, &ws, &set.id, &Edit::set_state(3, State::Done)).unwrap();
    assert!(idle_news(core, &ws, &set.id).unwrap().is_none());

    edit(core, &ws, &set.id, &Edit::set_state(1, State::Stuck)).unwrap();
    assert!(idle_news(core, &ws, &set.id).unwrap().is_none());

    // Task 2 stays blocked in Next while its prerequisite is in Later.
    edit(core, &ws, &set.id, &Edit::set_state(1, State::Later)).unwrap();
    assert!(idle_news(core, &ws, &set.id).unwrap().is_none());

    edit(core, &ws, &set.id, &Edit::set_state(2, State::Done)).unwrap();
    assert!(idle_news(core, &ws, &set.id).unwrap().is_some());
    assert!(idle_news(core, &ws, &set.id).unwrap().is_none());
}
