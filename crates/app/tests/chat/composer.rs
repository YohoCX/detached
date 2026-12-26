//! Chat composer bar, pickers, presets, completions, queues, and layout tests.

use super::*;

#[gpui_kit::test]
fn the_agent_menu_tells_the_plan_and_the_limits(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        let limits = json!({
            "five_hour": {"utilization": 34, "resets_at": "2099-01-01T00:00:00Z"},
            "seven_day": {"utilization": 17, "resets_at": "2099-01-03T00:00:00Z"},
        });
        let account = json!({"apiProvider": "firstParty", "subscriptionType": "max"});
        fake(
            sb,
            json!({"account": account, "rate_limits": limits, "init_wait": "go"}),
        );
        sb.state
            .set_block(
                chat_settings::BLOCK,
                json!({"providers": {"claude": {"account": {"plan": "Claude Pro"}}}}),
            )
            .unwrap();
    });
    wait_until(cx, |cx| tip_of(cx, "chat.agent").contains("Claude Pro"));
    say(cx, "hello");
    std::fs::write(cx.sb.path("claude/go"), "").unwrap();
    wait_for_item(cx, "said hello");
    idle(cx);
    let left = "5-hour, 66% left";
    wait_until(cx, |cx| {
        let tip = tip_of(cx, "chat.agent");
        tip.contains("Claude Max") && tip.contains(left)
    });
    cx.click("chat.agent");
    assert!(within(cx, ("menu", 0usize)).contains(left));
    cx.press("escape");
}

/// The last row of the mission's `…` menu.
fn save_as_default(cx: &mut VisualTestContext) {
    cx.click("mission.more");
    cx.press("up");
    assert!(cx.find("save").unwrap().visible());
    cx.click("save");
}

#[gpui_kit::test]
fn the_agent_is_picked_in_the_menu_until_the_first_message(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    wait_until(cx, |cx| {
        cx.update(|_, cx| kernel::agents::Agents::global(cx).read(cx).loaded())
    });
    cx.click("chat.agent");
    cx.click("chat.provider");
    assert!(within(cx, "chat.provider.codex").contains("off"));
    assert_eq!(
        cx.find("chat.provider.codex").unwrap().disabled(),
        Some(true)
    );
    cx.click("chat.agents");
    wait_until(cx, |cx| cx.find("settings.agents").is_some());
    cx.update(|_, cx| detached_app::settings::close(cx));
    cx.click("chat.input");
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    cx.click("chat.agent");
    assert!(cx.find("chat.model.opus").is_some());
    assert!(cx.find("chat.provider").is_none());
}

#[gpui_kit::test]
fn the_box_keeps_its_buttons_in_one_line_at_any_width(cx: &mut TestAppContext) {
    let long = "claude-opus-4-6-extended-very-long-custom-model-identifier-20261201";
    let cx = &mut open_seeded(cx, |sb| {
        warm(sb);
        sb.state.change_text_size(|_| 130).unwrap();
        Preset::save(&sb.state, |preset| {
            let claude = preset.choices("claude");
            claude.models.push(Model {
                value: long.into(),
                label: long.into(),
                auto: true,
                efforts: vec!["low".into(), "high".into()],
                ..Model::default()
            });
            claude.model = Some(long.into());
            claude.effort = Some("high".into());
        })
        .unwrap();
        let context = json!({
            "totalTokens": 170000,
            "maxTokens": 200000,
            "categories": [{"name": "Messages", "tokens": 170000}]
        });
        fake(sb, json!({"context": context}));
    });
    assert_eq!(label(cx, "chat.agent").as_deref(), Some(long));
    assert_eq!(label(cx, "chat.effort").as_deref(), Some("High"));
    assert_eq!(label(cx, "chat.mode").as_deref(), Some("On its own"));
    cx.simulate_resize(size(px(412.), px(900.)));
    settle(cx);
    assert!(tip_of(cx, "chat.agent").contains(long));
    cx.simulate_resize(size(px(1400.), px(900.)));
    settle(cx);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    let whole = ["chat.effort", "chat.context"];
    let whole =
        |cx: &mut VisualTestContext| whole.map(|id| cx.find(id).unwrap().bounds().size.width);
    let wide = whole(cx);
    for width in [1400., 700., 480., 412.] {
        cx.simulate_resize(size(px(width), px(900.)));
        settle(cx);
        assert_eq!(whole(cx), wide, "{width}");
        let mut bounds = |id: &'static str| cx.find(id).unwrap().bounds();
        let (field, agent, effort, mode) = (
            bounds("chat.composer"),
            bounds("chat.agent"),
            bounds("chat.effort"),
            bounds("chat.mode"),
        );
        let (attach, send) = (bounds("chat.attach"), bounds("chat.send"));
        assert!(
            attach.right() <= agent.left()
                && agent.right() <= effort.left()
                && effort.right() <= mode.left(),
            "{width}"
        );
        assert!(
            mode.right() <= send.left() && send.right() <= field.right(),
            "{width}"
        );
        for button in [agent, effort, mode] {
            assert!(
                (button.center().y - send.center().y).abs() <= px(1.),
                "{width}"
            );
        }
    }
}

/// The box is wider than the text over it, on each side.
fn beside() -> gpui_kit::Pixels {
    (kit::tokens::width::input() - kit::tokens::width::chat()) / 2.
}

