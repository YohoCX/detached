//! Chat transcript scrolling, tool groups, diffs, thoughts, links, and reveal tests.

use super::*;

const EDIT: &str = "write README.md agent; write made-by-agent.txt x";

#[gpui_kit::test]
fn the_scrolled_transcript_stays_below_the_tab_strip(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    send_script(cx, &format!("say {}last line", "line\n".repeat(60)));
    wait_for_item(cx, "last line");
    idle(cx);

    let scroll = |cx: &mut VisualTestContext, dy| {
        cx.update(|w, cx| {
            w.scroll("chat.items", ScrollDelta::Pixels(point(px(0.), px(dy))), cx);
        });
    };
    let first = ("chat.item", 0usize);
    scroll(cx, 4000.);
    assert!(cx.find(first).unwrap().visible());
    scroll(cx, -60.);
    // The list may leave a row off screen undrawn; drawn, it stays hidden above the transcript.
    let top = cx.find("chat.items").unwrap().bounds().top();
    let item = cx.find(first);
    assert!(item.is_none_or(|i| i.bounds().bottom() <= top && !i.visible()));
}

#[gpui_kit::test]
fn a_turn_s_work_is_one_line_that_opens_to_steps_and_a_step_to_its_output(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "tools");
    idle(cx);
    let group = ("chat.group", 1usize);
    let line = label(cx, group).unwrap();
    assert!(
        line.starts_with("Worked") && line.ends_with("1 file, 2 commands, 1 failed"),
        "{line}"
    );
    assert!(!items(cx).iter().any(|i| i == "Run echo a ok"), "closed");
    cx.click(group);
    let echo = index_of(cx, "Run echo a ok");
    assert!(cx.find(("chat.output", echo)).is_none());
    cx.click(("chat.step", echo));
    assert_eq!(label(cx, ("chat.output", echo)).as_deref(), Some("a"));
    cx.click(group);
    assert!(cx.find(("chat.item", echo)).is_none(), "folded");
    let end = label(cx, ("chat.item", 4usize)).unwrap();
    assert!(end.contains("Done in "), "{end}");
}

#[gpui_kit::test]
fn the_answer_copies_from_under_the_turn(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "hello");
    wait_for_item(cx, "Done in");
    let end = index_of(cx, "Done in");
    assert!(
        cx.find(("chat.copy", end)).unwrap().visible(),
        "Copy is visible without the pointer"
    );
    assert!(
        !cx.find(("chat.end.label", end)).unwrap().visible(),
        "time and model wait for the pointer"
    );
    cx.click(("chat.copy", end));
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some("said hello"));
    cx.update(|w, cx| w.hover(("chat.item", end - 1), cx));
    assert!(cx.find(("chat.end.label", end)).unwrap().visible());
}

#[gpui_kit::test]
fn a_part_copies_itself_or_the_whole_answer_and_a_quote_copies_clean_text(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    send_script(
        cx,
        "say > **Heads up**: run `cargo test`\n>\n> - Check [docs](https://example.com/docs)",
    );
    idle(cx);
    assert!(cx.find("md.copy").unwrap().visible());
    cx.click("md.copy");
    assert_eq!(
        copied(cx),
        "Heads up: run cargo test\n\n- Check https://example.com/docs"
    );

    let solo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| {
        let session = chat::find(&solo, 0, cx)
            .unwrap()
            .read(cx)
            .current()
            .unwrap()
            .clone();
        session.update(cx, |s, cx| {
            s.items.push(Item::User("split".into()));
            s.items.push(Item::Text("First part".into()));
            s.items.push(Item::Tool(Tool {
                id: "mid".into(),
                kind: Some("Read".into()),
                title: Some("README.md".into()),
                status: Some("completed".into()),
                ..Tool::default()
            }));
            s.items.push(Item::Text("Second part".into()));
            cx.notify();
        });
    });
    let first = index_of(cx, "First part");
    cx.update(|w, cx| w.right_click(("chat.item", first), cx));
    cx.click("chat.copyPart");
    assert_eq!(copied(cx), "First part");
    cx.update(|w, cx| w.right_click(("chat.item", first), cx));
    cx.click("chat.copyAnswer");
    assert_eq!(copied(cx), "First part\n\nSecond part");
}

fn copied(cx: &mut VisualTestContext) -> String {
    cx.read_from_clipboard()
        .and_then(|c| c.text())
        .unwrap_or_default()
}

#[gpui_kit::test]
fn a_code_block_copies_its_code_and_says_so(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    send_script(cx, "say Run it:\n\n```sh\nmake check\n```");
    idle(cx);
    cx.click("md.copy");
    assert_eq!(copied(cx).trim_end(), "make check");
    assert_eq!(label(cx, "md.copy").as_deref(), Some("Copied"));
    cx.executor().advance_clock(Duration::from_secs(2));
    settle(cx);
    assert_eq!(label(cx, "md.copy").as_deref(), Some("Copy the code"));
}

#[gpui_kit::test]
fn a_table_copies_as_markdown(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    send_script(cx, "say | Repo | Time |\n| --- | --- |\n| api | 9 ms |");
    idle(cx);
    cx.click("md.copy");
    let copied = copied(cx);
    assert!(
        copied.starts_with('|') && copied.contains("9 ms"),
        "{copied}"
    );
}

#[gpui_kit::test]
fn a_command_its_output_and_a_prompt_copy_themselves(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "tools");
    wait_for_item(cx, "false failed");
    idle(cx);
    let run = index_of(cx, "Run echo a ok");
    cx.click(("chat.step", run));
    cx.click(("chat.command.copy", run));
    assert_eq!(copied(cx), "echo a");
    let solo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        let session = chat.read(cx).current().unwrap().clone();
        session.update(cx, |s, cx| {
            let Item::Tool(tool) = &mut s.items[run] else {
                panic!("not a step")
            };
            tool.input = Some(serde_json::json!({"command": "echo a\necho b"}));
            cx.notify();
        });
    });
    cx.click(("chat.command.copy", run));
    assert_eq!(
        copied(cx),
        "echo a\necho b",
        "the title is only a line of it"
    );
    cx.update(|w, cx| w.within(("chat.output.card", run)).click("copy", cx));
    assert_eq!(copied(cx).trim_end(), "a");
    let prompt = index_of(cx, "You: tools");
    cx.update(|w, cx| w.hover(("chat.item", prompt), cx));
    cx.click(("chat.copyPrompt", prompt));
    assert_eq!(copied(cx), "tools");
}

#[gpui_kit::test]
fn tools_and_blocks_show_in_the_feed(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "tools");
    wait_for_item(cx, "false failed");
    assert!(items(cx).iter().any(|i| i == "Run echo a ok"));
    idle(cx);
    say(cx, "deny");
    wait_for_item(cx, "Blocked Run: needs approval");
}

