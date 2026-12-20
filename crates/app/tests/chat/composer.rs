//! Chat composer bar, pickers, presets, completions, queues, and layout tests.

use super::*;

#[gpui_kit::test]
fn the_bar_shows_the_cached_plan_and_live_limits_after_send(cx: &mut TestAppContext) {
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
    wait_until(cx, |cx| {
        label(cx, "chat.provider").as_deref() == Some("Claude Pro")
    });
    assert!(cx.find("chat.limit.Week").is_none());
    say(cx, "hello");
    std::fs::write(cx.sb.path("claude/go"), "").unwrap();
    wait_until(cx, |cx| {
        cx.settings(|s| {
            let preset = Preset::read(s);
            preset.providers["claude"]
                .account
                .as_ref()
                .is_some_and(|a| a.plan == "Claude Max")
        })
    });
    wait_for_item(cx, "said hello");
    idle(cx);
    // Locked provider leaves the bar; healthy limits stay in More and the left rail.
    assert!(cx.find("chat.provider").is_none());
    assert!(cx.find("chat.limit.Week").is_none());
    assert!(cx.find("chat.limit.5h").is_none());
    cx.click("chat.more");
    wait_until(cx, |cx| label(cx, "chat.limit.Week").is_some());
    assert_eq!(
        label(cx, "chat.more.provider").as_deref(),
        Some("Claude Max")
    );
    assert_eq!(label(cx, "chat.limit.5h").as_deref(), Some("5h 66% left"));
    assert!(description(cx, "chat.limit.5h").is_some_and(|tip| tip.contains("Resets in")));
    assert_eq!(
        label(cx, "chat.limit.Week").as_deref(),
        Some("Week 83% left")
    );
    assert!(description(cx, "chat.limit.Week").is_some_and(|tip| tip.contains("Resets in")));
    let fill = cx.update(|w, _| {
        w.within("chat.limit.Week")
            .find("chat.meter.fill")
            .bounds()
            .size
            .width
    });
    assert!(
        (fill - px(48. * 0.83)).abs() < px(1.),
        "fill width: {fill:?}"
    );
    cx.press("escape");
    cx.click("chat.send");

    // Low limits (<= 10% left) surface inline in the bar and move into More when narrow.
    let low_limits = json!({
        "five_hour": {"utilization": 92, "resets_at": "2099-01-01T00:00:00Z"},
        "seven_day": {"utilization": 94, "resets_at": "2099-01-03T00:00:00Z"},
    });
    fake(
        &cx.sb,
        json!({"account": {"subscriptionType": "max"}, "rate_limits": low_limits}),
    );
    new_chat(cx);
    say(cx, "low");
    wait_for_item(cx, "said low");
    idle(cx);
    wait_until(cx, |cx| label(cx, "chat.limit.Week").is_some());
    let track = cx.update(|w, _| w.within("chat.limit.Week").try_find("chat.meter.fill"));
    assert!(track.is_none(), "the bar's Week is text alone");
    assert_eq!(label(cx, "chat.limit.5h").as_deref(), Some("5h 8% left"));
    cx.click("chat.more");
    assert!(description(cx, "chat.more.limit.5h").is_some_and(|tip| tip.contains("Resets in")));
    assert!(description(cx, "chat.more.limit.Week").is_some_and(|tip| tip.contains("Resets in")));
    cx.press("escape");

    cx.simulate_resize(size(px(580.), px(900.)));
    wait_until(cx, |cx| cx.find("chat.limit.Week").is_none());
    assert!(cx.find("chat.limit.5h").is_none());
    assert!(cx.find("chat.model").is_some());
    cx.click("chat.more");
    assert_eq!(label(cx, "chat.limit.5h").as_deref(), Some("5h 8% left"));
    assert_eq!(
        label(cx, "chat.limit.Week").as_deref(),
        Some("Week 6% left")
    );
    cx.press("escape");
    cx.click("chat.send");

    // A different account has no windows until it reports them.
    for fake_json in [
        json!({"account": {"subscriptionType": "pro"}, "rate_limits": null}),
        json!({"account": {"subscriptionType": "team"}, "lacks": ["get_usage"]}),
    ] {
        fake(&cx.sb, fake_json);
        new_chat(cx);
        say(cx, "hello");
        wait_for_item(cx, "said hello");
        idle(cx);
        cx.click("chat.more");
        assert!(cx.find("chat.limit.5h").is_none());
        assert!(cx.find("chat.limit.Week").is_none());
        assert!(cx.find("chat.more.limit.Week").is_none());
        cx.press("escape");
        cx.click("chat.send");
    }
}

#[gpui_kit::test]
fn the_provider_menu_is_anchored_lists_disabled_agents_and_locks_after_send(
    cx: &mut TestAppContext,
) {
    let cx = &mut open(cx);
    cx.click("chat.provider.pick");
    wait_until(cx, |cx| {
        description(cx, ("chat.agent", 0usize)).as_deref() == Some("Logged in")
    });
    let menu = cx.find("chat.provider.options").unwrap().bounds();
    let trigger = cx.find("chat.provider.pick").unwrap().bounds();
    assert!(menu.bottom() <= trigger.top());
    assert_eq!(
        cx.find(("chat.agent", 0usize)).unwrap().selected(),
        Some(true)
    );
    assert_eq!(
        description(cx, ("chat.agent", 1usize)).as_deref(),
        Some("Off")
    );
    assert_eq!(
        cx.find(("chat.agent", 1usize)).unwrap().disabled(),
        Some(true)
    );
    cx.press("escape");
    assert!(cx.find("chat.provider.options").is_none());
    cx.press("enter");
    cx.press("down");
    cx.press("enter");
    wait_until(cx, |cx| cx.find("settings.agents").is_some());
    cx.update(|_, cx| detached_app::settings::close(cx));
    cx.click("chat.provider.pick");
    cx.press("enter");
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    assert!(cx.find("chat.provider.pick").is_none());
    assert!(cx.find("chat.name").is_none());
    cx.update(|w, cx| w.hover("chat.model", cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            texts(w)
                .iter()
                .any(|t| t.visible() && t.text().contains(CLAUDE.name)),
            "locked provider stays in model tooltip"
        );
    });
}

