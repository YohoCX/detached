use std::path::PathBuf;

use detached_core::error::{Error, Result};
use futures::channel::mpsc;
use futures::{FutureExt, SinkExt, StreamExt};
use gpui::{App, AsyncApp, Task};
use serde::{Deserialize, Serialize};

use super::{
    Call, OPEN_TIMEOUT, Pipe, Reply, Request, Scope, WriteOutcome, closed, encode, invalid,
    until_disconnect, written,
};
use crate::remote::{Connection, Version, within};
use crate::{blocking, pty};

/// Does what another window asks of the shells of this machine.
pub(super) fn serve(workspace: &str, call: Call, cx: &App) -> Task<Result<Reply>> {
    let ptys = pty::Ptys::get(cx);
    let workspace = workspace.to_owned();
    match call {
        Call::OpenPty { cwd, session } => {
            let core = crate::core(cx).clone();
            let place = pty::Place::new(workspace, cwd).of_session(session);
            blocking::run(cx, move || {
                let id = ptys.open_shell(place, None, core.display())?;
                Ok(Reply::PtyOpened(id))
            })
        }
        Call::NamePty { pty, name } => blocking::save(cx, move || {
            ptys.rename(&workspace, pty, name).map(|()| Reply::Written)
        }),
        Call::ClosePty { pty } => blocking::run(cx, move || {
            ptys.close(&workspace, pty).map(|()| Reply::Written)
        }),
        _ => unreachable!(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostedPty {
    pub id: pty::Id,
    pub(super) boot: String,
}

impl HostedPty {
    pub fn local(id: pty::Id) -> Self {
        Self {
            id,
            boot: String::new(),
        }
    }

    /// The shell `id` of another machine, whose app runs as `boot`.
    pub(crate) fn away(id: pty::Id, boot: String) -> Self {
        Self { id, boot }
    }

    pub fn is_local(&self) -> bool {
        self.boot.is_empty()
    }

    /// One that outlives the app has the same number in its next run.
    pub fn same(&self, other: &Self) -> bool {
        self.id == other.id
            && self.is_local() == other.is_local()
            && (self.id.durable() || self.boot == other.boot)
    }
}

#[derive(Debug)]
pub enum AttachError {
    Disconnected,
    Unavailable(String),
}

pub struct PtyLink {
    pipe: Pipe,
    connection: Option<Connection>,
    input: PtyInput,
    _send: Task<()>,
    _serve: Option<Task<Result<()>>>,
    pub(super) next: u64,
    ready: bool,
    restored: bool,
    from_kept: bool,
    reports_leader: bool,
}

#[derive(Clone)]
pub struct PtyInput {
    tx: mpsc::UnboundedSender<(Vec<u8>, pty::Charge)>,
    budget: pty::Budget,
    connection: Option<Connection>,
}

impl PtyInput {
    pub fn try_send(&mut self, control: pty::Control) -> Result<()> {
        if self
            .connection
            .as_ref()
            .is_some_and(|conn| conn.lost.clone().now_or_never().is_some())
        {
            return Err(closed());
        }
        let bytes = match &control {
            pty::Control::Input(bytes) => bytes.len().max(64),
            pty::Control::Resize(_) | pty::Control::TakeControl => 64,
        };
        let charge = self.budget.reserve(bytes, pty::INPUT_BYTES)?;
        let frame = encode(&control)?;
        self.tx
            .unbounded_send((frame, charge))
            .map_err(|_| closed())
    }

    pub async fn wait_room(&self, bytes: usize) {
        if bytes == 0 {
            return;
        }
        let need = bytes.max(64);
        let closed = || self.tx.is_closed();
        self.budget.wait_room(need, pty::INPUT_BYTES, closed).await;
    }
}

impl PtyLink {
    async fn attach(
        mut pipe: Pipe,
        connection: Option<Connection>,
        serve: Option<Task<Result<()>>>,
        offset: u64,
        from_kept: bool,
        cx: &AsyncApp,
    ) -> std::result::Result<Self, AttachError> {
        let response = within(
            cx,
            OPEN_TIMEOUT,
            pipe.recv::<std::result::Result<Option<bool>, String>>(),
        );
        let reports_leader = until_disconnect(connection.as_ref(), response)
            .await
            .and_then(std::convert::identity)
            .map_err(|_| AttachError::Disconnected)?
            .map_err(AttachError::Unavailable)?
            .unwrap_or(false);
        let (tx, mut queued) = mpsc::unbounded();
        let budget = pty::Budget::default();
        let send_budget = budget.clone();
        let mut outgoing = pipe.tx.clone();
        let connected = connection.clone();
        let send = cx.spawn(async move |_| {
            _ = until_disconnect(connected.as_ref(), async move {
                while let Some((frame, _charge)) = queued.next().await {
                    if outgoing.send(frame).await.is_err() {
                        break;
                    }
                }
            })
            .await;
            send_budget.wake();
        });
        Ok(Self {
            pipe,
            input: PtyInput {
                tx,
                budget,
                connection: connection.clone(),
            },
            connection,
            _send: send,
            _serve: serve,
            next: offset,
            ready: false,
            restored: false,
            from_kept,
            reports_leader,
        })
    }

    pub async fn send(&mut self, control: pty::Control) -> Result<()> {
        if !self.ready {
            return Err(Error::Other("Terminal replay is still in progress".into()));
        }
        until_disconnect(self.connection.as_ref(), self.pipe.send(&control)).await?
    }

    pub fn reports_leader(&self) -> bool {
        self.reports_leader
    }

    pub fn input(&self) -> Option<PtyInput> {
        self.ready.then(|| self.input.clone())
    }

    pub async fn recv(&mut self) -> Result<pty::Event> {
        let event: pty::Event =
            until_disconnect(self.connection.as_ref(), self.pipe.recv()).await??;
        match &event {
            pty::Event::Changed {
                change: pty::Change::Resize(size),
                ..
            } if !size.valid() => {
                return Err(invalid());
            }
            pty::Event::Changed { offset, .. }
                if *offset == self.next
                    || (self.from_kept && !self.ready && *offset > self.next) =>
            {
                self.from_kept = false;
                self.next = *offset + 1;
            }
            pty::Event::Snapshot { next, size, bytes }
                if !self.ready
                    && !self.restored
                    && size.valid()
                    && bytes.len() <= pty::SNAPSHOT_BYTES
                    && *next > self.next =>
            {
                self.from_kept = false;
                self.next = *next;
                self.restored = true;
            }
            pty::Event::Ready { next, .. }
                if !self.ready && (*next == self.next || (self.from_kept && *next > self.next)) =>
            {
                self.from_kept = false;
                self.next = *next;
                self.ready = true;
            }
            pty::Event::Exited | pty::Event::InputRefused(_) | pty::Event::Leader(_)
                if self.ready => {}
            _ => return Err(invalid()),
        }
        Ok(event)
    }
}

impl Scope {
    /// Opens a shell for the strip of the mission `session`, or for a page without one.
    pub fn open_pty(
        &self,
        cx: &App,
        cwd: PathBuf,
        session: Option<String>,
    ) -> Task<WriteOutcome<HostedPty>> {
        self.open_hosted_pty(cx, Call::OpenPty { cwd, session })
    }

    /// Names the shell for everyone who sees it.
    pub fn name_pty(
        &self,
        cx: &App,
        pty: &HostedPty,
        name: Option<String>,
    ) -> Task<WriteOutcome<()>> {
        self.write_call(
            cx,
            (!pty.is_local() && !pty.id.durable()).then_some(&pty.boot),
            Call::NamePty { pty: pty.id, name },
            written,
        )
    }

    pub(crate) fn open_hosted_pty(&self, cx: &App, call: Call) -> Task<WriteOutcome<HostedPty>> {
        if self.id.is_local() {
            return self.write_call(cx, None, call, |reply| match reply {
                Reply::PtyOpened(id) => Ok(HostedPty::local(id)),
                _ => Err(invalid()),
            });
        }
        let Some(Some(ticket)) = self.stamp() else {
            return Task::ready(WriteOutcome::Refused(self.away()));
        };
        let boot = ticket.boot.clone();
        self.write_call(cx, Some(&ticket.boot), call, move |reply| match reply {
            Reply::PtyOpened(id) => Ok(HostedPty { id, boot }),
            _ => Err(invalid()),
        })
    }

    pub fn close_pty(&self, cx: &App, pty: &HostedPty) -> Task<WriteOutcome<()>> {
        self.write_call(
            cx,
            (!self.id.is_local() && !pty.id.durable()).then_some(&pty.boot),
            Call::ClosePty { pty: pty.id },
            written,
        )
    }

    pub fn attach_pty(
        &self,
        cx: &App,
        pty: &HostedPty,
        offset: u64,
    ) -> Task<std::result::Result<PtyLink, AttachError>> {
        self.attach_pty_sized(cx, pty, offset, None)
    }

    pub fn attach_pty_sized(
        &self,
        cx: &App,
        pty: &HostedPty,
        offset: u64,
        size: Option<pty::Size>,
    ) -> Task<std::result::Result<PtyLink, AttachError>> {
        self.attach_pty_with(cx, pty, offset, size, false)
    }

    pub fn attach_pty_from_kept(
        &self,
        cx: &App,
        pty: &HostedPty,
        offset: u64,
        size: Option<pty::Size>,
    ) -> Task<std::result::Result<PtyLink, AttachError>> {
        self.attach_pty_with(cx, pty, offset, size, true)
    }

    fn attach_pty_with(
        &self,
        cx: &App,
        pty: &HostedPty,
        offset: u64,
        size: Option<pty::Size>,
        from_kept: bool,
    ) -> Task<std::result::Result<PtyLink, AttachError>> {
        let snapshot_version = pty::Ptys::get(cx).snapshot_version();
        if self.id.is_local() {
            let (client, server) = Pipe::pair();
            let attach = pty::Attach {
                workspace: self.id.workspace.clone(),
                id: pty.id,
                offset,
                snapshot_version,
                controls: true,
                size,
                from_kept,
            };
            let serve = crate::spawn_or(
                cx,
                || Err(crate::app_closed()),
                async move |cx| pty::serve(server, attach, cx).await,
            );
            return crate::spawn_or(
                cx,
                || Err(AttachError::Disconnected),
                async move |cx| {
                    PtyLink::attach(client, None, Some(serve), offset, from_kept, cx).await
                },
            );
        }
        let Ok(Some(connection)) = self.connection() else {
            return Task::ready(Err(AttachError::Disconnected));
        };
        if connection.ticket.boot != pty.boot && !pty.id.durable() {
            return Task::ready(Err(AttachError::Unavailable(
                "Detached on that machine restarted, and the shell of this tab ended.".into(),
            )));
        }
        let scope = self.clone();
        let request = Request::AttachPty {
            workspace: self.id.workspace.clone(),
            version: Version::current(),
            ticket: connection.ticket.clone(),
            pty: pty.id,
            offset,
            snapshot_version,
            controls: true,
            size,
            from_kept,
        };
        crate::spawn_or(
            cx,
            || Err(AttachError::Disconnected),
            async move |cx| {
                let open = within(cx, OPEN_TIMEOUT, async {
                    let mut pipe = scope.open().await?;
                    pipe.send(&request).await?;
                    Ok(pipe)
                });
                let pipe = until_disconnect(Some(&connection), open)
                    .await
                    .and_then(std::convert::identity)
                    .map_err(|_| AttachError::Disconnected)?;
                PtyLink::attach(pipe, Some(connection), None, offset, from_kept, cx).await
            },
        )
    }
}
