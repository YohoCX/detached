//! History: missions of the past, their chats, and what goes for good.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use detached_core::council::record::{Event, Record};
use detached_core::git::testutil::Sandbox;
use detached_core::processes::{self, Definition};
use detached_core::{chat_index, sessions};
use serde_json::{Value, json};

use crate::common;
use crate::common::mission::{topic, workspace};
use crate::hand::{Person, Place, everywhere};

/// A mission `<name> work` with a commit in a worktree of the repository `name`.
pub(crate) fn mission(sb: &Sandbox, name: &str) -> (String, PathBuf) {
    let repo = common::pushed(sb, name);
    let tree = sb.path(&format!("trees/{name}"));
    let at = tree.display().to_string();
    sb.git(
        &repo,
        &["worktree", "add", "-qb", &format!("topic-{name}"), &at],
    );
    sb.commit(&tree, "notes.txt", "As it was", "Notes");
    let set = sessions::adopt(&sb.state, &workspace(sb), &format!("{name} work"), &[at]).unwrap();
    (set.id, tree)
}

pub(crate) fn past(sb: &Sandbox, name: &str) -> (String, PathBuf) {
    let (id, tree) = mission(sb, name);
    sessions::archive(&sb.state, &workspace(sb), &id).unwrap();
    (id, tree)
}

/// Files that git leaves out.
fn ignored(sb: &Sandbox, tree: &Path) {
    sb.commit(tree, ".gitignore", "node_modules/\ndist/\n", "Ignore");
    common::write(tree, [("node_modules/index.js", ""), ("dist/app.js", "")]);
}

everywhere!(a_mission_is_found_by_each_of_its_repositories, |place| {
    let me = &mut Person::at(place, |sb| {
        topic(sb, &["api", "web"]);
        mission(sb, "docs");
    });
    me.goes_to("History");
    me.sees("2 missions");
    for repo in ["api", "web"] {
        me.press("Repository");
        me.press(repo);
        me.sees("1 mission ");
    }
});

fn rollout(id: &str) -> String {
    format!("rollout-2026-11-23T12-00-00-{id}.jsonl")
}

/// A past chat of Codex in the folder `at`; a later one has a greater `n`.
fn said(sb: &Sandbox, n: u64, at: &Path, words: &str) -> String {
    let id = format!("00000000-0000-0000-0000-{n:012}");
    let file = sb.path(&format!("codex/archived_sessions/{}", rollout(&id)));
    let meta = json!({"type": "session_meta", "payload": {"cwd": at}});
    let turn = json!({"type": "event_msg", "payload": {"type": "user_message", "message": words}});
    common::write(
        file.parent().unwrap(),
        [(file.clone(), format!("{meta}\n{turn}\n"))],
    );
    let file = fs::File::options().write(true).open(file).unwrap();
    file.set_modified(UNIX_EPOCH + Duration::from_secs(n))
        .unwrap();
    id
}

everywhere!(
    history_is_narrowed_read_and_brings_a_mission_back,
    |place| {
        let me = &mut Person::at(place, |sb| {
            mission(sb, "api");
            past(sb, "web");
            past(sb, "docs");
        });
        me.goes_to("History");
        me.sees("3 missions");
        me.press_by("Repository", "State");
        me.press("Archived");
        me.sees("2 missions");
        me.sees_no("Live");
        me.press("Repository");
        me.press("docs");
        me.sees("1 mission ");
        me.sees_no("web work");
        me.press("Repository");
        me.press("web");
        me.press("web work");
        me.sees("It has no saved chats");
        me.goes_to("History");
        me.press("web work");
        me.press("Bring back");
        me.sees("web · topic-web");
        me.restarts();
        me.goes_to("web work");
        me.goes_to("History");
        me.sees("3 missions");
        me.press_by("Repository", "State");
        me.press("Archived");
        me.sees("docs work");
        me.comes_to("only one is of the past", |look| {
            look.called("web work").len() == 1
        });
    }
);

everywhere!(
    a_mission_of_the_past_goes_for_good_unless_it_has_changes,
    |place| {
        let mut trees = vec![];
        let me = &mut Person::at(place, |sb| {
            trees = ["api", "web"].map(|name| past(sb, name).1).into();
            fs::write(trees[1].join("draft.txt"), "keep").unwrap();
        });
        me.goes_to("History");
        me.press_by("web work", "More");
        me.press("Delete…");
        me.sees("web: stays with its branch");
        me.sees("The mission and its chats stay in History while a worktree is there.");
        me.sees_no("go for good");
        me.press("Cancel");
        me.press_by("api work", "More");
        me.press("Delete…");
        me.sees("A line stays in History");
        assert!(trees[0].exists());
        me.press("Delete");
        me.sees("Deleted");
        assert!(!trees[0].exists() && trees[1].join("draft.txt").exists());
        me.press("api work");
        me.sees("It was deleted. This is all that is left.");
        me.sees_no("Bring back");
        me.press("Erase this line…");
        me.press("Erase");
        me.goes_to("History");
        me.sees("1 mission ");
        me.sees_no("api work");
    }
);