#[gpui_kit::test]
fn the_pickers_are_titled_and_send_stays_in_the_card_at_any_width(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        warm(sb);
        let limits = json!({"seven_day": {"utilization": 92}});
        fake(sb, json!({"rate_limits": limits}));
    });
    cx.simulate_resize(size(px(1400.), px(900.)));
    for (id, title, value) in [
        ("chat.model", "Model", "Default"),
        ("chat.effort", "Effort", "Default"),
        ("chat.mode", "Permissions", "Auto"),
    ] {
        assert_eq!(label(cx, id).as_deref(), Some(title));
        assert_eq!(description(cx, id).as_deref(), Some(value), "{id}");
    }
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    for (width, week, model) in [
        (1400., true, true),
        (580., false, true),
        (480., false, false),
    ] {
        cx.simulate_resize(size(px(width), px(900.)));
        wait_until(cx, |cx| {
            cx.find("chat.limit.Week").is_some() == week && cx.find("chat.model").is_some() == model
        });
        let bounds = |cx: &mut VisualTestContext, id| cx.find(id).unwrap().bounds();
        let (more, send) = (bounds(cx, "chat.more"), bounds(cx, "chat.send"));
        assert!(more.right() <= send.left(), "{width}");
        assert!(
            send.right() <= bounds(cx, "chat.composer").right(),
            "{width}"
        );
    }
}

#[gpui_kit::test]
fn the_composer_stays_with_its_content_in_empty_and_active_chats(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    cx.simulate_resize(size(px(2000.), px(900.)));
    wait_until(cx, |cx| {
        cx.find("chat")
            .is_some_and(|e| e.bounds().size.width > px(1400.))
    });
    let pane = cx.find("chat").unwrap().bounds();
    let new_input = cx.find("chat.composer").unwrap().bounds();
    let hint = cx.find("chat.empty").unwrap().bounds();
    assert!(pane.bottom() - new_input.bottom() < px(20.));
    assert!(hint.bottom() <= new_input.top() && new_input.top() - hint.bottom() < px(64.));
    assert_eq!(label(cx, "chat.checkout").as_deref(), Some("solo"));
    let prose = "The checkout is ready to review. ".repeat(8);
    let prose = prose.trim_end();
    let headings = "Checkout | Branch | Change | Scope | Status | Notes | Owner | Reviewed";
    let table = format!("| {headings} |\n|{}\n| {headings} |", " --- |".repeat(8));
    let reply = format!("{prose}\n\n{table}");
    say(cx, &format!("say {reply}"));
    wait_until(cx, |cx| items(cx).iter().any(|item| item == &reply));
    idle(cx);
    let row = items(cx).iter().position(|item| item == &reply).unwrap();

    let check_widths = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            let composer = w.find("chat.composer").bounds();
            let row = ("chat.item", row).into();
            let drawn = texts(w);
            let mut reply = drawn.iter().filter(|t| t.path().contains(&row));
            let paragraph = reply.find(|t| t.text() == prose).unwrap().bounds();
            assert_eq!(paragraph.left(), composer.left());
            assert!(paragraph.right() <= (composer.left() + PROSE).min(composer.right()));

            let heading = reply.find(|t| t.text() == "Checkout").unwrap().bounds();
            let scale = w.scale_factor();
            let heading = heading.scale(scale);
            let composer = composer.scale(scale);
            let table = w
                .painted_quads()
                .into_iter()
                .find(|q| {
                    q.border_color == ui::theme(cx).line
                        && q.border_widths.left.as_f32() > 0.
                        && q.border_widths.right.as_f32() > 0.
                        && q.bounds.top() <= heading.top()
                        && q.bounds.bottom() >= heading.bottom()
                        && q.bounds.left() == composer.left()
                })
                .unwrap();
            assert_eq!(table.bounds.right(), composer.right());
        })
    };
    let composer = cx.find("chat.composer").unwrap().bounds();
    let pane = cx.find("chat").unwrap().bounds();
    assert_eq!(
        composer.left() - pane.left(),
        pane.right() - composer.right()
    );
    assert_eq!(composer.size.width, CONVERSATION);
    assert_eq!(new_input.size.width, CONVERSATION);
    assert_eq!(composer.bottom(), new_input.bottom());
    let last_ix = items(cx).len() - 1;
    let last = cx.find(("chat.item", last_ix)).unwrap().bounds();
    assert!(last.bottom() <= composer.top() && composer.top() - last.bottom() < px(96.));
    assert!(pane.bottom() - composer.bottom() < px(20.));
    let outgoing = cx.find(("chat.item", 0usize)).unwrap().bounds();
    assert_eq!(outgoing.right(), composer.right());
    check_widths(cx);

    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "pane.splitRight"));
    cx.simulate_resize(size(px(740.), px(900.)));
    wait_until(cx, |cx| {
        cx.find("chat")
            .is_some_and(|e| e.bounds().size.width < px(380.))
    });
    let composer = cx.find("chat.composer").unwrap().bounds();
    wait_until(cx, |cx| {
        cx.find(("chat.item", last_ix))
            .is_some_and(|e| e.bounds().bottom() <= composer.top())
    });
    check_widths(cx);
    for id in ["chat.mode", "chat.more", "chat.send"] {
        let button = cx.find(id).unwrap();
        assert!(button.visible(), "{id}");
        assert!(button.bounds().right() <= composer.right(), "{id}");
    }
}

