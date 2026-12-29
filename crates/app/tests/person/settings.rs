//! What one sets, and where it holds.

use detached_core::adapters;
use detached_core::asks::{self, Allowed, Row};
use detached_core::chat_settings::Preset;
use detached_core::types::{AccountInput, Provider};
use detached_core::{api, secrets};

use crate::common;
use crate::hand::{Person, Place, everywhere, own};
use crate::work::{begins_over, begins_to};

everywhere!(limits_hold_after_a_restart, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    me.opens_settings("Agents", "Limits and prices");
    me.has_set("Workers and Councils", "No limit");
    me.press("Up to");
    me.has_set("Workers and Councils", "4");
    me.press("−");
    me.has_set("Workers and Councils", "3");
    me.has_set("Keep awake", "Auto");
    me.press_by("Keep awake", "On");
    me.has_set("Keep awake", "On");
    me.restarts();
    me.opens_settings("Agents", "Limits and prices");
    me.has_set("Workers and Councils", "3");
    me.has_set("Keep awake", "On");
});

everywhere!(without_councils_there_is_no_second_opinion, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    me.opens_settings("Agents", "New missions");
    me.has_set("Second opinion", "Big changes");
    me.press("Always");
    me.has_set("Second opinion", "Always");
    me.goes_to("Limits and prices");
    me.press("None");
    me.goes_to("New missions");
    me.sees("Councils are set to None in Limits and prices");
    me.cannot("Big changes");
});

everywhere!(
    what_is_hidden_is_not_in_the_tree_until_it_is_shown_again,
    |place| {
        let me = &mut Person::at(place, |sb| {
            let api = common::pushed(sb, "api");
            sb.commit(&api, "run.log", "ran", "Keep the log");
        });
        me.goes_to("Repositories");
        me.press("api");
        me.sees("run.log");
        me.opens_settings("Repositories", "Hidden files");
        me.press_field("A name to hide");
        me.types("[z-a]");
        me.press("Hide");
        me.sees("invalid range");
        me.key("secondary-a");
        me.types("*.log");
        me.press("Hide");
        me.sees("Show again");
        me.sees_no("invalid range");
        me.press("Back");
        me.sees("README");
        me.sees_no("run.log");
        me.opens_settings("Repositories", "Hidden files");
        me.press("Show again");
        me.sees_no("Show again");
        me.press("Back");
        me.sees("run.log");
    }
);

everywhere!(two_names_are_hidden_one_right_after_the_other, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    me.opens_settings("Repositories", "Hidden files");
    me.press_field("A name to hide");
    me.types("logs");
    me.press_and_at_once("Hide", &["secondary-a", "t", "m", "p"]);
    me.sees("Show again");
    me.press("Hide");
    me.comes_to("the second one is not hidden", |look| {
        look.times("Show again") == 2
    });
});

#[test]
fn a_page_follows_what_is_set_at_the_other_machine() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    me.opens_settings("Repositories", "Hidden files");
    me.sees("On Home");
    me.over_there(|me| {
        me.opens_settings("Repositories", "Hidden files");
        me.press_field("A name to hide");
        me.types("*.log");
        me.press("Hide");
    });
    me.sees("*.log");
    me.opens_settings("Repositories", "Repositories");
    me.has_set("Fetch in the background", "on");
    me.over_there(|me| {
        me.opens_settings("Repositories", "Repositories");
        me.press("Fetch in the background");
    });
    me.has_set("Fetch in the background", "off");
}

everywhere!(
    an_environment_is_made_for_all_or_for_one_repository,
    |place| {
        let me = &mut Person::at(place, |sb| {
            common::pushed(sb, "api");
            let vars: Vec<_> = (0..10).map(|n| (format!("KEY_{n}"), "1".into())).collect();
            secrets::save(&sb.state, "staging", &vars).unwrap();
        });
        me.opens_settings("Connections", "Environments");
        me.sees("KEY_0, KEY_1, KEY_2 and 7 more");
        me.press("New");
        me.press_field("Name");
        me.types("dev");
        me.press("This repository");
        me.sees("The new environment has changes that are not saved");
        me.press("Keep editing");
        me.press("Back");
        me.opens_settings("Connections", "Environments");
        me.finds_written("dev");
        me.press_field("Variable");
        me.types("PORT");
        me.press_field("Value");
        me.types("4001");
        me.press("Save");
        me.sees("dev");
        me.press("This repository");
        me.sees_no("staging");
        me.press("New");
        me.press_field("Name");
        me.types("own");
        me.press_field("Variable");
        me.types("HOST");
        me.press_field("Value");
        me.types("a.example");
        me.press("Save");
        me.sees("own");
        me.restarts();
        me.opens_settings("Connections", "Environments");
        me.sees("dev");
        me.sees_no("own");
        me.press_by("dev", "Remove");
        me.sees("Its variables and values go for good.");
        me.press("Cancel");
        me.sees("dev");
        me.press_by("dev", "Remove");
        me.press_by("Cancel", "Remove");
        me.sees_no("dev");
        me.sees("staging");
    }
);

