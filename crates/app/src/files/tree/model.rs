use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::iter::{self, Peekable};
use std::str::Chars;

use detached_core::types::FileEntry;
use gpui_kit::SharedString;

use crate::util::{Status, base_name, dir_name, status_of};

pub(super) const NESTING: [(&str, &[&str]); 13] = [
    (".ts", &[".spec.ts", ".test.ts"]),
    (
        ".tsx",
        &[
            ".spec.tsx",
            ".test.tsx",
            ".stories.tsx",
            ".module.css",
            ".module.scss",
        ],
    ),
    (
        ".js",
        &[".spec.js", ".test.js", ".d.ts", ".js.map", ".min.js"],
    ),
    (".jsx", &[".spec.jsx", ".test.jsx", ".module.css"]),
    (".css", &[".css.map", ".min.css"]),
    (".scss", &[".css", ".css.map"]),
    (".go", &["_test.go"]),
    (
        "package.json",
        &[
            "package-lock.json",
            "bun.lock",
            "bun.lockb",
            "pnpm-lock.yaml",
            "yarn.lock",
        ],
    ),
    ("Cargo.toml", &["Cargo.lock"]),
    ("go.mod", &["go.sum"]),
    ("pyproject.toml", &["poetry.lock", "uv.lock"]),
    ("Gemfile", &["Gemfile.lock"]),
    ("composer.json", &["composer.lock"]),
];

#[derive(Default)]
pub(super) struct Dir {
    path: String,
    /// Sorted, as are `files`.
    dirs: Vec<Dir>,
    files: Vec<FileEntry>,
    dirty: bool,
    ignored: bool,
    lazy: bool,
}

#[derive(Clone)]
pub(super) struct Row {
    pub(super) path: String,
    pub(super) depth: usize,
    pub(super) dir: bool,
    pub(super) ignored: bool,
    pub(super) lazy: bool,
    /// The change's; Modified for a directory or nesting parent with changes below.
    pub(super) status: Option<Status>,
    pub(super) open: bool,
    /// Files nest under it.
    pub(super) kids: bool,
    /// The file it nests under.
    pub(super) parent: Option<String>,
    /// Why its folder's listing failed; the row stands in for the folder's children.
    pub(super) error: Option<SharedString>,
}

/// The defaults, then the settings' rules; one for a default's suffix replaces its kids in place.
pub(super) fn rules(user: &BTreeMap<String, Vec<String>>) -> Vec<(&str, Vec<&str>)> {
    let mut rules: Vec<(&str, Vec<&str>)> = NESTING.iter().map(|&(m, k)| (m, k.to_vec())).collect();
    for (main, kids) in user {
        let kids = kids.iter().map(String::as_str).collect();
        match rules.iter_mut().find(|r| r.0 == *main) {
            Some(r) => r.1 = kids,
            None => rules.push((main, kids)),
        }
    }
    rules
}

pub(super) fn directory<'a>(root: &'a Dir, path: &str) -> Option<&'a Dir> {
    if root.path == path {
        return Some(root);
    }
    root.dirs.iter().find_map(|d| directory(d, path))
}

pub(super) fn build_tree(entries: Vec<FileEntry>) -> Dir {
    let mut root = Dir::default();
    for e in entries {
        let dirty = e.change.is_some();
        let mut d = &mut root;
        let folder = e.path.ends_with('/');
        let parent = if folder {
            e.path.trim_end_matches('/')
        } else {
            dir_name(&e.path)
        };
        for name in parent.split('/').filter(|n| !n.is_empty()) {
            d.dirty |= dirty;
            // Paths come sorted, so a directory's entries follow each other.
            let i = match d.dirs.iter().rposition(|s| base_name(&s.path) == name) {
                Some(i) => i,
                None => {
                    let path = match d.path.as_str() {
                        "" => name.to_string(),
                        p => format!("{p}/{name}"),
                    };
                    d.dirs.push(Dir {
                        path,
                        ..Dir::default()
                    });
                    d.dirs.len() - 1
                }
            };
            d = &mut d.dirs[i];
        }
        d.dirty |= dirty;
        if folder {
            d.ignored = e.ignored;
            d.lazy = e.lazy;
        } else {
            d.files.push(e);
        }
    }
    sort(&mut root);
    root
}

fn sort(d: &mut Dir) {
    d.dirs
        .sort_by(|a, b| natural(base_name(&a.path), base_name(&b.path)));
    d.files.sort_by(|a, b| natural(&a.path, &b.path));
    d.dirs.iter_mut().for_each(sort);
}

