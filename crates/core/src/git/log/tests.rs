use super::*;
use crate::git::testutil::Sandbox;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// `n` commits on main, each tenth also merging the commit five back, through fast-import.
fn many(sb: &Sandbox, n: usize) -> PathBuf {
    let repo = sb.path("many");
    sb.git(sb.dir.path(), &["init", "-q", "many"]);
    let mut s = String::new();
    for i in 1..=n {
        s += &format!(
            "commit refs/heads/main\nmark :{i}\ncommitter T <t@e> {} +0000\ndata 1\nc\n",
            1_000_000_000 + i
        );
        if i > 1 {
            s += &format!("from :{}\n", i - 1);
        }
        if i % 10 == 0 {
            s += &format!("merge :{}\n", i - 5);
        }
    }
    let env = sb.state.env();
    let mut c = Command::new(&env.git)
        .envs(env.vars)
        .arg("-C")
        .arg(&repo)
        .args(["fast-import", "--quiet"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(s.as_bytes()).unwrap();
    assert!(c.wait().unwrap().success());
    repo
}

fn query(refs: LogRefs) -> LogQuery {
    LogQuery {
        refs,
        path: None,
        text: None,
        author: None,
    }
}

fn events(sb: &Sandbox, repo: &Path, q: &LogQuery) -> Vec<LogEvent> {
    let events = Mutex::new(vec![]);
    log(&sb.state.env(), repo, q, 7, &Cancel::default(), &|e| {
        events.lock().unwrap().push(e)
    });
    events.into_inner().unwrap()
}

/// The rows of one query, and whether it was truncated.
fn rows(sb: &Sandbox, repo: &Path, q: &LogQuery) -> (Vec<LogRow>, bool) {
    let mut rows = vec![];
    for e in events(sb, repo, q) {
        match e {
            LogEvent::Rows { rows: r, .. } => rows.extend(r),
            LogEvent::Done { truncated, .. } => return (rows, truncated),
            LogEvent::Error { error, .. } => panic!("{error}"),
        }
    }
    panic!("no Done")
}

/// a ← b ← d ← m on main, c on feature from b, m merges c; o on other from a.
struct Repo {
    sb: Sandbox,
    path: PathBuf,
    a: String,
    b: String,
    c: String,
    d: String,
    m: String,
    o: String,
}

fn repo() -> Repo {
    let sb = Sandbox::new();
    sb.git(sb.dir.path(), &["init", "-q", "r"]);
    let path = sb.path("r");
    let r = &path;
    let a = sb.commit(r, "x", "1\n", "add x");
    sb.git(r, &["tag", "v1"]);
    sb.git(r, &["branch", "other"]);
    let b = sb.commit(r, "y", "1\n", "Fix y");
    sb.git(r, &["switch", "-qc", "feature"]);
    std::fs::write(r.join("x"), "2\n").unwrap();
    sb.git(r, &["commit", "-qam", "feature x", "--author=Other <o@e>"]);
    let c = sb.git(r, &["rev-parse", "HEAD"]);
    sb.git(r, &["switch", "-q", "other"]);
    let o = sb.commit(r, "o", "1\n", "other o");
    sb.git(r, &["switch", "-q", "main"]);
    let d = sb.commit(r, "z", "1\n", "main z");
    sb.git(
        r,
        &["merge", "-q", "--no-ff", "-m", "merge feature", "feature"],
    );
    let m = sb.git(r, &["rev-parse", "HEAD"]);
    Repo {
        sb,
        path,
        a,
        b,
        c,
        d,
        m,
        o,
    }
}

fn shas(rows: &[LogRow]) -> Vec<String> {
    rows.iter().map(|r| r.sha.clone()).collect()
}

#[test]
fn an_unborn_head_leaves_other_revisions_visible_and_corruption_still_errors() {
    let sb = Sandbox::new();
    sb.git(sb.dir.path(), &["init", "-q", "r"]);
    let path = sb.path("r");
    let commit = sb.commit(&path, "x", "1\n", "add x");
    sb.git(&path, &["symbolic-ref", "HEAD", "refs/heads/unborn"]);
    assert!(rows(&sb, &path, &query(LogRefs::Head)).0.is_empty());
    assert_eq!(shas(&rows(&sb, &path, &query(LogRefs::All)).0), [commit]);

    std::fs::write(path.join(".git/HEAD"), "invalid\n").unwrap();
    let env = sb.state.env();
    let result = sb.state.op(7, |cancel| {
        stream(&env, &path, &query(LogRefs::All), 7, cancel, &|_| {})
    });
    assert!(result.is_err());
}

#[test]
fn a_persons_git_settings_change_nothing_that_is_read() {
    let r = repo();
    let (sb, repo) = (&r.sb, r.path.as_path());
    for dir in ["app/[id]", "app/i"] {
        std::fs::create_dir_all(repo.join(dir)).unwrap();
        sb.commit(repo, &format!("{dir}/page.tsx"), "one\n", "a page");
    }
    let raw = sb.git(repo, &["cat-file", "commit", "HEAD"]);
    let key = "gpgsig -----BEGIN SSH SIGNATURE-----\n \n -----END SSH SIGNATURE-----\n\n";
    std::fs::write(
        sb.path("signed"),
        raw.replacen("\n\n", &format!("\n{key}"), 1),
    )
    .unwrap();
    let file = sb.path("signed").display().to_string();
    let signed = sb.git(repo, &["hash-object", "-wt", "commit", &file]);
    sb.git(repo, &["reset", "-q", "--soft", &signed]);
    for (key, value) in [
        ("diff.external", "false"),
        ("color.ui", "always"),
        ("color.diff", "always"),
        ("log.showSignature", "true"),
    ] {
        sb.git(repo, &["config", "--global", key, value]);
    }
    let env = sb.state.env();
    assert_eq!(commit_details(&env, repo, "HEAD").unwrap().sha, signed);
    assert_eq!(rows(sb, repo, &query(LogRefs::Head)).0[0].sha, signed);
    let page = "app/[id]/page.tsx";
    let hunks = hunk_ranges(&env, repo, &r.m, "HEAD", page, None).unwrap();
    assert_eq!(hunks.len(), 1, "that file alone");
}

#[test]
fn all_refs_in_date_order_with_refs_and_lanes() {
    let r = repo();
    let (rows, truncated) = rows(&r.sb, &r.path, &query(LogRefs::All));
    let args = ["log", "--date-order", "--format=%H", "--branches", "HEAD"];
    let want = r.sb.git(&r.path, &args);
    assert_eq!(shas(&rows), want.lines().collect::<Vec<_>>());
    assert!(!truncated);
    let row = |sha: &str| rows.iter().find(|x| x.sha == sha).unwrap();
    assert_eq!(row(&r.m).refs, ["HEAD -> main"]);
    assert_eq!(row(&r.m).parents, [r.d.clone(), r.c.clone()]);
    assert_eq!(row(&r.c).refs, ["feature"]);
    assert_eq!(row(&r.a).refs, ["tag: v1"]);
    assert_eq!(row(&r.c).author, "Other");
    assert_eq!(row(&r.m).subject, "merge feature");
    assert_eq!(row(&r.m).bottom.len(), 2);
    assert_eq!(row(&r.a).top.len(), 2);
}

#[test]
fn line_history_uses_only_commits_that_changed_the_selected_range() {
    let r = repo();
    let mut q = query(LogRefs::Lines {
        revision: r.c.clone(),
        start: 1,
        end: 1,
        text_version: super::super::diff::text_version("2\n"),
    });
    q.path = Some("x".into());
    assert_eq!(
        shas(&rows(&r.sb, &r.path, &q).0),
        [r.c.as_str(), r.a.as_str()]
    );
    if let LogRefs::Lines { text_version, .. } = &mut q.refs {
        *text_version = super::super::diff::text_version("locally changed\n");
    }
    let events = events(&r.sb, &r.path, &q);
    assert!(
        matches!(&events[..], [LogEvent::Error { error, .. }] if error.contains("committed version"))
    );
}

#[test]
fn branch_and_head_filters() {
    let r = repo();
    let feature = LogRefs::Branch {
        name: "feature".into(),
    };
    assert_eq!(
        shas(&rows(&r.sb, &r.path, &query(feature)).0),
        [r.c.as_str(), r.b.as_str(), r.a.as_str()]
    );
    let head = shas(&rows(&r.sb, &r.path, &query(LogRefs::Head)).0);
    assert_eq!(head.len(), 5);
    assert!(!head.contains(&r.o));
    let bad = query(LogRefs::Branch {
        name: "nope".into(),
    });
    assert!(matches!(
        &events(&r.sb, &r.path, &bad)[..],
        [LogEvent::Error { query_id: 7, .. }]
    ));
}

#[test]
fn text_hash_and_author_filters_have_no_graph() {
    let r = repo();
    let filtered = |text: Option<&str>, author: Option<&str>| {
        let q = LogQuery {
            text: text.map(Into::into),
            author: author.map(Into::into),
            ..query(LogRefs::All)
        };
        let rows = rows(&r.sb, &r.path, &q).0;
        assert!(rows.iter().all(|x| x.top.is_empty() && x.bottom.is_empty()));
        shas(&rows)
    };
    assert_eq!(filtered(Some("fix"), None), [r.b.as_str()]);
    assert_eq!(
        filtered(Some(&r.c[..8].to_uppercase()), None),
        [r.c.as_str()]
    );
    assert_eq!(filtered(None, Some("Other")), [r.c.as_str()]);
    assert_eq!(filtered(Some("ADD"), Some("Test")), [r.a.as_str()]);
    let odd = r.sb.commit(&r.path, "odd.txt", "1", "[Fix] a.b\\c* (1)");
    for typed in ["[fix", "a.b\\", "* (1", "[fix] a.b\\c"] {
        assert_eq!(filtered(Some(typed), None), [odd.as_str()], "{typed}");
    }
    assert!(filtered(Some("a.b.c"), None).is_empty());
    assert!(filtered(None, Some("te[st")).is_empty());
}

#[test]
fn path_filter_rewrites_parents_and_keeps_the_graph() {
    let sb = Sandbox::new();
    sb.git(sb.dir.path(), &["init", "-q", "r"]);
    let r = &sb.path("r");
    fs::create_dir(r.join("dir")).unwrap();
    let a = sb.commit(r, "dir/x", "1\n", "add x");
    sb.commit(r, "y", "1\n", "fix y");
    sb.git(r, &["switch", "-qc", "feature"]);
    let c = sb.commit(r, "dir/x", "2\n", "feature x");
    sb.git(r, &["switch", "-q", "main"]);
    sb.commit(r, "z", "1\n", "main z");
    sb.git(r, &["merge", "-q", "--no-ff", "-m", "merge", "feature"]);
    let q = LogQuery {
        path: Some("dir".into()),
        ..query(LogRefs::All)
    };
    let rows = rows(&sb, r, &q).0;
    // merge takes dir from c, so it is simplified away; c's parent never touched dir.
    assert_eq!(shas(&rows), [c.as_str(), a.as_str()]);
    assert_eq!(rows[0].parents, [a.as_str()]);
    let edges = |e: &[Edge]| e.iter().map(|e| (e.from, e.to)).collect::<Vec<_>>();
    assert_eq!(edges(&rows[0].bottom), [(0, 0)]);
    assert_eq!(edges(&rows[1].top), [(0, 0)]);
}

#[test]
fn file_history_follows_renames() {
    let sb = Sandbox::new();
    sb.git(sb.dir.path(), &["init", "-q", "r"]);
    let r = &sb.path("r");
    fs::create_dir(r.join("src")).unwrap();
    let a = sb.commit(r, "src/old.rs", "one\ntwo\nthree\n", "add old");
    let b = sb.commit(r, "src/old.rs", "one\n2\nthree\n", "edit old");
    sb.git(r, &["mv", "src/old.rs", "src/new.rs"]);
    sb.git(r, &["commit", "-qm", "rename to new"]);
    let c = sb.git(r, &["rev-parse", "HEAD"]);
    let d = sb.commit(r, "src/new.rs", "one\n2\n3\n", "edit new");
    let q = LogQuery {
        path: Some("src/new.rs".into()),
        ..query(LogRefs::All)
    };
    let got = rows(&sb, r, &q).0;
    assert_eq!(shas(&got), [d.as_str(), c.as_str(), b.as_str(), a.as_str()]);
    assert!(
        got.iter()
            .all(|row| row.top.is_empty() && row.bottom.is_empty())
    );

    // An uncommitted rename has no commits at its new path yet; asking by orig_path follows back.
    sb.git(r, &["mv", "src/new.rs", "src/renamed.rs"]);
    let got = rows(&sb, r, &q).0;
    assert_eq!(shas(&got), [d.as_str(), c.as_str(), b.as_str(), a.as_str()]);
}

#[test]
fn details_branches_merge_base_and_range() {
    let r = repo();
    let env = r.sb.state.env();
    let d = commit_details(&env, &r.path, &r.m[..10]).unwrap();
    assert_eq!(
        (d.sha, d.parents, d.message, d.author),
        (
            r.m.clone(),
            vec![r.d.clone(), r.c.clone()],
            "merge feature".into(),
            "Test".into()
        )
    );
    r.sb.git(&r.path, &["switch", "-q", "--detach", &r.c]);
    assert_eq!(
        branches_containing(&env, &r.path, &r.c).unwrap(),
        ["feature", "main"]
    );
    assert_eq!(merge_base(&env, &r.path, &r.d, &r.c).unwrap(), r.b);
    let mut range: Vec<_> = range_log(&env, &r.path, &r.a, &r.m).unwrap();
    range.sort_by(|x, y| x.sha.cmp(&y.sha));
    let mut want = [r.b.as_str(), r.c.as_str(), r.d.as_str(), r.m.as_str()];
    want.sort();
    assert_eq!(range.iter().map(|c| &c.sha).collect::<Vec<_>>(), want);
    assert_eq!(range_log(&env, &r.path, &r.c, &r.m).unwrap().len(), 2);
    let subjects = commit_subjects(
        &env,
        &r.path,
        &[r.m.clone(), "0".repeat(40), "not-a-sha".into()],
    )
    .unwrap();
    assert_eq!(subjects, vec![(r.m.clone(), "merge feature".into())]);
}

#[test]
fn hunks_pair_a_renamed_file_through_both_paths() {
    let sb = Sandbox::new();
    sb.git(sb.dir.path(), &["init", "-q", "r"]);
    let r = &sb.path("r");
    let text: String = (1..=20).map(|i| format!("{i}\n")).collect();
    let base = sb.commit(r, "long", &text, "long");
    let changed = text
        .replacen("2\n", "two\n", 1)
        .replace("18\n", "eighteen\n");
    std::fs::write(r.join("long"), changed).unwrap();
    sb.git(r, &["mv", "long", "long2"]);
    sb.git(r, &["commit", "-qam", "rename"]);
    let h = |old_start, old_lines, new_start, new_lines| Hunk {
        old_start,
        old_lines,
        new_start,
        new_lines,
    };
    let env = sb.state.env();
    let hunks = hunk_ranges(&env, r, &base, "HEAD", "long2", Some("long")).unwrap();
    assert_eq!(hunks, [h(1, 5, 1, 5), h(15, 6, 15, 6)]);
    let alone = hunk_ranges(&env, r, &base, "HEAD", "long2", None).unwrap();
    assert_eq!(alone, [h(0, 0, 1, 20)]);
}

#[test]
fn a_new_query_drops_the_old_ones_batches() {
    let sb = Sandbox::new();
    let repo = many(&sb, 3000);
    let all = query(LogRefs::All);
    let seen = Mutex::new(vec![]);
    let emit = |e: LogEvent| {
        if let LogEvent::Rows { query_id: 1, .. } = e {
            // What the UI does when the next query starts.
            sb.state.ops.cancel(1);
        }
        seen.lock().unwrap().push(e);
    };
    let env = sb.state.env();
    sb.state.op(1, |c| log(&env, &repo, &all, 1, c, &emit));
    sb.state.op(2, |c| log(&env, &repo, &all, 2, c, &emit));
    let seen = seen.into_inner().unwrap();
    let rows = |id: u64| -> usize {
        seen.iter()
            .map(|e| match e {
                LogEvent::Rows { query_id, rows } if *query_id == id => rows.len(),
                _ => 0,
            })
            .sum()
    };
    assert_eq!((rows(1), rows(2)), (BATCH, 3000));
    let done = |query_id| LogEvent::Done {
        query_id,
        truncated: false,
    };
    assert_eq!(seen[1], done(1));
    assert_eq!(seen.last(), Some(&done(2)));
}

/// Streams 100,000 commits of a longer history and checks their lanes; returns how long it took.
fn a_hundred_thousand() -> Duration {
    let sb = Sandbox::new();
    let repo = many(&sb, CAP + 500);
    let start = Instant::now();
    let (rows, truncated) = rows(&sb, &repo, &query(LogRefs::All));
    let took = start.elapsed();
    assert_eq!((rows.len(), truncated), (CAP, true));
    // Every lane leaving a row's bottom enters the next row's top.
    for w in rows.windows(2) {
        let mut below: Vec<u32> = w[0].bottom.iter().map(|e| e.to).collect();
        let mut above: Vec<u32> = w[1].top.iter().map(|e| e.from).collect();
        above.sort();
        below.sort();
        below.dedup();
        assert_eq!(below, above, "{}", w[1].sha);
    }
    took
}

#[test]
fn a_hundred_thousand_commits_stream_with_lanes_and_the_cap_stops_git() {
    a_hundred_thousand();
}

#[test]
#[ignore = "a benchmark: run it alone, on an idle machine"]
fn a_hundred_thousand_commits_stream_in_under_3_s() {
    let took = a_hundred_thousand();
    assert!(took.as_secs_f64() < 3.0, "{took:?}");
}

#[test]
fn line_history_is_of_the_text_that_a_checkout_shows() {
    let r = repo();
    fs::write(r.path.join(".gitattributes"), "x ident\n").unwrap();
    let text = "$Id$\nlast\n";
    let sha = r.sb.commit(&r.path, "x", text, "an id");
    fs::remove_file(r.path.join("x")).unwrap();
    r.sb.git(&r.path, &["checkout", "--", "x"]);
    let shown = fs::read_to_string(r.path.join("x")).unwrap();
    assert_ne!(shown, text);
    let mut q = query(LogRefs::Lines {
        revision: "HEAD".into(),
        start: 2,
        end: 2,
        text_version: super::super::diff::text_version(&shown),
    });
    q.path = Some("x".into());
    let head = r.sb.git(&r.path, &["rev-parse", "HEAD"]);
    assert_eq!(shas(&rows(&r.sb, &r.path, &q).0)[0], head.trim(), "{sha:?}");
}

#[test]
fn hash_search_finds_commits_past_the_row_cap() {
    let sb = Sandbox::new();
    let repo = many(&sb, 10);
    let all = rows(&sb, &repo, &query(LogRefs::All)).0;
    let oldest = all.last().unwrap().sha.clone();
    let env = sb.state.env();

    let found = Mutex::new(vec![]);
    let q = LogQuery {
        text: Some(oldest[..8].into()),
        ..query(LogRefs::All)
    };
    let truncated = stream_with(&env, &repo, &q, 7, &Cancel::default(), (3, FLUSH), &|e| {
        if let LogEvent::Rows { rows, .. } = e {
            found.lock().unwrap().extend(rows);
        }
    })
    .unwrap();
    assert!(!truncated);
    assert_eq!(shas(&found.into_inner().unwrap()), [oldest]);

    let capped = Mutex::new(vec![]);
    let truncated = stream_with(
        &env,
        &repo,
        &query(LogRefs::All),
        7,
        &Cancel::default(),
        (3, FLUSH),
        &|e| {
            if let LogEvent::Rows { rows, .. } = e {
                capped.lock().unwrap().extend(rows);
            }
        },
    )
    .unwrap();
    assert!(truncated);
    assert_eq!(capped.into_inner().unwrap().len(), 3);
}

#[cfg(unix)]
#[test]
fn slow_log_streams_by_time_and_keeps_rows_before_an_error() {
    use std::os::unix::fs::PermissionsExt;

    let sb = Sandbox::new();
    let repo = sb.clone_pair("slow");
    let got_first = sb.path("got-first");
    let fake_git = sb.path("fake-git");
    let first_sha = "1".repeat(40);
    let second_sha = "2".repeat(40);
    let row = |sha: &str, subject: &str| {
        format!(
            "printf '%s\\037\\037Ann\\037a@e\\037%s\\037\\037%s\\n' '{sha}' '1700000000' '{subject}'"
        )
    };
    let script = format!(
        "#!/bin/sh\n\
         {r1}\n\
         n=0\n\
         while [ ! -f '{flag}' ] && [ \"$n\" -lt 200 ]; do sleep 0.05; n=$((n+1)); done\n\
         {r2}\n\
         echo 'fatal: corrupt object' >&2\n\
         exit 1\n",
        r1 = row(&first_sha, "First"),
        r2 = row(&second_sha, "Second"),
        flag = got_first.display(),
    );
    fs::write(&fake_git, script).unwrap();
    fs::set_permissions(&fake_git, fs::Permissions::from_mode(0o755)).unwrap();

    let mut env = sb.state.env();
    env.git = fake_git;
    let q = query(LogRefs::Branch {
        name: "main".into(),
    });
    let seen = Mutex::new(vec![]);
    log(&env, &repo, &q, 9, &Cancel::default(), &|e| {
        if matches!(&e, LogEvent::Rows { rows, .. } if rows.iter().any(|r| r.sha == first_sha)) {
            fs::write(&got_first, "").unwrap();
        }
        seen.lock().unwrap().push(e);
    });
    let seen = seen.into_inner().unwrap();
    assert!(got_first.exists(), "first row must flush before git exits");
    let [
        LogEvent::Rows { rows: r1, .. },
        LogEvent::Rows { rows: r2, .. },
        LogEvent::Error { error, .. },
    ] = &seen[..]
    else {
        panic!("unexpected events: {seen:?}");
    };
    assert_eq!(shas(r1), [first_sha]);
    assert_eq!(shas(r2), [second_sha]);
    assert!(error.contains("corrupt object"), "{error}");
}