/// Fills the form of an environment and saves it.
fn environment(me: &mut Person, name: &str, vars: &[(&str, &str)]) {
    me.press("New");
    me.press_field("Name");
    me.types(name);
    for (at, (var, value)) in vars.iter().enumerate() {
        if at > 0 {
            me.press("Add a variable");
        }
        me.press_field("Variable");
        me.types(var);
        me.press_field("Value");
        me.types(value);
    }
    me.press_by("Cancel", "Save");
}

everywhere!(an_environment_says_where_its_variables_come_from, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    me.opens_settings("Connections", "Environments");
    environment(me, "dev", &[("HOST", "a"), ("PORT", "1")]);
    me.sees("HOST, PORT");
    me.press("This workspace");
    environment(me, "dev", &[("PORT", "2")]);
    me.sees("PORT; HOST from everywhere");
    me.press("This repository");
    environment(me, "dev", &[("TOKEN", "3")]);
    me.sees("TOKEN; PORT from the workspace; HOST from everywhere");
    me.press("Remove");
    me.sees("dev of the workspace is used then");
    me.press_by("Cancel", "Remove");
    me.sees_no("TOKEN");
});

everywhere!(
    a_value_not_saved_is_told_once_settings_are_closed,
    |place| {
        let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
        me.opens_settings("Connections", "Environments");
        environment(me, "dev", &[("HOST", "a")]);
        me.sees("HOST");
        me.press("New");
        me.press_field("Name");
        me.types("dev");
        me.press_field("Variable");
        me.types("PORT");
        me.press_and_at_once("Save", &["escape", "escape"]);
        me.sees("dev is there already");
    }
);

#[test]
fn environments_begin_anew_when_their_key_is_gone() {
    let me = &mut Person::at(Place::Here, |sb| {
        let vars = [("HOST".into(), "a".into())];
        secrets::save(&sb.state, "staging", &vars).unwrap();
        sb.state.tokens.delete("env-store-key").unwrap();
    });
    me.opens_settings("Connections", "Environments");
    me.sees("staging");
    environment(me, "dev", &[("PORT", "1")]);
    me.sees("PORT");
    me.sees("secrets could not be read and was moved aside");
    assert!(me.sb.state.data_dir.join("secrets.bad").exists());
    me.press_by("staging", "Remove");
    me.press_by("Cancel", "Remove");
    me.sees_no("staging");
}

everywhere!(a_new_environment_replaces_none_of_its_name, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    me.opens_settings("Connections", "Environments");
    environment(me, "dev", &[("HOST", "a")]);
    me.sees("HOST");
    environment(me, "dev", &[("PORT", "1")]);
    me.sees("dev is there already");
    me.press("Cancel");
    me.sees("HOST");
    environment(me, "own", &[("PORT", "1"), ("PORT", "2")]);
    me.sees("PORT is there twice");
    me.press("Cancel");
    environment(me, "own", &[("", "1")]);
    me.sees("A value has no name");
});

everywhere!(
    a_repository_differs_from_the_others_until_it_goes_back,
    |place| {
        let me = &mut Person::at(place, |sb| {
            common::pushed(sb, "api");
            common::pushed(sb, "web");
        });
        // So tall that the page needs no scrolling.
        me.sizes(1200., 2000.);
        me.opens_settings("Repositories", "Repositories");
        me.sees("Every repository uses these settings.");
        me.press("Set up");
        me.types("make check");
        me.key("enter");
        me.has_set("Check", "make check");
        me.cannot("Include forks");
        me.press("Add an exception…");
        me.press("web");
        me.press_by("Choose a setting to override", "Fetch in the background");
        me.sees("Fetch off");
        me.press_by("Fetch off", "Change");
        me.key("secondary-a");
        me.types("make test");
        me.key("enter");
        me.sees("Check: make test, fetch off");
        me.restarts();
        me.goes_to("Repositories");
        me.press("web");
        me.press_tab("Settings");
        me.sees("Check: make test, fetch off");
        me.press("Change");
        me.press("web");
        me.press("Back to the default");
        me.sees("Every repository uses these settings.");
    }
);

