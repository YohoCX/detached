use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use ureq::http::Request;

use super::JiraAvatar;
use super::client::Client;
use crate::error::{Error, Result};
use crate::forge;
use crate::hash::Sha256;
use crate::state::AppState;

const AVATAR_MAX_BYTES: u64 = 1 << 20;
pub(crate) const AVATAR_TTL: Duration = Duration::from_secs(7 * 24 * 3600);
const AVATAR_TYPES: [(&str, &str); 5] = [
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("webp", "image/webp"),
    ("gif", "image/gif"),
    ("svg", "image/svg+xml"),
];

/// Fetches a Jira user avatar through the account's auth, caching bytes under `state.cache_dir`.
pub fn fetch_avatar(state: &AppState, account_id: Option<&str>, url: &str) -> Result<JiraAvatar> {
    let url = url.trim();
    if !allowed_avatar_url(url) {
        return Err(Error::Other("Invalid Jira avatar URL".into()));
    }
    let client = Client::open(state, account_id)?;
    let dir = state.cache_dir.join("jira-avatars");
    let key = avatar_cache_key(&client.account.id, url);
    if let Some(cached) = read_cached_avatar(&dir, &key) {
        return Ok(cached);
    }
    let avatar = client.get_avatar(url)?;
    write_cached_avatar(&dir, &key, &avatar);
    Ok(avatar)
}

impl Client {
    fn get_avatar(&self, url: &str) -> Result<JiraAvatar> {
        let mut current = url.to_string();
        let agent = forge::http::agent(false);
        for _ in 0..4 {
            if !allowed_avatar_url(&current) {
                return Err(Error::Other("Invalid Jira avatar URL".into()));
            }
            let mut req = Request::builder()
                .method("GET")
                .uri(&current)
                .header("Accept", "image/*");
            if under_base(&current, &self.account.base_url) {
                req = req.header("Authorization", &self.auth);
            }
            let req = req
                .body(Vec::<u8>::new())
                .map_err(|e| Error::Other(e.to_string()))?;
            let fail = |e: ureq::Error| Error::Other(format!("{current}: {e}"));
            let mut resp = agent.run(req).map_err(fail)?;
            let status = resp.status().as_u16();
            if (300..400).contains(&status) {
                let Some(loc) = resp
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|loc| resolve_url(&current, loc))
                else {
                    return Err(Error::Other(format!("{status} invalid avatar redirect")));
                };
                current = loc;
                continue;
            }
            if status >= 400 {
                return Err(Error::Other(format!("avatar fetch failed ({status})")));
            }
            let header_mime = resp
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .and_then(|ct| ct.split(';').next())
                .map(|m| m.trim().to_ascii_lowercase());
            let bytes = resp
                .body_mut()
                .with_config()
                .limit(AVATAR_MAX_BYTES)
                .read_to_vec()
                .map_err(fail)?;
            if bytes.is_empty() {
                return Err(Error::Other("Empty avatar response".into()));
            }
            let mime = sniff_image_mime(&bytes)
                .or_else(|| header_mime.as_deref().and_then(canonical_avatar_mime))
                .ok_or_else(|| Error::Other("Unsupported avatar image format".into()))?;
            return Ok(JiraAvatar {
                mime: mime.to_string(),
                bytes,
            });
        }
        Err(Error::Other("Too many avatar redirects".into()))
    }
}

fn url_origin(url: &str) -> Option<(String, String, Option<u16>)> {
    let uri: ureq::http::Uri = url.parse().ok()?;
    let scheme = uri.scheme_str()?.to_ascii_lowercase();
    let host = uri.host()?.to_ascii_lowercase();
    let port = uri.port_u16().or(match scheme.as_str() {
        "https" => Some(443),
        "http" => Some(80),
        _ => None,
    });
    Some((scheme, host, port))
}

/// Whether `url` is on `base`'s origin and under its path: only there may Jira's credentials go.
pub(super) fn under_base(url: &str, base: &str) -> bool {
    let path = |u: &str| {
        let uri: ureq::http::Uri = u.parse().ok()?;
        Some(uri.path().trim_end_matches('/').to_string())
    };
    let (Some(p), Some(b)) = (path(url), path(base)) else {
        return false;
    };
    url_origin(url).is_some_and(|o| url_origin(base) == Some(o))
        && !(p.split('/')).any(|s| {
            // Tomcat resolves `..;x` and path parameters, so neither may pass for a plain name.
            let s = s.to_ascii_lowercase();
            s.starts_with("..") || s.contains(';') || s.contains("%2e") || s.contains("%3b")
        })
        && (p == b || p.starts_with(&format!("{b}/")))
}

