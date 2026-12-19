#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Json(#[from] serde_json::Error),
    #[error("{stderr}")]
    Git { code: i32, stderr: String },
    #[error("git output exceeded {limit} bytes")]
    OutputLimit { limit: usize },
    #[error("A process named \"{0}\" already exists.")]
    ProcessExists(String),
    #[error("{0}")]
    DirtyWorktree(String),
    #[error("{0}")]
    PartialWorktreeRemoval(String),
    #[error("cancelled")]
    Cancelled,
    #[error("{0}")]
    Other(String),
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
