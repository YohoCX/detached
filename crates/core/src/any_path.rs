//! Path operations decided by a path's own spelling (`/` vs Windows drive or UNC), never host `cfg`.

/// Whether `path` starts with a Windows drive prefix (`C:\` or `C:/`).
pub fn is_drive(path: &str) -> bool {
    matches!(
        path.as_bytes(),
        [b'A'..=b'Z' | b'a'..=b'z', b':', b'\\' | b'/', ..]
    )
}

/// Whether `path` uses Windows path syntax (drive prefix or UNC `\\`).
pub fn is_windows(path: &str) -> bool {
    path.starts_with(r"\\") || is_drive(path)
}

/// Whether `path` is absolute in either Unix (`/`) or Windows (drive / UNC) syntax.
pub fn is_absolute(path: &str) -> bool {
    path.starts_with('/') || is_windows(path)
}

/// Strips trailing separators without reducing a root (`/`, `X:\`, `X:/`, or `\\host\share`).
pub fn trimmed(path: &str) -> &str {
    let min = root_len(path);
    let win = is_windows(path);
    let mut end = path.len();
    while end > min {
        let b = path.as_bytes()[end - 1];
        if b == b'/' || (win && b == b'\\') {
            end -= 1;
        } else {
            break;
        }
    }
    &path[..end]
}

/// Last path segment, or `""` for a root or empty path.
pub fn base_name(path: &str) -> &str {
    split(path).1
}

/// Parent directory keeping the path's own spelling, or `""` when there is none.
pub fn dir_name(path: &str) -> &str {
    split(path).0
}

/// Joins `rel` onto `root`, keeping `root`'s separator convention.
pub fn join(root: &str, rel: &str) -> String {
    if rel.is_empty() {
        return root.to_owned();
    }
    if root.is_empty() || is_absolute(rel) {
        return rel.to_owned();
    }
    let base = trimmed(root);
    if is_windows(base) {
        let s = if base.contains('\\') || !base.contains('/') {
            '\\'
        } else {
            '/'
        };
        let tail = if s == '\\' {
            rel.replace('/', "\\")
        } else {
            rel.replace('\\', "/")
        };
        if base.ends_with(s) {
            format!("{base}{tail}")
        } else {
            format!("{base}{s}{tail}")
        }
    } else if base.ends_with('/') {
        format!("{base}{rel}")
    } else {
        format!("{base}/{rel}")
    }
}

/// Relative tail of `path` inside `root` (`""` when equal), or `None` when outside.
pub fn inside<'a>(path: &'a str, root: &str) -> Option<&'a str> {
    if root.is_empty() {
        return None;
    }
    let win = is_windows(root);
    if win != is_windows(path) {
        return None;
    }
    let (p, r) = (trimmed(path), trimmed(root));
    if !win {
        let rest = p.strip_prefix(r)?;
        if r.ends_with('/') {
            return Some(rest.trim_start_matches('/'));
        }
        return if rest.is_empty() {
            Some("")
        } else {
            rest.strip_prefix('/').map(|s| s.trim_start_matches('/'))
        };
    }
    if is_drive(r) != is_drive(p) || p.len() < r.len() {
        return None;
    }
    let (pb, rb) = (p.as_bytes(), r.as_bytes());
    let start = if is_drive(r) {
        if !pb[0].eq_ignore_ascii_case(&rb[0]) {
            return None;
        }
        1
    } else {
        0
    };
    let same = |a: u8, b: u8| a == b || (matches!(a, b'/' | b'\\') && matches!(b, b'/' | b'\\'));
    if !pb[start..rb.len()]
        .iter()
        .zip(&rb[start..])
        .all(|(&a, &b)| same(a, b))
    {
        return None;
    }
    let rest = &p[rb.len()..];
    if r.ends_with(['/', '\\']) {
        Some(rest.trim_start_matches(['/', '\\']))
    } else if rest.is_empty() {
        Some("")
    } else {
        rest.strip_prefix(['/', '\\'])
            .map(|s| s.trim_start_matches(['/', '\\']))
    }
}

