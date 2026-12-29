//! Which repos may load their own agent settings: what those would run, and the user's yes to it.
//!
//! A session shows no trust dialog, so a repo's hooks would run unasked.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};

use notify::event::ModifyKind;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};
use serde_json::Value;

use serde::{Deserialize, Serialize};

use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::runner::{Kind, out};
use crate::state::AppState;

mod links;

pub(crate) const FILE: &str = "agent-trust.json";
const SETTINGS: &[&str] = &[".claude/settings.json", ".claude/settings.local.json"];
const MARKDOWN: &[&str] = &[".claude/skills", ".claude/agents", ".claude/commands"];
/// Optional provider layers listed whole; `.agents/skills/**/*.md` still goes through `front`.
const OPAQUE: &[&str] = &[".codex", ".agent", ".agents", "_agents", "_agent"];
/// Settings that run nothing and grant nothing.
const QUIET: &[&str] = &[
    "$schema",
    "model",
    "outputStyle",
    "includeCoAuthoredBy",
    "attribution",
    "language",
    "cleanupPeriodDays",
];
/// Front matter keys that run or grant something.
const FRONT: &[&str] = &["hooks", "allowed-tools", "mcpServers", "permissionMode"];

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Project {
    /// What the repo's settings would run or allow, one line each.
    pub items: Vec<String>,
    /// Everything the files may run or grant, whole where `items` summarise (env values, deny
    /// rules, matchers, long values, opaque files): equal keys mean the same settings, whatever the
    /// bytes. Empty in a record from before it existed.
    #[serde(default)]
    pub key: String,
    /// The files read, with their git object ids; any change asks again.
    pub fingerprint: String,
    /// Why optional provider layers were not scanned: a link or their size. Only a provider whose
    /// trust globs read a refused layer is refused for it.
    pub refused: Vec<String>,
}

fn has_dir(path: &str, dir: &str) -> bool {
    path == dir
        || path
            .strip_prefix(dir)
            .is_some_and(|r| r.starts_with('/') || r.starts_with(' '))
}

fn is_agent_skill_md(file: &str) -> bool {
    file.starts_with(".agents/skills/") && is_markdown(file)
}

fn is_markdown(file: &str) -> bool {
    file.to_ascii_lowercase().ends_with(".md")
}

impl Project {
    /// Why a provider whose trust globs are `globs` may not load this tree.
    pub fn refuses(&self, globs: &[&str]) -> Option<&str> {
        self.refused.iter().map(String::as_str).find(|why| {
            globs
                .iter()
                .any(|g| OPAQUE.iter().any(|d| has_dir(g, d) && has_dir(why, d)))
        })
    }
}

fn refuse_link(p: impl std::fmt::Display) -> String {
    format!("{p} is a link: the scan refuses it")
}

/// Reads what loading `repo`'s own settings would bring in.
pub fn project(env: &Env, repo: &Path) -> Result<Project> {
    let (mut files, refused) = links::scan_disk(repo)?;
    files.sort();
    let read = || -> Vec<String> {
        let text = |f: &String| fs::read_to_string(repo.join(f)).unwrap_or_default();
        files.iter().map(text).collect()
    };
    let args: Vec<&str> = ["hash-object", "--"]
        .into_iter()
        .chain(files.iter().map(String::as_str))
        .collect();
    // A file written meanwhile would pair the text scanned with the id of its new bytes.
    let (texts, ids) = loop {
        let texts = read();
        let ids = match files.is_empty() {
            true => String::new(),
            false => out(env, repo, &args, Kind::Read)?,
        };
        if read() == texts {
            break (texts, ids);
        }
    };
    let (mut items, mut key) = (vec![], String::new());
    for ((f, text), id) in files.iter().zip(&texts).zip(ids.lines()) {
        scan(f, text, &mut items);
        add_key(&mut key, f, text, id);
    }
    let fingerprint = (files.iter().zip(ids.lines()))
        .map(|(f, id)| format!("{id} {f}\n"))
        .collect();
    Ok(Project {
        items,
        key,
        fingerprint,
        refused,
    })
}