#[gpui_kit::test]
fn a_narrow_composer_moves_model_and_effort_into_more(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, warm);
    cx.simulate_resize(size(px(1400.), px(900.)));
    wait_until(cx, |cx| cx.find("chat.model").is_some());
    cx.simulate_resize(size(px(700.), px(800.)));
    settle(cx);
    assert!(
        cx.find("chat.model").is_some(),
        "compact composer keeps Model inline at 700px"
    );
    cx.simulate_resize(size(px(560.), px(800.)));
    wait_until(cx, |cx| cx.find("chat.model").is_none());
    for id in ["chat.provider.pick", "chat.mode", "chat.send"] {
        assert!(cx.find(id).unwrap().visible(), "{id}");
    }
    cx.click("chat.more");
    wait_until(cx, |cx| {
        menu_item(cx, "sonnet").is_some() && menu_item(cx, "High").is_some()
    });
    assert!(cx.find("chat.model").is_none());
    assert!(cx.find("chat.effort").is_none());
    cx.press("escape");
    cx.simulate_resize(size(px(1400.), px(900.)));
    wait_until(cx, |cx| {
        cx.find("chat.model").is_some() && cx.find("chat.effort").is_some()
    });
}

#[gpui_kit::test]
fn saving_the_current_chat_as_default_persists_its_choices(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    pick(cx, "chat.effort", "Low");
    wait_until(cx, |cx| {
        cx.find("chat.effort")
            .and_then(|e| e.description().map(String::from))
            == Some("Low".into())
    });
    say(cx, "effort");
    wait_for_item(cx, "effort low");
    wait_for_item(cx, "sonnet · Low · Done in ");
    idle(cx);
    pick(cx, "chat.model", "opus");
    wait_until(cx, |cx| {
        description(cx, "chat.model").as_deref() == Some("opus")
    });
    pick(cx, "chat.mode", "Plan");
    wait_until(cx, |cx| {
        description(cx, "chat.mode").as_deref() == Some("Plan")
    });
    pick(cx, "chat.more", "Save as default");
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
    assert_eq!(description(cx, "chat.effort").as_deref(), Some("High"));
    pick(cx, "chat.model", "old (no auto)");
    assert!(cx.find("chat.effort").is_none());
    pick(cx, "chat.more", "Save as default");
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
    assert!(cx.find("doc.chat").is_some());
    assert!(cx.find("doc.chat.1").is_none());
    say(cx, "model; effort");
    check(cx);
    pick(cx, "chat.model", "sonnet");
    wait_until(cx, |cx| {
        description(cx, "chat.model").as_deref() == Some("sonnet")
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
        cx.workspace(|w, _| w.shown().cloned()),
        Some(Doc::Chat { repo, n: 3 })
    );
}

#[gpui_kit::test]
fn settings_chat_applies_to_an_untouched_blank_tab(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, warm);
    cx.update(|_, cx| detached_app::settings::open(cx, "chat"));
    for (field, option) in [
        ("chat.defaults.claude.model", "option:opus"),
        ("chat.defaults.claude.effort", "option:High"),
        ("chat.defaults.claude.mode", "option:Plan"),
    ] {
        cx.click(field);
        cx.click(option);
    }
    cx.click("chat.defaults.save");
    wait_until(cx, |cx| {
        cx.settings(|s| {
            Preset::read(s)
                .providers
                .get("claude")
                .is_some_and(|c| c.mode.as_deref() == Some("plan"))
        })
    });
    cx.update(|_, cx| detached_app::settings::close(cx));
    wait_until(cx, |cx| {
        description(cx, "chat.model").as_deref() == Some("opus")
    });
    cx.update(|_, cx| assert_eq!(kernel::session::all(cx).count(), 0));
    assert!(cx.find("doc.chat.1").is_none());
    cx.click("chat.input");
    say(cx, "model; effort");
    wait_for_item(cx, "opus plan");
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
    assert!(cx.find("chat.defaults.save").is_some());
    assert_eq!(
        description(cx, "chat.defaults.claude.model.row").as_deref(),
        Some("No models reported yet.")
    );
    cx.click("chat.defaults.claude.model");
    assert!(cx.find("option:Provider default").is_some());
    assert!(cx.find("option:mine").is_some(), "the saved model stays");
    assert!(cx.find("option:opus").is_none());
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
    cx.click("chat.defaults.claude.mode");
    cx.click("option:Plan");
    cx.click("chat.defaults.save");
    wait_until(cx, |cx| {
        cx.settings(|s| {
            Preset::read(s)
                .providers
                .get("claude")
                .is_some_and(|choices| choices.mode.as_deref() == Some("plan"))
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
    assert_eq!(description(cx, "chat.mode").as_deref(), Some("Manual"));
    pick(cx, "chat.more", "Save as default");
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
    assert_eq!(description(cx, "chat.effort").as_deref(), Some("Default"));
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
        Some("/review <pr> Reviews a change")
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
        Some("/review <pr> Reviews a change")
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
fn stopping_a_chat_during_start_puts_its_message_before_new_text(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| fake(sb, json!({"init_wait": "go"})));
    say(cx, "hello");
    cx.input("morx");
    cx.press("shift-left");
    cx.click("chat.stop");
    wait_until(cx, |cx| {
        try_composer(cx).is_some_and(|c| c.value() == Some("hello\nmorx"))
    });
    cx.input("e");
    wait_until(cx, |cx| {
        try_composer(cx).is_some_and(|c| c.value() == Some("hello\nmore"))
    });
    assert_eq!(label(cx, "doc.chat").as_deref(), Some("New chat"));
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
}

#[gpui_kit::test]
fn a_failed_start_restores_the_prompt_without_taking_focus(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        fake(sb, json!({"init_wait": "go", "init_exit": true}))
    });
    say(cx, "hello");
    cx.click("chat.more");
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
    assert_eq!(label(cx, "doc.chat").as_deref(), Some("New chat"));
    assert!(cx.find("chat.provider.pick").is_some());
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
    assert_eq!(cx.workspace(|w, _| w.shown().cloned()), Some(original));
}

#[gpui_kit::test]
fn context_indicator_warns_at_85_percent_alerts_more_when_narrow_and_end_shows_tokens(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_seeded(cx, |sb| {
        let context = json!({
            "totalTokens": 170000,
            "maxTokens": 200000,
            "categories": [
                {"name": "Messages", "tokens": 170000},
                {"name": "Free space", "tokens": 30000}
            ]
        });
        fake(sb, json!({"context": context}));
    });
    cx.simulate_resize(size(px(1400.), px(900.)));
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);

    let end = index_of(cx, "Done in");
    assert!(
        items(cx)[end].contains("110 tokens"),
        "expected turn tokens in end row: {:?}",
        items(cx)[end]
    );
    wait_until(cx, |cx| {
        label(cx, "chat.ctx").as_deref() == Some("170.0k / 200.0k (85%)")
    });
    assert!(cx.find("chat.more.alert").is_none());

    cx.simulate_resize(size(px(480.), px(800.)));
    wait_until(cx, |cx| cx.find("chat.ctx").is_none());
    assert!(cx.find("chat.more.alert").is_some());
}

#[gpui_kit::test]
fn hidden_quota_at_90_percent_alerts_more_button(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        let limits = json!({
            "five_hour": {"utilization": 92, "resets_at": "2099-01-01T00:00:00Z"},
            "seven_day": {"utilization": 20, "resets_at": "2099-01-03T00:00:00Z"},
        });
        fake(sb, json!({"rate_limits": limits}));
    });
    cx.simulate_resize(size(px(1400.), px(900.)));
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);

    wait_until(cx, |cx| cx.find("chat.limit.5h").is_some());
    assert!(cx.find("chat.more.alert").is_none());

    cx.simulate_resize(size(px(580.), px(900.)));
    wait_until(cx, |cx| cx.find("chat.limit.5h").is_none());
    assert!(cx.find("chat.more.alert").is_some());
}

