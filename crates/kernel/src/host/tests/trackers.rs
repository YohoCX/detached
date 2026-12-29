use super::*;

#[gpui::test]
fn jira_issue_and_search_resolve_through_detached_read(cx: &mut TestAppContext) {
    use detached_core::jira::{self, JiraAccountInput, JiraFlavor};

    let (_dir, forge, a, _) = boot(cx);
    let forge_dc = detached_forge_fake::Forge::start().unwrap();
    let mut cloud_seed = detached_forge_fake::JiraSeed::sample();
    cloud_seed.projects.retain(|p| p.key == "DET");
    cloud_seed.issues.retain(|i| i.project == "DET");
    forge.seed_jira(cloud_seed);
    let mut dc_seed = detached_forge_fake::JiraSeed::sample();
    dc_seed.projects.retain(|p| p.key == "OPS");
    dc_seed.issues.retain(|i| i.project == "OPS");
    forge_dc.seed_jira(dc_seed);
    cx.read(|cx| {
        jira::save_account(
            crate::core(cx),
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::Cloud,
                base_url: forge.jira_cloud(),
                email: "dev@example.com".into(),
                label: "Work".into(),
                token: Some("jira-cloud-token".into()),
            },
        )
        .unwrap();
        jira::save_account(
            crate::core(cx),
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::DataCenter,
                base_url: forge_dc.jira_dc(),
                email: String::new(),
                label: "Ops DC".into(),
                token: Some("jira-dc-token".into()),
            },
        )
        .unwrap();
    });
    let who = Identity::of(Kind::Chat, &a);
    let one = ask(
        cx,
        &who,
        r#"{ jiraIssue(key: "DET-101") { key summary status statusCategory issueType priority assignee project description url comments { author body } transitions { id name toStatus toCategory } } }"#,
    );
    assert!(one.get("errors").is_none(), "{one}");
    assert_eq!(one["data"]["jiraIssue"]["key"], "DET-101");
    assert_eq!(one["data"]["jiraIssue"]["statusCategory"], "inProgress");
    assert!(
        one["data"]["jiraIssue"]["description"]
            .as_str()
            .unwrap()
            .contains("## Problem")
    );
    assert_eq!(one["data"]["jiraIssue"]["comments"][0]["author"], "Alex PM");
    let trs = one["data"]["jiraIssue"]["transitions"].as_array().unwrap();
    assert!(
        trs.iter().any(|t| t["id"] == "31"
            && t["name"] == "In Review"
            && t["toStatus"] == "In Review"
            && t["toCategory"] == "inProgress"),
        "{trs:?}"
    );

    let ops = ask(
        cx,
        &who,
        r#"{ jiraIssue(key: "OPS-7") { key summary status } }"#,
    );
    assert!(ops.get("errors").is_none(), "{ops}");
    assert_eq!(ops["data"]["jiraIssue"]["key"], "OPS-7");
    assert_eq!(ops["data"]["jiraIssue"]["status"], "Done");

    let list = ask(
        cx,
        &who,
        r#"{ jiraSearch(jql: "project = DET") { key summary } }"#,
    );
    assert!(list.get("errors").is_none(), "{list}");
    let keys: Vec<&str> = list["data"]["jiraSearch"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["DET-101", "DET-102"]);

    let projects = ask(cx, &who, r#"{ jiraProjects { key name issueTypes } }"#);
    assert!(projects.get("errors").is_none(), "{projects}");
    assert_eq!(
        projects["data"]["jiraProjects"],
        json!([
            { "key": "DET", "name": "Detached", "issueTypes": ["Bug", "Story", "Task"] },
            { "key": "OPS", "name": "Operations", "issueTypes": ["Task", "Incident"] }
        ])
    );

    let jira_act = Act::Jira(detached_core::host::JiraAct::Transition {
        key: "DET-101".into(),
        to: "In Review".into(),
        tracker: None,
    });
    assert_eq!(Identity::of(Kind::Chat, &a).may(&jira_act), Ok(()));
    let scope = Scope {
        run: "r1".into(),
        participant: "bugs".into(),
        finding: None,
    };
    for blocked in [
        Identity::of(Kind::Untrusted, &a),
        Identity::of(Kind::Verifier, &a),
        Identity::of(Kind::Draft, &a),
        Identity::subject(&a, None),
        Identity::participant(&a, scope.clone(), &["jira"]),
        Identity::fix(),
    ] {
        assert!(blocked.may(&jira_act).is_err(), "{blocked:?}");
    }

    let tracker_act = Act::Tracker(detached_core::host::TrackerAct::Transition {
        key: "ENG-1".into(),
        to: "In Review".into(),
        tracker: None,
    });
    assert_eq!(Identity::of(Kind::Chat, &a).may(&tracker_act), Ok(()));
    assert!(
        Identity::participant(&a, scope, &["tracker"])
            .may(&tracker_act)
            .is_err()
    );
}

