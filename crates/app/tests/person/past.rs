//! History: missions of the past, their chats, and what goes for good.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use detached_core::council::record::{Event, Record};
use detached_core::git::testutil::Sandbox;
use detached_core::processes::{self, Definition};
use detached_core::{api, chat_index, sessions};
use kernel::workspace::Workspace;
use serde_json::{Value, json};

use crate::common;
use crate::common::mission::{topic, workspace};
use crate::hand::{Person, Place, everywhere};
use crate::work::{begins_over, begins_to};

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
pub(crate) fn said(sb: &Sandbox, n: u64, at: &Path, words: &str) -> String {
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

/// A mission in whose chat a person `does` something, deleted but for a worktree with a change and
/// brought back.
fn deleted_and_back(place: Place, does: impl FnOnce(&mut Person)) -> Person {
    let mut of = None;
    let mut me = Person::at(place, |sb| {
        let topic = topic(sb, &["api", "web"]);
        fs::write(topic.trees[1].join("draft.txt"), "keep").unwrap();
        of = Some(topic);
    });
    me.press("Retry payments");
    me.sees("What should we work on");
    does(&mut me);
    me.menu_of("Retry payments");
    me.press("Delete…");
    me.sees("web: stays with its branch");
    me.press("Delete");
    me.sees_no("web: stays with its branch");
    let trees = of.unwrap().trees;
    assert!(!trees[0].exists() && trees[1].join("draft.txt").exists());
    me.goes_to("History");
    me.press("Retry payments");
    me.press("Bring back");
    me.sees("api: its worktree is made again from retry.");
    me.press_by("Cancel", "Bring back");
    me
}

everywhere!(
    what_waits_in_a_mission_outlives_a_deletion_that_leaves_a_worktree,
    |place| {
        let mut me = deleted_and_back(place, |me| {
            me.types("Mend it\nfake: wait never");
            me.key("enter");
            me.sees("Thinking");
            me.types("Then wait longer");
            me.key("enter");
            me.sees("Then wait longer");
        });
        // The stop gave it back to the box; no one has a box on the other machine.
        match place {
            Place::OtherMachine => me.sees("Then wait longer"),
            _ => me.finds_written("Then wait longer"),
        }
    }
);

everywhere!(
    what_was_typed_and_never_sent_outlives_such_a_deletion,
    |place| {
        let mut me = deleted_and_back(place, |me| {
            me.types("Look at the docs");
            me.finds_written("Look at the docs");
        });
        me.finds_written("Look at the docs");
    }
);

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

/// The file `name` somewhere under `folder`.
fn under(folder: &Path, name: &str) -> Option<PathBuf> {
    let mut all = fs::read_dir(folder).ok()?.map(|e| e.unwrap().path());
    all.find_map(|at| match at.file_name()?.to_str()? == name {
        true => Some(at),
        false => under(&at, name),
    })
}

#[test]
fn a_chat_with_a_name_no_mission_takes_goes_on_with_its_pictures() {
    let mut file = PathBuf::new();
    let me = &mut Person::at(Place::Here, |sb| {
        let codex = ("CODEX_HOME".into(), sb.path("codex").display().to_string());
        sb.state.env.write().unwrap().vars.push(codex);
        let api = common::pushed(sb, "api");
        mission(sb, "docs");
        let id = said(sb, 1, &api, "All repositories");
        file = sb.path(&format!("codex/archived_sessions/{}", rollout(&id)));
    });
    let url = "data:image/png;base64,AA==";
    let row = json!({"type": "event_msg", "payload": {"type": "user_message", "message": "Look", "images": [url]}});
    let kept = fs::read_to_string(&file).unwrap();
    fs::write(&file, format!("{kept}{row}\n")).unwrap();
    me.goes_to("History");
    me.press_by("Repository", "More");
    me.press("Chats without a mission");
    me.press("All repositories");
    me.press("Go on in a new mission");
    me.sees("What should we work on?");
    me.finds_written("conversation");
    let earlier = under(&me.sb.state.data_dir, "earlier-chat.md").unwrap();
    let earlier = fs::read_to_string(earlier).unwrap();
    assert!(earlier.contains("Attached: "), "{earlier}");
}

#[test]
fn old_chats_go_for_good_though_another_workspace_is_opened() {
    let me = &mut Person::at(Place::OtherWorkspace, |sb| {
        let codex = ("CODEX_HOME".into(), sb.path("codex").display().to_string());
        sb.state.env.write().unwrap().vars.push(codex);
        let api = common::pushed(sb, "api");
        for (n, words) in [(1, "How do we ship it?"), (2, "What did we ship?")] {
            let id = said(sb, n, &api, words);
            chat_index::created(&sb.state, &id, "codex").unwrap();
            chat_index::archive(&sb.state, &id, true).unwrap();
        }
    });
    let opens = |me: &mut Person| {
        me.goes_to("History");
        me.press_by("Search or run a command", "More");
        me.press("Chats without a mission");
    };
    opens(me);
    me.press("Clear…");
    me.sees("Delete 2 chats?");
    let busy = me.has_no_free_thread();
    me.press("Delete");
    me.key("secondary-o");
    me.press("Default");
    me.sees_no("Chats without a mission");
    drop(busy);
    me.key("secondary-o");
    me.press("Work");
    opens(me);
    me.sees("Every chat belongs to a mission.");
}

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

fn pair_host(
    me: &mut Person,
    id: &str,
    name: &str,
    repo: &str,
) -> (Sandbox, gpui_kit::VisualTestContext, common::Line) {
    let sb = Sandbox::new();
    let repos = sb.path("repos");
    fs::create_dir(&repos).unwrap();
    detached_core::api::add_folder(&sb.state, None, repos.display().to_string()).unwrap();
    past(&sb, repo);
    let mut app = common::boot_app(&mut me.cx.new_app(), &sb);
    let ws = app.update(|_, cx| {
        kernel::workspace::Workspace::get(cx)
            .local_id()
            .workspace
            .clone()
    });
    let line = common::Line::to(&mut app);
    let dial = line.dial();
    let (id, name) = (id.to_owned(), name.to_owned());
    let scope = me.cx.update(|_, cx| {
        let open = move || std::future::ready(dial());
        let remote = kernel::remote::Remote::connect(id, ws, open, cx);
        detached_app::remote::register_host(name, remote.clone(), cx);
        remote.read(cx).scope().id().clone()
    });
    common::wait_until(&mut me.cx, |cx| common::linked(cx, &scope));
    (sb, app, line)
}

#[test]
fn history_clears_gone_filters_and_tells_same_named_machines_apart() {
    let me = &mut Person::at(Place::Here, |sb| {
        past(sb, "api");
        past(sb, "web");
    });
    let (_sb_a, app_a, _line_a) = pair_host(me, "host-a", "Office", "alpha");
    let (_sb_b, app_b, _line_b) = pair_host(me, "host-b", "Office", "beta");

    me.sizes(1200., 2000.);
    me.goes_to("History");
    me.sees("4 missions");
    me.press("Repository");
    me.press("api");
    me.sees("1 mission ");
    me.press_by("api work", "More");
    me.press("Delete…");
    me.press("Delete");
    me.sees("Deleted");
    me.press_by("api work", "More");
    me.press("Erase this line…");
    me.press("Erase");
    me.sees("3 missions");
    me.sees("web work");

    me.press_by("Repository", "Machine");
    let first = me.until("two Office machines", |look| {
        let mut choices = look.called("Office");
        (choices.len() == 2).then(|| {
            choices.sort_by(|a, b| a.bounds().top().partial_cmp(&b.bounds().top()).unwrap());
            choices[0].bounds().center()
        })
    });
    me.clicks(first, false);
    me.sees("alpha work");
    me.sees_no("beta work");
    me.sees("1 mission ");

    me.cx.update(|_, cx| {
        detached_app::remote::rename_host("host-a", "Studio".into(), cx);
    });
    me.sees("Studio");
    me.sees("alpha work");
    me.sees_no("beta work");

    me.goes_to("Machines");
    me.sees("Disconnect Studio");
    me.press_by("Disconnect Studio", "Disconnect…");
    me.press("Disconnect");
    me.goes_to("History");
    me.sees("2 missions");
    me.sees("web work");
    me.sees("beta work");

    app_a.quit();
    app_b.quit();
}

everywhere!(history_shows_errors_and_honest_cost_totals, |place| {
    let me = &mut Person::at(place, |sb| {
        let (api_id, _) = mission(sb, "api");
        let (web_id, _) = mission(sb, "web");
        let store = detached_core::run_record::Store::open_global(&sb.state).unwrap();
        let at = detached_core::os::now_ms() as i64;
        let mut unknown = common::seed_turn("u", "claude", at, 1_000, 200, None);
        unknown.cost_per_turn = false;
        unknown.metrics.cache_read = None;
        unknown.mission = Some(api_id);
        store.save_turn(&unknown).unwrap();
        let mut priced = common::seed_turn("p", "claude", at, 1_000, 200, Some(0.50));
        priced.metrics.cache_read = None;
        priced.mission = Some(web_id);
        store.save_turn(&priced).unwrap();
        fs::write(sb.state.data_dir.join("missions"), "").unwrap();
    });
    me.goes_to("History");
    me.sees("Try again");
    assert_eq!(me.stands_still().times("Missions show up here"), 0);
    fs::remove_file(me.sb.state.data_dir.join("missions")).unwrap();
    me.press("Try again");
    me.sees("2 missions · 2.4k tokens · $0.50 +");
    me.press("Repository");
    me.press("api");
    me.sees("1 mission · 1.2k tokens · cost unknown");
});

everywhere!(
    delete_sheet_retries_failed_preview_and_names_only_agents,
    |place| {
        let mut api_id = String::new();
        let me = &mut Person::at(place, |sb| {
            api_id = past(sb, "api").0;
            let tree = mission(sb, "web").1;
            let serve = Definition {
                name: "serve".into(),
                command: "sleep 600".into(),
                ..Definition::default()
            };
            processes::save(&sb.state, &tree, &serve).unwrap();
        });
        me.goes_to("History");
        me.sees("api work");
        let manifest = me
            .sb
            .state
            .data_dir
            .join("workspaces")
            .join(workspace(&me.sb))
            .join("sessions")
            .join(&api_id)
            .join("manifest.json");
        let saved = fs::read(&manifest).unwrap();
        fs::write(&manifest, "{").unwrap();
        me.press_by("api work", "More");
        me.press("Delete…");
        me.sees("Delete api work?");
        me.cannot_as("Delete", "What goes with them could not be read");
        fs::write(&manifest, saved).unwrap();
        me.press("Try again");
        me.sees("A line stays in History");
        me.press("Delete");
        me.sees("Deleted");

        me.goes_to("web work");
        me.key("secondary-6");
        me.press("Start");
        me.sees("Running");
        me.key("escape");
        me.menu_of("web work");
        me.press("Delete…");
        me.sees("Delete web work?");
        assert_eq!(me.stands_still().times("An agent still works"), 0);
        me.press("Cancel");
        me.key("secondary-6");
        me.press_by("sleep 600", "Stop");
        me.sees_no("Running");
    }
);

everywhere!(a_past_chat_is_told_with_its_mission, |place| {
    let words = "Retry payments\nfake: say Payments wait";
    let me = &mut begins_to(place, words, "{}");
    me.hears("Payments wait");
    me.menu_of("Retry payments");
    me.press("Archive");
    me.sees("Retry payments is in History");
    if place == Place::OtherWorkspace {
        me.key("secondary-o");
        me.press("Default");
        me.comes_to("the other workspace", |l| l.buttons("Default") > 0);
    }
    me.goes_to("History");
    me.press("Retry payments");
    me.sees("Claude Agent · Retry payments");
});

#[test]
fn bulk_history_acts_on_reachable_missions_when_a_machine_is_away() {
    let mut docs_tree = PathBuf::new();
    let me = &mut Person::at(Place::OtherMachine, |sb| {
        docs_tree = past(sb, "docs").1;
    });
    let own = me.own.as_ref().unwrap();
    let (_, api_tree) = past(own, "api");
    let (_, web_tree) = past(own, "web");
    me.restarts();
    crate::machines::comes_home(me);
    me.goes_to("History");
    me.sees("3 missions");
    me.loses_the_line();
    me.sees("Not connected: Home");

    me.press_by("Repository", "More");
    me.press("Remove worktrees of archived…");
    me.sees("Remove worktrees");
    me.sees("docs work: Home is not connected");
    me.press("Remove 2");
    me.sees_no("Remove worktrees");
    assert!(!api_tree.exists() && !web_tree.exists() && docs_tree.exists());

    me.press_by("Repository", "More");
    me.press("Delete archived");
    me.press("All in the list…");
    me.sees("Delete 2 archived missions?");
    me.sees("docs work: Home is not connected");
    me.press("Delete");
    me.sees_no("Delete 2 archived missions?");
    me.sees("Deleted");
    me.press_by("Repository", "State");
    me.press_item("Archived");
    me.sees("1 mission ");
    me.sees("docs work");
    me.sees_no("api work");
    me.sees_no("web work");
    assert!(docs_tree.exists());
}

everywhere!(
    a_chat_that_switched_agents_is_read_whole_in_history,
    |place| {
        let words = "Retry payments\nfake: say Payments wait";
        let me = &mut begins_over(place, words, "{}", |sb, _| common::codex(sb));
        me.sees("Payments wait");
        me.comes_to_rest();
        me.press("Default model");
        me.press("Agent");
        me.press("Codex");
        me.sees("Codex goes on from your next message");
        me.types("Follow up\nacp: say Refunds wait");
        me.key("enter");
        me.sees("Went on with Codex");
        me.sees("Refunds wait");
        me.comes_to_rest();
        me.menu_of("Retry payments");
        me.press("Archive");
        me.sees("Retry payments is in History");
        me.goes_to("History");
        me.press("Retry payments");
        me.comes_to("the chat is read", |look| {
            look.times("Payments wait") > 0 || look.times("Refunds wait") > 0
        });
        let look = me.stands_still();
        assert_eq!(look.buttons("Chat"), 0, "{}", look.describe());
        assert!(look.times("Payments wait") > 0, "{}", look.describe());
        assert!(look.times("Went on with Codex") > 0, "{}", look.describe());
        assert!(look.times("Refunds wait") > 0, "{}", look.describe());
        me.press("Go on in a new mission");
        me.finds_written("conversation");
        let mut earlier = String::new();
        for ws in fs::read_dir(me.sb.state.data_dir.join("workspaces")).unwrap() {
            let Ok(sets) = fs::read_dir(ws.unwrap().path().join("sessions")) else {
                continue;
            };
            for set in sets {
                let Ok(chats) = fs::read_dir(set.unwrap().path().join("chats")) else {
                    continue;
                };
                for chat in chats {
                    let file = chat.unwrap().path().join("earlier-chat.md");
                    if let Ok(text) = fs::read_to_string(file) {
                        earlier = text;
                    }
                }
            }
        }
        assert!(earlier.contains("Payments wait"), "{earlier}");
        assert!(earlier.contains("Went on with Codex"), "{earlier}");
        assert!(earlier.contains("Refunds wait"), "{earlier}");
    }
);

everywhere!(
    deleting_many_missions_keeps_drafts_of_the_gone_when_one_fails,
    |place| {
        let mut of = vec![];
        let me = &mut Person::at(place, |sb| {
            of = ["api", "web"].map(|name| mission(sb, name)).into();
        });
        me.press("api work");
        me.press_tab("Files");
        me.press("notes.txt");
        me.finds_written("As it was");
        me.press("Edit");
        me.types("Keep this. ");
        me.finds_written("Keep this. ");
        let next = me.closes();
        match place {
            Place::OtherMachine => me.over_there(|host| {
                host.goes_to("Machines");
                host.sees_no("Ready to ship");
                for name in ["api work", "web work"] {
                    host.menu_of(name);
                    host.press("Archive");
                    host.sees(&format!("{name} is in History"));
                }
            }),
            _ => {
                for (id, _) in &of {
                    sessions::archive(&me.sb.state, &workspace(&me.sb), id).unwrap();
                }
            }
        }
        me.opens(next);
        me.goes_to("History");
        me.sees("2 missions");
        me.press_by("Repository", "More");
        me.press("Delete archived");
        me.press("All in the list…");
        me.sees("Delete 2 archived missions?");
        me.sees("notes.txt is not saved");
        let all = me
            .sb
            .state
            .data_dir
            .join("workspaces")
            .join(workspace(&me.sb));
        fs::remove_dir_all(all.join("sessions").join(&of[1].0)).unwrap();
        me.press("Delete");
        me.sees("no longer exists");
        me.sees("notes.txt is kept as a draft");
        assert!(!of[0].1.exists());
        me.press("Open");
        me.finds_written("Keep this. ");
    }
);

everywhere!(
    bringing_back_another_workspace_s_mission_tells_and_opens_it,
    |place| {
        let me = &mut Person::at(place, |sb| {
            let ws = workspace(sb);
            let api_repo = common::pushed(sb, "api");
            let web_repo = common::pushed(sb, "web");

            let gone_tree = sb.path("trees/gone");
            let gone_at = gone_tree.display().to_string();
            sb.git(
                &api_repo,
                &["worktree", "add", "-qb", "topic-gone", &gone_at],
            );
            let gone = sessions::adopt(&sb.state, &ws, "gone work", &[gone_at]).unwrap();
            sessions::archive(&sb.state, &ws, &gone.id).unwrap();
            fs::remove_dir_all(&gone_tree).unwrap();

            let kept_tree = sb.path("trees/kept").display().to_string();
            sb.git(
                &web_repo,
                &["worktree", "add", "-qb", "topic-kept", &kept_tree],
            );
            let kept = sessions::adopt(&sb.state, &ws, "kept work", &[kept_tree]).unwrap();
            sessions::archive(&sb.state, &ws, &kept.id).unwrap();

            if place == Place::Here {
                let docs = sb.clone_pair("docs");
                let origin = api::save_workspace(&sb.state, "Origin".into(), None).unwrap();
                api::add_folder(&sb.state, Some(origin), docs.display().to_string()).unwrap();
            }
        });
        let another_scope = me.cx.read(|cx| Workspace::get(cx).scope().id().clone());
        let to_origin = |me: &mut Person| {
            match place {
                Place::Here => {
                    me.key("secondary-o");
                    me.press_line("Origin");
                }
                Place::OtherWorkspace => {
                    me.key("secondary-o");
                    me.press_line("Default");
                }
                Place::OtherMachine => {
                    me.cx
                        .update(|_, cx| detached_app::remote::switch_to_local(cx));
                }
            }
            common::wait_until(&mut me.cx, |cx| {
                cx.read(|cx| {
                    let w = Workspace::get(cx);
                    !w.switching() && w.scope().id() != &another_scope
                })
            });
        };
        to_origin(me);
        let origin_scope = me.cx.read(|cx| Workspace::get(cx).scope().id().clone());
        assert_ne!(origin_scope, another_scope);

        me.goes_to("History");
        me.press("gone work");
        me.press("Bring back");
        me.sees("api: its worktree is made again from topic-gone.");
        me.press_by("Cancel", "Bring back");
        me.sees("gone work is back");
        assert_eq!(
            me.cx.read(|cx| Workspace::get(cx).scope().id().clone()),
            origin_scope
        );
        me.press_by("gone work is back", "Open");
        me.sees("api · topic-gone");
        assert_eq!(
            me.cx.read(|cx| Workspace::get(cx).scope().id().clone()),
            another_scope
        );

        to_origin(me);
        me.goes_to("History");
        me.press("kept work");
        me.press("Bring back");
        me.sees("kept work is back");
        assert_eq!(
            me.cx.read(|cx| Workspace::get(cx).scope().id().clone()),
            origin_scope
        );
        me.press_by("kept work is back", "Open");
        me.sees("web · topic-kept");
        assert_eq!(
            me.cx.read(|cx| Workspace::get(cx).scope().id().clone()),
            another_scope
        );
    }
);

#[test]
fn bringing_back_an_unloaded_workspace_mission_recreates_and_tells() {
    let mut other_ws = String::new();
    let mut web_repo = PathBuf::new();
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        web_repo = sb.clone_pair("web");
        other_ws = api::save_workspace(&sb.state, "Other".into(), None).unwrap();
        api::add_folder(
            &sb.state,
            Some(other_ws.clone()),
            web_repo.display().to_string(),
        )
        .unwrap();
    });
    let origin_scope = me.cx.read(|cx| Workspace::get(cx).scope().id().clone());
    let other_scope = kernel::calls::ScopeId::local(other_ws.clone());
    assert_ne!(origin_scope, other_scope);

    // Seed archived missions on disk after boot so Workspace::sources has not loaded them yet.
    let kept_tree = me.sb.path("trees/kept");
    let kept_at = kept_tree.display().to_string();
    me.sb.git(
        &web_repo,
        &["worktree", "add", "-qb", "topic-kept", &kept_at],
    );
    let kept = sessions::adopt(&me.sb.state, &other_ws, "kept work", &[kept_at]).unwrap();
    sessions::archive(&me.sb.state, &other_ws, &kept.id).unwrap();

    let gone_tree = me.sb.path("trees/gone");
    let gone_at = gone_tree.display().to_string();
    me.sb.git(
        &web_repo,
        &["worktree", "add", "-qb", "topic-gone", &gone_at],
    );
    let gone = sessions::adopt(&me.sb.state, &other_ws, "gone work", &[gone_at]).unwrap();
    sessions::archive(&me.sb.state, &other_ws, &gone.id).unwrap();
    fs::remove_dir_all(&gone_tree).unwrap();
    assert!(
        me.cx
            .read(|cx| Workspace::get(cx).sessions_in(&other_scope).is_empty())
    );

    me.goes_to("History");
    me.press("kept work");
    me.press("Bring back");
    me.sees("kept work is back");
    assert_eq!(
        me.cx.read(|cx| Workspace::get(cx).scope().id().clone()),
        origin_scope
    );

    me.press("Back");
    me.press("gone work");
    me.press("Bring back");
    me.sees("web: its worktree is made again from topic-gone.");
    me.press_by("Cancel", "Bring back");
    me.sees("gone work is back");
    assert_eq!(
        me.cx.read(|cx| Workspace::get(cx).scope().id().clone()),
        origin_scope
    );
    me.press_by("gone work is back", "Open");
    me.sees("web · topic-gone");
    assert_eq!(
        me.cx.read(|cx| Workspace::get(cx).scope().id().clone()),
        other_scope
    );
}

