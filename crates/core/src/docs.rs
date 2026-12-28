//! A repo's docs: `docs/INDEX.md` and its module docs, the plans, the decisions and the contracts.
//! Read only; agents write docs, the host never does.

use std::fs;
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};

use crate::env::Env;
use crate::git::status::commits;
use crate::types::CommitSummary;

pub const INDEX: &str = "docs/INDEX.md";
const CONTRACTS: [&str; 3] = ["docs/KEYMAP.md", "docs/BACKLOG.md", "docs/TECHDEBT.md"];
/// A doc this short is answered whole.
const WHOLE: usize = 100;
const HITS: usize = 2;
const STOP: &[&str] = &[
    "the", "and", "for", "how", "what", "when", "does", "with", "from", "about", "this", "that",
    "work", "read", "are", "its", "into", "why", "where", "which",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Listed in the index.
    Module,
    Plan,
    Decision,
    Contract,
    Unindexed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Doc {
    /// Relative to the repo, with `/`.
    pub path: String,
    pub kind: Kind,
    pub title: String,
    /// The index line's "read when".
    pub when: Option<String>,
    /// The source paths its `covers:` front matter names, else its index line.
    pub covers: Vec<String>,
    pub lines: usize,
    /// Its text after the front matter.
    pub body: String,
    pub sections: Vec<Section>,
    intro: Option<Section>,
    /// The covered files' commits newer than the doc's own, newest first: it may be stale.
    pub newer: Vec<CommitSummary>,
    /// Why it could not be read.
    pub error: Option<String>,
}

/// A named part of a doc and its text.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub heading: String,
    /// Its starting line, from 1.
    pub line: usize,
    pub text: String,
    /// The `path:line` places its text cites.
    pub cites: Vec<(String, u32)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Docs {
    /// Whether the repo has `docs/INDEX.md`.
    pub index: bool,
    /// Lines of `docs/INDEX.md` not in the `- path — covers — read when …` form.
    pub unread_index_lines: usize,
    /// The index's docs in its order, the plans, the decisions newest first, the contracts,
    /// and other docs under `docs/`.
    pub all: Vec<Doc>,
}

/// A matching doc and its best section. An absent section returns the whole doc.
pub struct Hit<'a> {
    pub doc: &'a Doc,
    pub section: Option<&'a Section>,
}

/// A doc whose covered files a turn changed and the section that may need an update.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Need {
    pub doc: String,
    pub section: String,
    pub files: Vec<String>,
}

impl Docs {
    /// The docs with what makes them stale, from the repo's history.
    pub fn load(env: &Env, repo: &Path) -> Docs {
        let mut docs = Docs::read(repo);
        for d in (docs.all.iter_mut()).filter(|d| d.error.is_none() && !d.covers.is_empty()) {
            d.newer = newer(env, repo, d).unwrap_or_default();
        }
        docs
    }

