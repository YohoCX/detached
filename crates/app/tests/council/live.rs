//! Live council reviews, outcomes, start form, stats, repo picker, and status pills.

use super::*;

#[gpui_kit::test]
fn a_live_review_starts_from_the_council_app_and_ends_with_a_verified_card_whose_images_are_links(
    cx: &mut TestAppContext,
) {
    use detached_core::council::marks::{BLOCK, Council, Mark};
    use serde_json::json;
    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "reviewed");
        sb.git(&r, &["switch", "-qc", "feat"]);
        sb.commit(&r, "a.txt", "let x = 1\n", "feat");
        let mark = Mark {
            name: r.display().to_string(),
            ..Mark::default()
        };
        sb.state
            .set_block(
                BLOCK,
                Council {
                    repos: vec![mark],
                    ..Council::default()
                },
            )
            .unwrap();
        let body = "See ![pic](https://x.invalid/a.png) ![old](http://x.invalid/b.png) ![ref][r] <img src=\"https://x.invalid/c.png\">\n\n[r]: https://x.invalid/d.png";
        let finding = json!({"action": "report_finding", "args": {"severity": "major",
            "class": "correctness", "title": "x is one", "body": body, "file": "a.txt", "line": 1,
            "quote": "let x = 1", "lenses": ["bugs"]}});
        let done = json!({"action": "done", "args": {"nothing_found": false}});
        let verdict = json!({"action": "report_verdict", "args": {"finding": "f1-1",
            "verdict": "confirmed", "quote": "let x = 1"}});
        live_mode(
            sb,
            &format!("act {finding};act {done}"),
            &format!("act {verdict};act {done}"),
        );
    });
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let log = asked.clone();
    app.update(|_, cx| {
        cx.set_global(detached_app::files::ImageFetch(std::sync::Arc::new(
            move |url: &str| {
                log.lock().unwrap().push(url.into());
                None
            },
        )))
    });
    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| cx.find("council.form.trust").is_some());
    let trust = app
        .find("council.form.trust")
        .unwrap()
        .label()
        .unwrap()
        .to_string();
    assert!(
        trust.starts_with("Agents may work here (allowed in this repository"),
        "{trust}"
    );
    app.click("council.form.start");
    wait_until(&mut app, |cx| cx.find("council.live").is_some());
    wait_watched(&mut app, round_over);
    assert_eq!(label(&mut app, "council.state").as_deref(), Some("Done"));
    assert!(app.find("council.ended").is_none(), "the head has said it");
    assert!(app.find(("council.participant.live", 0usize)).is_none());
    app.update(|w, cx| w.within("council.participants").click("fold", cx));
    let row = app
        .find(("council.participant.live", 0usize))
        .unwrap()
        .label()
        .unwrap()
        .to_string();
    assert!(
        row.starts_with("F1 · claude-opus-9 (requested opus) · done · 1 found"),
        "{row}"
    );
    wait_until(&mut app, |cx| cx.find("council.finding.f1-1").is_some());
    let card = app
        .find("council.finding.f1-1")
        .unwrap()
        .label()
        .unwrap()
        .to_string();
    assert_eq!(card, "major · confirmed · x is one");
    app.click("council.finding.f1-1");
    settle(&app);
    app.update(|w, cx| w.render_frame(cx));
    assert_eq!(
        *asked.lock().unwrap(),
        Vec::<String>::new(),
        "agent text fetches nothing"
    );
}

#[gpui_kit::test]
fn a_live_finding_defers_reopens_and_is_dismissed_and_the_loop_runs_its_next_round(
    cx: &mut TestAppContext,
) {
    use detached_core::council::marks::{BLOCK, Council, Mark};
    use serde_json::json;
    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "reviewed");
        sb.git(&r, &["switch", "-qc", "feat"]);
        sb.commit(&r, "a.txt", "let x = 1\n", "feat");
        let mark = Mark {
            name: r.display().to_string(),
            ..Mark::default()
        };
        let p = Council {
            repos: vec![mark],
            ..Council::default()
        };
        sb.state.set_block(BLOCK, p).unwrap();
        let finding = json!({"action": "report_finding", "args": {"severity": "major",
            "class": "correctness", "title": "x is one", "body": "It is one.", "file": "a.txt",
            "line": 1, "quote": "let x = 1", "lenses": ["bugs"]}});
        let done = json!({"action": "done", "args": {"nothing_found": false}});
        let verdict = json!({"action": "report_verdict", "args": {"finding": "f1-1",
            "verdict": "confirmed", "quote": "let x = 1", "same_as": "e1"}});
        live_mode(
            sb,
            &format!("act {finding};act {done}"),
            &format!("act {verdict};act {done}"),
        );
        // The next round is a gate, here on the same roster.
        let modes = sb.state.config_dir.join("modes");
        fs::copy(modes.join("review.md"), modes.join("gate.md")).unwrap();
    });
    let repo = app.sb.path("repos/reviewed");
    let label = |app: &mut VisualTestContext, id: &str| {
        app.find(id.to_string())
            .and_then(|e| e.label().map(String::from))
    };
    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| {
        cx.find("council.form.trust").is_some() && ready(cx, "council.form.start")
    });
    app.click("council.form.start");
    wait_watched(&mut app, round_over);
    wait_until(&mut app, |cx| {
        label(cx, "council.mark.f1-1").as_deref() == Some("confirmed · open")
    });
    // A row's hover offers Fix… and Dismiss…, which opens the reason in the detail.
    let shown = |app: &mut VisualTestContext, id: &str| {
        app.update(|w, cx| {
            w.render_frame(cx);
            w.try_find(id.to_string()).is_some_and(|e| e.visible())
        })
    };
    app.update(|w, cx| w.hover("council.finding.f1-1", cx));
    assert!(shown(&mut app, "council.row.fix.f1-1"));
    app.click("council.row.dismiss.f1-1");
    wait_until(&mut app, |cx| cx.find("council.dismiss.confirm").is_some());
    app.update(|_, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string("clipboard sentinel".into()))
    });
    app.click("council.dismiss.cancel");
    app.click("council.defer");
    wait_until(&mut app, |cx| {
        label(cx, "council.disposition").as_deref() == Some("new · deferred")
    });
    assert_eq!(
        app.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("clipboard sentinel"),
    );
    app.click("council.defer.copy");
    assert_eq!(
        app.read_from_clipboard()
            .and_then(|c| c.text())
            .as_deref()
            .map(|t| t.split(" Deferred").next().unwrap().to_string()),
        Some("| x is one | `a.txt:1` | It is one.".into())
    );
    assert_eq!(
        app.sb.git(&repo, &["status", "--porcelain"]),
        "",
        "Defer writes nothing"
    );
    assert!(!repo.join("docs/TECHDEBT.md").exists());
    app.click("council.reopen");
    wait_until(&mut app, |cx| {
        label(cx, "council.disposition").as_deref() == Some("new · open")
    });

    let doc = Doc::CouncilTask {
        repo: repo.display().to_string(),
        task: "feat".into(),
    };
    app.workspace(|w, cx| w.show(doc.clone(), cx));
    wait_until(&mut app, |cx| {
        label(cx, "council.task.loop").as_deref() == Some("1 major or critical still open")
    });
    app.click("council.task.next");
    wait_watched(&mut app, round_over);
    wait_until(&mut app, |cx| {
        label(cx, "council.compare").is_some_and(|c| c.ends_with(": 1 still open"))
    });
    app.click("council.finding.f1-1");
    app.click("council.dismiss");
    app.input("the caller checks the bound");
    app.click("council.dismiss.confirm");
    wait_until(&mut app, |cx| {
        label(cx, "council.disposition").as_deref()
            == Some("still open · dismissed: the caller checks the bound")
    });
    app.workspace(|w, cx| w.show(doc, cx));
    wait_until(&mut app, |cx| {
        label(cx, "council.task.loop").as_deref() == Some("No major or critical finding is open")
    });
    assert!(app.find("council.task.next").is_none());
}

