//! What a paired machine tells and keeps over its links: every workspace of it, not only the open one.

use std::time::Duration;

use crate::archive;
use crate::common::*;
use detached_app::terminal::Terminals;
use detached_app::{chat, remote, settings};
use detached_core::api;
use detached_core::asks::{self, Allowed, Row, Rule, Rules};
use detached_core::chat_settings::{Preset, SecondOpinion, Works};
use detached_core::sessions::ledger::Record;
use detached_core::usage::{BLOCK, ModelPrice, Pricing};
use detached_remote::{EndpointAddr, SecretKey};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{Modifiers, Role, TestAppContext, VisualTestContext, px, size};
use kernel::calls::{HostedPty, ScopeId, WorkspaceEdit, WriteOutcome};
use kernel::doc::Doc;
use kernel::pty::Ptys;
use kernel::remote::Remote;
use kernel::remote::devices::Command;
use kernel::settings::Settings;
use kernel::waiting::{Kind, Waiting};
use kernel::workspace::Workspace;

const ASK: &str = r#"ask Bash {"command":"echo hi"}"#;

/// What waits in `scope`, as the client knows it.
fn waits(cx: &mut VisualTestContext, scope: &ScopeId) -> usize {
    cx.update(|_, cx| {
        let entries = Waiting::get(cx).entries();
        entries.filter(|e| e.scope.as_ref() == Some(scope)).count()
    })
}

fn told(cx: &VisualTestContext) -> Vec<(String, String)> {
    let all = cx.shown_system_notifications().into_iter();
    all.map(|n| (n.title.to_string(), n.body.to_string()))
        .collect()
}

#[gpui_kit::test]
fn every_workspace_of_a_machine_stays_linked_and_tells_what_waits(cx: &mut TestAppContext) {
    let (mut second, mut third) = (String::new(), String::new());
    let mut host = cx.new_app();
    let mut home = open_app_with(&mut host, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
        step_by_step(sb);
        second = api::save_workspace(&sb.state, "Second".into(), None).unwrap();
        third = api::save_workspace(&sb.state, "Third".into(), None).unwrap();
        let web = sb.clone_pair("web").display().to_string();
        api::add_folder_in(&sb.state, Some(second.clone()), web).unwrap();
    });
    let first = home.workspace(|w, cx| w.view(cx).local_id().workspace.clone());
    let mut client = open_app_with(cx, |sb| drop(repo(sb, "office")));
    start_alerts(&mut client, false);
    let line = Line::to(&mut host);
    let first = line.pair(&mut client, &first);
    let of = |workspace: &str| ScopeId {
        workspace: workspace.into(),
        ..first.clone()
    };
    let (second, third) = (of(&second), of(&third));
    wait_until(&mut client, |cx| {
        linked(cx, &first) && linked(cx, &second) && linked(cx, &third)
    });
    assert!(client.update(|_, cx| Workspace::get(cx).scope().id().is_local()));

    client.deactivate_window();
    home.workspace(|w, cx| w.switch(second.workspace.clone(), cx));
    wait_until(&mut home, |cx| {
        cx.workspace(|w, cx| {
            w.view(cx).id() == Some(&second.workspace) && w.view(cx).repos().len() == 1
        })
    });
    let web = home.workspace(|w, cx| w.view(cx).repos()[0].path.clone());
    home.update(|_, cx| chat::ask(web, ASK.into(), cx));
    wait_until(&mut client, |cx| {
        waits(cx, &second) == 1
            && told(cx)
                .iter()
                .any(|(title, body)| title.starts_with("Home — ") && body == "Permission requested")
    });

    client.update(|_, cx| {
        let remote = Remote::get(&second, cx).unwrap();
        remote::switch_to_host(remote, cx);
    });
    settle(&client);
    assert!(
        linked(&mut client, &first) && linked(&mut client, &third),
        "opening one workspace cut another"
    );
    client.update(|_, cx| {
        let remote = Remote::get(&first, cx).unwrap();
        remote::switch_to_host(remote, cx);
    });
    settle(&client);
    assert_eq!(waits(&mut client, &second), 1);

    let gone = WorkspaceEdit::Remove(third.workspace.clone());
    let removed = home.update(|_, cx| Workspace::get(cx).scope().edit_workspace(cx, gone));
    home.foreground_executor().block_test(removed).unwrap();
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| Remote::get(&third, cx).is_none())
    });
    assert!(linked(&mut client, &second));
}

