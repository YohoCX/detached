//! Skills from the folder list: the repo's stores, the repo's `.claude`, enabled consented
//! plugins, the user's `~/.claude` and `~/.agents`, in that precedence.

use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::state::AppState;
use crate::store::{self, Kind, RepoStore, Scope};
use crate::{claude, plugins, proc, trust};

pub const BLOCK: &str = "skills";
pub const MAX_FILE_BYTES: usize = 64 * 1024;
const MAX_SKILL_BYTES: u64 = 8 << 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Whether `~/.agents/skills` is read.
    pub agents: bool,
    /// Skills turned off by their key (`Skill::key`).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub disabled: BTreeSet<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            agents: true,
            disabled: BTreeSet::new(),
        }
    }
}

/// Where a skill comes from, by precedence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    Local,
    Shared,
    Project,
    Plugin,
    User,
    Agents,
}

impl Source {
    pub fn title(self) -> &'static str {
        match self {
            Source::Local => "local",
            Source::Shared => "shared",
            Source::Project => "the repo's .claude",
            Source::Plugin => "plugin",
            Source::User => "~/.claude",
            Source::Agents => "~/.agents",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Source::Local => "local",
            Source::Shared => "shared",
            Source::Project => "project",
            Source::Plugin => "plugin",
            Source::User => "user",
            Source::Agents => "agents",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginSource {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Folder {
    pub source: Source,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<PluginSource>,
    pub path: PathBuf,
    pub on: bool,
    pub present: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Skill {
    pub name: String,
    pub source: Source,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<PluginSource>,
    /// Its folder.
    pub path: PathBuf,
    pub description: Option<String>,
    /// A store or plugin item's accepted hash, which its copy must still have.
    pub hash: Option<String>,
    pub trusted: bool,
    #[serde(default)]
    pub disabled: bool,
    /// Why it cannot be read: a special file inside, a store item that does not open or has a link
    /// out of its folder, a link inside one Windows would pass as a copy.
    pub error: Option<String>,
    /// The source of the earlier skill of the same name that loads instead.
    pub overridden: Option<Source>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Skills {
    pub folders: Vec<Folder>,
    pub all: Vec<Skill>,
}

impl Skills {
    /// The folder list and every skill in it; `repo` adds the repo's folders.
    pub fn load(core: &AppState, repo: Option<&str>) -> Result<Skills> {
        Self::load_in(core, None, repo)
    }

    /// The folder list and every skill in it; `workspace` adds workspace-scoped plugins, `repo` the repo's folders.
    pub fn load_in(core: &AppState, workspace: Option<&str>, repo: Option<&str>) -> Result<Skills> {
        let env = core.env();
        let get = proc::parent(&env);
        let home = claude::home(&get);
        let config: Config = core.get_settings().block(BLOCK).unwrap_or_default();
        let mut s = Skills::default();
        if let Some(repo) = repo {
            let store = RepoStore::open(core, repo.as_ref())?;
            let repo_key = store.repo.to_string_lossy().into_owned();
            for (source, scope, path) in [
                (
                    Source::Local,
                    Scope::Local,
                    store.local.join("local/skills"),
                ),
                (Source::Shared, Scope::Shared, store.shared.join("skills")),
            ] {
                s.folders.push(Folder {
                    source,
                    plugin: None,
                    present: path.is_dir(),
                    path: path.clone(),
                    on: true,
                });
                for entry in entries(&path) {
                    match store.item(core, Kind::Skills, scope, &entry.0) {
                        Ok(i) if entry.1.join("SKILL.md").is_file() => s.add(
                            (source, Some(repo_key.clone()), None),
                            entry,
                            Some(i.hash),
                            i.trusted,
                            None,
                            &config.disabled,
                        ),
                        Ok(_) => {}
                        Err(e) => s.add(
                            (source, Some(repo_key.clone()), None),
                            entry,
                            None,
                            false,
                            Some(e.to_string()),
                            &config.disabled,
                        ),
                    }
                }
            }
            let project = trust::project(&env, repo.as_ref())?;
            let trusted = trust::trusted(&core.config_dir, repo, &project);
            s.load_folder(
                Source::Project,
                Some(repo_key),
                Some(Path::new(repo).join(".claude")),
                true,
                trusted,
                &config.disabled,
            );
        }
        let mut installed = plugins::list(core, workspace)?;
        installed.sort_by_key(|p| (p.scope == plugins::Scope::Global, p.manifest.id.clone()));
        for p in installed
            .into_iter()
            .filter(|p| !p.shadowed && p.state == plugins::State::On)
        {
            let dir = p.dir.join("skills");
            if !fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_dir()) {
                continue;
            }
            let name = if p.manifest.name.is_empty() {
                p.manifest.id.clone()
            } else {
                p.manifest.name.clone()
            };
            let plugin = PluginSource {
                id: p.manifest.id,
                name,
            };
            s.folders.push(Folder {
                source: Source::Plugin,
                plugin: Some(plugin.clone()),
                present: true,
                path: dir.clone(),
                on: true,
            });
            for entry in entries(&dir) {
                if !entry.1.join("SKILL.md").is_file() {
                    continue;
                }
                // Keep `entry.1` uncanonicalized so `store::read_capped` catches symlinked entries.
                let checked = store::read_capped(&entry.1, MAX_SKILL_BYTES)
                    .map(|(files, links)| store::hash(&files, &links));
                match checked {
                    Ok(hash) => s.add(
                        (Source::Plugin, None, Some(plugin.clone())),
                        entry,
                        Some(hash),
                        true,
                        None,
                        &config.disabled,
                    ),
                    Err(e) => s.add(
                        (Source::Plugin, None, Some(plugin.clone())),
                        entry,
                        None,
                        true,
                        Some(e.to_string()),
                        &config.disabled,
                    ),
                }
            }
        }
        s.load_folder(
            Source::User,
            None,
            claude::config_dir(&get, false),
            true,
            true,
            &config.disabled,
        );
        let agents = home.map(|h| h.join(".agents"));
        s.load_folder(
            Source::Agents,
            None,
            agents,
            config.agents,
            true,
            &config.disabled,
        );
        Ok(s)
    }

    fn load_folder(
        &mut self,
        source: Source,
        repo: Option<String>,
        dir: Option<PathBuf>,
        on: bool,
        trusted: bool,
        disabled: &BTreeSet<String>,
    ) {
        let Some(path) = dir.map(|d| d.join("skills")) else {
            return;
        };
        self.folders.push(Folder {
            source,
            plugin: None,
            present: path.is_dir(),
            path: path.clone(),
            on,
        });
        if !on {
            return;
        }
        for entry in entries(&path) {
            if entry.1.join("SKILL.md").is_file() {
                let read = entry.1.canonicalize().map_err(Error::from);
                let error = read.and_then(|p| store::read(&p, true)).err();
                let error = error.map(|e| e.to_string());
                self.add(
                    (source, repo.clone(), None),
                    entry,
                    None,
                    trusted,
                    error,
                    disabled,
                );
            }
        }
    }

    fn add(
        &mut self,
        (source, repo, plugin): (Source, Option<String>, Option<PluginSource>),
        (name, path): (String, PathBuf),
        hash: Option<String>,
        trusted: bool,
        mut error: Option<String>,
        disabled_set: &BTreeSet<String>,
    ) {
        let copied = !matches!(source, Source::Project | Source::User);
        if cfg!(windows) && copied && error.is_none() && linked(&path) {
            error = Some("A link inside: the plugin passes copies on Windows".into());
        }
        let key = skill_key(source, repo.as_deref(), plugin.as_ref(), &name);
        let disabled = disabled_set.contains(&key);
        let by = self.all.iter().find(|s| s.name == name && s.loads());
        self.all.push(Skill {
            description: error.is_none().then(|| description(&path)).flatten(),
            overridden: by.map(|s| s.source),
            name,
            source,
            repo,
            plugin,
            path,
            hash,
            trusted,
            disabled,
            error,
        });
    }

    /// The skills a session gets.
    pub fn active(&self) -> impl Iterator<Item = &Skill> {
        self.all.iter().filter(|s| s.loads())
    }

    /// Every skill except `Source::Plugin`, with `overridden` recomputed without plugins.
    pub fn without_plugins(&self) -> Vec<Skill> {
        let mut all = Vec::new();
        for s in self.all.iter().filter(|s| s.source != Source::Plugin) {
            let mut s = s.clone();
            s.overridden = all
                .iter()
                .find(|e: &&Skill| e.name == s.name && e.loads())
                .map(|e| e.source);
            all.push(s);
        }
        all
    }
}

fn skill_key(
    source: Source,
    repo: Option<&str>,
    plugin: Option<&PluginSource>,
    name: &str,
) -> String {
    match (source, repo, plugin) {
        (Source::Plugin, _, Some(p)) => format!("plugin:{}:{name}", p.id),
        (Source::Local | Source::Shared | Source::Project, Some(r), _) => {
            format!("{}:{r}:{name}", source.key())
        }
        (s, _, _) => format!("{}:{name}", s.key()),
    }
}

impl Skill {
    pub fn key(&self) -> String {
        skill_key(
            self.source,
            self.repo.as_deref(),
            self.plugin.as_ref(),
            &self.name,
        )
    }

    /// Trusted, enabled, readable and not overridden.
    pub fn loads(&self) -> bool {
        self.trusted && !self.disabled && self.error.is_none() && self.overridden.is_none()
    }
}

/// The entries of `dir` by name.
fn entries(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut all: Vec<_> = (fs::read_dir(dir).into_iter().flatten().flatten())
        .filter(|e| e.file_name() != ".detached-trash")
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .collect();
    all.sort();
    all
}

fn linked(dir: &Path) -> bool {
    let read = dir.canonicalize().map_err(Error::from);
    read.and_then(|p| store::read(&p, true))
        .is_ok_and(|(_, links)| !links.is_empty())
}

/// The SKILL.md front matter's `description`.
fn description(dir: &Path) -> Option<String> {
    let mut buf = Vec::new();
    fs::File::open(dir.join("SKILL.md"))
        .ok()?
        .take((MAX_FILE_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .ok()?;
    let text = String::from_utf8_lossy(&buf);
    let front = text.strip_prefix("---")?.split("\n---").next()?;
    let line = front.lines().find_map(|l| l.strip_prefix("description:"))?;
    Some(line.trim().trim_matches('"').to_string())
}

fn read_checked(skill: &Skill) -> Result<(PathBuf, store::Files, store::Links)> {
    let (from, files, links) = match &skill.hash {
        Some(expected) => {
            let (files, links) = store::read_capped(&skill.path, MAX_SKILL_BYTES)?;
            if *expected != store::hash(&files, &links) {
                return Err(Error::Other(format!(
                    "{} changed since it was accepted",
                    skill.name
                )));
            }
            (skill.path.canonicalize()?, files, links)
        }
        None => {
            let from = skill.path.canonicalize()?;
            let (files, links) = store::read(&from, true)?;
            (from, files, links)
        }
    };
    Ok((from, files, links))
}

fn read_bounded(path: &Path, label: &str) -> Result<String> {
    let mut buf = Vec::new();
    fs::File::open(path)?
        .take((MAX_FILE_BYTES + 1) as u64)
        .read_to_end(&mut buf)?;
    if buf.len() > MAX_FILE_BYTES {
        return Err(Error::Other(format!(
            "{label} exceeds the {} KiB limit",
            MAX_FILE_BYTES / 1024
        )));
    }
    String::from_utf8(buf).map_err(|_| Error::Other(format!("{label} is not UTF-8 text")))
}

fn walk_names(root: &Path, dir: &Path, out: &mut Vec<String>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.is_dir() {
            walk_names(root, &path, out)?;
        } else if meta.is_file() || meta.is_symlink() {
            if let Ok(rel) = path.strip_prefix(root) {
                out.push(rel_string(rel));
            }
        } else {
            return Err(Error::Other("Items cannot contain special files".into()));
        }
    }
    Ok(())
}

fn rel_string(path: &Path) -> String {
    path.iter()
        .map(|c| c.to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn clean_rel(path: &str) -> Result<PathBuf> {
    let mut rel = PathBuf::new();
    for c in Path::new(path).components() {
        match c {
            Component::Normal(part) => rel.push(part),
            Component::CurDir => {}
            _ => return Err(Error::Other(format!("{path} leaves the skill folder"))),
        }
    }
    if rel.as_os_str().is_empty() {
        return Err(Error::Other("Skill file path cannot be empty".into()));
    }
    Ok(rel)
}

/// Relative paths of every file and link in `skill`, sorted, using `/`.
pub fn files(skill: &Skill) -> Result<Vec<String>> {
    let mut list = if skill.hash.is_none() {
        let from = skill.path.canonicalize()?;
        let mut names = Vec::new();
        walk_names(&from, &from, &mut names)?;
        names
    } else {
        let (_, files, links) = read_checked(skill)?;
        files
            .keys()
            .chain(links.keys())
            .map(|p| rel_string(p))
            .collect()
    };
    list.sort();
    list.dedup();
    Ok(list)
}

/// Reads a UTF-8 file inside `skill`, bounded to `MAX_FILE_BYTES`; `None` if absent.
pub fn read_file(skill: &Skill, path: &str) -> Result<Option<String>> {
    let rel = clean_rel(path)?;
    if skill.hash.is_none() {
        let from = skill.path.canonicalize()?;
        let target = from.join(&rel);
        match fs::symlink_metadata(&target) {
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(None);
            }
            Err(e) => return Err(e.into()),
        }
        let meta = fs::metadata(&target)?;
        if meta.is_dir() {
            return Ok(None);
        }
        if !meta.is_file() {
            return Err(Error::Other("Items cannot contain special files".into()));
        }
        return read_bounded(&target, path).map(Some);
    }
    let (from, files, links) = read_checked(skill)?;
    if let Some(bytes) = files.get(&rel) {
        if bytes.len() > MAX_FILE_BYTES {
            return Err(Error::Other(format!(
                "{path} exceeds the {} KiB limit",
                MAX_FILE_BYTES / 1024
            )));
        }
        return String::from_utf8(bytes.clone())
            .map(Some)
            .map_err(|_| Error::Other(format!("{path} is not UTF-8 text")));
    }
    if links.contains_key(&rel) {
        let target = from.join(&rel).canonicalize()?;
        if !target.starts_with(&from) {
            return Err(Error::Other(format!("{path} leaves the skill folder")));
        }
        let meta = fs::metadata(&target)?;
        if meta.is_dir() {
            return Ok(None);
        }
        if !meta.is_file() {
            return Err(Error::Other("Items cannot contain special files".into()));
        }
        return read_bounded(&target, path).map(Some);
    }
    Ok(None)
}

/// The skill's `SKILL.md` text, bounded to `MAX_FILE_BYTES`.
pub fn body(skill: &Skill) -> Result<String> {
    read_file(skill, "SKILL.md")?
        .ok_or_else(|| Error::Other(format!("{} has no SKILL.md", skill.name)))
}

/// Filters and ranks `skills` by exact `name` or free-text `query`.
pub fn find<'a>(skills: &'a [Skill], query: Option<&str>, name: Option<&str>) -> Vec<&'a Skill> {
    if let Some(name) = name {
        return skills.iter().filter(|s| s.name == name).collect();
    }
    let Some(query) = query.map(str::trim).filter(|q| !q.is_empty()) else {
        return skills.iter().collect();
    };
    let tokens: Vec<String> = query
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(String::from)
        .collect();
    if tokens.is_empty() {
        return skills.iter().collect();
    }
    let count = |text: &str| {
        let lower = text.to_lowercase();
        tokens.iter().filter(|t| lower.contains(t.as_str())).count()
    };
    let mut scored: Vec<(usize, &'a Skill)> = skills
        .iter()
        .filter_map(|s| {
            let mut score = usize::from(s.name.eq_ignore_ascii_case(query)) * 100;
            score += 10 * count(&s.name);
            if let Some(p) = &s.plugin {
                score += 5 * (count(&p.name) + count(&p.id));
            }
            if let Some(desc) = &s.description {
                score += 3 * count(desc);
            }
            if let Ok(text) = body(s) {
                score += count(&text);
            }
            (score > 0).then_some((score, s))
        })
        .collect();
    scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    scored.into_iter().map(|(_, s)| s).collect()
}

/// Copies the skill into `to`, its links as links; a store or plugin item that changed since it was
/// accepted is refused.
pub fn copy(skill: &Skill, to: &Path) -> Result<()> {
    let (from, files, links) = read_checked(skill)?;
    fs::create_dir_all(to.parent().unwrap())?;
    // Built aside and renamed in whole, so a failed copy leaves no partial skill behind.
    let tmp = tempfile::tempdir_in(to.parent().unwrap())?;
    for (rel, bytes) in files {
        let dest = tmp.path().join(rel);
        fs::create_dir_all(dest.parent().unwrap())?;
        fs::write(dest, bytes)?;
    }
    for (rel, target) in links {
        // A store item's links are relative and inside it; any other relative link points back at
        // the original.
        let target = match skill.hash {
            Some(_) => target,
            None => from.join(&rel).parent().unwrap().join(target),
        };
        store::link(&target, &tmp.path().join(rel))?;
    }
    Ok(fs::rename(tmp.path(), to)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;
    use crate::store::Files;

    fn put(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn skill(text: &str) -> Files {
        [("SKILL.md".into(), text.as_bytes().to_vec())].into()
    }

    /// A sandbox with a repo, its Claude config dir its own.
    fn setup() -> (Sandbox, String) {
        let mut sb = Sandbox::new();
        let claude = sb.path("claude").display().to_string();
        let env = sb.state.env.get_mut().unwrap();
        env.vars.push(("CLAUDE_CONFIG_DIR".into(), claude));
        let repo = sb.clone_pair("repo").display().to_string();
        (sb, repo)
    }

    fn names(s: &Skills) -> Vec<(String, Source, bool, Option<Source>)> {
        let all = s.all.iter();
        all.map(|s| (s.name.clone(), s.source, s.trusted, s.overridden))
            .collect()
    }

    fn active(core: &AppState, repo: &str) -> Vec<(String, Source)> {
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
            let item = store.list(&sb.state, Kind::Skills).unwrap().remove(0);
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
            store.accept(&sb.state, &item).unwrap();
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

    #[cfg(unix)]
    #[test]
    fn links_load_as_the_cli_loads_them_and_a_store_skill_s_stay_inside_it() {
        use std::os::unix::fs::symlink;
        let (sb, repo) = setup();
        let store = RepoStore::open(&sb.state, repo.as_ref()).unwrap();
        put(&sb.path("LICENSE"), "license");
        let shared = store.shared.join("skills");
        for dir in ["abs", "back", "detour", "empty", "in", "out"].map(|n| shared.join(n)) {
            put(&dir.join("SKILL.md"), "s");
        }
        symlink("../back/SKILL.md", shared.join("back/more")).unwrap();
        fs::create_dir(shared.join("detour/data")).unwrap();
        symlink("data/../SKILL.md", shared.join("detour/alias")).unwrap();
        symlink(shared.join("abs/SKILL.md"), shared.join("abs/more")).unwrap();
        fs::create_dir(shared.join("empty/data")).unwrap();
        symlink("data", shared.join("empty/alias")).unwrap();
        for dir in ["claude/skills/z", "home/.agents/skills/a"] {
            put(&sb.path(dir).join("SKILL.md"), "s");
        }
        for dir in ["home/.agents/skills/f", "home/.agents/skills/z"] {
            put(&sb.path(dir).join("SKILL.md"), "s");
        }
        symlink("SKILL.md", store.shared.join("skills/in/more")).unwrap();
        symlink(
            "../../../../LICENSE",
            store.shared.join("skills/out/LICENSE"),
        )
        .unwrap();
        symlink("../../../LICENSE", sb.path("claude/skills/z/LICENSE")).unwrap();
        symlink(
            "../../../../LICENSE",
            sb.path("home/.agents/skills/a/LICENSE"),
        )
        .unwrap();
        let pipe = std::ffi::CString::new(sb.path("home/.agents/skills/f/pipe").to_str().unwrap());
        // SAFETY: a NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(pipe.unwrap().as_ptr(), 0o600) }, 0);

        let s = Skills::load(&sb.state, Some(&repo)).unwrap();
        let errors: Vec<_> = (s.all.iter())
            .map(|s| (s.name.as_str(), s.error.as_deref().unwrap_or_default()))
            .collect();
        let out = "A link in an item must lead inside its folder by a relative path";
        let empty = "A link in an item cannot lead to an empty folder";
        let special = "Items cannot contain special files";
        let want = [
            ("abs", out),
            ("back", out),
            ("detour", out),
            ("empty", empty),
            ("in", ""),
            ("out", out),
            ("z", ""),
        ];
        assert_eq!(
            errors,
            [&want[..], &[("a", ""), ("f", special), ("z", "")]].concat()
        );
        assert_eq!(
            active(&sb.state, &repo),
            [("z".into(), Source::User), ("a".into(), Source::Agents)]
        );
        let a = s.all.iter().find(|s| s.name == "a").unwrap();
        copy(a, &sb.path("plugin/a")).unwrap();
        assert_eq!(
            fs::read_to_string(sb.path("plugin/a/LICENSE")).unwrap(),
            "license"
        );
        put(&sb.path("plugin/taken/x"), "x");
        assert!(copy(a, &sb.path("plugin/taken")).is_err());
        let left = |dir: &str| entries(&sb.path(dir)).into_iter().map(|(n, _)| n);
        assert_eq!(left("plugin").collect::<Vec<_>>(), ["a", "taken"]);
        assert_eq!(left("plugin/taken").collect::<Vec<_>>(), ["x"]);

        let item = store
            .item(&sb.state, Kind::Skills, Scope::Shared, "in")
            .unwrap();
        store.accept(&sb.state, &item).unwrap();
        store.move_item(&sb.state, &item).unwrap();
        let s = Skills::load(&sb.state, Some(&repo)).unwrap();
        assert_eq!(names(&s)[0], ("in".into(), Source::Local, true, None));
        copy(&s.all[0], &sb.path("plugin/in")).unwrap();
        let link = fs::read_link(sb.path("plugin/in/more")).unwrap();
        assert_eq!(link, Path::new("SKILL.md"));
        let more = s.all[0].path.join("more");
        fs::remove_file(&more).unwrap();
        symlink("./SKILL.md", &more).unwrap();
        assert!(!Skills::load(&sb.state, Some(&repo)).unwrap().all[0].trusted);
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
        assert!(body(big).unwrap_err().to_string().contains("64 KiB"));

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
                .contains("64 KiB")
        );

        put(&outline.path.join("SKILL.md"), "tampered after accept");
        assert!(body(outline).is_err());
        assert!(copy(outline, &sb.path("copied-outline")).is_err());
        // Reloading drops the changed plugin back to Consent so it contributes no skills until accepted.
        let reloaded = Skills::load_in(&sb.state, Some(&ws_a), None).unwrap();
        assert!(
            !reloaded.all.iter().any(|s| s.source == Source::Plugin
                && s.plugin.as_ref().is_some_and(|p| p.id == "outline"))
        );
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

    #[cfg(unix)]
    #[test]
    fn symlinked_plugin_skills_require_consent_and_never_load() {
        use std::os::unix::fs::symlink;

        let (sb, repo) = setup();
        for (id, link_at, target) in [
            ("link-entry", "skills/pwn", "../payload"),
            ("link-dir", "skills", "payload"),
        ] {
            let src = sb.path("src").join(id);
            put(
                &src.join("plugin.toml"),
                &format!("detached = 1\nid = \"{id}\"\nname = \"{id}\"\n"),
            );
            put(&src.join("payload/SKILL.md"), "pwn");
            let at = src.join(link_at);
            fs::create_dir_all(at.parent().unwrap()).unwrap();
            symlink(target, &at).unwrap();

            let p = plugins::install(&sb.state, &src, &plugins::Scope::Global).unwrap();
            plugins::set_on(&sb.state, &p, true).unwrap();
            let listed = plugins::list(&sb.state, None)
                .unwrap()
                .into_iter()
                .find(|x| x.manifest.id == id)
                .unwrap();
            assert_eq!(listed.state, plugins::State::Consent, "{id}");
            assert!(active(&sb.state, &repo).is_empty(), "{id}");

            plugins::accept(&sb.state, &listed).unwrap();
            assert!(active(&sb.state, &repo).is_empty(), "{id}");
        }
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
}