#[gpui_kit::test]
fn usage_shows_what_became_of_the_findings_of_council(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        let repo = repo(sb, "reviewed");
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures/council");
        for task in fs::read_dir(&source).unwrap() {
            for run in fs::read_dir(task.unwrap().path()).unwrap() {
                let run = run.unwrap().path();
                let rel = run.strip_prefix(&source).unwrap();
                let dest = repo.join(".git/detached/council").join(rel);
                fs::create_dir_all(&dest).unwrap();
                fs::copy(run.join("events.jsonl"), dest.join("events.jsonl")).unwrap();
            }
        }
    });
    let label = |app: &mut VisualTestContext, id: &str| {
        app.find(id.to_string())
            .and_then(|e| e.label().map(String::from))
    };
    open_tab(&mut app, "tab.council");
    wait_until(&mut app, |cx| cx.find("council.task.feat").is_some());
    app.click("council.list.stats");
    wait_until(&mut app, |cx| cx.find("council.stats.role.bugs").is_some());
    assert_eq!(
        label(&mut app, "council.stats.role.bugs").as_deref(),
        Some("bugs · 2 raised · 50% fixed · 50% dismissed"),
    );
    assert_eq!(
        label(&mut app, "council.stats.verifier.opus").as_deref(),
        Some("opus · 2 judged · 0% fixed · 0% dismissed"),
    );
    assert_eq!(
        label(&mut app, "council.stats.suggestion").as_deref(),
        Some("No change to suggest: none has five findings or more behind it.")
    );
    app.click("council.stats.role.bugs");
    for (i, expected) in [
        "0 deferred",
        "0 open",
        "0 set aside",
        "1.5M tokens per fix",
        "1 confirmed by verify and then dismissed",
    ]
    .into_iter()
    .enumerate()
    {
        let metric = app.find(("council.stats.metric", i)).unwrap();
        assert_eq!(metric.label(), Some(expected));
    }
    assert_eq!(
        label(&mut app, "council.stats.reason").as_deref(),
        Some("Most frequent dismissal reason: the name is the API's"),
    );
    app.click("council.stats.role.bugs");
    assert!(app.find(("council.stats.metric", 3usize)).is_none());
    assert!(app.find("council.stats.reason").is_none());
}

#[gpui_kit::test]
fn a_dialectic_and_a_brainstorm_on_a_question_from_the_council_app_show_their_outcomes(
    cx: &mut TestAppContext,
) {
    use serde_json::json;
    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "reviewed");
        mark_trusted(sb, &r);
        let noted = |note: &str| {
            json!({"action": "done", "args": {"nothing_found": false, "note": note}}).to_string()
        };
        let idea = |title: &str| {
            json!({"action": "report_idea", "args": {"title": title, "body": "how"}}).to_string()
        };
        let synthesis = json!({"action": "report_synthesis", "args": {
            "recommendation": "Keep it", "why": "The case against holds"}});
        let group = json!({"action": "report_group", "args": {"ids": ["user-1", "smallest-1"]}});
        let rank = |id: &str, value: u8, cost: u8| {
            json!({"action": "report_rank", "args": {"idea": id, "value": value, "cost": cost,
                "reason": format!("{id} is worth it")}})
        };
        let roles = [
            ("thesis", format!("act {}", noted("for it"))),
            ("antithesis", format!("act {}", noted("against it"))),
            ("rebuttal", format!("act {}", noted("not so"))),
            ("judge", format!("act {synthesis};act {DONE}")),
            ("smallest", format!("act {};act {DONE}", idea("Small"))),
            ("user", format!("act {};act {DONE}", idea("Ask the user"))),
            ("bold", format!("act {};act {DONE}", idea("Rewrite"))),
            ("prior-art", format!("act {DONE}")),
            ("cluster", format!("act {group};act {DONE}")),
            (
                "ranker",
                format!(
                    "act {};act {};act {DONE}",
                    rank("bold-1", 3, 5),
                    rank("user-1", 4, 1)
                ),
            ),
        ];
        for (name, script) in roles {
            let text = format!("+++\nlenses = [\"{name}\"]\n+++\nfake: {script}\n");
            write(
                &sb.state.config_dir.join("roles"),
                [(format!("{name}.md"), text)],
            );
        }
    });
    let ask = |app: &mut TestApp, mode: usize| {
        open_tab(app, "tab.council");
        app.click("council.new");
        wait_until(app, |cx| cx.find("council.form").is_some());
        subject(app, 4);
        app.update(|w, cx| {
            w.render_frame(cx);
            w.within("council.form.mode").click(mode, cx)
        });
        settle(app);
        app.click("council.form.item");
        app.input("Should x stay one?");
        wait_until(app, |cx| {
            cx.find("council.form.trust").is_some() && ready(cx, "council.form.start")
        });
        app.click("council.form.start");
        wait_watched(app, round_over);
        wait_until(app, |cx| cx.find("council.outcome").is_some());
    };

    ask(&mut app, 0);
    assert_eq!(
        label(&mut app, "council.outcome").as_deref(),
        Some("Recommended: Keep it")
    );
    assert_eq!(
        label(&mut app, "council.synthesis").as_deref(),
        Some("Recommended: Keep it · The case against holds")
    );
    assert_eq!(
        label(&mut app, "council.case.antithesis").as_deref(),
        Some("antithesis's case · against it")
    );
    assert_eq!(
        label(&mut app, "council.rebuttal.thesis").as_deref(),
        Some("thesis's rebuttal · not so")
    );

    ask(&mut app, 1);
    assert_eq!(
        label(&mut app, "council.outcome").as_deref(),
        Some("2 of 2 ideas ranked")
    );
    let first = label(&mut app, "council.idea.user-1").unwrap();
    assert!(
        first.starts_with("1. Ask the user · value 4, cost 1 · how\n\nWhy: user-1 is worth it"),
        "{first}"
    );
    assert!(first.ends_with("Variants: Small"), "{first}");
    let second = label(&mut app, "council.idea.bold-1").unwrap();
    assert!(
        second.starts_with("2. Rewrite · value 3, cost 5"),
        "{second}"
    );
}

#[gpui_kit::test]
fn the_start_form_has_four_steps_whose_modes_follow_the_subject_and_whose_start_is_last(
    cx: &mut TestAppContext,
) {
    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        repo(sb, "reviewed");
    });
    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| cx.find("council.form.step.4").is_some());
    let has = |app: &mut TestApp, mode: &str| {
        app.update(|w, cx| {
            w.render_frame(cx);
            texts(w).iter().any(|t| t.visible() && t.text() == mode)
        })
    };
    let steps: Vec<_> = [
        "council.form.step.1",
        "council.form.step.2",
        "council.form.step.3",
        "council.form.step.4",
    ]
    .map(|id| app.find(id).unwrap().bounds())
    .into();
    assert!(steps.windows(2).all(|w| w[0].bottom() <= w[1].top()));
    assert!(has(&mut app, "Gate") && !has(&mut app, "Dialectic"));
    subject(&mut app, 4);
    assert!(has(&mut app, "Dialectic") && !has(&mut app, "Gate"));
    // The new subject's check reruns, so Access has a new height.
    let access = app.find("council.form.step.4").unwrap().bounds();
    let start = app.find("council.form.start").unwrap().bounds();
    assert!(start.top() >= access.bottom(), "Start sits below Access");
    assert!(app.find("council.form.check").is_none());
}

#[gpui_kit::test]
fn the_who_step_follows_the_mode_and_a_budget_is_checked_without_a_recheck(
    cx: &mut TestAppContext,
) {
    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        repo(sb, "reviewed");
    });
    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| cx.find("council.form.trust").is_some());
    let sits = |app: &mut TestApp, name: &str| {
        app.find(format!("council.form.who.{name}.agent")).is_some()
    };
    for name in [
        "bugs",
        "architecture",
        "docs",
        "adversarial",
        "merge",
        "verifier",
    ] {
        assert!(sits(&mut app, name), "{name}");
    }
    app.click("council.form.budget");
    app.input("lots");
    wait_until(&mut app, |cx| {
        cx.find("council.form.budget.error").is_some()
    });
    assert!(
        app.find("council.form.trust").is_some(),
        "a budget is no reason to check again"
    );

    subject(&mut app, 4);
    wait_until(&mut app, |cx| {
        cx.find("council.form.who.judge.agent").is_some()
    });
    assert!(sits(&mut app, "thesis") && !sits(&mut app, "verifier"));
    assert_eq!(
        label(&mut app, "council.form.error").as_deref(),
        Some("Enter your question"),
        "who takes part shows before there is a question"
    );
}