fn over(dir: &str) -> String {
    format!("{dir} is over 1 MB: the scan refuses it")
}

/// What `repo`'s trust files at `sha` would bring in, read as raw blobs: in-repo links are
/// followed and links leaving the repo or over 1 MiB refuse the scan.
pub fn at(env: &Env, repo: &Path, sha: &str) -> Result<Project> {
    use crate::council::tree;
    let roots = [
        ".claude",
        ".mcp.json",
        ".codex",
        ".agent",
        ".agents",
        "_agents",
        "_agent",
    ];
    let opaque = |p: &str| OPAQUE.iter().any(|d| has_dir(p, d));
    let all = tree::entries(env, repo, sha, &roots)?;
    let (mut files, refused) = if all.iter().any(|e| e.mode == "120000") {
        links::scan_tree(env, repo, sha)?
    } else {
        let wanted = |p: &str| {
            SETTINGS.contains(&p)
                || p == ".mcp.json"
                || opaque(p)
                || (MARKDOWN.iter().any(|d| has_dir(p, d)) && is_markdown(p))
        };
        let mut files: Vec<links::TreeFile> = all
            .into_iter()
            .filter(|e| wanted(&e.path))
            .map(|e| links::TreeFile {
                path: e.path,
                oid: e.oid,
                size: e.size,
            })
            .collect();
        let mut refused = vec![];
        for d in OPAQUE {
            let total: u64 = files
                .iter()
                .filter(|e| has_dir(&e.path, d))
                .map(|e| e.size)
                .sum();
            if total > 1 << 20 {
                refused.push(over(d));
            }
        }
        if !refused.is_empty() {
            files.retain(|e| {
                !refused.iter().any(|why| {
                    OPAQUE
                        .iter()
                        .any(|d| has_dir(why, d) && has_dir(&e.path, d))
                })
            });
        }
        (files, refused)
    };
    files.sort_by(|a, b| a.path.cmp(&b.path));
    if files.iter().map(|e| e.size).sum::<u64>() > 1 << 20 {
        return Err(Error::Other(
            "The trust files are over 1 MB: the scan refuses them".into(),
        ));
    }
    let oids: Vec<&str> = files.iter().map(|e| e.oid.as_str()).collect();
    let bodies = tree::blobs(env, repo, &oids)?;
    let (mut items, mut key, mut fingerprint) = (vec![], String::new(), String::new());
    for (e, body) in files.iter().zip(bodies) {
        let text = String::from_utf8_lossy(&body);
        scan(&e.path, &text, &mut items);
        add_key(&mut key, &e.path, &text, &e.oid);
        fingerprint.push_str(&format!("{} {}\n", e.oid, e.path));
    }
    Ok(Project {
        items,
        key,
        fingerprint,
        refused,
    })
}

/// `p` with `repo`'s file `rel` as it is on disk, when it exists, in the order `project` reads.
pub fn with_file(env: &Env, mut p: Project, repo: &Path, rel: &str) -> Result<Project> {
    let tracked = p
        .fingerprint
        .lines()
        .any(|l| l.split_once(' ').is_some_and(|x| x.1 == rel));
    // A tracked one is among the head's files already.
    let text = (!tracked).then(|| fs::read_to_string(repo.join(rel)).ok());
    let Some(text) = text.flatten() else {
        return Ok(p);
    };
    settings(rel, &text, &mut p.items);
    let id = out(env, repo, &["hash-object", "--", rel], Kind::Read)?;
    add_key(&mut p.key, rel, &text, id.trim());
    let mut lines: Vec<String> = p.fingerprint.lines().map(|l| format!("{l}\n")).collect();
    lines.push(format!("{} {rel}\n", id.trim()));
    lines.sort_by(|a, b| {
        a.split_once(' ')
            .map(|x| x.1)
            .cmp(&b.split_once(' ').map(|x| x.1))
    });
    p.fingerprint = lines.concat();
    Ok(p)
}