#[gpui_kit::test]
fn a_blocked_tool_shows_the_first_nonempty_line(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    let solo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        let session = chat.read(cx).current().unwrap().clone();
        session.update(cx, |s, cx| {
            s.items.push(Item::Tool(Tool {
                kind: Some("Bash".into()),
                status: Some("denied".into()),
                output: Some(json!("\n \t\nneeds approval\nCheck the active policy")),
                ..Tool::default()
            }));
            cx.notify();
        });
    });
    let row = index_of(cx, "Blocked Run: needs approval");
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(texts(w).iter().any(|t| {
            t.path().contains(&("chat.item", row).into())
                && t.text() == "Blocked Run: needs approval"
        }));
    });
}

#[gpui_kit::test]
fn a_clear_folds_what_came_before_and_its_restore_stays_reachable(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| fake(sb, json!({"commands": ["clear"]})));
    let made = cx.sb.solo().join("made-by-agent.txt");
    say(cx, EDIT);
    let i = index_of(cx, "2 files changed");
    idle(cx);
    // Enter takes the suggested command first, then sends it.
    say(cx, "/clear");
    cx.press("enter");
    wait_until(cx, |cx| cx.find("chat.earlier").is_some());
    idle(cx);
    assert!(cx.find(("chat.back", i)).is_none(), "folded");
    assert_eq!(label(cx, "chat.earlier").as_deref(), Some("Show earlier"));
    cx.click("chat.earlier");
    assert_eq!(label(cx, "chat.earlier").as_deref(), Some("Hide earlier"));
    cx.click(("chat.back", i));
    wait_until(cx, |cx| items(cx)[i].ends_with("planned"));
    cx.click(("chat.back.confirm", i));
    wait_until(cx, |cx| items(cx)[i].ends_with("restored"));
    assert!(!made.exists());
}

#[gpui_kit::test]
fn blank_text_and_thoughts_leave_no_row(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    let before = items(cx);
    let solo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        let session = chat.read(cx).current().unwrap().clone();
        session.update(cx, |s, cx| {
            s.items.push(Item::Text(" \n".into()));
            s.items.push(Item::Thought(String::new()));
            cx.notify();
        });
    });
    assert_eq!(items(cx), before);
}

#[gpui_kit::test]
fn a_turn_s_changes_open_their_diff_and_the_files_go_back_and_forth(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let solo = cx.sb.solo();
    let read = |p: &str| std::fs::read_to_string(solo.join(p)).ok();
    let before = read("README.md");
    say(cx, EDIT);
    let i = index_of(cx, "2 files changed");
    let file = SharedString::from(format!("chat.file.{i}.0"));
    assert!(cx.find(file.clone()).is_none());
    cx.click(("chat.files", i));
    assert!(cx.find(file.clone()).is_some());
    cx.click(("chat.files", i));
    assert!(cx.find(file.clone()).is_none());
    cx.click(("chat.files", i));
    cx.click(file);
    let shown = cx.workspace(|w, cx| w.view(cx).shown().cloned());
    assert!(
        matches!(shown, Some(Doc::Diff(d)) if d.path == "README.md" && matches!(d.right, detached_core::types::Side::Rev { .. }))
    );
    back_to_chat(cx);
    cx.click(("chat.back", i));
    wait_until(cx, |cx| items(cx)[i].ends_with("planned"));
    assert_eq!(read("README.md").as_deref(), Some("agent"));
    cx.click(("chat.back.cancel", i));
    wait_until(cx, |cx| cx.find(("chat.back.plan", i)).is_none());
    assert_eq!(read("README.md").as_deref(), Some("agent"));
    cx.click(("chat.back", i));
    wait_until(cx, |cx| items(cx)[i].ends_with("planned"));
    cx.click(("chat.back.confirm", i));
    wait_until(cx, |cx| items(cx)[i].ends_with("restored"));
    assert_eq!(read("README.md"), before);
    assert_eq!(read("made-by-agent.txt"), None);
    for answer in ["chat.back.cancel", "chat.back.confirm"] {
        assert_eq!(label(cx, ("chat.back", i)).as_deref(), Some("Undo"));
        cx.click(("chat.back", i));
        wait_until(cx, |cx| cx.find(("chat.back.plan", i)).is_some());
        assert_eq!(
            label(cx, ("chat.back.plan", i)).as_deref(),
            Some("Put the changes back in 2 files?")
        );
        assert_eq!(
            label(cx, ("chat.back.confirm", i)).as_deref(),
            Some("Put back")
        );
        cx.click((answer, i));
        wait_until(cx, |cx| cx.find(("chat.back.plan", i)).is_none());
    }
    wait_until(cx, |cx| items(cx)[i].ends_with("changed"));
    assert_eq!(label(cx, ("chat.back", i)).as_deref(), Some("Restore"));
    assert_eq!(read("README.md").as_deref(), Some("agent"));
    assert_eq!(read("made-by-agent.txt").as_deref(), Some("x"));
}

#[gpui_kit::test]
fn an_answer_without_its_end_says_why_under_it(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    for (prompt, why, goes_on) in [
        (
            "say half;max-tokens",
            "cut off at the limit of its length",
            true,
        ),
        (
            "say far;max-turns",
            "at the limit of steps in one turn",
            true,
        ),
        ("say no;refusal", "Claude refused to answer this", false),
    ] {
        say(cx, prompt);
        idle(cx);
        let end = items(cx).len() - 1;
        wait_until(cx, |cx| cx.find(("chat.short", end)).is_some());
        let line = cx.find(("chat.short", end)).unwrap();
        assert!(line.label().unwrap().contains(why), "{prompt}");
        assert!(items(cx)[end].contains("Stopped after"), "{:?}", items(cx));
        assert_eq!(cx.find(("chat.short.goOn", end)).is_some(), goes_on);
        if goes_on {
            cx.click(("chat.short.goOn", end));
            wait_until(cx, |cx| items(cx).len() > end + 2);
            idle(cx);
            let next = &items(cx)[end + 1];
            assert_eq!(next, "You: Go on from where you stopped.");
            assert!(cx.find(("chat.short.goOn", end)).is_none(), "said after it");
        }
    }
}

#[gpui_kit::test]
fn a_restore_the_files_moved_on_from_restores_nothing_and_plans_again(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let solo = cx.sb.solo();
    let read = |p: &str| std::fs::read_to_string(solo.join(p)).ok();
    let before = read("README.md");
    say(cx, EDIT);
    let i = index_of(cx, "2 files changed");
    idle(cx);
    cx.click(("chat.back", i));
    wait_until(cx, |cx| items(cx)[i].ends_with("planned"));
    std::fs::write(solo.join("made-by-agent.txt"), "mine\n").unwrap();
    cx.click(("chat.back.confirm", i));
    wait_for_item(cx, "nothing was done");
    assert!(items(cx)[i].ends_with("planned"));
    assert_eq!(read("README.md").as_deref(), Some("agent"));
    cx.click(("chat.back.confirm", i));
    wait_until(cx, |cx| items(cx)[i].ends_with("restored"));
    assert_eq!(read("README.md"), before);
    assert_eq!(read("made-by-agent.txt").as_deref(), Some("mine\n"));
}

