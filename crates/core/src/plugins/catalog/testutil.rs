use flate2::{Compression, write::GzEncoder};

use super::{Binary, Entry};
use crate::hash::sha256_hex;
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
        let mut entry = self.entry_of(id, name, description, version, archive(files));
        let manifest = files
            .iter()
            .find(|(p, _)| *p == "plugin.toml")
            .and_then(|(_, b)| str::from_utf8(b).ok())
            .and_then(|s| toml::from_str::<super::super::Manifest>(s).ok());
        let has_extras = files
            .iter()
            .any(|(p, _)| p.starts_with("skills/") || p.starts_with("playbooks/"));
        entry.themes_only = !has_extras && manifest.is_some_and(|m| m.themes_only());
        entry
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
            sha256: sha256_hex(&bytes),
            size: bytes.len() as u64,
            themes_only: false,
        };
        self.server.put(&path, bytes);
        entry
    }

    pub fn serve_binary(&self, path: &str, bytes: &[u8]) -> Binary {
        self.server.put(path, bytes);
        Binary {
            url: format!("{}{path}", self.server.base),
            sha256: sha256_hex(bytes),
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