#[gpui_kit::test]
fn the_composer_stays_with_its_content_in_empty_and_active_chats(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    cx.simulate_resize(size(px(2000.), px(900.)));
    wait_until(cx, |cx| {
        cx.find("chat")
            .is_some_and(|e| e.bounds().size.width >= kit::tokens::width::input())
    });
    let pane = cx.find("chat").unwrap().bounds();
    let new_input = cx.find("chat.composer").unwrap().bounds();
    let title = cx.find("chat.welcome").unwrap().bounds();
    let hint = cx.find("chat.empty").unwrap().bounds();
    assert!(title.bottom() <= new_input.top() && new_input.bottom() <= hint.top());
    let above = new_input.top() - pane.top();
    assert!(above > pane.size.height * 0.25 && above < pane.size.height * 0.5);
    let prose = "The checkout is ready to review. ".repeat(8);
    let prose = prose.trim_end();
    let headings = "Checkout | Branch | Change | Scope | Status | Notes | Owner | Reviewed";
    let table = format!("| {headings} |\n|{}\n| {headings} |", " --- |".repeat(8));
    let reply = format!("{prose}\n\n{table}");
    say(cx, &format!("say {reply}"));
    wait_until(cx, |cx| items(cx).iter().any(|item| item == &reply));
    idle(cx);
    let row = items(cx).iter().position(|item| item == &reply).unwrap();

    let check_widths = |cx: &mut VisualTestContext, fits: bool| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            let composer = w.find("chat.composer").bounds();
            let row = ("chat.item", row).into();
            let drawn = texts(w);
            let mut reply = drawn.iter().filter(|t| t.path().contains(&row));
            let paragraph = reply.find(|t| t.text() == prose).unwrap().bounds();
            assert_eq!(paragraph.left(), composer.left() + beside());
            assert!(paragraph.right() <= composer.right() - beside());

            let heading = reply.find(|t| t.text() == "Checkout").unwrap().bounds();
            let scale = w.scale_factor();
            let heading = heading.scale(scale);
            let composer = composer.scale(scale);
            let quads = w.painted_quads();
            let head = quads.iter().find(|q| {
                q.border_color == kit::theme::colors(cx).line
                    && q.border_widths.bottom.as_f32() > 0.
                    && q.bounds.top() <= heading.top()
                    && q.bounds.bottom() >= heading.bottom()
                    && q.bounds.size.height < heading.size.height * 3.
            });
            let head = head.expect("a line under the head of the table");
            // The table has a clear edge, 1 px wide.
            let edge = px(1.).scale(scale);
            assert_eq!(
                head.bounds.left(),
                composer.left() + beside().scale(scale) + edge
            );
            let end = composer.right() - beside().scale(scale) - edge;
            match fits {
                true => assert_eq!(head.bounds.right(), end),
                false => assert!(head.bounds.right() > end, "it scrolls sideways"),
            }
        })
    };
    let composer = cx.find("chat.composer").unwrap().bounds();
    let pane = cx.find("chat").unwrap().bounds();
    assert_eq!(
        composer.left() - pane.left(),
        pane.right() - composer.right()
    );
    assert_eq!(composer.size.width, kit::tokens::width::input());
    assert_eq!(new_input.size.width, kit::tokens::width::input());
    let last_ix = items(cx).len() - 1;
    let last = cx.find(("chat.item", last_ix)).unwrap().bounds();
    assert!(last.bottom() <= composer.top());
    assert!(pane.bottom() - composer.bottom() < px(20.));
    let outgoing = cx.find(("chat.item", 0usize)).unwrap().bounds();
    assert_eq!(outgoing.right(), composer.right() - beside());
    assert!(
        outgoing.top() - pane.top() < px(40.),
        "a conversation starts at the top: {outgoing:?} in {pane:?}"
    );
    check_widths(cx, true);

    cx.simulate_resize(size(px(600.), px(900.)));
    wait_until(cx, |cx| {
        cx.find("chat")
            .is_some_and(|e| e.bounds().size.width < px(620.))
    });
    let composer = cx.find("chat.composer").unwrap().bounds();
    wait_until(cx, |cx| {
        cx.find(("chat.item", last_ix))
            .is_some_and(|e| e.bounds().bottom() <= composer.top())
    });
    check_widths(cx, false);
    for id in ["chat.agent", "chat.mode", "chat.send"] {
        let button = cx.find(id).unwrap();
        assert!(button.visible(), "{id}");
        assert!(button.bounds().right() <= composer.right(), "{id}");
    }
}

#[gpui_kit::test]
fn saving_the_current_chat_as_default_persists_its_choices(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    pick(cx, "chat.effort", "Low");
    wait_until(cx, |cx| label(cx, "chat.effort").as_deref() == Some("Low"));
    say(cx, "effort");
    wait_for_item(cx, "effort low");
    wait_for_item(cx, "sonnet · Low · Done in ");
    idle(cx);
    pick(cx, "chat.model", "opus");
    wait_until(cx, |cx| {
        label(cx, "chat.agent").is_some_and(|l| l.starts_with("opus"))
    });
    pick(cx, "chat.mode", "Plan");
    wait_until(cx, |cx| {
        label(cx, "chat.mode").as_deref() == Some("Plans first")
    });
    save_as_default(cx);
    wait_until(cx, |cx| {
        cx.settings(|s| {
            let preset = Preset::read(s);
            preset.provider == "claude"
                && preset.providers.get("claude").is_some_and(|c| {
                    (c.model.as_deref(), c.effort.as_deref(), c.mode.as_deref())
                        == (Some("opus"), Some("low"), Some("plan"))
                })
        })
    });
    assert_eq!(
        Preset::read(&detached_core::settings::Settings::load(
            &cx.sb.state.config_dir
        ))
        .providers["claude"]
            .model
            .as_deref(),
        Some("opus"),
    );
    assert!(
        items(cx)
            .iter()
            .any(|i| i.starts_with("sonnet · Low · Done in "))
    );
    new_chat(cx);
    say(cx, "model; effort");
    wait_for_item(cx, "opus plan");
    wait_for_item(cx, "effort low");
}