#[gpui_kit::test]
fn chat_stop_shortcut_empty_escape_queue_steer_labels_and_queue_enter_save(
    cx: &mut TestAppContext,
) {
    let cx = &mut open(cx);
    assert_eq!(label(cx, "chat.send").as_deref(), Some("Send"));

    say(cx, "one; wait g1");
    wait_for_item(cx, "said one");
    cx.input("zero");
    assert_eq!(label(cx, "chat.send").as_deref(), Some("Steer"));
    cx.press("enter");
    assert!(cx.find("chat.queue.steering").is_some());

    cx.input("two");
    assert_eq!(label(cx, "chat.send").as_deref(), Some("Queue"));
    cx.press("enter");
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
        cx.find("chat.stop").is_some(),
        "non-empty composer does not stop on Escape"
    );

    cx.press("secondary-a");
    cx.press("backspace");
    assert!(cx.find("chat.workers.open").is_none());
    assert!(cx.find("chat.workers").is_none());

    cx.click("chat.composer");
    cx.press("escape");
    idle(cx);

    cx.press("secondary-a");
    cx.press("backspace");
    say(cx, HANG);
    working(cx);
    cx.input("draft stays");
    cx.press("secondary-.");
    idle(cx);
    assert_eq!(composer(cx).value(), Some("draft stays"));
}