#[gpui_kit::test]
fn who_takes_part_is_chosen_for_all_and_for_one_and_the_next_form_remembers_it(
    cx: &mut TestAppContext,
) {
    use detached_core::adapters::{ANTIGRAVITY, BLOCK, Config};
    use detached_core::chat_settings;
    use detached_core::council::run::Start;
    use serde_json::json;
    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let agy = detached_core::testutil::bin("detached-fakes", "fake_acp");
        sb.state
            .change_block(BLOCK, |c: &mut Config| {
                c.antigravity = true;
                c.cli
                    .insert(ANTIGRAVITY.id.into(), agy.display().to_string());
            })
            .unwrap();
        let model = |value: &str, label: &str, efforts: &[&str]| json!({"value": value, "label": label, "efforts": efforts});
        let models = json!({"providers": {
            "claude": {"models": [model("opus", "Opus", &["low", "high"]), model("sonnet", "Sonnet", &["high"])]},
            "antigravity": {"models": [model("gemini-4-neon", "Neon", &["low", "high", "xhigh"])],
                "model": "gemini-4-neon"},
        }});
        sb.state.set_block(chat_settings::BLOCK, models).unwrap();
        live_mode(sb, &format!("act {DONE}"), &format!("act {DONE}"));
        let repo = repo(sb, "reviewed");
        mark_trusted(sb, &repo);
    });
    let who = |app: &mut VisualTestContext, name: &str| {
        ["agent", "effort"].map(|part| {
            let id = format!("council.form.who.{name}.{part}");
            label(app, id).unwrap_or_default()
        })
    };
    let is = |a: &str, b: &str| [a.to_string(), b.to_string()];
    let choose = |app: &mut TestApp, name: &str, steps: &[&str]| {
        for step in steps {
            app.click(ElementId::from(gpui_kit::SharedString::from(format!(
                "council.form.who.{name}.{step}"
            ))));
        }
        settle(app);
    };
    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| {
        cx.find("council.form.who.verifier.agent").is_some()
    });
    assert_eq!(who(&mut app, "all"), is("As usual", "Effort"));
    assert_eq!(who(&mut app, "f1"), is("Opus", "High"));
    assert_eq!(who(&mut app, "verifier"), is("Sonnet", "High"));
    assert!(app.find("council.form.who.usual").is_none());

    choose(&mut app, "f1", &["effort", "effort.low"]);
    assert_eq!(who(&mut app, "f1"), is("Opus", "Low"));
    choose(
        &mut app,
        "all",
        &["agent", "provider", "provider.antigravity"],
    );
    assert_eq!(who(&mut app, "all"), is("Neon", "Effort"));
    // The effort chosen for Opus goes with it, once the check has come back.
    wait_until(&mut app, |app| who(app, "f1") == is("Neon", "High"));
    assert_eq!(who(&mut app, "verifier"), is("Neon", "High"));
    choose(&mut app, "all", &["effort", "effort.xhigh"]);
    assert_eq!(who(&mut app, "f1"), is("Neon", "Extra"));
    choose(
        &mut app,
        "verifier",
        &["agent", "provider", "provider.claude"],
    );
    choose(&mut app, "verifier", &["agent", "model.opus"]);
    // Opus has no such effort.
    wait_until(&mut app, |app| who(app, "verifier") == is("Opus", "High"));

    app.click("council.form.cancel");
    app.click("council.new");
    wait_until(&mut app, |cx| ready(cx, "council.form.start"));
    assert_eq!(who(&mut app, "f1"), is("Neon", "Extra"));
    app.click("council.form.start");
    wait_until(&mut app, |cx| cx.find("council.live").is_some());
    let start: Start = app.update(|_, cx| {
        let all = kernel::council::live::all(cx);
        all[0].read(cx).start.clone()
    });
    assert_eq!(
        json!(start.who),
        json!({"agent": {"provider": "antigravity", "model": "gemini-4-neon", "effort": "xhigh"},
            "agents": {"verifier": {"provider": "claude", "model": "opus"}}})
    );

    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| cx.find("council.form.who.usual").is_some());
    app.click("council.form.who.usual");
    wait_until(&mut app, |cx| {
        label(cx, "council.form.who.f1.agent").as_deref() == Some("Opus")
    });
    assert_eq!(who(&mut app, "all"), is("As usual", "Effort"));

    let f1 = ["agent", "provider", "provider.antigravity"];
    choose(&mut app, "f1", &f1);
    choose(&mut app, "f1", &["effort", "effort.xhigh"]);
    let all = ["agent", "provider", "provider.claude"];
    choose(&mut app, "all", &all);
    wait_until(&mut app, |app| who(app, "f1") == is("Opus", "High"));
    wait_until(&mut app, |cx| ready(cx, "council.form.start"));

    choose(&mut app, "f1", &f1);
    let core = app.update(|_, cx| kernel::core(cx).clone());
    let gone = |c: &mut Config| drop(c.cli.insert(ANTIGRAVITY.id.into(), "/nowhere/agy".into()));
    core.change_block(BLOCK, gone).unwrap();
    app.click("council.form.cancel");
    app.click("council.new");
    wait_until(&mut app, |cx| cx.find("council.form.who.fault").is_some());
    assert_eq!(
        label(&mut app, "council.form.who.fault").as_deref(),
        Some("Antigravity is not installed: see Installed agents in Settings")
    );
    assert!(!ready(&mut app, "council.form.start"));
    choose(&mut app, "f1", &["agent", "provider", "provider.claude"]);
    wait_until(&mut app, |cx| ready(cx, "council.form.start"));
}

#[gpui_kit::test]
fn council_sidebar_and_start_form_fit_narrow_pane_at_130_text(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
        claude(sb, &detached_core::testutil::claude::fake());
        repo(sb, "reviewed");
    });
    open_tab(&mut app, "tab.council");
    app.simulate_resize(gpui_kit::size(px(300.), px(760.)));
    wait_until(&mut app, |cx| cx.find("council.list.header").is_some());

    let header = app.find("council.list.header").unwrap().bounds();
    assert!(
        header.size.width <= px(300.),
        "expected narrow council pane, got {:?}",
        header.size.width
    );
    let new_b = app.find("council.new").unwrap().bounds();
    let stats_b = app.find("council.list.stats").unwrap().bounds();
    let refresh_b = app.find("council.refresh").unwrap().bounds();
    for b in [new_b, stats_b, refresh_b] {
        assert!(b.right() <= header.right() + px(1.), "{b:?} vs {header:?}");
        assert!(b.left() >= header.left() - px(1.), "{b:?} vs {header:?}");
        assert!((b.center().y - header.center().y).abs() <= px(2.));
    }

    app.click("council.new");
    wait_until(&mut app, |cx| cx.find("council.form.start").is_some());
    let form = app.find("council.form.sheet").unwrap().bounds();
    let step2 = app.find("council.form.step.2").unwrap().bounds();
    let start = app.find("council.form.start").unwrap().bounds();
    assert!(step2.right() <= form.right() + px(1.));
    app.update(|w, cx| {
        w.render_frame(cx);
        for i in 0usize..2 {
            let row = w.within("council.form.mode").find(i).bounds();
            assert!(row.right() <= form.right() + px(1.), "{row:?} vs {form:?}");
        }
    });
    assert!(start.right() <= form.right() && start.bottom() <= form.bottom());
    assert!(start.left() >= form.left() && start.top() >= form.top());
}