#[gpui_kit::test]
fn saving_a_blank_chat_as_default_drops_effort_the_model_does_not_support(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        warm(sb);
        Preset::save(&sb.state, |p| {
            p.choices(CLAUDE.id).effort = Some("high".into());
        })
        .unwrap();
    });
    assert_eq!(label(cx, "chat.agent").as_deref(), Some("Default model"));
    assert_eq!(label(cx, "chat.effort").as_deref(), Some("High"));
    pick(cx, "chat.model", "old");
    assert_eq!(label(cx, "chat.agent").as_deref(), Some("old"));
    assert!(cx.find("chat.effort").is_none());
    save_as_default(cx);
    wait_until(cx, |cx| {
        cx.settings(|s| Preset::read(s).providers[CLAUDE.id].model.as_deref() == Some("old"))
    });
    assert!(cx.settings(|s| Preset::read(s).providers[CLAUDE.id].effort.is_none()));
    cx.update(|_, cx| assert_eq!(kernel::session::all(cx).count(), 0));
}

#[gpui_kit::test]
fn new_chat_entries_use_the_preset_without_copying_the_current_chat(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        sb.state
            .set_block(
                chat_settings::BLOCK,
                json!({"providers": {
                    "claude": {"model": "opus", "effort": "high", "mode": "plan"}
                }}),
            )
            .unwrap();
    });
    let repo = cx.sb.solo().display().to_string();
    let new = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "agent.chat"));
    };
    let check = |cx: &mut VisualTestContext| {
        wait_for_item(cx, "opus plan");
        wait_for_item(cx, "effort high");
        wait_for_item(cx, "opus · High · Done in ");
        idle(cx);
    };
    new_chat(cx);
    let shown = cx.workspace(|w, cx| w.view(cx).shown().cloned());
    assert!(matches!(shown, Some(Doc::Chat { n: 0, .. })), "{shown:?}");
    say(cx, "model; effort");
    check(cx);
    pick(cx, "chat.model", "sonnet");
    wait_until(cx, |cx| {
        label(cx, "chat.agent").is_some_and(|l| l.starts_with("sonnet"))
    });
    new_chat(cx);
    say(cx, "model; effort");
    check(cx);
    new(cx);
    say(cx, "model; effort");
    check(cx);
    cx.update(|_, cx| chat::ask(repo.clone(), "model; effort".into(), cx));
    check(cx);
    assert_eq!(
        cx.workspace(|w, cx| w.view(cx).shown().cloned()),
        Some(Doc::Chat { repo, n: 3 })
    );
}

#[gpui_kit::test]
fn settings_chat_applies_to_an_untouched_blank_tab(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, warm);
    cx.update(|_, cx| detached_app::settings::open(cx, "chat"));
    choose(cx, "chat.defaults.claude.model", "opus");
    choose(cx, "chat.defaults.claude.effort", "High");
    cx.update(|w, cx| {
        w.within("chat.defaults.works")
            .click(("option", 1usize), cx)
    });
    wait_until(cx, |cx| {
        cx.settings(|s| {
            Preset::read(s)
                .providers
                .get("claude")
                .is_some_and(|c| c.mode.as_deref() == Some("ask"))
        })
    });
    cx.update(|_, cx| detached_app::settings::close(cx));
    wait_until(cx, |cx| {
        label(cx, "chat.agent").is_some_and(|l| l.starts_with("opus"))
    });
    cx.update(|_, cx| assert_eq!(kernel::session::all(cx).count(), 0));
    cx.click("chat.input");
    say(cx, "model; effort");
    wait_for_item(cx, "opus default");
    wait_for_item(cx, "effort high");
}

#[gpui_kit::test]
fn settings_chat_reports_an_empty_model_cache_and_keeps_the_saved_model(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let saved = json!({"providers": {"claude": {"model": "mine"}}});
        sb.state.set_block(chat_settings::BLOCK, saved).unwrap();
    });
    cx.update(|_, cx| detached_app::settings::open(cx, "chat"));
    settle(cx);
    let about = cx.update(|w, _| {
        let row = w.within("chat.defaults.claude.model.row");
        row.find("about").label().map(str::to_owned)
    });
    assert!(about.is_some_and(|l| l.contains("first mission")));
    let models = choices(cx, "chat.defaults.claude.model");
    assert_eq!(models, ["Default", "mine"], "the saved model stays");
}

#[gpui_kit::test]
fn settings_chat_only_saves_the_fields_edited_on_the_page(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    cx.update(|_, cx| detached_app::settings::open(cx, "chat"));
    Preset::save(&cx.sb.state, |preset| {
        let choices = preset.choices("claude");
        choices.model = Some("opus".into());
        choices.effort = Some("high".into());
        choices.mode = Some("auto".into());
    })
    .unwrap();
    cx.update(|w, cx| {
        w.within("chat.defaults.works")
            .click(("option", 1usize), cx)
    });
    wait_until(cx, |cx| {
        cx.settings(|s| {
            Preset::read(s)
                .providers
                .get("claude")
                .is_some_and(|choices| choices.mode.as_deref() == Some("ask"))
        })
    });
    let preset = Preset::read(&cx.sb.state.get_settings());
    let choices = &preset.providers["claude"];
    assert_eq!(choices.model.as_deref(), Some("opus"));
    assert_eq!(choices.effort.as_deref(), Some("high"));
}

#[gpui_kit::test]
fn a_preset_model_that_drops_auto_shows_and_saves_the_current_mode(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        sb.state
            .set_block(
                chat_settings::BLOCK,
                json!({"providers": {"claude": {"model": "old"}}}),
            )
            .unwrap();
    });
    say(cx, "model");
    wait_for_item(cx, "old default");
    idle(cx);
    assert_eq!(label(cx, "chat.mode").as_deref(), Some("Step by step"));
    save_as_default(cx);
    wait_until(cx, |cx| {
        cx.settings(|s| Preset::read(s).providers["claude"].mode.as_deref() == Some("ask"))
    });
}

