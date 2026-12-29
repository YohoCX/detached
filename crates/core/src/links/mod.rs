//! Link safety policy: scheme allowlist, character checks, and local file checks.
//! Ported from shellio's link policy and URL opener checks (MIT, see `LICENSE-shellio.txt`).

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::os;
use crate::owner::DisplayEnv;

#[cfg(test)]
mod tests;

/// How a link was presented to the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LinkKind {
    /// A hyperlink whose visible label may differ from its target (Markdown, OSC 8, UI button).
    Hyperlink,
    /// A URL or path recognized directly in visible text.
    Text,
}

/// Target produced when a link passes [`policy`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkTarget {
    /// Allowed `http`, `https`, or `mailto` address.
    Address(String),
    /// Local path that must pass [`file_check`] before opening.
    File(PathBuf),
}

/// Reason a link was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    Empty,
    /// Scheme outside the allowlist, lowercased.
    Scheme(String),
    /// Control, invisible, or bidi spoofing characters.
    Characters,
    /// Invalid UTF-8 or malformed percent-encoding.
    Encoding,
    /// `http` or `https` address without a host.
    NoHost,
    /// `mailto` address without a recipient.
    NoRecipient,
    /// Path without a scheme that is not absolute or under `~/`.
    RelativePath,
    /// Remote `file://` host or UNC/network path.
    RemoteFile,
    /// Target file or directory does not exist.
    Missing,
    /// File has the executable bit set.
    Executable,
    /// Application bundle.
    Application,
    /// Document or binary type that runs code or redirects without checks when opened.
    RunsCode,
    /// Script reached through a hyperlink whose visible label can hide the path.
    Script,
}

impl Refusal {
    /// Short explanation for a notice body.
    pub fn reason(&self) -> String {
        match self {
            Refusal::Empty => "empty address".to_owned(),
            Refusal::Scheme(scheme) => format!("scheme {scheme} is not supported"),
            Refusal::Characters => "address contains control or invisible characters".to_owned(),
            Refusal::Encoding => "address is not valid UTF-8".to_owned(),
            Refusal::NoHost => "address has no host".to_owned(),
            Refusal::NoRecipient => "mailto address has no recipient".to_owned(),
            Refusal::RelativePath => "path is not absolute".to_owned(),
            Refusal::RemoteFile => "file is not on this computer".to_owned(),
            Refusal::Missing => "file does not exist".to_owned(),
            Refusal::Executable => "file is executable".to_owned(),
            Refusal::Application => "target is an application".to_owned(),
            Refusal::RunsCode => "file runs code when opened".to_owned(),
            Refusal::Script => "script from a hyperlink".to_owned(),
        }
    }
}

/// Filesystem facts for [`file_check`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FileFacts {
    pub exists: bool,
    pub directory: bool,
    /// Unix execute bit; ignored for directories.
    pub executable: bool,
    /// Application bundle (e.g. `.app`).
    pub application: bool,
    /// File type that runs code or launches another target without checks when opened.
    pub runs_code: bool,
    /// Script file whose default handler may execute it.
    pub script: bool,
}

const APP_EXTS: &[&str] = &["app"];

const RUNS_CODE_EXTS: &[&str] = &[
    "webloc", "fileloc", "inetloc", "ftploc", "mailloc", "newsloc", "afploc", "terminal",
    "command", "tool", "action", "workflow", "pkg", "mpkg", "dmg", "scptd", "jar", "jnlp",
    "desktop", "appimage", "exe", "com", "bat", "cmd", "msi", "msp", "msu", "scr", "pif", "hta",
    "lnk", "url", "reg", "msc", "cpl", "wsf", "wsh", "vbe", "vbs", "jse",
];

const SCRIPT_EXTS: &[&str] = &[
    "command",
    "tool",
    "sh",
    "bash",
    "zsh",
    "fish",
    "ksh",
    "csh",
    "tcsh",
    "py",
    "pyw",
    "rb",
    "pl",
    "pm",
    "php",
    "lua",
    "awk",
    "js",
    "mjs",
    "cjs",
    "applescript",
    "scpt",
    "osa",
    "ps1",
    "psm1",
    "psd1",
];

/// Pure link policy: allowlists `http`, `https`, `mailto`, local `file://`, and absolute or `~/`
/// paths while refusing control, invisible, and bidi characters.
pub fn policy(url: &str, home: Option<&Path>) -> std::result::Result<LinkTarget, Refusal> {
    policy_on(url, home, cfg!(windows))
}