#[gpui_kit::test]
fn the_context_shows_by_part(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        let context = json!({"totalTokens": 53000, "maxTokens": 200000, "categories": [
            {"name": "System prompt", "tokens": 3000}, {"name": "Messages", "tokens": 50000},
            {"name": "Free space", "tokens": 147000}]});
        fake(sb, json!({"context": context}));
    });
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    wait_until(cx, |cx| {
        label(cx, "chat.context").as_deref() == Some("Context 26%")
    });
    cx.click("chat.context");
    assert_eq!(within(cx, "chat.context.all"), "Context 53.0k of 200.0k");
    assert_eq!(within(cx, "chat.context.0"), "System prompt 3.0k");
    assert_eq!(within(cx, "chat.context.1"), "Messages 50.0k");
    assert!(
        cx.find("chat.context.2").is_none(),
        "free space is not a part"
    );
}

#[gpui_kit::test]
fn an_agent_reply_s_images_are_links_and_nothing_is_fetched(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let log = asked.clone();
    cx.update(|_, cx| {
        cx.set_global(detached_app::files::ImageFetch(std::sync::Arc::new(
            move |url: &str| {
                log.lock().unwrap().push(url.into());
                None
            },
        )))
    });
    say(
        cx,
        "say ![pic](https://x.invalid/a.png) ![old](http://x.invalid/b.png) <img src=\"https://x.invalid/c.png\" alt=\"raw\">",
    );
    wait_for_item(cx, "pic");
    idle(cx);
    cx.update(|w, cx| w.render_frame(cx));
    assert_eq!(*asked.lock().unwrap(), Vec::<String>::new());
}

#[gpui_kit::test]
fn clicking_an_agent_reply_s_file_link_opens_its_tab_on_the_linked_line(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let repo = cx.sb.solo().display().to_string();
    say(cx, "say [Open the readme](README.md#L2)");
    idle(cx);
    click_agent_link(cx, "Open the readme");
    wait_until(cx, |cx| cx.find("doc.file.README.md").is_some());
    assert!(
        cx.workspace(|w, cx| matches!(w.view(cx).shown(), Some(Doc::File(loc))
        if loc.repo == repo && loc.path == "README.md" && loc.line == Some(2)))
    );
}

#[gpui_kit::test]
fn clicking_a_missing_agent_file_link_shows_an_error_notice(cx: &mut TestAppContext) {
    use kernel::activity::{Activity, Level};

    let cx = &mut open(cx);
    say(cx, "say [Open the report](missing.json)");
    idle(cx);
    click_agent_link(cx, "Open the report");
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            Activity::global(cx).read(cx).notices.iter().any(|notice| {
                notice.level == Level::Error
                    && notice.title == "Could not open file link"
                    && notice
                        .body
                        .as_deref()
                        .is_some_and(|body| body.contains("missing.json"))
            })
        })
    });
}

#[gpui_kit::test]
fn a_turn_that_changed_a_covered_file_offers_to_ask_for_the_doc_s_update(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        let solo = sb.solo();
        write(
            &solo,
            [
                (
                    "docs/INDEX.md",
                    "- docs/readme.md — README.md — read when greeting.\n",
                ),
                (
                    "docs/readme.md",
                    "---\ncovers: README.md\n---\n# README\n\n## Flow\nHi.\n",
                ),
            ],
        );
        sb.git(&solo, &["add", "."]);
        sb.git(&solo, &["commit", "-qm", "docs"]);
    });
    say(cx, EDIT);
    let i = index_of(cx, "Docs may need: `docs/readme.md` Flow");
    idle(cx);
    cx.click(("chat.docs.ask", i));
    let solo = cx.sb.solo().display().to_string();
    wait_for_item(
        cx,
        &format!("You: In `{solo}`, this turn changed files these docs cover."),
    );
    let asked = items(cx)
        .into_iter()
        .find(|i| i.starts_with("You: In `"))
        .unwrap();
    assert!(
        asked.contains("- `docs/readme.md` Flow: the turn changed `README.md`"),
        "{asked}"
    );
}

#[gpui_kit::test]
fn toggling_earlier_messages_preserves_composer_focus_and_the_other_chat(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| fake(sb, json!({"commands": ["clear"]})));
    cx.simulate_resize(size(px(1100.), px(1020.)));
    say(cx, "say the first chat stays visible");
    wait_for_item(cx, "the first chat stays visible");
    idle(cx);
    new_chat(cx);
    say(cx, "say the second chat hides this line");
    wait_for_item(cx, "the second chat hides this line");
    idle(cx);
    say(cx, "/clear");
    cx.press("enter");
    wait_until(cx, |cx| cx.find("chat.earlier").is_some());
    idle(cx);
    let earlier = |cx: &mut VisualTestContext| {
        items(cx)
            .iter()
            .any(|i| *i == "the second chat hides this line")
    };
    assert!(!earlier(cx));
    focus_composer_field(cx);
    cx.click("chat.earlier");
    assert!(earlier(cx));
    assert_eq!(composer(cx).focused(), Some(true));
    cx.click("chat.earlier");
    assert!(!earlier(cx));
    assert_eq!(composer(cx).focused(), Some(true));
    cx.press("secondary-k");
    assert!(cx.find("palette.query").is_some());
    cx.input("the first chat stays visible");
    wait_until(cx, |cx| {
        label(cx, ("palette.row", 0usize))
            .is_some_and(|row| row.contains("the first chat stays visible"))
    });
    cx.press("enter");
    wait_for_item(cx, "the first chat stays visible");
    assert!(cx.find("chat.earlier").is_none());
}

#[gpui_kit::test]
fn neighboring_tool_groups_and_outputs_keep_composer_focus(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    cx.simulate_resize(size(px(1120.), px(1150.)));
    say(cx, "tools");
    wait_for_item(cx, "Run echo a ok");
    idle(cx);
    let first = index_of(cx, "Run echo a ok");
    let solo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        let run = chat.read(cx).current().unwrap().clone();
        run.update(cx, |s, cx| {
            s.items.push(Item::User("A second tool group".into()));
            for (id, cmd, status, out) in [
                ("fixture-b", "echo b", "completed", "b"),
                ("fixture-b-next", "false", "failed", "exit 1"),
                ("fixture-b-last", "echo done", "completed", "done"),
            ] {
                s.items.push(Item::Tool(Tool {
                    id: id.to_owned(),
                    title: Some(cmd.to_owned()),
                    kind: Some("Bash".into()),
                    status: Some(status.into()),
                    input: Some(json!({"command":cmd})),
                    output: Some(json!(out)),
                    ..Tool::default()
                }));
            }
            cx.notify();
        });
    });
    let second = index_of(cx, "Run echo b ok");
    assert_ne!(first, second);
    let picked_group = ("chat.group", second);
    assert_eq!(
        label(cx, picked_group).as_deref(),
        Some("Worked, 3 commands, 1 failed")
    );
    focus_composer_field(cx);
    cx.click(picked_group);
    assert!(cx.find(("chat.item", second)).is_none());
    assert!(cx.find(("chat.item", first)).is_some());
    let group_focus = composer(cx).focused();
    cx.click(picked_group);
    assert!(cx.find(("chat.item", second)).is_some());
    focus_composer_field(cx);
    cx.click(("chat.step", second));
    assert_eq!(label(cx, ("chat.output", second)).as_deref(), Some("b"));
    assert!(cx.find(("chat.output", first)).is_none());
    cx.click(("chat.step", second));
    assert!(cx.find(("chat.output", second)).is_none());
    let output_focus = composer(cx).focused();
    println!(
        "QA-07 tool group focus={group_focus:?}, output focus={output_focus:?}; neighboring call and group stayed independent"
    );
    assert_eq!(group_focus, Some(true));
    assert_eq!(output_focus, Some(true));
}

