//! The agent of a chat: it dies, waits for its limit, is renewed, turned off and logged in.

use std::path::Path;

use detached_core::adapters::testutil::{Fixture, Member};
use detached_core::adapters::{self, ANTIGRAVITY, BLOCK, CODEX, Config, CouncilStart};
use detached_core::backend::Limit;
use kernel::agents::Agents;
use serde_json::{Value, json};

use crate::common;
use crate::hand::{Person, Place, everywhere};
use crate::work::{begins_over, begins_to};

const WORDS: &str = "Retry payments\nfake: say Payments wait";

everywhere!(a_dead_agent_says_why_and_its_chat_goes_on, |place| {
    let words = "Retry payments\nfake: say Payments wait; die";
    let me = &mut begins_to(place, words, "{}");
    me.sees("The agent stopped unexpectedly: fake_claude: died mid-turn");
    me.sees("The agent exited and starts again by itself.");
    me.sees("Starting Claude");
    me.sees_no("Restart");
    me.sees_no("The app closed");
    me.sees("Went on from where it stopped");
    me.says("Look\nfake: session; say Same one");
    me.sees("resumed ");
    me.hears("Same one");
});

#[test]
fn a_dead_agent_is_started_or_asked_again_by_hand() {
    let me = &mut begins_over(Place::Here, WORDS, "{}", |sb, _| common::step_by_step(sb));
    me.sees("Payments wait");
    me.says("Look\nfake: first death die; say Looked");
    me.press("Restart");
    me.sees_no("Restart");
    me.press("Try again");
    me.hears("Looked");
    is_renewed(me, "2.1.401");
    me.sees("Claude 2.1.401 is ready");
    me.press("Restart");
    me.sees("Restarted on Claude 2.1.401");
    me.sees_no("is ready");
}

/// Claude is installed anew as `version`, and the page of agents has seen it.
fn is_renewed(me: &mut Person, version: &str) {
    std::fs::write(me.sb.path("claude/fake-version"), version).unwrap();
    me.key("secondary-,");
    me.press("Agents");
    me.sees(version);
    me.press("Back");
}

#[test]
fn words_wait_in_the_box_while_there_is_no_agent() {
    const CLI: &str = if cfg!(windows) {
        "claude-cli.exe"
    } else {
        "claude-cli"
    };
    let me = &mut begins_over(Place::Here, WORDS, "{}", |sb, _| {
        let there = sb.path(CLI);
        std::fs::copy(detached_core::testutil::claude::fake(), &there).unwrap();
        common::claude(sb, &there);
    });
    me.hears("Payments wait");
    std::fs::rename(me.sb.path(CLI), me.sb.path("away")).unwrap();
    me.restarts();
    me.goes_to("Retry payments");
    me.says("Look\nfake: say Looked");
    me.sees("Claude is not installed");
    me.finds_written("fake: say Looked");
    std::fs::rename(me.sb.path("away"), me.sb.path(CLI)).unwrap();
    me.key("enter");
    me.hears("Looked");
}

everywhere!(an_agent_is_restarted_while_it_works, |place| {
    let me = &mut begins_to(place, "Retry payments\nfake: say Payments wait; hang", "{}");
    me.sees("Payments wait");
    std::fs::write(me.sb.path("claude/fake-version"), "2.1.401").unwrap();
    me.press_by("Search or run a command", "More");
    me.cannot("Continue in a terminal");
    me.press("Restart the agent");
    me.sees("Restarted on Claude 2.1.401");
    me.says("Look\nfake: say Same one");
    me.hears("Same one");
    is_renewed(me, "2.1.402");
    me.sees("Restarted on Claude 2.1.402");
});

everywhere!(a_chat_waits_until_its_limit_is_back, |place| {
    let words = "Retry payments\nfake: say Payments wait; first out limited-until 4070908800; say Back again";
    let me = &mut begins_over(place, words, "{}", |sb, _| common::codex(sb));
    me.sees("Claude's limit is out until ");
    me.restarts();
    me.goes_to("Retry payments");
    me.sees("The work goes on by itself then.");
    me.press("Try now");
    me.sees_no("limit is out");
    me.sees("Went on from where it stopped");
    me.says("Look\nfake: limited-until 4070908800");
    me.press("Go on with Codex");
    me.sees("Went on with Codex");
    me.sees_no("limit is out");
});