#[gpui::test]
fn jira_search_targets_a_chosen_jira_account(cx: &mut TestAppContext) {
    use detached_core::jira::{self, JiraAccountInput, JiraFlavor};

    let (_dir, forge, a, _) = boot(cx);
    let forge_dc = detached_forge_fake::Forge::start().unwrap();
    let mut cloud_seed = detached_forge_fake::JiraSeed::sample();
    cloud_seed.projects.retain(|p| p.key == "DET");
    cloud_seed.issues.retain(|i| i.project == "DET");
    forge.seed_jira(cloud_seed);
    let mut dc_seed = detached_forge_fake::JiraSeed::sample();
    dc_seed.projects.retain(|p| p.key == "OPS");
    dc_seed.issues.retain(|i| i.project == "OPS");
    forge_dc.seed_jira(dc_seed);
    cx.read(|cx| {
        jira::save_account(
            crate::core(cx),
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::Cloud,
                base_url: forge.jira_cloud(),
                email: "dev@example.com".into(),
                label: "Work".into(),
                token: Some("jira-cloud-token".into()),
            },
        )
        .unwrap();
        jira::save_account(
            crate::core(cx),
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::DataCenter,
                base_url: forge_dc.jira_dc(),
                email: String::new(),
                label: "Ops DC".into(),
                token: Some("jira-dc-token".into()),
            },
        )
        .unwrap();
    });
    let who = Identity::of(Kind::Chat, &a);
    let second = ask(
        cx,
        &who,
        r#"{ jiraSearch(jql: "project = OPS", tracker: "Ops DC") { key summary } }"#,
    );
    assert!(second.get("errors").is_none(), "{second}");
    let keys: Vec<&str> = second["data"]["jiraSearch"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["OPS-7"]);

    let default = ask(cx, &who, r#"{ jiraSearch(jql: "project = DET") { key } }"#);
    assert!(default.get("errors").is_none(), "{default}");
    let keys: Vec<&str> = default["data"]["jiraSearch"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["DET-101", "DET-102"]);
}

#[test]
fn tracker_acts_target_the_chosen_tracker_when_projects_collide() {
    use detached_core::git::testutil::Sandbox;
    use detached_core::host::TrackerAct;
    use detached_core::jira::{self, JiraAccountInput, JiraFlavor};
    use detached_core::tracker::TrackerSource;
    use detached_forge_fake::{Forge, JiraSeed};

    use crate::jira::{PreparedOp, prepare_act};

    let sb = Sandbox::new();
    let first_forge = Forge::start().unwrap();
    let second_forge = Forge::start().unwrap();
    for (forge, summary) in [
        (&first_forge, "First DET-101"),
        (&second_forge, "Second DET-101"),
    ] {
        let mut seed = JiraSeed::sample();
        seed.projects.retain(|p| p.key == "DET");
        seed.issues.retain(|i| i.key == "DET-101");
        seed.issues[0].summary = summary.into();
        forge.seed_jira(seed);
    }
    let first = jira::save_account(
        &sb.state,
        JiraAccountInput {
            id: None,
            flavor: JiraFlavor::Cloud,
            base_url: first_forge.jira_cloud(),
            email: "dev@example.com".into(),
            label: "First".into(),
            token: Some("jira-cloud-token".into()),
        },
    )
    .unwrap();
    let second = jira::save_account(
        &sb.state,
        JiraAccountInput {
            id: None,
            flavor: JiraFlavor::Cloud,
            base_url: second_forge.jira_cloud(),
            email: "dev@example.com".into(),
            label: "Second".into(),
            token: Some("jira-cloud-token".into()),
        },
    )
    .unwrap();

    let default_act: TrackerAct = serde_json::from_value(json!({
        "op": "comment",
        "key": "DET-101",
        "body": "default",
    }))
    .unwrap();
    let default_prepared = prepare_act(&sb.state, None, &default_act).unwrap();
    assert_eq!(
        default_prepared.info.source,
        TrackerSource::Jira {
            account_id: first.id,
        }
    );

    let want = TrackerSource::Jira {
        account_id: second.id,
    };
    for raw in [
        json!({"op": "transition", "key": "DET-101", "to": "In Review", "tracker": "Second"}),
        json!({"op": "comment", "key": "DET-101", "body": "Hi", "tracker": "Second"}),
        json!({"op": "assign", "key": "DET-101", "assignee": "me", "tracker": "Second"}),
        json!({"op": "create", "project": "DET", "type": "Bug", "summary": "New", "tracker": "Second"}),
    ] {
        let act: TrackerAct = serde_json::from_value(raw.clone())
            .unwrap_or_else(|e| panic!("failed to parse {raw}: {e}"));
        let prepared = prepare_act(&sb.state, None, &act)
            .unwrap_or_else(|e| panic!("prepare_act failed for {raw}: {e}"));
        assert_eq!(prepared.info.source, want, "{raw}");
        match &prepared.op {
            PreparedOp::Transition { summary, .. }
            | PreparedOp::Comment { summary, .. }
            | PreparedOp::Assign { summary, .. } => {
                assert_eq!(summary, "Second DET-101", "{raw}");
            }
            PreparedOp::Create { summary, .. } => {
                assert_eq!(summary, "New", "{raw}");
            }
        }
    }
}

