//! Filesystem I/O for user and plugin theme files.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// When each user theme file last changed and what it held.
pub type Stamp = Vec<(PathBuf, Option<SystemTime>, u64, Option<[u8; 32]>)>;

pub struct ThemeFile {
    pub path: PathBuf,
    pub own: bool,
    pub text: std::result::Result<String, String>,
}

/// Scans `dir` for `.json` theme files and records their timestamps, sizes and hashes.
pub fn stamp(dir: &Path) -> Stamp {
    let mut files: Stamp = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .map(|p| {
            let m = p.metadata().ok();
            let len = m.as_ref().map_or(0, |m| m.len());
            let hash = fs::read(&p).ok().map(crate::hash::sha256);
            (p, m.and_then(|m| m.modified().ok()), len, hash)
        })
        .collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

/// Reads one theme file from disk, noting whether it lives in `dir`.
pub fn read_file(dir: &Path, path: &Path) -> ThemeFile {
    ThemeFile {
        own: path.parent() == Some(dir),
        path: path.to_path_buf(),
        text: fs::read_to_string(path).map_err(|e| e.to_string()),
    }
}

/// Reads every plugin and user theme file from disk in load order.
pub fn read_files(user: &Stamp, plugins: &[PathBuf]) -> Vec<ThemeFile> {
    plugins
        .iter()
        .map(|p| (p, false))
        .chain(user.iter().map(|(p, ..)| (p, true)))
        .map(|(path, own)| ThemeFile {
            path: path.clone(),
            own,
            text: fs::read_to_string(path).map_err(|e| e.to_string()),
        })
        .collect()
}

/// Ensures `dir` exists and writes `my-theme.json` with `template` when empty.
pub fn seed(dir: &Path, template: &str) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    if stamp(dir).is_empty() {
        fs::write(dir.join("my-theme.json"), template)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_reads_and_seeds_theme_files() {
        let dir = tempfile::tempdir().unwrap();
        let themes = dir.path().join("themes");
        seed(&themes, r#"{"name": "My theme"}"#).unwrap();
        let seeded = themes.join("my-theme.json");
        assert_eq!(
            fs::read_to_string(&seeded).unwrap(),
            r#"{"name": "My theme"}"#
        );

        fs::write(&seeded, "{}").unwrap();
        seed(&themes, "ignored").unwrap();
        assert_eq!(fs::read_to_string(&seeded).unwrap(), "{}");

        fs::write(themes.join("notes.txt"), "skip").unwrap();
        let plugin = dir.path().join("plugin.json");
        fs::write(&plugin, r#"{"name": "Plug"}"#).unwrap();

        let st = stamp(&themes);
        assert_eq!(st.len(), 1);
        assert_eq!(st[0].0, seeded);

        let files = read_files(&st, std::slice::from_ref(&plugin));
        assert_eq!(files.len(), 2);
        assert!(!files[0].own);
        assert_eq!(files[0].path, plugin);
        assert_eq!(files[0].text.as_deref(), Ok(r#"{"name": "Plug"}"#));
        assert!(files[1].own);
        assert_eq!(files[1].path, seeded);
        assert_eq!(files[1].text.as_deref(), Ok("{}"));
    }

    #[test]
    fn stamp_notices_same_length_edit_with_same_mtime() {
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let themes = dir.path().join("themes");
        fs::create_dir_all(&themes).unwrap();
        let path = themes.join("mine.json");
        let first = r##"{"name": "Mine", "dark": {"primary": "#ff0000"}}"##;
        let second = r##"{"name": "Mine", "dark": {"primary": "#00ff00"}}"##;
        assert_eq!(first.len(), second.len());

        fs::write(&path, first).unwrap();
        let mtime = fs::metadata(&path).unwrap().modified().unwrap();
        let before = stamp(&themes);

        let mut file = fs::File::create(&path).unwrap();
        file.write_all(second.as_bytes()).unwrap();
        file.set_modified(mtime).unwrap();
        drop(file);

        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), mtime);
        assert_ne!(stamp(&themes), before);
    }
}
