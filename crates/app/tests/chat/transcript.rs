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
fn a_turn_s_tools_fold_into_one_line_and_a_command_s_output_opens_on_a_click(
    cx: &mut TestAppContext,
) {
    let cx = &mut open(cx);
    say(cx, "tools");
    wait_for_item(cx, "Edit README.md ok");
    let group = ("chat.group", 1usize);
    assert_eq!(
        label(cx, group).as_deref(),
        Some("3 actions · Run ×2, Edit")
    );
    assert!(
        items(cx).iter().any(|i| i == "Edit README.md ok"),
        "open, as one failed"
    );
    let echo = index_of(cx, "Run echo a ok");
    cx.click(("chat.item", echo));
    assert_eq!(label(cx, ("chat.output", echo)).as_deref(), Some("a"));
    cx.click(group);
    assert!(cx.find(("chat.item", echo)).is_none(), "folded");
    idle(cx);
    let end = label(cx, ("chat.item", 4usize)).unwrap();
    assert!(
        end.contains("Done in ") && !end.contains("actions"),
        "{end}"
    );
}

#[gpui_kit::test]
fn the_answer_copies_from_under_the_turn(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "hello");
    wait_for_item(cx, "Done in");
    let end = index_of(cx, "Done in");
    cx.click(("chat.copy", end));
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some("said hello"));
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
    cx.click(("chat.item", run));
    cx.click("Copy the command");
    assert_eq!(copied(cx), "echo a");
    cx.click("Copy the output");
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
            t.path().contains(&("chat.item", row).into()) && t.text() == "needs approval"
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
    let end = index_of(cx, "Done in");
    let summary = cx.find(("chat.item", i)).unwrap().bounds();
    let timing = cx.find(("chat.item", end)).unwrap().bounds();
    assert!((summary.center().y - timing.center().y).abs() < px(1.));
    let file = SharedString::from(format!("chat.file.{i}.0"));
    assert!(cx.find(file.clone()).is_none());
    cx.click(("chat.files", i));
    assert!(cx.find(file.clone()).is_some());
    cx.click(("chat.files", i));
    assert!(cx.find(file.clone()).is_none());
    cx.click(("chat.files", i));
    cx.click(file);
    let shown = cx.workspace(|w, _| w.shown().cloned());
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
    cx.click(("chat.back", i));
    wait_until(cx, |cx| items(cx)[i].ends_with("planned"));
    cx.click(("chat.back.confirm", i));
    wait_until(cx, |cx| items(cx)[i].ends_with("restored"));
    assert_eq!(read("README.md").as_deref(), Some("agent"));
    assert_eq!(read("made-by-agent.txt").as_deref(), Some("x"));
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
    wait_for_item(cx, "nothing was restored");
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
    cx.click("chat.agent");
    assert!(within(cx, "chat.context").contains("26% of 200.0k"));
    cx.click("chat.context");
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
    assert!(cx.workspace(|w, _| matches!(w.shown(), Some(Doc::File(loc))
        if loc.repo == repo && loc.path == "README.md" && loc.line == Some(2))));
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
        Some("3 actions · Run ×3")
    );
    focus_composer_field(cx);
    cx.click(picked_group);
    assert!(cx.find(("chat.item", second)).is_none());
    assert!(cx.find(("chat.item", first)).is_some());
    let group_focus = composer(cx).focused();
    cx.click(picked_group);
    assert!(cx.find(("chat.item", second)).is_some());
    focus_composer_field(cx);
    cx.click(("chat.item", second));
    assert_eq!(label(cx, ("chat.output", second)).as_deref(), Some("b"));
    assert!(cx.find(("chat.output", first)).is_none());
    cx.click(("chat.item", second));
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
        cx.workspace(|w, _| matches!(w.shown(), Some(Doc::Diff(d)) if d.path == "README.md"))
    });
    cx.press("secondary-w");
    wait_until(cx, |cx| cx.find("chat.composer").is_some());
    assert_eq!(
        std::fs::read_to_string(repo.join("first-turn.txt")).unwrap(),
        "first change"
    );
    cx.input("typed immediately after closing diff");
    let editor = composer(cx);
    assert_eq!(editor.value(), Some("typed immediately after closing diff"));
}