#[gpui_kit::test]
fn composer_bar_holds_one_row_with_long_model_narrow_split_and_130_text(cx: &mut TestAppContext) {
    let long_model = "claude-opus-4-6-extended-very-long-custom-model-identifier-20261201";
    let cx = &mut open_seeded(cx, |sb| {
        warm(sb);
        Preset::save(&sb.state, |preset| {
            let claude = preset.choices("claude");
            claude.models.push(Model {
                value: long_model.into(),
                label: long_model.into(),
                auto: true,
                efforts: vec!["low".into(), "high".into()],
                ..Model::default()
            });
            claude.model = Some(long_model.into());
        })
        .unwrap();
    });
    cx.simulate_resize(size(px(1400.), px(900.)));
    wait_until(cx, |cx| cx.find("chat.model").is_some());
    let composer = cx.find("chat.composer").unwrap().bounds();
    let model = cx.find("chat.model").unwrap().bounds();
    let mode = cx.find("chat.mode").unwrap().bounds();
    let more = cx.find("chat.more").unwrap().bounds();
    let send = cx.find("chat.send").unwrap().bounds();
    assert!(
        model.size.width <= ui::theme::chat::model_max() + px(1.),
        "long model name is capped: {model:?}"
    );
    for (name, b) in [("model", model), ("mode", mode), ("more", more)] {
        assert!(
            (b.top() - send.top()).abs() <= px(1.),
            "{name} stays on send row: {b:?} vs {send:?}"
        );
    }
    assert!(more.right() <= send.left());
    assert!(send.right() <= composer.right() + px(1.));

    // Scale text to 130%, open the agent picker, then narrow into a split pane.
    let rev = cx.update(|_, cx| kernel::core(cx).revision());
    cx.update(|_, cx| {
        let state = kernel::core(cx).clone();
        state.change_text_size(|_| 130).unwrap();
    });
    cx.press("secondary-=");
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            let s = kernel::settings::Settings::global(cx).read(cx);
            s.revision() > Some(rev) && s.text_size() >= 130
        })
    });
    cx.press("secondary--");
    wait_until(cx, |cx| cx.settings(|s| s.text_size() == 130));
    wait_until(cx, |cx| {
        cx.update(|_, cx| kernel::agents::Agents::global(cx).read(cx).loaded())
    });
    cx.update(|_, cx| {
        kernel::agents::Agents::global(cx).update(cx, |a, cx| {
            if let Some(cli) = a.rows.first_mut().and_then(|r| r.cli.as_mut()) {
                cli.login = detached_core::adapters::LoginStatus::Unknown;
            }
            cx.notify();
        });
    });
    cx.click("chat.provider.pick");
    wait_until(cx, |cx| {
        description(cx, ("chat.agent", 0usize)).as_deref() == Some("Login status unknown")
    });
    let menu = cx.find("chat.provider.options").unwrap().bounds();
    let row0 = cx.find(("chat.agent", 0usize)).unwrap().bounds();
    assert!(
        menu.size.width >= ui::theme::chat::menu() - px(1.),
        "agent menu scales with text size: {menu:?}"
    );
    assert!(
        (row0.size.height - ui::theme::chat::option()).abs() <= px(1.),
        "agent row stays single-line at 130%: {row0:?}"
    );
    cx.update(|w, cx| {
        w.render_frame(cx);
        let menu_id = gpui_kit::ElementId::from("chat.provider.options");
        let status = texts(w)
            .into_iter()
            .find(|t| t.path().contains(&menu_id) && t.text() == "Login status unknown")
            .expect("unknown login status text rendered inside provider menu");
        assert!(
            status.bounds().top() >= row0.top() - px(1.)
                && status.bounds().right() <= row0.right() + px(1.)
                && status.bounds().bottom() <= row0.bottom() + px(1.),
            "status text clipped or wrapped in row 0: {:?} vs {row0:?}",
            status.bounds()
        );
    });
    cx.press("escape");

    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "pane.splitRight"));
    cx.simulate_resize(size(px(740.), px(900.)));
    wait_until(cx, |cx| {
        cx.find("chat")
            .is_some_and(|e| e.bounds().size.width < px(380.))
    });
    let composer = cx.find("chat.composer").unwrap().bounds();
    let more = cx.find("chat.more").unwrap().bounds();
    let send = cx.find("chat.send").unwrap().bounds();
    assert!(
        (more.top() - send.top()).abs() <= px(1.),
        "more and send stay on one row in narrow 130% split: {more:?} vs {send:?}"
    );
    assert!(more.right() <= send.left());
    assert!(send.right() <= composer.right() + px(1.));

    // Unreadable attachment keeps chips aligned on one row and truncates long errors below.
    cx.simulate_resize(size(px(1050.), px(900.)));
    wait_until(cx, |cx| {
        cx.find("chat.composer").is_some_and(|e| {
            let w = e.bounds().size.width;
            w > px(420.) && w < px(540.)
        })
    });
    cx.click("chat.composer");
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("a");
    let valid = dir.path().join("b");
    std::fs::write(&valid, "hi").unwrap();
    let long_missing = dir
        .path()
        .join("very-long-missing-attachment-name-that-must-truncate-inside-narrow-composer.txt");
    paste_files(cx, &[missing.as_path(), valid.as_path()]);
    wait_until(cx, |cx| {
        cx.find(("chat.attached.error", 0usize)).is_some()
            && label(cx, "chat.attached.1").is_some_and(|l| !l.contains("reading"))
    });
    let chip0 = cx.find("chat.attached.0").unwrap().bounds();
    let chip1 = cx.find("chat.attached.1").unwrap().bounds();
    let err0 = cx.find(("chat.attached.error", 0usize)).unwrap().bounds();
    let composer = cx.find("chat.composer").unwrap().bounds();
    assert_eq!(
        chip0.top(),
        chip1.top(),
        "bad and valid chips stay aligned on one row: {chip0:?} vs {chip1:?}"
    );
    assert!(
        (chip0.size.height - chip1.size.height).abs() <= px(1.),
        "chip heights match: {chip0:?} vs {chip1:?}"
    );
    assert!(
        err0.top() >= chip0.bottom(),
        "error row sits below chips: {err0:?} vs {chip0:?}"
    );
    assert!(chip1.right() <= composer.right() + px(1.));

    paste_files(cx, &[long_missing.as_path()]);
    wait_until(cx, |cx| cx.find(("chat.attached.error", 1usize)).is_some());
    let composer = cx.find("chat.composer").unwrap().bounds();
    cx.update(|w, cx| {
        w.render_frame(cx);
        for i in [0usize, 1usize] {
            let err_id = gpui_kit::ElementId::from(("chat.attached.error", i));
            let runs: Vec<_> = texts(w)
                .into_iter()
                .filter(|t| t.path().contains(&err_id))
                .collect();
            assert!(!runs.is_empty(), "error {i} rendered text");
            for run in runs {
                assert!(
                    run.bounds().right() <= composer.right() + px(1.),
                    "error {i} overflows narrow composer: {:?} vs {composer:?}",
                    run.bounds()
                );
            }
        }
    });
}

