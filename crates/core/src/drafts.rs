//! Unsaved file edits kept across an unprompted quit, one JSON file per path under `data/drafts/`.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::Result;
use crate::os;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    pub text: String,
    /// What was on disk when the edit started, so an external change meanwhile still shows.
    pub base: String,
}

fn normalize(path: &Path) -> PathBuf {
    if let Ok(p) = os::canonical(path) {
        return p;
    }
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
        && let Ok(parent) = os::canonical(parent)
    {
        return parent.join(name);
    }
    path.to_path_buf()
}

fn slot(data_dir: &Path, path: &Path) -> PathBuf {
    let key = hex::encode(Sha256::digest(normalize(path).to_string_lossy().as_bytes()));
    data_dir.join("drafts").join(format!("{key}.json"))
}

pub fn load(data_dir: &Path, path: &Path) -> Option<Draft> {
    let bytes = fs::read(slot(data_dir, path)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub fn save(data_dir: &Path, path: &Path, draft: &Draft) -> Result<()> {
    let file = slot(data_dir, path);
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec(draft)?)?;
    fs::rename(tmp, file)?;
    Ok(())
}

pub fn remove(data_dir: &Path, path: &Path) {
    let _ = fs::remove_file(slot(data_dir, path));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_loads_overwrites_and_removes_a_draft() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let file = dir.path().join("notes.txt");
        fs::write(&file, "orig").unwrap();

        assert_eq!(load(&data, &file), None);

        let first = Draft {
            text: "edited".into(),
            base: "orig".into(),
        };
        save(&data, &file, &first).unwrap();
        assert_eq!(load(&data, &file), Some(first));

        let second = Draft {
            text: "edited again".into(),
            base: "orig".into(),
        };
        save(&data, &file, &second).unwrap();
        assert_eq!(load(&data, &file), Some(second));

        remove(&data, &file);
        assert_eq!(load(&data, &file), None);
        remove(&data, &file);
    }

    #[test]
    fn matches_a_draft_even_after_the_file_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let file = dir.path().join("gone.txt");
        fs::write(&file, "orig").unwrap();
        let draft = Draft {
            text: "kept".into(),
            base: "orig".into(),
        };
        save(&data, &file, &draft).unwrap();
        fs::remove_file(&file).unwrap();
        assert_eq!(load(&data, &file), Some(draft));
    }

    #[test]
    fn ignores_a_corrupt_draft_file() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let file = dir.path().join("bad.txt");
        fs::write(&file, "orig").unwrap();
        let path = slot(&data, &file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{not json").unwrap();
        assert_eq!(load(&data, &file), None);
    }
}