#[gpui_kit::test]
fn a_mission_of_a_machine_says_when_it_is_done_or_has_failed(cx: &mut TestAppContext) {
    let mut host = cx.new_app();
    let mut home = open_app_with(&mut host, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    let api = home.workspace(|w, cx| w.view(cx).repos()[0].path.clone());
    let workspace = home.workspace(|w, cx| w.view(cx).local_id().workspace.clone());
    let mut client = open_app_with(cx, |sb| drop(repo(sb, "office")));
    start_alerts(&mut client, false);
    let line = Line::to(&mut host);
    home.update(|_, cx| chat::ask(api.clone(), "Before the link".into(), cx));
    let Some(Doc::Chat { n, .. }) = home.workspace(|w, cx| w.view(cx).shown().cloned()) else {
        panic!("expected the chat of the machine");
    };
    let chat = home.update(|_, cx| chat::find(&api, n, cx).unwrap());
    let state = |app: &mut VisualTestContext, want: chat::State| {
        let chat = chat.clone();
        wait_until(app, |cx| cx.update(|_, cx| chat.read(cx).state(cx) == want));
    };
    state(&mut home, chat::State::Done);
    let scope = line.pair(&mut client, &workspace);
    client.deactivate_window();
    settle(&client);
    assert_eq!(told(&client), [], "what ended before is no news");

    let send = |app: &mut VisualTestContext, words: &str| {
        app.update(|_, cx| chat.update(cx, |c, cx| assert!(c.send(words, cx))));
    };
    let works = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let mut chats = kernel::chat::all(&scope, cx);
            chats.any(|c| c.read(cx).state(cx) == chat::State::Working)
        })
    };
    send(&mut home, "wait go");
    wait_until(&mut client, works);
    std::fs::write(home.sb.path("claude/go"), "").unwrap();
    let done = || {
        (
            "Home — Before the link".to_owned(),
            "Claude Agent is done".into(),
        )
    };
    wait_until(&mut client, |cx| told(cx) == [done()]);

    line.cut();
    wait_until(&mut client, |cx| !linked(cx, &scope));
    line.mend(&mut client);
    wait_until(&mut client, |cx| linked(cx, &scope));
    settle(&client);
    assert_eq!(told(&client), [done()], "a link that is back repeats it");

    send(&mut home, "wait stop;fail out of credit");
    wait_until(&mut client, works);
    std::fs::write(home.sb.path("claude/stop"), "").unwrap();
    let failed = (
        "Home — Before the link".to_owned(),
        "Claude Agent failed".into(),
    );
    wait_until(&mut client, |cx| told(cx).last() == Some(&failed));
}

#[gpui_kit::test]
fn a_machine_that_is_away_is_named_in_what_it_could_not_do(cx: &mut TestAppContext) {
    let mut host = cx.new_app();
    let mut home = open_app_with(&mut host, |sb| drop(repo(sb, "api")));
    let workspace = home.workspace(|w, cx| w.view(cx).local_id().workspace.clone());
    let mut client = open_app_with(cx, |sb| drop(repo(sb, "office")));
    let line = Line::to(&mut host);
    let scope = line.pair(&mut client, &workspace);
    line.cut();
    wait_until(&mut client, |cx| !linked(cx, &scope));
    for name in ["Home", "Attic"] {
        let (asked, invited) = client.update(|_, cx| {
            remote::rename_host("home", name.into(), cx);
            let remote = Remote::get(&scope, cx).unwrap().read(cx);
            let invited = remote.manage(Command::Invite, cx);
            (remote.scope().work_history(cx), invited)
        });
        let run = client.foreground_executor();
        let why = run.block_test(asked).unwrap_err();
        assert_eq!(why.to_string(), format!("{name} cannot be reached now"));
        let invited = run.block_test(invited);
        assert!(matches!(invited, WriteOutcome::Refused(e) if e.to_string() == why.to_string()));
    }
}