#[gpui_kit::test]
fn thought_blocks_stream_tail_collapse_after_turn_and_toggle_on_click(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, HANG);
    working(cx);
    let solo = cx.sb.solo().display().to_string();
    let full = "l1\nl2\nl3\nl4\nl5\nl6";
    let long_para = "thinking ".repeat(160);
    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        let session = chat.read(cx).current().unwrap().clone();
        session.update(cx, |s, cx| {
            s.items.push(Item::Thought("intro\n\n\n\n\n".into()));
            cx.notify();
        });
    });
    let blank_idx = index_of(cx, "Thinking: intro");
    assert!(
        cx.find(("chat.thought.body", blank_idx)).is_none(),
        "blank streaming thought tail does not draw an empty body"
    );

    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        let session = chat.read(cx).current().unwrap().clone();
        session.update(cx, |s, cx| {
            s.items.push(Item::Thought(long_para.clone()));
            cx.notify();
        });
    });
    let para_idx = index_of(cx, "Thinking: thinking ");
    let capped_h = cx
        .find(("chat.thought.body", para_idx))
        .unwrap()
        .bounds()
        .size
        .height;
    assert!(
        capped_h <= px(73.),
        "long single-line streaming thought is capped to ~4 lines: {capped_h:?}"
    );
    cx.click(("chat.thought", para_idx));
    let expanded_h = cx
        .find(("chat.thought.body", para_idx))
        .unwrap()
        .bounds()
        .size
        .height;
    assert!(
        expanded_h > capped_h,
        "expanding a long streaming thought lifts the height cap: {expanded_h:?} <= {capped_h:?}"
    );

    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        let session = chat.read(cx).current().unwrap().clone();
        session.update(cx, |s, cx| {
            s.items.push(Item::Thought(full.into()));
            cx.notify();
        });
    });
    let idx = index_of(cx, "Thinking: l1");
    assert_eq!(
        label(cx, ("chat.thought", idx)).as_deref(),
        Some("Thinking")
    );
    let streaming_body = label(cx, ("chat.thought.body", idx)).unwrap();
    assert_eq!(streaming_body, "l3\nl4\nl5\nl6");

    cx.click("chat.stop");
    idle(cx);
    assert_eq!(label(cx, ("chat.thought", idx)).as_deref(), Some("Thought"));
    assert!(cx.find(("chat.thought.body", idx)).is_none());

    cx.click(("chat.thought", idx));
    assert_eq!(label(cx, ("chat.thought.body", idx)).as_deref(), Some(full));

    // Removing an earlier session shifts session indices; expanded state stays keyed by EntityId.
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
    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        let second = chat.read(cx).current().unwrap().clone();
        second.update(cx, |s, cx| {
            s.items.push(Item::Thought("kept-across-shift".into()));
            cx.notify();
        });
    });
    let kept_idx = index_of(cx, "Thinking: kept-across-shift");
    cx.click(("chat.thought", kept_idx));
    assert_eq!(
        label(cx, ("chat.thought.body", kept_idx)).as_deref(),
        Some("kept-across-shift")
    );
    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        chat.update(cx, |c, cx| {
            c.sessions.remove(0);
            cx.notify();
        });
    });
    let shifted_idx = index_of(cx, "Thinking: kept-across-shift");
    assert_eq!(
        label(cx, ("chat.thought.body", shifted_idx)).as_deref(),
        Some("kept-across-shift")
    );
    cx.click(("chat.thought", shifted_idx));
    assert!(cx.find(("chat.thought.body", shifted_idx)).is_none());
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
    assert_eq!(label(cx, "chat.latest").as_deref(), Some("↓ Latest"));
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
    assert_eq!(label(cx, "chat.latest").as_deref(), Some("↓ Streaming…"));
    cx.click("chat.stop");
    idle(cx);
}

