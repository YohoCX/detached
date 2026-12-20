use std::fmt;

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Json(serde_json::Error),
    Git { code: i32, stderr: String },
    OutputLimit { limit: usize },
    ProcessExists(String),
    DirtyWorktree(String),
    PartialWorktreeRemoval(String),
    Cancelled,
    Other(String),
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
            .map(|result| result.map_err(Error::Other))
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
}