#[test]
fn an_agent_whose_own_limit_is_out_does_not_go_on_with_a_chat() {
    let words = "Retry payments\nfake: limited-until 4070908800";
    let me = &mut begins_over(Place::Here, words, "{}", |sb, _| {
        common::codex(sb);
        let week = Limit {
            name: "Week".into(),
            used: 100.,
            resets: None,
            read_at: detached_core::os::now_ms(),
            of: vec![],
            disabled: false,
        };
        detached_core::limits::record(&sb.state, CODEX.id, None, &[week]).unwrap();
    });
    me.sees("Claude's limit is out until ");
    me.sees_no("Go on with Codex");
}

everywhere!(what_an_agent_left_running_is_seen_and_stopped, |place| {
    let words =
        "Retry payments\nfake: background npm run dev; background npm test; say Payments wait";
    let me = &mut begins_to(place, words, "{}");
    me.sees("Payments wait");
    me.sees("npm test");
    me.press_by("npm test", "Stop");
    me.sees_no("npm test");
    me.sees("npm run dev");
    me.says("Look\nfake: say Looking; hang");
    me.hears("Looking");
    me.press_by("On its own", "Stop");
    me.sees_no("npm run dev");
});

#[test]
fn a_chat_goes_on_in_a_terminal_and_comes_back() {
    let me = &mut begins_to(Place::Here, WORDS, "{}");
    me.sees("Payments wait");
    me.press_by("Search or run a command", "More");
    me.press("Continue in a terminal");
    me.sees("In a terminal");
    me.sees("Close fake_claude");
    says_in_the_terminal(me, "Refunds wait");
    me.press("Close fake_claude");
    me.press_by("Cancel", "Close");
    me.hears("Refunds wait");
    assert_eq!(me.stands_still().times("Payments wait"), 1);
    me.says("Look\nfake: session; say Same one");
    me.sees("resumed ");
    me.hears("Same one");
    me.says("Look\nfake: out-of-usage");
    me.sees("Claude Agent is out of extra usage");
    me.press("Continue in a terminal");
    me.sees("In a terminal");
}

#[test]
fn a_chat_whose_words_cannot_be_read_stays_out_of_the_terminal() {
    let me = &mut begins_to(Place::Here, WORDS, "{}");
    me.sees("Payments wait");
    let kept = me.sb.path("claude/projects");
    std::fs::rename(&kept, kept.with_extension("away")).unwrap();
    me.press_by("Search or run a command", "More");
    me.press("Continue in a terminal");
    me.sees("The transcript is unavailable");
    me.sees_no("In a terminal");
    std::fs::rename(kept.with_extension("away"), &kept).unwrap();
    me.press_by("Search or run a command", "More");
    me.press("Continue in a terminal");
    me.sees("In a terminal");
}

/// Adds a turn to what the agent keeps of its only conversation.
fn says_in_the_terminal(me: &Person, words: &str) {
    let only = |folder: &Path| {
        let first = std::fs::read_dir(folder).unwrap().next();
        first.unwrap().unwrap().path()
    };
    let kept = only(&only(&me.sb.path("claude/projects")));
    let mut lines = std::fs::read_to_string(&kept).unwrap();
    let last: Value = serde_json::from_str(lines.lines().last().unwrap()).unwrap();
    let mut before = last["uuid"].clone();
    for (role, text) in [("user", "And refunds?"), ("assistant", words)] {
        let row = json!({
            "type": role, "uuid": text, "parentUuid": before, "sessionId": last["sessionId"],
            "message": {"role": role, "content": [{"type": "text", "text": text}]}
        });
        lines += &format!("{row}\n");
        before = text.into();
    }
    std::fs::write(&kept, lines).unwrap();
}

#[test]
fn an_idle_agent_out_of_sight_sleeps_and_wakes() {
    let me = &mut begins_to(Place::Here, WORDS, "{}");
    me.sees("Payments wait");
    me.sees_no("Working 1");
    me.goes_to("Home");
    me.sees("Nothing needs you");
    me.waits(30 * 60);
    me.goes_to("Retry payments");
    me.says("Look\nfake: session; say Same one");
    me.sees("resumed ");
    me.hears("Same one");
}

