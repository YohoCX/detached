//! OSC 7 directory parser (`file://<host><path>`), ported from shellio (MIT).

use std::fmt;

/// Why an OSC 7 value was rejected as a local working directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PwdRejected {
    /// Value is not a `file://` URI.
    NotFileUri,
    /// `<host>` belongs to another machine (e.g. a remote SSH shell).
    ForeignHost(String),
    /// `%` not followed by two hexadecimal digits.
    BadEscape,
    /// Path is empty or does not start with `/`.
    NotAbsolute,
    /// Path contains a NUL byte.
    Nul,
    /// Decoded path is not valid UTF-8.
    NotUtf8,
}

impl fmt::Display for PwdRejected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFileUri => f.write_str("not a file:// URI"),
            Self::ForeignHost(host) => write!(f, "foreign host {host:?}"),
            Self::BadEscape => f.write_str("invalid percent-encoding"),
            Self::NotAbsolute => f.write_str("path is not absolute"),
            Self::Nul => f.write_str("NUL byte in path"),
            Self::NotUtf8 => f.write_str("path is not valid UTF-8"),
        }
    }
}

impl std::error::Error for PwdRejected {}

const SCHEME: &[u8] = b"file://";

/// Parses an OSC 7 `file://<host><path>` URI against `hostname`.
pub fn parse_osc7(raw: &[u8], hostname: &str) -> Result<String, PwdRejected> {
    let rest = match raw.split_at_checked(SCHEME.len()) {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case(SCHEME) => rest,
        _ => return Err(PwdRejected::NotFileUri),
    };
    let slash = rest.iter().position(|&b| b == b'/');
    let (host, path) = rest.split_at(slash.unwrap_or(rest.len()));
    if !(host.is_empty()
        || host.eq_ignore_ascii_case(b"localhost")
        || (!hostname.is_empty() && host.eq_ignore_ascii_case(hostname.as_bytes())))
    {
        return Err(PwdRejected::ForeignHost(
            String::from_utf8_lossy(host).into_owned(),
        ));
    }
    if path.is_empty() {
        return Err(PwdRejected::NotAbsolute);
    }
    let decoded = percent_decode(path)?;
    if decoded.contains(&0) {
        return Err(PwdRejected::Nul);
    }
    let path = String::from_utf8(decoded).map_err(|_| PwdRejected::NotUtf8)?;
    #[cfg(windows)]
    if strip_drive_slash(&path).len() != path.len() {
        return Ok(path[1..].to_owned());
    }
    Ok(path)
}

#[cfg(any(windows, test))]
fn strip_drive_slash(path: &str) -> &str {
    match path.as_bytes() {
        [b'/', drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic() => &path[1..],
        _ => path,
    }
}

fn percent_decode(bytes: &[u8]) -> Result<Vec<u8>, PwdRejected> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut rest = bytes;
    while let Some((&byte, tail)) = rest.split_first() {
        if byte == b'%' {
            let [high, low, ..] = tail else {
                return Err(PwdRejected::BadEscape);
            };
            let (Some(high), Some(low)) = (hex(*high), hex(*low)) else {
                return Err(PwdRejected::BadEscape);
            };
            out.push(high << 4 | low);
            rest = &tail[2..];
        } else {
            out.push(byte);
            rest = tail;
        }
    }
    Ok(out)
}

