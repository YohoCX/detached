use super::*;
use crate::git::testutil::Sandbox;

const INDEX_MD: &str = "# Index\n\n\
    - docs/watch.md — src/watch.rs — read when file events do not reach a repo's status.\n\
    - `docs/store.md` — src/store.rs, src/paths.rs — read when changing where shared items go.\n";

fn module(covers: &str, sections: &[(&str, &str)], pad: usize) -> String {
    let mut s = format!("---\ncovers:\n  - {covers}\n---\n# {covers}\n");
    for (h, text) in sections {
        s += &format!("\n## {h}\n{text}\n");
    }
    s + &"filler\n".repeat(pad)
}

fn repo(sb: &Sandbox, short: bool) -> std::path::PathBuf {
    let r = sb.path("repo");
    let w = |p: &str, t: &str| {
        fs::create_dir_all(r.join(p).parent().unwrap()).unwrap();
        fs::write(r.join(p), t).unwrap();
    };
    let pad = if short { 0 } else { 120 };
    w(INDEX, INDEX_MD);
    w(
        "docs/watch.md",
        &module(
            "src/watch.rs",
            &[
                ("Purpose", "Turns file events into reloads."),
                ("Flow", "Each event is debounced, see `src/watch.rs:12`."),
                ("Tests", "In `src/watch.rs`, for store paths."),
            ],
            pad,
        ),
    );
    w(
        "docs/store.md",
        &module(
            "src/store.rs",
            &[("Purpose", "Where the watcher's store goes.")],
            0,
        ),
    );
    w("src/watch.rs", "fn watch() {}\n");
    w(
        "docs/plans/X.md",
        "---\ncovers: src, crates/x/\n---\n# Plan X\n\n## Steps\nOne.\n",
    );
    w("PLAN-OLD.md", "# Not a plan: plans live in docs/plans\n");
    w("docs/decisions/2026-01-02-b.md", "# B\n");
    w("docs/decisions/2026-01-01-a.md", "# A\n");
    w("docs/KEYMAP.md", "# Keys\n");
    sb.git(&r, &["init", "-q"]);
    sb.git(&r, &["add", "."]);
    sb.git(&r, &["commit", "-qm", "docs"]);
    r
}

#[test]
fn reads_the_index_s_docs_plans_decisions_by_date_and_contracts() {
    let sb = Sandbox::new();
    let docs = Docs::read(&repo(&sb, true));
    assert!(docs.index);
    let all: Vec<_> = docs.all.iter().map(|d| (d.path.as_str(), d.kind)).collect();
    assert_eq!(
        all,
        [
            ("docs/watch.md", Kind::Module),
            ("docs/store.md", Kind::Module),
            ("docs/plans/X.md", Kind::Plan),
            ("docs/decisions/2026-01-02-b.md", Kind::Decision),
            ("docs/decisions/2026-01-01-a.md", Kind::Decision),
            ("docs/KEYMAP.md", Kind::Contract),
        ]
    );
    let watch = &docs.all[0];
    assert_eq!(watch.covers, ["src/watch.rs"]);
    assert_eq!(
        watch.when.as_deref(),
        Some("file events do not reach a repo's status")
    );
    assert_eq!(watch.title, "src/watch.rs");
    let flow = &watch.sections[1];
    assert_eq!((flow.heading.as_str(), flow.line), ("Flow", 10));
    assert_eq!(flow.cites, [("src/watch.rs".into(), 12)]);
    assert_eq!(docs.all[2].covers, ["src", "crates/x"]);
    assert_eq!(docs.all[2].title, "Plan X");
    assert!(!Docs::read(&sb.path("nowhere")).index);
}

