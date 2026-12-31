use std::collections::BTreeMap;
use std::fs::{self, File};
use std::path::Path;

use semver::Version;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::Installed;
use crate::error::{Error, Result};
use crate::update;

#[cfg(any(test, feature = "testutil"))]
mod test_keys {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, OnceLock};

    static KEYS: OnceLock<Mutex<HashMap<PathBuf, String>>> = OnceLock::new();

    fn canonical(dir: &Path) -> PathBuf {
        dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf())
    }

    pub(super) fn remember(dir: &Path, key: &str) {
        KEYS.get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(canonical(dir), key.to_owned());
    }

    pub(super) fn get(dir: &Path) -> Option<String> {
        KEYS.get()?
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&canonical(dir))
            .cloned()
    }
}

const CATALOG: &str = "catalog.json";
const SIG: &str = "catalog.json.minisig";
const PREV_CATALOG: &str = "catalog.json.prev";
const PREV_SIG: &str = "catalog.json.minisig.prev";

fn read_pair(dir: &Path, json: &str, sig: &str, key: &str) -> Option<(Vec<u8>, Vec<u8>)> {
    let body = fs::read(dir.join(json)).ok()?;
    let signature = fs::read(dir.join(sig)).ok()?;
    update::verify(&body, &String::from_utf8_lossy(&signature), key).ok()?;
    Some((body, signature))
}

fn read_catalog<T: DeserializeOwned>(dir: &Path, json: &str, sig: &str, key: &str) -> Option<T> {
    let (body, _) = read_pair(dir, json, sig, key)?;
    serde_json::from_slice(&body).ok()
}

fn stage_file(dir: &Path, bytes: &[u8]) -> Result<tempfile::NamedTempFile> {
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    std::io::Write::write_all(&mut file, bytes)?;
    Ok(file)
}

/// Keeps a catalog and its signature in `dir`.
pub(crate) fn save(dir: &Path, key: &str, json: &[u8], signature: &[u8]) -> Result<()> {
    save_with(dir, key, json, signature, || Ok(()))
}

fn save_with(
    dir: &Path,
    key: &str,
    json: &[u8],
    signature: &[u8],
    between: impl FnOnce() -> Result<()>,
) -> Result<()> {
    fs::create_dir_all(dir)?;
    let _lock = crate::store::file_lock(&dir.join(".catalog.lock"))?;
    if let Some((old_json, old_sig)) = read_pair(dir, CATALOG, SIG, key) {
        crate::store::atomic(&dir.join(PREV_SIG), &old_sig)?;
        crate::store::atomic(&dir.join(PREV_CATALOG), &old_json)?;
    }
    let next_sig = stage_file(dir, signature)?;
    let next_json = stage_file(dir, json)?;
    crate::store::persist_atomic(next_sig, &dir.join(SIG))?;
    between()?;
    crate::store::persist_atomic(next_json, &dir.join(CATALOG))?;
    let _ = fs::remove_file(dir.join(PREV_SIG));
    let _ = fs::remove_file(dir.join(PREV_CATALOG));
    #[cfg(any(test, feature = "testutil"))]
    test_keys::remember(dir, key);
    Ok(())
}

pub(crate) fn stored<T: DeserializeOwned>(dir: &Path, key: &str) -> Option<T> {
    #[cfg(any(test, feature = "testutil"))]
    {
        let key = test_keys::get(dir).unwrap_or_else(|| key.to_owned());
        stored_with_key(dir, &key)
    }
    #[cfg(not(any(test, feature = "testutil")))]
    stored_with_key(dir, key)
}