#[gpui_kit::test]
fn transcript_tool_rows_thought_end_attached_and_tab_badge_stay_stable(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
    });
    cx.simulate_resize(size(px(440.), px(800.)));
    let solo = cx.sb.solo().display().to_string();

    // Give the chat a stable title first so tab width changes would only come from the badge.
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);

    // Chat tab keeps its width across Idle -> Working -> Stopped.
    let tab_width =
        |cx: &mut VisualTestContext| cx.find("doc.chat").expect("chat tab").bounds().size.width;
    let tab_idle = tab_width(cx);
    say(cx, HANG);
    working(cx);
    assert_eq!(label(cx, "doc.chat.state").as_deref(), Some("Working"));
    assert_eq!(
        tab_width(cx),
        tab_idle,
        "chat tab badge slot keeps tab width stable while working"
    );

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

    let edit_i = index_of(cx, "Edit");
    let edit_row = cx.find(("chat.item", edit_i)).unwrap().bounds();
    let open_running = cx.find(("chat.tool.open", edit_i)).unwrap().bounds();
    assert!(
        open_running.right() <= edit_row.right() + px(1.),
        "Open button fits inside narrow tool row: {open_running:?} vs {edit_row:?}"
    );
    let edit_name_running = cx.find(("chat.tool.name", edit_i)).unwrap().bounds().left();

    let mcp_i = index_of(cx, "mcp__very_long_server_identifier");
    let mcp_row = cx.find(("chat.item", mcp_i)).unwrap().bounds();
    let mcp_name = cx.find(("chat.tool.name", mcp_i)).unwrap().bounds();
    assert!(
        mcp_name.size.width <= ui::theme::chat::tool_name_max() + px(1.),
        "long MCP tool name is capped: {mcp_name:?}"
    );
    assert!(
        mcp_name.right() <= mcp_row.right() + px(1.),
        "long MCP tool name stays inside row: {mcp_name:?} vs {mcp_row:?}"
    );

    let att_i = index_of(cx, "Attached:");
    let att_row = cx.find(("chat.item", att_i)).unwrap().bounds();
    let att_link = cx
        .find("chat.attachment.very_long_attached_document_name_that_must_truncate_cleanly_in_narrow_view.txt")
        .expect("saved attachment link")
        .bounds();
    assert!(
        att_link.right() <= att_row.right() + px(1.),
        "long attachment link truncates inside narrow row: {att_link:?} vs {att_row:?}"
    );

    let thought_i = index_of(cx, "Thinking: step one");
    let thinking_label = cx.find(("chat.thought.label", thought_i)).unwrap().bounds();

    // Complete the tool (spinner -> check icon) and stop the turn (Thinking… -> Thought).
    cx.update(|_, cx| {
        let session = chat::find(&solo, 0, cx)
            .unwrap()
            .read(cx)
            .current()
            .unwrap()
            .clone();
        session.update(cx, |s, cx| {
            if let Some(Item::Tool(t)) = s
                .items
                .iter_mut()
                .find(|it| matches!(it, Item::Tool(t) if t.id == "mcp-1"))
            {
                t.status = Some("completed".into());
                t.title = Some(format!("{solo}/README.md?more=longer_detail_text"));
            }
            cx.notify();
        });
    });
    let edit_name_done = cx.find(("chat.tool.name", edit_i)).unwrap().bounds().left();
    assert_eq!(
        edit_name_running, edit_name_done,
        "ToolState::icon uses fixed slot across Running -> Done"
    );
    let open_done = cx.find(("chat.tool.open", edit_i)).unwrap().bounds();
    assert_eq!(
        open_running.right(),
        open_done.right(),
        "Open button stays pinned as tool detail grows"
    );

    cx.click("chat.stop");
    idle(cx);
    assert_eq!(tab_width(cx), tab_idle);
    // Completed tool + thought fold into one group once the turn stops.
    cx.click(("chat.group", mcp_i));
    let thought_label = cx.find(("chat.thought.label", thought_i)).unwrap().bounds();
    assert_eq!(
        thinking_label.size.width, thought_label.size.width,
        "Thinking… and Thought keep the same reserved label width"
    );

    // Turn end holds status height even without a copy button.
    let end_i = index_of(cx, "Stopped after");
    let end_bounds = cx.find(("chat.item", end_i)).unwrap().bounds();
    assert!(
        end_bounds.size.height >= ui::theme::chat::status() - px(1.)
            && end_bounds.size.height <= ui::theme::chat::status() + px(1.),
        "turn end holds status height: {end_bounds:?}"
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
    let trust = cx.find("chat.trust").unwrap().bounds();
    let trust_items = cx.find("chat.trust.items").unwrap().bounds();
    assert!(
        trust_items.size.height <= ui::theme::chat::TRUST_ITEMS_MAX + px(1.),
        "trust items list is height-capped: {trust_items:?}"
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
    let file_name = cx
        .find(SharedString::from(format!("chat.file.name.{changes_i}.1")))
        .unwrap()
        .bounds();
    let file_dir = cx
        .find(SharedString::from(format!("chat.file.dir.{changes_i}.1")))
        .unwrap()
        .bounds();
    assert!(
        file_row.right() <= panel.right() + px(1.),
        "expanded changed file row fits narrow pane: {file_row:?} vs {panel:?}"
    );
    assert!(
        file_name.size.width <= file_row.size.width * 0.65 + px(1.),
        "expanded filename caps at 65% of row width: {file_name:?} vs {file_row:?}"
    );
    assert!(
        file_dir.size.width > px(0.) && file_dir.right() <= file_row.right() + px(1.),
        "expanded dir stays visible inside row: {file_dir:?} vs {file_row:?}"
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
    use ui::theme;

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
        files_box.size.height <= theme::text::small() * 4.,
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
                ..Tool::default()
            }));
            cx.notify();
        });
    });
    wait_for_item(cx, "Read README.md");
    let tool_idx = index_of(cx, "Read README.md");

    // Tool row: right click.
    cx.update(|w, cx| w.right_click(("chat.item", tool_idx), cx));
    assert!(cx.update(|w, cx| menu::pick(detached_app::files::REVEAL_LABEL, w, cx)));
    assert_eq!(take(cx, &recorded), readme);

    // Tool row: focus via click, Shift+F10, and Mod+Shift+R.
    cx.click(("chat.item", tool_idx));
    cx.press("shift-f10");
    assert!(cx.update(|w, cx| menu::pick(detached_app::files::REVEAL_LABEL, w, cx)));
    assert_eq!(take(cx, &recorded), readme);

    cx.press("secondary-shift-r");
    assert_eq!(take(cx, &recorded), readme);

    // File links in agent message: repo link and external link.
    right_click_agent_link(cx, "Open readme");
    assert!(cx.update(|w, cx| menu::pick(detached_app::files::REVEAL_LABEL, w, cx)));
    assert_eq!(take(cx, &recorded), readme);

    right_click_agent_link(cx, "Open outside");
    assert!(cx.update(|w, cx| menu::pick(detached_app::files::REVEAL_LABEL, w, cx)));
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
    assert!(cx.update(|w, cx| menu::pick(detached_app::files::REVEAL_LABEL, w, cx)));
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
    assert!(cx.update(|w, cx| menu::pick(detached_app::files::REVEAL_LABEL, w, cx)));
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
    app.update(|w, cx| w.right_click(("chat.item", tool_idx), cx));
    assert!(!app.update(|w, cx| menu::pick(detached_app::files::REVEAL_LABEL, w, cx)));
    assert!(app.update(|w, cx| menu::pick("Copy Path", w, cx)));

    // File link menu opens with Open, without Reveal.
    right_click_agent_link(app, "Open host readme");
    assert!(!app.update(|w, cx| menu::pick(detached_app::files::REVEAL_LABEL, w, cx)));
    assert!(app.update(|w, cx| menu::pick("Open", w, cx)));

    // Sent attachment menu opens with Copy Path, without Reveal.
    app.update(|w, cx| w.right_click("chat.attachment.File 1 · host.txt", cx));
    assert!(!app.update(|w, cx| menu::pick(detached_app::files::REVEAL_LABEL, w, cx)));
    assert!(app.update(|w, cx| menu::pick("Copy Path", w, cx)));

    // Chord does nothing on a remote chat.
    app.click(("chat.item", tool_idx));
    app.press("secondary-shift-r");
    settle(app);
    assert!(recorded.lock().unwrap().is_empty());
}

