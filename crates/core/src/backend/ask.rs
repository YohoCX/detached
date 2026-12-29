//! What an agent asks of its host, and the answer.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::Tool;
use crate::asks::Danger;
use crate::said::Rule;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnswerKind {
    #[default]
    Text,
    Bool,
    Int,
    Num,
}

impl AnswerKind {
    fn is_text(&self) -> bool {
        *self == Self::Text
    }

    /// Why `raw` does not match this kind, or `None` when it does.
    pub fn invalid(self, raw: &str) -> Option<&'static str> {
        let raw = raw.trim();
        match self {
            Self::Text => None,
            Self::Bool => match raw.to_ascii_lowercase().as_str() {
                "yes" | "true" | "1" | "no" | "false" | "0" => None,
                _ => Some("Enter yes or no"),
            },
            Self::Int => raw
                .parse::<i64>()
                .is_err()
                .then_some("Enter a whole number"),
            Self::Num => raw
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .is_none()
                .then_some("Enter a number"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Question {
    pub question: String,
    pub header: String,
    pub multi: bool,
    pub options: Vec<Choice>,
    #[serde(default, skip_serializing_if = "AnswerKind::is_text")]
    pub kind: AnswerKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub label: String,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub tool: Tool,
    /// What an "Always" rule matches, built by the backend from the whole call; None takes no rule.
    pub key: Option<String>,
    /// What an "Always" answer would allow, for the card; None when `key` is None.
    pub always: Option<Rule>,
    pub options: Vec<String>,
    /// Questions for the user, answered by `Answer::Answers`.
    pub questions: Vec<Question>,
    /// Why only the owner may answer.
    pub danger: Option<Danger>,
}

impl Ask {
    /// An ask that Detached raises for an act through its own tools.
    pub fn action(tool: Tool, always: Option<Rule>) -> Ask {
        Ask {
            tool,
            key: None,
            always,
            options: vec![],
            questions: vec![],
            danger: None,
        }
    }

    /// The owner's ask about an act on the list.
    pub fn of(tool: Tool, danger: Danger) -> Ask {
        let always = danger.always.as_ref().map(|a| a.text().into());
        Ask {
            danger: Some(danger),
            ..Ask::action(tool, always)
        }
    }
}

/// The host's answer: "Always" stays a host rule, so the agent hears `Allow`.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Allow,
    Reject,
    /// A refusal that tells the agent why, where its protocol can.
    Refuse(String),
    Cancel,
    /// Each question's picked labels.
    Answers(BTreeMap<String, String>),
}

/// Answers an ask once; dropped, it answers `Cancel`.
pub struct Reply(Option<Box<dyn FnOnce(Answer) + Send>>);

impl Reply {
    pub fn new(f: impl FnOnce(Answer) + Send + 'static) -> Reply {
        Reply(Some(Box::new(f)))
    }

    pub fn send(mut self, answer: Answer) {
        if let Some(f) = self.0.take() {
            f(answer);
        }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        if let Some(f) = self.0.take() {
            f(Answer::Cancel);
        }
    }
}