#[gpui_kit::test]
fn closing_a_chat_change_diff_restores_composer_typing(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let repo = cx.sb.solo();
    say(cx, "write first-turn.txt first change");
    wait_for_item(cx, "1 file changed");
    idle(cx);
    say(cx, EDIT);
    let target = index_of(cx, "2 files changed");
    idle(cx);
    cx.click(("chat.files", target));
    let file = SharedString::from(format!("chat.file.{target}.0"));
    assert_eq!(label(cx, file.clone()).as_deref(), Some("README.md"));
    let input = composer(cx).bounds();
    let origin = cx.find("chat.composer").unwrap().bounds().origin;
    let at = point(input.left() + px(8.), input.top() + px(8.)) - origin;
    cx.update(|w, cx| w.click_at("chat.composer", at, cx));
    assert_eq!(composer(cx).focused(), Some(true));
    cx.click(file);
    wait_until(cx, |cx| {
        cx.workspace(
            |w, cx| matches!(w.view(cx).shown(), Some(Doc::Diff(d)) if d.path == "README.md"),
        )
    });
    cx.press("secondary-w");
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "pane.focusLeft"));
    assert_eq!(
        std::fs::read_to_string(repo.join("first-turn.txt")).unwrap(),
        "first change"
    );
    cx.input("typed immediately after closing diff");
    let editor = composer(cx);
    assert_eq!(editor.value(), Some("typed immediately after closing diff"));
}

#[gpui_kit::test]
fn a_thought_is_a_step_that_opens_to_its_text(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, HANG);
    working(cx);
    let solo = cx.sb.solo().display().to_string();
    let think = |cx: &mut VisualTestContext, text: &str| {
        cx.update(|_, cx| {
            let chat = chat::find(&solo, 0, cx).unwrap();
            let session = chat.read(cx).current().unwrap().clone();
            session.update(cx, |s, cx| {
                s.items.push(Item::Thought(text.into()));
                cx.notify();
            });
        })
    };
    let full = "l1\nl2\nl3";
    think(cx, full);
    wait_until(cx, |cx| {
        label(cx, "chat.working").as_deref() == Some("Thinking")
    });
    assert!(cx.find("chat.thought.body").is_none());
    cx.click("chat.stop");
    idle(cx);
    let i = index_of(cx, "Thinking: l1");
    let line = label(cx, ("chat.group", i)).unwrap();
    assert!(line.starts_with("Thought") && !line.contains(','), "{line}");
    assert!(cx.find(("chat.thought.body", i)).is_none());
    cx.click(("chat.thought", i));
    assert_eq!(label(cx, ("chat.thought.body", i)).as_deref(), Some(full));

    // What is open stays open when an earlier session goes and the places shift.
    cx.click("chat.composer");
    say(cx, "die");
    wait_until(cx, |cx| cx.find("chat.restart").is_some());
    cx.click("chat.restart");
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            chat::find(&solo, 0, cx).is_some_and(|c| {
                let c = c.read(cx);
                c.sessions.len() >= 2 && c.current().is_some_and(|s| s.read(cx).state == Run::Idle)
            })
        })
    });
    think(cx, "kept");
    let i = index_of(cx, "Thinking: kept");
    cx.click(("chat.thought", i));
    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        chat.update(cx, |c, cx| {
            c.sessions.remove(0);
            cx.notify();
        });
    });
    let i = index_of(cx, "Thinking: kept");
    assert_eq!(label(cx, ("chat.thought.body", i)).as_deref(), Some("kept"));
    cx.click(("chat.thought", i));
    assert!(cx.find(("chat.thought.body", i)).is_none());
}

#[gpui_kit::test]
fn scrolled_up_chat_shows_latest_pill_and_returns_to_bottom(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    send_script(cx, &format!("say {}last line", "line\n".repeat(60)));
    wait_for_item(cx, "last line");
    idle(cx);
    assert!(cx.find("chat.latest").is_none());

    cx.update(|w, cx| {
        w.scroll(
            "chat.items",
            ScrollDelta::Pixels(point(px(0.), px(4000.))),
            cx,
        );
    });
    assert_eq!(label(cx, "chat.latest").as_deref(), Some("Latest"));
    cx.click("chat.latest");
    assert!(cx.find("chat.latest").is_none());

    say(cx, HANG);
    working(cx);
    cx.update(|w, cx| {
        w.scroll(
            "chat.items",
            ScrollDelta::Pixels(point(px(0.), px(4000.))),
            cx,
        );
    });
    assert_eq!(label(cx, "chat.latest").as_deref(), Some("Latest"));
    cx.click("chat.stop");
    idle(cx);
}

#[gpui_kit::test]
fn rows_of_a_narrow_chat_stay_in_it_and_keep_their_height(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
    });
    cx.simulate_resize(size(px(440.), px(800.)));
    let solo = cx.sb.solo().display().to_string();

    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);

    say(cx, HANG);
    working(cx);

    // Inject running MCP tool, streaming thought, long attachment, and turn ends.
    cx.update(|_, cx| {
        let session = chat::find(&solo, 0, cx)
            .unwrap()
            .read(cx)
            .current()
            .unwrap()
            .clone();
        session.update(cx, |s, cx| {
            s.items.push(Item::Tool(Tool {
                id: "mcp-1".into(),
                kind: Some("Edit".into()),
                title: Some(format!("{solo}/README.md")),
                input: Some(json!({"file_path": format!("{solo}/README.md")})),
                output: Some(json!("ok")),
                status: None,
                lines: Some((12, 4)),
            }));
            s.items.push(Item::Attached(vec![
                detached_core::backend::Chip {
                    name: "very_long_attached_document_name_that_must_truncate_cleanly_in_narrow_view.txt".into(),
                    kind: detached_core::backend::ChipKind::Link,
                    saved: Some(PathBuf::from(&solo).join("README.md")),
                },
                detached_core::backend::Chip {
                    name: "second_long_unsaved_attachment_name_that_also_truncates_in_narrow_pane.txt".into(),
                    kind: detached_core::backend::ChipKind::Text,
                    saved: None,
                },
            ]));
            s.items.push(Item::Tool(Tool {
                id: "mcp-long".into(),
                kind: Some(
                    "mcp__very_long_server_identifier__very_long_tool_action_name_here".into(),
                ),
                title: Some("argument_value_that_is_also_extremely_long_for_a_narrow_pane".into()),
                input: None,
                output: Some(json!("done")),
                status: Some("completed".into()),
                lines: Some((5, 2)),
            }));
            s.items.push(Item::Thought("step one\nstep two".into()));
            cx.notify();
        });
    });

    let edit = index_of(cx, "Edit");
    let long = index_of(cx, "mcp__very_long_server_identifier");
    let attached = index_of(cx, "Attached:");
    let page = cx.find("chat").unwrap().bounds();
    let within_page = |cx: &mut VisualTestContext, i: usize| {
        let row = cx.find(("chat.item", i)).unwrap().bounds();
        assert!(
            row.left() > page.left() && row.right() < page.right(),
            "{i}: {row:?} in {page:?}"
        );
        row
    };
    let running = within_page(cx, edit);
    let name = "chat.attachment.very_long_attached_document_name_that_must_truncate_cleanly_in_narrow_view.txt";
    let tag = cx.find(name).expect("the saved file").bounds();
    assert!(tag.right() <= within_page(cx, attached).right() + px(1.));
    within_page(cx, long);

    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        let session = chat.read(cx).current().unwrap().clone();
        session.update(cx, |s, cx| {
            let ran = s.items.iter_mut().find_map(|it| match it {
                Item::Tool(t) if t.id == "mcp-1" => Some(t),
                _ => None,
            });
            let ran = ran.unwrap();
            ran.status = Some("completed".into());
            ran.title = Some(format!("{solo}/README.md?more=longer_detail_text"));
            cx.notify();
        });
    });
    assert_eq!(within_page(cx, edit).size, running.size);

    cx.click("chat.stop");
    idle(cx);
    let end = index_of(cx, "Stopped after");
    assert_eq!(
        within_page(cx, end).size.height,
        kit::tokens::height::control()
    );
}