    /// The docs as their files say, without staleness.
    pub fn read(repo: &Path) -> Docs {
        let file = |p: &str| {
            let f = repo.join(inside(repo, p)?);
            fs::read_to_string(f).map_err(|e| format!("{p} cannot be read: {e}"))
        };
        let mut all = vec![];
        let index = file(INDEX).ok();
        let mut unread_index_lines = 0;
        if let Some(text) = &index {
            let mut plain = 0;
            for line in text.lines() {
                if let Some((path, covers, when)) = entry(line) {
                    let path = inside(repo, &path).unwrap_or(path);
                    let mut d = doc(path.clone(), Kind::Module, file(&path));
                    if d.covers.is_empty() {
                        d.covers = covers;
                    }
                    d.when = Some(when);
                    all.push(d);
                } else if is_index_item(line) {
                    unread_index_lines += 1;
                } else if !line.trim().is_empty() && !line.trim().starts_with(['#', '|']) {
                    plain += 1;
                }
            }
            if all.is_empty() && unread_index_lines == 0 {
                unread_index_lines = plain;
            }
        }
        let names = |dir: &Path| {
            let mut n: Vec<String> = (fs::read_dir(dir).into_iter().flatten().flatten())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.ends_with(".md"))
                .collect();
            n.sort();
            n
        };
        for n in names(&repo.join("docs/plans")) {
            let p = format!("docs/plans/{n}");
            all.push(doc(p.clone(), Kind::Plan, file(&p)));
        }
        for n in names(&repo.join("docs/decisions")).into_iter().rev() {
            let p = format!("docs/decisions/{n}");
            all.push(doc(p.clone(), Kind::Decision, file(&p)));
        }
        for p in CONTRACTS.into_iter().filter(|p| repo.join(p).is_file()) {
            all.push(doc(p.into(), Kind::Contract, file(p)));
        }
        let mut extra = vec![];
        walk_md(&repo.join("docs"), "docs", &mut extra);
        extra.sort();
        extra.retain(|p| p != INDEX && !all.iter().any(|d| d.path == *p));
        for p in extra {
            if inside(repo, &p).is_ok() {
                all.push(doc(p.clone(), Kind::Unindexed, file(&p)));
            }
        }
        for d in all.iter_mut().filter(|d| d.error.is_none()) {
            match d.covers.iter().map(|c| inside(repo, c)).collect() {
                Ok(covers) => d.covers = covers,
                Err(e) => d.error = Some(e),
            }
        }
        Docs {
            index: index.is_some(),
            unread_index_lines,
            all,
        }
    }

    /// At most two docs, matching module index entries or the text of plans and decisions.
    pub fn find(&self, query: &str) -> Vec<Hit<'_>> {
        let q = words(query);
        if q.is_empty() {
            return vec![];
        }
        let has = |text: &str| words(text).iter().filter(|w| q.contains(w)).count();
        let mut scored: Vec<_> = self
            .all
            .iter()
            .filter(|d| d.error.is_none())
            .map(|d| {
                let score = match d.kind {
                    Kind::Module => {
                        let when = has(d.when.as_deref().unwrap_or_default());
                        2 * when + has(&d.path) + has(&d.covers.join(" "))
                    }
                    Kind::Plan | Kind::Decision => has(&d.body),
                    Kind::Contract | Kind::Unindexed => 0,
                };
                (score, d)
            })
            .filter(|(score, _)| *score > 0)
            .collect();
        scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        let hits = scored.into_iter().take(HITS).map(|(_, doc)| {
            let mut best = None;
            if doc.lines >= WHOLE {
                for s in doc.sections.iter().chain(doc.intro.iter()) {
                    let score = 2 * has(&s.heading) + has(&s.text);
                    if best.is_none_or(|(b, _)| score > b) {
                        best = Some((score, s));
                    }
                }
            }
            Hit {
                doc,
                section: best.map(|(_, s)| s),
            }
        });
        hits.collect()
    }

    /// The index's docs that cover a file of `changed`, unless the turn changed the doc too.
    pub fn may_need(&self, changed: &[String]) -> Vec<Need> {
        let module = |d: &&Doc| d.kind == Kind::Module && d.error.is_none();
        let needs = self.all.iter().filter(module).filter_map(|d| {
            if changed.contains(&d.path) {
                return None;
            }
            let files: Vec<String> = (changed.iter())
                .filter(|f| d.covers.iter().any(|c| covered(f, c)))
                .cloned()
                .collect();
            let section = match files.iter().all(|f| test(f)) {
                true => "Tests",
                false => "Flow",
            };
            (!files.is_empty()).then(|| Need {
                doc: d.path.clone(),
                section: section.into(),
                files,
            })
        });
        needs.collect()
    }
}

/// An index line, `- <path> — <covers> — read when <trigger>.`, as path, covers and trigger.
fn entry(line: &str) -> Option<(String, Vec<String>, String)> {
    let mut parts = line.strip_prefix("- ")?.splitn(3, " — ");
    let (path, covers, when) = (parts.next()?, parts.next()?, parts.next()?);
    let when = when
        .trim()
        .strip_prefix("read when ")?
        .trim_end_matches('.');
    let covers = covers.split(',').map(|c| c.trim().trim_matches('`').into());
    Some((
        path.trim().trim_matches('`').into(),
        covers.filter(|c: &String| !c.is_empty()).collect(),
        when.into(),
    ))
}

fn is_index_item(line: &str) -> bool {
    let s = line.trim();
    if s.starts_with("- ") || s.starts_with("* ") || s.starts_with("+ ") {
        return true;
    }
    if s.starts_with('|') && !s.trim_matches(['|', '-', ':', ' ']).is_empty() {
        return true;
    }
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0 && s.as_bytes().get(digits..digits + 2) == Some(b". ")
}

fn walk_md(dir: &Path, prefix: &str, out: &mut Vec<String>) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(ft) = e.file_type() else {
            continue;
        };
        if name.starts_with('.') || ft.is_symlink() {
            continue;
        }
        let rel = format!("{prefix}/{name}");
        if ft.is_dir() {
            walk_md(&e.path(), &rel, out);
        } else if ft.is_file() && name.ends_with(".md") {
            out.push(rel);
        }
    }
}