everywhere!(only_the_missions_one_has_found_are_deleted, |place| {
    let mut of = vec![];
    let me = &mut Person::at(place, |sb| {
        of = ["api", "web", "website"].map(|name| past(sb, name)).into();
        ignored(sb, &of[2].1);
    });
    me.goes_to("History");
    me.press_field("Find a mission");
    me.types("web");
    me.sees_no("api work");
    me.press_by("Repository", "More");
    me.press("Delete archived");
    me.press("All in the list…");
    me.sees("Delete 2 archived missions?");
    me.sees("worktree with 2 ignored paths");
    // One of them goes past the app.
    let all = me
        .sb
        .state
        .data_dir
        .join("workspaces")
        .join(workspace(&me.sb));
    fs::remove_dir_all(all.join("sessions").join(&of[1].0)).unwrap();
    me.press("Delete");
    me.sees("no longer exists");
    me.sees("Deleted");
    assert!(of[0].1.exists() && !of[2].1.exists());
});

everywhere!(worktrees_of_the_past_go_but_those_with_changes, |place| {
    let mut trees = vec![];
    let me = &mut Person::at(place, |sb| {
        trees = ["api", "web", "docs"].map(|name| past(sb, name).1).into();
        ignored(sb, &trees[0]);
        fs::write(trees[1].join("draft.txt"), "keep").unwrap();
    });
    me.goes_to("History");
    me.press_by("Repository", "More");
    me.press("Remove worktrees of archived…");
    me.sees("untracked file");
    me.comes_to("not all can go", |look| look.buttons("Remove 2") == 1);
    // What changed after it was looked at stays.
    fs::write(trees[2].join("draft.txt"), "new").unwrap();
    me.press("Remove 2");
    me.sees("has changes");
    me.press("Cancel");
    me.sees("3 missions");
    assert!(!trees[0].exists() && trees[1].exists() && trees[2].exists());
});

everywhere!(a_mission_is_deleted_once_nothing_runs_in_it, |place| {
    let mut tree = PathBuf::new();
    let me = &mut Person::at(place, |sb| {
        mission(sb, "api");
        tree = mission(sb, "web").1;
        let serve = Definition {
            name: "serve".into(),
            command: "sleep 600".into(),
            ..Definition::default()
        };
        processes::save(&sb.state, &tree, &serve).unwrap();
    });
    me.press("web work");
    me.press_tab("Files");
    me.press("notes.txt");
    me.finds_written("As it was");
    me.press("Edit");
    me.types("Wait longer. ");
    me.finds_written("Wait longer. ");
    me.restarts();
    me.goes_to("web work");
    me.key("secondary-6");
    me.press("Start");
    me.sees("Running");
    me.key("escape");
    me.goes_to("api work");
    me.menu_of("web work");
    me.press("Delete…");
    me.sees("notes.txt is not saved");
    me.press("Delete");
    me.sees("serve is running");
    assert!(tree.exists());
    me.press("Cancel");
    me.goes_to("web work");
    me.key("secondary-6");
    me.press("Stop");
    me.sees_no("Running");
    me.key("escape");
    me.menu_of("web work");
    me.press("Delete…");
    me.press("Delete");
    me.sees("notes.txt is kept as a draft");
    me.sees_no("web work");
    assert!(!tree.exists());
    me.press("Open");
    me.finds_written("Wait longer. ");
});