everywhere!(what_agents_may_do_in_one_repository_is_set_whole, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    // So tall that the page needs no scrolling.
    me.sizes(1200., 2000.);
    me.opens_settings("Repositories", "Repositories");
    me.cannot("Include forks");
    me.press("Agents may work here");
    me.press("Include forks");
    me.has_set("Include forks", "on");
    me.press_field("Trusted remote");
    me.types("upstream");
    me.press("Save");
    me.press("Add an exception…");
    me.press("api");
    me.press_by("Choose a setting to override", "Include forks");
    me.sees("Agents may work here (upstream)");
});

everywhere!(two_quick_changes_of_what_agents_may_do_both_stay, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    // So tall that the page needs no scrolling.
    me.sizes(1200., 2000.);
    me.opens_settings("Repositories", "Repositories");
    me.press("Agents may work here");
    me.has_set("Agents may work here", "on");
    let mut busy = None;
    match place {
        Place::OtherMachine => me.over_there(|me| busy = Some(me.has_no_free_thread())),
        _ => busy = Some(me.has_no_free_thread()),
    }
    me.press("Include forks");
    me.press_field("Trusted remote");
    me.types("upstream");
    me.press("Save");
    drop(busy);
    me.has_set("Include forks", "on");
    if place == Place::OtherMachine {
        // One on 0.11.3 gets the whole of it.
        me.is_older_there(Some(1));
        me.press("Include forks");
        me.has_set("Include forks", "off");
    }
    me.restarts();
    me.opens_settings("Repositories", "Repositories");
    me.finds_written("upstream");
});

everywhere!(
    environments_of_one_repository_go_only_when_one_says_so,
    |place| {
        let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
        // So tall that the page needs no scrolling.
        me.sizes(1200., 2000.);
        me.opens_settings("Repositories", "Repositories");
        me.press("Add an exception…");
        me.press("api");
        me.sees("Choose a setting to override");
        // Its own stand under those of all.
        me.tries("Environments");
        me.press("New");
        me.press_field("Name");
        me.types("dev");
        me.press_field("Variable");
        me.types("PORT");
        me.press_field("Value");
        me.types("4001");
        me.press_by("Add a variable", "Save");
        me.sees("Environments: dev");
        me.press_by("Environments: dev", "api");
        me.press("Back to the default");
        me.sees("Remove the environments of api?");
        me.press("Cancel");
        me.sees("Environments: dev");
        me.press("Back to the default");
        me.press("Remove its environments");
        me.sees("Every repository uses these settings.");
    }
);

everywhere!(what_was_always_allowed_is_asked_again, |place| {
    let me = &mut Person::at(place, |sb| {
        for act in ["push to main", "merge into main"] {
            let always = Allowed {
                row: Row::Main,
                act: act.into(),
                repo: Some("api".into()),
            };
            asks::allow(&sb.state, always).unwrap();
        }
    });
    me.opens_settings("Agents", "Asks you first");
    me.sees("merge into main in api");
    me.press_by("Can't be undone", "Do it");
    me.has_set("Can't be undone", "Do it");
    me.press_by("push to main in api", "Ask again");
    me.sees_no("push to main in api");
    me.sees("merge into main in api");
    me.press("Ask again");
    me.sees_no("merge into main in api");
    me.restarts();
    me.opens_settings("Agents", "Asks you first");
    me.has_set("Can't be undone", "Do it");
    me.has_set("Main and deploy", "Ask");
    me.sees_no("Always allowed");
});

everywhere!(a_repository_is_only_read_until_it_is_taken_off, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        common::pushed(sb, "web");
    });
    me.opens_settings("Repositories", "Workspaces");
    me.press("Add");
    me.press("web");
    me.press("Remove");
    me.sees_no("Remove");
    me.press("Add");
    me.press("web");
    me.sees("Remove");
    me.restarts();
    me.goes_to("Repositories");
    me.press("web");
    me.press_tab("Settings");
    me.has_set("Read only", "on");
    me.opens_settings("Repositories", "Workspaces");
    me.press("Remove");
    me.sees_no("Remove");
});