#[gpui_kit::test]
fn changes_back_planned_files_docs_and_trust_stay_stable_in_narrow_pane(cx: &mut TestAppContext) {
    let many_hooks: Vec<_> = (0..18)
        .map(|n| json!({"type": "command", "command": format!("echo hook-number-{n}")}))
        .collect();
    let settings_json = json!({"hooks": {"Stop": [{"hooks": many_hooks}]}}).to_string();
    let cx = &mut open_seeded(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
        let solo = sb.solo();
        write(
            &solo,
            [
                (".claude/settings.json", settings_json.as_str()),
                (
                    "docs/INDEX.md",
                    "- docs/readme.md — README.md — read when greeting.\n",
                ),
                (
                    "docs/readme.md",
                    "---\ncovers: README.md\n---\n# README\n\n## Flow\nHi.\n",
                ),
            ],
        );
        sb.git(&solo, &["add", "."]);
        sb.git(&solo, &["commit", "-qm", "seed"]);
    });
    cx.simulate_resize(size(px(420.), px(900.)));

    // Trust card caps long item lists and wraps buttons inside the card.
    wait_until(cx, |cx| cx.find("chat.trust").is_some());
    let page = cx.find("chat").unwrap().bounds();
    let trust = cx.find("chat.trust").unwrap().bounds();
    let trust_items = cx.find("chat.trust.items").unwrap().bounds();
    assert!(
        trust.size.height <= page.size.height * 0.4 + px(1.),
        "a long card scrolls: {trust:?}, {trust_items:?}"
    );
    for id in ["chat.trust.later", "chat.trust.accept"] {
        let b = cx.find(id).expect(id).bounds();
        assert!(
            b.left() >= trust.left() - px(1.) && b.right() <= trust.right() + px(1.),
            "{id} stays inside narrow trust card: {b:?} vs {trust:?}"
        );
    }
    cx.click("chat.trust.accept");
    wait_until(cx, |cx| cx.find("chat.trust").is_none());

    // Edit a long nested file + README.md (triggers Docs may need + Changes).
    let long_file = "nested/folder/path/very_long_file_name_for_narrow_pane_truncation.txt";
    say(cx, &format!("write README.md agent; write {long_file} hi"));
    let changes_i = index_of(cx, "2 files changed");
    let docs_i = index_of(cx, "Docs may need:");
    idle(cx);

    let panel = cx.find("chat").unwrap().bounds();
    cx.click(("chat.files", changes_i));
    let file_id = SharedString::from(format!("chat.file.{changes_i}.1"));
    wait_until(cx, |cx| cx.find(file_id.clone()).is_some());
    let file_row = cx.find(file_id).unwrap().bounds();
    assert!(
        file_row.right() <= panel.right() + px(1.),
        "expanded changed file row fits narrow pane: {file_row:?} vs {panel:?}"
    );
    cx.click(("chat.files", changes_i));

    // Back::Planned moves confirm buttons into plan below the summary row.
    cx.click(("chat.back", changes_i));
    wait_until(cx, |cx| cx.find(("chat.back.plan", changes_i)).is_some());
    let plan = cx.find(("chat.back.plan", changes_i)).unwrap().bounds();
    let cancel = cx.find(("chat.back.cancel", changes_i)).unwrap().bounds();
    let confirm = cx.find(("chat.back.confirm", changes_i)).unwrap().bounds();
    assert!(
        cancel.top() >= plan.top() - px(1.) && confirm.bottom() <= plan.bottom() + px(1.),
        "restore confirm buttons live inside plan below summary: {cancel:?}, {confirm:?} vs {plan:?}"
    );
    assert!(
        confirm.right() <= panel.right() + px(1.),
        "restore confirm button fits narrow pane: {confirm:?} vs {panel:?}"
    );
    cx.click(("chat.back.cancel", changes_i));
    wait_until(cx, |cx| cx.find(("chat.back.plan", changes_i)).is_none());

    // While busy, Restore… and Docs ask buttons disable rather than unmounting.
    let docs_idle = cx.find(("chat.item", docs_i)).unwrap().bounds();
    let back_idle = cx.find(("chat.back", changes_i)).unwrap().bounds();
    say(cx, HANG);
    working(cx);
    let back_busy = cx
        .find(("chat.back", changes_i))
        .expect("Restore stays mounted");
    assert_eq!(back_busy.disabled(), Some(true));
    assert_eq!(back_busy.bounds().size.height, back_idle.size.height);
    let docs_ask = cx
        .find(("chat.docs.ask", docs_i))
        .expect("Docs ask stays mounted");
    assert_eq!(docs_ask.disabled(), Some(true));
    let docs_busy = cx.find(("chat.item", docs_i)).unwrap().bounds();
    assert_eq!(
        docs_busy.size.height, docs_idle.size.height,
        "Docs row keeps height when busy"
    );
    cx.click("chat.stop");
    idle(cx);
}