#[gpui_kit::test]
fn council_live_participants_and_stats_toggle_keep_stable_bounds(cx: &mut TestAppContext) {
    use detached_core::council::record::{End, Event, Gate, Record, Started, Subject};
    use detached_core::council::run;
    use detached_core::host::{Class, Finding as HostFinding, Severity};
    use kernel::council::live::{self, Phase, Status};
    use serde_json::json;
    use std::collections::BTreeMap;

    let long_role = "very-long-participant-role-name-that-must-truncate-in-stats-table";
    let mut app = open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "reviewed");
        sb.git(&r, &["switch", "-qc", "feat"]);
        sb.commit(&r, "a.txt", "let x = 1\n", "feat");
        let head = sb.git(&r, &["rev-parse", "HEAD"]);
        mark_trusted(sb, &r);
        let finding = json!({"action": "report_finding", "args": {"severity": "major",
            "class": "correctness", "title": "x is one", "body": "It is one.", "file": "a.txt",
            "line": 1, "quote": "let x = 1", "lenses": ["bugs"]}});
        let verdict = json!({"action": "report_verdict", "args": {"finding": "f1-1",
            "verdict": "confirmed", "quote": "let x = 1"}});
        live_mode(
            sb,
            &format!("act {finding};act {DONE}"),
            &format!("act {verdict};act {DONE}"),
        );

        let dir = run::dir(&sb.state, &r, "stats-long", "01-review").unwrap();
        let rec = Record::create(&dir).unwrap();
        let now = detached_core::council::record::now();
        rec.append(
            now,
            &Event::RunStarted(Box::new(Started {
                subject: Subject {
                    repo: r.display().to_string(),
                    branch: "feat".into(),
                    remote: false,
                    base: "main".into(),
                    base_sha: head.clone(),
                    head_sha: head,
                    of: Default::default(),
                },
                mode: "review".into(),
                trusted: true,
                seats: vec![],
                prompts: BTreeMap::new(),
                cli: None,
                schema: 1,
                limits: vec![],
                priors: vec![],
                untrusted: false,
                budget: None,
                codex: false,
                ask: None,
                depth: Default::default(),
                lenses: vec![],
                session: None,
                who: Default::default(),
            })),
        )
        .unwrap();
        rec.append(
            now + 1,
            &Event::Finding {
                participant: long_role.into(),
                id: "f1".into(),
                finding: HostFinding {
                    severity: Severity::Major,
                    class: Class::Correctness,
                    title: "Stats finding".into(),
                    body: "Body".into(),
                    fix: None,
                    file: "a.txt".into(),
                    line: 1,
                    end_line: None,
                    quote: "let x = 1".into(),
                    lenses: vec![long_role.into()],
                },
                unverified: None,
            },
        )
        .unwrap();
        rec.append(
            now + 2,
            &Event::RunEnded(End::Done {
                gate: Some(Gate::Block),
            }),
        )
        .unwrap();
    });

    app.simulate_resize(gpui_kit::size(px(900.), px(760.)));
    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| {
        cx.find("council.form.trust").is_some() && ready(cx, "council.form.start")
    });
    app.click("council.form.start");
    wait_until(&mut app, |cx| cx.find("council.live").is_some());
    wait_watched(&mut app, round_over);

    let council = app.update(|_, cx| live::all(cx).into_iter().next().unwrap());
    app.update(|w, cx| {
        council.update(cx, |c, cx| {
            c.phase = Phase::Running;
            c.live[0].status = Status::Running;
            c.state.participants[0].actual = None;
            c.state.participants[0].activity.clear();
            c.state.participants[0].tokens = 0;
            cx.notify();
        });
        w.render_frame(cx);
    });
    wait_until(&mut app, |cx| {
        cx.find(("council.participant.live", 0usize)).is_some()
    });
    assert!(app.find("notices").is_none(), "a run stays on its page");
    let card_plain = bounds_of(&mut app, ("council.participant.live", 0usize));

    app.update(|w, cx| {
        council.update(cx, |c, cx| {
            c.state.participants[0].actual =
                Some("claude-opus-9-very-long-model-identifier".into());
            c.state.participants[0].activity =
                "Inspecting crates/app/src/council/live.rs for layout stability regressions".into();
            cx.notify();
        });
        w.render_frame(cx);
    });
    let card_active = bounds_of(&mut app, ("council.participant.live", 0usize));
    assert_eq!(card_active.size.height, card_plain.size.height);

    app.update(|w, cx| {
        council.update(cx, |c, cx| {
            c.live[0].status = Status::Degraded;
            c.state.participants[0].cause = "rate limit exceeded".into();
            cx.notify();
        });
        w.render_frame(cx);
    });
    wait_until(&mut app, |cx| cx.find(("council.retry", 0usize)).is_some());
    let card_degraded = bounds_of(&mut app, ("council.participant.live", 0usize));
    let retry = app.find(("council.retry", 0usize)).unwrap().bounds();
    assert_eq!(card_degraded.size.height, card_plain.size.height);
    assert!(retry.right() <= card_degraded.right() + px(1.));
    assert!(retry.bottom() <= card_degraded.bottom() + px(1.));

    app.simulate_resize(gpui_kit::size(px(760.), px(760.)));
    let repo_path = app.sb.path("repos/reviewed").display().to_string();
    app.workspace(|w, cx| {
        w.show(Doc::CouncilStats { repo: repo_path }, cx);
    });
    let row = format!("council.stats.lens.{long_role}");
    wait_until(&mut app, |cx| {
        cx.find(row.clone()).is_some() && cx.find("council.stats.loading").is_none()
    });
    let page = bounds_of(&mut app, "council.stats");
    let before = bounds_of(&mut app, row.clone());
    assert!(before.right() <= page.right() + px(1.));
    app.click(row.clone());
    settle(&app);
    assert!(app.find(("council.stats.metric", 0usize)).is_some());
    assert_eq!(bounds_of(&mut app, row), before);
}

#[gpui_kit::test]
fn council_repo_picker_switches_rounds_stats_form_and_status_prefix(cx: &mut TestAppContext) {
    use kernel::council::live;

    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let api = repo(sb, "api");
        let web = repo(sb, "web");
        sb.git(&api, &["switch", "-qc", "feat-api"]);
        sb.commit(&api, "api.txt", "api\n", "api change");
        sb.git(&web, &["switch", "-qc", "feat-web"]);
        sb.commit(&web, "web.txt", "web\n", "web change");
        copy_round(&api, "agent-host-plan");
        copy_round(&web, "foundation-8-watcher");
    });
    let api = app.sb.path("repos/api").display().to_string();
    let web = app.sb.path("repos/web").display().to_string();
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    open_tab(&mut app, "tab.council");

    wait_until(&mut app, |cx| {
        cx.find("council.task.agent-host-plan").is_some()
            && label(cx, "council.repo").as_deref() == Some("api")
    });

    let pick_repo = |app: &mut VisualTestContext, trigger: &str, name: &str| {
        app.click(trigger.to_string());
        let item = (1usize..8)
            .find(|&i| label(app, ("repo", i)).as_deref() == Some(name))
            .expect("the repository in the menu");
        app.click(("repo", item));
    };

    pick_repo(&mut app, "council.repo", "web");
    wait_until(&mut app, |cx| {
        cx.find("council.task.foundation-8-watcher").is_some()
    });
    assert!(app.find("council.task.agent-host-plan").is_none());
    assert_eq!(
        app.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(api.clone())
    );
    assert_eq!(
        app.update(|_, cx| detached_app::dock::active_repo(cx)),
        Some(web.clone())
    );

    app.click("council.list.stats");
    wait_until(&mut app, |cx| {
        label(cx, "usage.council.repo").as_deref() == Some("web")
    });
    assert_eq!(
        app.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(api.clone())
    );

    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| {
        cx.find("council.form.trust").is_some()
            && label(cx, "council.form.repo").as_deref() == Some("web")
    });
    pick_repo(&mut app, "council.form.repo", "api");
    wait_until(&mut app, |cx| {
        label(cx, "council.form.repo").as_deref() == Some("api")
            && cx.find("council.form.trust").is_some()
    });
    pick_repo(&mut app, "council.form.repo", "web");
    wait_until(&mut app, |cx| {
        label(cx, "council.form.repo").as_deref() == Some("web")
            && cx.find("council.form.trust").is_some()
            && ready(cx, "council.form.start")
    });

    app.click("council.form.start");
    wait_until(&mut app, |cx| cx.find("council.live").is_some());
    assert_eq!(
        app.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(api)
    );
    let council = app.update(|_, cx| live::all(cx).into_iter().next().unwrap());
    assert_eq!(app.update(|_, cx| council.read(cx).repo.clone()), web);
}

#[gpui_kit::test]
fn live_participants_render_as_one_line_rows_hiding_empty_tokens_with_tooltip_details(
    cx: &mut TestAppContext,
) {
    use kernel::council::live::{self, Phase, Status};
    use serde_json::json;

    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "reviewed");
        sb.git(&r, &["switch", "-qc", "feat"]);
        sb.commit(&r, "a.txt", "let x = 1\n", "feat");
        mark_trusted(sb, &r);
        let finding = json!({"action": "report_finding", "args": {"severity": "major",
            "class": "correctness", "title": "x is one", "body": "It is one.", "file": "a.txt",
            "line": 1, "quote": "let x = 1", "lenses": ["bugs"]}});
        let verdict = json!({"action": "report_verdict", "args": {"finding": "f1-1",
            "verdict": "confirmed", "quote": "let x = 1"}});
        live_mode(
            sb,
            &format!("act {finding};act {DONE}"),
            &format!("act {verdict};act {DONE}"),
        );
    });

    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| {
        cx.find("council.form.trust").is_some() && ready(cx, "council.form.start")
    });
    app.click("council.form.start");
    wait_watched(&mut app, round_over);

    let council = app.update(|_, cx| live::all(cx).into_iter().next().unwrap());
    app.update(|w, cx| {
        council.update(cx, |c, cx| {
            c.phase = Phase::Running;
            c.live[0].status = Status::Running;
            c.state.participants[0].actual = Some("claude-opus-9".into());
            c.state.participants[0].activity.clear();
            c.state.participants[0].raised = 0;
            c.state.participants[0].tokens = 0;
            cx.notify();
        });
        w.render_frame(cx);
    });

    let row_texts = |app: &mut VisualTestContext| {
        let id = ElementId::from(("council.participant.live", 0usize));
        app.update(|w, cx| {
            w.render_frame(cx);
            texts(w)
                .into_iter()
                .filter(|t| t.path().contains(&id))
                .map(|t| t.text().to_string())
                .collect::<Vec<_>>()
        })
    };

    let row = app.find(("council.participant.live", 0usize)).unwrap();
    assert!(row.bounds().size.height <= kit::tokens::height::row() + px(1.));
    let idle = row_texts(&mut app);
    assert!(idle.iter().any(|t| t == "running"), "{idle:?}");
    assert!(
        !idle.iter().any(|t| t.contains("0 tokens") || t == "0"),
        "{idle:?}"
    );
    let tip = description(&mut app, ("council.participant.live", 0usize));
    assert!(
        tip.contains("claude-opus-9 (requested opus)")
            && tip.contains("0 found")
            && tip.contains("attempt 1"),
        "{tip}"
    );

    app.update(|w, cx| {
        council.update(cx, |c, cx| {
            c.state.participants[0].activity = "Reading watch.rs".into();
            c.state.participants[0].tokens = 4_200;
            cx.notify();
        });
        w.render_frame(cx);
    });
    let active = app.find(("council.participant.live", 0usize)).unwrap();
    assert!(active.bounds().size.height <= kit::tokens::height::row() + px(1.));
    let active_texts = row_texts(&mut app);
    assert!(
        active_texts.iter().any(|t| t.contains("Reading watch.rs")),
        "{active_texts:?}"
    );
    let tip = description(&mut app, ("council.participant.live", 0usize));
    assert!(
        tip.contains("4.2k") && tip.contains("Reading watch.rs"),
        "{tip}"
    );
}