#[gpui_kit::test]
fn a_new_chat_falls_back_silently_when_the_preset_is_unavailable(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        sb.state
            .set_block(
                chat_settings::BLOCK,
                json!({"providers": {
                    "claude": {"model": "not-offered", "effort": "not-supported"}
                }}),
            )
            .unwrap();
    });
    say(cx, "model; effort");
    wait_for_item(cx, "default auto");
    wait_for_item(cx, "sonnet · Done in ");
    assert!(
        items(cx)
            .iter()
            .all(|i| !i.contains("not-offered") && !i.contains("not-supported"))
    );
    assert_eq!(label(cx, "chat.agent").as_deref(), Some("Default model"));
}

#[gpui_kit::test]
fn slash_lists_the_last_session_s_commands_before_the_first_message(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        fake(sb, json!({"init_wait": "go"}));
        sb.state
            .env
            .write()
            .unwrap()
            .vars
            .push(("CODEX_HOME".into(), sb.path("codex").display().to_string()));
        sb.state
            .change_block::<Config>(BLOCK, |c| c.codex = true)
            .unwrap();
        sb.state
            .set_block(
                chat_settings::BLOCK,
                json!({"providers": {"codex": {"commands": [
                    {"name": "help", "description": "Show help", "hint": ""}
                ]}}}),
            )
            .unwrap();
    });
    cx.input("/");
    assert!(
        cx.find("chat.unlisted").is_some(),
        "no session has listed any"
    );
    cx.press("backspace");
    let solo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| {
        kernel::ui_state::set(
            "chat.commands",
            json!({
                (solo.clone()): [{"name": "old", "description": "Legacy", "hint": ""}],
                "unrelated repo": false
            }),
            cx,
        );
        let chat = chat::find(&solo, 0, cx).unwrap();
        assert_eq!(chat.read(cx).commands(cx).unwrap()[0].name, "old");
        let mut saved: serde_json::Value = kernel::ui_state::get("chat.commands", cx).unwrap();
        saved[format!("claude\0{solo}")] = json!([]);
        kernel::ui_state::set("chat.commands", saved, cx);
        assert_eq!(chat.read(cx).commands(cx), Some(vec![]));
    });
    std::fs::write(cx.sb.path("claude/go"), "").unwrap();
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    cx.update(|_, cx| {
        let saved: serde_json::Value = kernel::ui_state::get("chat.commands", cx).unwrap();
        assert_eq!(saved[format!("claude\0{solo}")][0]["name"], "review");
        assert_eq!(saved["unrelated repo"], false);
    });
    std::fs::remove_file(cx.sb.path("claude/go")).unwrap();
    new_chat(cx);
    cx.input("/rev");
    assert_eq!(
        label(cx, ("chat.suggest", 0usize)).as_deref(),
        Some("/review")
    );
    let home = cx.sb.path("codex");
    let codex = &detached_core::adapters::CODEX;
    cx.update(|_, cx| {
        let env = kernel::core(cx).env();
        assert_eq!(
            detached_core::proc::parent(&env)("CODEX_HOME"),
            Some(home.into_os_string())
        );
        let chat = chat::find(&solo, 1, cx).unwrap();
        chat.update(cx, |c, cx| c.set_provider(codex, cx));
        assert_eq!(chat.read(cx).provider.id, codex.id);
        assert_eq!(chat.read(cx).commands(cx).unwrap()[0].name, "help");
    });
    assert!(cx.find(("chat.suggest", 0usize)).is_none());
    assert_eq!(composer(cx).value(), Some("/rev"));
    std::fs::write(cx.sb.path("claude/go"), "").unwrap();
}

#[gpui_kit::test]
fn slash_hides_the_loading_hint_for_an_empty_provider_command_cache(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        fake(sb, json!({"init_wait": "go"}));
        sb.state
            .set_block(
                chat_settings::BLOCK,
                json!({"providers": {"claude": {"commands": []}}}),
            )
            .unwrap();
    });
    cx.input("/");
    assert!(cx.find("chat.unlisted").is_none());
    assert!(cx.find(("chat.suggest", 0usize)).is_none());
    std::fs::write(cx.sb.path("claude/go"), "").unwrap();
}

#[gpui_kit::test]
fn slash_suggests_commands_and_at_suggests_files(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    cx.input("/rev");
    assert_eq!(
        label(cx, ("chat.suggest", 0usize)).as_deref(),
        Some("/review")
    );
    cx.press("enter");
    assert!(cx.find(("chat.suggest", 0usize)).is_none());
    cx.input("see @READ");
    wait_until(cx, |cx| cx.find(("chat.suggest", 0usize)).is_some());
    assert_eq!(
        label(cx, ("chat.suggest", 0usize)).as_deref(),
        Some("README.md")
    );
    cx.press("tab");
    cx.press("enter");
    wait_for_item(cx, "said /review see @README.md");
}

#[gpui_kit::test]
fn a_suggestion_shows_its_whole_name_and_its_words_in_one_line(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    cx.simulate_resize(gpui_kit::size(px(800.), px(600.)));
    cx.input("/re");
    let name = "/release-notes-for-the-whole-workspace";
    let rows: Vec<_> = (0..2)
        .map(|i| cx.find(("chat.suggest", i as usize)).unwrap())
        .collect();
    assert_eq!(rows[1].label(), Some(name));
    assert_eq!(rows[0].bounds().size.height, rows[1].bounds().size.height);
    let about = "<pr> Reviews a change: - reads the whole of it - says what would break, with the line and a way to mend it";
    let drawn = cx.update(|w, _| {
        let all = texts(w);
        [name, about].map(|text| all.iter().find(|t| t.text() == text).unwrap().bounds())
    });
    assert!(drawn[0].size.width > px(200.), "the name is whole");
    assert!(
        drawn[1].right() <= rows[0].bounds().right(),
        "cut inside the row"
    );
    cx.input("lno");
    assert_eq!(
        cx.find(("chat.suggest", 0usize)).unwrap().label(),
        Some(name)
    );
}

