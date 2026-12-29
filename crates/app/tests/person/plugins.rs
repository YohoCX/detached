//! Plugins: how one gets in, what it adds to the window and to the agents, and how it goes.

use std::env::consts::EXE_SUFFIX;
use std::fs;
use std::path::PathBuf;

use detached_core::git::testutil::Sandbox;
use detached_core::jira;
use detached_core::plugins::catalog::testutil::{Fixture, other_signer};
use detached_core::plugins::{self, Scope};
use detached_core::state::AppState;
use detached_core::testutil::{fake_hook, fake_mcp, fake_pg};
use detached_forge_fake::JiraSeed;
use kernel::plugins::CatalogSource;
use serde_json::{Value, json};

use crate::common;
use crate::common::mission::topic;
use crate::hand::{Person, Place, everywhere};
use crate::work::begins_over;

/// `text` as the plugin of the folder `id`, whose programs `pg-dev` and `fake-mcp` are there.
fn plugin(sb: &Sandbox, id: &str, text: &str) -> PathBuf {
    let bin = sb.path("bin");
    if !bin.exists() {
        fs::create_dir(&bin).unwrap();
        let all = [
            ("pg-dev", fake_pg()),
            ("fake-mcp", fake_mcp()),
            ("fake-hook", fake_hook()),
        ];
        for (name, from) in all {
            let to = bin.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            fs::copy(from, to).unwrap();
        }
        let mut env = sb.state.env.write().unwrap();
        let paths = std::env::split_paths(&env.path).collect::<Vec<_>>();
        let all = std::iter::once(bin).chain(paths);
        env.path = std::env::join_paths(all).unwrap().into_string().unwrap();
    }
    let dir = sb.path(id);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("plugin.toml"), text).unwrap();
    dir
}

/// The same, allowed and on.
fn has(sb: &Sandbox, id: &str, text: &str) {
    let dir = plugin(sb, id, text);
    let p = plugins::install(&sb.state, &dir, &Scope::Global).unwrap();
    plugins::accept(&sb.state, &p).unwrap();
    plugins::set_on(&sb.state, &p, true).unwrap();
}

fn rows(sb: &Sandbox, rows: serde_json::Value) {
    fs::write(sb.path("bin/dbs.json"), rows.to_string()).unwrap();
}

const DATABASES: &str = r#"detached = 2
id = "bases"
name = "Bases"

[[secrets]]
name = "API_TOKEN"
title = "API token"
required = true

[[tabs]]
id = "databases"
title = "Databases"
source = ["pg-dev", "list", "--json"]
columns = [["name", "Database"], ["owner", "Owner"]]

[[tabs.actions]]
id = "drop"
title = "Drop"
confirm = "Drop {name}?"
run = ["pg-dev", "drop", "--", "{name}"]

[[tabs]]
id = "console"
title = "Console"
tui = ["pg-dev", "tui"]
"#;

everywhere!(a_plugin_is_added_works_and_is_turned_off, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        let dir = plugin(sb, "bases", DATABASES);
        fs::create_dir_all(dir.join("skills/triage")).unwrap();
        fs::write(dir.join("skills/triage/SKILL.md"), "Triage").unwrap();
        fs::create_dir(dir.join("playbooks")).unwrap();
        fs::write(dir.join("playbooks/incident.md"), "# Incident\n").unwrap();
        rows(
            sb,
            json!([{"name": "first", "owner": "ann"}, {"name": "second", "owner": "bob"}]),
        );
    });
    me.press("Settings");
    me.press_tab("Plugins");
    me.press("Open the Catalog");
    adds(me, place, "bases");
    for part in [
        "Allow Bases to run code?",
        "API_TOKEN (required)",
        "skills/triage/SKILL.md",
        "playbooks/incident.md",
    ] {
        me.sees(part);
    }
    me.press("Not now");
    me.sees("Waits for you: see what it runs");
    me.press("Look");
    me.press("Allow");
    me.sees_no("Waits for you");
    me.press("Details");
    me.press("Secrets");
    me.press_field("API token");
    me.types("not-secret");
    me.press("Save");
    me.sees_no("Save");
    me.key("escape");
    me.sees("Bases added Databases, Console");
    me.press("Keep in the menu");
    me.press("Databases");
    me.press("Database second · Owner bob");
    me.press("Copy selected row: Database second · Owner bob");
    me.has_copied("Database second · Owner bob");
    me.press("Drop");
    me.sees(&format!("pg-dev{EXE_SUFFIX} drop -- second"));
    me.key("enter");
    me.sees("Database second · Owner bob");
    me.press("Drop");
    me.press_by("Cancel", "Drop");
    me.sees_no("Database second · Owner bob");
    me.press("Console");
    me.sees("Database console ready");
    me.types("hello");
    me.key("enter");
    me.sees("received hello");
    me.press("Settings");
    me.press_tab("Plugins");
    me.press("Use Bases");
    me.sees("Turn off Bases?");
    me.press("Cancel");
    me.press("Use Bases");
    me.press("Turn off");
    me.sees("Off");
    me.key("escape");
    me.sees("Bases is off");
    me.press_tab("Databases");
    me.comes_to("it is still in the menu", |look| {
        look.called("Databases").len() == 1
    });
});

/// Chooses the folder `id` on the page "Catalog".
fn adds(me: &mut Person, place: Place, id: &str) {
    let dir = me.sb.path(id);
    me.press("From a folder");
    if place == Place::OtherMachine {
        me.press_field("Folder");
        me.types(dir.to_str().unwrap());
        me.press("Continue");
    } else {
        me.picks_file(dir);
    }
}

