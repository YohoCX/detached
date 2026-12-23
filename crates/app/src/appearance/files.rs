//! The themes that can be chosen: the kit's, the user's files and the plugins'.

use std::path::{Path, PathBuf};

use detached_core::themes::ThemeFile;
use kit::theme::file::{self, File};
use serde_json::Value;

pub(super) struct Found {
    pub file: File,
    /// Where it is read from, unless it is the kit's.
    pub path: Option<PathBuf>,
}

/// The names of all, the kit's first, and theme `name` or why it cannot be had. `last` is the file
/// it was read from before: when that no longer parses, that is why.
pub(super) fn find(
    files: &[ThemeFile],
    name: &str,
    last: Option<&Path>,
) -> (Vec<String>, Result<Found, String>) {
    let mut names: Vec<String> = file::names().map(String::from).collect();
    let bundled = file::bundled(name);
    let (mut own, mut broken) = (None, None);
    for f in files {
        let stem = f.path.file_stem().unwrap_or_default().to_string_lossy();
        let said = match f.own {
            true => format!(
                "themes/{}",
                f.path.file_name().unwrap_or_default().to_string_lossy()
            ),
            false => f.path.display().to_string(),
        };
        let text = f.text.as_deref().map_err(String::clone);
        let json = text.and_then(|t| serde_json::from_str::<Value>(t).map_err(|e| e.to_string()));
        match json {
            Ok(json) => {
                let called = json["name"].as_str().unwrap_or(&stem).to_owned();
                // The user's files win over the kit's themes, a plugin's do not.
                if called == name && (f.own || own.is_none() && bundled.is_none()) {
                    own = Some((said, json, f.path.clone()));
                }
                if !names.contains(&called) {
                    names.push(called);
                }
            }
            Err(e) if stem == name || last == Some(f.path.as_path()) => {
                broken = Some(format!("{said}: {e}"));
            }
            Err(_) => {}
        }
    }
    let found = match (broken, own, bundled) {
        (Some(e), ..) => Err(e),
        (None, Some((said, json, path)), _) => match file::read(&json) {
            Ok(file) => Ok(Found {
                file,
                path: Some(path),
            }),
            Err(e) => Err(format!("{said}: {e}")),
        },
        (None, None, Some(file)) => Ok(Found {
            file: file.clone(),
            path: None,
        }),
        (None, None, None) => Err(format!("there is no theme named {name}")),
    };
    (names, found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, own: bool, text: &str) -> ThemeFile {
        ThemeFile {
            path: format!("/themes/{name}.json").into(),
            own,
            text: Ok(text.into()),
        }
    }

    #[test]
    fn the_users_files_win_over_the_kits_themes_and_those_over_plugins() {
        let classic = r##"{"name": "Classic", "light": {"primary": "#ff0000"}}"##;
        let pri = |own| {
            let (names, found) = find(&[file("classic", own, classic)], "Classic", None);
            assert_eq!(names.last().unwrap(), "Classic");
            found.ok().unwrap().file.light.colors.pri
        };
        let default = file::bundled(file::DEFAULT).unwrap().light.colors.pri;
        assert_eq!(pri(false), default);
        assert_ne!(pri(true), default);
    }

    #[test]
    fn a_theme_that_cannot_be_had_says_why() {
        let why = |files: &[ThemeFile], last| {
            let last: Option<&Path> = last;
            find(files, "Mine", last).1.err().unwrap()
        };
        assert_eq!(why(&[], None), "there is no theme named Mine");
        let broken = [file("other", true, "{ no")];
        assert_eq!(why(&broken, None), "there is no theme named Mine");
        let last = Path::new("/themes/other.json");
        assert!(why(&broken, Some(last)).starts_with("themes/other.json: "));
        let red = [file("mine", true, r#"{"name": "Mine", "dark": {"fg": 1}}"#)];
        let said = why(&red, None);
        assert_eq!(
            said,
            "themes/mine.json: dark.fg: 1 is not #rrggbb or #rrggbbaa"
        );
    }
}