#[gpui_kit::test]
fn a_row_of_the_statistics_folds_out_what_stands_behind_it(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        let repo = repo(sb, "reviewed");
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures/council");
        for task in fs::read_dir(&source).unwrap() {
            for run in fs::read_dir(task.unwrap().path()).unwrap() {
                let run = run.unwrap().path();
                let rel = run.strip_prefix(&source).unwrap();
                let dest = repo.join(".git/detached/council").join(rel);
                fs::create_dir_all(&dest).unwrap();
                fs::copy(run.join("events.jsonl"), dest.join("events.jsonl")).unwrap();
            }
        }
    });
    open_tab(&mut app, "tab.council");
    wait_until(&mut app, |cx| cx.find("council.task.feat").is_some());
    app.click("council.list.stats");
    wait_until(&mut app, |cx| cx.find("council.stats.role.bugs").is_some());

    let row = app.find("council.stats.role.bugs").unwrap().bounds();
    assert!(row.size.height <= kit::tokens::height::row() + px(1.));

    app.click("council.stats.role.bugs");
    assert!(app.find(("council.stats.metric", 0usize)).is_some());
    app.click("council.stats.role.bugs");
    assert!(app.find(("council.stats.metric", 0usize)).is_none());
}

#[gpui_kit::test]
fn a_kept_branch_is_thrown_away_after_a_yes(cx: &mut TestAppContext) {
    use detached_core::council::record::{Event, Record};

    let mut app = open_app_with(cx, |sb| {
        let r = repo(sb, "reviewed");
        sb.commit(&r, "a.txt", "one\n", "init");
        sb.git(&r, &["branch", "kept"]);
        let dir = detached_core::council::run::dir(&sb.state, &r, "main", "01-review").unwrap();
        let kept = Event::Kept {
            participant: "f1".into(),
            branch: "kept".into(),
            dirty: false,
        };
        Record::create(&dir).unwrap().append(0, &kept).unwrap();
    });
    let repo = app.sb.path("repos/reviewed");
    open_tab(&mut app, "tab.council");
    open_round(&mut app, "main", "01-review");

    for answer in ["council.sure.cancel", "council.sure.go"] {
        wait_until(&mut app, |cx| {
            cx.find(("council.discard", 0usize)).is_some()
        });
        app.click(("council.discard", 0usize));
        let says = label(&mut app, "council.sure.says");
        assert_eq!(
            says.as_deref(),
            Some("The branch and its commits are deleted for good.")
        );
        assert_eq!(app.sb.git(&repo, &["branch", "--list", "kept"]), "kept");
        app.click(answer);
        settle(&app);
    }
    wait_until(&mut app, |cx| cx.find(("council.kept", 0usize)).is_none());
    assert_eq!(app.sb.git(&repo, &["branch", "--list", "kept"]), "");
}

#[gpui_kit::test]
fn status_pill_clears_when_the_last_run_ends_between_ticks(cx: &mut TestAppContext) {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    use gpui_kit::AppContext;
    use kernel::council::live::{self, Phase};

    struct TickProbe {
        _tick: gpui_kit::Task<()>,
    }

    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "reviewed");
        sb.git(&r, &["switch", "-qc", "feat"]);
        sb.commit(&r, "a.txt", "let x = 1\n", "feat");
        mark_trusted(sb, &r);
        let dir = &sb.state.config_dir;
        let mode =
            "+++\ngraph = [\"find\"]\n[[seat]]\nrole = \"f1\"\nmodel = \"opus\"\n+++\nReview it.\n";
        write(&dir.join("modes"), [("review.md", mode)]);
        let role = format!("+++\nlenses = [\"bugs\"]\n+++\nfake: wait go;act {DONE}\n");
        write(&dir.join("roles"), [("f1.md", role)]);
    });

    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| {
        cx.find("council.form.trust").is_some() && ready(cx, "council.form.start")
    });
    app.click("council.form.start");
    open_tab(&mut app, "tab.docs");
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| {
            let runs = live::all(cx);
            let mut runs = runs.iter().map(|p| &p.read(cx).phase);
            runs.any(|p| matches!(p, Phase::Preparing | Phase::Running))
        })
    });

    let active_notifies = Rc::new(Cell::new(0usize));
    let inactive_notifies = Rc::new(Cell::new(0usize));
    let (active_count, inactive_count) = (active_notifies.clone(), inactive_notifies.clone());
    let (_probe, _obs) = app.update(|_, cx| {
        let probe = cx.new(|cx| TickProbe {
            _tick: detached_app::council::live::ticking(cx),
        });
        let obs = cx.observe(&probe, move |_, cx| {
            let active = live::all(cx)
                .iter()
                .any(|p| matches!(p.read(cx).phase, Phase::Preparing | Phase::Running));
            let cell = if active {
                &active_count
            } else {
                &inactive_count
            };
            cell.set(cell.get() + 1);
        });
        (probe, obs)
    });
    app.executor().advance_clock(Duration::from_secs(1));
    settle(&app);
    assert!(active_notifies.get() >= 1, "expected tick while active");
    assert_eq!(inactive_notifies.get(), 0);

    let council = app.update(|_, cx| live::all(cx).into_iter().next().unwrap());
    fs::write(app.sb.path("claude/go"), "").unwrap();
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| council.read(cx).phase == Phase::Ended)
    });

    // A view relying only on ticking still receives one final notify after the last run ends.
    app.executor().advance_clock(Duration::from_secs(1));
    settle(&app);
    assert_eq!(
        inactive_notifies.get(),
        1,
        "ticking must notify once more when active runs drop to empty"
    );
    app.executor().advance_clock(Duration::from_secs(2));
    settle(&app);
    assert_eq!(inactive_notifies.get(), 1);
}

#[gpui_kit::test]
fn status_pill_shows_full_verifier_total_paused_and_offline_states(cx: &mut TestAppContext) {
    use detached_core::council::marks::{BLOCK, Council as Limits, Mark};
    use detached_core::council::mode::Stage;
    use detached_core::council::record::{End, Status as RecordStatus};
    use kernel::council::live::{self, Phase, Status};
    use serde_json::json;

    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "reviewed");
        sb.git(&r, &["switch", "-qc", "feat"]);
        sb.commit(&r, "a.txt", "line 1\nline 2\nline 3\nline 4\n", "feat");
        let mark = Mark {
            name: r.display().to_string(),
            ..Mark::default()
        };
        sb.state
            .set_block(
                BLOCK,
                Limits {
                    repos: vec![mark],
                    cap: Some(3),
                    ..Limits::default()
                },
            )
            .unwrap();
        let finding = |line: u32| {
            let q = format!("line {line}");
            let args = json!({"severity": "major", "class": "correctness",
                "title": format!("issue {line}"), "body": "b", "file": "a.txt",
                "line": line, "quote": q, "lenses": ["bugs"]});
            format!("act {}", json!({"action": "report_finding", "args": args}))
        };
        let finder = format!(
            "{};{};{};{};act {DONE}",
            finding(1),
            finding(2),
            finding(3),
            finding(4)
        );
        live_mode(sb, &finder, &format!("wait go;act {DONE}"));
    });

    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| {
        cx.find("council.form.trust").is_some() && ready(cx, "council.form.start")
    });
    app.click("council.form.start");
    wait_until(&mut app, |cx| cx.find("council.live").is_some());

    let council = app.update(|_, cx| live::all(cx).into_iter().next().unwrap());
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| {
            let c = council.read(cx);
            c.state.stage == Some(Stage::Verify)
                && c.state.reported(Stage::Verify) == (0, 3)
                && c.live.iter().filter(|l| l.stage == Stage::Verify).count() == 4
                && c.live
                    .iter()
                    .any(|l| l.stage == Stage::Verify && l.status == Status::Queued)
        })
    });

    let rail = label(&mut app, "council.rail").unwrap();
    assert_eq!(rail, "3 reviewers at work, 1 waits for a turn");
    assert!(!rail.contains("verify") && !rail.contains("find") && !rail.contains("merge"));
    let board = |app: &mut TestApp| {
        app.update(|_, cx| {
            let scope = kernel::workspace::Workspace::get(cx).scope().id().clone();
            detached_app::chat::board::cards(&scope, detached_core::sessions::MAIN, cx)
                .into_iter()
                .find(|c| matches!(c.kind, detached_app::chat::board::CardKind::Council { .. }))
        })
    };
    let board_step = |app: &mut TestApp| board(app).and_then(|c| c.step);
    assert_eq!(board_step(&mut app).as_deref(), Some("0 of 4 done"));

    app.update(|w, cx| {
        council.update(cx, |c, cx| {
            c.state.paused = Some("The budget of 50 tokens is reached".into());
            cx.notify();
        });
        w.render_frame(cx);
    });
    let paused = label(&mut app, "council.paused").unwrap();
    assert!(paused.contains("The budget of 50 tokens"), "{paused}");
    let twice = app.update(|w, _| texts(w).iter().any(|t| t.text().starts_with("Paused: ")));
    assert!(!twice, "the header says it already");
    assert_eq!(label(&mut app, "council.resume").as_deref(), Some("Go on"));
    let rail = label(&mut app, "council.rail");
    assert_eq!(rail.as_deref(), Some("Paused until you press Go on"));
    assert_eq!(label(&mut app, "council.state").as_deref(), Some("Paused"));

    app.update(|w, cx| {
        council.update(cx, |c, cx| {
            c.offline = Some(1);
            cx.notify();
        });
        w.render_frame(cx);
    });
    assert!(app.find("council.resume").is_none());
    let rail = label(&mut app, "council.rail");
    assert_eq!(rail.as_deref(), Some("Goes on by itself"));

    // A stage with 0 participants omits the 0/0 fraction.
    app.update(|w, cx| {
        council.update(cx, |c, cx| {
            c.offline = None;
            c.state.paused = None;
            c.state.stage = Some(Stage::Merge);
            cx.notify();
        });
        w.render_frame(cx);
    });
    let empty_stage = label(&mut app, "council.rail").unwrap();
    assert!(
        !empty_stage.contains("0/0") && !empty_stage.contains("merge"),
        "{empty_stage}"
    );
    assert_eq!(board_step(&mut app).as_deref(), Some("Preparing"));

    fs::write(app.sb.path("claude/go"), "").unwrap();
    app.update(|_, cx| council.update(cx, |c, cx| c.cancel(cx)));
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| council.read(cx).phase == Phase::Ended)
    });

    app.update(|_, cx| {
        council.update(cx, |c, _| {
            c.state.ended = Some(End::Done { gate: None });
            for p in &mut c.state.participants {
                p.status = RecordStatus::Degraded;
            }
        })
    });
    let card = board(&mut app).unwrap();
    assert_eq!(card.status, "Failed");
    let why = "Failed: no reviewer reported";
    assert_eq!(card.report.as_deref(), Some(why));
}