#[gpui_kit::test]
fn composer_bar_keeps_model_and_mode_unclipped_with_ctx_limits_and_stop(cx: &mut TestAppContext) {
    let long_model = "claude-opus-4-6-extended-very-long-custom-model-identifier-20261201";
    let cx = &mut open_seeded(cx, |sb| {
        warm(sb);
        Preset::save(&sb.state, |preset| {
            let claude = preset.choices("claude");
            claude.models.push(Model {
                value: long_model.into(),
                label: long_model.into(),
                auto: true,
                efforts: vec!["low".into(), "high".into()],
                ..Model::default()
            });
            claude.model = Some(long_model.into());
        })
        .unwrap();
        let context = json!({
            "totalTokens": 170000,
            "maxTokens": 200000,
            "categories": [{"name": "Messages", "tokens": 170000}]
        });
        let limits = json!({
            "five_hour": {"utilization": 34, "resets_at": "2099-01-01T00:00:00Z"},
            "seven_day": {"utilization": 17, "resets_at": "2099-01-03T00:00:00Z"},
        });
        fake(sb, json!({"context": context, "rate_limits": limits}));
    });
    cx.simulate_resize(size(px(1400.), px(900.)));
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    wait_until(cx, |cx| cx.find("chat.ctx").is_some());

    let assert_bar = |cx: &mut VisualTestContext, phase: &str| {
        let composer = cx.find("chat.composer").unwrap().bounds();
        let model = cx.find("chat.model").expect(phase).bounds();
        let mode = cx.find("chat.mode").expect(phase).bounds();
        let more = cx.find("chat.more").expect(phase).bounds();
        let send = cx.find("chat.send").expect(phase).bounds();
        assert!(
            model.size.width >= px(80.),
            "{phase}: chat.model collapsed: {model:?}"
        );
        assert!(
            mode.right() <= more.left() + px(1.),
            "{phase}: chat.mode clipped past more: {mode:?} vs {more:?}"
        );
        assert!(
            more.right() <= send.left() + px(1.),
            "{phase}: more overlaps send: {more:?} vs {send:?}"
        );
        assert!(
            send.right() <= composer.right() + px(1.),
            "{phase}: send outside composer: {send:?} vs {composer:?}"
        );
        cx.update(|w, cx| {
            w.render_frame(cx);
            let mode_id = gpui_kit::ElementId::from("chat.mode");
            let mode_texts: Vec<_> = texts(w)
                .into_iter()
                .filter(|t| t.path().contains(&mode_id))
                .collect();
            assert!(!mode_texts.is_empty(), "{phase}: chat.mode rendered text");
            for t in mode_texts {
                assert!(
                    t.bounds().right() <= more.left() + px(1.),
                    "{phase}: chat.mode text {:?} clipped: {:?} vs {more:?}",
                    t.text(),
                    t.bounds()
                );
            }
        });
    };

    assert_bar(cx, "idle with ctx and limits");

    say(cx, "one; wait g1");
    wait_for_item(cx, "said one");
    wait_until(cx, |cx| cx.find("chat.stop").is_some());
    assert_bar(cx, "busy with ctx, limits and stop");
    cx.click("chat.stop");
    idle(cx);
}

#[gpui_kit::test]
fn active_turn_typing_waiting_and_latest_pill_do_not_shift_composer_or_transcript(
    cx: &mut TestAppContext,
) {
    let cx = &mut open(cx);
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
    assert_eq!(label(cx, "chat.latest").as_deref(), Some("↓ Latest"));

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
    assert_eq!(label(cx, "chat.latest").as_deref(), Some("↓ Streaming…"));
    assert_eq!(latest_busy.top(), latest_idle.top());
    assert_eq!(latest_busy.bottom(), latest_idle.bottom());
    assert_eq!(latest_busy.size.width, latest_idle.size.width);

    // Send stays mounted while busy; typing 1st char moves nothing in the composer bar.
    let stop_empty = cx.find("chat.stop").unwrap().bounds();
    let send_empty = cx.find("chat.send").unwrap().bounds();
    let more_empty = cx.find("chat.more").unwrap().bounds();
    assert_eq!(cx.find("chat.send").unwrap().disabled(), Some(true));
    assert_eq!(send_empty.size.width, send_idle.size.width);

    cx.input("a");
    assert_eq!(label(cx, "chat.send").as_deref(), Some("Steer"));
    assert_eq!(cx.find("chat.send").unwrap().disabled(), None);
    assert_eq!(cx.find("chat.stop").unwrap().bounds(), stop_empty);
    assert_eq!(cx.find("chat.send").unwrap().bounds(), send_empty);
    assert_eq!(cx.find("chat.more").unwrap().bounds(), more_empty);

    // Submitting a steer switches the next draft to Queue at the same button width.
    cx.press("enter");
    wait_until(cx, |cx| cx.find("chat.queue.steering").is_some());
    cx.input("b");
    assert_eq!(label(cx, "chat.send").as_deref(), Some("Queue"));
    assert_eq!(
        cx.find("chat.send").unwrap().bounds().size.width,
        send_idle.size.width
    );

    let working_left = cx.update(|w, cx| {
        w.render_frame(cx);
        let id = gpui_kit::ElementId::from("chat.working");
        texts(w)
            .into_iter()
            .find(|t| t.path().contains(&id))
            .unwrap()
            .bounds()
            .left()
    });
    cx.click("chat.stop");
    idle(cx);
    assert_eq!(
        cx.find("chat.items").unwrap().bounds().bottom(),
        items_idle.bottom()
    );

    // Waiting for permission swaps spinner -> Question inside the fixed icon slot.
    cx.click("chat.composer");
    cx.press("secondary-a");
    cx.press("backspace");
    say(cx, ASK);
    wait_until(cx, |cx| {
        label(cx, "chat.working").as_deref() == Some("Waiting for your response")
    });
    assert_eq!(
        cx.find("chat.items").unwrap().bounds().bottom(),
        items_idle.bottom()
    );
    let waiting_left = cx.update(|w, cx| {
        w.render_frame(cx);
        let id = gpui_kit::ElementId::from("chat.working");
        texts(w)
            .into_iter()
            .find(|t| t.path().contains(&id))
            .unwrap()
            .bounds()
            .left()
    });
    assert_eq!(
        waiting_left, working_left,
        "status text stays aligned when spinner swaps to question icon"
    );
    cx.click("chat.stop");
    idle(cx);
}