pub(crate) fn stored_with_key<T: DeserializeOwned>(dir: &Path, key: &str) -> Option<T> {
    if key.is_empty() {
        return None;
    }
    let _lock = File::open(dir.join(".catalog.lock")).ok().and_then(|f| {
        f.lock_shared().ok()?;
        Some(f)
    });
    if let Some(catalog) = read_catalog(dir, CATALOG, SIG, key) {
        return Some(catalog);
    }
    read_catalog(dir, PREV_CATALOG, PREV_SIG, key)
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(super) struct VersionHash {
    pub artifact_sha256: String,
    pub tree_sha256: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(super) struct InstalledRecord {
    pub current: Option<Version>,
    pub previous: Option<Version>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub hashes: BTreeMap<String, VersionHash>,
}

impl InstalledRecord {
    pub(super) fn summary(&self) -> Installed {
        Installed {
            current: self.current.clone(),
            previous: self.previous.clone(),
        }
    }

    pub(super) fn prune_hashes(&mut self) {
        let keep: Vec<String> = [&self.current, &self.previous]
            .into_iter()
            .flatten()
            .map(ToString::to_string)
            .collect();
        self.hashes.retain(|v, _| keep.contains(v));
    }
}

pub(super) fn read_record(dir: &Path) -> InstalledRecord {
    fs::read(dir.join("installed.json"))
        .ok()
        .and_then(|j| serde_json::from_slice(&j).ok())
        .unwrap_or_default()
}

pub(super) fn save_record(dir: &Path, record: &InstalledRecord) -> Result<()> {
    crate::store::atomic(&dir.join("installed.json"), &serde_json::to_vec(record)?)
}

pub(super) fn tree_hash(dir: &Path) -> Result<String> {
    let (files, links) = crate::store::read(dir, false)?;
    if !links.is_empty() {
        return Err(Error::Other("Installed adapter contains a symlink".into()));
    }
    Ok(crate::store::hash(&files, &links))
}

pub(super) fn folder_valid(
    dir: &Path,
    record: &InstalledRecord,
    version: &Version,
    artifact_sha256: &str,
) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let Some(recorded) = record.hashes.get(&version.to_string()) else {
        return false;
    };
    if recorded.artifact_sha256 != artifact_sha256.to_ascii_lowercase() {
        return false;
    }
    tree_hash(dir).is_ok_and(|h| h == recorded.tree_sha256)
}

pub(super) fn verify_rollback(
    dir: &Path,
    name: &str,
    record: &InstalledRecord,
    version: &Version,
) -> Result<()> {
    let folder = dir.join(version.to_string());
    let whole = match record.hashes.get(&version.to_string()) {
        Some(recorded) => tree_hash(&folder).is_ok_and(|h| h == recorded.tree_sha256),
        // Installed before hashes were kept.
        None => folder.is_dir(),
    };
    if !whole {
        return Err(Error::Other(format!(
            "{name} {version} failed integrity verification; reinstall it"
        )));
    }
    Ok(())
}

pub(super) fn replace_folder(from: &Path, to: &Path) -> Result<()> {
    if fs::symlink_metadata(to).is_ok() {
        let parent = crate::store::parent_dir(to);
        let trash = tempfile::Builder::new().prefix(".old").tempdir_in(parent)?;
        let old = trash.path().join("prev");
        fs::rename(to, &old)?;
        if let Err(e) = fs::rename(from, to) {
            let _ = fs::rename(&old, to);
            return Err(e.into());
        }
        Ok(())
    } else {
        fs::rename(from, to)?;
        Ok(())
    }
}

pub(super) fn record_version(
    record: &mut InstalledRecord,
    unpacked: &Path,
    to: &Path,
    version: &Version,
    artifact_sha256: &str,
) -> Result<()> {
    let tree_sha256 = tree_hash(unpacked)?;
    replace_folder(unpacked, to)?;
    record.hashes.insert(
        version.to_string(),
        VersionHash {
            artifact_sha256: artifact_sha256.to_ascii_lowercase(),
            tree_sha256,
        },
    );
    Ok(())
}

pub(super) fn finalize_install(
    dir: &Path,
    mut record: InstalledRecord,
    version: &Version,
) -> Result<Installed> {
    if record.current.as_ref() != Some(version) {
        record.previous = record.current.replace(version.clone());
    }
    record.prune_hashes();
    let kept = record.summary();
    save_record(dir, &record)?;
    Ok(kept)
}

pub(super) fn rollback_record(dir: &Path, name: &str) -> Result<Installed> {
    let mut record = read_record(dir);
    let Some(previous) = record.previous.take() else {
        return Err(Error::Other(format!(
            "{name} has no version to roll back to"
        )));
    };
    verify_rollback(dir, name, &record, &previous)?;
    record.previous = record.current.replace(previous);
    record.prune_hashes();
    let kept = record.summary();
    save_record(dir, &record)?;
    Ok(kept)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::fs;

    use super::super::testutil::{self, Fixture};
    use super::super::{
        CATALOG_KEY, CODEX, Version, exe, fetch, install, rollback, stored, stored_with_key,
    };
    use crate::state::Cancel;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn stored_catalog_verifies_its_signature_on_disk() {
        let f = Fixture::new();
        let d = tempfile::tempdir().unwrap();
        let adapter = CODEX.adapter().unwrap();
        f.publish(3, &[f.entry(adapter, "0.1.0")]);
        fetch(&f.url(), &f.key, d.path()).unwrap();

        assert_eq!(stored(d.path()).unwrap().serial, 3);
        assert_eq!(stored_with_key(d.path(), &f.key).unwrap().serial, 3);
        assert!(stored_with_key(d.path(), CATALOG_KEY).is_none());

        let json_path = d.path().join("adapters/catalog.json");
        let sig_path = d.path().join("adapters/catalog.json.minisig");
        let orig_json = fs::read(&json_path).unwrap();
        let orig_sig = fs::read(&sig_path).unwrap();

        // Tampered catalog JSON is rejected.
        fs::write(&json_path, r#"{"serial":999,"adapters":[],"cli":[]}"#).unwrap();
        assert!(stored(d.path()).is_none());
        assert!(stored_with_key(d.path(), &f.key).is_none());

        // Missing signature file is rejected.
        fs::write(&json_path, &orig_json).unwrap();
        fs::remove_file(&sig_path).unwrap();
        assert!(stored(d.path()).is_none());

        // Signature from another key is rejected.
        let other = testutil::other_signer();
        fs::write(&sig_path, other(&orig_json)).unwrap();
        assert!(stored(d.path()).is_none());

        // Restoring the matching signature succeeds again.
        fs::write(&sig_path, &orig_sig).unwrap();
        assert_eq!(stored(d.path()).unwrap().serial, 3);
    }

    #[test]
    fn interrupted_catalog_save_keeps_earlier_pair_and_rollback_check() {
        let f = Fixture::new();
        let d = tempfile::tempdir().unwrap();
        let adapter = CODEX.adapter().unwrap();
        f.publish(3, &[f.entry(adapter, "0.1.0")]);
        fetch(&f.url(), &f.key, d.path()).unwrap();

        let dir = d.path().join("adapters");
        for serial in [5u64, 6] {
            let next_json = format!(r#"{{"serial":{serial},"adapters":[],"cli":[]}}"#);
            let next_sig = (f.sign)(next_json.as_bytes());
            let (json, sig) = (next_json.as_bytes(), next_sig.as_bytes());
            let stop = || Err(crate::error::Error::Other("stop".into()));
            assert!(super::save_with(&dir, &f.key, json, sig, stop).is_err());

            let kept = stored(d.path()).unwrap();
            assert_eq!(kept.serial, 3);
            assert_eq!(kept.adapters.len(), 1);
            assert_eq!(stored_with_key(d.path(), &f.key).unwrap().serial, 3);

            f.publish(2, &[]);
            let err = fetch(&f.url(), &f.key, d.path()).unwrap_err();
            assert!(err.to_string().contains("older than 3"), "{err}");
        }

        f.publish(5, &[]);
        fetch(&f.url(), &f.key, d.path()).unwrap();
        assert_eq!(stored(d.path()).unwrap().serial, 5);
        assert!(!dir.join(super::PREV_CATALOG).exists());
        assert!(!dir.join(super::PREV_SIG).exists());

        let bad = r#"{"serial":999,"adapters":[],"cli":[]}"#;
        fs::write(dir.join(super::CATALOG), bad).unwrap();
        assert!(stored(d.path()).is_none());
    }

    #[test]
    fn installed_adapter_folder_is_reverified_before_reuse_and_rollback() {
        let f = Fixture::new();
        let d = tempfile::tempdir().unwrap();
        let name = CODEX.adapter().unwrap();
        let one = f.entry(name, "0.1.0");
        let two = f.entry(name, "0.2.0");

        install(d.path(), &one, &Cancel::default(), &|_| {}).unwrap();
        let bin = exe(d.path(), name, &v("0.1.0"));
        let orig = fs::read(&bin).unwrap();

        // Intact folder is reused without re-downloading.
        let downloaded = Cell::new(false);
        install(d.path(), &one, &Cancel::default(), &|_| {
            downloaded.set(true);
        })
        .unwrap();
        assert!(!downloaded.get());

        // Tampering with the folder triggers a fresh verified download and replaces it.
        fs::write(&bin, b"tampered").unwrap();
        install(d.path(), &one, &Cancel::default(), &|_| {
            downloaded.set(true);
        })
        .unwrap();
        assert!(downloaded.get());
        assert_eq!(fs::read(&bin).unwrap(), orig);

        // Tampering with the kept rollback version causes rollback to refuse.
        install(d.path(), &two, &Cancel::default(), &|_| {}).unwrap();
        fs::write(&bin, b"tampered-prev").unwrap();
        let err = rollback(d.path(), name).unwrap_err().to_string();
        assert!(err.contains("integrity verification"), "{err}");
    }

    #[test]
    fn install_and_rollback_work_under_a_symlinked_data_root_and_replace_dangling_links() {
        use crate::testutil::symlink_dir;

        let f = Fixture::new();
        let root = tempfile::tempdir().unwrap();
        let real = root.path().join("real");
        let link = root.path().join("link");
        fs::create_dir(&real).unwrap();
        symlink_dir(&real, &link).unwrap();
        let data = link.join("data");
        let name = CODEX.adapter().unwrap();
        let one = f.entry(name, "0.1.0");
        let two = f.entry(name, "0.2.0");

        install(&data, &one, &Cancel::default(), &|_| {}).unwrap();
        install(&data, &two, &Cancel::default(), &|_| {}).unwrap();
        let rolled = rollback(&data, name).unwrap();
        assert_eq!(rolled.current, Some(v("0.1.0")));

        // A dangling symlink at the target version path is replaced by a fresh install.
        let target = data.join("adapters").join(name).join("0.1.0");
        fs::remove_dir_all(&target).unwrap();
        symlink_dir(root.path().join("missing"), &target).unwrap();
        install(&data, &one, &Cancel::default(), &|_| {}).unwrap();
        assert!(exe(&data, name, &v("0.1.0")).is_file());

        // Symlinks under data/adapters/ are still refused.
        let evil = root.path().join("evil-data");
        let outside = root.path().join("outside");
        fs::create_dir_all(&evil).unwrap();
        fs::create_dir_all(&outside).unwrap();
        symlink_dir(&outside, evil.join("adapters")).unwrap();
        let err = install(&evil, &one, &Cancel::default(), &|_| {})
            .unwrap_err()
            .to_string();
        assert!(err.contains("symlinks"), "{err}");
    }

    #[test]
    fn a_version_without_a_hash_and_folder_is_not_rolled_back_to() {
        let d = tempfile::tempdir().unwrap();
        let name = CODEX.adapter().unwrap();
        let dir = d.path().join("adapters").join(name);
        fs::create_dir_all(&dir).unwrap();
        let record = r#"{"current":"0.2.0","previous":"0.1.0"}"#;
        fs::write(dir.join("installed.json"), record).unwrap();
        let err = rollback(d.path(), name).unwrap_err().to_string();
        assert!(err.contains("reinstall it"), "{err}");
        fs::create_dir(dir.join("0.1.0")).unwrap();
        assert_eq!(rollback(d.path(), name).unwrap().current, Some(v("0.1.0")));
    }
}