#[gpui_kit::test]
fn queue_editor_removed_toast_and_workers_drawer_stay_stable_in_narrow_pane(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_seeded(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
    });
    cx.simulate_resize(size(px(420.), px(820.)));

    say(cx, "hi");
    wait_for_item(cx, "said hi");
    idle(cx);

    say(cx, HANG);
    working(cx);
    give(cx, "steer");
    wait_until(cx, |cx| cx.find("chat.queue.steering").is_some());
    let files: Vec<_> = (0..6)
        .map(|n| {
            let p = cx.sb.path(&format!(
                "very_long_attached_file_name_for_queue_editor_clamping_{n}.txt"
            ));
            std::fs::write(&p, "x").unwrap();
            p
        })
        .collect();
    let refs: Vec<&Path> = files.iter().map(PathBuf::as_path).collect();
    cx.input("queued with files");
    paste_files(cx, &refs);
    // Enter is refused while any file is still being read.
    wait_until(cx, |cx| {
        (0..6).all(|n| {
            label(
                cx,
                gpui_kit::SharedString::from(format!("chat.attached.{n}")),
            )
            .is_some_and(|l| !l.contains("reading"))
        })
    });
    cx.press("enter");
    wait_until(cx, |cx| cx.find("chat.queue.0").is_some());
    cx.click("chat.queue.0");
    wait_until(cx, |cx| cx.find("chat.queue.editor.files").is_some());
    let editor = cx.find("chat.queue.editor").unwrap().bounds();
    let files_box = cx.find("chat.queue.editor.files").unwrap().bounds();
    assert!(
        files_box.right() <= editor.right() + px(1.),
        "queue editor files fit inside editor: {files_box:?} vs {editor:?}"
    );
    assert!(
        files_box.size.height <= kit::tokens::text::small() * 4.,
        "queue editor files clamp to 2 lines: {files_box:?}"
    );
    cx.click("chat.queue.cancel");
    wait_until(cx, |cx| cx.find("chat.queue.0").is_some());

    cx.click("chat.queue.0.remove");
    wait_until(cx, |cx| cx.find("chat.queue.removed").is_some());
    let items_with_toast = cx.find("chat.items").unwrap().bounds();
    let toast = cx.find("chat.queue.removed").unwrap().bounds();
    assert!(
        toast.left() >= items_with_toast.left() - px(1.)
            && toast.right() <= items_with_toast.right() + px(1.)
            && toast.bottom() <= items_with_toast.bottom() + px(1.),
        "removed-undo toast floats inside transcript: {toast:?} vs {items_with_toast:?}"
    );
    cx.executor().advance_clock(Duration::from_secs(11));
    wait_until(cx, |cx| cx.find("chat.queue.removed").is_none());
    let items_after_expiry = cx.find("chat.items").unwrap().bounds();
    assert_eq!(
        items_after_expiry.size.height, items_with_toast.size.height,
        "transcript height stays steady when removed-undo toast expires"
    );
    cx.click("chat.stop");
    idle(cx);
    assert!(
        cx.find("chat.workers").is_none(),
        "Workers drawer is removed; workers live on the session room board"
    );
}

fn right_click_agent_link(cx: &mut VisualTestContext, label: &str) {
    let link = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            texts(w)
                .into_iter()
                .find(|t| t.visible() && t.text() == label)
                .map(|t| t.bounds())
        })
    };
    wait_until(cx, |cx| link(cx).is_some());
    let b = link(cx).unwrap();
    let pos = point(b.left() + px(3.), b.center().y);
    cx.simulate_mouse_down(
        pos,
        gpui_kit::MouseButton::Right,
        gpui_kit::Modifiers::default(),
    );
    cx.simulate_mouse_up(
        pos,
        gpui_kit::MouseButton::Right,
        gpui_kit::Modifiers::default(),
    );
}

#[gpui_kit::test]
fn reveal_in_chat_covers_tool_rows_file_links_attachments_and_chord(cx: &mut TestAppContext) {
    use std::sync::{Arc, Mutex};

    let cx = &mut open(cx);
    let recorded: Arc<Mutex<Vec<PathBuf>>> = Arc::default();
    let rec = recorded.clone();
    cx.update(|_, cx| {
        detached_app::files::set_reveal_runner(
            move |path| {
                rec.lock().unwrap().push(path.to_path_buf());
                Ok(())
            },
            cx,
        );
    });
    #[track_caller]
    fn take(cx: &mut VisualTestContext, recorded: &Mutex<Vec<PathBuf>>) -> PathBuf {
        wait_until(cx, |_| !recorded.lock().unwrap().is_empty());
        recorded.lock().unwrap().remove(0)
    }
    let solo = cx.sb.solo();
    let readme = solo.join("README.md");
    let outside = cx.sb.path("outside.txt");
    std::fs::write(&outside, "external\n").unwrap();

    // Agent replies with a repo file link and an external path link.
    say(cx, "say [Open readme](README.md#L1)");
    idle(cx);
    // Markdown reads a backslash before punctuation as an escape, so the link spells it with slashes.
    let link = outside.display().to_string().replace('\\', "/");
    say(cx, &format!("say [Open outside]({link})"));
    idle(cx);

    // Add a Read tool row for README.md to the session.
    let solo_str = solo.display().to_string();
    cx.update(|_, cx| {
        let session = chat::find(&solo_str, 0, cx)
            .unwrap()
            .read(cx)
            .current()
            .unwrap()
            .clone();
        session.update(cx, |s, cx| {
            s.items.push(Item::Tool(Tool {
                id: "read-readme".into(),
                kind: Some("Read".into()),
                title: Some("README.md".into()),
                status: Some("completed".into()),
                input: Some(json!({"file_path": "README.md"})),
                output: Some(json!("hi")),
                ..Tool::default()
            }));
            cx.notify();
        });
    });
    wait_for_item(cx, "Read README.md");
    let tool_idx = index_of(cx, "Read README.md");

    // Tool row: right click.
    cx.update(|w, cx| w.right_click(("chat.step", tool_idx), cx));
    cx.click("chat.file.reveal");
    assert_eq!(take(cx, &recorded), readme);

    // Tool row: reached by keys, Shift+F10, and Mod+Shift+R.
    for _ in 0..40 {
        if cx.find(("chat.step", tool_idx)).unwrap().focused() == Some(true) {
            break;
        }
        cx.press("shift-tab");
    }
    cx.press("shift-f10");
    cx.click("chat.file.reveal");
    assert_eq!(take(cx, &recorded), readme);

    cx.press("secondary-shift-r");
    assert_eq!(take(cx, &recorded), readme);

    // File links in agent message: repo link and external link.
    right_click_agent_link(cx, "Open readme");
    cx.click("link.reveal");
    assert_eq!(take(cx, &recorded), readme);

    right_click_agent_link(cx, "Open outside");
    cx.click("link.reveal");
    assert_eq!(
        take(cx, &recorded).canonicalize().unwrap(),
        outside.canonicalize().unwrap()
    );

    // Attachment chip in the composer, then in the sent message.
    let dir = tempfile::tempdir().unwrap();
    let note = dir.path().join("notes.txt");
    std::fs::write(&note, "attached").unwrap();
    focus_composer_field(cx);
    paste_files(cx, &[&note]);
    wait_until(cx, |cx| {
        label(cx, "chat.attached.0")
            .is_some_and(|l| l.contains("notes.txt") && !l.contains("reading"))
    });
    cx.update(|w, cx| w.right_click("chat.attached.0", cx));
    cx.click("reveal");
    assert_eq!(take(cx, &recorded), note);

    focus_composer_field(cx);
    say(cx, "parts");
    wait_for_item(cx, "Attached: File 1 · notes.txt");
    idle(cx);
    let saved = cx.update(|_, cx| {
        kernel::session::all(cx)
            .find_map(|s| {
                s.read(cx).items.iter().find_map(|i| match i {
                    Item::Attached(c) => c[0].saved.clone(),
                    _ => None,
                })
            })
            .unwrap()
    });
    cx.update(|w, cx| w.right_click("chat.attachment.File 1 · notes.txt", cx));
    cx.click("chat.file.reveal");
    assert_eq!(take(cx, &recorded), saved);
}

