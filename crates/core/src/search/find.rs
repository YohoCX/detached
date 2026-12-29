//! Find in files: grep-searcher over the working tree and revision regexes, `git grep -F` for
//! plain text at a rev.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use grep_matcher::{LineTerminator, Matcher};
use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::{BinaryDetection, Searcher, SearcherBuilder, Sink, SinkMatch};
use ignore::overrides::{Override, OverrideBuilder};
use ignore::{Match, WalkState};

use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::arg;
use crate::git::files::{slashed, walker};
use crate::git::runner::{Kind, Opts, run};
use crate::state::Cancel;
use crate::types::{FindEvent, FindQuery};

const CAP: usize = 10_000;
/// Longer lines (minified code) are cut, so one match can't flood the UI.
const MAX_LINE: usize = 1000;
const MAX_BLOB: u64 = 8 << 20;
const MAX_BATCH: u64 = 16 << 20;

/// Finds for these texts wait after each match until the text leaves the list or the find is
/// cancelled, so a test sees one mid-way.
#[cfg(any(test, feature = "testutil"))]
pub static HOLD: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(vec![]);

#[cfg(any(test, feature = "testutil"))]
fn held(text: &str, cancel: &Cancel) {
    while HOLD.lock().unwrap().iter().any(|t| t == text) && !cancel.load(Ordering::SeqCst) {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[cfg(not(any(test, feature = "testutil")))]
fn held(_: &str, _: &Cancel) {}

struct Find<'a> {
    text: &'a str,
    query_id: u64,
    matcher: RegexMatcher,
    over: Override,
    cancel: &'a Cancel,
    emit: &'a (dyn Fn(FindEvent) + Sync),
    count: AtomicUsize,
}

impl Find<'_> {
    fn stopped(&self) -> bool {
        self.cancel.load(Ordering::SeqCst) || self.count.load(Ordering::SeqCst) > CAP
    }

    /// Emits a match line; false once the cap is passed or the query is cancelled.
    fn hit(&self, repo: &str, path: &str, line: u64, bytes: &[u8]) -> bool {
        if self.cancel.load(Ordering::SeqCst) || self.count.fetch_add(1, Ordering::SeqCst) >= CAP {
            return false;
        }
        let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
        let bytes = bytes.strip_suffix(b"\r").unwrap_or(bytes);
        let mut text = String::from_utf8_lossy(bytes).into_owned();
        if text.len() > MAX_LINE {
            let mut cut = MAX_LINE;
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            text.truncate(cut);
        }
        let mut ranges = vec![];
        let _ = self.matcher.find_iter(text.as_bytes(), |m| {
            ranges.push((m.start() as u32, m.end() as u32));
            true
        });
        (self.emit)(FindEvent::Match {
            query_id: self.query_id,
            repo: repo.into(),
            path: path.into(),
            line,
            text,
            ranges,
        });
        held(self.text, self.cancel);
        true
    }
}

struct Lines<'a> {
    find: &'a Find<'a>,
    repo: &'a str,
    path: &'a str,
}

impl Sink for Lines<'_> {
    type Error = std::io::Error;

    fn matched(&mut self, _: &Searcher, m: &SinkMatch) -> std::io::Result<bool> {
        let line = m.line_number().unwrap_or(0);
        Ok(self.find.hit(self.repo, self.path, line, m.bytes()))
    }
}