#[test]
fn routes_by_read_when_and_answers_one_section_per_hit_or_a_short_doc_whole() {
    let sb = Sandbox::new();
    let long = Docs::read(&repo(&sb, false));
    let hits = long.find("How does the watcher debounce file events?");
    let got: Vec<_> = hits
        .iter()
        .map(|h| (h.doc.path.as_str(), h.section.map(|s| s.heading.as_str())))
        .collect();
    // The store doc's body names the watcher, but only the watch doc's "read when" fits.
    assert_eq!(got, [("docs/watch.md", Some("Flow"))]);
    let hits = long.find("where do shared items go, and the watcher's file events");
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].doc.path, "docs/watch.md");
    assert_eq!(hits[1].doc.path, "docs/store.md");
    assert!(hits[1].section.is_none(), "short: whole");
    assert!(long.find("nothing like it").is_empty());
    assert!(long.find("watcher").iter().all(|h| h.section.is_some()));
    fs::write(
        sb.path("repo/docs/watch.md"),
        module("src/watch.rs", &[("Flow", "Short.")], 0),
    )
    .unwrap();
    let short = Docs::read(&sb.path("repo"));
    assert!(short.find("watcher").iter().all(|h| h.section.is_none()));
}

#[test]
fn finds_plans_and_decisions_by_text() {
    let sb = Sandbox::new();
    let r = repo(&sb, true);
    let write = |p: &str, text: &str| fs::write(r.join(p), text).unwrap();
    write(
        "docs/plans/X.md",
        &format!(
            "---\ncovers: src\n---\n# Delivery\n\nWait for quiescence.\n\n## Rollout\n\
             Promote the immutable snapshot.\n\n## History\n{}",
            "filler\n".repeat(100)
        ),
    );
    let decision = "docs/decisions/2026-01-02-b.md";
    write(decision, "# B\nKeep the snapshot for rollback.\n");
    write("docs/decisions/2026-01-01-a.md", "# A\nKeep a snapshot.\n");
    write(
        "docs/decisions/2026-01-03-invalid.md",
        "---\ncovers: ../outside\n---\n# Invalid\nDiscard the immutable snapshot.\n",
    );
    write(
        "docs/KEYMAP.md",
        "# Keys\nDiscard the immutable snapshot.\n",
    );

    let docs = Docs::read(&r);
    let hits = docs.find("IMMUTABLE SNAPSHOTS");
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].doc.path, "docs/plans/X.md");
    let rollout = hits[0].section.unwrap();
    assert_eq!((rollout.heading.as_str(), rollout.line), ("Rollout", 8));
    assert_eq!(rollout.text, "Promote the immutable snapshot.");
    assert_eq!(hits[1].doc.path, decision);
    assert!(hits[1].section.is_none());
    assert!(hits[1].doc.body.contains("Keep the snapshot for rollback."));

    let hits = docs.find("quiescence");
    assert_eq!(hits.len(), 1);
    let intro = hits[0].section.unwrap();
    assert_eq!((intro.heading.as_str(), intro.line), ("Delivery", 4));
    assert!(intro.text.contains("Wait for quiescence."));
}

#[test]
fn a_doc_is_stale_after_a_newer_commit_to_a_covered_file() {
    let sb = Sandbox::new();
    let r = repo(&sb, true);
    let env = sb.state.env();
    let stale = |docs: &Docs, path: &str| {
        let d = docs.all.iter().find(|d| d.path == path).unwrap();
        d.newer
            .iter()
            .map(|c| c.subject.clone())
            .collect::<Vec<_>>()
    };
    let docs = Docs::load(&env, &r);
    assert!(stale(&docs, "docs/watch.md").is_empty());
    sb.commit(&r, "src/watch.rs", "fn watch() { moved }\n", "watch moved");
    sb.commit(&r, "src/other.rs", "x\n", "other");
    let docs = Docs::load(&env, &r);
    assert_eq!(stale(&docs, "docs/watch.md"), ["watch moved"]);
    assert!(stale(&docs, "docs/store.md").is_empty());
    assert_eq!(stale(&docs, "docs/plans/X.md"), ["other", "watch moved"]);
    sb.commit(
        &r,
        "docs/watch.md",
        "---\ncovers: src/watch.rs\n---\n# W\n",
        "doc",
    );
    assert!(stale(&Docs::load(&env, &r), "docs/watch.md").is_empty());
}

