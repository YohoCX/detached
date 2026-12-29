//! The programs of a repository: one defines them, runs them and lets agents run them.

use std::fs;

use detached_core::processes::{self, Agents, Definition};
use detached_core::secrets;
use detached_core::store::{Kind, RepoStore, Scope};

use crate::common;
use crate::hand::{Person, Place, everywhere};
use crate::past;

pub(crate) const SERVES: &str = if cfg!(windows) {
    "echo listening on 3000 && ping -n 60 127.0.0.1 >NUL"
} else {
    "echo listening on 3000 && sleep 60"
};

fn opens(me: &mut Person) {
    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Processes");
}

everywhere!(a_process_is_defined_run_and_deleted, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    opens(me);
    me.press_tab("Sharing");
    me.sees("Kept here");
    me.press_tab("Processes");
    me.press("New process");
    me.types("web");
    me.goes_into("Command");
    me.types(SERVES);
    me.key("escape");
    me.press("New process");
    me.finds_written("listening on 3000");
    me.press_by("Save", "More");
    me.goes_into("Ready when it prints");
    me.types("listening on \\d+");
    me.key("enter");
    me.press_tab("Sharing");
    me.sees("web.toml");
    me.press_tab("Processes");
    me.press("Start");
    me.sees("Running · ready");
    me.press("Stop");
    me.sees_no("Running");
    me.press("New process");
    me.types("web");
    me.goes_into("Command");
    me.types("exit 3");
    me.press("Save");
    me.sees("A process named \"web\" already exists");
    me.press("Edit existing");
    me.finds_written("listening on 3000");
    me.goes_into("Command");
    me.key("secondary-a");
    me.types("echo port in use && exit 3");
    me.press("Save");
    me.press("Start");
    me.sees("Failed with code 3");
    me.sees("port in use");
    me.press("New process");
    me.press("Cancel");
    // The list has the keyboard again.
    me.key("enter");
    me.comes_to("the process stayed open", |look| {
        look.buttons("Delete…") == 0
    });
    me.key("enter");
    me.press("Delete…");
    me.press("Cancel");
    me.sees("Failed with code 3");
    me.press("Delete…");
    me.press("Delete");
    me.sees("A process is a command this repository runs");
});

everywhere!(a_process_changed_meanwhile_is_not_written_over, |place| {
    let web = |command: &str, agents| Definition {
        name: "web".into(),
        command: command.into(),
        agents,
        ..Default::default()
    };
    let me = &mut Person::at(place, |sb| {
        let api = common::pushed(sb, "api");
        processes::save(&sb.state, &api, &web("echo first", Agents::Start)).unwrap();
    });
    let api = me.sb.path("repos/api");
    opens(me);
    me.press("web");
    me.press("Edit");
    me.finds_written("echo first");
    let newer = web("echo newer", Agents::Closed);
    me.another_saves(|core| processes::save(core, &api, &newer).unwrap());
    me.goes_into("Command");
    me.key("secondary-a");
    me.types("echo mine");
    me.press("Save");
    me.sees("web changed meanwhile, so nothing was saved.");
    me.finds_written("echo mine");
    me.another_saves(|core| assert_eq!(processes::get(core, &api, "web").unwrap(), newer));
    me.press("Cancel");
    me.press("Edit");
    me.finds_written("echo newer");
    me.goes_into("Command");
    me.key("secondary-a");
    me.types("echo mine");
    me.press("Save");
    me.sees_no("Cancel");
    let mine = web("echo mine", Agents::Closed);
    me.another_saves(|core| assert_eq!(processes::get(core, &api, "web").unwrap(), mine));
});

#[cfg(unix)]
everywhere!(one_process_starts_while_another_stops, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = common::pushed(sb, "api");
        let deaf = "trap '' TERM; echo here; while :; do sleep 1; done";
        for (name, command) in [("deaf", deaf), ("web", SERVES)] {
            let def = Definition {
                name: name.into(),
                command: command.into(),
                ..Default::default()
            };
            processes::save(&sb.state, &api, &def).unwrap();
        }
    });
    opens(me);
    me.press_by("deaf", "Start");
    me.sees("Running");
    me.sees("here");
    me.press("Stop");
    me.press_by("web", "Start");
    me.comes_to("web waits for the other", |look| look.times("Running") == 2);
});

/// A repository whose processes are shared with everyone who has it.
fn shares(sb: &detached_core::git::testutil::Sandbox) -> std::path::PathBuf {
    let api = common::pushed(sb, "api");
    let store = RepoStore::open(&sb.state, &api).unwrap();
    store
        .set_default(&sb.state, Kind::Processes, Scope::Shared)
        .unwrap();
    api
}