#[test]
fn a_setting_is_found_by_its_name_and_the_pages_by_keys() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    me.key("secondary-,");
    me.key("/");
    me.types("read-only");
    me.sees("Agents read them, nothing writes to them");
    me.sees_no("Hidden files");
    me.key("escape");
    me.sees("Hidden files");
    me.press_tab("General");
    for (key, page) in [
        ("j", "While Detached is in the background"),
        ("ctrl-n", "Click a row to record its keys"),
        ("k", "While Detached is in the background"),
        ("ctrl-p", "System follows the computer"),
    ] {
        me.key(key);
        me.sees(page);
    }
    for _ in 0..8 {
        me.key("tab");
    }
    me.key("escape");
    me.sees_no("Appearance");
    me.key("secondary-,");
    me.key("/");
    me.types("sharing");
    me.sees("api");
    me.key("enter");
    me.sees("What is shared goes to git with your next commit");
}

#[test]
fn what_the_search_of_settings_names_stands_on_its_page() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    me.sizes(1200., 6000.);
    let tabs = [
        (
            "General",
            vec![
                ("appearance", "Appearance"),
                ("alerts", "Alerts"),
                ("keymap", "Keys"),
                ("updates", "Updates"),
            ],
        ),
        (
            "Agents",
            vec![
                ("agents", "Installed agents"),
                ("chat", "New missions"),
                ("asks", "Asks you first"),
                ("usage", "Limits and prices"),
            ],
        ),
        (
            "Connections",
            vec![
                ("accounts", "Accounts"),
                ("remote", "Network"),
                ("env", "Environments"),
            ],
        ),
        (
            "Repositories",
            vec![
                ("repositories", "Repositories"),
                ("workspace", "Workspaces"),
                ("files", "Hidden files"),
            ],
        ),
        (
            "Plugins",
            vec![("plugins", "Installed"), ("catalog", "Catalog")],
        ),
    ];
    for (tab, pages) in tabs {
        for (id, page) in pages {
            me.opens_settings(tab, page);
            let [there, _] = detached_app::settings::found_by(id);
            for name in there {
                me.sees(name);
            }
        }
    }
}

