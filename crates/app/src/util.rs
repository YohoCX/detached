use std::path::{Path, PathBuf};

use detached_core::types::RepoInfo;

pub use ui::util::{Status, base_name, dir_name, fuzzy, letter, now, span, status_of};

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
    let norm: PathBuf = Path::new(path).components().collect();
    if let Some(home) = home
        && let Ok(rel) = norm.strip_prefix(home)
    {
        return if rel.as_os_str().is_empty() {
            "~".into()
        } else {
            Path::new("~").join(rel).to_string_lossy().into_owned()
        };
    }
    norm.to_string_lossy().into_owned()
}

pub fn shorten_home(path: &str) -> String {
    shorten_path(path, std::env::home_dir().as_deref())
}

/// Counts `(main_repos, worktrees)` in a workspace's listing.
pub(crate) fn repo_counts(repos: &[RepoInfo]) -> (usize, usize) {
    let main = repos.iter().filter(|r| r.worktree_of.is_none()).count();
    (main, repos.len() - main)
}

pub(crate) fn count_label(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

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

/// `short` before `now`, else the date.
pub fn ago(t: i64, now: i64) -> String {
    short(now - t).unwrap_or_else(|| {
        when(t)
            .rsplit_once(", ")
            .map_or_else(String::new, |d| d.0.into())
    })
}

/// `ago` in a sentence: "3d ago", "just now", or the bare date.
pub fn ago_text(t: i64, now: i64) -> String {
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
        assert_eq!(
            shorten_path("/Users/me/dev/work/typescript/", home),
            "~/dev/work/typescript"
        );
        assert_eq!(shorten_path("/Users/me", home), "~");
        assert_eq!(shorten_path("/Users/me2/dev", home), "/Users/me2/dev");
        assert_eq!(shorten_path("/srv/app/", None), "/srv/app");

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
    }
}