fn allowed_avatar_url(url: &str) -> bool {
    let Some((scheme, host, _)) = url_origin(url) else {
        return false;
    };
    if scheme == "https" {
        return true;
    }
    cfg!(any(test, feature = "e2e"))
        && scheme == "http"
        && matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]")
}

pub(super) fn resolve_url(base: &str, target: &str) -> Option<String> {
    let target = target.trim();
    if target.starts_with("https://") || target.starts_with("http://") {
        return Some(target.to_string());
    }
    if !target.starts_with('/') {
        return None;
    }
    let uri: ureq::http::Uri = base.parse().ok()?;
    let scheme = uri.scheme_str()?;
    if target.starts_with("//") {
        return Some(format!("{scheme}:{target}"));
    }
    let auth = uri.authority()?.as_str();
    Some(format!("{scheme}://{auth}{target}"))
}

fn canonical_avatar_mime(mime: &str) -> Option<&'static str> {
    match mime {
        "image/png" => Some("image/png"),
        "image/jpeg" | "image/jpg" => Some("image/jpeg"),
        "image/webp" => Some("image/webp"),
        "image/gif" => Some("image/gif"),
        "image/svg+xml" => Some("image/svg+xml"),
        _ => None,
    }
}

pub(super) fn sniff_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF8") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if looks_like_svg(bytes) {
        Some("image/svg+xml")
    } else {
        None
    }
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(512)];
    let text = match std::str::from_utf8(head) {
        Ok(t) => t,
        Err(e) if e.error_len().is_none() => {
            std::str::from_utf8(&head[..e.valid_up_to()]).unwrap_or("")
        }
        Err(_) => return false,
    };
    let mut s = text.trim_start_matches('\u{feff}').trim_start();
    loop {
        if let Some(rest) = s.strip_prefix("<?") {
            let Some((_, after)) = rest.split_once("?>") else {
                return false;
            };
            s = after.trim_start();
        } else if let Some(rest) = s.strip_prefix("<!--") {
            let Some((_, after)) = rest.split_once("-->") else {
                return false;
            };
            s = after.trim_start();
        } else if s
            .as_bytes()
            .get(..9)
            .is_some_and(|p| p.eq_ignore_ascii_case(b"<!doctype"))
        {
            let Some((doctype, after)) = s[9..].split_once('>') else {
                return false;
            };
            let kind = doctype.trim_start();
            if !kind
                .as_bytes()
                .get(..3)
                .is_some_and(|p| p.eq_ignore_ascii_case(b"svg"))
                || kind
                    .as_bytes()
                    .get(3)
                    .is_some_and(|b| !b.is_ascii_whitespace())
            {
                return false;
            }
            s = after.trim_start();
        } else {
            break;
        }
    }
    s.as_bytes()
        .get(..4)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"<svg"))
        && s.as_bytes()
            .get(4)
            .is_some_and(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/'))
}

pub(super) fn avatar_cache_key(account_id: &str, url: &str) -> String {
    let mut h = Sha256::new();
    h.update(account_id.as_bytes());
    h.update(b"\0");
    h.update(url.as_bytes());
    h.finalize_hex()
}

fn read_cached_avatar(dir: &Path, key: &str) -> Option<JiraAvatar> {
    let now = SystemTime::now();
    for (ext, mime) in AVATAR_TYPES {
        let path = dir.join(format!("{key}.{ext}"));
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age > AVATAR_TTL)
        {
            continue;
        }
        if let Ok(bytes) = fs::read(&path)
            && !bytes.is_empty()
        {
            return Some(JiraAvatar {
                mime: mime.to_string(),
                bytes,
            });
        }
    }
    None
}

fn write_cached_avatar(dir: &Path, key: &str, avatar: &JiraAvatar) {
    let Some((ext, _)) = AVATAR_TYPES.iter().find(|(_, m)| *m == avatar.mime) else {
        return;
    };
    if fs::create_dir_all(dir).is_err() {
        return;
    }
    let dest = dir.join(format!("{key}.{ext}"));
    let _ = crate::store::atomic(&dest, &avatar.bytes);
}
