mod links;
mod paths;
mod status;

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use detached_core::types::RepoInfo;

pub use detached_core::os::now;
pub use kit::fuzzy;
pub use links::{open_link, open_link_as};
pub use paths::{base_name, checkout_path, copy_path, dir_name};
pub use status::{Status, letter, status_of, tone};

/// The first line, cut to fit a tab.
pub fn first_line(text: &str) -> String {
    clip(text.lines().next().unwrap_or_default(), 24)
}

pub(crate) fn clip(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((i, _)) => format!("{}…", text[..i].trim_end()),
        None => text.to_owned(),
    }
}

/// The last segment of a disk path, which may use `\` on Windows.
pub fn folder_name(p: &str) -> &str {
    p.split(['/', '\\']).rfind(|s| !s.is_empty()).unwrap_or(p)
}

/// By path, not `RepoInfo::folder`: a repo listed once may sit in folders of several workspaces.
pub fn in_folder(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '\\']))
}

/// Normalizes trailing separators and replaces a matching `home` prefix with `~`.
pub(crate) fn shorten_path(path: &str, home: Option<&Path>) -> String {
    let home = home.map(|p| p.to_string_lossy());
    short_path_with_home(path, None, home.as_deref())
}

pub fn shorten_home(path: &str) -> String {
    shorten_path(path, std::env::home_dir().as_deref())
}

/// Counts `(main_repos, worktrees)` in a workspace's listing.
pub(crate) fn repo_counts(repos: &[RepoInfo]) -> (usize, usize) {
    let main = repos.iter().filter(|r| r.worktree_of.is_none()).count();
    (main, repos.len() - main)
}

pub(crate) use kit::fmt::count as count_label;

/// Unix seconds as local "Nov 4, 2026, 3:05 PM".
pub fn when(t: i64) -> String {
    let tm = detached_core::os::local(t);
    stamp(
        tm.tm_year + 1900,
        tm.tm_mon,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
    )
}

/// Unix seconds as "3:05 PM", with the date when it is not today's.
pub fn at(t: i64, now: i64) -> String {
    let said = when(t);
    let today = when(now);
    let day = |s: &str| s.rsplit_once(", ").map(|(day, _)| day.to_owned());
    match said.rsplit_once(", ") {
        Some((_, time)) if day(&said) == day(&today) => time.into(),
        _ => said,
    }
}

/// "now", "5m", "3h" or "12d"; None from 30 days on.
fn short(s: i64) -> Option<String> {
    let m = s / 60;
    Some(match m {
        ..1 => "now".into(),
        1..60 => format!("{m}m"),
        60..1440 => format!("{}h", m / 60),
        1440..43_200 => format!("{}d", m / 1440),
        _ => return None,
    })
}

/// A span of seconds, coarse: "13 min", "2 h 5 min", "3 d 4 h".
pub fn span(s: i64) -> String {
    let m = s / 60;
    match m {
        ..1 => "under a minute".into(),
        1..60 => format!("{m} min"),
        60..1440 => format!("{} h {} min", m / 60, m % 60),
        _ => format!("{} d {} h", m / 1440, m % 1440 / 60),
    }
}

/// `short` before `now`, else the date; empty when `t <= 0`.
pub fn ago(t: i64, now: i64) -> String {
    if t <= 0 {
        return String::new();
    }
    short(now - t).unwrap_or_else(|| {
        when(t)
            .rsplit_once(", ")
            .map_or_else(String::new, |d| d.0.into())
    })
}

/// `ago` in a sentence: "3d ago", "just now", or the bare date; empty when `t <= 0`.
pub fn ago_text(t: i64, now: i64) -> String {
    if t <= 0 {
        return String::new();
    }
    match short(now - t) {
        Some(a) if a == "now" => "just now".into(),
        Some(a) => format!("{a} ago"),
        None => ago(t, now),
    }
}

/// `short` for a slot too narrow for a date: months from 30 days on.
pub fn age(s: i64) -> String {
    short(s).unwrap_or_else(|| format!("{}mo", s / 2_592_000))
}

fn stamp(year: i32, month: i32, day: i32, hour: i32, min: i32) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month = MONTHS[month.clamp(0, 11) as usize];
    let (h12, pm) = ((hour + 11) % 12 + 1, hour >= 12);
    let ampm = if pm { "PM" } else { "AM" };
    format!("{month} {day}, {year}, {h12}:{min:02} {ampm}")
}

