//! What the log file tells of the line to one machine.

use std::time::Instant;

use detached_core::error::Error;
use detached_core::logger;
use gpui::AsyncApp;

use crate::calls::Scope;

pub(super) struct Story {
    scope: Scope,
    /// When it was connected or lost last.
    since: Instant,
    up: bool,
    seen: bool,
    tries: u32,
    said: String,
}

impl Story {
    pub(super) fn new(scope: Scope, since: Instant) -> Self {
        Self {
            scope,
            since,
            up: false,
            seen: false,
            tries: 0,
            said: String::new(),
        }
    }

    pub(super) fn connected(&mut self, cx: &AsyncApp) {
        let (who, took, tries) = (self.scope.called(), self.turn(true, cx), self.tries);
        logger::info(
            "link",
            if self.seen {
                format!("{who} is back after {took} and {tries} failed tries")
            } else {
                format!("Connected to {who} in {took}, after {tries} failed tries")
            },
        );
        (self.seen, self.tries) = (true, 0);
    }

    /// The line broke, or did not come up.
    pub(super) fn failed(&mut self, why: &Error, cx: &AsyncApp) {
        let (who, why) = (self.scope.called(), why.to_string());
        if self.up {
            let up = self.turn(false, cx);
            logger::warn("link", format!("Lost {who} after {up}: {why}"));
        } else {
            self.tries += 1;
            if self.said != why {
                logger::again("link", format!("{who} not reached: {why}"));
            }
        }
        self.said = why;
    }

    /// Notes that the line is now `up` or not, and says how long it was the other way.
    fn turn(&mut self, up: bool, cx: &AsyncApp) -> String {
        let now = cx.background_executor().now();
        let lasted = now.saturating_duration_since(self.since);
        (self.up, self.since) = (up, now);
        logger::took(lasted)
    }
}