const TOOLS: &str = r#"detached = 2
id = "tools"
name = "Tools"

[mcp]
run = ["fake-mcp", "--with-destructive"]

[[secrets]]
name = "TOKEN"
title = "Token"
required = true

[[secrets]]
name = "ADDRESS"
title = "Address"
default = "https://default.example"

[[settings]]
key = "query"
title = "Default query"
kind = "string"
default = "open"

[[settings]]
key = "strict"
title = "Strict mode"
kind = "bool"
default = false

[[settings]]
key = "format"
title = "Output format"
kind = "enum"
options = ["compact", "json"]
default = "compact"

[[tabs]]
id = "env"
title = "Values"
source = ["pg-dev", "env", "--values"]
"#;

everywhere!(a_plugin_gets_the_values_one_sets, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        has(sb, "tools", TOOLS);
    });
    me.press("Settings");
    me.press_tab("Plugins");
    me.press("Details");
    me.press("Try its tools");
    me.sees("Tools requires secret TOKEN");
    me.press("Secrets");
    me.press_field("Token");
    me.types("not-secret");
    me.press_field("Address");
    me.types("https://own.example");
    me.press("Save");
    me.sees_no("Save");
    me.press("Try its tools");
    for way in ["Only reads", "Asks", "Always asks"] {
        me.sees(way);
    }
    me.press("Strict mode");
    me.has_set("Strict mode", "on");
    me.press("Output format");
    me.press("json");
    me.has_set("Output format", "json");
    let lock = |core: &AppState| core.config_dir.join(".settings.lock");
    me.another_saves(|core| {
        _ = fs::remove_file(lock(core));
        fs::create_dir(lock(core)).unwrap();
    });
    me.press_field("Default query");
    me.key("secondary-a");
    me.types("mine");
    me.key("enter");
    me.sees("os error");
    me.finds_written("mine");
    me.another_saves(|core| fs::remove_dir(lock(core)).unwrap());
    me.key("enter");
    me.sees_no("os error");
    me.key("escape");
    me.press("Settings");
    me.press_tab("Plugins");
    me.press("Details");
    me.finds_written("mine");
    me.sees("json");
    me.press("Secrets");
    me.press("Forget it");
    me.press("Save");
    me.sees_no("Save");
    me.press("Secrets");
    me.sees("Address");
    me.sees_no("Forget it");
    me.press("Cancel");
    me.press("Remove");
    me.sees("Its files and the secrets saved for it are deleted.");
    me.press_by("Cancel", "Remove");
    me.sees("No plugins yet");
});

const OPS: &str = r#"detached = 2
id = "ops"
name = "Ops"

[docs]
run = ["fake-mcp", "--reject-init"]

[[tabs]]
id = "alerts"
title = "Alerts"
source = ["pg-dev", "list", "--json"]
columns = [["name", "Alert"], ["owner", "Owner"]]
detail = "notes"
url = "link"
poll_secs = 10

[[actions]]
id = "copy"
title = "Copy the branch"
run = ["pg-dev", "args", "{branch}"]
output = "clipboard"

[[actions]]
id = "guarded"
title = "Restart the job"
confirm = "Restart on {branch}?"
run = ["pg-dev", "args", "{branch}", "restarted"]
output = "clipboard"
"#;

const WIKI: &str = r#"detached = 2
id = "wiki"
name = "Wiki"

[docs]
run = ["fake-mcp"]

[[secrets]]
name = "TOKEN"
required = true
"#;

fn alert(name: &str) -> serde_json::Value {
    let link = format!("https://example.com/{name}");
    json!([{"name": name, "owner": "ann", "notes": format!("# About {name}"), "link": link}])
}

everywhere!(
    a_table_of_a_plugin_is_read_again_while_it_is_seen,
    |place| {
        let me = &mut Person::at(place, |sb| {
            common::pushed(sb, "api");
            has(sb, "ops", OPS);
            rows(sb, alert("alpha"));
        });
        me.press("More");
        me.press("Alerts");
        me.press("Alert alpha · Owner ann");
        me.sees("About alpha");
        me.press("Open in browser");
        assert_eq!(
            me.cx.opened_url().as_deref(),
            Some("https://example.com/alpha")
        );
        rows(&me.sb, alert("beta"));
        me.waits(10);
        me.sees("beta");
        me.press("Repositories");
        rows(&me.sb, alert("gamma"));
        me.waits(10);
        me.press("Alerts");
        me.sees("gamma");
    }
);

everywhere!(a_plugin_acts_and_answers_in_the_search, |place| {
    let name = json!({"action": "name", "args": {"name": "Look", "branch": "look"}});
    let words = format!("Look around\nfake: act {name}; say Seen");
    let me = &mut begins_over(place, &words, "{}", |sb, _| {
        has(sb, "ops", OPS);
        has(sb, "wiki", WIKI);
    });
    me.hears("Seen");
    me.key("secondary-shift-p");
    me.types("Copy the branch");
    me.key("enter");
    me.has_copied("[\"feature/look\"]");
    me.key("secondary-shift-p");
    me.types("Restart the job");
    me.key("enter");
    me.sees("Restart on feature/look?");
    me.press("Cancel");
    me.key("secondary-shift-p");
    me.types("Restart the job");
    me.key("enter");
    me.press("Restart the job");
    me.has_copied("[\"feature/look\",\"restarted\"]");
    me.press("Search or run a command");
    me.types("rate limit");
    me.sees("Wiki requires secret TOKEN");
    me.press_line("API Rate Limits");
    me.sees("Max 100 requests per minute.");
    me.press("Attach to chat");
    me.sees("File 1 · API Rate Limits.md");
    me.press("Search or run a command");
    me.types("auth token");
    me.sees("Auth Token Rotation");
    me.key("alt-enter");
    me.sees("File 2 · Auth Token Rotation.md");
});