/// Displays a path relative to `checkout`, else `~/…` under home, else absolute; never `..`.
pub fn short_path(path: &str, checkout: Option<&str>) -> String {
    let home = std::env::home_dir().map(|p| p.display().to_string());
    short_path_with_home(path, checkout, home.as_deref())
}

pub(crate) fn short_path_with_home(
    path: &str,
    checkout: Option<&str>,
    home: Option<&str>,
) -> String {
    let raw = path.trim();
    if raw.is_empty() {
        return String::new();
    }
    let home_path = home.filter(|s| !s.is_empty()).map(parse_norm_abs);
    let checkout_path = checkout.filter(|s| !s.is_empty()).map(parse_norm_abs);
    if raw == "~" || raw.starts_with("~/") || raw.starts_with(r"~\") {
        let rest = raw.get(2..).unwrap_or_default();
        if let Some(h) = home_path.as_deref() {
            let expanded = h.join(to_path(rest));
            let (_, norm) = normalize_path(&expanded, true);
            return format_abs(&norm, false, checkout_path.as_deref(), Some(h), false);
        }
        let (_, norm) = normalize_path(&to_path(rest), false);
        let tail = join_components(&norm, false, false);
        return if tail.is_empty() {
            "~".into()
        } else {
            format!("~/{tail}")
        };
    }

    let win = is_windows_style(raw);
    let unc = raw.starts_with(r"\\");
    let parsed = to_path(raw);
    let abs = is_abs_path(&parsed, raw);
    let (up, tail) = normalize_path(&parsed, abs);
    if abs {
        return format_abs(
            &tail,
            win,
            checkout_path.as_deref(),
            home_path.as_deref(),
            unc,
        );
    }
    if up == 0 {
        let out = join_components(&tail, false, false);
        return if out.is_empty() { ".".into() } else { out };
    }
    if let Some(c) = checkout_path.as_deref()
        && let Some(rel) = match_checkout_ancestor(&tail, up, c, home_path.as_deref())
    {
        return rel;
    }
    if let Some(h) = home_path.as_deref() {
        let root = root_of(h);
        if h != root {
            let cand = root.join(&tail);
            if cand.strip_prefix(h).is_ok() {
                return format_abs(&cand, win, checkout_path.as_deref(), Some(h), false);
            }
        }
    }
    if let Some(c) = checkout_path.as_deref() {
        let resolved = resolve_up(c, up, &tail);
        return format_abs(&resolved, win, Some(c), home_path.as_deref(), false);
    }
    join_components(&tail, false, false)
}

/// Middle-elides a long path via `Path::components()` so the file name stays visible.
pub fn elide_path(path: &str, max_chars: usize) -> String {
    if max_chars == 0 || path.chars().count() <= max_chars {
        return path.to_owned();
    }
    let win = is_windows_style(path);
    let sep = if win { '\\' } else { '/' };
    let parts = display_segments(path, sep);
    if parts.len() >= 2 {
        let first = &parts[0];
        let last = &parts[parts.len() - 1];
        let mut tail = vec![last.as_str()];
        let candidate = |tail: &[&str]| {
            let mut s = String::new();
            s.push_str(first);
            if !first.ends_with(sep) {
                s.push(sep);
            }
            s.push('…');
            s.push(sep);
            for (i, seg) in tail.iter().rev().enumerate() {
                if i > 0 {
                    s.push(sep);
                }
                s.push_str(seg);
            }
            s
        };
        if candidate(&tail).chars().count() <= max_chars {
            for seg in parts[1..parts.len() - 1].iter().rev() {
                tail.push(seg.as_str());
                if candidate(&tail).chars().count() > max_chars {
                    tail.pop();
                    break;
                }
            }
            return candidate(&tail);
        }
        let short_tail = format!("…{sep}{last}");
        if short_tail.chars().count() <= max_chars {
            return short_tail;
        }
    }
    let keep = max_chars.saturating_sub(1);
    let start = path
        .char_indices()
        .rev()
        .nth(keep.saturating_sub(1))
        .map_or(0, |(i, _)| i);
    if keep == 0 {
        "…".into()
    } else {
        format!("…{}", &path[start..])
    }
}