/// As localeCompare with base sensitivity and numeric: case ignored, digit runs by value.
pub(super) fn natural(a: &str, b: &str) -> Ordering {
    fn number(s: &mut Peekable<Chars>) -> (usize, String) {
        let n: String = iter::from_fn(|| s.next_if(char::is_ascii_digit)).collect();
        let n = n.trim_start_matches('0');
        (n.len(), n.into())
    }
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        let o = match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => Ordering::Less,
            (_, None) => Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                number(&mut a).cmp(&number(&mut b))
            }
            (Some(x), Some(y)) => {
                a.next();
                b.next();
                x.to_lowercase().cmp(y.to_lowercase())
            }
        };
        if o.is_ne() {
            return o;
        }
    }
}

/// Visible rows: directories first, then files; children of expanded rows only.
pub(super) fn flatten(
    root: &Dir,
    expanded: &HashSet<String>,
    rules: &[(&str, Vec<&str>)],
    loaded: &HashMap<&str, Result<&Dir, &str>>,
    hidden: &(impl Fn(&str) -> bool + ?Sized),
) -> Vec<Row> {
    let mut out = vec![];
    walk(root, 0, expanded, rules, loaded, hidden, &mut out);
    out
}

fn walk(
    d: &Dir,
    depth: usize,
    expanded: &HashSet<String>,
    rules: &[(&str, Vec<&str>)],
    loaded: &HashMap<&str, Result<&Dir, &str>>,
    hidden: &(impl Fn(&str) -> bool + ?Sized),
    out: &mut Vec<Row>,
) {
    let row = |path: &str, status, parent: Option<&str>| Row {
        path: path.into(),
        depth: depth + parent.is_some() as usize,
        dir: false,
        ignored: false,
        lazy: false,
        status,
        open: expanded.contains(path),
        kids: false,
        parent: parent.map(String::from),
        error: None,
    };
    for sub in d.dirs.iter().filter(|d| !hidden(&d.path)) {
        out.push(Row {
            dir: true,
            ignored: sub.ignored,
            lazy: sub.lazy,
            ..row(&sub.path, sub.dirty.then_some(Status::Modified), None)
        });
        if !expanded.contains(&sub.path) {
            continue;
        }
        let dir = match loaded.get(sub.path.as_str()) {
            Some(&Ok(d)) if sub.lazy => d,
            Some(&Err(e)) if sub.lazy => {
                out.push(Row {
                    depth: depth + 1,
                    error: Some(e.to_string().into()),
                    ..row(&format!("{}/", sub.path), None, None)
                });
                continue;
            }
            _ => sub,
        };
        walk(dir, depth + 1, expanded, rules, loaded, hidden, out);
    }
    let files: Vec<_> = d.files.iter().filter(|f| !hidden(&f.path)).collect();
    let names: Vec<&str> = files.iter().map(|f| base_name(&f.path)).collect();
    let parent = nesting(&names, rules);
    let mut nested: HashMap<&str, Vec<&FileEntry>> = HashMap::new();
    for (f, name) in files.iter().zip(&names) {
        if let Some(&p) = parent.get(name) {
            nested.entry(p).or_default().push(f);
        }
    }
    let status = |f: &FileEntry, dirty: bool| {
        f.change
            .as_ref()
            .map(status_of)
            .or(dirty.then_some(Status::Modified))
    };
    for (f, name) in files.iter().zip(&names) {
        if parent.contains_key(name) {
            continue;
        }
        let kids = nested.get(name).map_or(&[][..], Vec::as_slice);
        let dirty = kids.iter().any(|k| k.change.is_some());
        let r = row(&f.path, status(f, dirty), None);
        let open = r.open;
        out.push(Row {
            kids: !kids.is_empty(),
            ignored: f.ignored,
            ..r
        });
        if open {
            out.extend(kids.iter().map(|k| Row {
                ignored: k.ignored,
                ..row(&k.path, status(k, false), Some(&f.path))
            }));
        }
    }
}

/// The name each nested file of one directory goes under.
fn nesting<'a>(names: &[&'a str], rules: &[(&str, Vec<&str>)]) -> HashMap<&'a str, &'a str> {
    let has: HashSet<&str> = names.iter().copied().collect();
    let mut parent = HashMap::new();
    for &name in names {
        for (main, kids) in rules {
            let Some(stem) = name.strip_suffix(main) else {
                continue;
            };
            for k in kids {
                if let Some(&kid) = has.get(format!("{stem}{k}").as_str())
                    && kid != name
                {
                    parent.entry(kid).or_insert(name);
                }
            }
        }
    }
    // One level: `a.js.map` under `a.js` under `a.ts` goes under `a.ts`.
    let top = |mut n: &'a str| {
        let mut seen = HashSet::new();
        while let Some(&p) = parent.get(n)
            && seen.insert(n)
        {
            n = p;
        }
        n
    };
    let top = parent.keys().map(|&n| (n, top(n)));
    top.filter(|(n, t)| n != t).collect()
}