#[gpui_kit::test]
fn more_menu_usage_and_stale_quota_stay_inside_menu_at_130_text(cx: &mut TestAppContext) {
    let now_ms = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let cx = &mut open_seeded(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
        let context = json!({
            "totalTokens": 184200,
            "maxTokens": 200000,
            "categories": [
                {"name": "System prompt and long workspace instructions that must truncate cleanly", "tokens": 184200}
            ]
        });
        fake(sb, json!({"context": context, "rate_limits": null}));
    });
    cx.simulate_resize(size(px(700.), px(800.)));
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);

    let solo = cx.sb.solo().display().to_string();
    let account = cx.update(|_, cx| {
        chat::find(&solo, 0, cx)
            .unwrap()
            .read(cx)
            .current()
            .unwrap()
            .read(cx)
            .account
            .clone()
    });
    let stale = [
        detached_core::backend::Limit {
            name: "5h".into(),
            used: 92.,
            resets: Some(now_ms + 3_600_000),
            read_at: now_ms - 2_100_000,
        },
        detached_core::backend::Limit {
            name: "Week".into(),
            used: 40.,
            resets: Some(now_ms + 86_400_000),
            read_at: now_ms - 2_100_000,
        },
    ];
    detached_core::limits::record(&cx.sb.state, "claude", account.as_ref(), &stale).unwrap();
    cx.update(|_, cx| {
        let scope = kernel::workspace::Workspace::get(cx).scope().clone();
        kernel::session::limits::get(cx, scope).update(cx, |r, cx| r.refresh(cx));
    });

    cx.click("chat.more");
    wait_until(cx, |cx| {
        cx.find("chat.usage").is_some() && cx.find("chat.limit.Week").is_some()
    });
    let menu = cx.find("menu").unwrap().bounds();
    let usage = cx.find("chat.usage").unwrap().bounds();
    assert!(
        usage.right() <= menu.right() + px(1.),
        "usage fits inside menu at 130%: {usage:?} vs {menu:?}"
    );
    assert!(
        usage.size.height <= ui::theme::chat::control() + px(1.),
        "usage header stays single-line: {usage:?}"
    );
    for id in [
        "chat.limit.5h",
        "chat.limit.Week",
        "chat.limit.5h.age",
        "chat.limit.Week.age",
    ] {
        let b = cx.find(id).expect(id).bounds();
        assert!(
            b.right() <= menu.right() + px(1.),
            "{id} fits inside menu at 130%: {b:?} vs {menu:?}"
        );
    }
    cx.update(|w, cx| {
        w.render_frame(cx);
        let menu_id = gpui_kit::ElementId::from("menu");
        let part_id = gpui_kit::ElementId::from(("chat.usage.part", 0usize));
        let drawn = texts(w);
        let count = drawn
            .iter()
            .find(|t| t.path().contains(&part_id) && t.text() == "184.2k")
            .expect("usage category token count stays untruncated");
        assert!(
            count.bounds().right() <= menu.right() + px(1.),
            "usage token count overflows menu right: {:?} vs {menu:?}",
            count.bounds()
        );
        for t in drawn.into_iter().filter(|t| t.path().contains(&menu_id)) {
            assert!(
                t.bounds().right() <= menu.right() + px(1.),
                "menu text {:?} overflows menu right: {:?} vs {menu:?}",
                t.text(),
                t.bounds()
            );
        }
    });
}

#[gpui_kit::test]
fn idle_chat_omits_footer_gap_and_floats_working_inside_transcript(cx: &mut TestAppContext) {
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
        input_bounds.top() - items_bounds.bottom() <= ui::theme::chat::PAD + px(1.),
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
        "working overlay floats inside chat.items: {working_bounds:?} vs {items_busy:?}"
    );
    assert!(
        last_bounds.bottom() <= working_bounds.top(),
        "last transcript row clears floating working pill: {last_bounds:?} vs {working_bounds:?}"
    );

    // Removed-queue toast stacks below chat.working without colliding.
    say(cx, "steer");
    wait_until(cx, |cx| cx.find("chat.queue.steering").is_some());
    say(cx, "queued");
    wait_until(cx, |cx| cx.find("chat.queue.0").is_some());
    cx.click("chat.queue.0.remove");
    wait_until(cx, |cx| cx.find("chat.queue.removed").is_some());
    let working_with_toast = cx.find("chat.working").unwrap().bounds();
    let toast_bounds = cx.find("chat.queue.removed").unwrap().bounds();
    assert!(
        working_with_toast.bottom() <= toast_bounds.top(),
        "working pill clears removed-queue toast: {working_with_toast:?} vs {toast_bounds:?}"
    );

    // At narrow pane width, chat.working and chat.latest stay disjoint.
    cx.simulate_resize(size(px(460.), px(900.)));
    cx.update(|w, cx| {
        w.scroll(
            "chat.items",
            ScrollDelta::Pixels(point(px(0.), px(4000.))),
            cx,
        );
    });
    wait_until(cx, |cx| cx.find("chat.latest").is_some());
    let working_narrow = cx.find("chat.working").unwrap().bounds();
    let latest_narrow = cx.find("chat.latest").unwrap().bounds();
    assert!(
        working_narrow.right() <= latest_narrow.left(),
        "working pill does not overlap latest pill on narrow pane: {working_narrow:?} vs {latest_narrow:?}"
    );

    cx.click("chat.stop");
    idle(cx);
}

