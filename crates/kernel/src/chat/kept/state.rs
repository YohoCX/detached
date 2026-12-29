//! Cut-off reason and automatic continuation state persisted for a host chat.

use detached_core::backend::StopReason;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::session::{End, Item, Session, State};

/// Why the last answer of a chat is not whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cut {
    /// The app closed while the agent worked.
    Closed,
    /// The agent stopped short of a full answer.
    Stop(StopReason),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) enum How {
    Limit,
    Retry(usize),
    Crash {
        resume: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        restarts: Vec<u64>,
    },
}

/// When it goes on by itself, in ms since the epoch.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(in crate::chat) struct GoesOn {
    pub(super) at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    how: Option<How>,
    /// Legacy 0.11.3 field; read only when `how` is absent.
    #[serde(default, skip_serializing)]
    retries: Option<usize>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) wake: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl GoesOn {
    pub(super) fn new(at: u64, how: How, wake: bool) -> Self {
        Self {
            at,
            how: Some(how),
            retries: None,
            wake,
        }
    }

    pub(super) fn how(&self) -> How {
        match &self.how {
            Some(how) => how.clone(),
            None => match self.retries {
                Some(n) => How::Retry(n),
                None => How::Limit,
            },
        }
    }
}

/// `(in memory, on disk)`: a running turn writes `Cut::Closed` to disk without showing it live.
pub(super) fn cut_state(
    terminal: bool,
    current: Option<Cut>,
    run: Option<&Session>,
) -> (Option<Cut>, Option<Cut>) {
    if terminal {
        return (None, None);
    }
    let Some(s) = run else {
        return (current, current);
    };
    if s.state == State::Running {
        return (None, (!s.stopping()).then_some(Cut::Closed));
    }
    let last_end = s.items.iter().rev().find_map(|item| match item {
        Item::End { stop, .. } => Some(Some(*stop)),
        Item::PastTurn(_) => Some(None),
        _ => None,
    });
    let cut = match last_end {
        Some(Some(stop)) => stop
            .filter(|stop| !matches!(stop, StopReason::EndTurn | StopReason::Cancelled))
            .map(Cut::Stop),
        Some(None) | None => {
            let clear_closed = !matches!(s.state, State::Ended(End::Closed))
                && !(s.state == State::Starting && s.queue.is_empty() && s.unsent.is_none());
            match current {
                Some(Cut::Closed) if clear_closed => None,
                other => other,
            }
        }
    };
    (cut, cut)
}

/// Drops a `Closed` (or legacy boolean `true`) cut marker from a shelved record.
pub(super) fn strip_closed_cut(value: &mut Value) {
    if let Some(kept) = value.as_object_mut()
        && kept.get("cut").is_some_and(|v| v == "Closed" || v == true)
    {
        kept.remove("cut");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_goes_on_deserializes_as_limit_or_retry_without_wake() {
        let limit: GoesOn = serde_json::from_str(r#"{"at":123}"#).unwrap();
        assert_eq!(
            (limit.at, limit.how(), limit.wake),
            (123, How::Limit, false)
        );
        let limit_null: GoesOn = serde_json::from_str(r#"{"at":123,"retries":null}"#).unwrap();
        assert_eq!(limit_null.how(), How::Limit);
        let retry: GoesOn = serde_json::from_str(r#"{"at":456,"retries":2}"#).unwrap();
        assert_eq!(
            (retry.at, retry.how(), retry.wake),
            (456, How::Retry(2), false)
        );
    }
}