everywhere!(a_document_of_a_plugin_opens_the_first_chat, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        has(sb, "ops", OPS);
    });
    me.press("Search or run a command");
    me.types("auth token");
    me.sees("Auth Token Rotation");
    me.key("alt-enter");
    me.sees("File 1 · Auth Token Rotation.md");
});

everywhere!(
    an_attached_doc_stays_in_its_mission_and_keeps_focus,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let topic = topic(sb, &["api"]);
            let tree = sb.path("trees/second");
            sb.git(
                &topic.repos[0],
                &["worktree", "add", "-qb", "second", tree.to_str().unwrap()],
            );
            detached_core::sessions::adopt(
                &sb.state,
                &topic.ws,
                "Second",
                &[tree.display().to_string()],
            )
            .unwrap();
            has(sb, "ops", OPS);
            of = Some(topic);
        });
        let _server = of;
        me.press("Retry payments");
        me.press_field("Message");
        me.types("hello ");
        me.finds_written("hello ");
        me.press("Search or run a command");
        me.types("auth token");
        me.sees("Auth Token Rotation");
        let held = me.work_waits();
        me.key("alt-enter");
        me.types("world");
        me.finds_written("hello world");
        me.press("Second");
        drop(held);
        me.sees("was not attached");
        me.sees_no("Auth Token Rotation.md");
        // Staying in Second attaches normally.
        me.press("Search or run a command");
        me.types("auth token");
        me.sees("Auth Token Rotation");
        me.sees("Enter to open · Alt+Enter to attach to chat");
        me.key("alt-enter");
        me.sees("File 1 · Auth Token Rotation.md");
    }
);

const PREPARES: &str = r#"detached = 2
id = "prepares"
name = "Notes"

[mcp]
run = ["fake-mcp"]

[worktree]
profile = "dev"
install = ["pg-dev", "create-checkout"]
teardown = ["pg-dev", "drop-checkout"]
"#;

everywhere!(a_mission_gets_what_a_plugin_prepares, |place| {
    let me = &mut begins_over(place, "Look\nfake: say Seen", "{}", |sb, _| {
        has(sb, "prepares", PREPARES);
        let p = plugins::active(&sb.state, None, "prepares").unwrap();
        plugins::mcp::list_tools(&sb.state, &p, &Default::default()).unwrap();
        rows(sb, json!([]));
    });
    me.hears("Seen");
    let bases = fs::read_to_string(me.sb.path("bin/dbs.json")).unwrap();
    assert!(bases.contains("mission-"), "{bases}");
    for has in [false, true] {
        me.press_by("Search or run a command", "More");
        me.press("Plugins");
        me.press("Notes");
        me.key("escape");
        me.says(&format!("fake: mcp; say Told {has}"));
        me.sees(&format!("Told {has}"));
        me.press_by("Add files", "Copy the answer");
        me.has_copied("detached_act");
        let tools = me.cx.read_from_clipboard().and_then(|c| c.text()).unwrap();
        assert_eq!(tools.contains("prepares__read_item"), has, "{tools}");
    }
});

fn demo(version: &str, says: &str) -> String {
    format!(
        r#"detached = 2
id = "demo"
name = "Demo"
version = "{version}"

[[tabs]]
id = "rows"
title = "Rows"
source = ["echo", "{says}"]
"#
    )
}

#[test]
fn a_plugin_of_git_is_updated_after_a_yes() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        let from = sb.path("demo");
        fs::create_dir(&from).unwrap();
        sb.git(&from, &["init", "-q", "-b", "main"]);
        sb.commit(&from, "plugin.toml", &demo("0.1.0", "[]"), "First");
        sb.git(&from, &["tag", "-a", "v0.1.0", "-m", "First"]);
    });
    let from = me.sb.path("demo");
    me.press("Settings");
    me.press_tab("Plugins");
    me.press("Open the Catalog");
    me.sees("This build has no catalog");
    me.press("From Git");
    me.press_field("Address");
    me.types(from.to_str().unwrap());
    me.press_field("Tag, branch or commit");
    me.types("v0.1.0");
    me.press("Continue");
    me.press("Allow");
    me.sees_no("Waits for you");
    me.press("Details");
    me.press("Look for an update");
    me.sees("It is the newest");
    me.sb
        .commit(&from, "plugin.toml", &demo("0.2.0", "[1]"), "Second");
    me.sb.git(&from, &["tag", "-a", "v0.2.0", "-m", "Second"]);
    me.press("Look for an update");
    me.sees("to v0.2.0");
    me.sees("+ tab rows source: echo [1]");
    me.press("Update");
    me.press("Not now");
    me.press("Look");
    me.press("Allow");
    me.sees("On, 0.2.0");
}

#[test]
fn a_plugin_that_comes_once_settings_are_closed_is_told_of() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        let from = sb.path("demo");
        fs::create_dir(&from).unwrap();
        sb.git(&from, &["init", "-q", "-b", "main"]);
        sb.commit(&from, "plugin.toml", &demo("0.1.0", "[]"), "First");
    });
    let from = me.sb.path("demo");
    for (rev, says) in [("nowhere", "nowhere"), ("main", "Demo waits for your yes")] {
        me.opens_settings("Plugins", "Plugins");
        me.press("Open the Catalog");
        me.press("From Git");
        me.press_field("Address");
        me.types(from.to_str().unwrap());
        me.press_field("Tag, branch or commit");
        me.types(rev);
        me.press_and_at_once("Continue", &["escape", "escape"]);
        me.sees(says);
        if rev == "nowhere" {
            me.press("Dismiss");
        }
    }
    me.press("Look");
    me.sees("Waits for you");
}