/// True when there is nothing to trust, or the user trusted exactly this.
pub fn trusted(config_dir: &Path, repo: &str, p: &Project) -> bool {
    p.items.is_empty() || load(config_dir).get(repo) == Some(&p.fingerprint)
}

/// `trusted`, or its main repository is trusted with the same settings.
pub fn trusted_worktree(core: &AppState, repo: &str, main: Option<&str>, p: &Project) -> bool {
    trusted(&core.config_dir, repo, p)
        || same_in(core, main, p).is_some_and(|(main, p)| trusted(&core.config_dir, main, &p))
}

/// The main repository and its settings, when they are the same as `p`.
pub fn same_in<'a>(
    core: &AppState,
    main: Option<&'a str>,
    p: &Project,
) -> Option<(&'a str, Project)> {
    let main = main?;
    let own = project(&core.env(), Path::new(main)).ok()?;
    (own.key == p.key).then_some((main, own))
}

/// Persists the accepted fingerprint under a cross-process file lock.
pub fn trust(config_dir: &Path, repo: &str, p: &Project) -> Result<()> {
    let _lock = crate::store::file_lock(&config_dir.join(format!(".{FILE}.lock")))?;
    let mut all = load(config_dir);
    all.insert(repo.into(), p.fingerprint.clone());
    crate::store::atomic(&config_dir.join(FILE), &serde_json::to_vec_pretty(&all)?)
}