#[gpui_kit::test]
fn stopping_a_chat_during_start_puts_its_message_before_new_text(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| fake(sb, json!({"init_wait": "go"})));
    say(cx, "hello");
    cx.input("morx");
    cx.press("shift-left");
    cx.press("secondary-.");
    wait_until(cx, |cx| {
        try_composer(cx).is_some_and(|c| c.value() == Some("hello\nmorx"))
    });
    cx.input("e");
    wait_until(cx, |cx| {
        try_composer(cx).is_some_and(|c| c.value() == Some("hello\nmore"))
    });
    assert_eq!(topic(cx), None);
    assert!(!items(cx).iter().any(|i| i.starts_with("You:")));

    std::fs::write(cx.sb.path("claude/go"), "").unwrap();
    cx.press("enter");
    wait_for_item(cx, "said hello\nmore");
    assert_eq!(
        items(cx).iter().filter(|i| i.starts_with("You:")).count(),
        1
    );
}

#[gpui_kit::test]
fn queued_messages_go_one_per_turn_in_order(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    queued_two(cx);
    assert_eq!(cx.find("chat.queue.0").unwrap().label(), Some("two"));
    assert_eq!(cx.find("chat.queue.1").unwrap().label(), Some("three"));
    assert_eq!(composer(cx).value(), Some(""));
    std::fs::write(cx.sb.path("claude/g1"), "").unwrap();
    wait_for_item(cx, "said three");
    let all = items(cx);
    let at = |t: &str| all.iter().position(|i| i.contains(t)).unwrap();
    assert!(at("said one") < at("said zero") && at("said zero") < at("said two"));
    assert!(at("said two") < at("said three"));
    assert!(cx.find("chat.queue.0").is_none());
}

#[gpui_kit::test]
fn queued_edits_and_removal_undo_preserve_the_composer(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    queued_two(cx);
    cx.click("chat.composer");
    cx.input("the next draft");
    cx.click("chat.queue.0");
    wait_until(cx, |cx| cx.find("chat.queue.editor").is_some());
    let numbers = cx.update(|w, _| {
        let all = texts(w);
        ["1", "2"].map(|n| all.iter().any(|t| t.text() == n))
    });
    assert_eq!(numbers, [true, true], "the one after it keeps its number");
    cx.click("chat.queue.cancel");
    cx.click("chat.queue.1");
    wait_until(cx, |cx| cx.find("chat.queue.editor").is_some());
    cx.input(" cancelled edit");
    assert_eq!(composer(cx).value(), Some("the next draft"));
    cx.click("chat.queue.cancel");
    assert_eq!(cx.find("chat.queue.0").unwrap().label(), Some("two"));
    assert_eq!(cx.find("chat.queue.1").unwrap().label(), Some("three"));
    cx.click("chat.queue.1");
    cx.press("secondary-a");
    cx.input("edited three");
    cx.click("chat.queue.save");
    assert_eq!(composer(cx).value(), Some("the next draft"));
    cx.click("chat.queue.0.remove");
    assert_eq!(
        cx.find("chat.queue.0").unwrap().label(),
        Some("edited three")
    );
    assert!(cx.find("chat.queue.1").is_none());
    let undo = cx.update(|w, cx| {
        use gpui_kit::test::TestQueryExt as _;
        w.render_frame(cx);
        let button = w.find_by_label("Undo");
        assert_eq!(button.role(), Some(Role::Button));
        button.path().last().unwrap().clone()
    });
    cx.click(undo);
    assert_eq!(cx.find("chat.queue.0").unwrap().label(), Some("two"));
    assert_eq!(
        cx.find("chat.queue.1").unwrap().label(),
        Some("edited three")
    );
    std::fs::write(cx.sb.path("claude/g1"), "").unwrap();
    let two = index_of(cx, "said two");
    assert!(two < index_of(cx, "said edited three"));
    assert_eq!(composer(cx).value(), Some("the next draft"));
}

#[gpui_kit::test]
fn stop_says_so_at_once_and_a_deaf_agent_loses_its_process_not_its_chat(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "hang");
    wait_until(cx, |cx| {
        label(cx, "chat.working").as_deref() == Some("Thinking")
    });
    cx.click("chat.stop");
    assert_eq!(label(cx, "chat.working").as_deref(), Some("Stopping…"));
    let stop = cx.find("chat.stop").unwrap();
    assert_eq!(
        (stop.label(), stop.disabled()),
        (Some("Stopping…"), Some(true))
    );
    cx.executor().advance_clock(Duration::from_secs(5));
    idle(cx);
    assert!(cx.find("chat.working").is_none());
    index_of(cx, "did not stop, so its process was ended");
    assert!(cx.find("chat.cut").is_none());
    say(cx, "pong");
    index_of(cx, "said pong");
}

#[gpui_kit::test]
fn stop_puts_the_queued_messages_back_into_the_input(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    queued_two(cx);
    cx.click("chat.stop");
    wait_until(cx, |cx| {
        try_composer(cx).is_some_and(|c| c.value() == Some("two\n\nthree"))
    });
    idle(cx);
    assert!(cx.find("chat.queue.0").is_none());
    assert!(!items(cx).iter().any(|i| i.contains("said two")));
    cx.input(" more");
    assert_eq!(composer(cx).value(), Some("two\n\nthree more"));
}

#[gpui_kit::test]
fn a_failed_start_restores_the_prompt_without_taking_focus(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        fake(sb, json!({"init_wait": "go", "init_exit": true}))
    });
    say(cx, "hello");
    cx.click("chat.mode");
    let focus = cx.update(|w, cx| w.focused(cx)).unwrap();
    assert_eq!(composer(cx).focused(), Some(false));
    assert_eq!(composer(cx).value(), Some(""));

    std::fs::write(cx.sb.path("claude/go"), "").unwrap();
    wait_until(cx, |cx| {
        try_composer(cx).is_some_and(|c| c.value() == Some("hello"))
    });
    assert_eq!(cx.update(|w, cx| w.focused(cx)), Some(focus));
}