#[test]
fn an_idle_agent_behind_the_settings_sleeps() {
    let me = &mut begins_to(Place::Here, WORDS, "{}");
    me.sees("Payments wait");
    me.sees_no("Working 1");
    me.opens_settings("Agents", "Installed agents");
    me.waits(30 * 60);
    me.press("Back");
    me.says("Look\nfake: session; say Same one");
    me.sees("resumed ");
    me.hears("Same one");
}

everywhere!(an_agent_without_a_login_is_logged_in, |place| {
    let me = &mut begins_over(place, WORDS, "{}", |sb, _| {
        std::fs::write(sb.path("claude/fake-logged-out"), "").unwrap();
    });
    me.sees("Claude is not logged in");
    me.press("Log in");
    me.sees("Installed agents");
    std::fs::remove_file(me.sb.path("claude/fake-logged-out")).unwrap();
    me.waits(5);
    me.sees("2.1.400 · Logged in");
    me.press("Back");
    me.hears("Payments wait");
});

everywhere!(an_agent_is_turned_off_and_on, |place| {
    let me = &mut begins_over(place, WORDS, "{}", |sb, _| {
        common::codex(sb);
        // One that this computer may have.
        let change = |c: &mut Config| {
            c.cli.insert(ANTIGRAVITY.id.into(), "/nowhere/agy".into());
        };
        sb.state.change_block(BLOCK, change).unwrap();
    });
    let agents = |me: &mut Person| {
        me.press("Default model");
        me.press("Agent");
    };
    me.hears("Payments wait");
    me.key("secondary-,");
    me.press("Agents");
    me.press("Use Claude Agent");
    me.sees("Installed, turned off");
    me.press("Back");
    me.says("Look\nfake: say Still here");
    me.hears("Still here");
    me.sees_no("Working 1");
    me.restarts();
    me.goes_to("Retry payments");
    agents(me);
    me.press("Turn on Claude Agent");
    agents(me);
    me.press("Codex");
    me.sees("Codex goes on from your next message");
    me.says("Look\nacp: say");
    me.sees("Went on with Codex");
});

#[cfg(unix)]
#[test]
fn an_open_menu_offers_an_agent_once_it_is_found() {
    use std::os::unix::fs::PermissionsExt;
    let me = &mut begins_over(Place::Here, WORDS, "{}", |sb, _| {
        common::codex(sb);
        // Codex says what it is only once `held` is gone.
        let slow = sb.path("slow-codex");
        let held = sb.path("held").display().to_string();
        let script = format!("#!/bin/sh\nwhile [ -e '{held}' ]; do sleep 0.05; done\n");
        std::fs::write(&slow, script).unwrap();
        std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o755)).unwrap();
        let slow = slow.display().to_string();
        let change = |c: &mut Config| _ = c.cli.insert(CODEX.id.into(), slow);
        sb.state.change_block(BLOCK, change).unwrap();
    });
    me.hears("Payments wait");
    let next = me.closes();
    let off = |c: &mut Config| c.claude = false;
    me.sb.state.change_block(BLOCK, off).unwrap();
    std::fs::write(me.sb.path("held"), "").unwrap();
    me.opens(next);
    me.goes_to("Retry payments");
    me.press("Default model");
    me.press("Agent");
    me.sees("checking");
    std::fs::remove_file(me.sb.path("held")).unwrap();
    me.press("Turn on Claude Agent");
}

#[test]
fn a_path_set_elsewhere_stays_when_one_leaves_its_field() {
    let set = |core: &detached_core::state::AppState, path: &str| {
        let change = |c: &mut Config| _ = c.cli.insert(CODEX.id.into(), path.into());
        core.change_block(BLOCK, change).unwrap();
    };
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        set(&sb.state, "/nowhere/codex");
    });
    me.opens_settings("Agents", "Agents");
    me.press("Use Codex");
    me.sees("Nothing at /nowhere/codex");
    me.press_by("Use Codex", "Details");
    me.press_field("Path to the program");
    me.another_saves(|core| set(core, "/elsewhere/codex"));
    me.key("tab");
    me.finds_written("/elsewhere/codex");
    me.sees("Nothing at /elsewhere/codex");
}