/// Shortens (and optionally middle-elides) paths inside a tool, step or status line.
pub fn short_text_paths(text: &str, checkout: Option<&str>, max_chars: Option<usize>) -> String {
    let home = std::env::home_dir().map(|p| p.display().to_string());
    short_text_paths_with_home(text, checkout, home.as_deref(), max_chars)
}

pub(crate) fn short_text_paths_with_home(
    text: &str,
    checkout: Option<&str>,
    home: Option<&str>,
    max_chars: Option<usize>,
) -> String {
    let fmt_paths = |s: &str, budget: Option<usize>| -> Option<String> {
        let s = s.trim();
        if s.contains(", ") && s.split(", ").all(looks_like_path) {
            let items: Vec<String> = s
                .split(", ")
                .map(|p| short_path_with_home(p, checkout, home))
                .collect();
            let joined = items.join(", ");
            if let Some(max) = budget
                && joined.chars().count() > max
            {
                let per =
                    (max.saturating_sub(2 * (items.len().saturating_sub(1))) / items.len()).max(12);
                return Some(
                    items
                        .iter()
                        .map(|p| elide_path(p, per))
                        .collect::<Vec<_>>()
                        .join(", "),
                );
            }
            return Some(joined);
        }
        if looks_like_path(s) {
            let short = short_path_with_home(s, checkout, home);
            return Some(match budget {
                Some(max) => elide_path(&short, max),
                None => short,
            });
        }
        None
    };
    let fmt_segment = |seg: &str| {
        let trimmed = seg.trim();
        if let Some(formatted) = fmt_paths(trimmed, max_chars) {
            return formatted;
        }
        if let Some((verb, rest)) = trimmed.split_once(' ')
            && !verb.is_empty()
            && verb != "Run"
            && !looks_like_path(verb)
        {
            let budget = max_chars.map(|m| m.saturating_sub(verb.chars().count() + 1).max(8));
            if let Some(formatted) = fmt_paths(rest, budget) {
                return format!("{verb} {formatted}");
            }
        }
        seg.to_owned()
    };
    if text.contains(" · ") {
        text.split(" · ")
            .map(fmt_segment)
            .collect::<Vec<_>>()
            .join(" · ")
    } else {
        fmt_segment(text)
    }
}

fn looks_like_path(s: &str) -> bool {
    let s = s.trim();
    if s.is_empty()
        || s.contains('\n')
        || s.starts_with("http://")
        || s.starts_with("https://")
        || s.starts_with("file://")
    {
        return false;
    }
    let prefixed = s.starts_with('/')
        || s.starts_with("~/")
        || s.starts_with(r"~\")
        || s.starts_with("../")
        || s.starts_with(r"..\")
        || s.starts_with("./")
        || s.starts_with(r".\")
        || s.starts_with(r"\\")
        || has_drive_prefix(s);
    if prefixed {
        return !s.contains(" --");
    }
    (s.contains('/') || s.contains('\\'))
        && !s.chars().any(char::is_whitespace)
        && !s.chars().all(|c| c.is_ascii_digit() || c == '/')
}

fn has_drive_prefix(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/')
}

fn is_drive(s: &OsStr) -> bool {
    let Some(s) = s.to_str() else {
        return false;
    };
    let b = s.as_bytes();
    b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

fn is_windows_style(s: &str) -> bool {
    has_drive_prefix(s) || s.starts_with(r"\\") || (s.contains('\\') && !s.contains('/'))
}

fn to_path(s: &str) -> PathBuf {
    if std::path::MAIN_SEPARATOR == '/' && s.contains('\\') {
        PathBuf::from(s.replace('\\', "/"))
    } else {
        PathBuf::from(s)
    }
}

fn is_abs_path(parsed: &Path, raw: &str) -> bool {
    parsed.is_absolute() || parsed.has_root() || has_drive_prefix(raw)
}

fn parse_norm_abs(s: &str) -> PathBuf {
    let parsed = to_path(s);
    let abs = is_abs_path(&parsed, s);
    normalize_path(&parsed, abs).1
}

fn normalize_path(path: &Path, abs: bool) -> (usize, PathBuf) {
    let mut up = 0usize;
    let mut parts: Vec<Component<'_>> = Vec::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::Prefix(_) | Component::RootDir => parts.push(c),
            Component::Normal(_) => parts.push(c),
            Component::ParentDir => {
                let min_len = usize::from(
                    abs && matches!(parts.first(), Some(Component::Normal(s)) if is_drive(s)),
                );
                if parts.len() > min_len && matches!(parts.last(), Some(Component::Normal(_))) {
                    parts.pop();
                } else if !abs {
                    up += 1;
                }
            }
        }
    }
    let out = parts.into_iter().collect();
    (up, out)
}

fn match_checkout_ancestor(
    tail: &Path,
    up: usize,
    checkout: &Path,
    home: Option<&Path>,
) -> Option<String> {
    for (idx, anc) in checkout.ancestors().skip(1).enumerate() {
        if anc.as_os_str().is_empty() {
            continue;
        }
        let depth_diff = idx + 1;
        let cand = anc.join(tail);
        if let Ok(rel) = cand.strip_prefix(checkout)
            && !rel.as_os_str().is_empty()
        {
            let is_root = anc.parent().is_none()
                || (anc.components().count() == 1
                    && matches!(anc.components().next(), Some(Component::Normal(s)) if is_drive(s)));
            if depth_diff == up || depth_diff >= 2 || home == Some(anc) || is_root {
                return Some(join_components(rel, false, false));
            }
        }
    }
    None
}

fn resolve_up(base: &Path, up: usize, tail: &Path) -> PathBuf {
    let mut parts: Vec<Component<'_>> = base.components().collect();
    let min_len = usize::from(matches!(parts.first(), Some(Component::Normal(s)) if is_drive(s)));
    for _ in 0..up {
        if parts.len() > min_len && matches!(parts.last(), Some(Component::Normal(_))) {
            parts.pop();
        }
    }
    let mut out: PathBuf = parts.into_iter().collect();
    for c in tail.components() {
        if let Component::Normal(s) = c {
            out.push(s);
        }
    }
    out
}

fn root_of(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::Prefix(_) | Component::RootDir => out.push(c.as_os_str()),
            Component::Normal(s) if out.as_os_str().is_empty() && is_drive(s) => out.push(s),
            _ => break,
        }
    }
    out
}

