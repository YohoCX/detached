use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::plugins;
use crate::state::AppState;
use crate::store::{Kind, RepoStore, Scope as StoreScope};

const MAX_PLAYBOOK_BYTES: u64 = 64 * 1024;

const SCOPE: &str = "Estimate scope in work items, files and repositories likely to change, \
    decisions the owner must make, and whether the work fits in one agent context. Never estimate \
    time or usage. Leave those estimates to Detached. Revise the scope when the owner corrects it.";

pub const COMMON: &str = include_str!("playbooks/common.md");
pub const STEP: &str = include_str!("playbooks/step.md");
pub const BUILTIN_NAMES: [&str; 5] = ["work", "brainstorm", "plan-review", "cookbook", "conductor"];

const BUILTINS: [(&str, &str); 5] = [
    ("work", include_str!("playbooks/work.md")),
    ("brainstorm", include_str!("playbooks/brainstorm.md")),
    ("plan-review", include_str!("playbooks/plan-review.md")),
    ("cookbook", include_str!("playbooks/cookbook.md")),
    ("conductor", include_str!("playbooks/conductor.md")),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    Local,
    Shared,
    Plugin,
    Builtin,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybookInfo {
    pub name: String,
    pub source: Source,
    pub plugin: Option<String>,
    pub title: Option<String>,
}

pub fn load(name: &str, repo: Option<(&AppState, &Path)>) -> Result<String> {
    resolve(
        name,
        repo.map(|(core, _)| core),
        repo.map(|(_, path)| path),
        None,
        false,
    )
}

/// Resolves a playbook in precedence order: repo store (`Local` > `Shared`), enabled plugins
/// (`<plugin-id>:<name>` when `allow_plugins`), then built-ins.
pub fn resolve(
    name: &str,
    core: Option<&AppState>,
    repo: Option<&Path>,
    workspace: Option<&str>,
    allow_plugins: bool,
) -> Result<String> {
    let Some((plugin_id, stem)) = parse_name(name) else {
        return Err(Error::Other(format!("Unknown playbook: {name}")));
    };
    if let (Some(core), Some(repo)) = (core, repo)
        && let Some(text) = load_repo(core, repo, name, plugin_id, stem)?
    {
        return Ok(finish(name, &text));
    }
    if let Some(plugin_id) = plugin_id {
        if allow_plugins
            && let Some(core) = core
            && let Some(text) = load_plugin(core, workspace, plugin_id, stem)?
        {
            return Ok(finish(name, &text));
        }
        return Err(Error::Other(format!("Unknown playbook: {name}")));
    }
    let builtin = BUILTINS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, text)| *text)
        .ok_or_else(|| Error::Other(format!("Unknown playbook: {name}")))?;
    Ok(finish(name, builtin))
}

/// Lists active playbooks in precedence order: repo store, enabled plugins, then built-ins.
pub fn list(
    core: Option<&AppState>,
    repo: Option<&Path>,
    workspace: Option<&str>,
    allow_plugins: bool,
) -> Result<Vec<PlaybookInfo>> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    if let (Some(core), Some(repo)) = (core, repo) {
        let store = RepoStore::open(core, repo)?;
        for item in store
            .list(core, Kind::Playbooks)?
            .into_iter()
            .flatten()
            .filter(|i| !i.overridden && i.trusted)
        {
            let source = match item.scope {
                StoreScope::Local => Source::Local,
                _ => Source::Shared,
            };
            let Ok(meta) = fs::symlink_metadata(&item.path) else {
                continue;
            };
            if meta.file_type().is_file() {
                if let Some(name) = item.name.strip_suffix(".md")
                    && parse_name(name).is_some()
                    && seen.insert(name.to_string())
                    && let Ok(text) = read_bounded(&item.path, &item.name)
                {
                    out.push(PlaybookInfo {
                        name: name.to_string(),
                        source,
                        plugin: None,
                        title: heading(&text),
                    });
                }
            } else if meta.file_type().is_dir() && plugins::valid(&item.name) {
                for (stem, path) in markdown_entries(&item.path) {
                    let name = format!("{}:{stem}", item.name);
                    if seen.insert(name.clone())
                        && let Ok(text) = read_bounded(&path, &name)
                    {
                        out.push(PlaybookInfo {
                            name,
                            source,
                            plugin: None,
                            title: heading(&text),
                        });
                    }
                }
            }
        }
    }
    if allow_plugins && let Some(core) = core {
        let mut installed = plugins::list(core, workspace)?;
        installed.sort_by_key(|p| (p.scope == plugins::Scope::Global, p.manifest.id.clone()));
        for p in installed
            .into_iter()
            .filter(|p| !p.shadowed && p.state == plugins::State::On)
        {
            let dir = p.dir.join("playbooks");
            if !fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_dir()) {
                continue;
            }
            let plugin_name = if p.manifest.name.is_empty() {
                p.manifest.id.clone()
            } else {
                p.manifest.name.clone()
            };
            for (stem, path) in markdown_entries(&dir) {
                let name = format!("{}:{stem}", p.manifest.id);
                if seen.insert(name.clone())
                    && let Ok(text) = read_bounded(&path, &name)
                {
                    out.push(PlaybookInfo {
                        name,
                        source: Source::Plugin,
                        plugin: Some(plugin_name.clone()),
                        title: heading(&text),
                    });
                }
            }
        }
    }
    for (name, text) in BUILTINS {
        if seen.insert(name.to_string()) {
            out.push(PlaybookInfo {
                name: name.into(),
                source: Source::Builtin,
                plugin: None,
                title: heading(text),
            });
        }
    }
    Ok(out)
}