#[test]
fn going_on_in_a_new_mission_twice_tells_instead_of_dropping() {
    let me = &mut Person::at(Place::Here, |sb| {
        let codex = ("CODEX_HOME".into(), sb.path("codex").display().to_string());
        sb.state.env.write().unwrap().vars.push(codex);
        common::pushed(sb, "api");
        let web = sb.clone_pair("web");
        let other = api::save_workspace(&sb.state, "Other".into(), None).unwrap();
        api::add_folder(&sb.state, Some(other.clone()), web.display().to_string()).unwrap();
        let tree = sb.path("trees/web");
        let at = tree.display().to_string();
        sb.git(&web, &["worktree", "add", "-qb", "topic-web", &at]);
        let set = sessions::adopt(&sb.state, &other, "web work", &[at]).unwrap();
        sessions::archive(&sb.state, &other, &set.id).unwrap();
        said(sb, 1, &tree, "How do we ship it?");
    });
    me.goes_to("History");
    me.press("web work");
    me.sees("Go on in a new mission");
    let busy = me.has_no_free_thread();
    me.press("Go on in a new mission");
    me.press("Go on in a new mission");
    me.sees("A mission is being made");
    // Leaving History while the other workspace's mission starts must not attach it here.
    me.goes_to("Repositories");
    drop(busy);
    common::wait_until(&mut me.cx, |cx| cx.read(kernel::blocking::idle));
    me.goes_to("Home");
    let edge = me.line("menu.edge").at.left();
    let look = me.stands_still();
    let stray = look
        .called("New chat")
        .into_iter()
        .filter(|e| e.bounds().right() <= edge)
        .count();
    assert_eq!(stray, 0, "{}", look.describe());
    assert_eq!(look.times("How do we ship it?"), 0, "{}", look.describe());
    me.key("secondary-o");
    me.press_line("Other");
    me.comes_to("the other workspace", |l| l.buttons("Other") > 0);
    me.sees("How do we ship it?");
}