fn load(config_dir: &Path) -> BTreeMap<String, String> {
    fs::read(config_dir.join(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// One file's share of `Project::key`: its path and what the file may run or grant, in full.
fn add_key(key: &mut String, file: &str, text: &str, oid: &str) {
    let what = match file {
        f if is_agent_skill_md(f) => front_matter(text),
        f if OPAQUE.iter().any(|d| has_dir(f, d)) => oid.into(),
        f if f.ends_with(".json") => match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(mut s)) if f != ".mcp.json" => {
                s.retain(|k, _| !QUIET.contains(&k.as_str()));
                canonical(&Value::Object(s))
            }
            Ok(v) => canonical(&v),
            Err(_) => text.into(),
        },
        _ => front_matter(text),
    };
    key.push_str(&format!("{file}\0{what}\n"));
}

/// JSON with its keys sorted at every level: `preserve_order` is on, so `to_string` keeps the file's.
fn canonical(v: &Value) -> String {
    match v {
        Value::Object(m) => {
            let mut all: Vec<_> = m.iter().collect();
            all.sort_by_key(|(k, _)| *k);
            let all: Vec<_> = all
                .into_iter()
                .map(|(k, v)| format!("{k:?}:{}", canonical(v)))
                .collect();
            format!("{{{}}}", all.join(","))
        }
        Value::Array(a) => format!(
            "[{}]",
            a.iter().map(canonical).collect::<Vec<_>>().join(",")
        ),
        v => v.to_string(),
    }
}

/// The whole front matter: a hook nested under `hooks:` is on lines `front` skips.
fn front_matter(text: &str) -> String {
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    match lines.next().map(str::trim) {
        Some("---") => lines
            .take_while(|l| l.trim() != "---")
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn scan(file: &str, text: &str, items: &mut Vec<String>) {
    match file {
        ".mcp.json" => mcp(text, items),
        f if is_agent_skill_md(f) => front(f, text, items),
        f if OPAQUE.iter().any(|d| has_dir(f, d)) => {
            if !text.trim().is_empty() {
                items.push(format!("{f}: unparsed"));
            }
        }
        f if f.ends_with(".json") => settings(f, text, items),
        f => front(f, text, items),
    }
}

fn settings(file: &str, text: &str, items: &mut Vec<String>) {
    let Ok(Value::Object(s)) = serde_json::from_str::<Value>(text) else {
        items.push(format!("{file}: does not parse, so it can't be listed"));
        return;
    };
    for (key, v) in &s {
        match key.as_str() {
            k if QUIET.contains(&k) => {}
            "hooks" => hooks(v, items),
            "env" => items.push(format!("Environment: {}", keys(v))),
            "permissions" => {
                for (k, v) in v.as_object().into_iter().flatten() {
                    match k.as_str() {
                        "deny" | "ask" => {}
                        "allow" => items.push(format!("Allowed without asking: {}", list(v))),
                        _ => items.push(format!("Permissions {k}: {}", short(v))),
                    }
                }
            }
            _ => items.push(format!("{key}: {}", short(v))),
        }
    }
}

fn hooks(v: &Value, items: &mut Vec<String>) {
    for (event, matchers) in v.as_object().into_iter().flatten() {
        for m in matchers.as_array().into_iter().flatten() {
            for h in m["hooks"].as_array().into_iter().flatten() {
                let what = h["command"]
                    .as_str()
                    .or(h["url"].as_str())
                    .or(h["prompt"].as_str());
                items.push(format!("Hook {event}: {}", what.unwrap_or("?")));
            }
        }
    }
}

fn mcp(text: &str, items: &mut Vec<String>) {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        items.push(".mcp.json: does not parse, so it can't be listed".into());
        return;
    };
    for (name, s) in v["mcpServers"].as_object().into_iter().flatten() {
        let args = s["args"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str);
        let run: Vec<_> = s["command"].as_str().into_iter().chain(args).collect();
        let what = s["url"].as_str().map(String::from).unwrap_or(run.join(" "));
        items.push(format!("MCP server {name}: {what}"));
    }
}

/// Keys in a skill's, agent's or command's front matter that run or grant something.
fn front(file: &str, text: &str, items: &mut Vec<String>) {
    let front = front_matter(text);
    let lines = (front.lines()).filter(|l| !l.trim().is_empty() && !l.trim().starts_with('#'));
    let indent = |line: &str| line.len() - line.trim_start().len();
    let top = lines.clone().next().map_or(0, indent);
    let mut odd = false;
    for line in lines.filter(|l| indent(l) <= top) {
        let line = line.trim();
        let Some((key, value)) = line.split_once(':') else {
            odd |= !line.starts_with(char::is_alphanumeric) && !line.starts_with(['-', '}', ']']);
            continue;
        };
        let key = key.trim();
        let quoted = ['"', '\'']
            .iter()
            .find_map(|q| key.strip_prefix(*q)?.strip_suffix(*q));
        let (key, value) = (quoted.unwrap_or(key), value.trim());
        if FRONT.contains(&key) {
            items.push(match value.is_empty() {
                true => format!("{file}: {key}"),
                false => format!("{file}: {key}: {value}"),
            });
        }
        let plain = |c: char| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.');
        odd |= !line.starts_with("- ") && (key.is_empty() || !key.chars().all(plain));
    }
    if odd {
        items.push(format!("{file}: does not parse, so it can't be listed"));
    }
}

/// Watches a tree's trust files while it lives.
pub struct Watch(#[allow(dead_code)] Arc<Mutex<RecommendedWatcher>>);

/// Calls `changed` on its own thread whenever a file under `tree` that `globs` (a provider's
/// `trust`) may name changes.
pub fn watch(
    tree: &Path,
    globs: &'static [&'static str],
    changed: impl Fn() + Send + 'static,
) -> Result<Watch> {
    watch_all(&[tree], globs, changed)
}

/// Watches every tree in `trees` with one watcher and one thread.
pub fn watch_all(
    trees: &[&Path],
    globs: &'static [&'static str],
    changed: impl Fn() + Send + 'static,
) -> Result<Watch> {
    let mut roots = Vec::new();
    let mut seen = HashSet::new();
    let mut first_err = None;
    for tree in trees {
        match tree.canonicalize() {
            Ok(root) if seen.insert(root.clone()) => roots.push(root),
            Ok(_) => {}
            Err(e) if first_err.is_none() => first_err = Some(e),
            Err(_) => {}
        }
    }
    if roots.is_empty() {
        return Err(first_err.map_or_else(|| Error::Other("no trees to watch".into()), Error::from));
    }
    let mut dirs: BTreeMap<PathBuf, bool> = BTreeMap::new();
    for g in globs {
        let parts: Vec<&str> = g.split('/').collect();
        let fixed = parts.iter().take_while(|p| !p.contains('*')).count();
        let dir: PathBuf = parts[..fixed.min(parts.len() - 1)].iter().collect();
        for up in dir.ancestors().skip(1) {
            dirs.entry(up.into()).or_default();
        }
        *dirs.entry(dir).or_default() |= fixed < parts.len();
    }
    let (tx, rx) = mpsc::channel();
    let fail = |e: notify::Error| Error::Other(e.to_string());
    let watcher = Arc::new(Mutex::new(
        notify::recommended_watcher(move |e| _ = tx.send(e)).map_err(fail)?,
    ));
    let mut watched = HashSet::new();
    let add = move |w: &mut RecommendedWatcher, watched: &mut HashSet<PathBuf>, root: &Path| {
        for (dir, deep) in &dirs {
            let mode = match deep {
                true => RecursiveMode::Recursive,
                false => RecursiveMode::NonRecursive,
            };
            let path = root.join(dir);
            if !watched.contains(&path) && path.is_dir() && w.watch(&path, mode).is_ok() {
                watched.insert(path);
            }
        }
    };
    {
        let mut w = watcher.lock().unwrap();
        for root in &roots {
            add(&mut w, &mut watched, root);
        }
    }
    let weak = Arc::downgrade(&watcher);
    std::thread::spawn(move || {
        for event in rx.into_iter().flatten() {
            // Opening a file, as the scan does, is no change.
            if matches!(event.kind, EventKind::Access(_)) {
                continue;
            }
            let hit_roots: Vec<&PathBuf> = roots
                .iter()
                .filter(|root| {
                    event.paths.iter().any(|p| {
                        p.strip_prefix(root)
                            .is_ok_and(|rel| globs.iter().any(|g| names(g, rel)))
                    })
                })
                .collect();
            if hit_roots.is_empty() {
                continue;
            }
            let Some(w) = weak.upgrade() else { return };
            let mut w = w.lock().unwrap();
            // Only macOS watches a path; elsewhere the folder made anew under it is another one.
            if !cfg!(target_os = "macos")
                && matches!(
                    event.kind,
                    EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
                )
            {
                watched.retain(|path| {
                    let stays = !event.paths.iter().any(|p| path.starts_with(p));
                    if !stays {
                        _ = w.unwatch(path);
                    }
                    stays
                });
            }
            for root in hit_roots {
                add(&mut w, &mut watched, root);
            }
            drop(w);
            changed();
        }
    });
    Ok(Watch(watcher))
}

/// Whether `glob` may name `rel` or a file under it, ignoring case where the file system does.
pub fn names(glob: &str, rel: &Path) -> bool {
    let same = |c: &OsStr, p: &str| match cfg!(any(target_os = "macos", windows)) {
        true => c.eq_ignore_ascii_case(p),
        false => c == p,
    };
    let mut parts = glob.split('/');
    for c in rel.components() {
        match parts.next() {
            Some("**") => return true,
            Some(p) if p == "*" || same(c.as_os_str(), p) => {}
            _ => return false,
        }
    }
    rel.parent().is_some()
}

fn keys(v: &Value) -> String {
    let k: Vec<_> = v
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, _)| k.as_str())
        .collect();
    k.join(", ")
}

fn list(v: &Value) -> String {
    let all: Vec<_> = v
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    all.join(", ")
}

fn short(v: &Value) -> String {
    let s = v.to_string();
    match s.char_indices().nth(120) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s,
    }
}

#[cfg(test)]
mod tests;