#[gpui_kit::test]
fn interleaved_thoughts_and_tools_fold_into_one_group_while_live_thought_stays_out(
    cx: &mut TestAppContext,
) {
    let cx = &mut open(cx);
    say(cx, HANG);
    working(cx);
    let solo = cx.sb.solo().display().to_string();
    let mut start = 0usize;
    cx.update(|_, cx| {
        let session = chat::find(&solo, 0, cx)
            .unwrap()
            .read(cx)
            .current()
            .unwrap()
            .clone();
        session.update(cx, |s, cx| {
            start = s.items.len();
            s.items.push(Item::Thought("first plan".into()));
            s.items.push(Item::Tool(Tool {
                id: "t1".into(),
                kind: Some("Read".into()),
                title: Some("README.md".into()),
                status: Some("completed".into()),
                ..Tool::default()
            }));
            s.items.push(Item::Thought("second plan".into()));
            s.items.push(Item::Tool(Tool {
                id: "t2".into(),
                kind: Some("Edit".into()),
                title: Some("README.md".into()),
                status: Some("completed".into()),
                ..Tool::default()
            }));
            s.items.push(Item::Thought("live thinking".into()));
            cx.notify();
        });
    });

    // Completed thoughts and tools fold into one group; live thought stays out.
    let group = ("chat.group", start);
    assert_eq!(
        label(cx, group).as_deref(),
        Some("2 actions · Read, Edit · 2 thoughts")
    );
    assert!(cx.find(("chat.thought", start)).is_none(), "folded");
    assert!(cx.find(("chat.item", start + 1)).is_none(), "folded");
    let live = start + 4;
    assert_eq!(
        label(cx, ("chat.thought", live)).as_deref(),
        Some("Thinking")
    );
    assert_eq!(
        label(cx, ("chat.thought.body", live)).as_deref(),
        Some("live thinking")
    );

    // Once the turn stops, the trailing thought folds into the same group; clicking expands all.
    cx.click("chat.stop");
    idle(cx);
    assert_eq!(
        label(cx, group).as_deref(),
        Some("2 actions · Read, Edit · 3 thoughts")
    );
    assert!(cx.find(("chat.thought", live)).is_none());
    cx.click(group);
    assert_eq!(
        label(cx, ("chat.thought", start)).as_deref(),
        Some("Thought")
    );
    assert_eq!(
        label(cx, ("chat.thought", live)).as_deref(),
        Some("Thought")
    );
    cx.click(("chat.thought", start));
    assert_eq!(
        label(cx, ("chat.thought.body", start)).as_deref(),
        Some("first plan")
    );
}

