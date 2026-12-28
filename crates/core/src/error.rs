use std::fmt;

use crate::said::Refusal;

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Json(serde_json::Error),
    Git {
        code: i32,
        stderr: String,
    },
    OutputLimit {
        limit: usize,
    },
    ProcessExists(String),
    DirtyWorktree(String),
    PartialWorktreeRemoval(String),
    Cancelled,
    /// What a person can mend on the spot.
    Refused(Refusal),
    /// The talk with another machine broke off.
    Link(&'static str),
    Other(String),
}

impl Error {
    /// An error of another machine, which comes as its words.
    pub fn said(words: String) -> Self {
        match words.into() {
            Refusal::Other(words) => Self::Other(words),
            refusal => Self::Refused(refusal),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => err.fmt(f),
            Self::Json(err) => err.fmt(f),
            Self::Git { stderr, .. } => f.write_str(stderr),
            Self::OutputLimit { limit } => write!(f, "git output exceeded {limit} bytes"),
            Self::ProcessExists(name) => write!(f, "A process named \"{name}\" already exists."),
            Self::DirtyWorktree(msg) | Self::PartialWorktreeRemoval(msg) | Self::Other(msg) => {
                f.write_str(msg)
            }
            Self::Cancelled => f.write_str("cancelled"),
            Self::Refused(why) => why.fmt(f),
            Self::Link(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::Json(err) => Some(err),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<serde_json::Error> for Error {
    fn from(err: serde_json::Error) -> Self {
        Self::Json(err)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Why `url` could not be read; in plain words where the server is away.
pub(crate) fn unread(url: &str, e: &ureq::Error) -> Error {
    use std::io::ErrorKind::ConnectionRefused;
    /// Windows' code for a name that is not known; others say it in words alone.
    const NO_HOST: i32 = 11001;
    let host = url.split('/').nth(2).unwrap_or(url);
    let not_found = |e: &std::io::Error| {
        e.raw_os_error() == Some(NO_HOST) || e.to_string().starts_with("failed to lookup address")
    };
    Error::Other(match e {
        ureq::Error::HostNotFound => format!("{host} is not found"),
        ureq::Error::Io(e) if not_found(e) => format!("{host} is not found"),
        ureq::Error::ConnectionFailed => format!("{host} cannot be reached"),
        ureq::Error::Io(e) if e.kind() == ConnectionRefused => {
            format!("{host} cannot be reached")
        }
        ureq::Error::Timeout(_) => format!("{host} did not answer in time"),
        e => format!("{url}: {e}"),
    })
}

pub(crate) mod result_message {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::{Error, Result};

    pub fn serialize<T: Serialize, S: Serializer>(
        result: &Result<T>,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        result
            .as_ref()
            .map_err(ToString::to_string)
            .serialize(serializer)
    }

    pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Result<T>, D::Error> {
        std::result::Result::<T, String>::deserialize(deserializer)
            .map(|result| result.map_err(Error::said))
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error as _;

    use super::Error;

    #[test]
    fn displays_every_variant_and_exposes_sources() {
        let io_err = Error::from(std::io::Error::other("disk full"));
        assert_eq!(io_err.to_string(), "disk full");
        assert!(io_err.source().is_some());

        let json_err = Error::from(serde_json::from_str::<u32>("nope").unwrap_err());
        assert!(json_err.source().is_some());

        assert_eq!(
            Error::Git {
                code: 128,
                stderr: "fatal".into(),
            }
            .to_string(),
            "fatal"
        );
        assert_eq!(
            Error::OutputLimit { limit: 64 }.to_string(),
            "git output exceeded 64 bytes"
        );
        assert_eq!(
            Error::ProcessExists("dev".into()).to_string(),
            "A process named \"dev\" already exists."
        );
        assert_eq!(Error::DirtyWorktree("dirty".into()).to_string(), "dirty");
        assert_eq!(
            Error::PartialWorktreeRemoval("partial".into()).to_string(),
            "partial"
        );
        assert_eq!(Error::Cancelled.to_string(), "cancelled");
        let other = Error::Other("boom".into());
        assert_eq!(other.to_string(), "boom");
        assert!(other.source().is_none());
    }

    #[test]
    fn a_server_that_is_away_is_said_in_plain_words() {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let shut = format!("http://{}/api", port.local_addr().unwrap());
        drop(port);
        let refused = ureq::get(&shut).call().unwrap_err();
        let lookup = std::io::Error::other("failed to lookup address");
        let windows = std::io::Error::from_raw_os_error(11001);
        for (e, says) in [
            (refused, "cannot be reached"),
            (ureq::Error::HostNotFound, "is not found"),
            (ureq::Error::Io(lookup), "is not found"),
            (ureq::Error::Io(windows), "is not found"),
        ] {
            let host = shut.split('/').nth(2).unwrap();
            assert_eq!(
                super::unread(&shut, &e).to_string(),
                format!("{host} {says}")
            );
        }
    }
}
