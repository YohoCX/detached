//! What a session tells the log file: how it goes, never what is said in it.

use std::path::Path;

use detached_core::logger::{self, Level};

use super::{End, Session, State};

impl Session {
    pub(super) fn tell(&self, level: Level, what: &str) {
        if self.is_mirror() {
            return;
        }
        let kind = match (&self.worker, &self.seat) {
            (Some(_), _) => "worker",
            (_, Some(_)) => "reviewer",
            _ => "chat",
        };
        let id = self.id.as_deref().unwrap_or(&self.entry_id);
        let id: String = id.chars().take(8).collect();
        let place = match &self.who.workset {
            Some((_, mission)) => format!("mission {mission}"),
            None => Path::new(&self.spec.repo)
                .file_name()
                .map_or(String::new(), |f| f.display().to_string()),
        };
        let agent = self.spec.provider.short_name;
        logger::write(
            level,
            "agent",
            format!("{agent} {kind} {id} in {place}: {what}"),
        );
    }

    /// Tells how it stands when that is not what was `told` last.
    pub(super) fn tell_state(&self, told: &mut &'static str) {
        let now = match &self.state {
            State::Starting => "starts",
            State::Idle => "is idle",
            State::Running if self.is_waiting() => "waits for an answer",
            State::Running => "works",
            State::Ended(End::Closed) => "ended",
            State::Ended(End::Hibernated) => "sleeps, nobody looked at it for long",
            State::Ended(End::Crashed(_)) => "ended, its agent crashed",
            State::Ended(End::Trust) => "ended, its checkouts or their agent settings changed",
            State::Ended(End::Failed(_)) => "ended, it failed",
        };
        if *told != now {
            *told = now;
            self.tell(Level::Info, now);
        }
    }
}