#[test]
fn a_broken_file_of_settings_is_told_of_and_kept() {
    let broken = [
        ("settings.json", "{bad settings"),
        ("ui.json", "{bad ui"),
        ("keymap.json", r#"{"panel.panels": 7}"#),
    ];
    let me = &mut Person::at(Place::Here, |sb| {
        for (file, text) in broken {
            std::fs::write(sb.state.config_dir.join(file), text).unwrap();
        }
    });
    me.sees("settings.json could not be read and was moved aside");
    me.sees("ui.json could not be read and was moved aside");
    me.sees("keymap.json could not be read");
    let kept = ["settings.json.bad", "ui.json.bad", "keymap.json"];
    for (file, (_, text)) in kept.into_iter().zip(broken) {
        let file = me.sb.state.config_dir.join(file);
        assert_eq!(std::fs::read_to_string(file).unwrap(), text);
    }
}

#[test]
fn what_a_power_cut_broke_is_told_of_and_the_work_goes_on() {
    let broken = [("messages.json", ""), ("sessions.json", r#"[{"id"#)];
    let work = r#"Mend it
fake: act {"action": "track", "args": {"items": [{"title": "Mend the page", "brief": "fake: write mended.txt ok\u003b commit mended\u003b report-step Mended it"}]}}"#;
    let me = &mut begins_over(Place::Here, work, "{}", |sb, api| {
        common::mark_trusted(sb, api);
        std::fs::create_dir_all(&sb.state.data_dir).unwrap();
        for (file, text) in broken {
            std::fs::write(sb.state.data_dir.join(file), text).unwrap();
        }
    });
    for (file, text) in broken {
        me.sees(&format!("{file} could not be read and was moved aside"));
        let kept = me.sb.state.data_dir.join(format!("{file}.bad"));
        assert_eq!(std::fs::read_to_string(kept).unwrap(), text);
    }
    me.sees("1 of 1");
    me.sees("Woken by new messages");
    me.restarts();
    me.goes_to("Mend it");
    me.sees("1 of 1");
    me.sees("Woken by new messages");
}

everywhere!(
    the_settings_of_a_repository_are_those_of_its_worktrees,
    |place| {
        let me = &mut begins_to(
            place,
            "Mend it\nfake: in api; write a.txt one; say Mended",
            "{}",
        );
        me.sees("Mended");
        me.press("Search or run a command");
        me.types("Repository settings");
        me.key("enter");
        me.sees("Take it off the list");
        me.sees(&own("repos/api"));
        me.sees("As in every repository");
    }
);

everywhere!(new_missions_say_the_exact_way_that_is_kept, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        let kept = |p: &mut Preset| {
            for agent in ["claude", "codex"] {
                p.choices(agent).mode = Some("full".into());
            }
        };
        Preset::save(&sb.state, kept).unwrap();
        let on = |c: &mut adapters::Config| c.codex = true;
        sb.state.change_block(adapters::BLOCK, on).unwrap();
    });
    me.opens_settings("Agents", "New missions");
    // Claude begins no new mission so.
    me.has_set("Works", "On its own");
    me.sees("Asks only before what is dangerous");
    me.press_by("Agent", "Agent");
    me.press("Codex");
    me.sees("Never asks: runs everything without asking");
    me.press("On its own");
    me.has_set("Works", "On its own");
    me.sees_no("Never asks");
});
everywhere!(a_mission_goes_by_the_account_of_its_repository, |place| {
    let me = &mut Person::at(place, |sb| {
        let at = common::repo(sb, "web");
        let url = "https://git.example/shop/web.git";
        sb.git(&at, &["remote", "add", "origin", url]);
        let tree = sb.path("work/retry").display().to_string();
        sb.git(&at, &["worktree", "add", "-qb", "retry", &tree]);
        for label in ["Mine", "Of the shop"] {
            let account = AccountInput {
                id: None,
                provider: Provider::GitlabSelfHosted,
                label: label.into(),
                base_url: "https://git.example".into(),
                username: "dev".into(),
                token: Some("t".into()),
            };
            api::save_account(&sb.state, account).unwrap();
        }
    });
    me.goes_to("Repositories");
    me.menu_of("web");
    me.press("Settings…");
    me.press_by("Merge requests, git.example", "Account");
    me.press("Of the shop");
    me.has_set("Merge requests, git.example", "Of the shop");
    let repo = me.sb.path("work/retry").display().to_string();
    let goes_by_it = |me: &mut Person| {
        let core = me.cx.update(|_, cx| kernel::core(cx).clone());
        let hosts = api::forge_hosts(&core, &repo).unwrap().hosts;
        let accounts = api::list_accounts(&core).unwrap();
        let named = accounts.iter().find(|a| a.label == "Of the shop").unwrap();
        assert_eq!(hosts[0].account_id.as_ref(), Some(&named.id));
    };
    match place {
        Place::OtherMachine => me.over_there(goes_by_it),
        _ => goes_by_it(me),
    }
});

everywhere!(a_repository_may_have_an_account_of_its_own, |place| {
    let me = &mut Person::at(place, |sb| {
        for name in ["api", "web"] {
            let at = common::repo(sb, name);
            sb.git(
                &at,
                &[
                    "remote",
                    "add",
                    "origin",
                    &format!("https://git.example/shop/{name}.git"),
                ],
            );
        }
        for label in ["Mine", "Of the shop"] {
            let account = AccountInput {
                id: None,
                provider: Provider::GitlabSelfHosted,
                label: label.into(),
                base_url: "https://git.example".into(),
                username: "dev".into(),
                token: Some("t".into()),
            };
            api::save_account(&sb.state, account).unwrap();
        }
    });
    me.goes_to("Repositories");
    me.menu_of("web");
    me.press("Settings…");
    me.press_by("Merge requests, git.example", "Account");
    me.press("Of the shop");
    me.has_set("Merge requests, git.example", "Of the shop");
    me.restarts();
    me.goes_to("Repositories");
    me.menu_of("web");
    me.press("Settings…");
    me.has_set("Merge requests, git.example", "Of the shop");
    me.goes_to("Repositories");
    me.menu_of("api");
    me.press("Settings…");
    me.has_set("Merge requests, git.example", "Choose an account");
});

