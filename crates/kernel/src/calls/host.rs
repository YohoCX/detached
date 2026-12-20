use std::time::Duration;

use detached_core::error::{Error, Result};
use gpui::{App, Task};

use super::{Call, Reply, Scope, WriteOutcome, invalid, offline, written};
use crate::remote::{self, within};
use crate::update::{self, HostAction, HostStatus};

#[derive(Clone)]
pub struct HostUpdateTarget {
    pub(super) scope: Scope,
    pub(super) boot: Option<String>,
}

impl HostUpdateTarget {
    pub fn confirm(&self, cx: &mut App, action: HostAction) -> Task<WriteOutcome<()>> {
        if self.scope.id.is_local() {
            let task = update::host_action(self.scope.id.clone(), action, cx);
            return crate::spawn_or(
                cx,
                || WriteOutcome::Unknown,
                async move |_| match task.await {
                    Ok(()) => WriteOutcome::Confirmed(()),
                    Err(error) => WriteOutcome::Refused(error),
                },
            );
        }
        if self
            .scope
            .stamp()
            .flatten()
            .is_some_and(|ticket| self.boot.as_deref() != Some(ticket.boot.as_str()))
        {
            return Task::ready(WriteOutcome::Refused(Error::Other(
                "The host restarted. Check for updates again".into(),
            )));
        }
        self.scope.write_call(
            cx,
            self.boot.as_deref(),
            Call::HostUpdate { action },
            written,
        )
    }
}

impl Scope {
    pub fn check_host_update(&self, cx: &App) -> Task<Result<(HostUpdateTarget, HostStatus)>> {
        let boot = if self.id.is_local() {
            None
        } else if let Some(Some(ticket)) = self.stamp() {
            Some(ticket.boot)
        } else {
            return Task::ready(Err(offline()));
        };
        let target = HostUpdateTarget {
            scope: self.clone(),
            boot,
        };
        self.query(cx, Call::HostUpdateStatus, move |reply| match reply {
            Reply::HostUpdateStatus(status) => Ok((target, status)),
            _ => Err(invalid()),
        })
    }

    pub fn remote_info(&self, cx: &App) -> Task<Result<remote::HostInfo>> {
        self.query(cx, Call::RemoteInfo, |reply| match reply {
            Reply::RemoteInfo(info) => Ok(info),
            _ => Err(invalid()),
        })
    }

    pub fn check_network(&self, cx: &App) -> Task<Result<remote::NetEndpoint>> {
        let check = self.query(cx, Call::CheckNetwork, |reply| match reply {
            Reply::NetworkReport(network) => Ok(network),
            _ => Err(invalid()),
        });
        cx.spawn(async move |cx| within(cx, Duration::from_secs(6), check).await)
    }

    pub fn enroll_relay(
        &self,
        cx: &App,
        url: String,
        id: String,
        code: String,
    ) -> Task<Result<()>> {
        self.edit(cx, Call::EnrollRelay { url, id, code }, written)
    }

    pub fn ports(&self, cx: &App) -> Task<Result<Vec<crate::ports::Port>>> {
        self.query(cx, Call::Ports, |reply| match reply {
            Reply::Ports(ports) => Ok(ports),
            _ => Err(invalid()),
        })
    }

    pub fn sessions(
        &self,
        cx: &App,
        workspace: String,
    ) -> Task<Result<Vec<crate::places::SessionPlace>>> {
        self.query(cx, Call::Sessions { workspace }, |reply| match reply {
            Reply::Sessions(sessions) => Ok(sessions),
            _ => Err(invalid()),
        })
    }

    pub(crate) fn cancel_host_op(&self, cx: &App, boot: &str, op: u64) -> Task<WriteOutcome<()>> {
        self.write_call(cx, Some(boot), Call::CancelOp { op }, written)
    }
}
