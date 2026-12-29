//! A new process under the same conversation, on the agent's version installed since.

use detached_core::adapters::{BLOCK, Config, Provider, Version};
use detached_core::backend::Kind;
use gpui::Context;
use serde::{Deserialize, Serialize};

use super::fresh::Fresh;
use super::{End, Session, State};
use crate::agents::Agents;
use crate::settings::Settings;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Renewal {
    newer: Option<String>,
    /// Asked for; it comes once the session is free.
    asked: bool,
    /// It comes at once, whatever it cuts off.
    #[serde(default)]
    now: bool,
    /// This process takes another one's place and is not ready yet.
    pub(super) replaces: bool,
    /// The version already tried, which is not offered again when the agent still reports the old.
    tried: Option<String>,
    pub(super) fresh: Option<Fresh>,
    /// Another agent takes its next turn.
    #[serde(default)]
    pub(super) leaves: bool,
}

impl Session {
    /// The installed version to restart on, when it is newer than the one that runs.
    pub fn newer(&self) -> Option<&str> {
        self.renewal.newer.as_deref()
    }

    pub fn renewing(&self) -> bool {
        self.renewal.asked
    }

    pub fn can_renew(&self) -> bool {
        self.id.is_some()
            && self.version.is_some()
            && !matches!(self.state, State::Ended(_))
            && !self.is_worker()
            && self.seat.is_none()
            && self.spec.kind == Kind::Chat
    }

    /// Swaps the process once the turn and the agent's background commands have ended.
    pub fn renew(&mut self, cx: &mut Context<Self>) {
        if self.is_mirror() || !self.can_renew() {
            return;
        }
        self.renewal.asked = true;
        self.renew_if_free(cx);
        cx.notify();
    }

    /// Swaps the process at once: a turn that runs is stopped, what waits goes on in the new one.
    pub fn renew_now(&mut self, cx: &mut Context<Self>) {
        self.renewal.now = !self.is_mirror() && self.can_renew();
        if self.renewal.now {
            self.stop_turn(cx);
        }
        self.renew(cx);
    }

    /// Compares its version with the installed one; left to run by itself, it moves on by itself.
    pub(crate) fn find_newer(&mut self, cx: &mut Context<Self>) {
        let config: Config = Settings::get(cx).block(BLOCK).unwrap_or_default();
        let agents = Agents::global(cx).read(cx);
        let running = self
            .version
            .as_deref()
            .and_then(|v| v.parse::<Version>().ok());
        let newer = agents
            .usable(self.spec.provider, &config)
            .filter(|v| {
                self.can_renew() && self.spec.wsl.is_none() && running.is_some_and(|r| **v > r)
            })
            .map(Version::to_string)
            .filter(|v| self.renewal.tried.as_ref() != Some(v));
        if self.renewal.newer != newer {
            self.renewal.newer = newer;
            cx.notify();
        }
        if self.renewal.newer.is_some() && !self.renewal.asked && self.unattended() {
            self.renew(cx);
        }
    }

    pub(super) fn renew_if_free(&mut self, cx: &mut Context<Self>) -> bool {
        let free = self.renewal.asked && self.can_swap();
        if free {
            self.renewal.tried = (self.renewal.newer.take()).or(self.renewal.tried.take());
            self.swap(cx);
        }
        free
    }

    /// Nothing runs that a new process would cut off, or it is asked for at once.
    pub(super) fn can_swap(&self) -> bool {
        self.state == State::Idle
            && self.open.is_some()
            && self.steering.is_none()
            && !self.finishing
            && (self.renewal.now
                || self.tasks.is_empty() && self.replies.is_empty() && !self.recovering())
    }

    /// Whether another process follows this one at once when it is ended.
    pub(super) fn goes_on(&self) -> bool {
        self.can_renew() && (self.renewal.asked || !self.queue.is_empty())
    }

    /// Ends this process for its chat to open another in its place.
    pub(super) fn swap(&mut self, cx: &mut Context<Self>) {
        self.renewal = Renewal {
            replaces: true,
            tried: self.renewal.tried.take(),
            fresh: self.renewal.fresh.take(),
            leaves: self.renewal.leaves,
            ..Renewal::default()
        };
        self.restart_at = Some(cx.background_executor().now());
        match self.state {
            State::Ended(_) => cx.notify(),
            _ => self.close(End::Hibernated, cx),
        }
    }

    /// What waits while the agent rests waits for the owner.
    pub(crate) fn holds_queue(&self) -> bool {
        matches!(self.state, State::Idle | State::Ended(_))
    }

    pub(super) fn renewed(&mut self) {
        if std::mem::take(&mut self.renewal.replaces) {
            if let Some(fresh) = &self.renewal.fresh {
                return self.note(divider(fresh.handed, self.spec.provider));
            }
            let version = self.version.as_deref().unwrap_or_default();
            self.note(format!(
                "Restarted on {} {version}.",
                self.spec.provider.short_name
            ));
        }
    }
}

pub(super) fn divider(handed: bool, provider: &Provider) -> String {
    match handed {
        true => format!("Went on with {}", provider.short_name),
        false => "Fresh start".into(),
    }
}
