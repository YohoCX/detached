//! Unsaved edits kept while they are written, keyed by workspace and path.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::hash::sha256_hex;
use crate::os;

static DRAFTS: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    pub text: String,
    pub base: Option<String>,
}

#[derive(Clone)]
pub struct Key {
    scope: String,
    path: PathBuf,
    local: bool,
}

impl Key {
    pub fn new(scope: String, path: PathBuf, local: bool) -> Self {
        Self { scope, path, local }
    }

    /// The file under the path that finds its draft once its folder is gone.
    pub fn file(&self) -> PathBuf {
        match self.local {
            true => os::real(&self.path),
            false => self.path.clone(),
        }
    }

    fn slot(&self, data_dir: &Path) -> PathBuf {
        let key = format!("{}\0{}", self.scope, self.file().display());
        slot(data_dir, &key)
    }

    pub fn load(&self, data_dir: &Path) -> Option<Draft> {
        let _guard = DRAFTS.lock().unwrap_or_else(|e| e.into_inner());
        let file = self.slot(data_dir);
        if self.local && !file.exists() {
            let old = slot(data_dir, &self.file().to_string_lossy());
            let _ = fs::rename(old, &file);
        }
        read(&file)
    }

    pub fn save(&self, data_dir: &Path, draft: &Draft) -> Result<()> {
        let _guard = DRAFTS.lock().unwrap_or_else(|e| e.into_inner());
        let file = self.slot(data_dir);
        fs::create_dir_all(data_dir.join("drafts"))?;
        crate::store::atomic(&file, &serde_json::to_vec(draft)?)
    }

    pub fn remove(&self, data_dir: &Path) {
        let _guard = DRAFTS.lock().unwrap_or_else(|e| e.into_inner());
        let _ = fs::remove_file(self.slot(data_dir));
    }
}

fn read(file: &Path) -> Option<Draft> {
    serde_json::from_slice(&fs::read(file).ok()?).ok()
}

fn slot(data_dir: &Path, key: &str) -> PathBuf {
    let key = sha256_hex(key);
    data_dir.join("drafts").join(format!("{key}.json"))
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

        let key = Key::new("local".into(), file, true);
        assert_eq!(key.load(&data), None);

        let first = Draft {
            text: "edited".into(),
            base: Some("orig".into()),
        };
        key.save(&data, &first).unwrap();
        assert_eq!(key.load(&data), Some(first));

        let second = Draft {
            text: "edited again".into(),
            base: Some("orig".into()),
        };
        key.save(&data, &second).unwrap();
        assert_eq!(key.load(&data).as_ref(), Some(&second));

        key.remove(&data);
        assert_eq!(key.load(&data), None);
        key.remove(&data);
    }

    #[test]
    fn matches_a_draft_even_after_the_file_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let folder = dir.path().join("trees/topic");
        let file = folder.join("gone.txt");
        fs::create_dir_all(&folder).unwrap();
        fs::write(&file, "orig").unwrap();
        let key = Key::new("local".into(), file.clone(), true);
        let draft = Draft {
            text: "kept".into(),
            base: Some("orig".into()),
        };
        key.save(&data, &draft).unwrap();
        fs::remove_file(&file).unwrap();
        assert_eq!(key.load(&data).as_ref(), Some(&draft));
        fs::remove_dir_all(dir.path().join("trees")).unwrap();
        assert_eq!(key.load(&data), Some(draft));
    }

    #[test]
    fn claims_a_legacy_draft_locally_and_keeps_equal_host_paths_apart() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let file = dir.path().join("notes.txt");
        fs::write(&file, "local").unwrap();
        fs::create_dir_all(data.join("drafts")).unwrap();
        let old = slot(&data, &os::real(&file).to_string_lossy());
        fs::write(old, r#"{"text":"edited","base":"local"}"#).unwrap();

        let local = Key::new("local workspace".into(), file.clone(), true);
        let home = Key::new("home workspace".into(), file.clone(), false);
        let other = Key::new("home another workspace".into(), file, false);
        assert_eq!(home.load(&data), None);
        let legacy = local.load(&data).unwrap();
        assert_eq!(legacy.base.as_deref(), Some("local"));
        let remote = Draft {
            text: "host edits".into(),
            base: None,
        };
        home.save(&data, &remote).unwrap();
        assert_eq!(other.load(&data), None);
        assert_eq!(home.load(&data), Some(remote));
        home.remove(&data);
        assert_eq!(home.load(&data), None);
        assert_eq!(local.load(&data), Some(legacy));
    }

    #[test]
    fn ignores_a_corrupt_draft_file() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let file = dir.path().join("bad.txt");
        fs::write(&file, "orig").unwrap();
        let key = Key::new("local".into(), file, true);
        let path = key.slot(&data);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{not json").unwrap();
        assert_eq!(key.load(&data), None);
    }
}