#[gpui_kit::test]
fn remote_status_pill_marks_stale_on_disconnect_and_clears_when_mirrored_run_ends(
    cx: &mut TestAppContext,
) {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::Arc;

    use detached_core::council::run::Start;
    use detached_core::error::Error;
    use futures::StreamExt;
    use futures::channel::mpsc;
    use gpui_kit::{AppContext, Subscription, Task};
    use kernel::calls::{self, Pipe};
    use kernel::council::live::{self, Phase};
    use kernel::remote::{LinkState, Remote};

    struct ObserveProbe {
        _runs: Subscription,
    }

    let host = cx.new_app();
    let sb = Sandbox::new();
    claude(&sb, &detached_core::testutil::claude::fake());
    let reviewed = repo(&sb, "reviewed");
    sb.git(&reviewed, &["switch", "-qc", "feat"]);
    sb.commit(&reviewed, "a.txt", "let x = 1\n", "feat");
    mark_trusted(&sb, &reviewed);
    let dir = &sb.state.config_dir;
    let mode =
        "+++\ngraph = [\"find\"]\n[[seat]]\nrole = \"f1\"\nmodel = \"opus\"\n+++\nReview it.\n";
    write(&dir.join("modes"), [("review.md", mode)]);
    let role = format!("+++\nlenses = [\"bugs\"]\n+++\nfake: wait go;act {DONE}\n");
    write(&dir.join("roles"), [("f1.md", role)]);
    let gate_file = sb.path("claude/go");
    let path = reviewed.display().to_string();
    sb.state.add_folder(None, path.clone()).unwrap();
    let home = sb.state.get_settings().workspaces[0].id.clone();
    let Sandbox { dir: _host, state } = sb;
    host.executor().allow_parking();
    host.update(|cx| kernel::init(Arc::new(state), cx));

    let mut app = open_app_with(cx, |sb| {
        repo(sb, "local");
    });
    let online = Rc::new(Cell::new(true));
    let feeds = Rc::new(RefCell::new(
        Vec::<Task<detached_core::error::Result<()>>>::new(),
    ));
    let (tx, mut rx) = mpsc::unbounded::<Pipe>();
    let served = feeds.clone();
    let _accept = host.update(|cx| {
        kernel::spawn(cx, async move |cx| {
            while let Some(pipe) = rx.next().await {
                let task = cx.update(|cx| calls::serve_local(cx, pipe));
                served.borrow_mut().push(task);
            }
        })
    });
    let flag = online.clone();
    let remote = app.update(|_, cx| {
        let remote = Remote::connect(
            "home".into(),
            home.clone(),
            move || {
                if !flag.get() {
                    return std::future::ready(Err(Error::Other("offline".into())));
                }
                std::future::ready(open_test_pipe(&tx))
            },
            cx,
        );
        detached_app::remote::register_host("Home".into(), remote.clone(), cx);
        remote
    });
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    app.update(|_, cx| detached_app::remote::switch_to_host(remote.clone(), cx));
    settle(&app);

    let scope = app.update(|_, cx| remote.read(cx).scope().clone());
    let start = Start {
        repo: path,
        branch: "feat".into(),
        base: "main".into(),
        mode: "review".into(),
        ..Default::default()
    };
    let task = app.update(|_, cx| scope.preview_council(cx, start.clone()));
    let preview = app.foreground_executor().block_test(task).unwrap();
    let task = app.update(|_, cx| {
        scope.start_council(
            cx,
            Start {
                head: Some(preview.subject.head_sha),
                ..start
            },
        )
    });
    let id = app.foreground_executor().block_test(task).unwrap();

    wait_until(&mut app, |cx| {
        cx.update(|_, cx| {
            live::find_in(scope.id(), cx, &id.repo, &id.task, &id.run)
                .is_some_and(|p| p.read(cx).phase == Phase::Running)
        })
    });
    let doc = Doc::Council {
        repo: id.repo.clone(),
        task: id.task.clone(),
        round: id.run.clone(),
    };
    app.workspace(|w, cx| w.show(doc, cx));
    wait_until(&mut app, |cx| {
        label(cx, "council.rail").is_some_and(|l| !l.contains("stale"))
    });

    online.set(false);
    feeds.borrow_mut().clear();
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Reconnecting)
    });
    wait_until(&mut app, |cx| {
        label(cx, "council.rail").is_some_and(|l| l.contains("· stale"))
    });

    online.set(true);
    app.update(|_, cx| remote.read(cx).retry());
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
            && label(cx, "council.rail").is_some_and(|l| !l.contains("stale"))
    });

    let observed = Rc::new(Cell::new(0usize));
    let count = observed.clone();
    let (_probe, _obs) = app.update(|_, cx| {
        let probe = cx.new(|cx| ObserveProbe {
            _runs: live::observe_runs(cx),
        });
        let obs = cx.observe(&probe, move |_, _| count.set(count.get() + 1));
        (probe, obs)
    });

    fs::write(&gate_file, "").unwrap();
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| {
            live::find_in(scope.id(), cx, &id.repo, &id.task, &id.run)
                .is_some_and(|p| p.read(cx).phase == Phase::Ended)
        })
    });
    assert!(
        observed.get() >= 1,
        "mirrored council update must notify observe_runs"
    );
}

