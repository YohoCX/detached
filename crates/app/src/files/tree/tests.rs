use std::collections::{BTreeMap, HashMap, HashSet};

use detached_core::git::files::TreeSettings;
use detached_core::types::{FileChange, FileEntry};

use kit::fmt::natural;

use super::model::{NESTING, Row, build_tree, flatten, rules};

fn entry(path: &str, change: Option<char>) -> FileEntry {
    FileEntry {
        ignored: false,
        lazy: false,
        path: path.into(),
        change: change.map(|worktree| FileChange {
            path: path.into(),
            orig_path: None,
            index: '.',
            worktree,
            conflicted: false,
        }),
    }
}

fn open(paths: &[&str]) -> HashSet<String> {
    paths.iter().map(|p| p.to_string()).collect()
}

#[test]
fn copied_paths_keep_the_checkout_owners_separators() {
    use crate::util::checkout_path;
    assert_eq!(checkout_path("/", "a/b.txt"), "/a/b.txt");
    assert_eq!(checkout_path(r"/work/a\b", "c/d"), r"/work/a\b/c/d");
    assert_eq!(checkout_path(r"C:\", "a/b.txt"), r"C:\a\b.txt");
    assert_eq!(
        checkout_path(r"\\host\share", "a/b.txt"),
        r"\\host\share\a\b.txt"
    );
    assert_eq!(checkout_path(r"C:\repo", ""), r"C:\repo");
}

#[test]
fn lists_directories_first_and_only_expanded_children() {
    let entries = [
        ("README.md", None),
        ("src/b.ts", Some('M')),
        ("src/lib/a.ts", None),
        ("Cargo.toml", None),
    ];
    let tree = build_tree(entries.map(|(p, c)| entry(p, c)).into());
    let paths = |rows: &[Row]| rows.iter().map(|r| r.path.clone()).collect::<Vec<_>>();
    assert_eq!(
        paths(&flatten(&tree, &open(&[]), &[], &HashMap::new(), &|_| {
            false
        })),
        ["src", "Cargo.toml", "README.md"]
    );
    let rows = flatten(
        &tree,
        &open(&["src", "src/lib"]),
        &[],
        &HashMap::new(),
        &|_| false,
    );
    let depths: Vec<_> = rows.iter().map(|r| (r.path.as_str(), r.depth)).collect();
    assert_eq!(
        depths,
        [
            ("src", 0),
            ("src/lib", 1),
            ("src/lib/a.ts", 2),
            ("src/b.ts", 1),
            ("Cargo.toml", 0),
            ("README.md", 0)
        ]
    );
    let dirty: Vec<_> = rows
        .iter()
        .filter(|r| r.status.is_some())
        .cloned()
        .collect();
    assert_eq!(paths(&dirty), ["src", "src/b.ts"]);
}

#[test]
fn nests_related_files_one_level_under_their_main_file() {
    let files = [
        "a.ts",
        "a.spec.ts",
        "a.js",
        "a.js.map",
        "b.spec.ts",
        "package.json",
        "bun.lock",
        "Cargo.lock",
    ];
    let tree = build_tree(
        files
            .map(|p| entry(p, (p == "a.js.map").then_some('M')))
            .into(),
    );
    let user = BTreeMap::from([(".ts".into(), vec![".spec.ts".into(), ".js".into()])]);
    let rules = rules(&user);
    let rows = |paths: &[&str]| {
        let rows = flatten(&tree, &open(paths), &rules, &HashMap::new(), &|_| false);
        rows.into_iter()
            .map(|r| (r.path, r.depth, r.kids, r.status.is_some()))
            .collect::<Vec<_>>()
    };
    let row = |p: &str, kids, dirty| (p.to_string(), 0, kids, dirty);
    assert_eq!(
        rows(&[]),
        [
            row("a.ts", true, true),
            row("b.spec.ts", false, false),
            row("Cargo.lock", false, false),
            row("package.json", true, false)
        ]
    );
    let names: Vec<_> = rows(&["a.ts"]).into_iter().take(4).map(|r| r.0).collect();
    assert_eq!(names, ["a.ts", "a.js", "a.js.map", "a.spec.ts"]);
    assert_eq!(
        flatten(&tree, &open(&[]), &[], &HashMap::new(), &|_| false).len(),
        files.len()
    );
}

#[test]
fn hidden_names_filter_before_nesting() {
    let tree = build_tree(vec![
        entry("a.ts", None),
        entry("a.spec.ts", None),
        entry(".claude/a.ts", None),
    ]);
    let settings = TreeSettings {
        hidden: vec!["a.ts".into(), ".claude".into()],
        ..TreeSettings::default()
    };
    let rows = flatten(
        &tree,
        &open(&[".claude"]),
        &rules(&BTreeMap::new()),
        &HashMap::new(),
        &settings.matcher(),
    );
    assert_eq!(
        rows.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(),
        ["a.spec.ts"]
    );
}

#[test]
fn a_failed_folder_load_stays_under_its_folder() {
    let mut folder = entry(".cache/", None);
    folder.lazy = true;
    let tree = build_tree(vec![folder, entry("README.md", None)]);
    let loaded = HashMap::from([(".cache", Err("Permission denied"))]);
    let rows = flatten(&tree, &open(&[".cache"]), &[], &loaded, &|_| false);
    let rows: Vec<_> = rows
        .iter()
        .map(|r| (r.path.as_str(), r.depth, r.error.as_deref()))
        .collect();
    assert_eq!(
        rows,
        [
            (".cache", 0, None),
            (".cache/", 1, Some("Permission denied")),
            ("README.md", 0, None)
        ]
    );
}

#[test]
fn a_rule_from_settings_replaces_a_defaults_kids_in_place_or_comes_last() {
    let user = BTreeMap::from([
        (".ts".into(), vec![".js".into()]),
        ("a.txt".into(), vec!["b.txt".into()]),
    ]);
    let rules = rules(&user);
    assert_eq!(rules[0], (".ts", vec![".js"]));
    assert_eq!(rules.len(), NESTING.len() + 1);
    assert_eq!(rules.last().unwrap(), &("a.txt", vec!["b.txt"]));
}

#[test]
fn orders_names_ignoring_case_with_numbers_by_value() {
    let mut names = [
        "b",
        "A",
        "file10",
        "file9",
        "File1",
        "a.ts",
        "a.spec.ts",
        "x01",
        "x1",
    ];
    names.sort_by(|a, b| natural(a, b));
    assert_eq!(
        names,
        [
            "A",
            "a.spec.ts",
            "a.ts",
            "b",
            "File1",
            "file9",
            "file10",
            "x01",
            "x1"
        ]
    );
}