#[gpui_kit::test]
fn turn_end_footer_is_compact_shows_model_on_change_and_keeps_full_tooltip(
    cx: &mut TestAppContext,
) {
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
        (h1 - ui::theme::chat::status()).abs() <= px(1.),
        "compact turn end uses status height: {h1:?}"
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
        shown3.starts_with("opus · "),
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
        shown_stop.starts_with("Stopped · "),
        "stopped turn shows concise Stopped prefix: {shown_stop:?}"
    );
    assert!(
        tip_stop.contains("Stopped after "),
        "tooltip keeps full stopped wording: {tip_stop:?}"
    );
}

#[gpui_kit::test]
fn transcript_uses_tighter_gaps_and_narrow_inset_below_conversation_width(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    cx.simulate_resize(size(px(1400.), px(900.)));
    say(cx, "alpha");
    wait_for_item(cx, "said alpha");
    idle(cx);
    say(cx, "beta");
    wait_for_item(cx, "said beta");
    idle(cx);

    let user1 = cx.find(("chat.item", 0usize)).unwrap().bounds();
    let text1 = cx.find(("chat.item", 1usize)).unwrap().bounds();
    let end1 = cx.find(("chat.item", 2usize)).unwrap().bounds();
    let user2 = cx.find(("chat.item", 3usize)).unwrap().bounds();
    assert!(
        (text1.top() - user1.bottom() - ui::space::LG).abs() <= px(1.),
        "an answer stands space::LG below its prompt: {} vs {}",
        text1.top() - user1.bottom(),
        ui::space::LG
    );
    assert!(
        (end1.top() - text1.bottom() - ui::space::XS).abs() <= px(1.),
        "turn end gap uses space::XS: {} vs {}",
        end1.top() - text1.bottom(),
        ui::space::XS
    );
    assert!(
        (user2.top() - end1.bottom() - ui::space::LG).abs() <= px(1.),
        "user message gap uses space::LG: {} vs {}",
        user2.top() - end1.bottom(),
        ui::space::LG
    );

    // Below CONVERSATION width, horizontal inset drops from INSET (20px) to space::LG (12px).
    cx.simulate_resize(size(px(700.), px(800.)));
    wait_until(cx, |cx| {
        let (Some(panel), Some(composer)) = (cx.find("chat"), cx.find("chat.composer")) else {
            return false;
        };
        let (panel, composer) = (panel.bounds(), composer.bounds());
        panel.size.width < ui::theme::chat::CONVERSATION
            && (composer.left() - panel.left() - ui::space::LG).abs() <= px(1.)
    });
    let panel = cx.find("chat").unwrap().bounds();
    let row = cx.find(("chat.item", 1usize)).unwrap().bounds();
    assert!(
        (row.left() - panel.left() - ui::space::LG).abs() <= px(1.),
        "narrow transcript row uses space::LG inset: {} vs {}",
        row.left() - panel.left(),
        ui::space::LG
    );
}

