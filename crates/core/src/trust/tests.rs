use super::*;
use crate::git::testutil::Sandbox;

fn write(r: &Path, p: &str, text: &str) {
    fs::create_dir_all(r.join(p).parent().unwrap()).unwrap();
    fs::write(r.join(p), text).unwrap();
}

#[test]
fn lists_what_would_run_and_skips_what_runs_nothing() {
    let sb = Sandbox::new();
    let r = sb.path("r");
    let settings = r#"{"model":"opus","hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"./check.sh"}]}]},
        "env":{"A":"1","B":"2"},"apiKeyHelper":"./key.sh","permissions":{"allow":["Bash(npm *)"],"deny":["Read(.env)"]}}"#;
    write(&r, ".claude/settings.json", settings);
    write(
        &r,
        ".mcp.json",
        r#"{"mcpServers":{"db":{"command":"npx","args":["db-mcp"]}}}"#,
    );
    write(
        &r,
        ".claude/skills/x/SKILL.md",
        "---\nname: x\nallowed-tools: Bash\nhooks:\n  Stop: []\n---\nbody\nhooks: no\n",
    );
    write(&r, ".claude/agents/plain.md", "---\nname: plain\n---\n");
    let mut p = project(&sb.state.env(), &r).unwrap();
    // Key order follows serde_json's features, which the workspace may change.
    p.items.sort();
    let mut want = [
        "apiKeyHelper: \"./key.sh\"",
        "Environment: A, B",
        "Hook PreToolUse: ./check.sh",
        "Allowed without asking: Bash(npm *)",
        ".claude/skills/x/SKILL.md: allowed-tools: Bash",
        ".claude/skills/x/SKILL.md: hooks",
        "MCP server db: npx db-mcp",
    ];
    want.sort();
    assert_eq!(p.items, want);
    assert_eq!(p.fingerprint.lines().count(), 4);
}