#[gpui_kit::test]
fn a_failed_start_keeps_file_completion_on_the_right_word(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        fake(sb, json!({"init_wait": "go", "init_exit": true}))
    });
    say(cx, "hello");
    cx.input("@READ");
    let ready = |cx: &mut VisualTestContext| {
        label(cx, ("chat.suggest", 0usize)).as_deref() == Some("README.md")
    };
    wait_until(cx, ready);
    std::fs::write(cx.sb.path("claude/go"), "").unwrap();
    wait_until(cx, |cx| {
        try_composer(cx).is_some_and(|c| c.value() == Some("hello\n@READ")) && ready(cx)
    });
    cx.press("tab");
    assert_eq!(composer(cx).value(), Some("hello\n@README.md "));
}

#[gpui_kit::test]
fn opening_past_conversations_keeps_the_recovered_draft_in_its_chat(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        fake(sb, json!({"init_wait": "go"}));
        past(sb, &sb.solo(), "recent", "Most recent", 60);
        past(sb, &sb.solo(), "older", "Older", 120);
    });
    let repo = cx.sb.solo().display().to_string();
    let original = Doc::Chat {
        repo: repo.clone(),
        n: 0,
    };
    say(cx, "hello");
    cx.click("chat.stop");
    wait_until(cx, |cx| {
        try_composer(cx).is_some_and(|c| c.value() == Some("hello"))
    });
    assert_eq!(topic(cx), None);
    std::fs::write(cx.sb.path("claude/go"), "").unwrap();

    wait_until(cx, |cx| {
        label(cx, ("chat.past", 0usize)).as_deref() == Some("Most recent")
    });
    cx.click(("chat.past", 0usize));
    wait_for_item(cx, "fixed");
    assert_eq!(composer(cx).value(), Some(""));
    cx.workspace(|w, cx| w.show(original.clone(), cx));
    assert_eq!(composer(cx).value(), Some("hello"));

    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "session.switch"));
    cx.input("Older");
    wait_until(cx, |cx| {
        label(cx, ("palette.row", 0usize)).as_deref() == Some("Older")
    });
    cx.press("enter");
    wait_for_item(cx, "fixed");
    assert_eq!(composer(cx).value(), Some(""));
    cx.workspace(|w, cx| w.show(original.clone(), cx));
    assert_eq!(composer(cx).value(), Some("hello"));

    cx.click("chat.input");
    cx.press("secondary-a");
    cx.press("backspace");
    assert_eq!(composer(cx).value(), Some(""));
    new_chat(cx);
    assert_eq!(
        cx.workspace(|w, cx| w.view(cx).shown().cloned()),
        Some(original)
    );
}

#[gpui_kit::test]
fn how_full_the_context_is_always_stands_in_the_box(cx: &mut TestAppContext) {
    let context = |used| {
        json!({"context": {
            "totalTokens": used,
            "maxTokens": 200000,
            "categories": [{"name": "Messages", "tokens": used}]
        }})
    };
    let cx = &mut open_seeded(cx, |sb| fake(sb, context(30000)));
    assert_eq!(label(cx, "chat.context").as_deref(), Some("Context"));
    say(cx, "hello");
    wait_until(cx, |cx| within(cx, "chat.context") == "15%");
    fake(&cx.sb, context(164000));
    new_chat(cx);
    say(cx, "hello");
    wait_until(cx, |cx| within(cx, "chat.context") == "82%");
    idle(cx);

    let conversation = id(cx, 1);
    let repo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| {
        let chat = chat::find(&repo, 1, cx).unwrap();
        chat.update(cx, |c, cx| c.end(cx));
        chat::resume(repo, &CLAUDE, conversation, cx);
    });
    // Before a new agent has said anything.
    wait_until(cx, |cx| within(cx, "chat.context") == "82%");
}

#[gpui_kit::test]
fn stop_by_keys_and_the_keys_of_a_queued_message(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    assert_eq!(label(cx, "chat.send").as_deref(), Some("Send"));

    say(cx, "one; wait g1");
    wait_for_item(cx, "said one");
    give(cx, "zero");
    assert!(cx.find("chat.queue.steering").is_some());

    say(cx, "two");
    wait_until(cx, |cx| cx.find("chat.queue.0").is_some());

    cx.click("chat.queue.0");
    wait_until(cx, |cx| cx.find("chat.queue.editor").is_some());
    cx.press("secondary-a");
    cx.input("two via enter");
    cx.press("enter");
    wait_until(cx, |cx| cx.find("chat.queue.editor").is_none());
    assert_eq!(label(cx, "chat.queue.0").as_deref(), Some("two via enter"));

    cx.click("chat.queue.0");
    wait_until(cx, |cx| cx.find("chat.queue.editor").is_some());
    cx.press("secondary-a");
    cx.input("two via cmd-enter");
    cx.press("shift-enter");
    cx.input("second line");
    assert!(
        cx.find("chat.queue.editor").is_some(),
        "Shift+Enter inserts a newline without saving the queued edit"
    );
    cx.press("secondary-enter");
    wait_until(cx, |cx| cx.find("chat.queue.editor").is_none());
    assert_eq!(
        label(cx, "chat.queue.0").as_deref(),
        Some("two via cmd-enter")
    );
    let solo = cx.sb.solo().display().to_string();
    let saved = cx.update(|_, cx| {
        chat::find(&solo, 0, cx)
            .unwrap()
            .read(cx)
            .current()
            .unwrap()
            .read(cx)
            .queue[0]
            .prompt
            .text
            .clone()
    });
    assert_eq!(saved, "two via cmd-enter\nsecond line");

    cx.click("chat.composer");
    cx.input("keep me");
    cx.press("escape");
    assert!(
        cx.find("chat.working").is_some(),
        "non-empty composer does not stop on Escape"
    );

    cx.press("secondary-a");
    cx.press("backspace");
    assert!(cx.find("chat.workers.open").is_none());
    assert!(cx.find("chat.workers").is_none());

    cx.click("chat.composer");
    cx.press("escape");
    idle(cx);
    // What waited comes back to the box.
    wait_until(cx, |cx| {
        composer(cx).value() == Some("two via cmd-enter\nsecond line")
    });

    cx.press("secondary-a");
    cx.press("backspace");
    // With text in the box Send stands where Stop was, so only an empty one says that the turn ended.
    idle(cx);
    say(cx, HANG);
    working(cx);
    cx.input("draft stays");
    cx.press("secondary-.");
    idle(cx);
    assert_eq!(composer(cx).value(), Some("draft stays"));
}