#[gpui_kit::test]
fn restart_on_an_older_machine_says_that_it_waits_for_the_agent(cx: &mut TestAppContext) {
    let mut host = cx.new_app();
    let mut home = open_app_with(&mut host, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    start_mission(&mut home, "say Hi; wait never", &["api"]);
    let mission = home.workspace(|w, cx| w.view(cx).session_id().to_owned());
    let workspace = home.workspace(|w, cx| w.view(cx).local_id().workspace.clone());
    let mut client = open_app_with(cx, |sb| drop(repo(sb, "office")));
    let line = Line::to(&mut host);
    let scope = line.pair(&mut client, &workspace);
    client.update(|_, cx| {
        let remote = Remote::get(&scope, cx).unwrap();
        remote::switch_to_host(remote, cx);
    });
    wait_until(&mut client, |cx| {
        cx.workspace(|w, cx| w.view(cx).sessions().iter().any(|s| s.id == mission))
    });
    client.workspace(|w, cx| w.switch_session(&mission, cx));
    let says = |cx: &mut VisualTestContext, want: &str| {
        wait_until(cx, |cx| {
            label(cx, "chat.working").as_deref() == Some("Writing") && linked(cx, &scope)
        });
        cx.click("mission.more");
        let restart = cx.find("restart").unwrap();
        assert_eq!(restart.description(), Some(want));
        cx.press("escape");
    };
    says(&mut client, "stops what it does now");
    line.older.set(true);
    line.cut();
    wait_until(&mut client, |cx| !linked(cx, &scope));
    line.mend(&mut client);
    says(&mut client, "once it is done");
}

#[gpui_kit::test]
fn findings_read_from_another_machine_leave_what_waits_on_both(cx: &mut TestAppContext) {
    use detached_core::council::run::Start;
    use kernel::calls::{CouncilAction, CouncilRef};
    use serde_json::json;

    let mut host = cx.new_app();
    let mut home = open_app_with(&mut host, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "reviewed");
        sb.git(&r, &["switch", "-qc", "feat"]);
        sb.commit(&r, "a.txt", "let x = 1\n", "feat");
        crate::council::mark_trusted(sb, &r);
        let done = json!({"action": "done", "args": {"nothing_found": false}});
        let finding = json!({"action": "report_finding", "args": {"severity": "major",
            "class": "correctness", "title": "x is one", "body": "", "file": "a.txt", "line": 1,
            "quote": "let x = 1", "lenses": ["bugs"]}});
        let verdict = json!({"action": "report_verdict", "args": {"finding": "f1-1",
            "verdict": "confirmed", "quote": "let x = 1"}});
        crate::council::live_mode(
            sb,
            &format!("act {finding};act {done}"),
            &format!("act {verdict};act {done}"),
        );
    });
    let workspace = home.workspace(|w, cx| w.view(cx).local_id().workspace.clone());
    let reviewed = home.workspace(|w, cx| w.view(cx).repos()[0].path.clone());
    let mut client = open_app_with(cx, |sb| drop(repo(sb, "office")));
    let line = Line::to(&mut host);
    let scope = line.pair(&mut client, &workspace);

    let start = Start {
        repo: reviewed.clone(),
        branch: "feat".into(),
        base: "main".into(),
        mode: "review".into(),
        ..Default::default()
    };
    let there = client.update(|_, cx| Remote::get(&scope, cx).unwrap().read(cx).scope().clone());
    let preview = client.update(|_, cx| there.preview_council(cx, start.clone()));
    let preview = client.foreground_executor().block_test(preview).unwrap();
    let head = Some(preview.subject.head_sha);
    let run = client.update(|_, cx| there.start_council(cx, Start { head, ..start }));
    client.foreground_executor().block_test(run).unwrap();
    let findings = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let mut all = Waiting::get(cx).entries();
            all.any(|e| matches!(e.kind, Kind::Council { .. }))
        })
    };
    wait_until(&mut client, findings);
    assert!(findings(&mut home));

    let refused = |app: &mut VisualTestContext, repo: String| {
        let (task, run) = ("feat".into(), "1".into());
        let seen = CouncilRef { repo, task, run };
        let done = app.update(|_, cx| {
            let there = Remote::get(&scope, cx).unwrap().read(cx).scope().clone();
            there.council_action(cx, seen, CouncilAction::Seen)
        });
        let done = app.foreground_executor().block_test(done);
        done.unwrap_err().to_string()
    };
    let outside = client.sb.path("repos/office").display().to_string();
    assert!(refused(&mut client, outside).contains("outside this workspace"));
    let relink = |app: &mut VisualTestContext, older| {
        line.older.set(older);
        line.cut();
        wait_until(app, |cx| !linked(cx, &scope));
        line.mend(app);
        wait_until(app, |cx| linked(cx, &scope));
    };
    relink(&mut client, true);
    assert_eq!(refused(&mut client, reviewed.clone()), kernel::calls::OLDER);
    relink(&mut client, false);

    client.click("page.today");
    wait_until(&mut client, |cx| cx.find("today.open.0").is_some());
    client.click("today.open.0");
    wait_until(&mut home, |cx| !findings(cx));
    wait_until(&mut client, |cx| !findings(cx));
}