fn hex(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        b'A'..=b'F' => Some(digit - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: &str = "studio.local";

    #[test]
    fn local_hosts_are_accepted() {
        for raw in [
            "file:///Users/me",
            "file://localhost/Users/me",
            "file://LocalHost/Users/me",
            "file://studio.local/Users/me",
            "file://Studio.Local/Users/me",
            "FILE:///Users/me",
        ] {
            assert_eq!(
                parse_osc7(raw.as_bytes(), HOST).as_deref(),
                Ok("/Users/me"),
                "{raw}"
            );
        }
    }

    #[test]
    fn a_foreign_host_is_rejected() {
        assert_eq!(
            parse_osc7(b"file://build-box/home/me", HOST),
            Err(PwdRejected::ForeignHost("build-box".to_owned()))
        );
        assert_eq!(
            parse_osc7(b"file://studio/Users/me", HOST),
            Err(PwdRejected::ForeignHost("studio".to_owned()))
        );
    }

    #[test]
    fn percent_escapes_are_decoded() {
        assert_eq!(
            parse_osc7(
                b"file:///tmp/%D0%BF%D0%B0%D0%BF%D0%BA%D0%B0%20with%20space",
                HOST
            )
            .as_deref(),
            Ok("/tmp/папка with space")
        );
        assert_eq!(
            parse_osc7("file:///tmp/папка with space".as_bytes(), HOST).as_deref(),
            Ok("/tmp/папка with space")
        );
        assert_eq!(
            parse_osc7(b"file:///tmp/a%2fb%25c%3F%23", HOST).as_deref(),
            Ok("/tmp/a/b%c?#")
        );
        assert_eq!(
            parse_osc7(b"file:///tmp/a?b#c", HOST).as_deref(),
            Ok("/tmp/a?b#c")
        );
    }

    #[test]
    fn broken_escapes_nul_and_non_utf8_are_rejected() {
        for raw in [&b"file:///tmp/%"[..], b"file:///tmp/%4", b"file:///tmp/%zz"] {
            assert_eq!(
                parse_osc7(raw, HOST),
                Err(PwdRejected::BadEscape),
                "{raw:?}"
            );
        }
        assert_eq!(
            parse_osc7(b"file:///tmp/a%00b", HOST),
            Err(PwdRejected::Nul)
        );
        assert_eq!(
            parse_osc7(b"file:///tmp/%FF", HOST),
            Err(PwdRejected::NotUtf8)
        );
        assert_eq!(
            parse_osc7(b"file:///tmp/\xff", HOST),
            Err(PwdRejected::NotUtf8)
        );
    }

    #[test]
    fn values_that_are_not_absolute_file_uris_are_rejected() {
        for raw in [
            &b""[..],
            b"/Users/me",
            b"file:/Users/me",
            b"http://h/x",
            b"fil",
        ] {
            assert_eq!(
                parse_osc7(raw, HOST),
                Err(PwdRejected::NotFileUri),
                "{raw:?}"
            );
        }
        for raw in [&b"file://"[..], b"file://localhost"] {
            assert_eq!(
                parse_osc7(raw, HOST),
                Err(PwdRejected::NotAbsolute),
                "{raw:?}"
            );
        }
        assert_eq!(parse_osc7(b"file:///", HOST).as_deref(), Ok("/"));
    }

    #[test]
    fn rejections_format_in_english() {
        assert_eq!(
            PwdRejected::ForeignHost("h".to_owned()).to_string(),
            "foreign host \"h\""
        );
        assert_eq!(PwdRejected::NotUtf8.to_string(), "path is not valid UTF-8");
    }

    #[test]
    fn windows_drive_paths_lose_their_leading_slash() {
        assert_eq!(strip_drive_slash("/C:/Users/me"), "C:/Users/me");
        assert_eq!(strip_drive_slash("/c:/"), "c:/");
        assert_eq!(strip_drive_slash(r"/D:\work\repo"), r"D:\work\repo");
        assert_eq!(strip_drive_slash("/Users/me"), "/Users/me");
        assert_eq!(strip_drive_slash("/"), "/");
        assert_eq!(strip_drive_slash("/1:/bad"), "/1:/bad");
        #[cfg(windows)]
        {
            assert_eq!(
                parse_osc7(b"file:///C:/Users/me", "MYPC").as_deref(),
                Ok("C:/Users/me")
            );
            assert_eq!(
                parse_osc7(b"file://MYPC/C%3A/Users/me", "MYPC").as_deref(),
                Ok("C:/Users/me")
            );
        }
    }
}