everywhere!(a_shared_check_is_read_accepted_and_allowed, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = shares(sb);
        let scripts = r#"{"scripts":{"lint":"touch ran"}}"#;
        fs::write(api.join("package.json"), scripts).unwrap();
        fs::write(api.join("pnpm-lock.yaml"), "").unwrap();
    });
    opens(me);
    me.press("Preview");
    me.sees("pnpm run lint");
    me.sees("Package script · touch ran");
    me.press("Cancel");
    me.press("Preview");
    me.press("Use as the check");
    me.press("Open Sharing");
    me.press("Look");
    me.sees("command = \"pnpm run lint\"");
    me.sees("Unavailable");
    me.press("Accept this version");
    me.sees("Accepted");
    me.key("escape");
    me.press("Let agents work here");
    me.sees_no("Agents may not work here yet");
    me.sees("Stopped");
    assert!(!me.sb.path("repos/api/ran").exists());
});

everywhere!(a_process_gets_the_values_of_its_environment, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    me.press("Settings");
    me.press("Repositories");
    me.press("Environments");
    me.press("New");
    me.goes_into("Name");
    me.types("dev");
    for (name, value) in [("PORT", "300"), ("TOKEN", "not-secret-7")] {
        if name == "TOKEN" {
            me.press("Add a variable");
        }
        me.press_field("Variable");
        me.types(name);
        me.press_field("Value");
        me.types(value);
    }
    me.press_by("Cancel", "Save");
    me.sees("PORT, TOKEN");
    // What is not typed anew stays.
    me.press("Edit");
    me.press_field("Value");
    me.types("not-secret-8");
    me.press_by("Cancel", "Save");
    me.sees_no("Cancel");
    me.key("escape");
    opens(me);
    me.press("New process");
    me.types("web");
    me.goes_into("Command");
    me.types(match cfg!(windows) {
        true => "echo port-%PORT% %TOKEN%",
        false => "echo port-$PORT $TOKEN",
    });
    me.press_by("Save", "More");
    me.press("Environment profile");
    me.press("dev");
    me.press("Save");
    me.sees("outside their sandbox");
    me.sees("dev: PORT, TOKEN");
    me.press("Start");
    me.sees("port-300");
    let look = me.stands_still();
    assert_eq!(look.times("not-secret"), 0);
    me.key("secondary-,");
    me.press_tab("Repositories");
    me.press("Remove");
    me.sees("Nothing will be named dev here.");
    me.press_by("Cancel", "Remove");
    me.sees_no("PORT, TOKEN");
});

everywhere!(a_value_saved_while_a_form_is_open_stays, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        let vars = ["PORT", "OLD"].map(|name| (name.into(), "100".into()));
        secrets::save(&sb.state, "dev", &vars).unwrap();
    });
    me.opens_settings("Connections", "Environments");
    me.sees("OLD, PORT");
    me.press("Edit");
    let token = [("TOKEN".into(), "not-secret-9".into())];
    let everywhere = secrets::Place::Everywhere;
    me.another_saves(|core| secrets::change(core, &everywhere, "dev", &token, &[]).unwrap());
    me.press_field("Variable");
    me.key("secondary-a");
    me.key("backspace");
    me.press_by("Cancel", "Save");
    me.sees_no("Cancel");
    me.sees("OLD, TOKEN");
});

#[test]
fn a_definition_that_goes_or_breaks_takes_no_stop_along() {
    let me = &mut Person::at(Place::Here, |sb| {
        let api = common::pushed(sb, "api");
        let def = Definition {
            name: "web".into(),
            command: SERVES.into(),
            ..Default::default()
        };
        processes::save(&sb.state, &api, &def).unwrap();
    });
    let store = RepoStore::open(&me.sb.state, &me.sb.path("repos/api")).unwrap();
    let file = store.local.join("local/processes/web.toml");
    let was = fs::read_to_string(&file).unwrap();
    opens(me);
    let changed = Some("command = \"echo changed\"");
    for (now, why) in [
        (changed, "Accept it on the Sharing page first."),
        (None, "Its definition is gone."),
    ] {
        me.press("Start");
        me.sees("Running");
        match now {
            Some(text) => fs::write(&file, text).unwrap(),
            None => fs::remove_file(&file).unwrap(),
        }
        me.comes_back();
        me.sees(why);
        me.press("Stop");
        me.sees_no("Running");
        fs::write(&file, &was).unwrap();
        me.comes_back();
    }
    me.press("Edit");
    me.key("escape");
    let folder = file.parent().unwrap();
    fs::remove_dir_all(folder).unwrap();
    fs::write(folder, "").unwrap();
    me.comes_back();
    me.sees("Could not load processes");
    fs::remove_file(folder).unwrap();
    me.press("Retry");
    me.sees("A process is a command this repository runs");
}

