//! Remote pairing invitations, device roster wire types, and word fingerprints.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::Path;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::base64;
use crate::error::{Error, Result};

pub const INVITE_PREFIX: &str = "dtch-inv-1:";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Knock {
    pub id: String,
    pub endpoint: String,
    pub name: String,
    pub expires_at: SystemTime,
    /// Remaining seconds at creation so wall-clock skew does not expire pairing early.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl: Option<u64>,
    /// The host's own key, when both sides compare the words of the two keys and answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// The `invite_tag` of the code it came with; 0.11.3 does not send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite: Option<String>,
}

/// Tells one code from another without giving it away.
pub fn invite_tag(code: &str) -> String {
    base64::encode_url_no_pad(&blake3::hash(code.as_bytes()).as_bytes()[..16])
}

impl Knock {
    /// What the host's owner compares with the words on the device that knocks.
    pub fn words(&self) -> [String; 4] {
        match &self.host {
            Some(host) => shared_words(host, &self.endpoint),
            None => fingerprint_for(&self.endpoint),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum InviteStatus {
    Waiting,
    Pending(Knock),
    Repaired(String),
    Refused(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Devices {
    pub enabled: bool,
    pub revision: u64,
    pub paired: BTreeMap<String, String>,
    pub pending: Vec<Knock>,
    #[serde(default)]
    pub last_seen: BTreeMap<String, i64>,
    #[serde(default)]
    pub online: BTreeSet<String>,
}

#[derive(Serialize, Deserialize)]
pub struct Invite {
    pub code: String,
    pub expires_at: SystemTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl: Option<u64>,
    pub routes: Option<InviteRoutes>,
}

#[derive(Serialize, Deserialize)]
pub struct InviteRoutes {
    pub relays: Vec<String>,
    pub addrs: Vec<String>,
    pub grants: Vec<AdmissionGrant>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdmissionGrant {
    pub url: String,
    pub id: String,
    pub grant: Value,
}

#[derive(Serialize, Deserialize)]
pub enum Reply {
    List(Devices),
    Invite(Invite),
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invitation {
    #[serde(rename = "n")]
    pub name: String,
    #[serde(rename = "h")]
    pub host: String,
    #[serde(rename = "c")]
    pub code: String,
    #[serde(rename = "w", default, skip_serializing_if = "String::is_empty")]
    pub workspace: String,
    #[serde(rename = "r", default, skip_serializing_if = "Vec::is_empty")]
    pub relays: Vec<String>,
    #[serde(rename = "a", default, skip_serializing_if = "Vec::is_empty")]
    pub addrs: Vec<String>,
    #[serde(rename = "g", default, skip_serializing_if = "Vec::is_empty")]
    pub grants: Vec<AdmissionGrant>,
    #[serde(rename = "e", default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
    #[serde(rename = "t", default, skip_serializing_if = "Option::is_none")]
    pub ttl: Option<u64>,
}

impl Invitation {
    pub fn encode(&self) -> Result<String> {
        let json = serde_json::to_vec(self)?;
        Ok(format!(
            "{INVITE_PREFIX}{}",
            base64::encode_url_no_pad(&json)
        ))
    }

    pub fn decode(raw: &str) -> Result<Self> {
        let cut = || Error::Other("Part of the code is missing. Copy the whole of it again".into());
        let compact: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
        if compact.is_empty() {
            return Err(Error::Other("Paste the code first".into()));
        }
        let body = compact.strip_prefix(INVITE_PREFIX).ok_or_else(|| {
            Error::Other(format!(
                "This is not a code of Detached: that one begins with {INVITE_PREFIX}"
            ))
        })?;
        let bytes = base64::decode_url_no_pad(body.trim_end_matches('=')).map_err(|_| cut())?;
        let mut inv: Self = serde_json::from_slice(&bytes).map_err(|_| cut())?;
        inv.host = inv.host.trim().to_owned();
        inv.code = inv.code.trim().to_owned();
        inv.name = inv.name.trim().to_owned();
        if inv.host.is_empty() || inv.code.is_empty() {
            return Err(cut());
        }
        if inv.name.is_empty() {
            inv.name = inv.host.clone();
        }
        Ok(inv)
    }

    pub fn fingerprint(&self) -> [String; 4] {
        fingerprint_for(&self.host)
    }
}

pub fn fingerprint(bytes: &[u8]) -> [String; 4] {
    let hash = blake3::hash(bytes);
    std::array::from_fn(|i| WORDS[usize::from(hash.as_bytes()[i])].into())
}

pub fn fingerprint_for(id: &str) -> [String; 4] {
    match endpoint_bytes(id) {
        Some(bytes) => fingerprint(&bytes),
        None => fingerprint(id.as_bytes()),
    }
}

/// The same words on both sides, made of the keys of both.
pub fn shared_words(a: &str, b: &str) -> [String; 4] {
    let mut keys = [a, b].map(str::to_ascii_lowercase);
    keys.sort();
    fingerprint(keys.join("\n").as_bytes())
}

fn endpoint_bytes(id: &str) -> Option<[u8; 32]> {
    let bytes = id.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (slot, &[hi, lo]) in out.iter_mut().zip(bytes.as_chunks::<2>().0) {
        *slot = (nibble(hi)? << 4) | nibble(lo)?;
    }
    Some(out)
}

fn nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[rustfmt::skip]
const WORDS: [&str; 256] = [
    "acorn", "agate", "alder", "almond", "amber", "anchor", "apple", "apricot",
    "arch", "arrow", "ash", "aspen", "aster", "atlas", "autumn", "azure",
    "badger", "bamboo", "barley", "basalt", "bay", "beacon", "beech", "berry",
    "birch", "bison", "blade", "bloom", "blue", "boat", "bolt", "branch",
    "brass", "bread", "breeze", "brick", "brook", "brush", "buckle", "cabin",
    "cactus", "cairn", "canoe", "canyon", "card", "carp", "cedar", "chalk",
    "cherry", "chestnut", "chime", "cider", "cinder", "clay", "cliff", "clock",
    "cloud", "clover", "cobalt", "comet", "copper", "coral", "corn", "crane",
    "creek", "crest", "crow", "crystal", "cube", "cypress", "daisy", "dawn",
    "deer", "delta", "dew", "dove", "dream", "drift", "dune", "dusk",
    "eagle", "earth", "echo", "elm", "ember", "epoch", "fern", "finch",
    "fir", "flame", "flax", "flint", "flower", "foam", "fog", "forest",
    "fox", "frost", "garden", "garnet", "gate", "glass", "glen", "globe",
    "gorse", "grain", "grape", "grass", "grove", "gull", "harbor", "hare",
    "harp", "hawk", "hazel", "heath", "heron", "hill", "honey", "horn",
    "ice", "indigo", "iris", "ivory", "ivy", "jade", "jar", "jay",
    "juniper", "kelp", "kite", "lake", "lamp", "lark", "laurel", "leaf",
    "lemon", "lilac", "linen", "lotus", "lunar", "lynx", "mango", "maple",
    "marble", "marsh", "meadow", "melon", "metal", "mint", "mist", "moon",
    "moss", "moth", "nectar", "night", "north", "oak", "oasis", "oat",
    "ocean", "olive", "onyx", "opal", "orbit", "orchid", "osprey", "otter",
    "owl", "palm", "panda", "path", "peach", "pearl", "peat", "pebble",
    "pelt", "petal", "pine", "plum", "pond", "poppy", "quail", "quartz",
    "rain", "raven", "reed", "reef", "ridge", "river", "robin", "rock",
    "root", "rope", "rose", "ruby", "rush", "rye", "sable", "sage",
    "sail", "salt", "sand", "scale", "seed", "shade", "shale", "shell",
    "shore", "silk", "silver", "sky", "slate", "sleet", "smoke", "snow",
    "solar", "sparrow", "spice", "spruce", "star", "steel", "stem", "stone",
    "storm", "straw", "summit", "sun", "swan", "thorn", "thyme", "tide",
    "tiger", "torch", "tower", "trail", "trout", "tulip", "twig", "vale",
    "velvet", "vine", "violet", "viper", "wave", "wheat", "willow", "wind",
    "wing", "wolf", "wood", "wren", "yarn", "yew", "zephyr", "zinc",
];

/// The key this machine is known by to others, 32 bytes in a file only its owner reads; `make`
/// gives them the first time.
pub fn host_key(data: &Path, make: impl FnOnce() -> [u8; 32]) -> Result<[u8; 32]> {
    let path = data.join("remote-endpoint.key");
    let read = |mut file: File| {
        let metadata = file.metadata()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            if metadata.permissions().mode() & 0o077 != 0 {
                return Err(Error::Other("Host endpoint key must be private".into()));
            }
        }
        if metadata.len() != 32 {
            return Err(Error::Other("Invalid host endpoint key".into()));
        }
        let mut bytes = [0; 32];
        file.read_exact(&mut bytes)?;
        Ok(bytes)
    };
    match File::open(&path) {
        Ok(file) => return read(file),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }

    fs::create_dir_all(data)?;
    let key = make();
    let mut temp = tempfile::NamedTempFile::new_in(data)?;
    temp.write_all(&key)?;
    crate::store::flush(temp.as_file())?;
    match temp.persist_noclobber(&path) {
        Ok(_) => {
            crate::os::sync_dir(data)?;
            Ok(key)
        }
        Err(error) if error.error.kind() == ErrorKind::AlreadyExists => read(File::open(path)?),
        Err(error) => Err(error.error.into()),
    }
}

/// The host's preferred UDP port, kept beside its key so direct links survive a restart.
pub fn host_port(data: &Path) -> Option<u16> {
    fs::read_to_string(data.join("remote-endpoint.port"))
        .ok()?
        .trim()
        .parse()
        .ok()
        .filter(|&port| port != 0)
}

pub fn save_host_port(data: &Path, port: u16) -> Result<()> {
    if port == 0 {
        return Ok(());
    }
    fs::create_dir_all(data)?;
    crate::store::atomic(
        &data.join("remote-endpoint.port"),
        port.to_string().as_bytes(),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_for_decodes_hex_endpoints_and_falls_back_for_other_ids() {
        let raw = [0xab; 32];
        assert_eq!(fingerprint_for(&"ab".repeat(32)), fingerprint(&raw));
        assert_eq!(fingerprint_for(&"AB".repeat(32)), fingerprint(&raw));
        assert_eq!(
            fingerprint_for("replacement-endpoint"),
            fingerprint(b"replacement-endpoint")
        );
    }

    #[test]
    fn both_sides_read_the_same_words_and_a_third_key_reads_others() {
        let [host, laptop, other] = ["ab", "CD", "ef"].map(|k| k.repeat(32));
        let words = shared_words(&host, &laptop);
        assert_eq!(shared_words(&laptop.to_lowercase(), &host), words);
        assert_ne!(shared_words(&host, &other), words);
        assert_ne!(fingerprint_for(&laptop), words);
        let old = format!(
            r#"{{"id":"1","endpoint":"{laptop}","name":"Laptop","expires_at":{{"secs_since_epoch":0,"nanos_since_epoch":0}}}}"#
        );
        let mut knock: Knock = serde_json::from_str(&old).unwrap();
        assert_eq!(knock.words(), fingerprint_for(&laptop));
        knock.host = Some(host);
        assert_eq!(knock.words(), words);
    }

    #[test]
    fn invitation_round_trips_and_validates_fields() {
        let inv = Invitation {
            name: "Home".into(),
            host: "01".repeat(32),
            code: "abcd1234".repeat(8),
            workspace: "ws-1".into(),
            relays: vec!["https://relay.example.dev/".into()],
            addrs: vec!["127.0.0.1:4433".into()],
            grants: vec![],
            expires_at: Some(1_800_000_000),
            ttl: Some(300),
        };
        let encoded = inv.encode().unwrap();
        assert!(encoded.starts_with(INVITE_PREFIX));
        let decoded = Invitation::decode(&format!(" {encoded}\n")).unwrap();
        assert_eq!(decoded, inv);
        assert_eq!(decoded.fingerprint(), fingerprint(&[0x01; 32]));
        let older = format!(
            "{INVITE_PREFIX}{}",
            base64::encode_url_no_pad(br#"{"n":"Home","h":"01","c":"code","e":1800000000}"#)
        );
        let older = Invitation::decode(&older).unwrap();
        assert_eq!(older.expires_at, Some(1_800_000_000));
        assert_eq!(older.ttl, None);
        assert!(Invitation::decode("").is_err());
        assert!(Invitation::decode("not-an-invite").is_err());
    }

    #[test]
    fn the_host_identity_survives_restart_and_a_damaged_key_is_refused() {
        let data = tempfile::tempdir().unwrap();
        assert_eq!(host_key(data.path(), || [7; 32]).unwrap(), [7; 32]);
        assert_eq!(host_key(data.path(), || [8; 32]).unwrap(), [7; 32]);
        let path = data.path().join("remote-endpoint.key");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
        fs::write(path, b"damaged").unwrap();
        assert!(host_key(data.path(), || [8; 32]).is_err());
    }
}