#[gpui_kit::test]
fn active_turn_typing_waiting_and_latest_pill_do_not_shift_composer_or_transcript(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_seeded(cx, step_by_step);
    cx.simulate_resize(size(px(1400.), px(900.)));
    send_script(cx, &format!("say {}last", "line\n".repeat(60)));
    wait_for_item(cx, "last");
    idle(cx);

    let send_idle = cx.find("chat.send").unwrap().bounds();
    let items_idle = cx.find("chat.items").unwrap().bounds();
    let composer_idle = cx.find("chat.composer").unwrap().bounds();

    cx.update(|w, cx| {
        w.scroll(
            "chat.items",
            ScrollDelta::Pixels(point(px(0.), px(4000.))),
            cx,
        );
    });
    wait_until(cx, |cx| cx.find("chat.latest").is_some());
    let latest_idle = cx.find("chat.latest").unwrap().bounds();
    assert_eq!(label(cx, "chat.latest").as_deref(), Some("Latest"));

    // Start an active turn: transcript bottom, composer top, and latest pill stay still.
    say(cx, "one; wait g1");
    wait_for_item(cx, "said one");
    wait_until(cx, |cx| cx.find("chat.stop").is_some());
    cx.update(|w, cx| {
        w.scroll(
            "chat.items",
            ScrollDelta::Pixels(point(px(0.), px(4000.))),
            cx,
        );
    });
    wait_until(cx, |cx| cx.find("chat.latest").is_some());
    let items_busy = cx.find("chat.items").unwrap().bounds();
    let composer_busy = cx.find("chat.composer").unwrap().bounds();
    let latest_busy = cx.find("chat.latest").unwrap().bounds();
    assert_eq!(items_busy.bottom(), items_idle.bottom());
    assert_eq!(composer_busy.top(), composer_idle.top());
    assert_eq!(label(cx, "chat.latest").as_deref(), Some("Latest"));
    assert_eq!(latest_busy.top(), latest_idle.top());
    assert_eq!(latest_busy.bottom(), latest_idle.bottom());
    assert_eq!(latest_busy.size.width, latest_idle.size.width);

    // Stop becomes Send in its place at the first letter.
    let (stop, agent) = (
        cx.find("chat.stop").unwrap().bounds(),
        cx.find("chat.agent").unwrap().bounds(),
    );
    assert!(cx.find("chat.send").is_none());
    assert_eq!(stop.size, send_idle.size);
    cx.input("a");
    assert!(cx.find("chat.stop").is_none());
    assert_eq!(cx.find("chat.send").unwrap().bounds(), stop);
    assert_eq!(cx.find("chat.agent").unwrap().bounds(), agent);
    cx.press("backspace");
    cx.click("chat.stop");
    idle(cx);

    // An ask says itself that it waits: no status line under it.
    cx.click("chat.composer");
    cx.press("secondary-a");
    cx.press("backspace");
    say(cx, ASK);
    wait_for_item(cx, "waiting");
    assert!(cx.find("chat.working").is_none());
    assert_eq!(
        cx.find("chat.items").unwrap().bounds().bottom(),
        items_idle.bottom()
    );
    cx.click("chat.stop");
    idle(cx);
}

#[gpui_kit::test]
fn idle_chat_omits_footer_gap_and_the_working_line_follows_the_last_message(
    cx: &mut TestAppContext,
) {
    let cx = &mut open(cx);
    cx.simulate_resize(size(px(1400.), px(900.)));
    send_script(cx, &format!("say {}last", "line\n".repeat(60)));
    wait_for_item(cx, "last");
    idle(cx);

    // No always-on workers header above chat.items and no empty footer stack above composer.
    let chat_bounds = cx.find("chat").unwrap().bounds();
    let items_bounds = cx.find("chat.items").unwrap().bounds();
    let composer_bounds = cx.find("chat.composer").unwrap().bounds();
    let input_bounds = cx.find("chat.input").unwrap().bounds();
    assert!(
        (items_bounds.top() - chat_bounds.top()).abs() <= px(1.),
        "transcript starts at top of chat panel without workers header: {items_bounds:?} vs {chat_bounds:?}"
    );
    assert!(cx.find("chat.working").is_none());
    assert!(
        cx.find("chat.composer.stack").is_none(),
        "idle chat omits empty footer stack"
    );
    assert!(
        input_bounds.top() - items_bounds.bottom() <= kit::tokens::space::SM + px(1.),
        "no idle footer gap above composer: {items_bounds:?} vs {input_bounds:?}"
    );

    say(cx, HANG);
    working(cx);
    let last_idx = items(cx).len() - 1;
    let last_bounds = cx.find(("chat.item", last_idx)).unwrap().bounds();
    let working_bounds = cx.find("chat.working").unwrap().bounds();
    let items_busy = cx.find("chat.items").unwrap().bounds();
    let composer_busy = cx.find("chat.composer").unwrap().bounds();
    assert_eq!(items_busy.bottom(), items_bounds.bottom());
    assert_eq!(composer_busy.top(), composer_bounds.top());
    assert!(
        working_bounds.top() >= items_busy.top() && working_bounds.bottom() <= items_busy.bottom(),
        "the working line sits inside chat.items: {working_bounds:?} vs {items_busy:?}"
    );
    assert!(
        last_bounds.bottom() <= working_bounds.top(),
        "the working line sits under the last message: {last_bounds:?} vs {working_bounds:?}"
    );

    // The removed-queue toast leaves the working line readable.
    give(cx, "steer");
    wait_until(cx, |cx| cx.find("chat.queue.steering").is_some());
    say(cx, "queued");
    wait_until(cx, |cx| cx.find("chat.queue.0").is_some());
    cx.click("chat.queue.0.remove");
    wait_until(cx, |cx| cx.find("chat.queue.removed").is_some());
    let working_with_toast = cx.find("chat.working").unwrap().bounds();
    let toast_bounds = cx.find("chat.queue.removed").unwrap().bounds();
    assert!(
        working_with_toast.bottom() <= toast_bounds.top(),
        "the working line clears the removed-queue toast: {working_with_toast:?} vs {toast_bounds:?}"
    );

    cx.click("chat.stop");
    idle(cx);
}