everywhere!(
    a_secret_s_allowed_addresses_are_told_shown_and_can_be_removed,
    |place| {
        use std::env::consts::EXE_SUFFIX;
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        use std::path::Path;
        use std::thread;

        use detached_core::plugins;
        use serde_json::json;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        thread::spawn(move || {
            for stream in listener.incoming().take(8) {
                let Ok(mut stream) = stream else { break };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|n| n > 0) {
                    if line == "\r\n" || line == "\n" {
                        break;
                    }
                    line.clear();
                }
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                );
            }
        });

        let me = &mut begins_over(place, "Check api\nfake: say Ready", "{}", |sb, _| {
            let bin_dir = sb.path("bin");
            std::fs::create_dir_all(&bin_dir).unwrap();
            let http_bin = detached_core::testutil::bin("detached-plugins-native", "detached-http");
            let dst = bin_dir.join(format!("detached-http{EXE_SUFFIX}"));
            std::fs::copy(&http_bin, dst).unwrap();
            {
                let mut env = sb.state.env.write().unwrap();
                let paths = std::env::split_paths(&env.path).collect::<Vec<_>>();
                let all = std::iter::once(bin_dir).chain(paths);
                env.path = std::env::join_paths(all).unwrap().into_string().unwrap();
            }
            let manifest =
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/plugins/http/plugin.toml");
            let src = sb.path("http-plugin");
            std::fs::create_dir_all(&src).unwrap();
            std::fs::copy(manifest, src.join("plugin.toml")).unwrap();
            let p = plugins::install(&sb.state, &src, &plugins::Scope::Global).unwrap();
            plugins::accept(&sb.state, &p).unwrap();
            plugins::set_on(&sb.state, &p, true).unwrap();
            let active = plugins::active(&sb.state, None, "http").unwrap();
            plugins::mcp::list_tools(&sb.state, &active, &Default::default()).unwrap();
            secrets::save(
                &sb.state,
                "dev",
                &[("API_TOKEN".into(), "e2e-super-secret-token-42".into())],
            )
            .unwrap();
        });
        me.hears("Ready");

        let tree = me.tree("feature/mission");
        let send = |tag: &str| {
            let call = json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "http__send",
                    "arguments": {
                        "text": format!("GET {url}/ping\nAuthorization: Bearer {{{{API_TOKEN}}}}\n"),
                        "path": tree,
                        "environment": "dev",
                    }
                }
            });
            format!("fake: mcp {call}; say {tag}")
        };

        me.says(&send("First done"));
        me.sees(&format!("Send API_TOKEN of dev to {url}"));
        me.sees("Any agent in this repository may do so from now on");
        me.press("Allow once");
        me.sees("First done");

        // Now allowed for this repository without asking again.
        me.says(&send("Second done"));
        me.sees("Second done");

        // Settings > Environments lists the allowed address and lets the user remove it.
        me.opens_settings("Connections", "Environments");
        let row = format!("API_TOKEN · {url}");
        me.sees(&row);
        me.press_by(&row, "Remove");
        me.sees_no(&url);
        me.key("escape");

        // Removing the address makes the next agent request ask again.
        me.press_field("Message");
        me.says(&send("Third done"));
        me.sees("Any agent in this repository may do so from now on");
        me.press("Not now");
        me.sees("Third done");
    }
);

everywhere!(only_this_computers_paths_are_shortened_with_home, |place| {
    let home = std::env::home_dir().unwrap();
    let folder = home.join(".detached-path-test");
    let excluded = folder.join("ghost").display().to_string();
    let folder = folder.display().to_string();
    let want = if place == Place::OtherMachine {
        excluded.as_str()
    } else {
        "~/.detached-path-test/ghost"
    };
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        let ws = common::mission::workspace(sb);
        sb.state.add_folder(Some(ws.clone()), folder).unwrap();
        sb.state.exclude_repo(ws, excluded.clone()).unwrap();
    });
    me.sizes(1200., 2000.);
    me.goes_to("Repositories");
    me.press("Removed");
    me.sees("ghost");
    let look = me.stands_still();
    assert!(
        look.texts.iter().any(|t| t.visible() && t.text() == want),
        "expected {want:?} in Removed{}",
        look.describe()
    );
    me.opens_settings("Repositories", "Workspaces");
    me.sees("Taken off the list");
    let look = me.stands_still();
    assert!(
        look.texts.iter().any(|t| t.visible() && t.text() == want),
        "expected {want:?} in Workspaces{}",
        look.describe()
    );
});

#[test]
fn a_check_stays_in_its_field_until_its_machine_has_it() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    me.sizes(1200., 2000.);
    me.opens_settings("Repositories", "Repositories");
    me.press("Set up");
    me.types("make check");
    me.loses_the_line_at("enter");
    me.waits(60);
    me.has_the_line_again();
    me.finds_written("make check");
    me.press("Use it");
    me.has_set("Check", "make check");
}