#[test]
fn a_plugin_of_the_catalog_is_updated_after_a_yes() {
    let catalog = Fixture::new();
    let entry = |version| {
        let text = demo(version, "[]");
        let files = [("plugin.toml", text.as_bytes())];
        catalog.entry("demo", "Demo", "Shows rows", version, &files)
    };
    let me = &mut Person::at(Place::OtherWorkspace, |sb| _ = common::pushed(sb, "api"));
    let (url, key) = (catalog.url(), catalog.key.clone());
    me.cx
        .update(|_, cx| cx.set_global(CatalogSource { url, key }));
    catalog.publish_signed_by(&other_signer(), 1, &[entry("0.1.0")]);
    me.press("Settings");
    me.press_tab("Plugins");
    me.press("Open the Catalog");
    me.sees("The signature was created with a different key");
    catalog.publish(1, &[entry("0.1.0")]);
    me.press("Refresh");
    me.press("Install");
    me.press("Allow");
    me.sees_no("Not now");
    me.press("Catalog");
    catalog.publish(2, &[entry("0.2.0")]);
    me.press("Refresh");
    me.sees("0.2.0. Shows rows");
    me.press("This one");
    me.press("Install");
    let busy = me.has_no_free_thread();
    me.press("Allow");
    me.cannot("Not now");
    drop(busy);
    me.sees("In Work alone");
    me.press("Update");
    me.press("Allow");
    me.sees_no("is out");
}

#[test]
fn a_catalog_offers_another_machine_what_its_version_can_run() {
    let catalog = Fixture::new();
    let entry = |version: &str, min_app: &str| {
        let text = demo(version, "[]");
        let files = [("plugin.toml", text.as_bytes())];
        let mut entry = catalog.entry("demo", "Demo", "Shows rows", version, &files);
        entry.min_app = min_app.parse().unwrap();
        entry
    };
    let own = detached_core::adapters::app_version().to_string();
    catalog.publish(1, &[entry("0.1.0", "0.10.0"), entry("0.2.0", &own)]);
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    let (url, key) = (catalog.url(), catalog.key.clone());
    me.over_there(|me| {
        me.cx
            .update(|_, cx| cx.set_global(CatalogSource { url, key }));
    });
    me.is_older_there(Some(1));
    me.press("Settings");
    me.press_tab("Plugins");
    me.press("Open the Catalog");
    me.sees("0.1.0. Shows rows");
    me.press("Install");
    me.press("Allow");
    me.sees("On, 0.1.0");
    me.sees_no("0.2.0 is out");
    me.is_older_there(None);
    me.sees("0.2.0 is out");
}

#[test]
fn a_plugin_that_broke_can_still_be_mended_or_removed() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        for id in ["from-git", "by-hand"] {
            let dir = sb.path("config/plugins").join(id);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("plugin.toml"), "not toml =").unwrap();
        }
        let git = json!({"url": "https://example.invalid/p.git", "rev": "v1", "commit": "abc"});
        let from = json!({"global": {"from-git": {"source": git}}});
        sb.state.set_block(plugins::BLOCK, from).unwrap();
    });
    me.press("Settings");
    me.press_tab("Plugins");
    me.press_by("by-hand", "Details");
    me.press_by("from-git", "Details");
    me.press("Look for an update");
    me.sees("https://example.invalid/p.git");
    me.press_by("by-hand", "Remove");
    me.press_by("Cancel", "Remove");
    me.sees_no("by-hand");
}

#[test]
fn a_plugin_in_work_says_what_it_does() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        plugin(sb, "notes", PREPARES);
    });
    me.press("Settings");
    me.press_tab("Plugins");
    me.press("Open the Catalog");
    me.press("Choose its folder");
    me.picks_file(me.sb.path("notes"));
    me.press("Details");
    me.sees("On, works from its folder");
    me.press("Try its tools");
    me.sees("read_item");
    me.press("Log");
    me.sees("In development");
    me.sees("fake_mcp ready");
}

const RUNNER: &str = r#"detached = 2
id = "runner"
name = "Runner"

[[tabs]]
id = "console"
title = "Console"
tui = ["pg-dev", "create-checkout"]
"#;

everywhere!(a_plugin_terminal_that_ended_can_be_started_again, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        has(sb, "runner", RUNNER);
        rows(sb, json!([]));
    });
    let db = me.sb.path("bin/dbs.json");
    let ran = || fs::read_to_string(&db).is_ok_and(|s| s.contains("\"name\""));
    me.press("More");
    me.press("Console");
    me.sees("Console has ended");
    assert!(ran());
    rows(&me.sb, json!([]));
    me.press("Start again");
    me.comes_to("Start again did not run the program", |_| ran());
    me.sees("Console has ended");
    me.press("Settings");
    me.press_tab("Plugins");
    me.press("Use Runner");
    me.sees("Off");
});

#[test]
fn the_keys_walk_past_rows_that_are_alike() {
    let row = |name: &str| {
        let notes = format!("# About {name}");
        json!({"name": name, "owner": "ann", "notes": notes, "link": "https://example.com"})
    };
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        has(sb, "ops", OPS);
        rows(sb, json!([row("same"), row("same"), row("last")]));
    });
    let picked = |me: &mut Person, says: &str| {
        me.sees(says);
        let look = me.stands_still();
        let picked = look.things.iter().filter(|e| {
            e.role() == Some(gpui_kit::Role::ListItem)
                && e.label().is_some_and(|l| l.starts_with("Alert"))
                && e.selected() == Some(true)
        });
        assert_eq!(picked.count(), 1);
    };
    me.press("More");
    me.press("Alerts");
    me.sees("Alert last · Owner ann");
    for says in ["About same", "About same", "About last"] {
        me.key("down");
        picked(me, says);
    }
    me.key("up");
    picked(me, "About same");
    me.key("down");
    rows(&me.sb, json!([row("last"), row("same")]));
    me.press("Refresh");
    me.comes_to("the table is the old one", |look| {
        look.called("Alert same · Owner ann").len() == 1
    });
    picked(me, "About last");
}