#[gpui::test]
fn tracker_queries_resolve_plugin_and_jira_sources(cx: &mut TestAppContext) {
    use std::env::consts::EXE_SUFFIX;
    use std::fs;

    use detached_core::jira::{self, JiraAccountInput, JiraFlavor};
    use detached_core::plugins;

    let (dir, forge, a, _) = boot(cx);
    cx.read(|cx| {
        let core = crate::core(cx);
        jira::save_account(
            core,
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::Cloud,
                base_url: forge.jira_cloud(),
                email: "dev@example.com".into(),
                label: "Work".into(),
                token: Some("jira-cloud-token".into()),
            },
        )
        .unwrap();
        let src = dir.path().join("linear-src");
        fs::create_dir_all(&src).unwrap();
        let bin = format!("fake_tracker{EXE_SUFFIX}");
        fs::copy(detached_core::testutil::fake_tracker(), src.join(&bin)).unwrap();
        fs::write(
            src.join("plugin.toml"),
            format!(
                "detached = 2\nid = \"linear\"\nname = \"Linear\"\nversion = \"0.1.0\"\n\n[tracker]\nrun = [\"./{bin}\", \"--prefix\", \"ENG\"]\n"
            ),
        )
        .unwrap();
        let p = plugins::install(core, &src, &plugins::Scope::Global).unwrap();
        plugins::set_on(core, &p, true).unwrap();
        plugins::accept(core, &p).unwrap();
    });
    let who = Identity::of(Kind::Chat, &a);
    let projects = ask(
        cx,
        &who,
        r#"{ trackerProjects { key name tracker issueTypes } }"#,
    );
    assert!(projects.get("errors").is_none(), "{projects}");
    let list = projects["data"]["trackerProjects"].as_array().unwrap();
    assert!(
        list.iter()
            .any(|p| p["key"] == "ENG" && p["tracker"] == "Linear")
    );
    assert!(
        list.iter()
            .any(|p| p["key"] == "DET" && p["tracker"] == "Work")
    );

    let issue = ask(
        cx,
        &who,
        r#"{ trackerIssue(key: "ENG-1") { key summary status transitions { name } } }"#,
    );
    assert!(issue.get("errors").is_none(), "{issue}");
    assert_eq!(issue["data"]["trackerIssue"]["key"], "ENG-1");
    assert_eq!(issue["data"]["trackerIssue"]["summary"], "Fix PTY leak");

    let search = ask(
        cx,
        &who,
        r#"{ trackerSearch(query: "PTY", tracker: "linear", limit: 10) { key summary } }"#,
    );
    assert!(search.get("errors").is_none(), "{search}");
    let keys: Vec<&str> = search["data"]["trackerSearch"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["ENG-1"]);
}

#[gpui::test]
fn failed_transitions_surface_in_host_read_and_transition_act(cx: &mut TestAppContext) {
    use detached_core::host::TrackerAct;
    use detached_core::jira::{self, JiraAccountInput, JiraFlavor};

    let (_dir, forge, a, _) = boot(cx);
    forge.seed_jira(detached_forge_fake::JiraSeed::sample());
    cx.read(|cx| {
        jira::save_account(
            crate::core(cx),
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::Cloud,
                base_url: forge.jira_cloud(),
                email: "dev@example.com".into(),
                label: "Work".into(),
                token: Some("jira-cloud-token".into()),
            },
        )
        .unwrap();
    });
    forge.fail("/transitions");

    let who = Identity::of(Kind::Chat, &a);
    let plain = ask(cx, &who, r#"{ jiraIssue(key: "DET-101") { key summary } }"#);
    assert!(plain.get("errors").is_none(), "{plain}");
    assert_eq!(plain["data"]["jiraIssue"]["key"], "DET-101");

    let with_tr = ask(
        cx,
        &who,
        r#"{ jiraIssue(key: "DET-101") { key transitions { name } } }"#,
    );
    assert_eq!(with_tr["data"]["jiraIssue"]["key"], "DET-101");
    assert!(with_tr["data"]["jiraIssue"]["transitions"].is_null());
    let msg = with_tr["errors"][0]["message"].as_str().unwrap();
    assert!(msg.contains("500"), "{msg}");

    let act = TrackerAct::Transition {
        key: "DET-101".into(),
        to: "Done".into(),
        tracker: None,
    };
    let err = cx.read(|cx| {
        crate::jira::prepare_act(crate::core(cx), None, &act)
            .err()
            .unwrap()
    });
    assert!(err.contains("500"), "{err}");
    assert!(!err.contains("No transitions"), "{err}");
}