everywhere!(chats_of_no_mission_go_on_as_one_or_go_for_good, |place| {
    let mut broken = PathBuf::new();
    let me = &mut Person::at(place, |sb| {
        let codex = ("CODEX_HOME".into(), sb.path("codex").display().to_string());
        sb.state.env.write().unwrap().vars.push(codex);
        let (_, docs) = mission(sb, "docs");
        let (api, web) = (common::pushed(sb, "api"), common::pushed(sb, "web"));
        said(sb, 1, &api, "How do we ship it?");
        said(sb, 2, &docs, "Said in the mission");
        for (n, words) in [(3, "What did we ship?"), (4, "Deleted long ago")] {
            let id = said(sb, n, &web, words);
            chat_index::created(&sb.state, &id, "codex").unwrap();
            match n {
                3 => chat_index::archive(&sb.state, &id, true).unwrap(),
                _ => chat_index::deleted(&sb.state, &id, "codex").unwrap(),
            }
        }
        let id = said(sb, 5, &api, "Broken");
        broken = sb.path(&format!("codex/archived_sessions/{}", rollout(&id)));
        fs::rename(&broken, broken.with_extension("jsonl.zst")).unwrap();
    });
    me.goes_to("History");
    me.press_by("Repository", "More");
    me.press("Chats without a mission");
    me.sees("How do we ship it?");
    me.sees("000000000005");
    fs::rename(broken.with_extension("jsonl.zst"), &broken).unwrap();
    me.press("Retry");
    me.sees("Broken");
    me.sees_no("000000000005");
    me.sees_no("Retry");
    me.sees_no("Said in the mission");
    me.sees_no("Deleted long ago");
    me.press("Clear…");
    me.sees("Delete 1 chat?");
    me.press("Delete");
    me.sees_no("What did we ship?");
    me.press("How do we ship it?");
    me.press("Go on in a new mission");
    me.sees("What should we work on in How do we ship it?");
    me.finds_written("conversation");
});

everywhere!(every_chat_of_a_past_mission_is_read, |place| {
    let me = &mut Person::at(place, |sb| {
        let codex = ("CODEX_HOME".into(), sb.path("codex").display().to_string());
        sb.state.env.write().unwrap().vars.push(codex);
        let (_, tree) = past(sb, "api");
        for (n, words) in [(1, "How do we ship it?"), (2, "What did we ship?")] {
            said(sb, n, &tree, words);
        }
    });
    me.goes_to("History");
    me.press("api work");
    me.press("Chat");
    me.press("How do we ship it?");
    me.sees_no("What did we ship?");
});

/// The layout of 0.5.0 with the tabs of `docs`.
fn tabs(docs: Value) -> Value {
    let mut dock: Value =
        serde_json::from_str(include_str!("../fixtures/dock-0.5.0.json")).unwrap();
    let tab = |doc: &Value| {
        let panel = json!({"panel": {"doc": doc, "keep": true}});
        json!({"panel_name": "doc", "children": [], "info": panel})
    };
    let pane = &mut dock["center"]["children"][0];
    pane["children"] = docs.as_array().unwrap().iter().map(tab).collect();
    pane["info"]["tabs"]["active_index"] = json!(0);
    dock
}

#[gpui_kit::test]
fn what_an_old_version_had_open_is_still_there() {
    let me = &mut Person::at(Place::Here, |sb| {
        mission(sb, "api");
        let round = sb.path("repos/api/.git/detached/panels/topic/round");
        let kept = Event::Kept {
            participant: "finder".into(),
            branch: "kept".into(),
            dirty: false,
        };
        Record::create(&round).unwrap().append(0, &kept).unwrap();
        let repo = sb.path("repos/api");
        let closed = tabs(json!([
            {"File": {"repo": repo, "path": "README.md"}},
            {"CouncilTask": {"repo": repo, "task": "topic"}},
        ]));
        let gone = tabs(json!([{"GoneKind": {"path": "memento.txt"}}]));
        let open = format!("session.{}.main.layout", workspace(sb));
        let ui = json!({"dock.layout": closed, open: {"dock": gone, "focus": 0}});
        common::write(&sb.state.config_dir, [("ui.json", ui.to_string())]);
    });
    let opens = |me: &mut Person| {
        me.goes_to("History");
        me.press_by("Repository", "More");
        me.press("Chats without a mission");
        me.press("README.md");
        me.sees("hello");
    };
    opens(me);
    me.sees_no("Edit");
    me.goes_to("History");
    me.press("topic");
    me.press("Open");
    me.sees("finder kept kept");
    me.restarts();
    opens(me);
    me.press_tab("memento.txt");
    me.sees("“memento.txt” is not in this build");
    me.press("Close saved tab");
    me.sees_no("memento.txt");
}