fn screen(cx: &mut VisualTestContext) -> Vec<String> {
    cx.update(|w, cx| {
        w.render_frame(cx);
        let rows = (0usize..).map_while(|i| w.try_find(("terminal.row", i)));
        rows.filter_map(|e| e.label().map(|l| l.trim().to_owned()))
            .collect()
    })
}

fn go_there(line: &Line, app: &mut VisualTestContext, workspace: &str) {
    app.simulate_resize(size(px(1400.), px(900.)));
    let scope = line.pair(app, workspace);
    app.update(|_, cx| {
        let remote = Remote::get(&scope, cx).unwrap();
        remote::switch_to_host(remote, cx);
    });
    settle(app);
}

/// Opens a terminal on the machine, prints `word` in it and gives its shell.
fn shell_saying(app: &mut VisualTestContext, word: &str) -> HostedPty {
    let last = |app: &mut VisualTestContext| {
        app.update(|_, cx| Terminals::global(cx).read(cx).docked.last().cloned())
    };
    let before = last(app);
    if before.is_none() {
        app.press("secondary-t");
    } else {
        app.click("terminal.new");
        app.click(("terminal.repo", 0usize));
    }
    wait_until(app, |cx| {
        last(cx) != before
            && cx.find("terminal.link").is_some()
            && cx.find("terminal.host-status").is_none()
    });
    app.input(&format!("echo {word}"));
    app.press("enter");
    wait_until(app, |cx| screen(cx).iter().any(|row| row == word));
    let shell = last(app).unwrap();
    app.update(|_, cx| shell.read(cx).host_target().unwrap().1.clone())
}