#[gpui_kit::test]
fn reveal_is_absent_in_a_remote_chat(cx: &mut TestAppContext) {
    use std::sync::{Arc, Mutex};

    use kernel::chat as model;
    use kernel::remote::{LinkState, Remote};
    use kernel::workspace::Workspace;

    let host = cx.new_app();
    let sb = Sandbox::new();
    let path = repo(&sb, "api")
        .canonicalize()
        .unwrap()
        .display()
        .to_string();
    sb.state.add_folder(None, path.clone()).unwrap();
    claude(&sb, &detached_core::testutil::claude::fake());
    let ws = sb.state.get_settings().workspaces[0].id.clone();
    let Sandbox { dir: _host, state } = sb;
    host.update(|cx| kernel::init(Arc::new(state), cx));

    let app = &mut open_app(cx);
    let recorded: Arc<Mutex<Vec<PathBuf>>> = Arc::default();
    let rec = recorded.clone();
    app.update(|_, cx| {
        detached_app::files::set_reveal_runner(
            move |path| {
                rec.lock().unwrap().push(path.to_path_buf());
                Ok(())
            },
            cx,
        );
    });
    let remote = host
        .read(|server| app.update(|_, cx| Remote::loopback("Home".into(), ws.clone(), server, cx)));
    wait_until(app, |app| {
        app.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let chat = host.update(|cx| {
        let chat = model::local(
            ws,
            detached_core::sessions::MAIN.into(),
            path.clone(),
            0,
            vec![],
            cx,
        );
        chat.update(cx, |c, cx| {
            assert!(c.send("say [Open host readme](README.md#L1)", cx));
        });
        chat
    });
    let scope = app.update(|_, cx| remote.read(cx).scope().id().clone());
    wait_until(app, |app| {
        app.update(|_, cx| {
            model::find(&scope, detached_core::sessions::MAIN, &path, 0, cx)
                .is_some_and(|chat| chat.read(cx).state(cx) == model::State::Done)
        })
    });
    host.update(|cx| {
        let run = chat.read(cx).current().unwrap().clone();
        run.update(cx, |s, cx| {
            s.items.push(Item::Tool(Tool {
                id: "host-read".into(),
                kind: Some("Read".into()),
                title: Some("README.md".into()),
                status: Some("completed".into()),
                input: Some(json!({"file_path": "README.md"})),
                output: Some(json!("hi")),
                ..Tool::default()
            }));
            s.items
                .push(Item::Attached(vec![detached_core::backend::Chip {
                    name: "File 1 · host.txt".into(),
                    kind: detached_core::backend::ChipKind::Text,
                    saved: Some(PathBuf::from(&path).join("README.md")),
                }]));
            cx.notify();
        });
    });
    app.update(|_, cx| {
        Workspace::global(cx).update(cx, |w, cx| {
            w.show_in_scope(
                scope.clone(),
                detached_core::sessions::MAIN.into(),
                Doc::Chat {
                    repo: path.clone(),
                    n: 0,
                },
                false,
                cx,
            )
        })
    });
    wait_for_item(app, "Read README.md");
    let tool_idx = index_of(app, "Read README.md");

    // Tool row menu opens with Copy Path, without Reveal.
    app.update(|w, cx| w.right_click(("chat.step", tool_idx), cx));
    assert!(app.find("chat.file.reveal").is_none());
    app.click("chat.file.copy");

    // File link menu opens with Open, without Reveal.
    right_click_agent_link(app, "Open host readme");
    assert!(app.find("link.reveal").is_none());
    app.click("link.open");

    // Sent attachment menu opens with Copy Path, without Reveal.
    app.update(|w, cx| w.right_click("chat.attachment.File 1 · host.txt", cx));
    assert!(app.find("chat.file.reveal").is_none());
    app.click("chat.file.copy");

    // Chord does nothing on a remote chat.
    app.click(("chat.step", tool_idx));
    app.press("secondary-shift-r");
    settle(app);
    assert!(recorded.lock().unwrap().is_empty());
}

#[gpui_kit::test]
fn thoughts_and_tools_between_words_are_one_line_which_says_what_goes_on(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, HANG);
    working(cx);
    let solo = cx.sb.solo().display().to_string();
    let mut start = 0usize;
    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        let session = chat.read(cx).current().unwrap().clone();
        session.update(cx, |s, cx| {
            start = s.items.len();
            let tool = |id: &str, kind: &str, path: &str, status: Option<&str>| {
                Item::Tool(Tool {
                    id: id.into(),
                    kind: Some(kind.into()),
                    title: Some(path.into()),
                    input: Some(json!({ "file_path": path })),
                    status: status.map(Into::into),
                    ..Tool::default()
                })
            };
            s.items.push(Item::Thought("first plan".into()));
            s.items
                .push(tool("t1", "Read", "README.md", Some("completed")));
            s.items.push(Item::Thought("second plan".into()));
            s.items.push(tool("t2", "Edit", "notes.md", None));
            cx.notify();
        });
    });
    let group = ("chat.group", start);
    wait_until(cx, |cx| {
        label(cx, group).is_some_and(|l| l.starts_with("Editing notes.md"))
    });
    assert_eq!(
        label(cx, "chat.working").as_deref(),
        Some("Editing notes.md")
    );
    let live = cx.find(group).unwrap().bounds().size.height;
    let wide = |e: ElementSnapshot| e.bounds().size.width;
    let room = wide(cx.find("chat.working").unwrap());
    assert!(
        room > wide(cx.find("chat.items").unwrap()) / 2.,
        "the time that grows is not cut"
    );
    assert!(cx.find(("chat.thought", start)).is_none(), "folded");

    cx.click("chat.stop");
    idle(cx);
    let line = label(cx, group).unwrap();
    assert!(
        line.starts_with("Worked") && line.ends_with(", 2 files"),
        "{line}"
    );
    assert_eq!(cx.find(group).unwrap().bounds().size.height, live);
    assert!(cx.find("chat.working").is_none());
    cx.click(group);
    cx.click(("chat.thought", start));
    assert_eq!(
        label(cx, ("chat.thought.body", start)).as_deref(),
        Some("first plan")
    );
    assert!(cx.find(("chat.thought.body", start + 2)).is_none());
}