#[gpui_kit::test]
fn dialectic_summary_shows_changed_mind_open_disagreements_and_stats_compare(
    cx: &mut TestAppContext,
) {
    use detached_core::council::debate::Fact;
    use detached_core::council::mode::{Seat, Stage};
    use detached_core::council::record::{End, Event, Of, Record, Started, Subject};
    use detached_core::council::run;
    use detached_core::host::{Class, Finding, Severity, Synthesis};
    use std::collections::BTreeMap;

    let mut app = open_app_with(cx, |sb| {
        let r = repo(sb, "reviewed");
        let head = sb.git(&r, &["rev-parse", "HEAD"]);
        let now = detached_core::council::record::now();
        let make_finding = |file: &str, line: u32, title: &str| Finding {
            severity: Severity::Major,
            class: Class::Correctness,
            title: title.into(),
            body: "detail".into(),
            fix: None,
            file: file.into(),
            line,
            end_line: None,
            quote: "q".into(),
            lenses: vec![],
        };
        let seat = |role: &str, provider: &str, model: &str| Seat {
            role: role.into(),
            provider: provider.into(),
            model: model.into(),
            effort: "high".into(),
        };

        let dir = run::dir(&sb.state, &r, "question_cache", "01-dialectic").unwrap();
        let rec = Record::create(&dir).unwrap();
        rec.append(
            now,
            &Event::RunStarted(Box::new(Started {
                subject: Subject {
                    repo: r.display().to_string(),
                    branch: "main".into(),
                    remote: false,
                    base: "main".into(),
                    base_sha: head.clone(),
                    head_sha: head.clone(),
                    of: Of::Question {
                        text: "Cache in memory?".into(),
                    },
                },
                mode: "dialectic".into(),
                trusted: true,
                seats: vec![
                    seat("thesis", "claude", "opus"),
                    seat("antithesis", "codex", ""),
                ],
                prompts: BTreeMap::new(),
                cli: None,
                schema: 1,
                limits: vec![],
                priors: vec![],
                untrusted: false,
                budget: None,
                codex: false,
                ask: None,
                depth: Default::default(),
                lenses: vec![],
                session: None,
                who: Default::default(),
            })),
        )
        .unwrap();
        rec.append(
            now + 1,
            &Event::ParticipantStarted {
                participant: "thesis".into(),
                role: "thesis".into(),
                lenses: vec![],
                stage: Stage::Find,
                model: "opus".into(),
                effort: "high".into(),
                actual: None,
                attempt: 1,
                session: None,
            },
        )
        .unwrap();
        rec.append(
            now + 2,
            &Event::Usage {
                participant: "thesis".into(),
                tokens: 300_000,
                cost: None,
            },
        )
        .unwrap();
        rec.append(
            now + 3,
            &Event::Finding {
                participant: "thesis".into(),
                id: "thesis-1".into(),
                finding: make_finding("a.txt", 1, "shared issue"),
                unverified: None,
            },
        )
        .unwrap();
        rec.append(
            now + 4,
            &Event::Finding {
                participant: "thesis".into(),
                id: "thesis-2".into(),
                finding: make_finding("b.txt", 2, "debate only issue"),
                unverified: None,
            },
        )
        .unwrap();
        rec.append(
            now + 5,
            &Event::Fact(Fact {
                question: "Where is cache read?".into(),
                answer: "a.txt:1 reads cache".into(),
                asked_by: "thesis".into(),
                model: "haiku".into(),
            }),
        )
        .unwrap();
        rec.append(
            now + 6,
            &Event::Synthesis {
                participant: "synthesize".into(),
                synthesis: Synthesis {
                    recommendation: "Cache in memory".into(),
                    why: "Benchmarks settle throughput.\n\
                          CHANGED_MIND: antithesis: bench showed 4x speedup\n\
                          CHANGED_MIND: antithesis: second note on eviction\n\
                          OPEN_DISAGREEMENT: Memory cap policy left for the owner"
                        .into(),
                },
            },
        )
        .unwrap();
        rec.append(now + 7, &Event::RunEnded(End::Done { gate: None }))
            .unwrap();

        let single_dir = run::dir(&sb.state, &r, "question_cache", "02-single").unwrap();
        let srec = Record::create(&single_dir).unwrap();
        srec.append(
            now + 10,
            &Event::RunStarted(Box::new(Started {
                subject: Subject {
                    repo: r.display().to_string(),
                    branch: "main".into(),
                    remote: false,
                    base: "main".into(),
                    base_sha: head.clone(),
                    head_sha: head,
                    of: Of::Question {
                        text: "Cache in memory?".into(),
                    },
                },
                mode: "self-check".into(),
                trusted: true,
                seats: vec![seat("facts", "claude", "opus")],
                prompts: BTreeMap::new(),
                cli: None,
                schema: 1,
                limits: vec![],
                priors: vec![],
                untrusted: false,
                budget: None,
                codex: false,
                ask: None,
                depth: Default::default(),
                lenses: vec![],
                session: None,
                who: Default::default(),
            })),
        )
        .unwrap();
        srec.append(
            now + 11,
            &Event::ParticipantStarted {
                participant: "facts".into(),
                role: "facts".into(),
                lenses: vec![],
                stage: Stage::Find,
                model: "opus".into(),
                effort: "high".into(),
                actual: None,
                attempt: 1,
                session: None,
            },
        )
        .unwrap();
        srec.append(
            now + 12,
            &Event::Usage {
                participant: "facts".into(),
                tokens: 100_000,
                cost: None,
            },
        )
        .unwrap();
        srec.append(
            now + 13,
            &Event::Finding {
                participant: "facts".into(),
                id: "facts-1".into(),
                finding: make_finding("a.txt", 1, "shared issue"),
                unverified: None,
            },
        )
        .unwrap();
        srec.append(now + 14, &Event::RunEnded(End::Done { gate: None }))
            .unwrap();
    });

    open_tab(&mut app, "tab.council");
    open_round(&mut app, "question_cache", "01-dialectic");
    wait_until(&mut app, |cx| cx.find("council.outcome").is_some());

    assert_eq!(
        label(&mut app, "council.synthesis").as_deref(),
        Some("Recommended: Cache in memory · Benchmarks settle throughput.")
    );
    assert_eq!(
        label(&mut app, "council.changed.antithesis").as_deref(),
        Some("Changed mind · antithesis · bench showed 4x speedup")
    );
    assert_eq!(
        label(&mut app, "council.changed.antithesis-1").as_deref(),
        Some("Changed mind · antithesis · second note on eviction")
    );
    assert_eq!(
        label(&mut app, "council.disagreement.0").as_deref(),
        Some("Open disagreement for owner · Memory cap policy left for the owner")
    );
    assert_eq!(
        label(&mut app, "council.fact.0").as_deref(),
        Some("Scout fact · Where is cache read? · a.txt:1 reads cache")
    );

    open_tab(&mut app, "tab.council");
    app.click("council.list.stats");
    wait_until(&mut app, |cx| {
        cx.find("council.stats.debate.question_cache").is_some()
    });
    assert_eq!(
        label(&mut app, "council.stats.debate.question_cache").as_deref(),
        Some(
            "question_cache · debate 2 (1 unique, 300.0k) vs single 1 (0 unique, 100.0k) · 1 shared"
        )
    );
}