fn load_repo(
    core: &AppState,
    repo: &Path,
    name: &str,
    plugin_id: Option<&str>,
    stem: &str,
) -> Result<Option<String>> {
    let store = RepoStore::open(core, repo)?;
    let file = format!("{name}.md");
    let rel = PathBuf::from(format!("{stem}.md"));
    for entry in store.list(core, Kind::Playbooks)? {
        let item = match entry {
            Ok(item) if !item.overridden => item,
            Ok(_) => continue,
            Err(fault)
                if !fault.overridden
                    && (fault.name == file || plugin_id == Some(fault.name.as_str())) =>
            {
                return Err(Error::Other(fault.reason));
            }
            Err(_) => continue,
        };
        if item.name == file {
            if !item.trusted {
                return Err(Error::Other(format!(
                    "{file} needs acceptance on the Sharing page"
                )));
            }
            let mut files = store
                .load(core, Kind::Playbooks, &file, None)?
                .ok_or_else(|| {
                    Error::Other(format!("{file} needs acceptance on the Sharing page"))
                })?;
            let bytes = files
                .remove(Path::new(""))
                .ok_or_else(|| Error::Other(format!("{file} must be a Markdown file")))?;
            return Ok(Some(read_text(bytes, &file)?));
        }
        if plugin_id == Some(item.name.as_str())
            && fs::symlink_metadata(&item.path).is_ok_and(|m| m.file_type().is_dir())
            && fs::symlink_metadata(item.path.join(&rel)).is_ok_and(|m| m.file_type().is_file())
        {
            let label = format!("{}/{stem}.md", item.name);
            if !item.trusted {
                return Err(Error::Other(format!(
                    "{label} needs acceptance on the Sharing page"
                )));
            }
            let mut files = store
                .load(core, Kind::Playbooks, &item.name, None)?
                .ok_or_else(|| {
                    Error::Other(format!("{label} needs acceptance on the Sharing page"))
                })?;
            if let Some(bytes) = files.remove(&rel) {
                return Ok(Some(read_text(bytes, &label)?));
            }
        }
    }
    Ok(None)
}

fn load_plugin(
    core: &AppState,
    workspace: Option<&str>,
    plugin_id: &str,
    stem: &str,
) -> Result<Option<String>> {
    let plugin = plugins::list(core, workspace)?
        .into_iter()
        .find(|p| !p.shadowed && p.state == plugins::State::On && p.manifest.id == plugin_id);
    let Some(plugin) = plugin else {
        return Ok(None);
    };
    let dir = plugin.dir.join("playbooks");
    if !fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_dir()) {
        return Ok(None);
    }
    let path = dir.join(format!("{stem}.md"));
    if !fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file()) {
        return Ok(None);
    }
    read_bounded(&path, &format!("{plugin_id}:{stem}")).map(Some)
}

fn markdown_entries(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let stem = name.strip_suffix(".md")?;
            if !valid_stem(stem) {
                return None;
            }
            let path = e.path();
            fs::symlink_metadata(&path)
                .is_ok_and(|m| m.file_type().is_file())
                .then(|| (stem.to_string(), path))
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries
}