fn wait_saved(app: &mut TestApp, shell: &HostedPty) {
    let (saved, id) = (app.sb.state.config_dir.join("ui.json"), shell.id.as_u64());
    wait_until(app, |_| {
        let id = format!(r#""id": {id},"#);
        std::fs::read_to_string(&saved).is_ok_and(|s| s.contains(&id))
    });
}

#[gpui_kit::test]
fn terminals_not_opened_since_a_restart_open_and_end_each_on_its_own(cx: &mut TestAppContext) {
    let mut host = cx.new_app();
    let mut home = open_app_with(&mut host, |sb| drop(repo(sb, "api")));
    let workspace = home.workspace(|w, cx| w.view(cx).local_id().workspace.clone());
    let line = Line::to(&mut host);
    let (sb, shells) = {
        let mut first = cx.new_app();
        let mut client = open_app_with(&mut first, |sb| drop(repo(sb, "office")));
        go_there(&line, &mut client, &workspace);
        let shells = ["one", "two", "three"].map(|word| shell_saying(&mut client, word));
        wait_saved(&mut client, &shells[2]);
        (client.sb, shells)
    };

    let mut client = boot_app(cx, &sb);
    go_there(&line, &mut client, &workspace);
    act(&mut client, "panel.terminal");
    wait_until(&mut client, |cx| {
        screen(cx).iter().any(|row| row == "three")
    });
    let (open, close) = client.update(|w, _| {
        let strip = w.within("terminal.tabs");
        let tabs = strip.find_all_by_role(Role::Tab);
        let crosses = strip.find_all("tab.close");
        (tabs[1].bounds().center(), crosses[0].bounds().center())
    });
    client.simulate_click(open, Modifiers::none());
    wait_until(&mut client, |cx| screen(cx).iter().any(|row| row == "two"));

    client.simulate_click(close, Modifiers::none());
    let runs = |home: &mut VisualTestContext| {
        let ptys = home.update(|_, cx| Ptys::get(cx).clone());
        shells.each_ref().map(|s| ptys.cwd(s.id.as_u64()).is_some())
    };
    wait_until(&mut home, |home| runs(home) == [false, true, true]);
}

#[gpui_kit::test]
fn a_terminal_of_a_machine_is_attached_again_after_a_restart_or_says_its_shell_ended(
    cx: &mut TestAppContext,
) {
    let mut host = cx.new_app();
    let mut home = open_app_with(&mut host, |sb| drop(repo(sb, "api")));
    let workspace = home.workspace(|w, cx| w.view(cx).local_id().workspace.clone());
    let line = Line::to(&mut host);

    let start = |app: &mut VisualTestContext| go_there(&line, app, &workspace);
    let sb = {
        let mut first = cx.new_app();
        let mut client = open_app_with(&mut first, |sb| drop(repo(sb, "office")));
        start(&mut client);
        let shell = shell_saying(&mut client, "kept");
        wait_saved(&mut client, &shell);
        client.sb
    };

    let pty = {
        let mut second = cx.new_app();
        let mut client = boot_app(&mut second, &sb);
        start(&mut client);
        act(&mut client, "panel.terminal");
        wait_until(&mut client, |cx| screen(cx).iter().any(|row| row == "kept"));
        let session = client.update(|_, cx| Terminals::global(cx).read(cx).docked[0].clone());
        client.update(|_, cx| session.read(cx).host_target().unwrap().1.id)
    };
    let ended = home.update(|_, cx| {
        let scope = Workspace::get(cx).scope().clone();
        scope.close_pty(cx, &HostedPty::local(pty))
    });
    home.foreground_executor().block_test(ended);

    let mut client = boot_app(cx, &sb);
    start(&mut client);
    act(&mut client, "panel.terminal");
    wait_until(&mut client, |cx| {
        let status = cx.find("terminal.host-status");
        status.is_some_and(|e| e.label() == Some("The shell of this tab has ended."))
    });
    client.click("terminal.unavailable.new");
    wait_until(&mut client, |cx| {
        cx.find("terminal.link").is_some() && cx.find("terminal.host-status").is_none()
    });
}

#[gpui_kit::test]
fn settings_of_a_machine_are_read_and_changed_on_it(cx: &mut TestAppContext) {
    let allowed = Allowed {
        row: Row::Main,
        act: "merge into main".into(),
        repo: Some("repos/api".into()),
    };
    let mut host = cx.new_app();
    let mut home = open_app_with(&mut host, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
        asks::allow(&sb.state, allowed).unwrap();
        let price = |p: &mut Pricing| {
            let price = ModelPrice {
                input: 3.,
                ..ModelPrice::default()
            };
            p.models.insert("some-model".into(), price);
        };
        sb.state.edit_usage_pricing(price).unwrap();
    });
    let workspace = home.workspace(|w, cx| w.view(cx).local_id().workspace.clone());
    let mut client = open_app_with(cx, |sb| {
        repo(sb, "office");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    client.simulate_resize(size(px(1400.), px(900.)));
    let line = Line::to(&mut host);
    let open = |cx: &mut VisualTestContext, scope: &ScopeId| {
        let remote = cx.update(|_, cx| Remote::get(scope, cx).unwrap());
        cx.update(|_, cx| remote::switch_to_host(remote, cx));
        settle(cx);
    };
    let page = |cx: &mut VisualTestContext, id: &'static str, row: &'static str| {
        cx.update(|_, cx| settings::open(cx, id));
        wait_until(cx, |cx| cx.find(row).is_some());
    };
    let pick = |cx: &mut VisualTestContext, choice: &'static str, n: usize| {
        cx.update(|w, cx| w.within(choice).click(("option", n), cx));
    };
    let scope = line.pair(&mut client, &workspace);
    open(&mut client, &scope);

    page(&mut client, "asks", "asks.lost.row");
    assert_eq!(
        label(&mut client, "settings.asks.host").as_deref(),
        Some("On Home")
    );
    pick(&mut client, "asks.lost", 1);
    let rules = |cx: &mut VisualTestContext| cx.update(|_, cx| Rules::read(Settings::get(cx)));
    wait_until(&mut home, |cx| rules(cx).row(Row::Lost) == Rule::Do);
    client.update(|w, cx| w.within(("asks.always", 0usize)).click("forget", cx));
    wait_until(&mut home, |cx| rules(cx).always.is_empty());
    wait_until(&mut client, |cx| cx.find(("asks.always", 0usize)).is_none());

    page(&mut client, "chat", "chat.defaults.works.row");
    assert_eq!(
        label(&mut client, "settings.chat.host").as_deref(),
        Some("On Home")
    );
    for (id, host) in [
        ("env", "settings.env.host"),
        ("files", "settings.files.host"),
    ] {
        page(&mut client, id, host);
        assert_eq!(label(&mut client, host).as_deref(), Some("On Home"));
    }

    page(&mut client, "chat", "chat.defaults.works.row");
    pick(&mut client, "chat.defaults.works", 1);
    pick(&mut client, "chat.defaults.opinion", 2);
    let preset = |cx: &mut VisualTestContext| cx.update(|_, cx| Preset::read(Settings::get(cx)));
    wait_until(&mut home, |cx| {
        let preset = preset(cx);
        preset.works("claude") == Works::StepByStep && preset.second_opinion == SecondOpinion::Off
    });

    page(&mut client, "usage", "usage.price.table");
    let priced = |cx: &mut VisualTestContext| label(cx, ("usage.price.input", 0usize));
    wait_until(&mut client, |cx| priced(cx).as_deref() == Some("$3.00"));
    client.click(("usage.price.input", 0usize));
    client.press("secondary-a");
    client.input("4");
    client.press("enter");
    let models = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| Settings::get(cx).block::<Pricing>(BLOCK))
            .unwrap_or_default()
            .models
    };
    wait_until(&mut home, |cx| {
        models(cx).get("some-model").is_some_and(|p| p.input == 4.)
    });
    client.click(("usage.price.reset", 0usize));
    wait_until(&mut home, |cx| models(cx).is_empty());

    assert_eq!(rules(&mut client), Rules::default());
    assert_eq!(preset(&mut client).works("claude"), Works::OnItsOwn);
    assert_eq!(
        preset(&mut client).second_opinion,
        SecondOpinion::BigChanges
    );

    line.older.set(true);
    line.cut();
    wait_until(&mut client, |cx| !linked(cx, &scope));
    page(&mut client, "usage", "limits.workers.row");
    assert!(client.find("usage.price.error").is_none());
    page(&mut client, "asks", "asks.lost.row");
    let why = |cx: &mut VisualTestContext| label(cx, "settings.locked").unwrap_or_default();
    assert!(why(&mut client).contains("not connected"));
    line.mend(&mut client);
    wait_until(&mut client, |cx| linked(cx, &scope));
    wait_until(&mut client, |cx| why(cx).contains("is older"));
    pick(&mut client, "asks.lost", 0);
    settle(&client);
    assert_eq!(rules(&mut home).row(Row::Lost), Rule::Do);
}

