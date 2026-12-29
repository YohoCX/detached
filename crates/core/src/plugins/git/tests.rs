use super::*;
use crate::git::testutil::Sandbox;

pub(super) fn put(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Creates a bare repo `bare.git` and a working clone `work` to push commits and tags from.
pub(super) fn bare_repo(sb: &Sandbox, name: &str) -> (PathBuf, PathBuf) {
    let root = sb.dir.path();
    let bare = root.join(format!("{name}.git"));
    let work = root.join(name);
    sb.git(root, &["init", "-q", "--bare", bare.to_str().unwrap()]);
    sb.git(
        root,
        &[
            "clone",
            "-q",
            bare.to_str().unwrap(),
            work.to_str().unwrap(),
        ],
    );
    (bare, work)
}

pub(super) fn commit_all(sb: &Sandbox, work: &Path, msg: &str) -> String {
    sb.git(work, &["add", "-A"]);
    sb.git(work, &["commit", "-qm", msg]);
    sb.git(work, &["push", "-q", "origin", "HEAD:main"]);
    sb.git(work, &["rev-parse", "HEAD"])
}

pub(super) fn tag(sb: &Sandbox, work: &Path, name: &str) {
    sb.git(work, &["tag", "-a", name, "-m", name]);
    sb.git(work, &["push", "-q", "origin", name]);
}

pub(super) fn plugin_toml(id: &str, version: &str, cmd: &str) -> String {
    format!(
        "detached = 1\nid = \"{id}\"\nname = \"Demo\"\nversion = \"{version}\"\n\n\
         [[tabs]]\nid = \"rows\"\ntitle = \"Rows\"\nsource = [\"sh\", \"-c\", \"{cmd}\"]\n"
    )
}

#[test]
fn a_git_install_keeps_tracked_files_its_gitignore_lists() {
    let sb = Sandbox::new();
    let (bare, work) = bare_repo(&sb, "built");
    put(
        &work.join("plugin.toml"),
        &plugin_toml("built", "0.1.0", "echo []"),
    );
    put(&work.join(".gitignore"), "dist/\n");
    put(&work.join("dist/run.js"), "run");
    sb.git(&work, &["add", "-f", "dist/run.js"]);
    commit_all(&sb, &work, "v0.1.0");
    let url = bare.display().to_string();
    let p = install_git(
        &sb.state,
        &url,
        "main",
        None,
        &Scope::Global,
        &Cancel::default(),
    )
    .unwrap();
    assert!(p.dir.join("dist").join("run.js").is_file());
}

#[test]
fn manifest_diff_reports_commands_secrets_hooks_mcp_and_skills() {
    let old_toml = r#"
detached = 2
id = "outline"
name = "Outline"
version = "0.1.0"
skills = "skills"

[[secrets]]
name = "API_KEY"
required = true

[[hooks]]
id = "ci"
on = ["pipeline.failed"]
run = ["python3", "notify.py"]

[mcp]
run = ["uvx", "mcp-outline==1.2.0"]
tools = ["search_documents", "read_document"]

[[tabs]]
id = "t"
title = "T"
source = ["echo", "old"]
"#;
    let new_toml = r#"
detached = 2
id = "outline"
name = "Outline"
version = "0.2.0"
skills = "skills"

[[secrets]]
name = "API_KEY"
required = true

[[secrets]]
name = "API_URL"
default = "https://docs.example.com"

[[hooks]]
id = "ci"
on = ["pipeline.failed", "mr.merged"]
branches = ["main"]
run = ["python3", "notify.py"]

[mcp]
run = ["uvx", "mcp-outline==1.3.0"]
tools = ["search_documents", "list_collections"]

[[tabs]]
id = "t"
title = "T"
source = ["echo", "new"]
"#;
    let mut old_files = Files::new();
    old_files.insert("plugin.toml".into(), old_toml.into());
    old_files.insert("skills/find-docs/SKILL.md".into(), b"v1".to_vec());
    old_files.insert("skills/old-skill/SKILL.md".into(), b"gone".to_vec());

    let mut new_files = Files::new();
    new_files.insert("plugin.toml".into(), new_toml.into());
    new_files.insert("skills/find-docs/SKILL.md".into(), b"v2".to_vec());
    new_files.insert("skills/new-skill/SKILL.md".into(), b"added".to_vec());

    let diff = diff_plugin(&old_files, &new_files).unwrap();
    assert_eq!(diff.old_version, "0.1.0");
    assert_eq!(diff.new_version, "0.2.0");
    assert_eq!(diff.commands.removed, vec!["tab t source: echo old"]);
    assert_eq!(diff.commands.added, vec!["tab t source: echo new"]);
    assert_eq!(
        diff.secrets.added,
        vec!["API_URL (default: https://docs.example.com)"]
    );
    assert!(diff.secrets.removed.is_empty());
    assert_eq!(
        diff.hooks.removed,
        vec!["ci [pipeline.failed] -> python3 notify.py"]
    );
    assert_eq!(
        diff.hooks.added,
        vec!["ci [pipeline.failed, mr.merged] (main) -> python3 notify.py"]
    );
    assert!(
        diff.mcp
            .removed
            .contains(&"run: uvx mcp-outline==1.2.0".to_string())
    );
    assert!(
        diff.mcp
            .added
            .contains(&"run: uvx mcp-outline==1.3.0".to_string())
    );
    assert!(
        diff.mcp
            .removed
            .contains(&"tool: read_document".to_string())
    );
    assert!(
        diff.mcp
            .added
            .contains(&"tool: list_collections".to_string())
    );
    assert_eq!(diff.skills.added, vec!["new-skill"]);
    assert_eq!(diff.skills.removed, vec!["old-skill"]);
    assert_eq!(diff.skills.changed, vec!["find-docs"]);
}

#[test]
fn install_git_enforces_size_cap_and_disables_hooks_and_submodules() {
    let sb = Sandbox::new();
    let (bare, work) = bare_repo(&sb, "guarded");
    put(
        &work.join("plugin.toml"),
        &plugin_toml("guarded", "0.1.0", "echo []"),
    );
    // Add a submodule gitlink; install_git must not recurse into it.
    let (sub_bare, sub_work) = bare_repo(&sb, "submod");
    put(&sub_work.join("secret.txt"), "should-not-checkout");
    commit_all(&sb, &sub_work, "sub");
    sb.git(
        &work,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            sub_bare.to_str().unwrap(),
            "vendor",
        ],
    );
    commit_all(&sb, &work, "with-sub");
    tag(&sb, &work, "v0.1.0");

    let hooks_dir = sb.path("global-hooks");
    let marker = sb.path("hook-ran");
    fs::create_dir_all(&hooks_dir).unwrap();
    let hook = hooks_dir.join("post-checkout");
    fs::write(
        &hook,
        format!("#!/bin/sh\ntouch '{}'\n", crate::testutil::sh_path(&marker)),
    )
    .unwrap();
    #[cfg(unix)]
    fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let global_cfg = sb.path("home/.gitconfig");
    let mut cfg = fs::read_to_string(&global_cfg).unwrap();
    cfg.push_str(&format!(
        "\n[core]\n\thooksPath = {}\n",
        crate::testutil::sh_path(&hooks_dir)
    ));
    fs::write(&global_cfg, cfg).unwrap();

    let url = bare.display().to_string();
    let p = install_git(
        &sb.state,
        &url,
        "v0.1.0",
        None,
        &Scope::Global,
        &Cancel::default(),
    )
    .unwrap();
    assert!(!p.dir.join("vendor/secret.txt").exists());
    assert!(!marker.exists(), "git post-checkout hook must not run");

    // Over 8 MB is refused cleanly.
    let (big_bare, big_work) = bare_repo(&sb, "big-plugin");
    put(
        &big_work.join("plugin.toml"),
        &plugin_toml("big-plugin", "0.1.0", "echo []"),
    );
    fs::write(big_work.join("blob"), vec![0u8; MAX as usize]).unwrap();
    commit_all(&sb, &big_work, "big");
    tag(&sb, &big_work, "v0.1.0");
    let err = install_git(
        &sb.state,
        &big_bare.display().to_string(),
        "v0.1.0",
        None,
        &Scope::Global,
        &Cancel::default(),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("more than 8 MB"), "{err}");
    assert!(!sb.path("config/plugins/big-plugin").exists());
}