#[test]
fn history_focuses_search_keeps_more_unsortable_and_returns_to_usage_on_back() {
    let me = &mut Person::at(Place::Here, |sb| {
        let codex = ("CODEX_HOME".into(), sb.path("codex").display().to_string());
        sb.state.env.write().unwrap().vars.push(codex);
        let (_, api_tree) = past(sb, "api");
        past(sb, "web");
        let id = said(sb, 1, &api_tree, "Ship payments");
        chat_index::created_in(&sb.state, &id, "codex", Some(api_tree.to_str().unwrap())).unwrap();
        chat_index::retitle(&sb.state, &id, "Ship payments").unwrap();
        let mut turn = common::seed_turn(
            "t1",
            "codex",
            detached_core::os::now_ms() as i64,
            1_000,
            200,
            Some(0.10),
        );
        turn.session = id;
        detached_core::run_record::Store::open(&sb.state, &api_tree)
            .unwrap()
            .save_turn(&turn)
            .unwrap();
    });
    me.goes_to("History");
    me.sees("2 missions");
    me.types("web");
    me.sees("1 mission ");
    me.sees_no("api work");
    let blank_sort = me.stands_still().things.iter().any(|e| {
        e.label()
            .is_some_and(|l| l.starts_with("Sort by ,") || l == "Sort by ")
    });
    assert!(!blank_sort, "blank More column should not be sortable");

    me.press("web work");
    me.sees("It has no saved chats");
    me.press("Back");
    me.key("secondary-a");
    me.types("api");
    me.sees("api work");
    me.sees_no("web work");

    me.goes_to("Usage");
    me.press_by("Models", "Chats");
    me.press("Ship payments");
    me.sees("Go on in a new mission");
    me.press("Back");
    me.sees("Work done in Detached");
    me.sees("Ship payments");
}