#[gpui_kit::test]
fn history_keeps_the_missions_of_a_machine_that_is_off(cx: &mut TestAppContext) {
    let mut host = cx.new_app();
    let mut home = open_app_with(&mut host, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    start_mission(&mut home, "say hi", &["api"]);
    let workspace = home.workspace(|w, cx| w.view(cx).local_id().workspace.clone());
    let line = Line::to(&mut host);
    let addr = EndpointAddr::from(SecretKey::generate().public());
    let id = addr.id.to_string();
    let start = |app: &mut VisualTestContext| {
        app.simulate_resize(size(px(1400.), px(900.)));
        app.update(|_, cx| {
            let dial = line.dial();
            let open = move || std::future::ready(dial());
            let remote = Remote::connect(id.clone(), workspace.clone(), open, cx);
            remote::remember_host("Home".into(), addr.clone(), remote.clone(), cx);
            remote::restore_hosts(cx);
            remote.read(cx).scope().id().clone()
        })
    };
    let sb = {
        let mut first = cx.new_app();
        let mut client = open_app_with(&mut first, |sb| drop(repo(sb, "office")));
        let scope = start(&mut client);
        wait_until(&mut client, |cx| linked(cx, &scope));
        client.executor().advance_clock(Duration::from_secs(61));
        let core = client.update(|_, cx| kernel::core(cx).clone());
        wait_until(&mut client, |_| Record::kept(&core, &id).is_some());
        client.sb
    };

    line.cut();
    let mut client = boot_app(cx, &sb);
    start(&mut client);
    archive::history(&mut client);
    wait_until(&mut client, |cx| archive::row(cx, "say hi").is_some());
    let says = label(&mut client, "history.error").unwrap_or_default();
    let day = detached_app::util::when(Record::kept(&sb.state, &id).unwrap().at);
    assert_eq!(says, format!("Not connected: Home (as of {day})"));

    archive::act(&mut client, "say hi", "history.read");
    assert!(client.find("history.away").is_some());

    line.mend(&mut client);
    wait_until(&mut client, |cx| {
        label(cx, ("archive.message", 0usize)).as_deref() == Some("say hi")
    });
    client.click("history.back");
    wait_until(&mut client, |cx| cx.find("history.error").is_none());
    client.update(|window, cx| remote::remove_host(&id, window, cx));
    wait_until(&mut client, |_| Record::kept(&sb.state, &id).is_none());
}