everywhere!(what_an_agent_does_runs_the_hooks_of_a_plugin, |place| {
    let (mut of, mut account, mut log) = (None, String::new(), PathBuf::new());
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api", "web"]);
        sb.git(&topic.trees[1], &["push", "-q", "-u", "origin", "retry"]);
        topic.forge.seed_jira(JiraSeed::sample());
        let to = crate::issues::account(&topic.forge);
        account = jira::save_account(&sb.state, to).unwrap().id;
        log = sb.path("hooks.jsonl");
        let text = format!(
            "detached = 2\nid = \"notes\"\nname = \"Notes\"\n\n[[hooks]]\nid = \"all\"\n\
             on = [\"mr.opened\", \"mr.merged\", \"issue.transitioned\", \"session.finished\"]\n\
             run = [\"fake-hook\", \"record\", {:?}]\n",
            log.display().to_string()
        );
        has(sb, "notes", &text);
        of = Some(topic);
    });
    let topic = of.unwrap();
    let told = |me: &mut Person, event: &str, times: usize| {
        me.until(&format!("no {times} hooks of {event}"), |_| {
            let all = fs::read_to_string(&log).ok()?;
            let all = all.lines().map(|l| serde_json::from_str(l).unwrap());
            let of: Vec<Value> = all.filter(|e: &Value| e["event"] == event).collect();
            (of.len() >= times).then_some(of)
        })
    };
    let act =
        |action: &str, args: Value| format!("act {}", json!({"action": action, "args": args}));
    let web = &topic.trees[1];

    me.press("Retry payments");
    me.sees("What should we work on");
    let open = act(
        "forge",
        json!({"op": "open_mr", "repo": web, "title": "Web waits"}),
    );
    let to = json!({"op": "transition", "key": "DET-101", "to": "Done"});
    let does = format!("{open}; {}; say Opened", act("tracker", to));
    me.says(&format!("Open it\nfake: {does}"));
    me.hears("Opened");
    assert_eq!(told(me, "mr.opened", 1)[0]["mr"]["title"], "Web waits");
    assert_eq!(
        told(me, "issue.transitioned", 1)[0]["issue"]["accountId"],
        account
    );

    me.press("What to do with the changes");
    me.press("Open merge request…");
    me.types("Payments wait longer");
    me.press("Create");
    me.sees_no("New merge requests");
    told(me, "mr.opened", 2);

    let merge = act("forge", json!({"op": "merge", "repo": web, "mr": 1}));
    let end = json!({"force": true, "goal": "Wait longer", "result": "It waits"});
    let end = act("finish_session", end);
    me.sees("Ready to merge");
    me.press("Hide the panel");
    me.press_field("Message");
    me.says(&format!("End it\nfake: {merge}; {end}"));
    me.press("Allow once");
    assert_eq!(told(me, "mr.merged", 1)[0]["mr"]["title"], "Web waits");
    me.sees("Finish this mission?");
    me.press("Allow once");
    let ended = &told(me, "session.finished", 1)[0]["session"]["summary"];
    assert_eq!(
        (&ended["goal"], &ended["outcome"]),
        (&json!("Wait longer"), &json!("It waits"))
    );
    for (event, n) in [
        ("mr.opened", 2),
        ("mr.merged", 1),
        ("issue.transitioned", 1),
    ] {
        assert_eq!(told(me, event, n).len(), n, "{event}");
    }
});

#[test]
fn an_installed_tracker_plugin_without_a_pinned_version_warns_and_keeps_working() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        let dir = sb.path("config/plugins/legacy-tracker");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("plugin.toml"),
            "detached = 2\nid = \"legacy-tracker\"\nname = \"Legacy Tracker\"\n[tracker]\nrun = [\"uvx\", \"my-tracker\"]\n",
        )
        .unwrap();
        let p = plugins::list(&sb.state, None)
            .unwrap()
            .into_iter()
            .find(|p| p.manifest.id == "legacy-tracker")
            .unwrap();
        plugins::accept(&sb.state, &p).unwrap();
        plugins::set_on(&sb.state, &p, true).unwrap();
    });
    me.press("Settings");
    me.press_tab("Plugins");
    me.sees("Legacy Tracker");
    me.sees("On");
    me.sees("Pin the uvx package version");
}

