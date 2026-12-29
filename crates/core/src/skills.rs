//! Skills from the folder list: the repo's stores, the repo's `.claude`, enabled consented
//! plugins, the user's `~/.claude` and `~/.agents`, in that precedence.

mod of_repo;

use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::settings::repo_defaults;
use crate::state::AppState;
use crate::store;
use crate::{claude, plugins, proc};

pub(crate) use of_repo::{keys_at, same_skill};

mod index;
use index::has_links;
pub use index::{index, selected};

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
        Self::load_trusted(core, workspace, repo, false)
    }

    /// The same for a session: its worktree may be `trusted` through the main checkout.
    pub fn load_trusted(
        core: &AppState,
        workspace: Option<&str>,
        repo: Option<&str>,
        trusted: bool,
    ) -> Result<Skills> {
        let env = core.env();
        let get = proc::parent(&env);
        let home = claude::home(&get);
        let mut config = repo_defaults::skills_for(core, workspace, repo);
        let mut s = Skills::default();
        if let Some(repo) = repo {
            s.load_repo(core, repo, trusted, &mut config)?;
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
                let error = has_links(&entry.1).err().map(|e| e.to_string());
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
        if cfg!(windows) && copied && error.is_none() && has_links(&path).unwrap_or(false) {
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
            "{label} exceeds the {} KB limit",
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
                "{path} exceeds the {} KB limit",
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
mod link_tests;

#[cfg(test)]
mod tests;
