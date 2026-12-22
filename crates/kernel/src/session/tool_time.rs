//! When the running session's tools worked. A conversation read back has none.

use std::collections::HashMap;

use super::Session;

/// From and to, in milliseconds since the epoch, by the tool's id.
#[derive(Default)]
pub(super) struct ToolTimes(HashMap<String, (i64, i64)>);

impl ToolTimes {
    pub(super) fn heard(&mut self, id: &str, now: i64) {
        self.0.entry(id.into()).or_insert((now, now)).1 = now;
    }
}

impl Session {
    pub fn tool_time(&self, id: &str) -> Option<(i64, i64)> {
        self.tool_times.0.get(id).copied()
    }
}
