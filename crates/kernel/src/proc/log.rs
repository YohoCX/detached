//! Log snapshots and host-notification throttling for defined processes.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, Context, Task};

use super::{HostProcs, Proc, get, notify_host, paths};
use crate::calls::ScopeId;
use crate::workspace::Workspace;

/// Coalesces log-only wakes to remote hosts so noisy output does not storm ProcessLog RPCs.
pub(super) const HOST_LOG_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Default)]
pub(super) struct Throttle {
    sent_at: Option<Instant>,
    pending: Option<Task<()>>,
}

impl Throttle {
    pub(super) fn clear(&mut self) {
        self.sent_at = None;
        self.pending = None;
    }

    pub(super) fn sent(&mut self, cx: &App) {
        self.pending = None;
        self.sent_at = Some(cx.background_executor().now());
    }
}

impl Proc {
    pub(super) fn notify_host_throttled(&mut self, cx: &mut Context<Self>) {
        if !cx.has_global::<HostProcs>() {
            return;
        }
        let now = cx.background_executor().now();
        let wait = self
            .host_log
            .sent_at
            .map(|at| HOST_LOG_INTERVAL.saturating_sub(now.saturating_duration_since(at)))
            .unwrap_or_default();
        if wait.is_zero() {
            self.host_log.pending = None;
            self.host_log.sent_at = Some(now);
            notify_host(cx);
            return;
        }
        if self.host_log.pending.is_some() {
            return;
        }
        self.host_log.pending = Some(crate::spawn_entity(cx, async move |this, cx| {
            cx.background_executor().timer(wait).await;
            _ = this.update(cx, |this, cx| {
                this.host_log.sent(cx);
                notify_host(cx);
            });
        }));
    }
}

pub(crate) fn log_snapshot(
    cx: &App,
    scope: &ScopeId,
    repo: &str,
    name: &str,
) -> VecDeque<Arc<str>> {
    let w = Workspace::get(cx);
    let path = w.path_key_in(scope, repo);
    let Some(run) = get(cx, repo, name).filter(|_| paths(scope, w).any(|p| p == path)) else {
        return VecDeque::new();
    };
    run.read(cx).log.clone()
}