fn globs(glob: Option<&str>) -> Vec<&str> {
    let text = glob.unwrap_or_default();
    let mut out = Vec::new();
    let (mut start, mut depth) = (0, 0usize);
    for (i, b) in text.bytes().enumerate() {
        match b {
            b'{' => depth += 1,
            b'}' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                let part = text[start..i].trim();
                if !part.is_empty() {
                    out.push(part);
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    let tail = text[start..].trim();
    if !tail.is_empty() {
        out.push(tail);
    }
    out
}

fn overrides(root: &Path, masks: &[&str]) -> Result<Override> {
    let mut over = OverrideBuilder::new(root);
    for g in masks {
        over.add(g).map_err(|e| Error::Other(e.to_string()))?;
    }
    over.build().map_err(|e| Error::Other(e.to_string()))
}

fn allows(over: &Override, path: &str) -> bool {
    if over.is_empty() {
        return true;
    }
    let p = Path::new(path);
    let mut whitelisted = false;
    for dir in p.ancestors().skip(1) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        match over.matched(dir, true) {
            Match::Ignore(_) => return false,
            Match::Whitelist(_) => whitelisted = true,
            Match::None => {}
        }
    }
    match over.matched(p, false) {
        Match::Ignore(_) => false,
        Match::Whitelist(_) => true,
        Match::None => whitelisted || over.num_whitelists() == 0,
    }
}

fn searcher() -> Searcher {
    SearcherBuilder::new()
        .line_number(true)
        .line_terminator(LineTerminator::crlf())
        .binary_detection(BinaryDetection::quit(0))
        .build()
}

/// Streams matches over `emit`, then one `Done` (or `Error`).
pub fn find(
    env: &Env,
    repos: &[String],
    rev: Option<&str>,
    q: &FindQuery,
    query_id: u64,
    cancel: &Cancel,
    emit: &(dyn Fn(FindEvent) + Sync),
) {
    let r = (|| {
        let matcher = RegexMatcherBuilder::new()
            .case_insensitive(!q.case_sensitive)
            .word(q.whole_word)
            .fixed_strings(!q.regex)
            .multi_line(true)
            .crlf(true)
            .build(&q.text)
            .map_err(|e| Error::Other(e.to_string()))?;
        let masks = globs(q.glob.as_deref());
        let over = overrides(Path::new(""), &masks)?;
        let find = Find {
            text: &q.text,
            query_id,
            matcher,
            over,
            cancel,
            emit,
            count: AtomicUsize::new(0),
        };
        for repo in repos {
            if find.stopped() {
                break;
            }
            match rev {
                None => worktree(&find, repo, &masks)?,
                Some(rev) if q.regex => at_rev_regex(env, &find, repo, rev)?,
                Some(rev) => at_rev_literal(env, &find, repo, rev, q, &masks)?,
            }
        }
        Ok(find.count.load(Ordering::SeqCst) > CAP)
    })();
    emit(match r {
        Ok(truncated) => FindEvent::Done {
            query_id,
            truncated,
        },
        Err(Error::Cancelled) => FindEvent::Done {
            query_id,
            truncated: false,
        },
        Err(e) => FindEvent::Error {
            query_id,
            error: e.to_string(),
        },
    });
}

fn worktree(find: &Find, repo: &str, masks: &[&str]) -> Result<()> {
    let root = Path::new(repo);
    let mut walk = walker(root);
    if !masks.is_empty() {
        walk.overrides(overrides(root, masks)?);
    }
    walk.build_parallel().run(|| {
        let mut searcher = searcher();
        Box::new(move |entry| {
            if find.stopped() {
                return WalkState::Quit;
            }
            let Ok(e) = entry else {
                return WalkState::Continue;
            };
            let rel = e.path().strip_prefix(root).ok().and_then(Path::to_str);
            if let (Some(path), true) = (rel, e.file_type().is_some_and(|t| t.is_file())) {
                let sink = Lines {
                    find,
                    repo,
                    path: &slashed(path),
                };
                let _ = searcher.search_path(&find.matcher, e.path(), sink);
            }
            WalkState::Continue
        })
    });
    Ok(())
}

fn at_rev_regex(env: &Env, find: &Find, repo: &str, rev: &str) -> Result<()> {
    let root = Path::new(repo);
    let opts = || Opts {
        cancel: Some(find.cancel),
        ..Default::default()
    };
    let args = ["ls-tree", "-r", "-z", "-l", "--full-tree", arg(rev)?, "--"];
    let raw = run(env, root, &args, Kind::Read, opts())?.ok()?.stdout;
    let files: Vec<_> = raw
        .split(|&b| b == 0)
        .filter(|e| !e.is_empty())
        .filter_map(|e| {
            let e = String::from_utf8_lossy(e);
            let (meta, path) = e.split_once('\t')?;
            let mut m = meta.split_whitespace();
            let (mode, _, oid, size) = (m.next()?, m.next()?, m.next()?, m.next()?);
            let size: u64 = size.parse().ok()?;
            (matches!(mode, "100644" | "100755") && size <= MAX_BLOB && allows(&find.over, path))
                .then(|| (oid.to_owned(), path.to_owned(), size))
        })
        .collect();
    let mut searcher = searcher();
    let mut i = 0;
    while i < files.len() && !find.stopped() {
        let mut end = i;
        let mut bytes = 0u64;
        while end < files.len() && end - i < 256 && (end == i || bytes + files[end].2 <= MAX_BATCH)
        {
            bytes += files[end].2;
            end += 1;
        }
        let batch = &files[i..end];
        i = end;
        let input = batch
            .iter()
            .map(|(oid, _, _)| format!("{oid}\n"))
            .collect::<String>()
            .into_bytes();
        let out = run(
            env,
            root,
            &["cat-file", "--batch"],
            Kind::Read,
            Opts {
                input: Some(input),
                ..opts()
            },
        )?
        .ok()?
        .stdout;
        let mut rest = out.as_slice();
        for (_, path, _) in batch {
            let torn = || Error::Other("git cat-file answered short".into());
            let nl = rest.iter().position(|&b| b == b'\n').ok_or_else(torn)?;
            let head = String::from_utf8_lossy(&rest[..nl]);
            let size: usize = head
                .rsplit(' ')
                .next()
                .and_then(|n| n.parse().ok())
                .ok_or_else(torn)?;
            let after = rest.get(nl + 1..).ok_or_else(torn)?;
            let body = after.get(..size).ok_or_else(torn)?;
            rest = after.get(size.saturating_add(1)..).unwrap_or_default();
            if find.stopped() {
                return Ok(());
            }
            let sink = Lines { find, repo, path };
            searcher.search_slice(&find.matcher, body, sink)?;
        }
    }
    Ok(())
}

fn at_rev_literal(
    env: &Env,
    find: &Find,
    repo: &str,
    rev: &str,
    q: &FindQuery,
    masks: &[&str],
) -> Result<()> {
    let mut args = vec!["grep", "-n", "-z", "--full-name", "-I", "--no-color", "-F"];
    if !q.case_sensitive {
        args.push("-i");
    }
    if q.whole_word {
        args.push("-w");
    }
    args.extend(["-e", &q.text, arg(rev)?, "--"]);
    let braced = masks.iter().any(|g| g.contains('{'));
    let specs: Vec<String> = match braced {
        true => vec![],
        false => masks
            .iter()
            .map(|g| {
                g.strip_prefix('!')
                    .map_or((*g).into(), |x| format!(":(exclude){x}"))
            })
            .collect(),
    };
    args.extend(specs.iter().map(String::as_str));
    let prefix = format!("{rev}:");
    // `<rev>:<path>\0<line>\0<text>`
    let on_line = |l: &[u8]| {
        let mut f = l.splitn(3, |&b| b == 0);
        let (Some(name), Some(line), Some(text)) = (f.next(), f.next(), f.next()) else {
            return true;
        };
        let name = String::from_utf8_lossy(name);
        let path = name.strip_prefix(&prefix).unwrap_or(&name);
        if braced && !allows(&find.over, path) {
            return true;
        }
        let line = std::str::from_utf8(line)
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(0);
        find.hit(repo, path, line, text)
    };
    let opts = Opts {
        cancel: Some(find.cancel),
        lines: Some(&on_line),
        ..Default::default()
    };
    let o = run(env, Path::new(repo), &args, Kind::Read, opts)?;
    // 1 is no match.
    if o.code > 1 {
        o.ok()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;
    use std::sync::Mutex;

    type Hit = (String, u64, Vec<(u32, u32)>);

    struct Repo {
        sb: Sandbox,
        path: String,
    }

    fn repo(files: &[(&str, &str)]) -> Repo {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        for (name, text) in files {
            if let Some(dir) = Path::new(name).parent() {
                std::fs::create_dir_all(work.join(dir)).unwrap();
            }
            std::fs::write(work.join(name), text).unwrap();
        }
        let path = work.to_str().unwrap().to_string();
        Repo { sb, path }
    }

    fn query(text: &str) -> FindQuery {
        FindQuery {
            text: text.into(),
            case_sensitive: false,
            whole_word: false,
            regex: false,
            glob: None,
        }
    }

    /// `(path, line, ranges)` sorted, and the final event.
    fn search(
        r: &Repo,
        rev: Option<&str>,
        q: &FindQuery,
        cancel: &Cancel,
    ) -> (Vec<Hit>, FindEvent) {
        let events = Mutex::new(vec![]);
        let emit = |e| events.lock().unwrap().push(e);
        find(
            &r.sb.state.env(),
            std::slice::from_ref(&r.path),
            rev,
            q,
            7,
            cancel,
            &emit,
        );
        let mut events = events.into_inner().unwrap();
        let last = events.pop().unwrap();
        let mut hits: Vec<_> = events
            .into_iter()
            .map(|e| match e {
                FindEvent::Match {
                    path,
                    line,
                    ranges,
                    query_id: 7,
                    ..
                } => (path, line, ranges),
                e => panic!("{e:?}"),
            })
            .collect();
        hits.sort();
        (hits, last)
    }

    fn hits(r: &Repo, rev: Option<&str>, q: &FindQuery) -> Vec<Hit> {
        let (hits, last) = search(r, rev, q, &Cancel::default());
        assert_eq!(
            last,
            FindEvent::Done {
                query_id: 7,
                truncated: false
            }
        );
        hits
    }

    fn at(path: &str, line: u64, ranges: &[(u32, u32)]) -> Hit {
        (path.into(), line, ranges.to_vec())
    }

    #[test]
    fn literal_regex_case_and_whole_word() {
        let r = repo(&[
            ("a.txt", "a.b here\naxb there\n"),
            ("src/w.rs", "foo bar\nfoobar\nFOO\n"),
            ("bin", "a.b\0binary"),
        ]);
        assert_eq!(hits(&r, None, &query("a.b")), [at("a.txt", 1, &[(0, 3)])]);
        let re = FindQuery {
            regex: true,
            ..query("a.b")
        };
        assert_eq!(
            hits(&r, None, &re),
            [at("a.txt", 1, &[(0, 3)]), at("a.txt", 2, &[(0, 3)])]
        );
        let word = FindQuery {
            whole_word: true,
            ..query("foo")
        };
        assert_eq!(
            hits(&r, None, &word),
            [at("src/w.rs", 1, &[(0, 3)]), at("src/w.rs", 3, &[(0, 3)])]
        );
        let case = FindQuery {
            case_sensitive: true,
            ..query("FOO")
        };
        assert_eq!(hits(&r, None, &case), [at("src/w.rs", 3, &[(0, 3)])]);
        let bad = FindQuery {
            regex: true,
            ..query("(")
        };
        assert!(matches!(
            search(&r, None, &bad, &Cancel::default()).1,
            FindEvent::Error { .. }
        ));
    }

    #[test]
    fn glob_and_gitignore_limit_the_files() {
        let r = repo(&[
            (".gitignore", "out/\n"),
            ("out/x.rs", "needle\n"),
            ("src/a.rs", "needle needle\n"),
            ("src/b.ts", "needle\n"),
        ]);
        let all: Vec<_> = hits(&r, None, &query("needle"))
            .into_iter()
            .map(|h| h.0)
            .collect();
        assert_eq!(all, ["src/a.rs", "src/b.ts"]);
        let rs = FindQuery {
            glob: Some("*.rs".into()),
            ..query("needle")
        };
        assert_eq!(hits(&r, None, &rs), [at("src/a.rs", 1, &[(0, 6), (7, 13)])]);
        let not_rs = FindQuery {
            glob: Some("!*.rs".into()),
            ..query("needle")
        };
        assert_eq!(hits(&r, None, &not_rs)[0].0, "src/b.ts");
    }

    #[test]
    fn at_a_rev_through_git_grep() {
        let r = repo(&[]);
        let work = Path::new(&r.path);
        std::fs::create_dir(work.join("src")).unwrap();
        r.sb.commit(work, "src/x.rs", "let Needle = 1;\nneedles\n", "x");
        r.sb.commit(work, "y.md", "needle\n", "y");
        std::fs::write(work.join("src/x.rs"), "gone\n").unwrap();
        assert_eq!(
            hits(&r, Some("HEAD"), &query("needle")),
            [
                at("src/x.rs", 1, &[(4, 10)]),
                at("src/x.rs", 2, &[(0, 6)]),
                at("y.md", 1, &[(0, 6)])
            ]
        );
        let q = FindQuery {
            whole_word: true,
            case_sensitive: true,
            glob: Some("*.rs".into()),
            ..query("Needle")
        };
        assert_eq!(hits(&r, Some("HEAD"), &q), [at("src/x.rs", 1, &[(4, 10)])]);
        let q = FindQuery {
            glob: Some("!*.rs".into()),
            ..query("needle")
        };
        assert_eq!(hits(&r, Some("HEAD"), &q), [at("y.md", 1, &[(0, 6)])]);
    }

    #[test]
    fn stops_at_the_cap_and_says_so() {
        let many = "hit\n".repeat(CAP + 50);
        let r = repo(&[("many.txt", &many)]);
        r.sb.commit(Path::new(&r.path), "many.txt", &many, "many");
        for rev in [None, Some("HEAD")] {
            let (hits, last) = search(&r, rev, &query("hit"), &Cancel::default());
            assert_eq!(hits.len(), CAP);
            assert_eq!(
                last,
                FindEvent::Done {
                    query_id: 7,
                    truncated: true
                }
            );
        }
    }

    #[test]
    fn cancel_stops_early() {
        let files: Vec<(String, &str)> = (0..300)
            .map(|i| (format!("d{}/f{i}.txt", i % 10), "x\n"))
            .collect();
        let files: Vec<(&str, &str)> = files.iter().map(|(p, t)| (p.as_str(), *t)).collect();
        let r = repo(&files);
        let cancel = Cancel::default();
        let events = Mutex::new(0);
        let emit = |_| {
            *events.lock().unwrap() += 1;
            cancel.store(true, Ordering::SeqCst);
        };
        find(
            &r.sb.state.env(),
            std::slice::from_ref(&r.path),
            None,
            &query("x"),
            1,
            &cancel,
            &emit,
        );
        let n = events.into_inner().unwrap();
        assert!(n < 50, "{n} events after cancel");
    }

    #[test]
    fn regex_means_the_same_in_the_tree_and_at_a_rev() {
        let r = repo(&[("a.txt", "v12 Plan\nnothing\nPLAN v3\n")]);
        r.sb.git(Path::new(&r.path), &["add", "."]);
        r.sb.git(Path::new(&r.path), &["commit", "-qm", "a"]);
        let q = FindQuery {
            regex: true,
            case_sensitive: true,
            ..query(r"(?i)plan\b|v\d+")
        };
        let tree = hits(&r, None, &q);
        assert_eq!(tree.len(), 2);
        assert_eq!(hits(&r, Some("HEAD"), &q), tree);
    }

    #[test]
    fn regex_and_brace_globs_match_the_same_in_the_tree_and_at_a_rev() {
        let r = repo(&[
            ("src/a.rs", "// head\r\nlet x = 1;\r\n"),
            ("b.md", "let y = 2;\n"),
            ("c.txt", "let z = 3;\n"),
            ("bin.rs", "let b = 0;\0binary\n"),
        ]);
        let work = Path::new(&r.path);
        r.sb.git(work, &["add", "."]);
        r.sb.git(work, &["commit", "-qm", "seed"]);
        let trace = r.sb.path("git.trace");
        r.sb.state
            .env
            .write()
            .unwrap()
            .vars
            .push(("GIT_TRACE".into(), trace.display().to_string()));

        let checks = [
            (
                FindQuery {
                    regex: true,
                    ..query(";$")
                },
                vec![
                    at("b.md", 1, &[(9, 10)]),
                    at("c.txt", 1, &[(9, 10)]),
                    at("src/a.rs", 2, &[(9, 10)]),
                ],
            ),
            (
                FindQuery {
                    regex: true,
                    ..query("^let")
                },
                vec![
                    at("b.md", 1, &[(0, 3)]),
                    at("c.txt", 1, &[(0, 3)]),
                    at("src/a.rs", 2, &[(0, 3)]),
                ],
            ),
            (
                FindQuery {
                    glob: Some("*.{rs,md}".into()),
                    ..query("let")
                },
                vec![at("b.md", 1, &[(0, 3)]), at("src/a.rs", 2, &[(0, 3)])],
            ),
            (
                FindQuery {
                    regex: true,
                    glob: Some("*.{rs,md}".into()),
                    ..query("^let")
                },
                vec![at("b.md", 1, &[(0, 3)]), at("src/a.rs", 2, &[(0, 3)])],
            ),
        ];
        for (q, want) in checks {
            let _ = std::fs::remove_file(&trace);
            assert_eq!(hits(&r, None, &q), want, "tree: {q:?}");
            assert_eq!(hits(&r, Some("HEAD"), &q), want, "HEAD: {q:?}");
            if q.regex {
                let ran = std::fs::read_to_string(&trace).unwrap_or_default();
                assert!(
                    !ran.lines()
                        .any(|l| l.contains("built-in:") && l.contains("grep")),
                    "regex at HEAD ran git grep: {ran}"
                );
            }
        }
        let cancel = Cancel::default();
        let seen = AtomicUsize::new(0);
        find(
            &r.sb.state.env(),
            std::slice::from_ref(&r.path),
            Some("HEAD"),
            &FindQuery {
                regex: true,
                ..query("^let")
            },
            1,
            &cancel,
            &|e| {
                if matches!(e, FindEvent::Match { .. }) {
                    seen.fetch_add(1, Ordering::SeqCst);
                    cancel.store(true, Ordering::SeqCst);
                }
            },
        );
        assert_eq!(seen.load(Ordering::SeqCst), 1);
    }
}