everywhere!(an_account_of_git_is_of_the_same_server, |place| {
    let me = &mut Person::at(place, |sb| {
        let at = common::repo(sb, "api");
        let url = "https://git.example/shop/api.git";
        sb.git(&at, &["remote", "add", "origin", url]);
        for (label, base_url) in [
            ("Upper", "https://GIT.EXAMPLE"),
            ("Other", "https://mygit.example"),
        ] {
            let account = AccountInput {
                id: None,
                provider: Provider::GitlabSelfHosted,
                label: label.into(),
                base_url: base_url.into(),
                username: "dev".into(),
                token: Some("t".into()),
            };
            api::save_account(&sb.state, account).unwrap();
        }
    });
    me.goes_to("Repositories");
    me.menu_of("api");
    me.press("Settings…");
    me.has_set("Git over https, git.example", "Automatic");
    me.press_by("Git over https, git.example", "Account");
    me.sees("Upper");
    me.sees_no("Other");
    me.press("Upper");
    me.has_set("Git over https, git.example", "Upper");
});

#[test]
fn a_search_reaches_every_setting_with_the_keys() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    me.taps_shift_twice();
    me.types("agent");
    me.sees("Installed agents");
    me.press_line("Repositories");
    me.sees("Agents may work here");
    me.key("/");
    me.types("git");
    me.comes_to("Updates", |look| look.buttons("Updates") == 1);
    me.key("escape");
    me.types("worktree");
    me.sees("Adopt worktrees");
    me.key("down");
    me.key("enter");
    me.sees("New worktree");
    me.sees_no("Workspaces");
}

#[test]
fn closed_settings_stop_reloading_accounts_until_reopened() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        let (forge, _) = common::make_forge(sb, &sb.path("repos"));
        of = Some(forge);
    });
    let forge = of.unwrap();
    let user_hits = || {
        forge
            .requests()
            .into_iter()
            .filter(|r| r.path.ends_with("/user"))
            .count()
    };

    me.opens_settings("Connections", "Accounts");
    me.sees("Signed in as tester");
    me.stands_still();
    me.key("escape");
    me.sees_no("Add account");
    me.stands_still();

    let before = user_hits();
    let extra = AccountInput {
        id: None,
        provider: Provider::GitlabSelfHosted,
        label: "Second GitLab".into(),
        base_url: forge.gitlab(),
        username: "tester".into(),
        token: Some("second-token".into()),
    };
    api::save_account(&me.sb.state, extra).unwrap();
    me.comes_back();
    me.stands_still();
    assert_eq!(
        user_hits(),
        before,
        "closed Settings reloaded and verified accounts in the background"
    );

    me.opens_settings("Connections", "Accounts");
    me.sees("Second GitLab");
    me.comes_to("reopened Accounts did not verify the new account", |_| {
        user_hits() > before
    });
}

#[test]
fn a_context_menu_in_settings_blocks_page_navigation() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    me.key("secondary-,");
    me.sees("System follows the computer");
    let filter = me.place_of("Search settings");
    me.clicks(filter, true);
    me.sees("Select all");
    me.key("j");
    let look = me.stands_still();
    assert!(
        look.says("System follows the computer"),
        "j switched settings pages behind the open menu{}",
        look.describe()
    );
    assert!(
        look.says("Select all"),
        "j closed the menu{}",
        look.describe()
    );
    me.key("escape");
    me.sees_no("Select all");
    me.key("backspace");
    me.key("j");
    me.sees("While Detached is in the background");
}

#[test]
fn remote_repository_and_workspace_settings_lock_when_offline() {
    let me = &mut Person::at(Place::OtherMachine, |sb| {
        common::pushed(sb, "api");
        common::pushed(sb, "web");
    });
    me.sizes(1200., 2000.);
    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Settings");
    me.sees("Take it off the list");
    me.loses_the_line();
    me.waits(15);
    me.sees("It is not connected, so nothing changes here until it is back");
    me.cannot("Read only");
    me.cannot_as("Remove", "not connected");
    me.opens_settings("Repositories", "Repositories");
    me.sees("It is not connected, so nothing changes here until it is back");
    me.cannot("Fetch in the background");
    me.cannot("Agents may work here");
    me.cannot_as("Set up", "not connected");
    me.cannot_as("Add an exception…", "not connected");
    me.goes_to("Workspaces");
    me.cannot_as("New workspace", "not connected");
    me.cannot_as("Add a folder", "not connected");
    me.cannot_as("Adopt worktrees…", "not connected");
    me.cannot_as("Rename", "not connected");
    me.cannot_as("Add", "not connected");
    me.has_the_line_again();
    me.sees_no("It is not connected, so nothing changes here until it is back");
}