/// What an agent does with the process `web`.
fn act(op: &str) -> String {
    format!(r#"act {{"action": "proc", "args": {{"op": "{op}", "name": "web"}}}}"#)
}

const READS: &str = "query { workspace { repos { processes { name log } } } }";

everywhere!(
    an_agent_runs_every_process_a_person_did_not_close,
    |place| {
        let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
        opens(me);
        me.press("New process");
        me.types("web");
        me.goes_into("Command");
        me.types(SERVES);
        me.press_by("Save", "More");
        me.goes_into("Ready when it prints");
        me.types("listening");
        me.press("Save");
        me.sees("Stopped");
        me.key("secondary-n");
        me.types(&format!(
            "Look at the server\nfake: {}; say Begun",
            act("start")
        ));
        me.key("enter");
        me.sees("An agent started the process web");
        me.key("secondary-6");
        me.sees("ready");
        me.press_field("Message");
        me.says(&format!("Read it\nfake: {READS}; say Read"));
        me.hears("Read");
        me.sees(r#""log":"listening on 3000"#);
        opens(me);
        me.press("Everything");
        me.goes_to("Look at the server");
        me.says(&format!("Again\nfake: {}; say Tried", act("restart")));
        me.hears("Tried");
        me.sees("The owner closed web to agents");
    }
);

everywhere!(an_agent_sets_a_value_and_restarts_what_uses_it, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        let vars = [("PORT".into(), "100".into())];
        secrets::save(&sb.state, "dev", &vars).unwrap();
    });
    // The fake agent takes a semicolon for the end of what it does.
    let command = match cfg!(windows) {
        true => "echo port-%PORT% %TOKEN% & ping -n 600 127.0.0.1 >nul",
        false => "echo port-$PORT $TOKEN && exec sleep 600",
    };
    let define = format!(
        r#"act {{"action": "define", "args": {{"name": "web", "command": "{command}", "profile": "dev"}}}}"#
    );
    let env = |args: &str| format!(r#"act {{"action": "env", "args": {{"name": "dev", {args}}}}}"#);
    me.key("secondary-n");
    me.types(&format!(
        "Give it a port\nfake: {define}; {}; {}; {}; say Begun",
        act("start"),
        env(r#""set": {"PORT": "300", "TOKEN": "not-secret-9"}"#),
        act("restart"),
    ));
    me.key("enter");
    me.hears("Begun");
    me.sees("Set PORT, TOKEN in the environment dev of api");
    me.sees("Still running with the old values: web");
    assert_eq!(me.stands_still().times("not-secret-9"), 0);
    me.press_field("Message");
    me.says(&format!("Read it\nfake: {READS}; say Read"));
    me.hears("Read");
    me.sees(r#""log":"port-300 [redacted]"#);
    let names = "query { workspace { repos { environments { name variables { name from } } } } }";
    me.says(&format!("Name them\nfake: {names}; say Named"));
    me.hears("Named");
    me.sees(r#"{"name":"TOKEN","from":"REPOSITORY"}"#);
    me.opens_settings("Connections", "Environments");
    me.press("This repository");
    me.sees("PORT, TOKEN");
    me.press("Agents set environments");
    me.press("Back");
    me.goes_to("Give it a port");
    me.says(&format!(
        "Again\nfake: {}; say Tried",
        env(r#""unset": ["TOKEN"]"#)
    ));
    me.hears("Tried");
    me.sees("The owner closed environments to agents");
});

everywhere!(stopping_a_process_shows_stopped_and_not_failed, |place| {
    let command = if cfg!(windows) {
        "echo up && ping -n 60 127.0.0.1 >NUL"
    } else {
        "trap 'exit 143' TERM; echo up; sleep 60 & wait"
    };
    let me = &mut Person::at(place, |sb| {
        let api = common::pushed(sb, "api");
        let web = Definition {
            name: "web".into(),
            command: command.into(),
            ready: Some("^up$".into()),
            ..Default::default()
        };
        processes::save(&sb.state, &api, &web).unwrap();
        #[cfg(unix)]
        {
            let crash = Definition {
                name: "crash".into(),
                command: "kill -KILL $$".into(),
                ..Default::default()
            };
            processes::save(&sb.state, &api, &crash).unwrap();
        }
    });
    opens(me);
    me.press_by("web", "Start");
    me.sees("Running · ready");
    me.press_by("web", "Stop");
    me.sees_no("Running");
    let look = me.stands_still();
    assert_eq!(look.times("Failed"), 0, "{}", look.describe());
    assert_eq!(look.times("Stopped by a signal"), 0, "{}", look.describe());
    assert_eq!(look.times("Crashed"), 0, "{}", look.describe());
    #[cfg(unix)]
    {
        me.press_by("crash", "Start");
        me.sees("Crashed");
    }
});

everywhere!(a_form_waits_with_its_repository, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        common::pushed(sb, "web");
    });
    me.goes_to("More");
    me.goes_to("Processes");
    me.press("New process");
    me.types("serve");
    me.goes_into("Command");
    me.types("sleep 600");
    me.finds_written("sleep 600");
    me.key("escape");
    me.press("api");
    me.press_item("web");
    me.press("New process");
    let look = me.stands_still();
    assert!(!look.holds("sleep 600"), "{}", look.describe());
    me.key("escape");
    me.press("web");
    me.press_item("api");
    me.press("New process");
    me.finds_written("sleep 600");
});

everywhere!(a_float_over_a_mission_stays_until_one_closes_it, |place| {
    let me = &mut Person::at(place, |sb| _ = past::mission(sb, "api"));
    me.press("api work");
    me.key("secondary-6");
    me.sees("New process");
    me.stands_still_for(1500);
    me.sees("New process");
    me.press("New process");
    me.types("web");
    me.stands_still();
    me.finds_written("web");
});

everywhere!(what_is_written_while_a_process_is_saved_stays, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    opens(me);
    me.press("New process");
    me.types("web");
    me.goes_into("Command");
    me.types("echo one");
    let held = me.work_waits();
    me.press("Save");
    me.goes_into("Command");
    me.types(" and two");
    drop(held);
    me.stands_still();
    me.finds_written("echo one and two");
});