#[gpui_kit::test]
fn the_end_of_a_turn_is_short_names_a_new_model_and_tells_all_in_its_tip(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    let end1 = index_of(cx, "Done in");
    let shown1 = label(cx, ("chat.end.label", end1)).unwrap();
    let tip1 = description(cx, ("chat.end.label", end1)).unwrap();
    assert!(
        !shown1.contains("sonnet") && !shown1.contains("Done in"),
        "compact footer drops unchanged model and prose: {shown1:?}"
    );
    assert!(
        tip1.contains("sonnet") && tip1.contains("Done in ") && tip1.contains("110 tokens"),
        "tooltip keeps full metadata: {tip1:?}"
    );
    assert!(
        shown1.contains("110 tokens"),
        "compact footer keeps token count: {shown1:?}"
    );
    let h1 = cx.find(("chat.item", end1)).unwrap().bounds().size.height;
    assert!(
        (h1 - kit::tokens::height::control()).abs() <= px(1.),
        "the end of a turn has a fixed height: {h1:?}"
    );

    say(cx, "again");
    wait_for_item(cx, "said again");
    idle(cx);
    let end2 = items(cx)
        .iter()
        .rposition(|i| i.contains("Done in"))
        .unwrap();
    let shown2 = label(cx, ("chat.end.label", end2)).unwrap();
    assert!(
        !shown2.contains("sonnet"),
        "unchanged turn omits repeated model: {shown2:?}"
    );

    // Switching model shows the new model on the turn where it changed, then hides it on the next.
    pick(cx, "chat.model", "opus");
    wait_until(cx, |cx| label(cx, "chat.agent").as_deref() == Some("opus"));
    say(cx, "switched");
    wait_for_item(cx, "said switched");
    idle(cx);
    let end3 = items(cx)
        .iter()
        .rposition(|i| i.contains("Done in"))
        .unwrap();
    let shown3 = label(cx, ("chat.end.label", end3)).unwrap();
    assert!(
        shown3.contains("opus, "),
        "model change appears inline: {shown3:?}"
    );

    say(cx, "steady");
    wait_for_item(cx, "said steady");
    idle(cx);
    let end4 = items(cx)
        .iter()
        .rposition(|i| i.contains("Done in"))
        .unwrap();
    let shown4 = label(cx, ("chat.end.label", end4)).unwrap();
    assert!(
        !shown4.contains("opus"),
        "steady turn omits model again: {shown4:?}"
    );

    // Stopped turns show a concise Stopped prefix; tooltip keeps full wording.
    say(cx, HANG);
    working(cx);
    cx.click("chat.stop");
    idle(cx);
    let stopped = index_of(cx, "Stopped after");
    let shown_stop = label(cx, ("chat.end.label", stopped)).unwrap();
    let tip_stop = description(cx, ("chat.end.label", stopped)).unwrap();
    assert!(
        shown_stop.contains("Stopped after "),
        "a stopped turn says so: {shown_stop:?}"
    );
    assert!(
        tip_stop.contains("Stopped after "),
        "tooltip keeps full stopped wording: {tip_stop:?}"
    );
}

#[gpui_kit::test]
fn the_page_is_664_wide_and_16_between_what_is_said(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    cx.simulate_resize(size(px(1600.), px(900.)));
    say(cx, "alpha");
    wait_for_item(cx, "said alpha");
    idle(cx);
    say(cx, "beta");
    wait_for_item(cx, "said beta");
    idle(cx);

    let at = |cx: &mut VisualTestContext, i: usize| cx.find(("chat.item", i)).unwrap().bounds();
    let (mine, said, end, next) = (at(cx, 0), at(cx, 1), at(cx, 2), at(cx, 3));
    let near = |a: gpui_kit::Pixels, b: gpui_kit::Pixels| (a - b).abs() <= px(1.);
    assert!(near(said.top() - mine.bottom(), kit::tokens::space::LG));
    assert!(near(end.top(), said.bottom()));
    assert!(near(next.top() - end.bottom(), kit::tokens::space::SM));
    assert!(near(said.size.width, kit::tokens::width::chat()));
    assert!(near(mine.right(), said.right()), "mine stands on the right");
    assert!(mine.left() > said.center().x);

    cx.simulate_resize(size(px(500.), px(800.)));
    let (panel, said) = (cx.find("chat").unwrap().bounds(), at(cx, 1));
    assert!(said.left() > panel.left() && said.right() < panel.right());
}

#[gpui_kit::test]
fn a_step_on_a_file_opens_it_from_the_button_that_comes_with_the_pointer(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    let solo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        let session = chat.read(cx).current().unwrap().clone();
        session.update(cx, |s, cx| {
            s.items.push(Item::Tool(Tool {
                id: "g-read".into(),
                kind: Some("Read".into()),
                title: Some(format!("{solo}/README.md")),
                input: Some(json!({"file_path": format!("{solo}/README.md")})),
                status: Some("completed".into()),
                ..Tool::default()
            }));
            cx.notify();
        });
    });
    let i = index_of(cx, "Read README.md ok");
    let open = ("chat.tool.open", i);
    cx.update(|w, cx| w.hover(("chat.step", i), cx));
    assert!(cx.find(open).unwrap().visible());
    cx.click(open);
    wait_until(cx, |cx| cx.find("doc.file.README.md").is_some());
}

#[gpui_kit::test]
fn the_queue_lists_its_messages_one_under_another_and_a_click_edits_one(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    queued_two(cx);
    let first = cx.find("chat.queue.0").unwrap().bounds();
    let second = cx.find("chat.queue.1").unwrap().bounds();
    assert!(second.top() >= first.bottom() && second.left() == first.left());
    cx.click("chat.queue.1");
    wait_until(cx, |cx| cx.find("chat.queue.editor").is_some());
    assert_eq!(
        label(cx, "chat.queue.editor").as_deref(),
        Some("Edit queued message")
    );
    cx.click("chat.stop");
    idle(cx);
}

#[gpui_kit::test]
fn a_turn_that_waits_to_be_tried_again_goes_on_now_or_stays_stopped(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "api-error 529 Overloaded");
    let i = index_of(cx, "The turn failed");
    wait_until(cx, |cx| cx.find(("chat.retry.now", i)).is_some());
    assert!(
        cx.find("chat.working").is_none(),
        "nothing goes on meanwhile"
    );
    cx.click(("chat.retry.stop", i));
    assert!(cx.find(("chat.retry.now", i)).is_none());
    assert_eq!(label(cx, ("chat.retry", i)).as_deref(), Some("Try again"));

    cx.click(("chat.retry", i));
    let next = |cx: &mut VisualTestContext| {
        let count = items(cx).len();
        (i + 1..count).find(|i| cx.find(("chat.retry.now", *i)).is_some())
    };
    wait_until(cx, |cx| next(cx).is_some());
    let i = next(cx).unwrap();
    cx.click(("chat.retry.now", i));
    wait_for_item(cx, "Continue where you left off.");
    assert!(cx.find(("chat.retry.now", i)).is_none());
}

#[gpui_kit::test]
fn an_agent_out_of_extra_usage_offers_the_terminal(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "out-of-usage");
    let i = index_of(cx, "is out of extra usage");
    idle(cx);
    assert!(!items(cx)[i].contains('`'));
    assert_eq!(
        label(cx, ("chat.note.terminal", i)).as_deref(),
        Some("Continue in a terminal")
    );
}