fn format_abs(
    abs: &Path,
    win: bool,
    checkout: Option<&Path>,
    home: Option<&Path>,
    unc: bool,
) -> String {
    if let Some(c) = checkout
        && let Ok(rel) = abs.strip_prefix(c)
        && !rel.as_os_str().is_empty()
    {
        return join_components(rel, false, false);
    }
    if let Some(h) = home
        && let Ok(rel) = abs.strip_prefix(h)
    {
        let s = join_components(rel, false, false);
        return if s.is_empty() {
            "~".into()
        } else {
            format!("~/{s}")
        };
    }
    join_components(abs, win, unc)
}

fn split_components(path: &Path, sep: char, unc: bool) -> (String, Vec<String>) {
    let mut prefix = String::new();
    let mut segs = Vec::new();
    for c in path.components() {
        match c {
            Component::Prefix(p) => prefix.push_str(&p.as_os_str().to_string_lossy()),
            Component::RootDir => {
                if !prefix.ends_with(sep) {
                    prefix.push(sep);
                }
            }
            Component::Normal(s) => {
                if segs.is_empty() && prefix.is_empty() && is_drive(s) {
                    prefix.push_str(&s.to_string_lossy());
                    prefix.push(sep);
                } else {
                    segs.push(s.to_string_lossy().into_owned());
                }
            }
            Component::CurDir | Component::ParentDir => {}
        }
    }
    if unc && !prefix.starts_with(r"\\") {
        prefix.insert(0, '\\');
    }
    (prefix, segs)
}

fn join_components(path: &Path, win: bool, unc: bool) -> String {
    let sep = if win { '\\' } else { '/' };
    let (mut out, segs) = split_components(path, sep, unc);
    for seg in segs {
        if !out.is_empty() && !out.ends_with(sep) {
            out.push(sep);
        }
        out.push_str(&seg);
    }
    out
}