everywhere!(
    starting_check_on_processes_records_its_verdict_for_the_mission,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let topic = common::mission::topic(sb, &["api"]);
            common::mark_trusted(sb, &topic.repos[0]);
            let def = Definition {
                name: processes::gate::NAME.into(),
                command: "echo check-green".into(),
                agents: Agents::Start,
                ..Default::default()
            };
            processes::save(&sb.state, &topic.repos[0], &def).unwrap();
            of = Some(topic);
        });
        let _topic = of;
        me.press("Retry payments");
        me.shows_the_panel();
        me.press_tab("Mission");
        me.sees("1 not run");
        me.key("secondary-6");
        me.press_by("check", "Start");
        me.sees("Finished");
        me.sees("check-green");
        me.key("escape");
        me.sees("1 passed");
        assert_eq!(me.stands_still().times("not run"), 0);
    }
);

everywhere!(
    a_broken_package_json_keeps_check_suggestions_and_manual_add,
    |place| {
        let me = &mut Person::at(place, |sb| {
            let api = common::pushed(sb, "api");
            common::write(
                &api,
                [
                    ("broken/package.json", "{"),
                    ("apps/web/package.json", r#"{"scripts":{"test":"echo ok"}}"#),
                ],
            );
            let empty = common::pushed(sb, "empty");
            common::write(&empty, [("package.json", "{")]);
        });
        opens(me);
        me.sees("npm run test · apps/web");
        me.sees("Another command");
        me.goes_to("Repositories");
        me.press("empty");
        me.press_tab("Processes");
        me.sees("Add a check");
        me.press("Add a check");
        me.finds_written("check");
    }
);

everywhere!(
    a_process_log_opens_at_the_end_and_copies_short_output,
    |place| {
        let many = if cfg!(windows) {
            "for /L %%i in (1,1,30) do @echo line-%%i"
        } else {
            "i=1; while [ $i -le 30 ]; do echo line-$i; i=$((i+1)); done"
        };
        let me = &mut Person::at(place, |sb| {
            let api = common::pushed(sb, "api");
            for (name, command) in [("short", "echo short-fail-42"), ("many", many)] {
                let def = Definition {
                    name: name.into(),
                    command: command.into(),
                    ..Default::default()
                };
                processes::save(&sb.state, &api, &def).unwrap();
            }
        });
        opens(me);
        me.press_by("short", "Start");
        me.sees("Finished");
        me.sees("short-fail-42");
        me.press("Copy log");
        me.has_copied("short-fail-42");

        me.press_by("many", "Start");
        me.sees("line-30");
        me.comes_to("newest line is not scrolled into view", |look| {
            let paints = |line: &str| {
                look.texts
                    .iter()
                    .any(|t| t.visible() && t.text().trim() == line)
            };
            paints("line-30") && !paints("line-1")
        });
        me.press("Copy log");
        me.has_copied("line-1");
        me.has_copied("line-30");
    }
);