fn read_bounded(path: &Path, label: &str) -> Result<String> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Err(Error::Other(format!("{label} cannot be a symlink")));
    }
    if !meta.file_type().is_file() {
        return Err(Error::Other(format!("{label} must be a Markdown file")));
    }
    if meta.len() > MAX_PLAYBOOK_BYTES {
        return Err(Error::Other(format!("{label} is larger than 64 KB")));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_PLAYBOOK_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_PLAYBOOK_BYTES {
        return Err(Error::Other(format!("{label} is larger than 64 KB")));
    }
    read_text(bytes, label)
}

fn read_text(bytes: Vec<u8>, label: &str) -> Result<String> {
    let text =
        String::from_utf8(bytes).map_err(|_| Error::Other(format!("{label} is not UTF-8")))?;
    if text.trim().is_empty() {
        return Err(Error::Other(format!("{label} is empty")));
    }
    Ok(text)
}

fn parse_name(name: &str) -> Option<(Option<&str>, &str)> {
    if let Some((plugin, stem)) = name.split_once(':') {
        (plugins::valid(plugin) && valid_stem(stem)).then_some((Some(plugin), stem))
    } else {
        valid_stem(name).then_some((None, name))
    }
}

fn valid_stem(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn heading(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.trim_start_matches('#').trim())
        .filter(|line| !line.is_empty())
        .map(String::from)
}