/// Like [`policy`], with `windows` selecting whether drive-letter paths count as local files.
pub fn policy_on(
    url: &str,
    home: Option<&Path>,
    windows: bool,
) -> std::result::Result<LinkTarget, Refusal> {
    if url.is_empty() {
        return Err(Refusal::Empty);
    }
    if url.contains(char::REPLACEMENT_CHARACTER) {
        return Err(Refusal::Encoding);
    }
    if url.chars().any(forbidden) {
        return Err(Refusal::Characters);
    }
    if is_network_path(url.as_bytes()) {
        return Err(Refusal::RemoteFile);
    }
    if url.starts_with('/') {
        return Ok(LinkTarget::File(PathBuf::from(url)));
    }
    if let Some(rest) = url
        .strip_prefix("~/")
        .or_else(|| windows.then(|| url.strip_prefix(r"~\")).flatten())
    {
        if rest.starts_with(['/', '\\']) {
            return Err(Refusal::RelativePath);
        }
        let home = home.ok_or(Refusal::Missing)?;
        return Ok(LinkTarget::File(home.join(rest)));
    }
    if windows && crate::any_path::is_drive(url) {
        return Ok(LinkTarget::File(PathBuf::from(url)));
    }
    let Some((scheme, rest)) = split_scheme(url) else {
        return Err(Refusal::RelativePath);
    };
    match scheme.as_str() {
        "http" | "https" => {
            if host(rest).is_some_and(|h| !h.is_empty()) {
                Ok(LinkTarget::Address(url.to_owned()))
            } else {
                Err(Refusal::NoHost)
            }
        }
        "mailto" => {
            let recipient = rest.split('?').next().unwrap_or_default();
            if recipient.trim().is_empty() {
                Err(Refusal::NoRecipient)
            } else {
                Ok(LinkTarget::Address(url.to_owned()))
            }
        }
        "file" => file_path_for(rest, windows).map(LinkTarget::File),
        _ => Err(Refusal::Scheme(scheme)),
    }
}

/// Decides whether a local file described by `facts` may be opened for `kind`.
pub fn file_check(facts: FileFacts, kind: LinkKind) -> std::result::Result<(), Refusal> {
    if !facts.exists {
        Err(Refusal::Missing)
    } else if facts.application {
        Err(Refusal::Application)
    } else if facts.executable && !facts.directory {
        Err(Refusal::Executable)
    } else if facts.runs_code {
        Err(Refusal::RunsCode)
    } else if facts.directory {
        Ok(())
    // Windows has no exec bit, so a script's default handler would run it from any link.
    } else if facts.script && (kind == LinkKind::Hyperlink || cfg!(windows)) {
        Err(Refusal::Script)
    } else {
        Ok(())
    }
}

fn facts_of_real(real: &Path) -> FileFacts {
    let Ok(metadata) = std::fs::metadata(real) else {
        return FileFacts::default();
    };
    let ext = real
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let has_ext = |list: &[&str]| ext.as_deref().is_some_and(|e| list.contains(&e));
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    };
    #[cfg(not(unix))]
    let executable = false;
    FileFacts {
        exists: true,
        directory: metadata.is_dir(),
        executable,
        application: has_ext(APP_EXTS),
        runs_code: has_ext(RUNS_CODE_EXTS),
        script: has_ext(SCRIPT_EXTS),
    }
}

fn resolve_file(path: &Path, kind: LinkKind) -> std::result::Result<PathBuf, Refusal> {
    if is_network_path(path.as_os_str().as_encoded_bytes()) {
        return Err(Refusal::RemoteFile);
    }
    if path.to_string_lossy().chars().any(forbidden) {
        return Err(Refusal::Characters);
    }
    let real = os::canonical(path).map_err(|_| Refusal::Missing)?;
    if is_network_path(real.as_os_str().as_encoded_bytes()) {
        return Err(Refusal::RemoteFile);
    }
    if real.to_string_lossy().chars().any(forbidden) {
        return Err(Refusal::Characters);
    }
    file_check(facts_of_real(&real), kind)?;
    Ok(real)
}

/// Checks `path` under [`LinkKind::Hyperlink`] and opens it with the system default app.
pub fn open_file(path: &Path, display: Option<&DisplayEnv>) -> Result<()> {
    open_file_as(path, LinkKind::Hyperlink, display)
}

/// Checks `path` under `kind` and opens its canonical target with the system default app.
pub fn open_file_as(path: &Path, kind: LinkKind, display: Option<&DisplayEnv>) -> Result<()> {
    let real = resolve_file(path, kind).map_err(|refusal| Error::Other(refusal.reason()))?;
    os::open_path(&real, display)
}

fn forbidden(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{00AD}'
                | '\u{034F}'
                | '\u{061C}'
                | '\u{115F}'
                | '\u{1160}'
                | '\u{17B4}'
                | '\u{17B5}'
                | '\u{180B}'..='\u{180F}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{3164}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{FEFF}'
                | '\u{FFA0}'
                | '\u{FFF0}'..='\u{FFFB}'
                | '\u{1D173}'..='\u{1D17A}'
                | '\u{E0000}'..='\u{E0FFF}'
        )
}

/// Whether raw path bytes start with a UNC, protocol-relative, or NT object-manager prefix.
pub fn is_network_path(bytes: &[u8]) -> bool {
    matches!(bytes, [b'/' | b'\\', b'/' | b'\\', ..]) || bytes.starts_with(br"\??\")
}

/// Splits a trailing line place (`:n`, `:n:m`, `:n-m`, `#Ln`, `#Ln-Lm`, `#LnCm`) off `text`.
pub fn split_place(text: &str) -> (&str, Option<u32>) {
    if is_remote_url(text) {
        return (text, None);
    }
    if let Some((head, anchor)) = text.rsplit_once('#')
        && let Some(line) = hash_line(anchor)
    {
        return (head, Some(line));
    }
    let Some((head, tail)) = text.rsplit_once(':') else {
        return (text, None);
    };
    if head.is_empty() {
        return (text, None);
    }
    if let Some((start, end)) = tail.split_once('-') {
        return match (parse_pos(start), parse_pos(end)) {
            (Some(line), Some(_)) => (head, Some(line)),
            _ => (text, None),
        };
    }
    let Some(num) = parse_pos(tail) else {
        return (text, None);
    };
    if let Some((path, line_str)) = head.rsplit_once(':')
        && is_digits(line_str)
    {
        return match parse_pos(line_str) {
            Some(line) if !path.is_empty() => (path, Some(line)),
            _ => (text, None),
        };
    }
    (head, Some(num))
}

fn is_remote_url(text: &str) -> bool {
    split_scheme(text).is_some_and(|(scheme, rest)| scheme != "file" && rest.starts_with("//"))
}

fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn parse_pos(s: &str) -> Option<u32> {
    is_digits(s)
        .then(|| s.parse::<u32>().ok())
        .flatten()
        .filter(|&n| n > 0)
}

fn hash_line(anchor: &str) -> Option<u32> {
    let rest = anchor.strip_prefix('L')?;
    if let Some(n) = parse_pos(rest) {
        return Some(n);
    }
    if let Some((a, b)) = rest.split_once("-L") {
        return parse_pos(a).filter(|_| parse_pos(b).is_some());
    }
    if let Some((a, b)) = rest.split_once('C') {
        return parse_pos(a).filter(|_| parse_pos(b).is_some());
    }
    None
}

fn split_scheme(url: &str) -> Option<(String, &str)> {
    let (scheme, rest) = url.split_once(':')?;
    let mut chars = scheme.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic()
        || !chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'))
    {
        return None;
    }
    Some((scheme.to_ascii_lowercase(), rest))
}

fn host(rest: &str) -> Option<&str> {
    let authority = rest.strip_prefix("//")?;
    let end = authority.find(['/', '?', '#']).unwrap_or(authority.len());
    let authority = &authority[..end];
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    if host.starts_with('[') {
        return Some(
            host.split_once(']')
                .map_or(host, |(ip, _)| ip)
                .trim_start_matches('['),
        );
    }
    Some(host.split(':').next().unwrap_or_default())
}

fn file_path_for(rest: &str, windows: bool) -> std::result::Result<PathBuf, Refusal> {
    let end = rest.find(['?', '#']).unwrap_or(rest.len());
    let rest = &rest[..end];
    let path = match rest.strip_prefix("//") {
        Some(authority) => {
            let slash = authority.find('/').unwrap_or(authority.len());
            let (host, path) = authority.split_at(slash);
            if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
                return Err(Refusal::RemoteFile);
            }
            path
        }
        None => rest,
    };
    if !path.starts_with('/') {
        return Err(Refusal::RelativePath);
    }
    let decoded = percent_decode(path).ok_or(Refusal::Encoding)?;
    if decoded.chars().any(forbidden) {
        return Err(Refusal::Characters);
    }
    if is_network_path(decoded.as_bytes()) {
        return Err(Refusal::RemoteFile);
    }
    // Strip the leading `/` in `file:///C:/...` on Windows.
    let local = decoded
        .strip_prefix('/')
        .filter(|tail| windows && crate::any_path::is_drive(tail))
        .unwrap_or(&decoded);
    Ok(PathBuf::from(local))
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes.get(i + 1..i + 3)?;
            let hex = std::str::from_utf8(hex).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}