#[test]
fn covered_paths_reach_git_as_literal_names_never_patterns_or_magic() {
    let sb = Sandbox::new();
    let r = repo(&sb, true);
    let env = sb.state.env();
    let cover = |covers: &str| {
        let doc = format!("---\ncovers: {covers}\n---\n# W\n");
        sb.commit(&r, "docs/watch.md", &doc, "doc");
    };
    let newer = || {
        let d = Docs::load(&env, &r).all.remove(0);
        assert_eq!(d.error, None);
        d.newer.len()
    };
    fs::write(r.join("src/[ab].rs"), "x\n").unwrap();
    sb.git(&r, &["add", "."]);
    cover("src/[ab].rs");
    sb.commit(&r, "src/a.rs", "a\n", "a only");
    assert_eq!(newer(), 0, "`[ab]` is no pattern");
    sb.commit(&r, "src/[ab].rs", "y\n", "the literal file");
    assert_eq!(newer(), 1);
    cover("./:(exclude)src");
    sb.commit(&r, "README.md", "x\n", "outside src");
    assert_eq!(newer(), 0, "no magic");
}

#[test]
fn a_change_to_a_covered_file_names_its_doc_unless_the_doc_changed_too() {
    let sb = Sandbox::new();
    let docs = Docs::read(&repo(&sb, true));
    let changed = |f: &[&str]| docs.may_need(&f.iter().map(|f| f.to_string()).collect::<Vec<_>>());
    assert_eq!(
        changed(&["src/watch.rs", "README.md"]),
        [Need {
            doc: "docs/watch.md".into(),
            section: "Flow".into(),
            files: vec!["src/watch.rs".into()],
        }]
    );
    let needs = changed(&["src/watch.rs"]);
    let encoded = serde_json::to_vec(&needs).unwrap();
    assert_eq!(
        serde_json::from_slice::<Vec<Need>>(&encoded).unwrap(),
        needs
    );
    assert!(changed(&["src/watch.rs", "docs/watch.md"]).is_empty());
    assert!(changed(&["src/watch.rsx", "docs/plans/X.md"]).is_empty());
    let r = sb.path("repo");
    fs::write(
        r.join("docs/watch.md"),
        "---\ncovers: ./src//, docs/../docs\n---\n",
    )
    .unwrap();
    let docs = Docs::read(&r);
    assert!(docs.all[0].error.is_some(), "`..` is refused");
    fs::write(r.join("docs/watch.md"), "---\ncovers: ./src//\n---\n").unwrap();
    let index = fs::read_to_string(r.join(INDEX)).unwrap();
    fs::write(
        r.join(INDEX),
        index.replace("- docs/watch.md", "- ./docs//watch.md"),
    )
    .unwrap();
    let docs = Docs::read(&r);
    assert_eq!(
        (docs.all[0].path.as_str(), &docs.all[0].covers[..]),
        ("docs/watch.md", &["src".to_string()][..])
    );
    let need = docs.may_need(&["src/a.rs".into()]);
    assert_eq!(need[0].files, ["src/a.rs"]);
}