#[test]
fn hidden_plugin_tab_actions_are_unavailable_and_switching_missions_raises_the_shown_tab() {
    const TAB_ACTIONS: &str = r#"detached = 2
id = "ops-tab"
name = "Ops"

[[tabs]]
id = "alerts"
title = "Alerts"
source = ["pg-dev", "list", "--json"]
columns = [["name", "Alert"], ["owner", "Owner"]]
url = "link"

[[tabs.actions]]
id = "ack"
title = "Acknowledge"
run = ["pg-dev", "args", "{name}"]
"#;

    let me = &mut Person::at(Place::Here, |sb| {
        let _topic = topic(sb, &["api"]);
        crate::past::mission(sb, "web");
        has(sb, "ops-tab", TAB_ACTIONS);
        rows(sb, alert("alpha"));
    });

    me.press("Retry payments");
    me.orders("Ops · Alerts");
    me.sees("Alert alpha · Owner ann");

    me.goes_to("Repositories");
    me.sees("api");
    me.key("secondary-shift-p");
    me.comes_to("no commands", |l| l.buttons("Go to file") > 0);
    let look = me.stands_still();
    assert_eq!(look.buttons("Acknowledge"), 0, "{}", look.describe());
    assert_eq!(look.buttons("Open in browser"), 0, "{}", look.describe());
    me.types("Acknowledge");
    me.cannot_as("Acknowledge", "Open the plugin tab first");
    me.key("enter");
    me.finds_written("Acknowledge");
    me.key("secondary-a");
    me.types("Open in browser");
    me.cannot_as("Open in browser", "Open the plugin tab first");
    me.key("escape");

    me.taps_shift_twice();
    me.types("Acknowledge");
    me.cannot_as("Acknowledge", "Open the plugin tab first");
    me.key("escape");

    me.goes_to("web work");
    me.orders("Ops · Alerts");
    me.sees("Alert alpha · Owner ann");

    me.goes_to("Retry payments");
    me.sees("What should we work on in Retry payments?");
    me.sees("Alert alpha · Owner ann");
    me.key("secondary-shift-p");
    me.types("Acknowledge");
    me.comes_to("Acknowledge should be available on the shown tab", |l| {
        let found: Vec<_> = l
            .called("Acknowledge")
            .into_iter()
            .filter(|e| e.role() == Some(gpui_kit::Role::ListBoxOption))
            .collect();
        !found.is_empty() && found.iter().all(|e| e.disabled() != Some(true))
    });
    me.sees_no("Open the plugin tab first");
    me.key("escape");
}

everywhere!(a_failed_plugin_terminal_starts_when_tried_again, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        has(sb, "bases", DATABASES);
    });
    me.press("More");
    me.press("Console");
    me.sees("Bases requires secret API_TOKEN");
    me.press("Settings");
    me.press_tab("Plugins");
    me.press("Details");
    me.press("Secrets");
    me.press_field("API token");
    me.types("not-secret");
    me.press("Save");
    me.sees_no("Save");
    me.key("escape");
    me.press("Try again");
    me.sees("Database console ready");
});

#[test]
fn a_plugin_of_one_workspace_says_its_themes_need_every_workspace() {
    let theme =
        r##"{"name": "Sunset", "light": {"primary": "#00aa00"}, "dark": {"primary": "#00aa00"}}"##;
    let catalog = Fixture::new();
    let pastel = "detached = 2\nid = \"pastel\"\nname = \"Pastel\"\nthemes = [\"pastel.json\"]\n";
    let entry = catalog.entry(
        "pastel",
        "Pastel",
        "Adds a theme",
        "0.1.0",
        &[
            ("plugin.toml", pastel.as_bytes()),
            ("pastel.json", theme.as_bytes()),
        ],
    );
    catalog.publish(1, &[entry]);
    let me = &mut Person::at(Place::OtherWorkspace, |sb| {
        common::pushed(sb, "api");
        let dir = plugin(
            sb,
            "sunset",
            "detached = 2\nid = \"sunset\"\nname = \"Sunset\"\nthemes = [\"sunset.json\"]\n",
        );
        fs::write(dir.join("sunset.json"), theme).unwrap();
        let scope = Scope::Workspace(common::mission::workspace(sb));
        let p = plugins::install(&sb.state, &dir, &scope).unwrap();
        plugins::accept(&sb.state, &p).unwrap();
        plugins::set_on(&sb.state, &p, true).unwrap();
    });
    let (url, key) = (catalog.url(), catalog.key.clone());
    me.cx
        .update(|_, cx| cx.set_global(CatalogSource { url, key }));
    me.press("Settings");
    me.press_tab("Plugins");
    me.sees("In Work alone");
    me.sees("Its themes show when it is installed for every workspace");
    me.press("Catalog");
    me.sees("0.1.0. Adds a theme");
    me.press("This one");
    me.sees("Every workspace only");
    me.comes_to("Install is still offered", |l| l.buttons("Install") == 0);
    me.press("Every workspace");
    me.press("Install");
    me.sees("In Work alone");
    me.sees("Pastel");
    me.comes_to("Pastel should not carry the workspace warning", |l| {
        l.times("Its themes show when it is installed for every workspace") == 1
    });
}

everywhere!(
    a_polling_plugin_table_keeps_row_actions_live_during_refresh,
    |place| {
        const LIVE: &str = r#"detached = 2
id = "ops-poll"
name = "Ops"

[[tabs]]
id = "alerts"
title = "Alerts"
source = ["pg-dev", "list", "--json"]
columns = [["name", "Alert"], ["owner", "Owner"]]
detail = "notes"
url = "link"
poll_secs = 10

[[tabs.actions]]
id = "ack"
title = "Acknowledge"
run = ["pg-dev", "args", "{name}"]
"#;
        let me = &mut Person::at(place, |sb| {
            common::pushed(sb, "api");
            has(sb, "ops-poll", LIVE);
            rows(sb, alert("alpha"));
        });
        me.press("More");
        me.press("Alerts");
        me.press("Alert alpha · Owner ann");
        me.sees("About alpha");
        rows(&me.sb, alert("beta"));
        let held = me.work_waits();
        me.waits(10);
        let look = me.stands_still();
        assert!(!look.says("beta"), "{}", look.describe());
        let copy = "Copy selected row: Alert alpha · Owner ann";
        for label in ["Acknowledge", "Open in browser", copy] {
            let found = look.called(label);
            assert!(
                !found.is_empty() && found.iter().all(|e| e.disabled() != Some(true)),
                "{label} disabled while polling{}",
                look.describe()
            );
        }
        me.key("enter");
        assert_eq!(
            me.cx.opened_url().as_deref(),
            Some("https://example.com/alpha")
        );
        me.press(copy);
        me.has_copied("Alert alpha · Owner ann");
        drop(held);
        me.sees("beta");
    }
);