fn finish(name: &str, text: &str) -> String {
    match name {
        "cookbook" | "conductor" => text.trim().to_owned(),
        _ => format!("{}\n\n{SCOPE}", text.trim()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;
    use crate::store::Scope;

    #[test]
    fn the_playbooks_describe_the_work_and_estimate_scope() {
        for (name, expected) in [
            ("work", "`work` fits"),
            ("brainstorm", "\"mode\": \"brainstorm\""),
            ("plan-review", "\"mode\": \"plan-review\""),
        ] {
            let text = load(name, None).unwrap();
            assert!(text.contains(expected), "{text}");
            assert!(text.ends_with(SCOPE), "{text}");
        }
        assert!(!load("cookbook", None).unwrap().contains(SCOPE));
        assert!(!load("conductor", None).unwrap().contains(SCOPE));
        assert!(load("../work", None).is_err());
    }

    #[test]
    fn built_in_playbooks_drop_budget_and_stay_within_size_limits() {
        let texts: [(&str, &str, usize); 8] = [
            ("common", COMMON, 220),
            (
                "session_chat",
                crate::backend::SESSION_CHAT_INSTRUCTIONS,
                220,
            ),
            ("step", STEP, 170),
            ("conductor", BUILTINS[4].1, 1000),
            ("work", BUILTINS[0].1, 200),
            ("brainstorm", BUILTINS[1].1, 130),
            ("plan-review", BUILTINS[2].1, 130),
            ("cookbook", BUILTINS[3].1, 2900),
        ];
        for (name, text, max_words) in texts {
            assert!(
                !text.to_ascii_lowercase().contains("budget"),
                "{name} mentions budget"
            );
            let words = text.split_whitespace().count();
            assert!(
                words <= max_words,
                "{name} has {words} words (limit {max_words})"
            );
        }
    }

    #[test]
    fn repo_playbooks_use_accepted_contents_and_local_precedence() {
        let sb = Sandbox::new();
        let repo = sb.path("repo");
        std::fs::create_dir(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        let get = || load("work", Some((&sb.state, &repo)));
        assert_eq!(get().unwrap(), load("work", None).unwrap());

        let store = RepoStore::open(&sb.state, &repo).unwrap();
        let name = "work.md";
        let shared = store
            .path(&sb.state, Kind::Playbooks, Scope::Shared, name)
            .unwrap();
        std::fs::create_dir_all(shared.parent().unwrap()).unwrap();
        std::fs::write(&shared, "Shared instructions.").unwrap();
        let accept_shared = || {
            let item = store
                .item(&sb.state, Kind::Playbooks, Scope::Shared, name)
                .unwrap();
            store.accept(&sb.state, &item).unwrap();
        };
        assert!(get().unwrap_err().to_string().contains("needs acceptance"));
        accept_shared();
        assert_eq!(get().unwrap(), format!("Shared instructions.\n\n{SCOPE}"));
        std::fs::write(&shared, "Edited instructions.").unwrap();
        assert!(get().unwrap_err().to_string().contains("needs acceptance"));
        accept_shared();
        assert_eq!(get().unwrap(), format!("Edited instructions.\n\n{SCOPE}"));

        let local = [(Default::default(), b"Local instructions.".to_vec())].into();
        store
            .write(&sb.state, Kind::Playbooks, name, &local)
            .unwrap();
        assert_eq!(get().unwrap(), format!("Local instructions.\n\n{SCOPE}"));
    }

    #[test]
    fn plugin_playbook_resolves_by_name_respects_consent_and_loses_to_repo_override() {
        let sb = Sandbox::new();
        let repo = sb.path("repo");
        fs::create_dir(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        let ws = sb.state.save_workspace("Work".into(), None).unwrap();

        let example = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/plugins/team-conventions")
            .canonicalize()
            .unwrap();
        let installed = plugins::install(&sb.state, &example, &plugins::Scope::Global).unwrap();
        // Off: hidden from list and resolve.
        assert!(
            resolve(
                "team-conventions:incident",
                Some(&sb.state),
                None,
                Some(&ws),
                true
            )
            .is_err()
        );
        assert!(
            !list(Some(&sb.state), None, Some(&ws), true)
                .unwrap()
                .iter()
                .any(|p| p.name == "team-conventions:incident")
        );

        // On without consent: still hidden because playbooks require consent.
        plugins::set_on(&sb.state, &installed, true).unwrap();
        let pending = plugins::active(&sb.state, Some(&ws), "team-conventions").unwrap();
        assert_eq!(pending.state, plugins::State::Consent);
        assert!(
            resolve(
                "team-conventions:incident",
                Some(&sb.state),
                None,
                Some(&ws),
                true
            )
            .is_err()
        );

        // Consented: resolves and lists for allowed sessions, blocked when allow_plugins is false.
        plugins::accept(&sb.state, &pending).unwrap();
        let text = resolve(
            "team-conventions:incident",
            Some(&sb.state),
            None,
            Some(&ws),
            true,
        )
        .unwrap();
        assert!(text.contains("# Incident"), "{text}");
        assert!(text.ends_with(SCOPE), "{text}");
        let listed = list(Some(&sb.state), None, Some(&ws), true).unwrap();
        let info = listed
            .iter()
            .find(|p| p.name == "team-conventions:incident")
            .expect("plugin playbook listed");
        assert_eq!(info.source, Source::Plugin);
        assert_eq!(info.plugin.as_deref(), Some("Team Conventions"));
        assert_eq!(info.title.as_deref(), Some("Incident"));

        assert!(
            resolve(
                "team-conventions:incident",
                Some(&sb.state),
                None,
                Some(&ws),
                false
            )
            .is_err()
        );
        assert!(
            !list(Some(&sb.state), None, Some(&ws), false)
                .unwrap()
                .iter()
                .any(|p| p.name == "team-conventions:incident")
        );

        // Also verify the example plugin's two skills load cleanly.
        let skills = crate::skills::Skills::load_in(&sb.state, Some(&ws), None).unwrap();
        let names: Vec<_> = skills.active().map(|s| s.name.as_str()).collect();
        assert!(names.contains(&"api-migrations"), "{names:?}");
        assert!(names.contains(&"error-style"), "{names:?}");

        // Workspace install shadows global install.
        let ws_src = sb.path("ws-team");
        fs::create_dir_all(ws_src.join("playbooks")).unwrap();
        fs::write(
            ws_src.join("plugin.toml"),
            "detached = 2\nid = \"team-conventions\"\nname = \"Workspace Conventions\"\n",
        )
        .unwrap();
        fs::write(
            ws_src.join("playbooks/incident.md"),
            "# Workspace Incident\nRun workspace steps.",
        )
        .unwrap();
        let ws_p =
            plugins::install(&sb.state, &ws_src, &plugins::Scope::Workspace(ws.clone())).unwrap();
        plugins::set_on(&sb.state, &ws_p, true).unwrap();
        plugins::accept(&sb.state, &ws_p).unwrap();
        let ws_text = resolve(
            "team-conventions:incident",
            Some(&sb.state),
            None,
            Some(&ws),
            true,
        )
        .unwrap();
        assert!(ws_text.contains("Run workspace steps."), "{ws_text}");

        // Repo override with the same name beats the plugin playbook.
        let store = RepoStore::open(&sb.state, &repo).unwrap();
        let shared = store
            .path(
                &sb.state,
                Kind::Playbooks,
                Scope::Shared,
                "team-conventions",
            )
            .unwrap();
        fs::create_dir_all(&shared).unwrap();
        fs::write(
            shared.join("incident.md"),
            "# Repo Shared Incident\nShared.",
        )
        .unwrap();
        assert!(
            resolve(
                "team-conventions:incident",
                Some(&sb.state),
                Some(&repo),
                Some(&ws),
                true
            )
            .unwrap_err()
            .to_string()
            .contains("needs acceptance")
        );
        let item = store
            .item(
                &sb.state,
                Kind::Playbooks,
                Scope::Shared,
                "team-conventions",
            )
            .unwrap();
        store.accept(&sb.state, &item).unwrap();
        let repo_shared = resolve(
            "team-conventions:incident",
            Some(&sb.state),
            Some(&repo),
            Some(&ws),
            true,
        )
        .unwrap();
        assert_eq!(
            repo_shared,
            format!("# Repo Shared Incident\nShared.\n\n{SCOPE}")
        );
        let listed_repo = list(Some(&sb.state), Some(&repo), Some(&ws), true).unwrap();
        let repo_info = listed_repo
            .iter()
            .find(|p| p.name == "team-conventions:incident")
            .unwrap();
        assert_eq!(repo_info.source, Source::Shared);
        assert_eq!(repo_info.plugin, None);
        assert_eq!(
            listed_repo
                .iter()
                .filter(|p| p.name == "team-conventions:incident")
                .count(),
            1
        );

        let local = [(
            PathBuf::from("incident.md"),
            b"# Repo Local Incident\nLocal.".to_vec(),
        )]
        .into();
        store
            .write(&sb.state, Kind::Playbooks, "team-conventions", &local)
            .unwrap();
        let repo_local = resolve(
            "team-conventions:incident",
            Some(&sb.state),
            Some(&repo),
            Some(&ws),
            true,
        )
        .unwrap();
        assert_eq!(
            repo_local,
            format!("# Repo Local Incident\nLocal.\n\n{SCOPE}")
        );

        // Oversized plugin playbook reports the 64 KiB cap clearly.
        let big_src = sb.path("big-plugin");
        fs::create_dir_all(big_src.join("playbooks")).unwrap();
        fs::write(
            big_src.join("plugin.toml"),
            "detached = 2\nid = \"big-plugin\"\nname = \"Big\"\n",
        )
        .unwrap();
        fs::write(
            big_src.join("playbooks/huge.md"),
            "x".repeat((MAX_PLAYBOOK_BYTES as usize) + 1),
        )
        .unwrap();
        let big = plugins::install(&sb.state, &big_src, &plugins::Scope::Global).unwrap();
        plugins::set_on(&sb.state, &big, true).unwrap();
        plugins::accept(&sb.state, &big).unwrap();
        let err = resolve("big-plugin:huge", Some(&sb.state), None, Some(&ws), true)
            .unwrap_err()
            .to_string();
        assert!(err.contains("is larger than 64 KB"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn local_directory_override_beats_shared_colon_named_file() {
        let sb = Sandbox::new();
        let repo = sb.path("repo");
        fs::create_dir(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        let store = RepoStore::open(&sb.state, &repo).unwrap();

        let shared = store
            .path(
                &sb.state,
                Kind::Playbooks,
                Scope::Shared,
                "team-conventions:incident.md",
            )
            .unwrap();
        fs::create_dir_all(shared.parent().unwrap()).unwrap();
        fs::write(&shared, "# Shared Colon\nShared.").unwrap();
        let item = store
            .item(
                &sb.state,
                Kind::Playbooks,
                Scope::Shared,
                "team-conventions:incident.md",
            )
            .unwrap();
        store.accept(&sb.state, &item).unwrap();

        let local = [(
            PathBuf::from("incident.md"),
            b"# Local Dir\nLocal.".to_vec(),
        )]
        .into();
        store
            .write(&sb.state, Kind::Playbooks, "team-conventions", &local)
            .unwrap();

        let listed = list(Some(&sb.state), Some(&repo), None, false).unwrap();
        let info = listed
            .iter()
            .find(|p| p.name == "team-conventions:incident")
            .unwrap();
        assert_eq!(info.source, Source::Local);
        assert_eq!(
            resolve(
                "team-conventions:incident",
                Some(&sb.state),
                Some(&repo),
                None,
                false
            )
            .unwrap(),
            format!("# Local Dir\nLocal.\n\n{SCOPE}")
        );
    }
}