/// Relative tail after `~/` or `~\` (`None` if not home-relative, `Some(None)` if empty or rooted).
pub fn home_tail(path: &str) -> Option<Option<&str>> {
    let rest = path
        .strip_prefix("~/")
        .or_else(|| path.strip_prefix(r"~\"))?;
    Some((!rest.is_empty() && !rest.starts_with(['/', '\\'])).then_some(rest))
}

/// `path` with `/` separators when its spelling is Windows.
pub fn slashed(path: &str) -> String {
    if is_windows(path) {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    }
}

/// Like [`inside`], converting `\` to `/` when `root` uses Windows syntax.
pub fn inside_slashed(path: &str, root: &str) -> Option<String> {
    let rel = inside(path, root)?;
    Some(if is_windows(root) {
        rel.replace('\\', "/")
    } else {
        rel.to_owned()
    })
}

fn root_len(path: &str) -> usize {
    if path.starts_with('/') {
        1
    } else if is_drive(path) {
        3
    } else if let Some(rest) = path.strip_prefix(r"\\") {
        let mut parts = rest.split(['\\', '/']);
        if let (Some(host), Some(share)) = (parts.next(), parts.next())
            && !host.is_empty()
            && !share.is_empty()
        {
            2 + host.len() + 1 + share.len()
        } else {
            path.len()
        }
    } else {
        0
    }
}

fn split(path: &str) -> (&str, &str) {
    let p = trimmed(path);
    let min = root_len(p);
    if p.len() == min {
        return ("", "");
    }
    let tail = &p[min..];
    let sep = if is_windows(p) {
        tail.rfind(['/', '\\'])
    } else {
        tail.rfind('/')
    };
    match sep {
        Some(i) => (trimmed(&p[..min + i]), &tail[i + 1..]),
        None => (&p[..min], tail),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_unix_windows_drive_unc_and_unix_backslashes() {
        for (path, win, abs) in [
            ("/", false, true),
            ("/work/app", false, true),
            (r"/work/a\b", false, true),
            (r"C:\", true, true),
            ("c:/work/app", true, true),
            (r"C:\work\app", true, true),
            (r"\\host\share\app", true, true),
            ("src/main.rs", false, false),
            (r"a\b.txt", false, false),
            ("C:", false, false),
            ("", false, false),
        ] {
            assert_eq!((is_windows(path), is_absolute(path)), (win, abs), "{path}");
        }
    }

    #[test]
    fn trims_splits_joins_and_checks_containment_by_path_spelling() {
        for (path, want_trim, want_dir, want_base) in [
            ("/", "/", "", ""),
            ("/a/", "/a", "/", "a"),
            ("/work/docs/a.md", "/work/docs/a.md", "/work/docs", "a.md"),
            (r"/work/a\b", r"/work/a\b", "/work", r"a\b"),
            (r"/work/a\", r"/work/a\", "/work", r"a\"),
            (r"C:\", r"C:\", "", ""),
            (r"C:\\", r"C:\", "", ""),
            (r"C:\a\", r"C:\a", r"C:\", "a"),
            ("C:/work/a.md", "C:/work/a.md", "C:/work", "a.md"),
            (r"\\host\share\", r"\\host\share", "", ""),
            (
                r"\\host\share\app\",
                r"\\host\share\app",
                r"\\host\share",
                "app",
            ),
            ("src/lib/a.ts", "src/lib/a.ts", "src/lib", "a.ts"),
            ("a.ts", "a.ts", "", "a.ts"),
        ] {
            assert_eq!(trimmed(path), want_trim, "trimmed({path})");
            assert_eq!(dir_name(path), want_dir, "dir_name({path})");
            assert_eq!(base_name(path), want_base, "base_name({path})");
        }

        for (root, rel, want) in [
            ("/", "a/b.txt", "/a/b.txt"),
            (r"/work/a\b", "c/d", r"/work/a\b/c/d"),
            (r"C:\", "a/b.txt", r"C:\a\b.txt"),
            ("C:/work", r"a\b.txt", "C:/work/a/b.txt"),
            (r"C:\work\", "a/b.txt", r"C:\work\a\b.txt"),
            (r"\\host\share", "a/b.txt", r"\\host\share\a\b.txt"),
            (r"C:\repo", "", r"C:\repo"),
        ] {
            assert_eq!(join(root, rel), want, "join({root}, {rel})");
        }

        for (path, root, want) in [
            ("/ws/api/src/main.rs", "/ws/api", Some("src/main.rs")),
            ("/ws/api", "/ws/api", Some("")),
            ("/ws/api-v2/src/main.rs", "/ws/api", None),
            ("/a/b", "/", Some("a/b")),
            (r"/work/a\b", "/work/a", None),
            (r"C:\ws\api\src\main.rs", r"C:\ws\api", Some(r"src\main.rs")),
            ("c:/ws/api/src/main.rs", r"C:\ws\api\", Some("src/main.rs")),
            (r"C:\ws\api-v2\a", r"C:\ws\api", None),
            (r"C:\a", r"C:\", Some("a")),
            (r"\\host\share\app\a.rs", r"\\host\share\app", Some("a.rs")),
            (r"\\host\share2\a.rs", r"\\host\share", None),
            ("group/web/shared.txt", "group/web", Some("shared.txt")),
            ("/ws/api", "", None),
        ] {
            assert_eq!(inside(path, root), want, "inside({path}, {root})");
        }
        for (path, root, want) in [
            ("/ws/api/src/main.rs", "/ws/api", Some("src/main.rs")),
            (r"/work/a\b/c", "/work", Some(r"a\b/c")),
            (r"C:\ws\api\src\main.rs", r"C:\ws\api", Some("src/main.rs")),
            (r"\\host\share\a\b.rs", r"\\host\share", Some("a/b.rs")),
        ] {
            assert_eq!(
                inside_slashed(path, root).as_deref(),
                want,
                "inside_slashed({path}, {root})"
            );
        }

        assert_eq!(slashed(r"C:\data\trees\tasks"), "C:/data/trees/tasks");
        assert_eq!(slashed(r"/work/a\b"), r"/work/a\b");

        for (path, want) in [
            ("~/notes.md", Some(Some("notes.md"))),
            (r"~\notes.md", Some(Some("notes.md"))),
            ("~/", Some(None)),
            ("~//etc/passwd", Some(None)),
            (r"~\\server\share", Some(None)),
            ("~user/notes.md", None),
            ("/tmp/a", None),
        ] {
            assert_eq!(home_tail(path), want, "home_tail({path})");
        }
    }
}
