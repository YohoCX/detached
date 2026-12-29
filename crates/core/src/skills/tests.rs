use super::*;
use crate::git::testutil::Sandbox;
use crate::store::{Files, Kind, RepoStore, Scope};
use crate::trust;

pub(super) fn put(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn skill(text: &str) -> Files {
    [("SKILL.md".into(), text.as_bytes().to_vec())].into()
}

/// A sandbox with a repo, its Claude config dir its own.
pub(super) fn setup() -> (Sandbox, String) {
    let mut sb = Sandbox::new();
    let claude = sb.path("claude").display().to_string();
    let env = sb.state.env.get_mut().unwrap();
    env.vars.push(("CLAUDE_CONFIG_DIR".into(), claude));
    let repo = sb.clone_pair("repo").display().to_string();
    (sb, repo)
}

pub(super) fn names(s: &Skills) -> Vec<(String, Source, bool, Option<Source>)> {
    let all = s.all.iter();
    all.map(|s| (s.name.clone(), s.source, s.trusted, s.overridden))
        .collect()
}

pub(super) fn active(core: &AppState, repo: &str) -> Vec<(String, Source)> {
    let s = Skills::load(core, Some(repo)).unwrap();
    s.active().map(|s| (s.name.clone(), s.source)).collect()
}

#[test]
fn agents_skills_are_read_when_present_unless_turned_off() {
    let (sb, repo) = setup();
    assert_eq!(active(&sb.state, &repo), []);
    put(
        &sb.path("home/.agents/skills/lint/SKILL.md"),
        "---\nname: lint\ndescription: \"Lints it\"\n---\nLint.",
    );
    put(&sb.path("home/.agents/skills/notes/README.md"), "no skill");
    let s = Skills::load(&sb.state, None).unwrap();
    assert_eq!(names(&s), [("lint".into(), Source::Agents, true, None)]);
    assert_eq!(s.all[0].description.as_deref(), Some("Lints it"));
    sb.state
        .set_block(
            BLOCK,
            Config {
                agents: false,
                ..Config::default()
            },
        )
        .unwrap();
    let s = Skills::load(&sb.state, Some(&repo)).unwrap();
    assert!(s.all.is_empty());
    let agents = s
        .folders
        .iter()
        .find(|f| f.source == Source::Agents)
        .unwrap();
    assert_eq!(
        (&agents.path, agents.on, agents.present),
        (&sb.path("home/.agents/skills"), false, true)
    );
}

#[test]
fn the_repo_s_skills_override_the_user_s_and_its_claude_folder_loads_once_trusted() {
    let (sb, repo) = setup();
    let store = RepoStore::open(&sb.state, repo.as_ref()).unwrap();
    store
        .write(&sb.state, Kind::Skills, "x", &skill("local"))
        .unwrap();
    for dir in [
        "claude/skills/x",
        "home/.agents/skills/x",
        "home/.agents/skills/y",
    ] {
        put(&sb.path(dir).join("SKILL.md"), "s");
    }
    let grants = "---\nallowed-tools: Bash\n---\n";
    put(&sb.path("repo/.claude/skills/y/SKILL.md"), grants);
    let s = Skills::load(&sb.state, Some(&repo)).unwrap();
    assert_eq!(
        names(&s),
        [
            ("x".into(), Source::Local, true, None),
            ("y".into(), Source::Project, false, None),
            ("x".into(), Source::User, true, Some(Source::Local)),
            ("x".into(), Source::Agents, true, Some(Source::Local)),
            ("y".into(), Source::Agents, true, None),
        ]
    );
    assert_eq!(
        active(&sb.state, &repo),
        [("x".into(), Source::Local), ("y".into(), Source::Agents)]
    );
    let project = trust::project(&sb.state.env(), repo.as_ref()).unwrap();
    trust::trust(&sb.state.config_dir, &repo, &project).unwrap();
    assert_eq!(
        active(&sb.state, &repo),
        [("x".into(), Source::Local), ("y".into(), Source::Project)]
    );
}

#[test]
fn share_then_make_local_round_trips_a_skill_and_its_copy() {
    let (sb, repo) = setup();
    let store = RepoStore::open(&sb.state, repo.as_ref()).unwrap();
    let files: Files = [
        ("SKILL.md".into(), b"check".to_vec()),
        ("scripts/run".into(), b"echo".to_vec()),
    ]
    .into();
    store
        .write(&sb.state, Kind::Skills, "check", &files)
        .unwrap();
    let moved = |source, to: &str| {
        let s = Skills::load(&sb.state, Some(&repo)).unwrap();
        assert_eq!(names(&s), [("check".into(), source, true, None)]);
        copy(&s.all[0], &sb.path(to)).unwrap();
        let copied = store::read(&sb.path(to).canonicalize().unwrap(), false);
        assert_eq!(copied.unwrap().0, files);
        let item = store
            .list(&sb.state, Kind::Skills)
            .unwrap()
            .remove(0)
            .unwrap();
        store.move_item(&sb.state, &item).unwrap();
    };
    moved(Source::Local, "a");
    sb.git(&store.repo, &["add", ".detached"]);
    sb.git(&store.repo, &["commit", "-qm", "share"]);
    moved(Source::Shared, "b");
    let s = Skills::load(&sb.state, Some(&repo)).unwrap();
    assert_eq!(names(&s), [("check".into(), Source::Local, true, None)]);
}

#[test]
fn a_foreign_local_skill_asks_once_and_a_changed_shared_one_is_not_copied() {
    let (sb, repo) = setup();
    let store = RepoStore::open(&sb.state, repo.as_ref()).unwrap();
    let local = store
        .path(&sb.state, Kind::Skills, Scope::Local, "foreign")
        .unwrap();
    put(&local.join("SKILL.md"), "foreign");
    put(&store.shared.join("skills/team/SKILL.md"), "team");
    assert_eq!(active(&sb.state, &repo), []);
    for item in store.list(&sb.state, Kind::Skills).unwrap() {
        store.accept(&sb.state, &item.unwrap()).unwrap();
    }
    let s = Skills::load(&sb.state, Some(&repo)).unwrap();
    assert_eq!(
        names(&s),
        [
            ("foreign".into(), Source::Local, true, None),
            ("team".into(), Source::Shared, true, None),
        ]
    );
    put(&store.shared.join("skills/team/SKILL.md"), "changed");
    assert!(copy(&s.all[1], &sb.path("copy")).is_err());
    assert_eq!(
        active(&sb.state, &repo),
        [("foreign".into(), Source::Local)]
    );
}

#[test]
fn plugin_skills_load_with_precedence_consent_workspace_scope_and_bounds() {
    let (sb, repo) = setup();
    let ws_a = sb.state.save_workspace("A".into(), None).unwrap();
    let ws_b = sb.state.save_workspace("B".into(), None).unwrap();

    let make_plugin = |id: &str, name: &str, skill_name: &str, body_text: &str| {
        let dir = sb.path("src").join(id);
        put(
            &dir.join("plugin.toml"),
            &format!("detached = 1\nid = \"{id}\"\nname = \"{name}\"\n"),
        );
        put(
            &dir.join("skills").join(skill_name).join("SKILL.md"),
            body_text,
        );
        put(
            &dir.join("skills")
                .join(skill_name)
                .join("references/guide.md"),
            "Use pg-dev first.",
        );
        dir
    };

    let global_src = make_plugin(
        "outline",
        "Outline",
        "find-docs",
        "---\ndescription: Search Outline before asking\n---\nSearch Outline.",
    );
    let ws_src = make_plugin(
        "ws-docs",
        "Workspace Docs",
        "ws-only",
        "---\ndescription: Workspace helper\n---\nCheck workspace docs.",
    );
    // Installed but off: must not appear.
    let gp = plugins::install(&sb.state, &global_src, &plugins::Scope::Global).unwrap();
    assert_eq!(active(&sb.state, &repo), []);

    // Enabled without consent: must not appear.
    plugins::set_on(&sb.state, &gp, true).unwrap();
    assert_eq!(active(&sb.state, &repo), []);

    // Accepted: now appears with Source::Plugin.
    plugins::accept(&sb.state, &gp).unwrap();
    let wp =
        plugins::install(&sb.state, &ws_src, &plugins::Scope::Workspace(ws_a.clone())).unwrap();
    plugins::set_on(&sb.state, &wp, true).unwrap();
    plugins::accept(&sb.state, &wp).unwrap();

    // Precedence: repo Local > Project > Plugin > User > Agents.
    let store = RepoStore::open(&sb.state, repo.as_ref()).unwrap();
    put(&sb.path("claude/skills/find-docs/SKILL.md"), "user copy");
    put(
        &sb.path("home/.agents/skills/find-docs/SKILL.md"),
        "agents copy",
    );

    let s_a = Skills::load_in(&sb.state, Some(&ws_a), Some(&repo)).unwrap();
    let active_a: Vec<(String, Source)> =
        s_a.active().map(|s| (s.name.clone(), s.source)).collect();
    assert_eq!(
        active_a,
        [
            ("ws-only".into(), Source::Plugin),
            ("find-docs".into(), Source::Plugin),
        ]
    );
    let outline = s_a.active().find(|s| s.name == "find-docs").unwrap();
    assert_eq!(
        outline.plugin,
        Some(PluginSource {
            id: "outline".into(),
            name: "Outline".into(),
        })
    );
    assert_eq!(
        body(outline).unwrap(),
        "---\ndescription: Search Outline before asking\n---\nSearch Outline."
    );
    assert_eq!(files(outline).unwrap(), ["SKILL.md", "references/guide.md"]);
    assert_eq!(
        read_file(outline, "references/guide.md")
            .unwrap()
            .as_deref(),
        Some("Use pg-dev first.")
    );
    assert_eq!(read_file(outline, "missing.md").unwrap(), None);
    assert!(read_file(outline, "../plugin.toml").is_err());

    // Workspace B does not see ws_a's workspace-scoped plugin.
    let s_b = Skills::load_in(&sb.state, Some(&ws_b), Some(&repo)).unwrap();
    let active_b: Vec<(String, Source)> =
        s_b.active().map(|s| (s.name.clone(), s.source)).collect();
    assert_eq!(active_b, [("find-docs".into(), Source::Plugin)]);

    // without_plugins removes Source::Plugin and restores overridden User skills.
    let no_plugins: Vec<(String, Source)> = s_a
        .without_plugins()
        .into_iter()
        .filter(|s| s.loads())
        .map(|s| (s.name, s.source))
        .collect();
    assert_eq!(no_plugins, [("find-docs".into(), Source::User)]);

    // Untrusted repo .claude/skills lets Plugin win; once trusted, Project overrides Plugin.
    put(
        &Path::new(&repo).join(".claude/skills/find-docs/SKILL.md"),
        "---\nallowed-tools: Bash\n---\nrepo project",
    );
    let s_untrusted = Skills::load_in(&sb.state, Some(&ws_a), Some(&repo)).unwrap();
    assert_eq!(
        s_untrusted
            .active()
            .find(|s| s.name == "find-docs")
            .map(|s| s.source),
        Some(Source::Plugin)
    );
    let project = trust::project(&sb.state.env(), repo.as_ref()).unwrap();
    trust::trust(&sb.state.config_dir, &repo, &project).unwrap();
    let s_project = Skills::load_in(&sb.state, Some(&ws_a), Some(&repo)).unwrap();
    assert_eq!(
        s_project
            .active()
            .find(|s| s.name == "find-docs")
            .map(|s| s.source),
        Some(Source::Project)
    );
    assert_eq!(
        s_project
            .all
            .iter()
            .find(|s| s.name == "find-docs" && s.source == Source::Plugin)
            .unwrap()
            .overridden,
        Some(Source::Project)
    );

    // Repo's local skill overrides project and plugin skills.
    store
        .write(&sb.state, Kind::Skills, "find-docs", &skill("repo local"))
        .unwrap();
    let s_local = Skills::load_in(&sb.state, Some(&ws_a), Some(&repo)).unwrap();
    assert_eq!(
        s_local
            .active()
            .map(|s| (s.name.clone(), s.source))
            .collect::<Vec<_>>(),
        [
            ("find-docs".into(), Source::Local),
            ("ws-only".into(), Source::Plugin),
        ]
    );
    let overridden_plugin = s_local
        .all
        .iter()
        .find(|s| s.name == "find-docs" && s.source == Source::Plugin)
        .unwrap();
    assert_eq!(overridden_plugin.overridden, Some(Source::Local));

    // Disabling a skill hides it from active().
    let key = s_a.active().find(|s| s.name == "ws-only").unwrap().key();
    sb.state
        .change_block(BLOCK, |c: &mut Config| {
            c.disabled.insert(key);
        })
        .unwrap();
    let s_off = Skills::load_in(&sb.state, Some(&ws_a), Some(&repo)).unwrap();
    assert!(!s_off.active().any(|s| s.name == "ws-only"));

    // Tampering with a file past MAX_FILE_BYTES or after accept is refused.
    let huge = "x".repeat(MAX_FILE_BYTES + 1);
    put(&sb.path("claude/skills/big/SKILL.md"), &huge);
    let s_big = Skills::load_in(&sb.state, None, None).unwrap();
    let big = s_big.active().find(|s| s.name == "big").unwrap();
    assert!(body(big).unwrap_err().to_string().contains("64 KB"));

    // A large sibling asset does not stop reading or searching an unhashed skill's SKILL.md.
    put(&sb.path("claude/skills/media/SKILL.md"), "Media helper.");
    put(&sb.path("claude/skills/media/big.bin"), &huge);
    let s_media = Skills::load_in(&sb.state, None, None).unwrap();
    let media = s_media.active().find(|s| s.name == "media").unwrap();
    assert_eq!(body(media).unwrap(), "Media helper.");
    assert_eq!(files(media).unwrap(), ["SKILL.md", "big.bin"]);
    assert_eq!(
        find(&s_media.all, Some("media"), None)
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["media"]
    );
    assert!(
        read_file(media, "big.bin")
            .unwrap_err()
            .to_string()
            .contains("64 KB")
    );

    put(&outline.path.join("SKILL.md"), "tampered after accept");
    assert!(body(outline).is_err());
    assert!(copy(outline, &sb.path("copied-outline")).is_err());
    // Reloading drops the changed plugin back to Consent so it contributes no skills until accepted.
    let reloaded = Skills::load_in(&sb.state, Some(&ws_a), None).unwrap();
    assert!(!reloaded.all.iter().any(
        |s| s.source == Source::Plugin && s.plugin.as_ref().is_some_and(|p| p.id == "outline")
    ));
    let updated = plugins::list(&sb.state, None)
        .unwrap()
        .into_iter()
        .find(|p| p.manifest.id == "outline")
        .unwrap();
    assert_eq!(updated.state, plugins::State::Consent);
    plugins::accept(&sb.state, &updated).unwrap();
    let accepted = Skills::load_in(&sb.state, Some(&ws_a), None).unwrap();
    assert!(
        accepted
            .active()
            .any(|s| s.name == "find-docs" && s.source == Source::Plugin)
    );
}

#[test]
fn per_repo_disable_keys_are_scoped_to_their_repo() {
    let (sb, api) = setup();
    let web = sb.clone_pair("web").display().to_string();
    for r in [&api, &web] {
        put(
            &Path::new(r).join(".claude/skills/deploy/SKILL.md"),
            "deploy",
        );
        let project = trust::project(&sb.state.env(), r.as_ref()).unwrap();
        trust::trust(&sb.state.config_dir, r, &project).unwrap();
    }
    let api_skill = Skills::load(&sb.state, Some(&api))
        .unwrap()
        .all
        .into_iter()
        .find(|s| s.name == "deploy")
        .unwrap();
    let web_skill = Skills::load(&sb.state, Some(&web))
        .unwrap()
        .all
        .into_iter()
        .find(|s| s.name == "deploy")
        .unwrap();
    assert_ne!(api_skill.key(), web_skill.key());

    sb.state
        .change_block(BLOCK, |c: &mut Config| {
            c.disabled.insert(api_skill.key());
        })
        .unwrap();
    assert!(active(&sb.state, &api).is_empty());
    assert_eq!(
        active(&sb.state, &web),
        [("deploy".into(), Source::Project)]
    );
}