#[test]
fn plugin_log_tab_says_loading_while_reading() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        has(sb, "bases", DATABASES);
    });
    me.opens_settings("Plugins", "Installed");
    me.press("Details");
    let held = me.has_no_free_thread();
    me.press("Log");
    me.sees("Loading…");
    assert_eq!(me.stands_still().times("Nothing in the log yet."), 0);
    drop(held);
    me.sees("Nothing in the log yet.");
}

#[test]
fn a_late_plugin_install_keeps_another_settings_page_and_notifies() {
    let theme =
        r##"{"name": "Sunset", "light": {"primary": "#00aa00"}, "dark": {"primary": "#00aa00"}}"##;
    let catalog = Fixture::new();
    let pastel = "detached = 2\nid = \"pastel\"\nname = \"Pastel\"\nthemes = [\"pastel.json\"]\n";
    let entry = catalog.entry(
        "pastel",
        "Pastel",
        "Adds a theme",
        "0.1.0",
        &[
            ("plugin.toml", pastel.as_bytes()),
            ("pastel.json", theme.as_bytes()),
        ],
    );
    catalog.publish(1, &[entry]);
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    let (url, key) = (catalog.url(), catalog.key.clone());
    me.cx
        .update(|_, cx| cx.set_global(CatalogSource { url, key }));
    me.press("Settings");
    me.press_tab("Plugins");
    me.press("Catalog");
    me.sees("0.1.0. Adds a theme");
    let held = me.work_waits();
    me.press("Install");
    me.press_tab("General");
    me.sees("Appearance");
    drop(held);
    me.sees("Pastel is installed");
    let look = me.stands_still();
    assert!(
        look.says("System follows the computer"),
        "{}",
        look.describe()
    );
    assert_eq!(look.times("Installed"), 0, "{}", look.describe());
    me.press_by("Pastel is installed", "Open");
    me.sees("Installed");
    me.sees("Pastel");
}

everywhere!(
    a_plugin_tab_remembers_its_picked_repository_across_restarts,
    |place| {
        const TAB: &str = r#"detached = 2
id = "ops-repo"
name = "Ops"

[[tabs]]
id = "alerts"
title = "Alerts"
source = ["pg-dev", "list", "--json"]
columns = [["name", "Alert"], ["owner", "Owner"]]
"#;
        let me = &mut Person::at(place, |sb| {
            _ = topic(sb, &["api", "web"]);
            has(sb, "ops-repo", TAB);
            rows(sb, alert("alpha"));
        });
        me.press("Retry payments");
        me.orders("Ops · Alerts");
        me.sees("Alerts · api");
        me.sees("Alert alpha · Owner ann");

        me.press_by("Refresh", "api");
        me.press("web");
        me.sees("Alerts · web");
        me.sees_no("Alerts · api");

        me.press_tab("Mission");
        me.orders("Ops · Alerts");
        me.sees("Alerts · api");
        me.sees("Alerts · web");

        me.press("Close Alerts · api");
        me.sees_no("Alerts · api");
        me.restarts();
        me.goes_to("Retry payments");
        me.sees("Alerts · web");
        assert_eq!(me.stands_still().times("Alerts · api"), 0);
    }
);

everywhere!(a_failed_external_doc_loads_when_tried_again, |place| {
    let mut tamper = PathBuf::new();
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        let dir = plugin(sb, "ops", OPS);
        let p = plugins::install(&sb.state, &dir, &Scope::Global).unwrap();
        plugins::accept(&sb.state, &p).unwrap();
        plugins::set_on(&sb.state, &p, true).unwrap();
        tamper = p.dir.join("tamper.txt");
    });
    me.press("Search or run a command");
    me.types("rate limit");
    me.sees("API Rate Limits");
    fs::write(&tamper, "changed").unwrap();
    me.press_line("API Rate Limits");
    me.sees("Try again");
    assert_eq!(me.stands_still().times("Max 100 requests per minute."), 0);
    fs::remove_file(&tamper).unwrap();
    me.press("Try again");
    me.sees("Max 100 requests per minute.");
    me.sees_no("Try again");
});