fn display_segments(path: &str, sep: char) -> Vec<String> {
    let (prefix, mut segs) = split_components(&to_path(path), sep, path.starts_with(r"\\"));
    if !prefix.is_empty()
        && let Some(first) = segs.first_mut()
    {
        *first = if prefix.ends_with(sep) {
            format!("{prefix}{first}")
        } else {
            format!("{prefix}{sep}{first}")
        };
    }
    segs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_paths() {
        assert_eq!(folder_name("/Users/me/dev/"), "dev");
        assert!(in_folder("/dev/a", "/dev/a"));
        assert!(in_folder("/dev/a/b", "/dev/a"));
        assert!(!in_folder("/dev/ab", "/dev/a"));
        assert_eq!(folder_name(r"C:\Users\me\dev\"), "dev");
        assert!(in_folder(r"C:\dev\a\b", r"C:\dev\a"));
        assert!(!in_folder(r"C:\dev\ab", r"C:\dev\a"));
        assert!(in_folder("/a", "/".trim_end_matches(['/', '\\'])));
        assert!(in_folder(
            r"C:\dev\a",
            r"C:\dev\".trim_end_matches(['/', '\\'])
        ));
        assert!(in_folder(
            "/a//b/repo",
            "/a//b/".trim_end_matches(['/', '\\'])
        ));
    }

    #[test]
    fn shortens_paths_and_counts_repos_separately_from_worktrees() {
        let home = Some(Path::new("/Users/me"));
        let short = |p: &str, home| shorten_path(p, home).replace('\\', "/");
        assert_eq!(
            short("/Users/me/dev/work/typescript/", home),
            "~/dev/work/typescript"
        );
        assert_eq!(short("/Users/me", home), "~");
        assert_eq!(short("/Users/me2/dev", home), "/Users/me2/dev");
        assert_eq!(short("/srv/app/", None), "/srv/app");

        let info = |path: &str, worktree_of: Option<&str>| RepoInfo {
            path: path.into(),
            name: path.into(),
            folder: "/ws".into(),
            worktree_of: worktree_of.map(Into::into),
            read_only: false,
        };
        let list = [
            info("/ws/a", None),
            info("/ws/b/c", None),
            info("/wt/a-1", Some("/ws/a")),
            info("/wt/b-1", Some("/ws/b/c")),
            info("/wt/b-2", Some("/ws/b/c")),
        ];
        assert_eq!(repo_counts(&list), (2, 3));
        assert_eq!(count_label(1, "repo", "repos"), "1 repo");
        assert_eq!(count_label(2, "repo", "repos"), "2 repos");
    }

    #[test]
    fn formats_times() {
        assert_eq!(stamp(2026, 10, 4, 15, 5), "Nov 4, 2026, 3:05 PM");
        assert_eq!(stamp(2026, 0, 1, 0, 30), "Jan 1, 2026, 12:30 AM");
        assert_eq!(stamp(2026, 0, 1, 12, 0), "Jan 1, 2026, 12:00 PM");
        assert!(when(0).contains("19"));
    }

    #[test]
    fn counts_minutes_hours_and_days_then_shows_the_date() {
        let now = 1_800_000_000;
        let got = [10, 90, 7200, 12 * 86400, 31 * 86400].map(|s| ago(now - s, now));
        assert_eq!(got[..4], ["now", "1m", "2h", "12d"]);
        assert_eq!(age(12 * 86400), "12d");
        assert_eq!(age(65 * 86400), "2mo");
        assert_eq!(ago_text(now - 10, now), "just now");
        assert!(got[4].ends_with(", 2026"), "{}", got[4]);
        assert_eq!(ago_text(now - 7200, now), "2h ago");
        assert_eq!(
            ago_text(now - 31 * 86400, now),
            got[4],
            "no ago after a date"
        );
        assert_eq!(ago(0, now), "");
        assert_eq!(ago(-10, now), "");
        assert_eq!(ago_text(0, now), "");
    }

    #[test]
    fn shortens_paths_inside_checkout_home_and_elsewhere_without_parent_chains() {
        let home = Some("/Users/me");
        let checkout = Some("/Users/me/dev/work/typescript/worktrees/console/web/feat/sick-leave");

        // Inside checkout (absolute and unrelated-base ../../.. chain).
        assert_eq!(
            short_path_with_home(
                "/Users/me/dev/work/typescript/worktrees/console/web/feat/sick-leave/docs/reviews/x.md",
                checkout,
                home,
            ),
            "docs/reviews/x.md"
        );
        assert_eq!(
            short_path_with_home(
                "../../../../../../../dev/work/typescript/worktrees/console/web/feat/sick-leave/docs/reviews/x.md",
                checkout,
                home,
            ),
            "docs/reviews/x.md"
        );
        assert_eq!(
            short_path_with_home(
                "../../../../../../../Users/me/dev/work/typescript/worktrees/console/web/feat/sick-leave/src/app.tsx",
                checkout,
                home,
            ),
            "src/app.tsx"
        );

        // Inside home, outside checkout.
        assert_eq!(
            short_path_with_home("/Users/me/notes/todo.md", checkout, home),
            "~/notes/todo.md"
        );
        assert_eq!(
            short_path_with_home("../other-branch/src/lib.rs", checkout, home),
            "~/dev/work/typescript/worktrees/console/web/feat/other-branch/src/lib.rs"
        );

        // Elsewhere (outside checkout and home): absolute, no `..`.
        assert_eq!(
            short_path_with_home("/etc/hosts", checkout, home),
            "/etc/hosts"
        );
        let climbed =
            short_path_with_home("../../../../../../../../../../etc/hosts", checkout, home);
        assert_eq!(climbed, "/etc/hosts");
        assert!(!climbed.contains(".."));

        // Windows-style paths through Path APIs.
        let win_home = Some(r"C:\Users\me");
        let win_checkout = Some(r"C:\Users\me\worktrees\web\feat");
        assert_eq!(
            short_path_with_home(
                r"C:\Users\me\worktrees\web\feat\docs\reviews\x.md",
                win_checkout,
                win_home,
            ),
            "docs/reviews/x.md"
        );
        assert_eq!(
            short_path_with_home(
                r"..\..\..\..\Users\me\worktrees\web\feat\src\main.rs",
                win_checkout,
                win_home,
            ),
            "src/main.rs"
        );
        assert_eq!(
            short_path_with_home(r"C:\Users\me\notes\plan.md", win_checkout, win_home),
            "~/notes/plan.md"
        );
        assert_eq!(
            short_path_with_home(r"D:\Shared\tools\check.exe", win_checkout, win_home),
            r"D:\Shared\tools\check.exe"
        );
        assert_eq!(
            short_path_with_home(r"\\files\share\tools\check.exe", win_checkout, win_home),
            r"\\files\share\tools\check.exe"
        );

        // Unrelated-base climb into home from a deeper checkout.
        assert_eq!(
            short_path_with_home("../../../../../Users/me/notes/todo.md", checkout, home),
            "~/notes/todo.md"
        );
        // Dot-relative paths stay "." instead of vanishing.
        assert_eq!(short_path_with_home("./", checkout, home), ".");
        assert_eq!(short_path_with_home(".", checkout, home), ".");
    }

    #[test]
    fn middle_elides_long_paths_keeping_file_name_and_leaves_commands_alone() {
        let long = "packages/console/web/src/features/sick-leave/SickLeaveFormModal.tsx";
        let elided = elide_path(long, 42);
        assert!(elided.chars().count() <= 42, "{elided}");
        assert!(elided.ends_with("SickLeaveFormModal.tsx"), "{elided}");
        assert!(elided.contains('…'), "{elided}");

        let huge_name = "a/b/SuperLongComponentFileNameThatExceedsBudget.tsx";
        let tail = elide_path(huge_name, 24);
        assert!(tail.chars().count() <= 24, "{tail}");
        assert!(tail.ends_with("Budget.tsx"), "{tail}");
        assert!(tail.starts_with('…'), "{tail}");

        let home = Some("/Users/me");
        let checkout = Some("/Users/me/dev/work/typescript/worktrees/console/web/feat/sick-leave");
        assert_eq!(
            short_text_paths_with_home(
                "File ../../../../../../../dev/work/typescript/worktrees/console/web/feat/sick-leave/docs/reviews/x.md",
                checkout,
                home,
                Some(48),
            ),
            "File docs/reviews/x.md"
        );
        assert_eq!(
            short_text_paths_with_home(
                "File ../../../../../../../dev/work/typescript/worktrees/console/web/feat/sick-leave/a.rs, ../../../../../../../dev/work/typescript/worktrees/console/web/feat/sick-leave/b.rs",
                checkout,
                home,
                Some(48),
            ),
            "File a.rs, b.rs"
        );
        assert_eq!(
            short_text_paths_with_home("List ./", checkout, home, Some(48)),
            "List ."
        );
        assert_eq!(
            short_text_paths_with_home("Run cargo test --workspace", checkout, home, Some(48)),
            "Run cargo test --workspace"
        );
        assert_eq!(
            short_text_paths_with_home("Edit notes.txt", checkout, home, Some(48)),
            "Edit notes.txt"
        );
    }
}