#[test]
fn the_adapter_of_an_agent_is_put_in_renewed_and_put_back() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        let change = |c: &mut Config| {
            c.cli.insert(CODEX.id.into(), "/nowhere/codex".into());
            (c.codex, c.codex_acp) = (true, true);
        };
        sb.state.change_block(BLOCK, change).unwrap();
    });
    let shop = Fixture::new();
    let (url, key) = (shop.url(), shop.key.clone());
    me.cx
        .update(|_, cx| Agents::global(cx).update(cx, |a, _| (a.url, a.key) = (url, key)));
    let codex = CODEX.adapter().unwrap();
    shop.publish(1, &[shop.entry(codex, "0.1.0")]);
    me.key("secondary-,");
    me.press("Agents");
    me.sees("Nothing at /nowhere/codex");
    me.press("Check for updates");
    me.press_by("Use Codex", "Details");
    me.press("Install");
    me.sees("Version 0.1.0");
    let mut fresh = shop.entry(codex, "0.2.0");
    fresh.published = adapters::today();
    shop.publish(2, &[shop.entry(codex, "0.1.0"), fresh]);
    me.press("Check for updates");
    me.press("Update");
    me.sees("Version 0.2.0");
    me.press("Back to 0.1.0");
    me.sees("Version 0.1.0");
}

#[test]
fn a_chat_whose_adapter_is_missing_offers_install_instead_of_restart() {
    let me = &mut begins_over(Place::Here, WORDS, "{}", |sb, _| common::codex(sb));
    me.hears("Payments wait");
    me.press("Default model");
    me.press("Agent");
    me.press("Codex");
    me.says("Start\nacp: say Ready");
    me.hears("Ready");

    let mut next = me.closes();
    let adapters = me.sb.state.data_dir.join("adapters");
    // Windows holds a program's file until the program has ended.
    kernel::wait_until(&mut next, |_| std::fs::remove_dir_all(&adapters).is_ok());
    me.opens(next);
    let shop = Fixture::new();
    let (url, key) = (shop.url(), shop.key.clone());
    me.cx
        .update(|_, cx| Agents::global(cx).update(cx, |a, _| (a.url, a.key) = (url, key)));
    let codex = CODEX.adapter().unwrap();
    let fake = detached_core::testutil::bin("detached-fakes", "fake_acp");
    let exe = format!("{codex}{}", std::env::consts::EXE_SUFFIX);
    let bin = Member::file(&exe, &std::fs::read(&fake).unwrap());
    shop.publish(1, &[shop.entry_with(codex, "0.1.0", &[bin])]);

    me.goes_to("Retry payments");
    me.sees("Codex has no adapter installed");
    me.sees("Install");
    me.sees_no("Restart");
    me.sees_no("the Agents page");
    me.says("Again\nacp: say Back");
    me.press("Install");
    me.sees("Installed agents");
    me.press("Check for updates");
    me.press_by("Use Codex", "Install");
    me.sees("Version 0.1.0");
    me.press("Back");
    me.sees_no("Install");
    me.hears("Back");
}

everywhere!(
    login_state_refreshes_after_a_login_error_window_focus_and_settings,
    |place| {
        let me = &mut begins_to(place, WORDS, "{}");
        me.hears("Payments wait");
        let out = me.sb.path("claude/fake-logged-out");
        std::fs::write(&out, "").unwrap();
        me.says("Check\nfake: api-error 401 Not logged in · Please run /login");
        me.sees("Claude is not logged in");
        me.sees("Log in");

        std::fs::remove_file(&out).unwrap();
        me.comes_back();
        me.sees_no("Claude is not logged in");

        me.opens_settings("Agents", "Installed agents");
        me.sees("2.1.400 · Logged in");
        me.press("Back");
        std::fs::write(&out, "").unwrap();
        me.opens_settings("Agents", "Installed agents");
        me.sees("2.1.400 · Not logged in");
    }
);