#[test]
fn a_mission_an_older_version_laid_out_keeps_its_chat_files_and_tools() {
    let me = &mut Person::at(Place::Here, |sb| {
        let (id, tree) = mission(sb, "api");
        let tree = detached_core::os::canonical(&tree).unwrap();
        let file = json!({"File": {"repo": tree, "path": "notes.txt"}});
        let mut dock = tabs(json!([
            {"Chat": {"repo": tree, "n": 0}},
            "SessionOverview",
            {"Log": {"repo": tree}},
            "SessionArchive",
            file,
            {"Terminal": {"id": 0, "cwd": tree, "title": "old-shell"}},
        ]));
        let other = tabs(json!([file, {"Process": {"repo": tree}}]));
        let center = &mut dock["center"];
        let half = other["center"]["children"][0].clone();
        center["children"].as_array_mut().unwrap().push(half);
        center["info"]["stack"]["sizes"] = json!([600., 400.]);
        let halves = center["children"].as_array_mut().unwrap().iter_mut();
        for tab in halves.flat_map(|half| half["children"].as_array_mut().unwrap()) {
            let panel = &mut tab["info"]["panel"];
            (panel["workspace"], panel["session"]) = (json!(workspace(sb)), json!(id));
        }
        let key = format!("session.{}.{id}.layout", workspace(sb));
        let ui = json!({key: {"dock": dock, "focus": 1}});
        common::write(&sb.state.config_dir, [("ui.json", ui.to_string())]);
    });
    me.sizes(1600., 1000.);
    me.goes_to("api work");
    me.sees("old-shell");
    let look = me.stands_still();
    let once = [
        "What should we work on in api?",
        "Log · api",
        "Processes · api",
    ];
    assert_eq!(once.map(|words| look.times(words)), [1; 3]);
    assert_eq!(
        look.times("New chat"),
        0,
        "the chat stands beside the panel"
    );
    me.press_tab("Files");
    me.press("Close notes.txt");
    me.sees_no("Close notes.txt");
}

#[test]
fn alerts_an_older_version_had_turned_off_stay_off() {
    let me = &mut Person::at(Place::Here, |sb| {
        let off = json!({"waiting.desktopAlerts": false}).to_string();
        common::write(&sb.state.config_dir, [("ui.json", off)]);
    });
    me.opens_settings("General", "Alerts");
    me.has_set("Tell me", "Never");
    me.press("When I am needed");
    me.restarts();
    me.opens_settings("General", "Alerts");
    me.has_set("Tell me", "When I am needed");
}

#[test]
fn past_chats_keep_their_mission_name_and_remote_paths() {
    let me = &mut crate::work::begins_to(
        Place::OtherWorkspace,
        "Retry payments\nfake: say Payments wait",
        "{}",
    );
    me.hears("Payments wait");
    me.menu_of("Retry payments");
    me.press("Archive");
    me.sees("Retry payments is in History");
    me.key("secondary-o");
    me.press("Default");
    me.comes_to("still in Work", |l| l.buttons("Default") > 0);
    me.goes_to("History");
    me.press("Retry payments");
    me.sees("Payments wait");
    me.sees("Claude Agent · Retry payments");

    let me = &mut crate::work::begins_to(
        Place::OtherMachine,
        "Retry payments\nfake: say Payments wait",
        "{}",
    );
    me.hears("Payments wait");
    me.menu_of("Retry payments");
    me.press("Archive");
    me.sees("Retry payments is in History");
    let remote_file = std::env::home_dir().map(|home| home.join("remote-only").join("config.toml"));
    if let Some(remote_file) = &remote_file {
        let projects = me.sb.path("claude/projects");
        let kept = me.until("transcript file not written", |_| {
            fs::read_dir(&projects)
                .ok()?
                .flatten()
                .flat_map(|dir| {
                    fs::read_dir(dir.path())
                        .ok()
                        .into_iter()
                        .flatten()
                        .flatten()
                })
                .map(|file| file.path())
                .find(|path| path.extension().is_some_and(|e| e == "jsonl"))
        });
        let mut lines = fs::read_to_string(&kept).unwrap();
        let last: Value = serde_json::from_str(lines.lines().last().unwrap()).unwrap();
        let session = last["sessionId"].clone();
        let mut before = last["uuid"].clone();
        for (role, uuid, content) in [
            (
                "assistant",
                "read-tool",
                json!([{"type": "tool_use", "id": "t1", "name": "Read", "input": {"file_path": remote_file}}]),
            ),
            (
                "user",
                "read-result",
                json!([{"type": "tool_result", "tool_use_id": "t1", "content": "ok"}]),
            ),
        ] {
            let row = json!({
                "type": role, "uuid": uuid, "parentUuid": before, "sessionId": session,
                "message": {"role": role, "content": content}
            });
            lines.push_str(&format!("{row}\n"));
            before = json!(uuid);
        }
        fs::write(&kept, lines).unwrap();
    }
    me.goes_to("History");
    me.press("Retry payments");
    me.sees("Payments wait");
    me.sees("Claude Agent · Retry payments");
    if let Some(remote_file) = &remote_file {
        me.press("Worked");
        let expected = format!("Read {}", remote_file.display());
        me.sees(&expected);
        me.sees_no("~/remote-only");
    }
}
