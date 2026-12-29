//! Signed HTTPS messages for an owner-operated relay.

use std::collections::BTreeSet;

use iroh_base::Signature;
pub use iroh_base::{EndpointId, SecretKey};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

pub const IDENTITY_PATH: &str = "/v1/identity";
pub const ENROLL_PATH: &str = "/v1/enroll";
pub const ALLOWLIST_PATH: &str = "/v1/allowlist";
pub const ADMISSION_PATH: &str = "/v1/admissions";
pub const ENROLL_DOMAIN: &[u8] = b"detached relay enroll v1\0";
pub const ALLOWLIST_DOMAIN: &[u8] = b"detached relay allowlist v1\0";
pub const ADMISSION_DOMAIN: &[u8] = b"detached relay admission v1\0";
pub const GRANT_DOMAIN: &[u8] = b"detached relay grant v1\0";
pub const INVITE_SECONDS: u64 = 300;
pub const CLOCK_SKEW_SECONDS: u64 = 60;
const CODE_PREFIX: &str = "dtch-srv-1:";

pub fn enrollment_code(domain: &str, code: &[u8; 32]) -> String {
    format!(
        "{CODE_PREFIX}{}:{}",
        domain.to_ascii_lowercase(),
        hex_encode(code)
    )
}

pub fn parse_enrollment_code(code: &str) -> Option<(&str, [u8; 32])> {
    let (domain, encoded) = code.trim().strip_prefix(CODE_PREFIX)?.split_once(':')?;
    let code = hex_decode_32(encoded)?;
    (!domain.is_empty()).then_some((domain, code))
}

fn hex_encode(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(DIGITS[usize::from(b >> 4)] as char);
        out.push(DIGITS[usize::from(b & 0x0f)] as char);
    }
    out
}

fn hex_decode_32(s: &str) -> Option<[u8; 32]> {
    let bytes = s.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let nibble = |b| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    };
    let mut out = [0; 32];
    for (slot, [hi, lo]) in out.iter_mut().zip(bytes.as_chunks::<2>().0) {
        *slot = (nibble(*hi)? << 4) | nibble(*lo)?;
    }
    Some(out)
}

#[derive(Serialize, Deserialize)]
pub struct Identity {
    pub relay: EndpointId,
    pub fingerprint: [String; 4],
}

pub fn fingerprint(bytes: &[u8]) -> [String; 4] {
    let hash = blake3::hash(bytes);
    std::array::from_fn(|i| WORDS[usize::from(hash.as_bytes()[i])].into())
}

impl Identity {
    pub fn new(relay: EndpointId) -> Self {
        Self {
            relay,
            fingerprint: fingerprint(relay.as_bytes()),
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Signed {
    payload: String,
    signature: Signature,
}

#[derive(Serialize, Deserialize)]
pub struct Message<T> {
    pub relay: EndpointId,
    pub endpoint: EndpointId,
    pub body: T,
}

impl Signed {
    pub fn sign(
        key: &SecretKey,
        relay: EndpointId,
        domain: &[u8],
        body: impl Serialize,
    ) -> serde_json::Result<Self> {
        let payload = serde_json::to_string(&Message {
            relay,
            endpoint: key.public(),
            body,
        })?;
        let signature = key.sign(&[domain, payload.as_bytes()].concat());
        Ok(Self { payload, signature })
    }

    pub fn verify<T: DeserializeOwned>(
        &self,
        relay: EndpointId,
        domain: &[u8],
    ) -> Option<Message<T>> {
        let message: Message<T> = serde_json::from_str(&self.payload).ok()?;
        if message.relay != relay {
            return None;
        }
        message
            .endpoint
            .verify(&[domain, self.payload.as_bytes()].concat(), &self.signature)
            .ok()?;
        Some(message)
    }
}

#[derive(Serialize, Deserialize)]
pub struct Enroll {
    pub proof: [u8; 32],
}

impl Enroll {
    pub fn new(code: &[u8; 32], relay: EndpointId, host: EndpointId) -> Self {
        let mut proof = blake3::Hasher::new_keyed(code);
        proof.update(b"detached relay enrollment code v1\0");
        proof.update(relay.as_bytes());
        proof.update(host.as_bytes());
        Self {
            proof: *proof.finalize().as_bytes(),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub revision: u64,
    pub enabled: bool,
    pub devices: BTreeSet<EndpointId>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AllowlistRequest {
    Status,
    Sync(Snapshot),
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Grant {
    pub nonce: [u8; 32],
    pub revision: u64,
    pub expires_at: u64,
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