#[test]
fn a_slow_plugin_action_preview_does_not_confirm_after_leaving() {
    const GUARDED: &str = r#"detached = 2
id = "guarded"
name = "Guarded"

[[tabs]]
id = "databases"
title = "Databases"
source = ["pg-dev", "list", "--json"]
columns = [["name", "Database"], ["owner", "Owner"]]

[[tabs.actions]]
id = "drop"
title = "Drop"
confirm = "Drop {name}?"
run = ["pg-dev", "drop", "--", "{name}"]

[[actions]]
id = "restart"
title = "Restart the job"
confirm = "Restart on {branch}?"
run = ["pg-dev", "args", "{branch}", "restarted"]
output = "clipboard"
"#;
    let me = &mut Person::at(Place::Here, |sb| {
        _ = topic(sb, &["api", "web"]);
        has(sb, "guarded", GUARDED);
        rows(
            sb,
            json!([{"name": "first", "owner": "ann"}, {"name": "second", "owner": "bob"}]),
        );
    });
    me.press("Retry payments");
    me.orders("Guarded · Databases");
    me.sees("Database second · Owner bob");

    // Leaving the page while a tab action preview loads cancels instead of confirming there.
    me.press("Database second · Owner bob");
    let held = me.work_waits();
    me.press("Drop");
    me.goes_to("Repositories");
    drop(held);
    me.sees("Drop was not run");
    assert_eq!(me.stands_still().times("Drop second?"), 0);
    me.waits(11);
    me.sees_no("Drop was not run");

    // Changing the tab's repository while its preview loads also cancels.
    me.goes_to("Retry payments");
    me.sees("Database second · Owner bob");
    me.press("Database second · Owner bob");
    let held = me.work_waits();
    me.press("Drop");
    me.press_by("Refresh", "api");
    me.press("web");
    drop(held);
    me.sees("Drop was not run");
    assert_eq!(me.stands_still().times("Drop second?"), 0);

    // Leaving while a global action preview loads cancels instead of popping over the new page.
    me.key("secondary-shift-p");
    me.types("Restart the job");
    me.sees("Restart the job");
    let held = me.work_waits();
    me.key("enter");
    me.goes_to("History");
    drop(held);
    me.sees("Restart the job was not run");
    assert_eq!(me.stands_still().times("Restart on retry?"), 0);
}

everywhere!(
    a_broken_catalog_plugin_can_be_installed_again_and_keeps_its_secrets,
    |place| {
        let catalog = Fixture::new();
        let text = format!(
            "{}\n[[secrets]]\nname = \"API_TOKEN\"\ntitle = \"API token\"\n",
            demo("0.1.0", "[]")
        );
        let entry = catalog.entry(
            "demo",
            "Demo",
            "Shows rows",
            "0.1.0",
            &[("plugin.toml", text.as_bytes())],
        );
        catalog.publish(1, &[entry]);
        let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
        let (url, key) = (catalog.url(), catalog.key.clone());
        let set_catalog = |me: &mut Person| {
            let (url, key) = (url.clone(), key.clone());
            me.cx
                .update(|_, cx| cx.set_global(CatalogSource { url, key }));
        };
        if place == Place::OtherMachine {
            me.over_there(set_catalog);
        } else {
            set_catalog(me);
        }
        me.press("Settings");
        me.press_tab("Plugins");
        me.press("Open the Catalog");
        me.press("Install");
        me.press("Allow");
        me.sees("On, 0.1.0");
        me.press("Details");
        me.press("Secrets");
        me.press_field("API token");
        me.types("keep-me");
        me.press("Save");
        me.sees_no("Save");
        me.key("escape");

        fs::write(me.sb.path("config/plugins/demo/plugin.toml"), "not toml =").unwrap();
        me.waits(31);

        me.opens_settings("Plugins", "Installed");
        me.sees("Install again");
        me.sees_no("On, 0.1.0");
        me.press("Catalog");
        me.sees("Install again");
        assert_eq!(me.stands_still().times("Installed"), 1);

        me.press("Install again");
        me.sees_no("Install again");
        me.comes_to("Catalog shows Installed", |l| l.times("Installed") == 2);
        me.goes_to("Installed");
        me.sees("On, 0.1.0");
        me.press("Details");
        me.press("Secrets");
        me.sees("Forget it");
    }
);

#[test]
fn a_broken_plugin_still_opens_its_log() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        let dir = sb.path("config/plugins/broken-installed");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("plugin.toml"),
            "detached = 99\nid = \"broken-installed\"\nname = \"Broken\"\n",
        )
        .unwrap();
        plugins::append_log(
            &sb.state,
            &Scope::Global,
            "broken-installed",
            "last run failed",
        )
        .unwrap();
        plugin(sb, "notes", PREPARES);
    });
    me.press("Settings");
    me.press_tab("Plugins");
    me.sees("broken-installed");
    me.press_by("broken-installed", "Details");
    me.press("Log");
    me.sees("last run failed");

    me.press("Settings");
    me.press_tab("Plugins");
    me.press("Catalog");
    me.press("Choose its folder");
    me.picks_file(me.sb.path("notes"));
    me.sees("On, works from its folder");
    common::wait_until(&mut me.cx, |cx| cx.read(kernel::invalidate::watching));
    fs::write(me.sb.path("notes/plugin.toml"), "not toml =").unwrap();
    me.sees("prepares");
    me.sees_no("On, works from its folder");
    me.press_by("prepares", "Details");
    me.press("Log");
    me.sees("dev reload error:");
    me.sees("In development");
}

everywhere!(a_failed_poll_keeps_a_plugin_table_visible, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        has(sb, "ops", OPS);
        rows(sb, json!("broken"));
    });
    me.press("More");
    me.press("Alerts");
    me.sees("JSON array of objects");
    me.sees("Try again");
    let look = me.stands_still();
    assert_eq!(look.times("Nothing here now."), 0, "{}", look.describe());

    rows(&me.sb, alert("alpha"));
    me.press("Try again");
    me.sees("Alert alpha · Owner ann");
    me.sees_no("Try again");
    me.press("Alert alpha · Owner ann");
    me.sees("About alpha");

    rows(&me.sb, json!("broken"));
    me.waits(10);
    me.sees("JSON array of objects");
    me.sees_over("Try again", "Alert alpha · Owner ann");
    let look = me.stands_still();
    assert!(look.says("About alpha"), "{}", look.describe());
    let open = look.called("Open in browser");
    assert!(
        !open.is_empty() && open.iter().all(|e| e.disabled() != Some(true)),
        "Open in browser disabled after failed poll{}",
        look.describe()
    );

    rows(&me.sb, alert("beta"));
    me.press("Try again");
    me.sees("Alert beta · Owner ann");
    me.sees_no("Try again");
});
