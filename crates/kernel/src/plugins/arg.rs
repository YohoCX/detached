use std::ffi::OsString;
use std::path::PathBuf;

use detached_core::error::{Error, Result};
use serde::{Deserialize, Serialize};

/// Wire form of `OsString`, matching serde's 0.11.3 representation on both OSes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Arg {
    Unix(Vec<u8>),
    Windows(Vec<u16>),
}

impl Arg {
    pub fn text(&self) -> String {
        match self {
            Self::Unix(bytes) => String::from_utf8_lossy(bytes).into_owned(),
            Self::Windows(units) => String::from_utf16_lossy(units),
        }
    }

    pub(crate) fn from_os_vec(args: Vec<OsString>) -> Vec<Self> {
        args.into_iter().map(Self::from).collect()
    }

    pub(crate) fn to_os(&self) -> Option<OsString> {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            match self {
                Self::Unix(bytes) => Some(OsString::from_vec(bytes.clone())),
                Self::Windows(_) => None,
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt;
            match self {
                Self::Windows(units) => Some(OsString::from_wide(units)),
                Self::Unix(_) => None,
            }
        }
    }
}

impl From<OsString> for Arg {
    fn from(value: OsString) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            Self::Unix(value.into_vec())
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            Self::Windows(value.encode_wide().collect())
        }
    }
}

impl From<&str> for Arg {
    fn from(value: &str) -> Self {
        Self::from(OsString::from(value))
    }
}

#[derive(Serialize, Deserialize)]
pub struct CommandPreview {
    pub program: PathBuf,
    pub args: Vec<Arg>,
    pub confirmation: Option<String>,
    pub title: String,
}

impl CommandPreview {
    pub(crate) fn args_os(&self) -> Result<Vec<OsString>> {
        self.args
            .iter()
            .map(Arg::to_os)
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| Error::Other("Plugin command changed. Try again.".into()))
    }
}