#[gpui_kit::test]
fn tool_group_children_trim_indent_and_reveal_open_on_hover(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    let solo = cx.sb.solo().display().to_string();
    let mut start = 0usize;
    cx.update(|_, cx| {
        let session = chat::find(&solo, 0, cx)
            .unwrap()
            .read(cx)
            .current()
            .unwrap()
            .clone();
        session.update(cx, |s, cx| {
            start = s.items.len();
            s.items.push(Item::Tool(Tool {
                id: "g-read".into(),
                kind: Some("Read".into()),
                title: Some(format!("{solo}/README.md")),
                input: Some(json!({"file_path": format!("{solo}/README.md")})),
                status: Some("completed".into()),
                ..Tool::default()
            }));
            s.items.push(Item::Tool(Tool {
                id: "g-run".into(),
                kind: Some("Bash".into()),
                title: Some("echo ok".into()),
                status: Some("completed".into()),
                ..Tool::default()
            }));
            cx.notify();
        });
    });

    let group = ("chat.group", start);
    cx.click(group);
    let header = cx.find(group).unwrap().bounds();
    let child = cx.find(("chat.item", start)).unwrap().bounds();
    let indent = child.left() - header.left();
    let want = ui::space::MD + ui::space::SM + px(1.);
    assert!(
        (indent - want).abs() <= px(1.5),
        "group child indent trimmed to ml(MD)+pl(SM)+border: {indent:?} vs {want:?}"
    );
    let name = cx.find(("chat.tool.name", start)).unwrap().bounds();
    let name_inset = name.left() - child.left();
    let want_name_inset = ui::theme::control::SMALL_ICON + ui::space::SM;
    assert!(
        (name_inset - want_name_inset).abs() <= px(1.5),
        "grouped child omits px(MD) so tool name follows icon+SM gap: {name_inset:?} vs {want_name_inset:?}"
    );
    assert!(
        !cx.find(("chat.tool.open", start)).unwrap().visible(),
        "Open button hidden at rest"
    );
    cx.update(|w, cx| w.hover(("chat.item", start), cx));
    assert!(
        cx.find(("chat.tool.open", start)).unwrap().visible(),
        "Open button reveals on row hover"
    );
}

#[gpui_kit::test]
fn changes_rows_align_to_status_height_and_queue_chips_wrap_horizontally(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, EDIT);
    let i = index_of(cx, "2 files changed");
    idle(cx);

    let files_h = cx.find(("chat.files", i)).unwrap().bounds().size.height;
    let back_h = cx.find(("chat.back", i)).unwrap().bounds().size.height;
    assert!(
        (files_h - ui::theme::chat::status()).abs() <= px(1.) && (files_h - back_h).abs() <= px(1.),
        "chat.files aligns to status height beside chat.back: {files_h:?} vs {back_h:?}"
    );
    cx.click(("chat.files", i));
    let f0 = cx
        .find(SharedString::from(format!("chat.file.{i}.0")))
        .unwrap()
        .bounds();
    let f1 = cx
        .find(SharedString::from(format!("chat.file.{i}.1")))
        .unwrap()
        .bounds();
    assert!(
        (f1.top() - f0.bottom() - ui::space::XXS).abs() <= px(1.),
        "expanded changed files use space::XXS gap: {}",
        f1.top() - f0.bottom()
    );

    queued_two(cx);
    let q0 = cx.find("chat.queue.0").unwrap().bounds();
    let q1 = cx.find("chat.queue.1").unwrap().bounds();
    assert!(
        (q0.top() - q1.top()).abs() <= px(1.) && q1.left() >= q0.right(),
        "short queue chips wrap onto the same row: {q0:?} vs {q1:?}"
    );
    cx.click("chat.queue.1");
    wait_until(cx, |cx| cx.find("chat.queue.editor").is_some());
    assert_eq!(
        label(cx, "chat.queue.editor").as_deref(),
        Some("Edit queued message")
    );
    let has_heading = cx.update(|w, cx| {
        w.render_frame(cx);
        texts(w).iter().any(|t| {
            t.path().contains(&"chat.queue.editor".into()) && t.text() == "Edit queued message"
        })
    });
    assert!(
        !has_heading,
        "redundant Edit queued message heading is removed from queue editor"
    );
    cx.click("chat.stop");
    idle(cx);
}