everywhere!(
    an_agents_install_and_login_tips_match_its_machine,
    |place| {
        let me = &mut Person::at(place, |sb| {
            common::pushed(sb, "api");
            std::fs::write(sb.path("claude/fake-logged-out"), "").unwrap();
            sb.state.env.write().unwrap().path.clear();
            sb.state
                .change_block(BLOCK, |c: &mut Config| {
                    c.cli.remove(CODEX.id);
                    c.codex = true;
                })
                .unwrap();
        });
        me.opens_settings("Agents", "Installed agents");
        me.sees("Not logged in");
        me.sees("Not installed");
        let look = me.stands_still();
        for label in ["Log in", "Install"] {
            let tip = look
                .called(label)
                .first()
                .and_then(|e| e.description())
                .unwrap_or_default();
            if place == Place::OtherMachine {
                assert_eq!(tip, "Runs on Home", "{label}{}", look.describe());
            } else {
                assert!(
                    tip.starts_with("Runs ") && !tip.starts_with("Runs on "),
                    "{label}: {tip:?}{}",
                    look.describe()
                );
            }
        }
    }
);

#[test]
fn agent_details_show_scanning_and_custom_path_instead_of_not_on_path() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        sb.state
            .change_block(BLOCK, |c: &mut Config| {
                c.cli.insert(CODEX.id.into(), "/nowhere/codex".into());
                c.codex = true;
            })
            .unwrap();
    });
    let next = me.closes();
    let mut held = None;
    me.opens_and(next, |cx| held = Some(crate::hand::no_free_thread(cx)));
    me.key("secondary-,");
    me.press_tab("Agents");
    me.press_by("Use Claude", "Details");
    me.comes_to("Details did not say Looking for it…", |look| {
        look.times("Looking for it…") >= 2
    });
    assert_eq!(me.stands_still().times("is not on the path"), 0);

    drop(held);
    me.press_by("Use Codex", "Details");
    me.comes_to("Details did not say Nothing at /nowhere/codex", |look| {
        look.times("Nothing at /nowhere/codex") >= 2
    });
    assert_eq!(me.stands_still().times("codex is not on the path"), 0);
}

everywhere!(
    restart_all_hides_while_a_turn_finishes_and_tells_the_count,
    |place| {
        let words = "Retry payments\nfake: say Payments wait; wait done";
        let me = &mut begins_over(place, words, "{}", |sb, _| common::step_by_step(sb));
        me.sees("Payments wait");
        std::fs::write(me.sb.path("claude/fake-version"), "2.1.401").unwrap();
        me.opens_settings("Agents", "Installed agents");
        me.sees("2.1.401");
        me.sees("Restart all");
        me.sees_no("restarts after its turn");
        me.press("Restart all");
        me.sees("1 mission restarts after its turn");
        me.sees_no("Restart all");
        std::fs::write(me.sb.path("claude/done"), "").unwrap();
        me.sees_no("restarts after its turn");
        me.sees_no("Restart all");
        me.press("Back");
        me.sees("Restarted on Claude 2.1.401");
    }
);

everywhere!(
    a_chat_awaiting_a_worker_does_not_offer_another_agent,
    |place| {
        let me = &mut begins_over(place, WORDS, "{}", |sb, api| {
            common::codex(sb);
            common::mark_trusted(sb, api);
            sb.state
                .change_block(BLOCK, |c: &mut Config| c.council = CouncilStart::Free)
                .unwrap();
        });
        me.hears("Payments wait");
        let act = json!({
            "action": "work",
            "args": {"brief": "fake: say Working; wait worker-gate; say Done"}
        })
        .to_string()
        .replace(';', "\\u003b");
        me.says(&format!("Split\nfake: act {act}; limited-until 4070908800"));
        me.sees("Claude's limit is out until ");
        me.sees_no("Go on with Codex");
        me.press("Default model");
        me.cannot_as("Agent", "Can be changed once it is done");
        me.key("escape");

        std::fs::write(me.sb.path("claude/worker-gate"), "").unwrap();
        me.sees("Go on with Codex");
        me.press("Go on with Codex");
        me.sees("Went on with Codex");
    }
);