#[test]
fn a_path_out_of_the_repo_or_denied_is_skipped_with_its_reason() {
    let sb = Sandbox::new();
    let r = repo(&sb, true);
    fs::write(sb.path("secret.md"), "## Flow\nwatcher secret\n").unwrap();
    fs::write(r.join(".env"), "watcher secret\n").unwrap();
    let secret = sb.path("secret.md").display().to_string();
    let index = format!(
        "- ../secret.md — src — read when the watcher.\n\
         - {secret} — src — read when the watcher.\n\
         - docs/.env.md — src — read when the watcher.\n\
         - .ENV — src — read when the watcher.\n\
         - docs/.Env/x.md — src — read when the watcher.\n\
         - docs/store.md — ../secret.md — read when the watcher.\n"
    );
    fs::write(r.join("docs/store.md"), "# Store\n\n## Flow\nwatcher\n").unwrap();
    #[cfg(unix)]
    let index = {
        std::os::unix::fs::symlink(sb.path("secret.md"), r.join("docs/link.md")).unwrap();
        std::os::unix::fs::symlink("../.env", r.join("docs/setup.md")).unwrap();
        std::os::unix::fs::symlink("../docs", r.join("src/docs")).unwrap();
        index
            + "- docs/link.md — src — read when the watcher.\n\
               - docs/setup.md — src — read when the watcher.\n\
               - src/docs/store.md — src — read when the watcher.\n"
    };
    fs::write(r.join(INDEX), index).unwrap();
    let docs = Docs::read(&r);
    let modules: Vec<_> = docs.all.iter().filter(|d| d.kind == Kind::Module).collect();
    assert_eq!(modules.len(), if cfg!(unix) { 9 } else { 6 });
    for d in modules {
        let e = d
            .error
            .as_deref()
            .unwrap_or_else(|| panic!("{} was read", d.path));
        assert!(e.ends_with("so it is skipped"), "{e}");
        assert!(!d.body.contains("secret"), "{}", d.path);
    }
    assert!(docs.find("watcher secret").is_empty());
    assert!(docs.may_need(&["src/watch.rs".into()]).is_empty());
}

#[test]
fn this_repo_s_docs_keep_the_layout_and_route_the_watcher() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let docs = Docs::read(&root);
    let modules: Vec<_> = docs.all.iter().filter(|d| d.kind == Kind::Module).collect();
    assert!(!modules.is_empty());
    let five = ["Purpose", "Public API", "Flow", "Gotchas", "Tests"];
    for d in modules {
        assert_eq!(d.error, None);
        let headings: Vec<_> = d.sections.iter().map(|s| s.heading.as_str()).collect();
        assert_eq!(headings, five, "{}", d.path);
        assert!(d.lines <= 150, "{} has {} lines", d.path, d.lines);
        for c in &d.covers {
            assert!(
                root.join(c).exists(),
                "{} covers {c}, which is not there",
                d.path
            );
        }
    }
    let hits = docs.find("how does the watcher work?");
    assert_eq!(hits[0].doc.path, "docs/crates/core/src/watch.md");
    assert_eq!(docs.unread, 0);
}

#[test]
fn docs_no_index_line_names_are_listed_and_lines_not_understood_counted() {
    let sb = Sandbox::new();
    let r = repo(&sb, true);
    let index = format!("{INDEX_MD}\nSee arch.md first.\n- [Arch](arch.md)\n1. `new.md`\n");
    fs::write(r.join(INDEX), index).unwrap();
    fs::write(r.join("docs/arch.md"), "---\ncovers: src\n---\n# Layers\n").unwrap();
    let docs = Docs::read(&r);
    assert_eq!(docs.unread, 2);
    let of = |k| docs.all.iter().filter(move |d| d.kind == k);
    let titles: Vec<_> = of(Kind::Unindexed).map(|d| d.title.as_str()).collect();
    assert_eq!(titles, ["Layers"]);
    assert_eq!(of(Kind::Module).count(), 2);
    assert!(docs.may_need(&["src/x.rs".into()]).is_empty());
}

#[test]
fn unreadable_index_is_kept_as_an_error_instead_of_missing() {
    let sb = Sandbox::new();
    let r = repo(&sb, true);
    fs::write(r.join(INDEX), [0xff, 0xfe]).unwrap();
    let docs = Docs::read(&r);
    assert!(docs.index);
    assert!(
        docs.all
            .iter()
            .any(|d| d.path == INDEX && d.error.is_some())
    );
    fs::remove_file(r.join(INDEX)).unwrap();
    assert!(!Docs::read(&r).index);
}