everywhere!(
    history_shows_new_words_in_the_last_message_of_a_live_chat,
    |place| {
        let words = "Watch it\nfake: show first; wait more";
        let me = &mut begins_over(place, words, "{}", |sb, _| {
            fs::write(sb.path("claude/first"), "First part").unwrap();
        });
        let find_log = |projects: &Path| {
            fs::read_dir(projects)
                .ok()?
                .flatten()
                .flat_map(|dir| fs::read_dir(dir.path()).into_iter().flatten().flatten())
                .map(|e| e.path())
                .find(|p| p.extension().is_some_and(|e| e == "jsonl"))
        };
        let projects = me.sb.path("claude/projects");
        me.comes_to("first part is saved", |_| {
            find_log(&projects)
                .and_then(|p| fs::read_to_string(p).ok())
                .is_some_and(|s| s.contains("First part"))
        });
        me.goes_to("History");
        me.press_by("Live", "More");
        me.press("Read its chats");
        me.comes_to("first part is rendered", |look| {
            look.texts
                .iter()
                .any(|t| t.visible() && t.text().contains("First part"))
        });
        let file = find_log(&projects).unwrap();
        let kept = fs::read_to_string(&file).unwrap();
        fs::write(
            &file,
            kept.replace("First part", "First part and second part"),
        )
        .unwrap();
        fs::write(me.sb.path("claude/more"), "").unwrap();
        me.comes_to("grown last message is rendered", |look| {
            look.texts
                .iter()
                .any(|t| t.visible() && t.text().contains("second part"))
        });
    }
);

#[test]
fn a_late_mission_resume_leaves_current_work_alone_and_notifies() {
    let me = &mut Person::at(Place::Here, |sb| {
        for name in ["api", "web", "docs"] {
            past(sb, name);
        }
    });

    // Leaving History while Bring back runs notifies instead of yanking back to the mission.
    me.goes_to("History");
    me.press("api work");
    let held = me.work_waits();
    me.press("Bring back");
    me.goes_to("Repositories");
    drop(held);
    me.sees("api work is back");
    let look = me.stands_still();
    assert!(look.says("Repositories"), "{}", look.describe());
    assert_eq!(look.times("api · topic-api"), 0, "{}", look.describe());
    me.press_by("api work is back", "Open");
    me.sees("api · topic-api");

    // Opening another archived mission in History keeps it open instead of closing or yanking.
    me.goes_to("History");
    me.press("web work");
    let held = me.work_waits();
    me.press("Bring back");
    me.press("Back");
    me.press("docs work");
    drop(held);
    me.sees("web work is back");
    let look = me.stands_still();
    assert!(
        look.says("docs work") && look.buttons("Bring back") > 0,
        "{}",
        look.describe()
    );
    assert_eq!(look.times("web · topic-web"), 0, "{}", look.describe());
}