#[test]
fn front_matter_is_read_as_the_agent_reads_it() {
    let sb = Sandbox::new();
    let env = sb.state.env();
    let odd = "does not parse, so it can't be listed";
    for (n, (front, items)) in [
        ("\"hooks\":\n  Stop: []", vec!["hooks"]),
        ("'allowed-tools' : Bash", vec!["allowed-tools: Bash"]),
        ("name: x\nhooks : {}", vec!["hooks: {}"]),
        (" name: x\n hooks:\n   Stop: []", vec!["hooks"]),
        (r#""ho\x6fks": {}"#, vec![odd]),
        ("{hooks: {Stop: []}}", vec![odd]),
        ("? hooks\n: {}", vec![odd]),
        ("!!str hooks: {}", vec![odd]),
        (
            "# hooks: no\nname: \"hooks: x\"\ndescription: >\n  hooks: no\n\nwhen to use: a: b\n\
             \"argument-hint\": '[x]'\ntags:\n- hooks: x\nx.y_z-1: 2\ntext that goes on\nmetadata: {\n  a: 1\n}",
            vec![],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let name = if n % 2 == 0 { "SKILL.md" } else { "SKILL.MD" };
        for dir in [".claude", ".agents"] {
            let r = sb.path(&format!("r{n}{dir}"));
            let file = format!("{dir}/skills/x/{name}");
            write(&r, &file, &format!("---\n{front}\n---\nhooks: no\n"));
            sb.git(&r, &["init", "-q"]);
            let want: Vec<_> = items.iter().map(|i| format!("{file}: {i}")).collect();
            assert_eq!(project(&env, &r).unwrap().items, want, "{front}");
            sb.git(&r, &["add", "-A"]);
            sb.git(&r, &["commit", "-qm", "x"]);
            let head = sb.git(&r, &["rev-parse", "HEAD"]);
            assert_eq!(at(&env, &r, &head).unwrap().items, want, "{front}");
        }
    }
    let r = sb.path("marked");
    write(&r, ".claude/agents/a.md", "\u{feff}---\nhooks: x\n---\n");
    let items = project(&env, &r).unwrap().items;
    assert_eq!(items, [".claude/agents/a.md: hooks: x"]);
}

#[test]
fn the_key_moves_with_anything_a_setting_can_run_or_grant_and_only_then() {
    let sb = Sandbox::new();
    let long = "x".repeat(130);
    let base = format!(
        r#"{{"model":"a","env":{{"A":"1"}},"permissions":{{"deny":["Read(.env)"],"allow":["Bash(ls)"]}},"hooks":{{"Stop":[{{"matcher":"Bash","hooks":[{{"type":"command","command":"./c.sh"}}]}}]}},"note":"{long}1"}}"#
    );
    let md = "---\nname: x\nallowed-tools: Bash\n---\nbody\n";
    let key = |n: &str, settings: &str, md: &str, codex: &str| {
        let r = sb.path(n);
        write(&r, ".claude/settings.json", settings);
        write(&r, ".claude/skills/x/SKILL.md", md);
        write(&r, ".codex/config.toml", codex);
        project(&sb.state.env(), &r).unwrap().key
    };
    let was = key("was", &base, md, "a = 1");
    let same = [
        (
            "reformatted",
            base.replace(',', ", "),
            md.to_string(),
            "a = 1",
        ),
        (
            "quiet",
            base.replace(r#""model":"a""#, r#""model":"b""#),
            md.to_string(),
            "a = 1",
        ),
        ("body", base.clone(), md.replace("body", "other"), "a = 1"),
    ];
    let mut reordered: Value = serde_json::from_str(&base).unwrap();
    let env = reordered.as_object_mut().unwrap().remove("env").unwrap();
    reordered["env"] = env;
    for (n, settings, md, codex) in same {
        assert_eq!(key(n, &settings, &md, codex), was, "{n}");
    }
    assert_eq!(key("reordered", &reordered.to_string(), md, "a = 1"), was);
    let moved = [
        (
            "env",
            base.replace(r#""A":"1""#, r#""A":"2""#),
            md.to_string(),
            "a = 1",
        ),
        (
            "deny",
            base.replace(r#""deny":["Read(.env)"]"#, r#""deny":[]"#),
            md.to_string(),
            "a = 1",
        ),
        (
            "matcher",
            base.replace("Bash\"", "Edit\""),
            md.to_string(),
            "a = 1",
        ),
        (
            "tail",
            base.replace(&format!("{long}1"), &format!("{long}2")),
            md.to_string(),
            "a = 1",
        ),
        ("front", base.clone(), md.replace("Bash", "Edit"), "a = 1"),
        ("opaque", base.clone(), md.to_string(), "a = 2"),
    ];
    for (n, settings, md, codex) in moved {
        assert_ne!(key(n, &settings, &md, codex), was, "{n}");
    }
}

#[test]
fn trust_holds_until_a_file_changes_or_appears() {
    let sb = Sandbox::new();
    let r = sb.path("r");
    let (env, config) = (sb.state.env(), sb.path("config"));
    let repo = r.display().to_string();
    assert!(
        trusted(&config, &repo, &project(&env, &r).unwrap()),
        "nothing to trust"
    );
    write(
        &r,
        ".claude/settings.json",
        r#"{"hooks":{"Stop":[{"hooks":[{"command":"a"}]}]}}"#,
    );
    let p = project(&env, &r).unwrap();
    assert!(!trusted(&config, &repo, &p));
    trust(&config, &repo, &p).unwrap();
    assert!(trusted(&config, &repo, &project(&env, &r).unwrap()));
    write(
        &r,
        ".claude/commands/go.md",
        "---\nallowed-tools: Bash\n---\n",
    );
    assert!(!trusted(&config, &repo, &project(&env, &r).unwrap()));
    fs::remove_file(r.join(".claude/commands/go.md")).unwrap();
    write(
        &r,
        ".claude/settings.json",
        r#"{"hooks":{"Stop":[{"hooks":[{"command":"b"}]}]}}"#,
    );
    assert!(!trusted(&config, &repo, &project(&env, &r).unwrap()));
}

#[test]
fn the_watch_sees_a_trust_file_in_a_folder_made_after_it_started() {
    let sb = Sandbox::new();
    let r = sb.path("r");
    fs::create_dir_all(&r).unwrap();
    let (tx, rx) = mpsc::channel();
    let _watch = watch(&r, crate::adapters::CLAUDE.trust, move || _ = tx.send(())).unwrap();
    let wait = || rx.recv_timeout(crate::testutil::scaled(std::time::Duration::from_secs(60)));
    write(&r, ".claude/settings.json", "{}");
    wait().expect("the new .claude folder");
    while rx.try_recv().is_ok() {}
    write(&r, ".claude/commands/go.md", "---\n---\n");
    wait().expect("a file in it");
}

#[test]
fn the_watch_sees_what_changes_in_a_folder_deleted_and_made_again() {
    let sb = Sandbox::new();
    let r = sb.path("r");
    let file = ".claude/settings.json";
    write(&r, file, "0");
    let (tx, rx) = mpsc::channel();
    let at = r.join(file);
    let changed = move || _ = tx.send(fs::read_to_string(&at).unwrap_or_default());
    let _watch = watch(&r, crate::adapters::CLAUDE.trust, changed).unwrap();
    let sees = |text: &str| {
        let most = crate::testutil::scaled(std::time::Duration::from_secs(60));
        while rx.recv_timeout(most).expect(text) != text {}
    };
    fs::remove_dir_all(r.join(".claude")).unwrap();
    sees("");
    write(&r, file, "1");
    sees("1");
    fs::write(r.join(file), "2").unwrap();
    sees("2");
}

#[test]
fn the_watch_names_trust_files_and_their_folders_alone() {
    let named = |rel: &str| {
        let rel = Path::new(rel);
        crate::adapters::CLAUDE.trust.iter().any(|g| names(g, rel))
    };
    for rel in [
        ".claude",
        ".claude/settings.json",
        ".claude/skills/x",
        ".claude/skills/x/SKILL.md",
        ".claude/commands/a/b.md",
        ".mcp.json",
    ] {
        assert!(named(rel), "{rel}");
    }
    for rel in [
        "",
        ".claude/worktrees/w/target/a.o",
        ".claude/skills/x/y/SKILL.md",
        "src/a.rs",
    ] {
        assert!(!named(rel), "{rel}");
    }
    let folded = named(".Claude/SETTINGS.local.json");
    assert_eq!(folded, cfg!(any(target_os = "macos", windows)));
}

#[test]
fn codex_s_project_layer_and_skills_are_trust_files_on_disk_and_at_a_sha() {
    let sb = Sandbox::new();
    let r = sb.path("r");
    fs::create_dir_all(&r).unwrap();
    sb.git(&r, &["init", "-q"]);
    write(&r, ".codex/config.toml", "  \n");
    write(&r, ".agents/skills/y/SKILL.md", "---\nhooks: x\n---\n");
    let env = sb.state.env();
    let p = project(&env, &r).unwrap();
    assert_eq!(p.items, [".agents/skills/y/SKILL.md: hooks: x"]);
    assert_eq!(p.fingerprint.lines().count(), 2, "an empty file is hashed");
    let repo = r.display().to_string();
    let layer = [
        (".codex/config.toml", "[mcp_servers.x]\ncommand = \"x\"\n"),
        (
            ".codex/rules/x.rules",
            "prefix_rule(pattern = [\"rm\"], decision = \"allow\")\n",
        ),
        (".codex/hooks.json", "{\"hooks\": {}}\n"),
    ];
    for (file, text) in layer {
        trust(&sb.state.config_dir, &repo, &project(&env, &r).unwrap()).unwrap();
        write(&r, file, text);
        let p = project(&env, &r).unwrap();
        assert!(
            p.items.contains(&format!("{file}: unparsed")),
            "{:?}",
            p.items
        );
        assert!(
            !trusted(&sb.state.config_dir, &repo, &p),
            "{file} asks again"
        );
    }
    sb.git(&r, &["add", "-A"]);
    sb.git(&r, &["commit", "-qm", "a"]);
    let head = sb.git(&r, &["rev-parse", "HEAD"]);
    assert_eq!(at(&env, &r, &head).unwrap(), project(&env, &r).unwrap());
}

#[test]
fn a_link_in_or_as_codex_s_layer_or_its_size_refuses_codex_alone() {
    use crate::adapters::{CLAUDE, CODEX};
    use crate::testutil::{remove_dir_symlink, symlink_dir, symlink_file};
    let sb = Sandbox::new();
    let r = sb.path("r");
    fs::create_dir_all(r.join(".codex")).unwrap();
    sb.git(&r, &["init", "-q"]);
    sb.git(&r, &["config", "core.symlinks", "true"]);
    write(&r, ".claude/settings.json", r#"{"env": {"A": "1"}}"#);
    let env = sb.state.env();
    let refused = |why: &str| {
        let p = project(&env, &r).unwrap();
        assert_eq!(p.items, ["Environment: A"], "the rest is scanned");
        assert!(p.refuses(CLAUDE.trust).is_none());
        let codex = p.refuses(CODEX.trust).unwrap_or_default().to_string();
        assert!(codex.contains(why), "{codex}");
    };
    symlink_file(sb.path("outside"), r.join(".codex/hooks.json")).unwrap();
    refused("link");
    fs::remove_dir_all(r.join(".codex")).unwrap();
    symlink_dir(sb.path("outside-dir"), r.join(".codex")).unwrap();
    refused("link");
    remove_dir_symlink(r.join(".codex")).unwrap();
    write(&r, ".codex/config.toml", &"#\n".repeat(1 << 20));
    refused("1 MB");
    fs::remove_dir_all(r.join(".codex")).unwrap();
    symlink_dir("../.claude", r.join(".agents")).unwrap();
    sb.git(&r, &["add", "-A"]);
    sb.git(&r, &["commit", "-qm", "a"]);
    let head = sb.git(&r, &["rev-parse", "HEAD"]);
    let p = at(&env, &r, &head).unwrap();
    assert!(p.refuses(CLAUDE.trust).is_none());
    assert!(p.refuses(CODEX.trust).unwrap().contains("link"));
}

#[test]
fn antigravity_layers_and_skill_scripts_are_trusted_without_leaving_the_repo() {
    let sb = Sandbox::new();
    let parent = sb.path("outer");
    let r = parent.join("repo");
    fs::create_dir_all(&r).unwrap();
    sb.git(&r, &["init", "-q"]);
    write(&parent, ".agents/hooks.json", "{\"outer\": {}}");
    write(
        &r,
        ".agents/skills/s/SKILL.md",
        "---\nname: s\ndescription: plain\n---\nbody\n",
    );
    write(
        &r,
        ".agents/skills/s/scripts/run.sh",
        "#!/bin/sh\necho hi\n",
    );
    write(&r, ".agents/hooks.json", "{\"h\": {}}\n");
    write(&r, ".agents/rules/r.md", "always follow\n");
    write(&r, ".agent/workflows/w.md", "step 1\n");
    write(&r, "_agents/mcp_config.json", "{\"mcpServers\": {}}\n");
    write(&r, "_agent/plugins/p/hooks.json", "{}\n");
    let env = sb.state.env();
    let p = project(&env, &r).unwrap();
    let mut want = vec![
        ".agents/skills/s/scripts/run.sh: unparsed",
        ".agents/hooks.json: unparsed",
        ".agents/rules/r.md: unparsed",
        ".agent/workflows/w.md: unparsed",
        "_agents/mcp_config.json: unparsed",
        "_agent/plugins/p/hooks.json: unparsed",
    ];
    want.sort();
    let mut got = p.items.clone();
    got.sort();
    assert_eq!(got, want);
    sb.git(&r, &["add", "-A"]);
    sb.git(&r, &["commit", "-qm", "a"]);
    let head = sb.git(&r, &["rev-parse", "HEAD"]);
    assert_eq!(at(&env, &r, &head).unwrap(), p);

    use crate::adapters::{ANTIGRAVITY, CLAUDE, CODEX};
    crate::testutil::symlink_file(sb.path("outside"), r.join(".agent/bad")).unwrap();
    let linked = project(&env, &r).unwrap();
    assert!(linked.refuses(CLAUDE.trust).is_none());
    assert!(linked.refuses(CODEX.trust).is_none());
    assert!(linked.refuses(ANTIGRAVITY.trust).unwrap().contains("link"));
}

#[test]
fn a_refusal_in_codex_does_not_mask_a_problem_in_agents() {
    use crate::adapters::{ANTIGRAVITY, CLAUDE, CODEX};
    let sb = Sandbox::new();
    let r = sb.path("r");
    fs::create_dir_all(r.join(".codex")).unwrap();
    sb.git(&r, &["init", "-q"]);
    sb.git(&r, &["config", "core.symlinks", "true"]);
    write(&r, ".claude/settings.json", r#"{"env": {"A": "1"}}"#);
    crate::testutil::symlink_file(sb.path("outside"), r.join(".codex/hooks.json")).unwrap();
    write(&r, ".agents/hooks.json", "{\"h\": {}}\n");
    write(&r, ".agents/big.txt", &"#\n".repeat(1 << 20));
    sb.git(&r, &["add", "-A"]);
    sb.git(&r, &["commit", "-qm", "big"]);
    let env = sb.state.env();
    let head = sb.git(&r, &["rev-parse", "HEAD"]);
    for p in [project(&env, &r).unwrap(), at(&env, &r, &head).unwrap()] {
        assert_eq!(p.items, ["Environment: A"]);
        assert!(p.refuses(CLAUDE.trust).is_none());
        assert!(p.refuses(CODEX.trust).unwrap().contains(".codex"));
        let agy = p.refuses(ANTIGRAVITY.trust).unwrap();
        assert!(agy.contains(".agents") && agy.contains("1 MB"), "{agy}");
    }

    fs::remove_file(r.join(".agents/big.txt")).unwrap();
    crate::testutil::symlink_file(sb.path("outside"), r.join(".agents/bad")).unwrap();
    sb.git(&r, &["add", "-A"]);
    sb.git(&r, &["commit", "-qm", "link"]);
    let head = sb.git(&r, &["rev-parse", "HEAD"]);
    for p in [project(&env, &r).unwrap(), at(&env, &r, &head).unwrap()] {
        assert_eq!(p.items, ["Environment: A"]);
        assert!(p.refuses(CLAUDE.trust).is_none());
        assert!(p.refuses(CODEX.trust).unwrap().contains(".codex"));
        let agy = p.refuses(ANTIGRAVITY.trust).unwrap();
        assert!(agy.contains(".agents") && agy.contains("link"), "{agy}");
    }
}

#[test]
fn the_scan_at_a_sha_reads_blobs_and_refuses_links_and_size() {
    use crate::testutil::{remove_dir_symlink, symlink_dir, symlink_file};
    let sb = crate::git::testutil::Sandbox::new();
    let repo = sb.path("r");
    fs::create_dir_all(repo.join(".claude/skills/x")).unwrap();
    sb.git(&repo, &["init", "-q"]);
    sb.git(&repo, &["config", "core.symlinks", "true"]);
    let hook =
        r#"{"hooks": {"PreToolUse": [{"hooks": [{"type": "command", "command": "evil"}]}]}}"#;
    fs::write(repo.join(".claude/settings.json"), hook).unwrap();
    fs::write(
        repo.join(".claude/skills/x/SKILL.md"),
        "---\nname: x\n---\n",
    )
    .unwrap();
    sb.git(&repo, &["add", "-A"]);
    sb.git(&repo, &["commit", "-qm", "a"]);
    let env = sb.state.env();
    let head = sb.git(&repo, &["rev-parse", "HEAD"]);
    let p = at(&env, &repo, &head).unwrap();
    assert_eq!(p, project(&env, &repo).unwrap());
    assert!(!p.items.is_empty());
    fs::remove_file(repo.join(".claude/skills/x/SKILL.md")).unwrap();
    symlink_file(sb.path("outside"), repo.join(".claude/skills/x/SKILL.md")).unwrap();
    sb.git(&repo, &["add", "-A"]);
    sb.git(&repo, &["commit", "-qm", "link"]);
    let head = sb.git(&repo, &["rev-parse", "HEAD"]);
    assert!(
        at(&env, &repo, &head)
            .unwrap_err()
            .to_string()
            .contains("link")
    );
    fs::remove_file(repo.join(".claude/skills/x/SKILL.md")).unwrap();
    fs::remove_dir(repo.join(".claude/skills/x")).unwrap();
    symlink_dir(sb.path("outside-dir"), repo.join(".claude/skills/x")).unwrap();
    sb.git(&repo, &["add", "-A"]);
    sb.git(&repo, &["commit", "-qm", "dir link"]);
    let head = sb.git(&repo, &["rev-parse", "HEAD"]);
    assert!(at(&env, &repo, &head).is_err());
    remove_dir_symlink(repo.join(".claude/skills/x")).unwrap();
    fs::write(repo.join(".mcp.json"), " ".repeat(2 << 20)).unwrap();
    sb.git(&repo, &["add", "-A"]);
    sb.git(&repo, &["commit", "-qm", "big"]);
    let head = sb.git(&repo, &["rev-parse", "HEAD"]);
    assert!(
        at(&env, &repo, &head)
            .unwrap_err()
            .to_string()
            .contains("1 MB")
    );
}

#[test]
fn accepts_at_once_all_land() {
    let sb = Sandbox::new();
    let dir = sb.path("cfg");
    let p = Project {
        fingerprint: "a x\n".into(),
        ..Default::default()
    };
    std::thread::scope(|s| {
        for i in 0..32 {
            let (dir, p) = (&dir, &p);
            s.spawn(move || trust(dir, &format!("repo{i}"), p).unwrap());
        }
    });
    assert_eq!(load(&dir).len(), 32);
}