fn doc(path: String, kind: Kind, text: Result<String, String>) -> Doc {
    let mut d = Doc {
        path,
        kind,
        title: String::new(),
        when: None,
        covers: vec![],
        lines: 0,
        body: String::new(),
        sections: vec![],
        intro: None,
        newer: vec![],
        error: None,
    };
    let text = match text {
        Ok(t) => t,
        Err(e) => {
            d.error = Some(e);
            return d;
        }
    };
    let lines: Vec<&str> = text.lines().collect();
    d.lines = lines.len();
    let mut start = 0;
    if lines.first() == Some(&"---")
        && let Some(end) = lines[1..].iter().position(|l| *l == "---")
    {
        d.covers = covers(&lines[1..=end]);
        start = end + 2;
    }
    let body = &lines[start.min(lines.len())..];
    d.body = body.join("\n");
    d.title = body
        .iter()
        .find_map(|l| l.strip_prefix("# "))
        .unwrap_or(&d.path)
        .trim()
        .into();
    let mut fenced = false;
    for (i, l) in body.iter().enumerate() {
        fenced ^= l.starts_with("```");
        match l.strip_prefix("## ") {
            Some(h) if !fenced => d.sections.push(Section {
                heading: h.trim().into(),
                line: start + i + 1,
                text: String::new(),
                cites: vec![],
            }),
            _ => {
                if let Some(s) = d.sections.last_mut() {
                    s.text.push_str(l);
                    s.text.push('\n');
                }
            }
        }
    }
    for s in &mut d.sections {
        s.text = s.text.trim().into();
        s.cites = cites(&s.text);
    }
    if matches!(kind, Kind::Plan | Kind::Decision)
        && d.lines >= WHOLE
        && let Some(first) = d.sections.first()
    {
        let text = lines[start..first.line - 1].join("\n");
        if !text.trim().is_empty() {
            d.intro = Some(Section {
                heading: d.title.clone(),
                line: start + 1,
                cites: cites(&text),
                text,
            });
        }
    }
    d
}

/// `covers:` in front matter, inline (`covers: a, b`) or as a `- path` list.
fn covers(front: &[&str]) -> Vec<String> {
    let Some(at) = front.iter().position(|l| l.starts_with("covers:")) else {
        return vec![];
    };
    let inline = front[at]["covers:".len()..].trim().trim_matches(['[', ']']);
    let items: Vec<&str> = match inline.is_empty() {
        true => (front[at + 1..].iter())
            .map_while(|l| l.trim().strip_prefix("- "))
            .collect(),
        false => inline.split(',').collect(),
    };
    let clean = |c: &str| {
        c.trim()
            .trim_matches(['`', '"', '\''])
            .trim_end_matches('/')
            .to_string()
    };
    items
        .into_iter()
        .map(clean)
        .filter(|c| !c.is_empty())
        .collect()
}

/// The `path:line` places in `text`.
fn cites(text: &str) -> Vec<(String, u32)> {
    let tokens = text.split(|c: char| c.is_whitespace() || "`()[],;".contains(c));
    let cite = |t: &str| {
        let (path, line) = t.rsplit_once(':')?;
        let digits: String = line.chars().take_while(char::is_ascii_digit).collect();
        let ok = path.contains(['/', '.']) && !path.contains("://") && !path.starts_with('-');
        Some((path.to_string(), digits.parse().ok().filter(|_| ok)?))
    };
    let mut all: Vec<_> = tokens.filter_map(cite).collect();
    all.dedup();
    all
}

/// The commits to its covered files after the doc's own last commit; none before it has one.
fn newer(env: &Env, repo: &Path, d: &Doc) -> crate::error::Result<Vec<CommitSummary>> {
    // Literal pathspecs: a doc's paths are file names, never git patterns or magic.
    let literal = |p: &str| format!(":(literal){p}");
    let Some(own) = commits(env, repo, &["-1", "--", &literal(&d.path)])?.pop() else {
        return Ok(vec![]);
    };
    let mut args = vec![format!("{}..HEAD", own.sha), "--".into()];
    args.extend(d.covers.iter().map(|c| literal(c)));
    commits(
        env,
        repo,
        &args.iter().map(String::as_str).collect::<Vec<_>>(),
    )
}

/// `path` relative to `repo`, normalized, when it stays there as a plain path: no `..`, no link,
/// no `.env*` part in any case (the agents' deny).
fn inside(repo: &Path, path: &str) -> Result<String, String> {
    let out = || format!("{path} is outside the repo, a link or denied, so it is skipped");
    let mut parts = vec![];
    for c in Path::new(path).components() {
        match c {
            Component::CurDir => continue,
            // Case-blind: `.ENV` opens `.env` on macOS and Windows.
            Component::Normal(n) if !n.to_string_lossy().to_lowercase().starts_with(".env") => {
                parts.push(n.to_string_lossy().into_owned());
            }
            _ => return Err(out()),
        }
        let link = fs::symlink_metadata(repo.join(parts.join("/")));
        if link.is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(out());
        }
    }
    match parts.is_empty() {
        true => Err(out()),
        false => Ok(parts.join("/")),
    }
}

fn covered(file: &str, cover: &str) -> bool {
    file == cover || file.strip_prefix(cover).is_some_and(|r| r.starts_with('/'))
}

fn test(file: &str) -> bool {
    file.contains("/tests/") || file.starts_with("tests/") || file.ends_with("tests.rs")
}

/// Lowercased words of three letters or more, cut to five so `watcher` meets `watch`.
fn words(s: &str) -> Vec<String> {
    let cut = |w: &str| w.to_lowercase().chars().take(5).collect::<String>();
    let all = s
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 3);
    let mut w: Vec<String> = all
        .map(cut)
        .filter(|w| !STOP.contains(&w.as_str()))
        .collect();
    w.sort();
    w.dedup();
    w
}

#[cfg(test)]
mod tests;