#[gpui_kit::test]
fn composer_bar_omits_prefix_words_compacts_ctx_and_moves_details_to_tooltips(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_seeded(cx, |sb| {
        warm(sb);
        let context = json!({
            "totalTokens": 12300,
            "maxTokens": 200000,
            "categories": [{"name": "Messages", "tokens": 12300}]
        });
        let account = json!({"apiProvider": "firstParty", "subscriptionType": "max"});
        fake(sb, json!({"account": account, "context": context}));
    });
    cx.simulate_resize(size(px(1400.), px(900.)));
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    wait_until(cx, |cx| cx.find("chat.ctx").is_some());

    // Prefix words (Model, Effort, Permissions) are not rendered visibly; ctx renders compact %.
    cx.update(|w, cx| {
        w.render_frame(cx);
        let drawn = texts(w);
        for (id, prefix) in [
            ("chat.model", "Model"),
            ("chat.effort", "Effort"),
            ("chat.mode", "Permissions"),
        ] {
            let elem = gpui_kit::ElementId::from(id);
            let shown: Vec<_> = drawn
                .iter()
                .filter(|t| t.path().contains(&elem))
                .map(|t| t.text())
                .collect();
            assert!(!shown.is_empty(), "{id} renders its value");
            assert!(
                !shown.contains(&prefix),
                "{id} must not render static prefix {prefix:?}: {shown:?}"
            );
        }
        let ctx_id = gpui_kit::ElementId::from("chat.ctx");
        let ctx_texts: Vec<_> = drawn
            .iter()
            .filter(|t| t.path().contains(&ctx_id))
            .map(|t| t.text())
            .collect();
        assert_eq!(ctx_texts, ["6%"]);
    });

    // Hovering chat.ctx reveals full token counts; hovering chat.model reveals locked provider & plan.
    cx.update(|w, cx| w.hover("chat.ctx", cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            texts(w)
                .iter()
                .any(|t| t.visible() && t.text().contains("12.3k / 200.0k (6%)")),
            "chat.ctx tooltip carries full token counts"
        );
    });

    cx.update(|w, cx| w.hover("chat.model", cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            texts(w).iter().any(|t| {
                t.visible() && t.text().contains(CLAUDE.name) && t.text().contains("Claude Max")
            }),
            "chat.model tooltip carries locked provider and account plan"
        );
    });

    // Hovering chat.more.provider inside chat.more carries the full locked provider line.
    cx.click("chat.more");
    wait_until(cx, |cx| cx.find("chat.more.provider").is_some());
    cx.update(|w, cx| w.hover("chat.more.provider", cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            texts(w).iter().any(|t| {
                t.visible() && t.text().contains(CLAUDE.name) && t.text().contains("Claude Max")
            }),
            "chat.more.provider tooltip carries locked provider and account plan"
        );
    });
    cx.press("escape");
}

#[gpui_kit::test]
fn workers_action_hides_in_main_moves_to_more_when_empty_and_checkout_hides_when_redundant(
    cx: &mut TestAppContext,
) {
    let mut session = String::new();
    let mut checkout = String::new();
    let cx = &mut open_seeded(cx, |sb| {
        let linked = sb.root().join("topic-worktree");
        checkout = linked.display().to_string();
        sb.git(&sb.solo(), &["worktree", "add", "-b", "topic", &checkout]);
        let workspace = &sb.state.get_settings().workspaces[0].id;
        session =
            detached_core::sessions::adopt(&sb.state, workspace, "Topic", &[checkout.clone()])
                .unwrap()
                .id;
    });
    cx.simulate_resize(size(px(1400.), px(900.)));

    // Main checkouts: no inline Workers button and no Workers item in chat.more.
    assert!(cx.find("chat.workers.open").is_none());
    cx.click("chat.more");
    assert!(menu_item(cx, "Workers").is_none());
    cx.press("escape");

    // Tab-only mission: no inline Workers button and no Workers item in chat.more.
    cx.press("secondary-n");
    wait_until(cx, |cx| {
        cx.workspace(|w, _| w.session_tab_only()) && cx.find("chat.composer").is_some()
    });
    assert!(cx.find("chat.workers.open").is_none());
    cx.click("chat.more");
    assert!(menu_item(cx, "Workers").is_none());
    cx.press("escape");

    // Named session with 0 workers: no inline Workers button, reachable via chat.more; checkout row hidden.
    cx.click(SharedString::from(format!("rail.session.{session}")));
    new_chat(cx);
    assert!(cx.find("chat.workers.open").is_none());
    assert!(cx.find("chat.checkout").is_none());
    cx.click("chat.more");
    assert!(menu_item(cx, "Workers").is_some());
    cx.press("escape");

    // In ChatOnly, checkout row reappears with full path in its tooltip.
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "session.chatOnly"));
    wait_until(cx, |cx| cx.find("chat.checkout").is_some());
    assert_eq!(label(cx, "chat.checkout").as_deref(), Some("Topic"));
    cx.update(|w, cx| w.hover("chat.checkout", cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            texts(w)
                .iter()
                .any(|t| t.visible() && t.text().contains(&session)),
            "chat.checkout tooltip carries its full path"
        );
    });

    // Named session with a worker: inline when wide, moves to chat.more as "Workers (1)" when narrow.
    let work = json!({"action": "work", "args": {"repo": checkout, "brief": "Tidy readme"}});
    let proposal = json!({"action": "mission", "args": {
        "brief": mission_fixture(&[work]),
        "requestApproval": true
    }});
    say(cx, &format!("act {proposal}"));
    let approval = index_of(cx, "Approve mission scope");
    cx.click(("chat.allow", approval));
    wait_for_item(cx, r#""stage":"AGREED""#);
    idle(cx);
    wait_until(cx, |cx| {
        label(cx, "chat.workers.open").as_deref() == Some("Workers 1")
    });

    cx.simulate_resize(size(px(380.), px(900.)));
    wait_until(cx, |cx| cx.find("chat.workers.open").is_none());
    cx.click("chat.more");
    assert!(
        menu_item(cx, "Workers (1)").is_some(),
        "narrow named session moves Workers (1) into chat.more"
    );
    cx.press("escape");
}