#[test]
fn a_failed_adapter_download_keeps_version_and_login_and_clears_on_check_again() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        common::codex(sb);
        let codex_cli = detached_core::testutil::codex::fake().display().to_string();
        sb.state
            .change_block(BLOCK, |c: &mut Config| {
                c.cli.insert(CODEX.id.into(), codex_cli);
            })
            .unwrap();
    });
    let shop = Fixture::new();
    let (url, key) = (shop.url(), shop.key.clone());
    me.cx
        .update(|_, cx| Agents::global(cx).update(cx, |a, _| (a.url, a.key) = (url, key)));
    let codex = CODEX.adapter().unwrap();
    let mut fresh = shop.entry(codex, "2.7.0");
    fresh.published = adapters::today();
    shop.publish(1, &[fresh]);
    shop.server
        .put(&format!("/{codex}-2.7.0.tar.gz"), b"bad".to_vec());

    me.opens_settings("Agents", "Installed agents");
    me.sees("0.166.0 · Logged in");
    me.press("Check for updates");
    me.press("Update");
    me.sees("wrong size");
    me.sees("0.166.0 · Logged in");

    me.press_by("Use Codex", "Details");
    me.press("Check again");
    me.sees_no("wrong size");
    me.sees("0.166.0 · Logged in");
}

#[test]
fn closing_settings_stops_agent_login_console_and_late_launch_does_not_steal_focus() {
    let me = &mut begins_to(Place::OtherMachine, WORDS, "{}");
    me.hears("Payments wait");
    std::fs::write(me.sb.path("claude/fake-logged-out"), "").unwrap();
    let host_ptys = |me: &mut Person, count: usize, why: &str| {
        me.over_there(|host| {
            let cx = host.cx.clone();
            host.comes_to(why, |_| {
                cx.read(|cx| {
                    let scope = kernel::workspace::Workspace::get(cx).scope().id();
                    kernel::pty::shells(scope, cx).unwrap_or_default().len() == count
                })
            });
        });
    };

    me.opens_settings("Agents", "Installed agents");
    me.sees("Not logged in");
    me.press("Log in");
    me.sees("Close");
    host_ptys(me, 1, "host login console PTY did not open");
    me.press("Back");
    host_ptys(
        me,
        0,
        "host login console PTY stayed open after closing Settings",
    );

    let rings = std::rc::Rc::new(std::cell::Cell::new(0usize));
    let seen = rings.clone();
    me.over_there(|host| {
        host.stands_still();
        host.cx.update(|_, cx| {
            cx.observe_global::<kernel::pty::Shells>(move |_| seen.set(seen.get() + 1))
                .detach();
        });
    });

    me.opens_settings("Agents", "Installed agents");
    me.sees("Not logged in");
    me.stands_still();
    let held = me.work_waits();
    me.press("Log in");
    me.press("Back");
    me.press_field("Message");
    me.types("still ");
    drop(held);
    me.comes_to("late remote login did not run on host", |_| rings.get() > 0);
    host_ptys(me, 0, "late remote login PTY leaked after closing Settings");
    me.stands_still();
    me.types("in chat");
    me.finds_written("still in chat");
}

#[test]
fn an_unreadable_shim_says_the_agent_is_installed_and_asks_for_its_path() {
    use detached_core::adapters::LoginStatus;
    use kernel::agents::CliInfo;

    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        sb.state.env.write().unwrap().path.clear();
        sb.state
            .change_block(BLOCK, |c: &mut Config| {
                c.cli.remove(CODEX.id);
                c.codex = true;
            })
            .unwrap();
    });
    me.opens_settings("Agents", "Installed agents");
    me.sees("Not installed");
    me.cx.update(|_, cx| {
        let agents = Agents::global(cx);
        // A scan that ends later would take the row away.
        cx.observe(&agents, |agents, cx| {
            agents.update(cx, |a, _| {
                let mut rows = a.rows.iter_mut();
                let codex = rows.find(|r| r.provider.id == CODEX.id).unwrap();
                codex.cli = Some(CliInfo {
                    path: "/npm/codex.cmd".into(),
                    version: None,
                    login: LoginStatus::Unknown,
                    unreadable_shim: true,
                });
            });
        })
        .detach();
        agents.update(cx, |_, cx| cx.notify());
    });
    me.sees("Installed, enter its path");
    let look = me.stands_still();
    assert_eq!(look.buttons("Install"), 0);
    assert_eq!(look.buttons("Log in"), 0);
    me.press_by("Use Codex", "Details");
    me.sees("codex.cmd");
    me.sees("enter the program path");
}