#[test]
fn environments_page_waits_for_settings_and_blocks_new_on_invalid_block() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    let next = me.closes();
    let mut held = None;
    me.opens_and(next, |cx| held = Some(crate::hand::no_free_thread(cx)));
    me.opens_settings("Connections", "Environments");
    me.sees("Reading…");
    let look = me.stands_still();
    assert_eq!(look.buttons("New"), 0, "{}", look.describe());
    assert_eq!(
        look.times("An environment is a set of variables"),
        0,
        "{}",
        look.describe()
    );
    drop(held);
    me.sees("An environment is a set of variables");
    assert_eq!(me.stands_still().buttons("New"), 1);

    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        let file = sb.state.config_dir.join("settings.json");
        let text = std::fs::read_to_string(&file).unwrap_or_else(|_| "{}".into());
        let mut raw: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&text).unwrap();
        raw.insert("envProfiles".into(), serde_json::json!("broken"));
        std::fs::write(&file, serde_json::Value::Object(raw).to_string()).unwrap();
    });
    let core = me.cx.update(|_, cx| kernel::core(cx).clone());
    assert!(
        secrets::save(&core, "dev", &[("TOKEN".into(), "secret".into())]).is_err(),
        "saving over an unreadable envProfiles block must fail"
    );
    me.opens_settings("Connections", "Environments");
    me.sees("Could not read \"envProfiles\" in settings.json");
    let look = me.stands_still();
    assert_eq!(look.buttons("New"), 0, "{}", look.describe());
    assert_eq!(
        look.times("An environment is a set of variables"),
        0,
        "{}",
        look.describe()
    );

    let file = me.sb.state.config_dir.join("settings.json");
    let text = std::fs::read_to_string(&file).unwrap();
    let mut raw: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&text).unwrap();
    raw.insert(
        "envProfiles".into(),
        serde_json::json!({ "prod": ["TOKEN"] }),
    );
    std::fs::write(&file, serde_json::Value::Object(raw).to_string()).unwrap();
    me.press("Try again");
    me.sees("prod");
    me.sees("TOKEN");
}

#[test]
fn escape_in_settings_sheets_leaves_settings_open() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));

    me.opens_settings("Connections", "Accounts");
    me.press("Add account");
    me.sees("New account");
    me.walks_to("tab", "Cancel");
    me.key("escape");
    me.sees_no("New account");
    me.sees("Add account");

    me.press_tab("Plugins");
    me.goes_to("Catalog");
    me.press("From Git");
    me.sees("Plugin from Git");
    me.key("escape");
    me.sees_no("Plugin from Git");
    me.sees("Not in the catalog");

    me.press_tab("General");
    me.goes_to("Updates");
    me.press("Open the log");
    me.sees("Nothing has gone wrong.");
    me.key("escape");
    me.sees_no("Nothing has gone wrong.");
    me.sees("Open the log");

    me.key("escape");
    me.sees_no("Open the log");
}

#[test]
fn repository_check_waits_for_its_definitions_and_retries_errors() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        common::pushed(sb, "web");
        let bad = sb.path("repos/api/.detached");
        std::fs::create_dir_all(&bad).unwrap();
        std::fs::write(bad.join("processes"), "not a folder").unwrap();
    });
    me.sizes(1200., 2000.);
    me.opens_settings("Repositories", "Repositories");
    me.press("Set up");
    me.types("make check");
    me.key("enter");
    me.has_set("Check", "make check");

    let held = me.has_no_free_thread();
    me.press("Add an exception…");
    me.press("web");
    me.sees("Reading…");
    assert_eq!(me.stands_still().buttons("Change"), 1);
    drop(held);
    me.comes_to("web check became editable after reading", |look| {
        look.buttons("Change") == 2
    });

    me.press("Add an exception…");
    me.press("api");
    me.sees("Try again");
    assert_eq!(me.stands_still().buttons("Change"), 2);

    let procs = me.sb.path("repos/api/.detached/processes");
    std::fs::remove_file(&procs).unwrap();
    std::fs::create_dir_all(&procs).unwrap();
    std::fs::write(procs.join("check.toml"), "command = \"cargo test\"\n").unwrap();
    me.press("Try again");
    me.sees("Accept it on the Sharing page first.");
    me.sees_no("Try again");
    assert_eq!(me.stands_still().buttons("Change"), 2);
}