#[gpui_kit::test]
fn a_mission_s_agent_menu_leaves_workers_to_the_action(cx: &mut TestAppContext) {
    let mut session = String::new();
    let cx = &mut open_seeded(cx, |sb| {
        let checkout = sb.root().join("topic-worktree").display().to_string();
        sb.git(&sb.solo(), &["worktree", "add", "-b", "topic", &checkout]);
        let workspace = &sb.state.get_settings().workspaces[0].id;
        session = detached_core::sessions::adopt(&sb.state, workspace, "Topic", &[checkout])
            .unwrap()
            .id;
    });
    cx.click(SharedString::from(format!("sessions.row.{session}")));
    new_chat(cx);
    cx.click("chat.agent");
    assert!(cx.find("chat.workers").is_none());
    cx.press("escape");
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "chat.workers"));
    wait_until(cx, |cx| cx.find("tab.team").is_some());
}

#[gpui_kit::test]
fn twenty_five_models_keep_composer_menus_without_scroll_and_effort_takes_two_clicks(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_seeded(cx, |sb| {
        Preset::save(&sb.state, |preset| {
            let claude = preset.choices("claude");
            claude.models = [
                ("opus", "Opus", 4),
                ("sonnet", "Sonnet", 4),
                ("haiku", "Haiku", 3),
                ("nova", "Nova", 2),
                ("spark", "Spark", 1),
            ]
            .into_iter()
            .flat_map(|(fam, title, major)| {
                (1..=5).map(move |minor| Model {
                    value: format!("claude-{fam}-{major}-{minor}"),
                    label: format!("{title} {major}.{minor}"),
                    auto: true,
                    efforts: vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()],
                    ..Model::default()
                })
            })
            .collect();
            claude.model = Some("claude-opus-4-5".into());
            claude.effort = Some("high".into());
        })
        .unwrap();
    });
    assert_eq!(label(cx, "chat.agent").as_deref(), Some("Opus 4.5"));
    assert_eq!(label(cx, "chat.effort").as_deref(), Some("High"));

    // Picking an effort takes two clicks, and its menu does not scroll.
    cx.click("chat.effort");
    assert!(cx.find("find").is_none());
    assert!(cx.find(("menu", 0usize)).unwrap().bounds().size.height < kit::tokens::height::menu());
    cx.click("chat.effort.low");
    assert_eq!(label(cx, "chat.effort").as_deref(), Some("Low"));

    // The way-to-work menu does not scroll either.
    cx.click("chat.mode");
    assert!(cx.find(("menu", 0usize)).unwrap().bounds().size.height < kit::tokens::height::menu());
    cx.press("escape");

    // The model menu shows only the newest of each family, Older models, and Agent, without scroll.
    cx.click("chat.agent");
    assert!(cx.find("find").is_none());
    assert!(cx.find(("menu", 0usize)).unwrap().bounds().size.height < kit::tokens::height::menu());
    for newest in [
        "chat.model.claude-opus-4-5",
        "chat.model.claude-sonnet-4-5",
        "chat.model.claude-haiku-3-5",
        "chat.model.claude-nova-2-5",
        "chat.model.claude-spark-1-5",
    ] {
        assert!(cx.find(newest).is_some(), "missing {newest}");
    }
    assert!(cx.find("chat.model.claude-opus-4-2").is_none());
    let older = cx.find("chat.models.older").unwrap().bounds();
    let provider = cx.find("chat.provider").unwrap().bounds();
    assert!(provider.top() > older.bottom(), "Agent is the last row");

    // Older models opens a searchable submenu; picking one remembers it in the main menu.
    cx.click("chat.models.older");
    assert!(cx.find(("find", 1usize)).is_some());
    cx.input("Opus 4.2");
    assert!(cx.find("chat.older.claude-opus-4-2").is_some());
    assert!(cx.find("chat.older.claude-spark-1-1").is_none());
    cx.press("enter");
    assert_eq!(label(cx, "chat.agent").as_deref(), Some("Opus 4.2"));
    cx.update(|_, cx| {
        let recent: Vec<String> = kernel::ui_state::get("chat.models.claude", cx).unwrap();
        assert_eq!(recent, ["claude-opus-4-2"]);
    });

    cx.click("chat.agent");
    assert!(cx.find("chat.model.claude-opus-4-2").is_some());
    assert!(cx.find(("menu", 0usize)).unwrap().bounds().size.height < kit::tokens::height::menu());
    cx.press("escape");
}
