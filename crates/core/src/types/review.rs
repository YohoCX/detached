//! Review comments and verdict for a pull request review.

use serde::{Deserialize, Serialize};

use super::DiffSide;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ReviewVerdict {
    #[default]
    Comment,
    Approve,
    RequestChanges,
}

impl ReviewVerdict {
    pub fn is_comment(&self) -> bool {
        *self == Self::Comment
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReviewComment {
    pub body: String,
    pub path: String,
    pub side: DiffSide,
    pub line: u32,
}
