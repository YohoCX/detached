//! Minisign-signed plugin catalog (`plugins.json`) and SHA-256 verified prebuilt MCP binaries.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::env::consts::EXE_SUFFIX;
use std::fs::{self, File};
use std::io::{Read, Seek, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::Ordering;

pub use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{Binary, MAX, Plugin, Scope};
use crate::adapters;
use crate::error::{Error, Result};
use crate::state::{AppState, Cancel};
use crate::update;

/// The asset of the rolling `plugins` release that plugins.yml publishes.
pub const CATALOG_URL: &str =
    "https://github.com/YohoCX/detached/releases/download/plugins/plugins.json";
/// The catalog key's public half, which `make plugins-sign` prints when it makes the key.
pub const CATALOG_KEY: &str = "RWSkQnj4aP9KIxBuoxoGL64ZPuIoJeApXY+EoDO+ctXT7nk/8SkqN/ts";

pub(super) const CATALOG_SOURCE: &str = "catalog";
const BINS_DIR: &str = "plugin-bins";
const MAX_BINARY_BYTES: u64 = 128 << 20;

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Catalog {
    /// Rises with every signing; an older catalog is refused.
    pub serial: u64,
    pub plugins: Vec<Entry>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Entry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub version: Version,
    pub min_app: Version,
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

impl Catalog {
    /// The newest entry per plugin id that `app` can run, sorted by name then id.
    pub fn compatible(&self, app: &Version) -> Vec<&Entry> {
        let mut best: HashMap<&str, &Entry> = HashMap::new();
        for e in self.plugins.iter().filter(|e| e.min_app <= *app) {
            best.entry(e.id.as_str())
                .and_modify(|cur| {
                    if e.version > cur.version {
                        *cur = e;
                    }
                })
                .or_insert(e);
        }
        let mut out: Vec<_> = best.into_values().collect();
        out.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
        out
    }

    pub fn entry(&self, id: &str, version: &Version) -> Option<&Entry> {
        self.plugins
            .iter()
            .find(|e| e.id == id && e.version == *version)
    }

    /// Newer compatible catalog entry for an installed catalog plugin, if any.
    pub fn update_for(&self, plugin: &Plugin, app: &Version) -> Option<&Entry> {
        if !plugin.from_catalog {
            return None;
        }
        let current = Version::parse(&plugin.manifest.version).ok()?;
        let newest = self
            .plugins
            .iter()
            .filter(|e| e.id == plugin.manifest.id && e.min_app <= *app)
            .max_by(|a, b| a.version.cmp(&b.version))?;
        (newest.version > current).then_some(newest)
    }
}

/// Fetches `url` and `{url}.minisig`, verifies the signature by `key`, refuses a lower serial
/// than the last accepted catalog, and stores the verified catalog under `data`.
pub fn fetch(url: &str, key: &str, data: &Path) -> Result<Catalog> {
    if key.is_empty() {
        return Err(Error::Other("This build has no plugins catalog key".into()));
    }
    let json = update::get(url)?;
    let signature = update::get(&format!("{url}.minisig"))?;
    update::verify(&json, &String::from_utf8_lossy(&signature), key)?;
    let catalog: Catalog = serde_json::from_slice(&json)?;
    if let Some(last) = stored(data).filter(|c| c.serial > catalog.serial) {
        return Err(Error::Other(format!(
            "The plugins catalog's serial {} is older than {}",
            catalog.serial, last.serial
        )));
    }
    let dir = data.join("plugins");
    fs::create_dir_all(&dir)?;
    crate::store::atomic(&dir.join("catalog.json"), &json)?;
    Ok(catalog)
}

/// The last catalog `fetch` accepted.
pub fn stored(data: &Path) -> Option<Catalog> {
    let json = fs::read(data.join("plugins").join("catalog.json")).ok()?;
    serde_json::from_slice(&json).ok()
}

/// A catalog archive downloaded, verified and unpacked into a temp dir.
pub struct Staged {
    _tmp: tempfile::TempDir,
    folder: PathBuf,
    id: String,
}

/// Downloads, verifies and unpacks `(id, version)` from the last verified catalog.
pub fn stage(data: &Path, id: &str, version: &Version, cancel: &Cancel) -> Result<Staged> {
    let entry = lookup(data, id, version)?;
    stage_entry(data, &entry, cancel)
}

impl Staged {
    pub fn install(&self, state: &AppState, scope: &Scope) -> Result<Plugin> {
        super::install_from(
            state,
            &self.folder,
            scope,
            super::Source::Folder(CATALOG_SOURCE.into()),
        )
    }

    pub fn update(&self, state: &AppState, plugin: &Plugin) -> Result<()> {
        if self.id != plugin.manifest.id {
            return Err(Error::Other(format!(
                "Expected plugin {}",
                plugin.manifest.id
            )));
        }
        super::replace_from(
            state,
            plugin,
            &self.folder,
            super::Source::Folder(CATALOG_SOURCE.into()),
        )
    }
}

/// Installs `(id, version)` from the last verified catalog into `scope` (off, needing consent).
pub fn install(
    state: &AppState,
    scope: &Scope,
    id: &str,
    version: &Version,
    cancel: &Cancel,
) -> Result<Plugin> {
    let staged = stage(&state.data_dir, id, version, cancel)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    staged.install(state, scope)
}

/// Downloads, verifies sha256, unpacks into a temp dir and installs `entry` like a folder.
pub fn install_entry(
    state: &AppState,
    scope: &Scope,
    entry: &Entry,
    cancel: &Cancel,
) -> Result<Plugin> {
    let staged = stage_entry(&state.data_dir, entry, cancel)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    staged.install(state, scope)
}

/// Updates an installed plugin to `version` from the last verified catalog (re-entering consent).
pub fn update(state: &AppState, plugin: &Plugin, version: &Version, cancel: &Cancel) -> Result<()> {
    let staged = stage(&state.data_dir, &plugin.manifest.id, version, cancel)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    staged.update(state, plugin)
}

/// Downloads, verifies sha256, unpacks into a temp dir and updates `plugin` like a folder.
pub fn update_entry(
    state: &AppState,
    plugin: &Plugin,
    entry: &Entry,
    cancel: &Cancel,
) -> Result<()> {
    if entry.id != plugin.manifest.id {
        return Err(Error::Other(format!(
            "Expected plugin {}",
            plugin.manifest.id
        )));
    }
    let staged = stage_entry(&state.data_dir, entry, cancel)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    staged.update(state, plugin)
}

fn lookup(data: &Path, id: &str, version: &Version) -> Result<Entry> {
    let catalog = stored(data)
        .ok_or_else(|| Error::Other("Fetch the plugins catalog before installing".into()))?;
    catalog
        .entry(id, version)
        .cloned()
        .ok_or_else(|| Error::Other(format!("{id} {version} is not in the plugins catalog")))
}

fn stage_entry(data: &Path, entry: &Entry, cancel: &Cancel) -> Result<Staged> {
    let app = adapters::app_version();
    if entry.min_app > app {
        return Err(Error::Other(format!(
            "{} {} requires Detached {} or newer",
            entry.name, entry.version, entry.min_app
        )));
    }
    super::id(&entry.id)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    let stage_root = data.join("plugins");
    fs::create_dir_all(&stage_root)?;
    let tmp = tempfile::Builder::new()
        .prefix(".stage-")
        .tempdir_in(&stage_root)?;
    let mut archive = tempfile::tempfile_in(tmp.path())?;
    download_verified(
        &entry.url,
        entry.size,
        &entry.sha256,
        Some(MAX),
        &mut archive,
        cancel,
        None,
    )?;
    archive.rewind()?;
    // macOS's temp dir sits under the /var link, which store's reads refuse.
    let unpacked = crate::os::canonical(tmp.path())?.join("unpacked");
    fs::create_dir(&unpacked)?;
    unpack_archive(archive, &unpacked, MAX, cancel)?;
    let folder = if unpacked.join("plugin.toml").is_file() {
        unpacked
    } else if unpacked.join(&entry.id).join("plugin.toml").is_file() {
        unpacked.join(&entry.id)
    } else {
        return Err(Error::Other("The archive has no plugin.toml".into()));
    };
    let (files, links) = crate::store::read_capped(&folder, MAX)?;
    let m = super::manifest(&files, &links)?;
    if m.id != entry.id {
        return Err(Error::Other(format!(
            "The archive holds plugin {}, expected {}",
            m.id, entry.id
        )));
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    Ok(Staged {
        _tmp: tmp,
        folder,
        id: entry.id.clone(),
    })
}

fn unpack_archive(file: File, to: &Path, max_bytes: u64, cancel: &Cancel) -> Result<()> {
    let run = || -> Result<()> {
        let reader = update::CancelReader::new(file, cancel);
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(reader));
        let mut total: u64 = 0;
        for entry in archive.entries()? {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            let mut entry = entry?;
            let path = entry.path()?.into_owned();
            let kind = entry.header().entry_type();
            let inside = path
                .components()
                .all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
            if !inside || !(kind.is_file() || kind.is_dir()) {
                return Err(Error::Other(format!(
                    "The archive's {} leaves its folder",
                    path.display()
                )));
            }
            if kind.is_file() {
                total = total.saturating_add(entry.header().size()?);
                if total > max_bytes {
                    return Err(Error::Other(format!(
                        "The archive unpacks to more than {} MB",
                        max_bytes >> 20
                    )));
                }
            }
            entry.unpack_in(to)?;
        }
        Ok(())
    };
    match run() {
        Err(_) if cancel.load(Ordering::Relaxed) => Err(Error::Cancelled),
        other => other,
    }
}

pub(crate) fn is_valid_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Picks the prebuilt binary for this machine (`linux-x86_64-gnu` / `linux-x86_64`, `macos-aarch64`,
/// `windows-x86_64`, etc.).
pub fn select_binary(binaries: &BTreeMap<String, Binary>) -> Option<&Binary> {
    binaries
        .get(&adapters::target())
        .or_else(|| binaries.get(&update::platform()))
}

/// Cache path for a prebuilt MCP binary keyed by its SHA-256 digest.
pub fn binary_path(data: &Path, sha256: &str) -> Result<PathBuf> {
    if !is_valid_sha256(sha256) {
        return Err(Error::Other("Invalid binary sha256".into()));
    }
    Ok(data
        .join(BINS_DIR)
        .join(sha256.to_ascii_lowercase())
        .join(format!("bin{EXE_SUFFIX}")))
}

/// Downloads `binary` on first use into `data/plugin-bins/<sha256>/` and verifies its size and
/// sha256 on disk before returning the path to spawn.
pub fn ensure_binary(
    state: &AppState,
    binary: &Binary,
    cancel: &Cancel,
    stop: Option<&Cancel>,
) -> Result<PathBuf> {
    let path = binary_path(&state.data_dir, &binary.sha256)?;
    let dir = path
        .parent()
        .ok_or_else(|| Error::Other("Invalid binary path".into()))?;
    let lock = state.locks.get(dir);
    let _guard = lock.lock().unwrap();
    if cancel.load(Ordering::Relaxed) || stop.is_some_and(|s| s.load(Ordering::SeqCst)) {
        return Err(Error::Cancelled);
    }
    match fs::symlink_metadata(&path) {
        Ok(_) => {
            verify_binary(&path, binary)?;
            return Ok(path);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    fs::create_dir_all(dir)?;
    let mut temp = tempfile::Builder::new().prefix(".dl-").tempfile_in(dir)?;
    download_verified(
        &binary.url,
        binary.size,
        &binary.sha256,
        Some(MAX_BINARY_BYTES),
        temp.as_file_mut(),
        cancel,
        stop,
    )?;
    #[cfg(unix)]
    fs::set_permissions(
        temp.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )?;
    temp.persist(&path).map_err(|e| Error::from(e.error))?;
    verify_binary(&path, binary)?;
    Ok(path)
}

/// Removes cached `data/plugin-bins/*` entries that no installed plugin references.
pub fn prune_binaries(state: &AppState) -> Result<()> {
    let entries: Vec<_> = match fs::read_dir(state.data_dir.join(BINS_DIR)) {
        Ok(entries) => entries.flatten().collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    if entries.is_empty() {
        return Ok(());
    }
    let mut scopes = vec![Scope::Global];
    scopes.extend(
        state
            .get_settings()
            .workspaces
            .into_iter()
            .filter(|w| super::valid(&w.id))
            .map(|w| Scope::Workspace(w.id)),
    );
    let mut referenced = HashSet::new();
    for scope in scopes {
        for p in super::scan(state, &scope)? {
            for b in p.manifest.mcp.iter().flat_map(|m| m.binary.values()) {
                referenced.insert(b.sha256.to_ascii_lowercase());
            }
        }
    }
    for entry in entries {
        let path = entry.path();
        if entry
            .file_name()
            .to_str()
            .is_none_or(|n| referenced.contains(&n.to_ascii_lowercase()))
        {
            continue;
        }
        let lock = state.locks.get(&path);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let _ = if entry.file_type().is_ok_and(|ft| ft.is_dir()) {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        };
    }
    Ok(())
}

/// Verifies that `path` is a regular file matching `binary`'s size and sha256.
pub fn verify_binary(path: &Path, binary: &Binary) -> Result<()> {
    if !is_valid_sha256(&binary.sha256) {
        return Err(Error::Other("Invalid binary sha256".into()));
    }
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() {
        return Err(Error::Other(format!(
            "Plugin binary {} is not a regular file",
            path.display()
        )));
    }
    if meta.len() != binary.size {
        return Err(Error::Other(format!(
            "Plugin binary {} failed size verification",
            path.display()
        )));
    }
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut total: u64 = 0;
    let mut chunk = vec![0; 1 << 16];
    loop {
        let n = file.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        hash.update(&chunk[..n]);
    }
    if total != binary.size || hex::encode(hash.finalize()) != binary.sha256.to_ascii_lowercase() {
        return Err(Error::Other(format!(
            "Plugin binary {} failed sha256 verification",
            path.display()
        )));
    }
    Ok(())
}

fn download_verified(
    url: &str,
    expected_size: u64,
    expected_sha256: &str,
    max_size: Option<u64>,
    file: &mut File,
    cancel: &Cancel,
    stop: Option<&Cancel>,
) -> Result<()> {
    let wrong = |what: &str| Err(Error::Other(format!("{url}: wrong {what}")));
    let cancelled =
        || cancel.load(Ordering::Relaxed) || stop.is_some_and(|s| s.load(Ordering::SeqCst));
    if !is_valid_sha256(expected_sha256) {
        return wrong("sha256");
    }
    if max_size.is_some_and(|max| expected_size > max) {
        return wrong("size");
    }
    let (mut hash, mut received) = (Sha256::new(), 0u64);
    update::stream(url, cancelled, |chunk| {
        received += chunk.len() as u64;
        if received > expected_size {
            return wrong("size");
        }
        hash.update(chunk);
        file.write_all(chunk)?;
        Ok(())
    })?;
    if received != expected_size {
        return wrong("size");
    }
    if hex::encode(hash.finalize()) != expected_sha256.to_ascii_lowercase() {
        return wrong("sha256");
    }
    file.flush()?;
    Ok(())
}

#[cfg(any(test, feature = "testutil"))]
pub mod testutil {
    use flate2::{Compression, write::GzEncoder};
    use sha2::{Digest, Sha256};

    use super::{Binary, Entry};
    use crate::update::testutil::{Server, keys};

    pub type Signer = Box<dyn Fn(&[u8]) -> String>;

    pub fn other_signer() -> Signer {
        Box::new(keys().1)
    }

    pub struct Fixture {
        pub server: Server,
        pub key: String,
        pub sign: Signer,
    }

    impl Default for Fixture {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Fixture {
        pub fn new() -> Self {
            let (key, sign) = keys();
            Self {
                server: Server::empty(),
                key,
                sign: Box::new(sign),
            }
        }

        pub fn url(&self) -> String {
            format!("{}/plugins.json", self.server.base)
        }

        pub fn publish(&self, serial: u64, plugins: &[Entry]) {
            self.publish_signed_by(&self.sign, serial, plugins);
        }

        pub fn publish_signed_by(&self, sign: &Signer, serial: u64, plugins: &[Entry]) {
            let json = serde_json::json!({"serial": serial, "plugins": plugins}).to_string();
            self.server
                .put("/plugins.json.minisig", sign(json.as_bytes()));
            self.server.put("/plugins.json", json);
        }

        /// Serves a `.tar.gz` of `files` and returns a catalog entry for it.
        pub fn entry(
            &self,
            id: &str,
            name: &str,
            description: &str,
            version: &str,
            files: &[(&str, &[u8])],
        ) -> Entry {
            self.entry_of(id, name, description, version, archive(files))
        }

        pub fn entry_of(
            &self,
            id: &str,
            name: &str,
            description: &str,
            version: &str,
            bytes: Vec<u8>,
        ) -> Entry {
            let path = format!("/{id}-{version}.tar.gz");
            let entry = Entry {
                id: id.into(),
                name: name.into(),
                description: description.into(),
                version: version.parse().unwrap(),
                min_app: "0.0.0".parse().unwrap(),
                url: format!("{}{path}", self.server.base),
                sha256: hex::encode(Sha256::digest(&bytes)),
                size: bytes.len() as u64,
            };
            self.server.put(&path, bytes);
            entry
        }

        pub fn serve_binary(&self, path: &str, bytes: &[u8]) -> Binary {
            self.server.put(path, bytes);
            Binary {
                url: format!("{}{path}", self.server.base),
                sha256: hex::encode(Sha256::digest(bytes)),
                size: bytes.len() as u64,
            }
        }
    }

    pub fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut tar = tar::Builder::new(GzEncoder::new(vec![], Compression::fast()));
        for (path, data) in files {
            let mut head = tar::Header::new_old();
            head.as_old_mut().name[..path.len()].copy_from_slice(path.as_bytes());
            head.set_entry_type(tar::EntryType::Regular);
            head.set_size(data.len() as u64);
            head.set_mode(0o644);
            head.set_cksum();
            tar.append(&head, &data[..]).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::{Fixture, archive, other_signer};
    use super::*;
    use crate::git::testutil::Sandbox;
    use crate::plugins::{self, State};

    fn sample_toml(id: &str, version: &str) -> String {
        format!(
            "detached = 2\nid = \"{id}\"\nname = \"Demo\"\nversion = \"{version}\"\n\n[mcp]\nrun = [\"fake-mcp\"]\n"
        )
    }

    #[test]
    fn catalog_verifies_signature_and_rejects_tampering_and_rollback() {
        let sb = Sandbox::new();
        let f = Fixture::new();
        let toml = sample_toml("demo", "0.1.0");
        let entry = f.entry(
            "demo",
            "Demo",
            "Demo plugin",
            "0.1.0",
            &[("plugin.toml", toml.as_bytes())],
        );

        // Wrong key / untrusted signer is refused.
        f.publish_signed_by(&other_signer(), 1, std::slice::from_ref(&entry));
        let err = fetch(&f.url(), &f.key, &sb.state.data_dir).unwrap_err();
        assert!(err.to_string().starts_with("signature: "), "{err}");
        assert!(stored(&sb.state.data_dir).is_none());

        // Good signature succeeds and persists.
        f.publish(2, std::slice::from_ref(&entry));
        let cat = fetch(&f.url(), &f.key, &sb.state.data_dir).unwrap();
        assert_eq!(cat.serial, 2);
        assert_eq!(cat.plugins.len(), 1);
        assert_eq!(stored(&sb.state.data_dir).unwrap().serial, 2);

        // Tampered JSON bytes fail verification and keep stored serial 2.
        f.server.put(
            "/plugins.json",
            r#"{"serial":3,"plugins":[]}"#.as_bytes().to_vec(),
        );
        let err = fetch(&f.url(), &f.key, &sb.state.data_dir).unwrap_err();
        assert!(err.to_string().starts_with("signature: "), "{err}");
        assert_eq!(stored(&sb.state.data_dir).unwrap().serial, 2);

        // Valid signature with an older serial is rejected as rollback.
        f.publish(1, std::slice::from_ref(&entry));
        let err = fetch(&f.url(), &f.key, &sb.state.data_dir).unwrap_err();
        assert!(err.to_string().contains("older than 2"), "{err}");
        assert_eq!(stored(&sb.state.data_dir).unwrap().serial, 2);
    }

    #[test]
    fn archive_sha256_is_checked_and_install_update_require_consent() {
        let sb = Sandbox::new();
        let f = Fixture::new();
        let v1_toml = sample_toml("demo", "0.1.0");
        let v1 = f.entry(
            "demo",
            "Demo",
            "Demo plugin",
            "0.1.0",
            &[("plugin.toml", v1_toml.as_bytes())],
        );

        // Tampered archive bytes fail sha256 verification and leave nothing installed.
        let mut bad = v1.clone();
        bad.sha256 = "0".repeat(64);
        f.publish(1, &[bad]);
        fetch(&f.url(), &f.key, &sb.state.data_dir).unwrap();
        let err = install(
            &sb.state,
            &Scope::Global,
            "demo",
            &Version::new(0, 1, 0),
            &Cancel::default(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("wrong sha256"), "{err}");
        assert!(plugins::list(&sb.state, None).unwrap().is_empty());

        // Path traversal archive is refused even with a matching sha256.
        let escape = f.entry_of(
            "demo",
            "Demo",
            "Bad",
            "0.0.9",
            archive(&[("../escape", b"nope"), ("plugin.toml", v1_toml.as_bytes())]),
        );
        f.publish(2, &[escape]);
        fetch(&f.url(), &f.key, &sb.state.data_dir).unwrap();
        let err = install(
            &sb.state,
            &Scope::Global,
            "demo",
            &Version::new(0, 0, 9),
            &Cancel::default(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("leaves its folder"), "{err}");

        // Valid archive installs, marks from_catalog, and requires consent once turned on.
        f.publish(3, &[v1]);
        let cat = fetch(&f.url(), &f.key, &sb.state.data_dir).unwrap();
        let installed = install(
            &sb.state,
            &Scope::Global,
            "demo",
            &Version::new(0, 1, 0),
            &Cancel::default(),
        )
        .unwrap();
        assert!(installed.from_catalog);
        assert_eq!(installed.state, State::Off);
        plugins::set_on(&sb.state, &installed, true).unwrap();
        let listed = &plugins::list(&sb.state, None).unwrap()[0];
        assert_eq!(listed.state, State::Consent);
        plugins::accept(&sb.state, listed).unwrap();
        let on = plugins::list(&sb.state, None).unwrap().remove(0);
        assert_eq!(on.state, State::On);
        assert!(cat.update_for(&on, &adapters::app_version()).is_none());

        // Newer catalog version is detected and one-click update re-enters consent.
        let v2_toml = sample_toml("demo", "0.2.0");
        let v2 = f.entry(
            "demo",
            "Demo",
            "Demo plugin",
            "0.2.0",
            &[("plugin.toml", v2_toml.as_bytes())],
        );
        f.publish(4, &[v2]);
        let cat2 = fetch(&f.url(), &f.key, &sb.state.data_dir).unwrap();
        let avail = cat2.update_for(&on, &adapters::app_version()).unwrap();
        assert_eq!(avail.version, Version::new(0, 2, 0));
        update(&sb.state, &on, &avail.version, &Cancel::default()).unwrap();
        let after = plugins::list(&sb.state, None).unwrap().remove(0);
        assert_eq!(after.manifest.version, "0.2.0");
        assert!(after.from_catalog);
        assert_eq!(after.state, State::Consent);
    }

    #[test]
    fn a_catalog_install_keeps_files_its_gitignore_lists() {
        let sb = Sandbox::new();
        let f = Fixture::new();
        let toml = sample_toml("built", "0.1.0");
        let entry = f.entry(
            "built",
            "Built",
            "Built plugin",
            "0.1.0",
            &[
                ("plugin.toml", toml.as_bytes()),
                (".gitignore", b"dist/\n"),
                ("dist/run.js", b"run"),
            ],
        );
        f.publish(1, &[entry]);
        fetch(&f.url(), &f.key, &sb.state.data_dir).unwrap();
        let p = install(
            &sb.state,
            &Scope::Global,
            "built",
            &Version::new(0, 1, 0),
            &Cancel::default(),
        )
        .unwrap();
        assert!(p.dir.join("dist").join("run.js").is_file());
    }

    #[test]
    fn prebuilt_binary_is_downloaded_verified_and_reverified_before_spawn() {
        let sb = Sandbox::new();
        let f = Fixture::new();
        let payload = b"#!/bin/sh\necho hi\n";
        let good = f.serve_binary("/bin/server", payload);

        // Wrong sha256 fails on download and leaves no cached file.
        let mut wrong_sha = good.clone();
        wrong_sha.sha256 = "f".repeat(64);
        let err = ensure_binary(&sb.state, &wrong_sha, &Cancel::default(), None).unwrap_err();
        assert!(err.to_string().contains("wrong sha256"), "{err}");
        assert!(
            !binary_path(&sb.state.data_dir, &wrong_sha.sha256)
                .unwrap()
                .exists()
        );

        // Stop flag cancels before download and leaves no cached file.
        let stop = Cancel::new(true.into());
        let err = ensure_binary(&sb.state, &good, &Cancel::default(), Some(&stop)).unwrap_err();
        assert!(matches!(err, Error::Cancelled), "{err}");
        assert!(
            !binary_path(&sb.state.data_dir, &good.sha256)
                .unwrap()
                .exists()
        );

        // Good binary downloads into data/plugin-bins/<sha256>/ and verifies.
        let path = ensure_binary(&sb.state, &good, &Cancel::default(), None).unwrap();
        assert_eq!(fs::read(&path).unwrap(), payload);
        assert!(path.starts_with(sb.state.data_dir.join(BINS_DIR).join(&good.sha256)));

        // Subsequent call re-verifies on disk without needing the server.
        f.server.put("/bin/server", b"corrupted-remote".to_vec());
        assert_eq!(
            ensure_binary(&sb.state, &good, &Cancel::default(), None).unwrap(),
            path
        );

        // Tampering with the cached file on disk is caught before spawn.
        fs::write(&path, b"#!/bin/sh\necho NO\n").unwrap();
        let err = ensure_binary(&sb.state, &good, &Cancel::default(), None).unwrap_err();
        assert!(err.to_string().contains("verification"), "{err}");
    }

    #[test]
    fn the_committed_catalog_parses() {
        let json = fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../plugins/plugins.json"
        ))
        .unwrap();
        let catalog: Catalog = serde_json::from_slice(&json).unwrap();
        assert!(catalog.plugins.iter().any(|e| e.id == "outline"));
    }

    #[test]
    fn prune_binaries_removes_only_unreferenced_entries_and_caps_download_size() {
        let sb = Sandbox::new();
        let ws = sb.state.save_workspace("W".into(), None).unwrap();
        let f = Fixture::new();
        let oversized = Binary {
            url: format!("{}/bin/big", f.server.base),
            sha256: "a".repeat(64),
            size: MAX_BINARY_BYTES + 1,
        };
        let err = ensure_binary(&sb.state, &oversized, &Cancel::default(), None).unwrap_err();
        assert!(err.to_string().contains("wrong size"), "{err}");

        let (global_bin, ws_bin, stale_bin) = (
            f.serve_binary("/bin/global", b"global-bin"),
            f.serve_binary("/bin/ws", b"ws-bin"),
            f.serve_binary("/bin/stale", b"stale-bin"),
        );
        let global_path = ensure_binary(&sb.state, &global_bin, &Cancel::default(), None).unwrap();
        let ws_path = ensure_binary(&sb.state, &ws_bin, &Cancel::default(), None).unwrap();
        let stale_path = ensure_binary(&sb.state, &stale_bin, &Cancel::default(), None).unwrap();

        for (id, scope, bin) in [
            ("global-p", Scope::Global, &global_bin),
            ("ws-p", Scope::Workspace(ws), &ws_bin),
        ] {
            let src = sb.path(&format!("src/{id}"));
            fs::create_dir_all(&src).unwrap();
            let toml = format!(
                "detached = 2\nid = \"{id}\"\nname = \"{id}\"\n[mcp]\nrun = [\"{{binary}}\"]\n\
                 [mcp.binary.linux-x86_64]\nurl = {:?}\nsha256 = {:?}\nsize = {}\n",
                bin.url, bin.sha256, bin.size
            );
            fs::write(src.join("plugin.toml"), toml).unwrap();
            plugins::install(&sb.state, &src, &scope).unwrap();
        }

        prune_binaries(&sb.state).unwrap();
        assert!(global_path.is_file());
        assert!(ws_path.is_file());
        assert!(!stale_path.parent().unwrap().exists());
    }

    #[test]
    fn cancel_during_slow_download_and_unpack_cleans_up_staging() {
        let sb = Sandbox::new();
        let f = Fixture::new();
        let toml = sample_toml("slow", "0.1.0");
        let entry = f.entry(
            "slow",
            "Slow",
            "Slow plugin",
            "0.1.0",
            &[("plugin.toml", toml.as_bytes())],
        );
        f.publish(1, &[entry]);
        fetch(&f.url(), &f.key, &sb.state.data_dir).unwrap();

        let (started, release) = f.server.hold_path_notified("/slow-0.1.0.tar.gz");
        let cancel = Cancel::default();
        let data = sb.state.data_dir.clone();
        let flag = cancel.clone();
        let handle = std::thread::spawn(move || {
            stage(&data, "slow", &Version::new(0, 1, 0), &flag).map(|_| ())
        });
        started.recv().unwrap();
        cancel.store(true, Ordering::SeqCst);
        let result = handle.join().unwrap();
        assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
        drop(release);

        let left: Vec<_> = fs::read_dir(sb.state.data_dir.join("plugins"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["catalog.json"]);
        assert!(plugins::list(&sb.state, None).unwrap().is_empty());

        let mut archive_file = tempfile::tempfile().unwrap();
        archive_file
            .write_all(&archive(&[("plugin.toml", toml.as_bytes())]))
            .unwrap();
        archive_file.rewind().unwrap();
        let out = tempfile::tempdir().unwrap();
        let cancelled = Cancel::new(true.into());
        let err = unpack_archive(archive_file, out.path(), MAX, &cancelled).unwrap_err();
        assert!(matches!(err, Error::Cancelled), "{err}");
        assert_eq!(fs::read_dir(out.path()).unwrap().count(), 0);
    }
}