#[gpui_kit::test]
fn agent_council_keeps_picked_tab_while_person_council_opens_and_shows_truthful_screen(
    cx: &mut TestAppContext,
) {
    use detached_core::adapters::{BLOCK as ADAPTERS, CLAUDE, Config, CouncilStart};
    use detached_core::backend::{Kind as ChatKind, Spec};
    use detached_core::host::{CouncilAct, CouncilOver};
    use kernel::council::{
        launch,
        live::{self, Phase},
    };
    use kernel::session::{Session, State as RunState};

    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "reviewed");
        sb.git(&r, &["switch", "-qc", "feat"]);
        sb.commit(&r, "a.txt", "let x = 1\n", "feat");
        mark_trusted(sb, &r);
        sb.state
            .change_block(ADAPTERS, |c: &mut Config| c.council = CouncilStart::Free)
            .unwrap();
        let dir = &sb.state.config_dir;
        let mode = "+++\ngraph = [\"find\"]\n[[seat]]\nrole = \"f1\"\nmodel = \"opus\"\n[[seat]]\nrole = \"f2\"\nmodel = \"sonnet\"\n+++\nReview it.\n";
        write(&dir.join("modes"), [("review.md", mode)]);
        let role = format!("+++\nlenses = [\"bugs\"]\n+++\nfake: wait go;act {DONE}\n");
        write(
            &dir.join("roles"),
            [("f1.md", role.clone()), ("f2.md", role)],
        );
    });

    let repo_path = app.sb.path("repos/reviewed").display().to_string();
    open_tab(&mut app, "tool.Changes");
    let tabs = |app: &mut TestApp| {
        app.update(|_, cx| {
            let area = detached_app::dock::current_area(cx).unwrap();
            let docs = detached_app::dock::docs(area.read(cx)).into_iter();
            let docs: Vec<_> = docs.map(|(_, tab)| tab.read(cx).id()).collect();
            docs
        })
    };
    let stood = tabs(&mut app);
    let before = app.workspace(|w, cx| w.view(cx).shown().cloned());
    assert!(matches!(before, Some(Doc::Tool { ref name, .. }) if name == "changes"));

    let session =
        app.update(|_, cx| Session::open(Spec::new(&CLAUDE, &repo_path, ChatKind::Chat), None, cx));
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| session.read(cx).state == RunState::Idle)
    });
    let act = CouncilAct {
        mode: "review".into(),
        over: CouncilOver::Branch {
            branch: "feat".into(),
            base: Some("main".into()),
        },
        repo: Some(repo_path),
        intent: Some("check feat".into()),
        focus: Some("bugs".into()),
        criteria: None,
        paths: vec![],
        depth: None,
        lenses: vec![],
        who: Default::default(),
    };
    let started = app.update(|_, cx| launch::start(cx, session.clone(), act));
    app.foreground_executor().block_test(started).unwrap();
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| {
            live::all(cx)
                .iter()
                .any(|c| c.read(cx).phase == Phase::Running)
        })
    });
    assert_eq!(app.workspace(|w, cx| w.view(cx).shown().cloned()), before);
    assert_eq!(tabs(&mut app), stood);

    let agent_run = app.update(|_, cx| live::all(cx).into_iter().next().unwrap());
    app.update(|_, cx| agent_run.update(cx, |c, cx| c.cancel(cx)));
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| agent_run.read(cx).phase == Phase::Ended)
    });

    // Let the transient "Council started" toast expire before clicking Start at the bottom right.
    app.executor()
        .advance_clock(std::time::Duration::from_secs(20));
    settle(&app);

    // Person-started Council opens at once and reports truthful live state.
    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| {
        cx.find("council.form.trust").is_some() && ready(cx, "council.form.start")
    });
    app.click("council.form.start");
    wait_until_or(
        &mut app,
        |cx| {
            cx.workspace(|w, cx| matches!(w.view(cx).shown(), Some(Doc::Council { .. })))
                && label(cx, "council.reported").as_deref() == Some("0/2 reported")
        },
        |cx| {
            let shown = cx.workspace(|w, cx| w.view(cx).shown().cloned());
            let reported = label(cx, "council.reported");
            let rail = label(cx, "council.rail");
            let failed = label(cx, "council.failed");
            let err = label(cx, "council.form.error");
            let runs = cx.update(|_, cx| {
                live::all(cx)
                    .into_iter()
                    .map(|c| {
                        let c = c.read(cx);
                        (c.run.clone(), c.phase.clone(), c.state.participants.len())
                    })
                    .collect::<Vec<_>>()
            });
            format!(
                "shown={shown:?} reported={reported:?} rail={rail:?} failed={failed:?} err={err:?} runs={runs:?}"
            )
        },
    );
    assert_eq!(
        label(&mut app, "council.rail").as_deref(),
        Some("2 reviewers at work")
    );
    let has_text = |app: &mut VisualTestContext, needle: &str| {
        app.update(|w, cx| {
            w.render_frame(cx);
            texts(w)
                .iter()
                .any(|t| t.visible() && t.text().contains(needle))
        })
    };
    assert!(has_text(&mut app, "2 reviewers at work"));
    assert!(!has_text(&mut app, "Nothing found in this round."));
    assert!(!has_text(&mut app, "they run without a sandbox"));

    app.click("council.more");
    wait_until(&mut app, |cx| {
        cx.find(("council.more.trust", 0usize)).is_some()
    });
    assert!(
        label(&mut app, ("council.more.trust", 0usize))
            .unwrap()
            .contains("they run without a sandbox")
    );
    app.press("escape");

    let Some(Doc::Council { repo, task, round }) =
        app.workspace(|w, cx| w.view(cx).shown().cloned())
    else {
        panic!("expected Doc::Council")
    };
    let tab = app
        .find(format!("doc.council.{repo}.{task}.{round}"))
        .unwrap();
    assert_eq!(tab.label(), Some("Review · feat"));
    let tab_tip = tab.description().unwrap_or_default().to_string();
    assert!(
        tab_tip.contains("feat") && tab_tip.contains(&round),
        "{tab_tip}"
    );

    fs::write(app.sb.path("claude/go"), "").unwrap();
    wait_watched(&mut app, round_over);
    wait_until(&mut app, |cx| {
        label(cx, "council.reported").as_deref() == Some("2/2 reported")
    });
    assert!(has_text(&mut app, "Nothing found in this round."));
}

#[gpui_kit::test]
fn a_round_the_app_left_in_the_middle_does_not_run_on(cx: &mut TestAppContext) {
    use detached_core::council::mode::Stage;
    use detached_core::council::record::{Event, Record, Started, Subject, now};

    let mut app = open_app_with(cx, |sb| {
        let r = repo(sb, "reviewed");
        sb.commit(&r, "a.txt", "one\n", "init");
        let head = sb.git(&r, &["rev-parse", "HEAD"]);
        let dir = detached_core::council::run::dir(&sb.state, &r, "main", "01-review").unwrap();
        let rec = Record::create(&dir).unwrap();
        let hour_ago = now() - 3_600_000;
        let started = Started {
            subject: Subject {
                repo: r.display().to_string(),
                branch: "main".into(),
                remote: false,
                base: "main".into(),
                base_sha: head.clone(),
                head_sha: head,
                of: Default::default(),
            },
            mode: "review".into(),
            trusted: true,
            seats: vec![],
            prompts: Default::default(),
            cli: None,
            schema: 1,
            limits: vec![],
            priors: vec![],
            untrusted: false,
            budget: None,
            codex: false,
            ask: None,
            depth: Default::default(),
            lenses: vec![],
            session: None,
            who: Default::default(),
        };
        rec.append(hour_ago, &Event::RunStarted(Box::new(started)))
            .unwrap();
        let finder = Event::ParticipantStarted {
            participant: "f1".into(),
            role: "f1".into(),
            lenses: vec![],
            stage: Stage::Find,
            model: "opus".into(),
            effort: "high".into(),
            actual: None,
            attempt: 1,
            session: None,
        };
        rec.append(hour_ago + 90_000, &finder).unwrap();
    });

    open_tab(&mut app, "tab.council");
    open_round(&mut app, "main", "01-review");
    wait_until(&mut app, |cx| cx.find("council.interrupted").is_some());
    assert_eq!(
        label(&mut app, "council.state").as_deref(),
        Some("Interrupted")
    );
    let who = description(&mut app, "council.reported");
    assert!(who.contains("f1 · did not finish"), "{who}");
    let words = app.update(|w, cx| {
        w.render_frame(cx);
        let shown = texts(w).into_iter().filter(|t| t.visible());
        shown.map(|t| t.text().to_string()).collect::<Vec<_>>()
    });
    let has = |words: &[String], what: &str| words.iter().any(|w| w.contains(what));
    assert!(has(&words, "The round did not finish."), "{words:?}");
    assert!(has(&words, "1m 30s"), "{words:?}");

    app.workspace(|w, cx| {
        let repo = w.view(cx).repos()[0].path.clone();
        let task = "main".into();
        w.show(Doc::CouncilTask { repo, task }, cx)
    });
    wait_until(&mut app, |cx| cx.find("council.task.loop").is_some());
    assert_eq!(
        label(&mut app, "council.task.loop").as_deref(),
        Some("The latest round did not finish")
    );
    let found = label(&mut app, "council.task.bar.01-review");
    assert_eq!(found.as_deref(), Some("interrupted"));
    app.click("tab.council");
    wait_until(&mut app, |cx| cx.find("council.task.main").is_some());
    let row = label(&mut app, "council.task.main").unwrap();
    assert!(row.contains("interrupted"), "{row}");
}

#[gpui_kit::test]
fn the_start_form_keeps_its_words_through_escape(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let reviewed = repo(sb, "reviewed");
        sb.git(&reviewed, &["branch", "some-branch"]);
        sb.git(&reviewed, &["branch", "old-main"]);
    });
    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| cx.find("council.form.branch").is_some());
    app.click("council.form.branch");
    pick_branch(&mut app, "some-branch");
    app.click("council.form.base");
    pick_branch(&mut app, "old-main");
    app.press("escape");
    wait_until(&mut app, |cx| cx.find("council.form").is_none());
    app.click("council.new");
    let names = ["council.form.branch", "council.form.base"].map(|id| label(&mut app, id));
    assert_eq!(names, [Some("some-branch".into()), Some("old-main".into())]);
}

#[gpui_kit::test]
fn long_names_leave_the_role_and_the_base_whole(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        let long = "Opus with one million tokens of context, for long work on large code";
        let models = serde_json::json!({"providers": {"claude": {"models": [
            {"value": "opus", "label": long, "efforts": ["high"]}
        ]}}});
        claude(sb, &detached_core::testutil::claude::fake());
        sb.state
            .set_block(detached_core::chat_settings::BLOCK, models)
            .unwrap();
        let repo = repo(sb, "reviewed");
        let branch = "feature/retry-failed-payments-and-tell-the-customer-what-happened";
        sb.git(&repo, &["checkout", "-qb", branch]);
    });
    open_tab(&mut app, "tab.council");
    app.click("council.new");
    let role = "council.form.who.architecture";
    wait_until(&mut app, |cx| cx.find(role).is_some());
    let row = app.find(role).unwrap().bounds();
    let title = crate::room::words(&mut app, role, "Architecture");
    let effort = app.find(format!("{role}.effort")).unwrap().bounds();
    assert!(title.left() >= row.left() && effort.right() <= row.right());
    let agent = app.find(format!("{role}.agent")).unwrap().bounds();
    assert!(title.size.width > px(60.) && title.right() < agent.left());
    let base = crate::room::words(&mut app, "council.form.base", "main");
    assert!(base.size.width > px(20.), "{base:?}");
}
