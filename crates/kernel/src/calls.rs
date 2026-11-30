use std::future::{Future, pending};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::types::{LogEvent, LogQuery, LogRow, RepoStatus, WorkingLineCounts};
use detached_core::{api, state::AppState};
use futures::channel::{mpsc, oneshot};
use futures::future::{AbortHandle, AbortRegistration, Abortable, Either, LocalBoxFuture, select};
use futures::{FutureExt, SinkExt, Stream, StreamExt, pin_mut, stream};
use gpui::{App, AsyncApp, Task};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::activity::Activity;
use crate::blocking::{self, QueryId};
use crate::pty::{self, Ptys};
use crate::remote::devices;
use crate::remote::{self, Connection, Gate, Ticket, Version, within};
use crate::update::{self, HostAction, HostStatus};

const BUFFER: usize = 4;
pub const MAX_FRAME: usize = 32 * 1024 * 1024;
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
const ACK_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Call {
    Status { repo: String },
    WorkingLineCounts { repo: String },
    Log { repo: String, query: LogQuery },
    CancelOp { op: u64 },
    OpenPty { cwd: PathBuf },
    ClosePty { pty: pty::Id },
    HostUpdateStatus,
    HostUpdate { action: HostAction },
    #[cfg(test)]
    TestWrite,
}

#[derive(Debug)]
pub enum WriteOutcome<T> {
    Confirmed(T),
    Refused(Error),
    Unknown,
}

impl Call {
    fn is_write(&self) -> bool {
        match self {
            Self::Status { .. }
            | Self::WorkingLineCounts { .. }
            | Self::Log { .. }
            | Self::HostUpdateStatus => false,
            Self::CancelOp { .. }
            | Self::OpenPty { .. }
            | Self::ClosePty { .. }
            | Self::HostUpdate { .. } => true,
            #[cfg(test)]
            Self::TestWrite => true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct HostedPty {
    pub id: pty::Id,
    boot: String,
}

#[derive(Debug)]
pub enum AttachError {
    Disconnected,
    Unavailable(String),
}

pub struct PtyLink {
    pipe: Pipe,
    connection: Connection,
    next: u64,
    ready: bool,
}

pub struct PtyInput {
    tx: mpsc::Sender<Vec<u8>>,
    connection: Connection,
}

impl PtyInput {
    pub fn try_send(&mut self, control: pty::Control) -> bool {
        self.connection.lost.clone().now_or_never().is_none()
            && encode(&control).is_ok_and(|frame| self.tx.try_send(frame).is_ok())
    }
}

impl PtyLink {
    pub async fn send(&mut self, control: pty::Control) -> Result<()> {
        if !self.ready {
            return Err(Error::Other("Terminal replay is still in progress".into()));
        }
        until_disconnect(Some(&self.connection), self.pipe.send(&control)).await?
    }

    pub fn input(&self) -> Option<PtyInput> {
        self.ready.then(|| PtyInput {
            tx: self.pipe.tx.clone(),
            connection: self.connection.clone(),
        })
    }

    pub async fn recv(&mut self) -> Result<pty::Event> {
        let event: pty::Event = until_disconnect(Some(&self.connection), self.pipe.recv()).await??;
        match &event {
            pty::Event::Changed {
                change: pty::Change::Resize(size),
                ..
            } if !size.valid() => {
                return Err(invalid());
            }
            pty::Event::Changed { offset, .. } if *offset == self.next => self.next += 1,
            pty::Event::Ready { next } if !self.ready && *next == self.next => self.ready = true,
            pty::Event::Exited if self.ready => {}
            _ => return Err(invalid()),
        }
        Ok(event)
    }
}

type Open = dyn Fn() -> LocalBoxFuture<'static, Result<Pipe>>;

#[derive(Clone)]
enum Link {
    Local,
    Remote(Rc<Open>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Machine {
    #[default]
    Local,
    Host(String),
}

impl Machine {
    pub fn is_local(&self) -> bool {
        *self == Self::Local
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ScopeId {
    pub machine: Machine,
    pub workspace: String,
}

impl ScopeId {
    pub fn local(workspace: String) -> Self {
        Self {
            machine: Machine::Local,
            workspace,
        }
    }

    pub fn is_local(&self) -> bool {
        self.machine.is_local()
    }

    pub fn ui_key(&self, prefix: &str, tail: &[&str]) -> String {
        match &self.machine {
            Machine::Local => [prefix, &self.workspace]
                .into_iter()
                .chain(tail.iter().copied())
                .collect::<Vec<_>>()
                .join("."),
            Machine::Host(host) => {
                format!("remote.{prefix}.{}", serde_json::json!([host, self.workspace, tail]))
            }
        }
    }
}

#[derive(Clone)]
pub struct Scope {
    id: ScopeId,
    link: Link,
    gate: Option<Gate>,
}

#[derive(Clone)]
pub struct HostUpdateTarget {
    scope: Scope,
    boot: Option<String>,
}

impl HostUpdateTarget {
    pub fn confirm(&self, cx: &mut App, action: HostAction) -> Task<WriteOutcome<()>> {
        if self.scope.id.is_local() {
            let task = update::host_action(self.scope.id.clone(), action, cx);
            return cx.spawn(async move |_| match task.await {
                Ok(()) => WriteOutcome::Confirmed(()),
                Err(error) => WriteOutcome::Refused(error),
            });
        }
        if self.scope.stamp().flatten().is_some_and(|ticket| {
            self.boot.as_deref() != Some(ticket.boot.as_str())
        }) {
            return Task::ready(WriteOutcome::Refused(Error::Other(
                "The host restarted. Check for updates again".into(),
            )));
        }
        self.scope
            .write(cx, self.boot.as_deref(), Call::HostUpdate { action }, written)
    }
}

impl Scope {
    pub fn local(workspace: String) -> Self {
        Self {
            id: ScopeId::local(workspace),
            link: Link::Local,
            gate: None,
        }
    }

    pub fn remote<F>(host: String, workspace: String, open: impl Fn() -> F + 'static) -> Self
    where
        F: Future<Output = Result<Pipe>> + 'static,
    {
        Self {
            id: ScopeId {
                machine: Machine::Host(host),
                workspace,
            },
            link: Link::Remote(Rc::new(move || open().boxed_local())),
            gate: None,
        }
    }

    pub fn loopback(machine: String, workspace: String, host: &App) -> Self {
        let (tx, mut rx) = mpsc::channel(BUFFER);
        host.spawn(async move |cx| {
            while let Some(pipe) = rx.next().await {
                cx.update(|cx| serve_local(cx, pipe)).detach();
            }
        })
        .detach();
        Self::remote(machine, workspace, move || {
            let mut tx = tx.clone();
            async move {
                let (client, host) = Pipe::pair();
                tx.send(host).await.map_err(|_| closed())?;
                Ok(client)
            }
        })
    }

    pub fn id(&self) -> &ScopeId {
        &self.id
    }

    pub(crate) fn with_gate(mut self, gate: Gate) -> Self {
        self.gate = Some(gate);
        self
    }

    pub(crate) async fn open(&self) -> Result<Pipe> {
        match &self.link {
            Link::Remote(open) => open().await,
            Link::Local => Err(invalid()),
        }
    }

    fn connection(&self) -> Result<Option<Connection>> {
        self.gate
            .as_ref()
            .map(|gate| {
                gate.borrow()
                    .as_ref()
                    .map(|(connection, _)| connection.clone())
                    .ok_or_else(offline)
            })
            .transpose()
    }

    pub(crate) fn stamp(&self) -> Option<Option<Ticket>> {
        self.connection().ok().map(|connection| connection.map(|c| c.ticket))
    }

    pub fn status(&self, cx: &App, repo: String) -> Task<Result<RepoStatus>> {
        self.query(cx, Call::Status { repo }, |reply| match reply {
            Reply::Status(status) => Ok(status),
            _ => Err(invalid()),
        })
    }

    pub fn working_line_counts(&self, cx: &App, repo: String) -> Task<Result<WorkingLineCounts>> {
        self.query(cx, Call::WorkingLineCounts { repo }, |reply| match reply {
            Reply::WorkingLineCounts(counts) => Ok(counts),
            _ => Err(invalid()),
        })
    }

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

    fn query<T: 'static>(
        &self,
        cx: &App,
        call: Call,
        result: impl FnOnce(Reply) -> Result<T> + 'static,
    ) -> Task<Result<T>> {
        let (query, reply) = self.invoke(cx, call, |_, _| {});
        cx.spawn(async move |_| {
            let _query = query;
            result(reply.await?)
        })
    }

    pub fn log(
        &self,
        cx: &App,
        repo: String,
        query: LogQuery,
        on_batch: impl FnMut(Vec<LogRow>, &mut App) + 'static,
    ) -> (QueryId, Task<Result<bool>>) {
        let (query, reply) = self.invoke(cx, Call::Log { repo, query }, on_batch);
        let task = cx.spawn(async move |_| match reply.await? {
            Reply::Log { truncated } => Ok(truncated),
            _ => Err(invalid()),
        });
        (query, task)
    }

    fn invoke(
        &self,
        cx: &App,
        call: Call,
        on_batch: impl FnMut(Vec<LogRow>, &mut App) + 'static,
    ) -> (QueryId, Task<Result<Reply>>) {
        if self.id.is_local() {
            let (op, replies) = dispatch(cx, call, false);
            let task = cx.spawn(async move |cx| receive(cx, replies.map(Ok), on_batch).await);
            return (op, task);
        }
        let scope = self.clone();
        let connection = self.connection();
        let id = request_id();
        let (query, mut cancel) = QueryId::remote(id);
        let task = cx.spawn(async move |cx| {
            let connection = connection?;
            let run = async {
                let mut pipe = within(cx, OPEN_TIMEOUT, scope.open()).await?;
                let cancelled = matches!(cancel.try_recv(), Ok(Some(())));
                let request = scope.request(id, call, cancelled, connection.as_ref());
                within(cx, OPEN_TIMEOUT, pipe.send(&request)).await?;
                let Pipe { mut tx, rx } = pipe;
                let control = async move {
                    if !cancelled && cancel.await.is_ok() {
                        let _ = tx.send(encode(&Request::Cancel { id })?).await;
                    }
                    pending().await
                };
                let replies = rx.map(|frame| response(id, decode(&frame)?));
                let read = receive(cx, replies, on_batch);
                pin_mut!(read, control);
                select(read, control).await.factor_first().0
            };
            until_disconnect(connection.as_ref(), run).await?
        });
        (query, task)
    }

    fn request(
        &self,
        id: u64,
        call: Call,
        cancelled: bool,
        connection: Option<&Connection>,
    ) -> Request {
        Request::Start {
            id,
            workspace: self.id.workspace.clone(),
            version: Version::current(),
            ticket: connection.map(|c| c.ticket.clone()),
            call,
            cancelled,
        }
    }

    pub(crate) fn cancel_host_op(&self, cx: &App, boot: &str, op: u64) -> Task<WriteOutcome<()>> {
        self.write(cx, Some(boot), Call::CancelOp { op }, written)
    }

    pub fn open_pty(&self, cx: &App, cwd: PathBuf) -> Task<WriteOutcome<HostedPty>> {
        self.write(cx, None, Call::OpenPty { cwd }, |reply, boot| match reply {
            Reply::PtyOpened(id) => Some(HostedPty { id, boot }),
            _ => None,
        })
    }

    pub fn close_pty(&self, cx: &App, pty: &HostedPty) -> Task<WriteOutcome<()>> {
        self.write(cx, Some(&pty.boot), Call::ClosePty { pty: pty.id }, written)
    }

    pub fn attach_pty(
        &self,
        cx: &App,
        pty: &HostedPty,
        offset: u64,
    ) -> Task<std::result::Result<PtyLink, AttachError>> {
        let Ok(Some(connection)) = self.connection() else {
            return Task::ready(Err(AttachError::Disconnected));
        };
        if connection.ticket.boot != pty.boot {
            return Task::ready(Err(AttachError::Unavailable(
                "The host restarted and this terminal ended".into(),
            )));
        }
        let scope = self.clone();
        let request = Request::AttachPty {
            workspace: self.id.workspace.clone(),
            version: Version::current(),
            ticket: connection.ticket.clone(),
            pty: pty.id,
            offset,
        };
        cx.spawn(async move |cx| {
            let open = within(cx, OPEN_TIMEOUT, async {
                let mut pipe = scope.open().await?;
                pipe.send(&request).await?;
                let response = pipe.recv::<std::result::Result<(), String>>().await?;
                Ok((pipe, response))
            });
            let (pipe, response) = until_disconnect(Some(&connection), open)
                .await
                .and_then(std::convert::identity)
                .map_err(|_| AttachError::Disconnected)?;
            response.map_err(AttachError::Unavailable)?;
            Ok(PtyLink {
                pipe,
                connection,
                next: offset,
                ready: false,
            })
        })
    }

    fn write<T: 'static>(
        &self,
        cx: &App,
        boot: Option<&str>,
        call: Call,
        result: impl FnOnce(Reply, String) -> Option<T> + 'static,
    ) -> Task<WriteOutcome<T>> {
        let connection = match self.connection() {
            Ok(Some(connection)) if boot.is_none_or(|boot| connection.ticket.boot == boot) => {
                connection
            }
            _ => return Task::ready(WriteOutcome::Refused(offline())),
        };
        let scope = self.clone();
        cx.spawn(async move |cx| {
            let open = within(cx, OPEN_TIMEOUT, scope.open());
            let mut pipe = match until_disconnect(Some(&connection), open).await.and_then(|r| r) {
                Ok(pipe) => pipe,
                Err(error) => return WriteOutcome::Refused(error),
            };
            let id = request_id();
            let long = matches!(
                &call,
                Call::HostUpdate {
                    action: HostAction::Install { .. }
                }
            );
            let request = scope.request(id, call, false, Some(&connection));
            let send = async {
                pipe.send(&request).await?;
                response(id, pipe.recv().await?)
            };
            let send = async {
                if long {
                    send.await
                } else {
                    within(cx, ACK_TIMEOUT, send).await
                }
            };
            match until_disconnect(Some(&connection), send).await {
                Ok(Ok(Reply::Refused(message))) => WriteOutcome::Refused(Error::Other(message)),
                Ok(Ok(Reply::Cancelled)) => WriteOutcome::Refused(Error::Cancelled),
                Ok(Ok(reply)) => match result(reply, connection.ticket.boot) {
                    Some(value) => WriteOutcome::Confirmed(value),
                    None => WriteOutcome::Unknown,
                },
                _ => WriteOutcome::Unknown,
            }
        })
    }
}

fn written(reply: Reply, _: String) -> Option<()> {
    matches!(reply, Reply::Written).then_some(())
}

fn request_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

async fn until_disconnect<T>(
    connection: Option<&Connection>,
    task: impl Future<Output = T>,
) -> Result<T> {
    if let Some(connection) = connection {
        pin_mut!(task);
        match select(connection.lost.clone(), task).await {
            Either::Left(_) => Err(offline()),
            Either::Right((result, _)) => Ok(result),
        }
    } else {
        Ok(task.await)
    }
}

/// The two directions of an ordered byte stream, carrying complete frames.
pub struct Pipe {
    pub tx: mpsc::Sender<Vec<u8>>,
    pub rx: mpsc::Receiver<Vec<u8>>,
}

impl Pipe {
    pub fn pair() -> (Self, Self) {
        let (a_tx, a_rx) = mpsc::channel(BUFFER);
        let (b_tx, b_rx) = mpsc::channel(BUFFER);
        (Self { tx: a_tx, rx: b_rx }, Self { tx: b_tx, rx: a_rx })
    }

    pub(crate) async fn send(&mut self, value: &impl Serialize) -> Result<()> {
        send(&mut self.tx, value).await
    }

    pub(crate) async fn recv<T: DeserializeOwned>(&mut self) -> Result<T> {
        decode(&self.rx.next().await.ok_or_else(closed)?)
    }
}

pub(crate) async fn send(tx: &mut mpsc::Sender<Vec<u8>>, value: &impl Serialize) -> Result<()> {
    tx.send(encode(value)?).await.map_err(|_| closed())
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Request {
    Start {
        id: u64,
        workspace: String,
        version: Version,
        ticket: Option<Ticket>,
        call: Call,
        cancelled: bool,
    },
    Cancel {
        id: u64,
    },
    Subscribe {
        workspace: String,
        version: Version,
    },
    Devices {
        version: Version,
        command: devices::Command,
    },
    Knock {
        version: Version,
        code: String,
        name: String,
    },
    AttachPty {
        workspace: String,
        version: Version,
        ticket: Ticket,
        pty: pty::Id,
        offset: u64,
    },
}

#[derive(Serialize, Deserialize)]
struct Response {
    id: u64,
    reply: Reply,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Reply {
    Rows(Vec<LogRow>),
    Status(RepoStatus),
    WorkingLineCounts(WorkingLineCounts),
    Log { truncated: bool },
    Written,
    PtyOpened(pty::Id),
    HostUpdateStatus(HostStatus),
    Cancelled,
    Refused(String),
}

impl From<Error> for Reply {
    fn from(error: Error) -> Self {
        match error {
            Error::Cancelled => Self::Cancelled,
            error => Self::Refused(error.to_string()),
        }
    }
}

pub(crate) fn closed() -> Error {
    Error::Other("call pipe closed".into())
}

fn offline() -> Error {
    Error::Other("host workspace is disconnected".into())
}

fn response(id: u64, response: Response) -> Result<Reply> {
    if response.id == id {
        Ok(response.reply)
    } else {
        Err(invalid())
    }
}

fn invalid() -> Error {
    Error::Other("invalid call frame".into())
}

pub(crate) fn encode(value: &impl Serialize) -> Result<Vec<u8>> {
    let mut bytes = vec![0; 4];
    serde_json::to_writer(&mut bytes, value)?;
    let len = bytes.len() - 4;
    if len > MAX_FRAME {
        return Err(Error::Other("call frame is too large".into()));
    }
    bytes[..4].copy_from_slice(&(len as u32).to_be_bytes());
    Ok(bytes)
}

pub(crate) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let (len, body) = bytes.split_first_chunk::<4>().ok_or_else(invalid)?;
    if body.len() != u32::from_be_bytes(*len) as usize || body.len() > MAX_FRAME {
        return Err(invalid());
    }
    serde_json::from_slice(body).map_err(|_| invalid())
}

/// The endpoint comes from the authenticated transport.
pub fn serve(cx: &App, pipe: Pipe, endpoint: String) -> Task<Result<()>> {
    serve_peer(cx, pipe, Some(endpoint))
}

pub fn serve_local(cx: &App, pipe: Pipe) -> Task<Result<()>> {
    serve_peer(cx, pipe, None)
}

fn serve_peer(cx: &App, mut pipe: Pipe, peer: Option<String>) -> Task<Result<()>> {
    cx.spawn(async move |cx| {
        let first = within(cx, OPEN_TIMEOUT, pipe.recv()).await?;
        let first = match first {
            Request::Knock {
                version,
                code,
                name,
            } => {
                return remote::serve_knock(pipe, peer, version, code, name, cx).await;
            }
            Request::Devices { version, command } => {
                let reply = if version == Version::current() {
                    cx.update(|cx| devices::execute(cx, peer, command)).await
                } else {
                    Err(invalid())
                };
                let reply = reply.map_err(|error| error.to_string());
                return within(cx, OPEN_TIMEOUT, pipe.send(&reply)).await;
            }
            first => first,
        };
        if peer.is_some() {
            devices::ready(cx).await?;
        }
        let check = || cx.update(|cx| peer.as_deref().map_or(Ok(()), |id| devices::access(cx, id)));
        let first = match first {
            Request::Subscribe { workspace, version } => {
                if let Err(access) = check() {
                    let reply = remote::Welcome::Refused { refused: access };
                    return within(cx, OPEN_TIMEOUT, pipe.send(&reply)).await;
                }
                return remote::subscribe(pipe, workspace, version, peer, cx).await;
            }
            Request::AttachPty {
                workspace,
                version,
                ticket,
                pty,
                offset,
            } => {
                let scope = ScopeId::local(workspace.clone());
                if let Err(access) = check() {
                    let reply = Err::<(), _>(Error::from(access).to_string());
                    return within(cx, OPEN_TIMEOUT, pipe.send(&reply)).await;
                }
                let connection =
                    cx.update(|cx| remote::host_connection(&ticket, &scope, peer.as_deref(), cx));
                if let Some(connection) = connection
                    && version == Version::current()
                {
                    let attachment = pty::serve(pipe, workspace, pty, offset, cx);
                    return until_disconnect(Some(&connection), attachment).await?;
                }
                return Err(offline());
            }
            first => first,
        };
        let Request::Start {
            id,
            workspace,
            version,
            ticket,
            call,
            mut cancelled,
        } = first
        else {
            return Err(invalid());
        };
        let scope = ScopeId::local(workspace);
        let connection = ticket.as_ref().and_then(|ticket| {
            cx.update(|cx| remote::host_connection(ticket, &scope, peer.as_deref(), cx))
        });
        let refusal = if let Err(access) = check() {
            Some(Error::from(access).to_string())
        } else if version != Version::current() {
            Some("host protocol or build version differs".into())
        } else if (peer.is_some() || ticket.is_some() || call.is_write()) && connection.is_none() {
            Some("host workspace subscription expired".into())
        } else {
            None
        };
        if let Some(message) = refusal {
            let reply = Reply::Refused(message);
            return within(cx, OPEN_TIMEOUT, pipe.send(&Response { id, reply })).await;
        }
        let Pipe { mut tx, mut rx } = pipe;
        match rx.try_recv() {
            Ok(frame) => {
                check_cancel(&frame, id)?;
                cancelled = true;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Closed) => return Err(closed()),
        }
        if call.is_write() {
            if cancelled {
                return Err(invalid());
            }
            let work = cx.update(|cx| dispatch_write(call, &scope, cx));
            let (ack, wait) = oneshot::channel();
            // The reply pipe can close before accepted work finishes.
            cx.spawn(async move |_| {
                let _ = ack.send(work.await);
            })
            .detach();
            let send = async {
                let reply = wait.await.map_err(|_| closed())?.unwrap_or_else(Reply::from);
                tx.send(encode(&Response { id, reply })?)
                    .await
                    .map_err(|_| closed())
            };
            pin_mut!(send);
            let run = async {
                match select(rx.next(), send).await {
                    Either::Left(_) => Err(closed()),
                    Either::Right((result, _)) => result,
                }
            };
            return until_disconnect(connection.as_ref(), run).await?;
        }
        let (op, replies) = cx.update(|cx| dispatch(cx, call, cancelled));
        let control = async {
            while let Some(frame) = rx.next().await {
                check_cancel(&frame, id)?;
                op.cancel();
            }
            Err(closed())
        };
        let send = async {
            pin_mut!(replies);
            while let Some(reply) = replies.next().await {
                let frame = match encode(&Response { id, reply }) {
                    Ok(frame) => frame,
                    Err(error) => {
                        op.cancel();
                        let reply = error.into();
                        return tx
                            .send(encode(&Response { id, reply })?)
                            .await
                            .map_err(|_| closed());
                    }
                };
                tx.send(frame).await.map_err(|_| closed())?;
            }
            Ok(())
        };
        pin_mut!(control, send);
        let run = async { select(control, send).await.factor_first().0 };
        until_disconnect(connection.as_ref(), run).await?
    })
}

fn dispatch_write(call: Call, scope: &ScopeId, cx: &mut App) -> Task<Result<Reply>> {
    match call {
        Call::CancelOp { op } => {
            if Activity::global(cx)
                .read(cx)
                .ops_in(scope)
                .any(|current| current.id == op)
            {
                Activity::cancel_op(op, cx);
                Task::ready(Ok(Reply::Written))
            } else {
                Task::ready(Err(Error::Other("host operation has ended".into())))
            }
        }
        Call::OpenPty { cwd } => {
            let ptys = Ptys::get(cx);
            let core = crate::core(cx).clone();
            let workspace = scope.workspace.clone();
            blocking::run(cx, move || {
                let id = ptys.open_shell(workspace, cwd, None, core.env().display)?;
                Ok(Reply::PtyOpened(id))
            })
        }
        Call::ClosePty { pty } => {
            let ptys = Ptys::get(cx);
            let workspace = scope.workspace.clone();
            blocking::run(cx, move || ptys.close(&workspace, pty).map(|()| Reply::Written))
        }
        Call::HostUpdate { action } => {
            let done = update::host_action(scope.clone(), action, cx);
            cx.spawn(async move |_| done.await.map(|()| Reply::Written))
        }
        #[cfg(test)]
        Call::TestWrite => {
            let write = tests::test_write(cx, scope);
            cx.spawn(async move |_| write.await.map(|()| Reply::Written))
        }
        _ => unreachable!("a write call was checked before dispatch"),
    }
}

fn check_cancel(frame: &[u8], id: u64) -> Result<()> {
    match decode(frame)? {
        Request::Cancel { id: request } if request == id => Ok(()),
        _ => Err(invalid()),
    }
}

fn dispatch(cx: &App, call: Call, cancelled: bool) -> (QueryId, impl Stream<Item = Reply> + use<>) {
    let (wake, stop) = AbortHandle::new_pair();
    let op = QueryId::local(cx, Some(wake));
    if cancelled {
        op.cancel();
    }
    let core = crate::core(cx).clone();
    let id = op.id;
    let cancel = core.ops.start(id);
    let host_status = matches!(&call, Call::HostUpdateStatus).then(|| update::host_status(cx));
    let (tx, rx) = mpsc::channel(BUFFER);
    let done = blocking::run(cx, move || {
        let result = if cancel.load(Ordering::SeqCst) {
            Err(Error::Cancelled)
        } else {
            match call {
                Call::Status { repo } => api::repo_status(&core, &repo).map(Reply::Status),
                Call::WorkingLineCounts { repo } => {
                    api::working_line_counts(&core, &repo).map(Reply::WorkingLineCounts)
                }
                Call::Log { repo, query } => log(&core, &repo, &query, id, tx, stop),
                Call::HostUpdateStatus => {
                    host_status.expect("host status request")().map(Reply::HostUpdateStatus)
                }
                _ => unreachable!("a query call was checked before dispatch"),
            }
        };
        core.ops.finish(id);
        if cancel.load(Ordering::SeqCst) {
            Reply::Cancelled
        } else {
            result.unwrap_or_else(Reply::from)
        }
    });
    (op, rx.map(Reply::Rows).chain(stream::once(done)))
}

fn log(
    core: &AppState,
    repo: &str,
    query: &LogQuery,
    id: u64,
    tx: mpsc::Sender<Vec<LogRow>>,
    stop: AbortRegistration,
) -> Result<Reply> {
    let output = Mutex::new((tx, Abortable::new(pending::<()>(), stop), Err(invalid())));
    api::log(core, repo, query, id, &|event| {
        let (tx, stop, result) = &mut *output.lock().unwrap();
        match event {
            LogEvent::Rows { rows, .. } => {
                let sent = futures::executor::block_on(select(stop, tx.send(rows)));
                if !matches!(sent, Either::Right((Ok(()), _))) {
                    core.ops.cancel(id);
                }
            }
            LogEvent::Done { truncated, .. } => *result = Ok(Reply::Log { truncated }),
            LogEvent::Error { error, .. } => *result = Err(Error::Other(error)),
        }
    });
    let (_, _, result) = output.into_inner().unwrap();
    result
}

async fn receive(
    cx: &AsyncApp,
    replies: impl Stream<Item = Result<Reply>>,
    mut on_batch: impl FnMut(Vec<LogRow>, &mut App),
) -> Result<Reply> {
    let batches = replies.ready_chunks(BUFFER);
    pin_mut!(batches);
    while let Some(batch) = batches.next().await {
        let mut rows = Vec::new();
        let mut done = None;
        for reply in batch {
            done = Some(match reply {
                Ok(Reply::Rows(chunk)) => {
                    rows.extend(chunk);
                    continue;
                }
                Ok(Reply::Cancelled) => Err(Error::Cancelled),
                Ok(Reply::Refused(message)) => Err(Error::Other(message)),
                reply => reply,
            });
            break;
        }
        if !rows.is_empty() {
            cx.update(|cx| on_batch(rows, cx));
        }
        if let Some(result) = done {
            return result;
        }
        cx.background_executor().timer(blocking::FRAME).await;
    }
    Err(closed())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fmt::Write;
    use std::path::PathBuf;
    use std::sync::{Arc, mpsc as sync};

    use detached_core::git::runner::{self, Kind, Opts};
    use detached_core::git::testutil::Sandbox;
    use detached_core::types::LogRefs;
    use gpui::{Global, TestAppContext};

    use super::*;
    use crate::remote::{LinkState, Remote};
    use crate::workspace::Workspace;

    #[cfg(unix)]
    #[gpui::test]
    fn a_host_pty_keeps_its_shell_and_size_when_the_client_leaves(cx: &mut TestAppContext) {
        use std::cell::Cell;

        use detached_core::proc::pty::{CommandBuilder, PtySize};

        let mut host = cx.new_app();
        let host_dir = crate::boot(&mut host);
        let _client = crate::boot(cx);
        let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
        let connect = |cx: &mut TestAppContext| {
            let remote = host.read(|host| {
                cx.update(|cx| Remote::loopback("home".into(), workspace.clone(), host, cx))
            });
            crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
            let scope = cx.read(|cx| remote.read(cx).scope().clone());
            (remote, scope)
        };
        let (remote, scope) = connect(cx);
        let started = host.read(|cx| {
            let ptys = Ptys::get(cx);
            ptys.set_emulator(|_| Ok(Box::new(|_| {})));
            let workspace = workspace.clone();
            let cwd = host_dir.path().to_path_buf();
            blocking::run(cx, move || {
                let mut command = CommandBuilder::new("/bin/sh");
                command.args([
                    "-c",
                    "stty -echo
                     n=0
                     while IFS= read -r line; do
                         n=$((n+1))
                         printf 'reply %s %s %s\\n' \"$n\" \"$line\" \"$(stty size)\"
                     done",
                ]);
                ptys.open_shell(workspace, cwd, Some(command), None)
            })
        });
        let foreground = cx.foreground_executor().clone();
        let pty = HostedPty {
            id: foreground.block_test(started).unwrap(),
            boot: scope.stamp().flatten().unwrap().boot,
        };
        assert_eq!(
            host.read(|cx| Ptys::get(cx).cwd(pty.id.as_u64())).as_deref(),
            Some(host_dir.path())
        );
        assert!(cx.read(|cx| Ptys::get(cx).cwd(pty.id.as_u64())).is_none());
        assert!(host.read(|cx| Ptys::get(cx).close("other", pty.id)).is_err());

        let attach = |cx: &TestAppContext, scope: &Scope, offset| {
            let task = cx.read(|cx| scope.attach_pty(cx, &pty, offset));
            foreground.block_test(task).unwrap()
        };
        let mut link = attach(cx, &scope, 0);
        assert!(
            foreground
                .block_test(link.send(pty::Control::Input(vec![b'x'])))
                .is_err()
        );
        assert!(matches!(
            foreground.block_test(link.recv()).unwrap(),
            pty::Event::Ready { next: 0 }
        ));
        let size = PtySize {
            rows: 31,
            cols: 92,
            pixel_width: 736,
            pixel_height: 496,
        };
        foreground.block_test(link.send(size.into())).unwrap();
        let send_and_read =
            |cx: &mut TestAppContext, mut link: PtyLink, input: &'static str, expected: &'static str| {
                let done = Rc::new(Cell::new(false));
                let finished = done.clone();
                let reply = cx.read(|cx| {
                    cx.spawn(async move |_| {
                        let result: Result<()> = async {
                            link.send(pty::Control::Input(input.as_bytes().to_vec())).await?;
                            let mut output = Vec::new();
                            loop {
                                match link.recv().await? {
                                    pty::Event::Changed {
                                        change: pty::Change::Output(bytes),
                                        ..
                                    } => {
                                        output.extend(bytes);
                                        if String::from_utf8_lossy(&output).contains(expected) {
                                            return Ok(());
                                        }
                                    }
                                    pty::Event::Exited => {
                                        return Err(Error::Other(format!(
                                            "PTY exited before printing {expected}"
                                        )));
                                    }
                                    _ => {}
                                }
                            }
                        }
                        .await;
                        finished.set(true);
                        result.map(|()| link)
                    })
                });
                crate::wait_until(cx, |_| done.get());
                foreground.block_test(reply).unwrap()
            };
        let link = send_and_read(cx, link, "alpha\n", "reply 1 alpha 31 92");
        let next = link.next;
        drop(link);
        drop(remote);
        cx.update(|_| ());
        cx.run_until_parked();
        let offline = cx.read(|cx| scope.close_pty(cx, &pty));
        assert!(matches!(foreground.block_test(offline), WriteOutcome::Refused(_)));

        let (_remote, scope) = connect(cx);
        let unavailable = cx.read(|cx| scope.attach_pty(cx, &pty, u64::MAX));
        assert!(matches!(
            foreground.block_test(unavailable),
            Err(AttachError::Unavailable(_))
        ));
        let mut fresh = attach(cx, &scope, 0);
        assert!(matches!(
            foreground.block_test(fresh.recv()).unwrap(),
            pty::Event::Changed { offset: 0, change: pty::Change::Resize(recorded) }
                if recorded == pty::Size::from(size)
        ));
        drop(fresh);
        let mut link = attach(cx, &scope, next);
        loop {
            match foreground.block_test(link.recv()).unwrap() {
                pty::Event::Ready { next: replay_end } => {
                    assert!(replay_end >= next);
                    break;
                }
                pty::Event::Changed { offset, .. } => assert!(offset >= next),
                pty::Event::Exited => panic!("PTY exited during replay"),
            }
        }
        let mut link = send_and_read(cx, link, "beta\n", "reply 2 beta 31 92");
        let close = cx.read(|cx| scope.close_pty(cx, &pty));
        assert!(matches!(foreground.block_test(close), WriteOutcome::Confirmed(())));
        loop {
            match foreground.block_test(link.recv()).unwrap() {
                pty::Event::Exited => break,
                pty::Event::Changed { .. } => {}
                pty::Event::Ready { .. } => panic!("unexpected replay boundary"),
            }
        }
        let invalid = cx.read(|cx| scope.open_pty(cx, host_dir.path().join("missing")));
        assert!(matches!(foreground.block_test(invalid), WriteOutcome::Refused(_)));
    }

    struct TestWrite {
        started: usize,
        release: Option<sync::Receiver<()>>,
        cancelled: Arc<std::sync::atomic::AtomicBool>,
    }

    impl Global for TestWrite {}

    pub(super) fn test_write(cx: &mut App, scope: &ScopeId) -> Task<Result<()>> {
        let fixture = cx.global_mut::<TestWrite>();
        fixture.started += 1;
        let release = fixture.release.take().unwrap();
        let cancelled = fixture.cancelled.clone();
        let done = Activity::global(cx).update(cx, |activity, cx| {
            activity.run_op_in(
                scope.clone(),
                "/repo",
                "Write",
                move |core, id, _| {
                    let flag = core.ops.start(id);
                    let _ = release.recv();
                    cancelled.store(flag.load(Ordering::SeqCst), Ordering::SeqCst);
                },
                cx,
            )
        });
        cx.spawn(async move |_| {
            done.await;
            Ok(())
        })
    }

    #[gpui::test]
    fn an_accepted_write_survives_a_lost_ack_and_reconnect_without_replay(cx: &mut TestAppContext) {
        let mut host = cx.new_app();
        let _host = crate::boot(&mut host);
        let _client = crate::boot(cx);
        let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
        let (release, wait) = sync::channel();
        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        host.update(|cx| {
            cx.set_global(TestWrite {
                started: 0,
                release: Some(wait),
                cancelled: cancelled.clone(),
            });
        });
        let (tx, mut pipes) = mpsc::unbounded();
        let remote = cx.update(|cx| {
            Remote::connect(
                "host".into(),
                workspace,
                move || {
                    let (client, host) = Pipe::pair();
                    tx.unbounded_send(host).unwrap();
                    std::future::ready(Ok(client))
                },
                cx,
            )
        });
        let foreground = cx.foreground_executor();
        let pipe = foreground.block_test(pipes.next()).unwrap();
        let feed = host.update(|cx| serve_local(cx, pipe));
        cx.run_until_parked();
        let (scope, boot) = cx.read(|cx| {
            let route = remote.read(cx);
            assert_eq!(route.state(), &LinkState::Online);
            let scope = route.scope().clone();
            let activity = Activity::global(cx);
            let (boot, ops) = activity.read(cx).host_ops(scope.id()).unwrap();
            assert!(ops.is_empty());
            (scope, boot.to_owned())
        });
        let old_ticket = scope.stamp().flatten().unwrap();
        let write = cx.read(|cx| scope.write(cx, Some(&boot), Call::TestWrite, written));
        let pipe = foreground.block_test(pipes.next()).unwrap();
        let ack = host.update(|cx| serve_local(cx, pipe));
        cx.run_until_parked();
        let id = host.read(|cx| {
            assert_eq!(cx.global::<TestWrite>().started, 1);
            Activity::global(cx).read(cx).ops[0].id
        });
        drop(ack);
        drop(feed);
        assert!(matches!(foreground.block_test(write), WriteOutcome::Unknown));
        cx.run_until_parked();
        cx.read(|cx| assert_eq!(remote.read(cx).state(), &LinkState::Reconnecting));
        let offline = cx.read(|cx| scope.write(cx, Some(&boot), Call::TestWrite, written));
        assert!(matches!(foreground.block_test(offline), WriteOutcome::Refused(_)));

        cx.executor().advance_clock(Duration::from_secs(1));
        let pipe = foreground.block_test(pipes.next()).unwrap();
        let _feed = host.update(|cx| serve_local(cx, pipe));
        cx.run_until_parked();
        cx.read(|cx| {
            assert_eq!(remote.read(cx).state(), &LinkState::Online);
            let activity = Activity::global(cx);
            let (seen, ops) = activity.read(cx).host_ops(scope.id()).unwrap();
            assert_eq!((seen, ops[0].id), (boot.as_str(), id));
            assert!(activity.read(cx).ops.is_empty());
        });

        let (mut stale, pipe) = Pipe::pair();
        let _stale = host.update(|cx| serve_local(cx, pipe));
        let outcome = foreground.block_test(async {
            stale.send(&Request::Start {
                id: request_id(),
                workspace: scope.id().workspace.clone(),
                version: Version::current(),
                ticket: Some(old_ticket),
                call: Call::CancelOp { op: id },
                cancelled: false,
            })
            .await
            .unwrap();
            stale.recv::<Response>().await.unwrap()
        });
        assert!(matches!(outcome.reply, Reply::Refused(_)));

        let cancel = cx.read(|cx| Activity::cancel_host_op(&scope, &boot, id, cx));
        let pipe = foreground.block_test(pipes.next()).unwrap();
        let _ack = host.update(|cx| serve_local(cx, pipe));
        assert!(matches!(
            foreground.block_test(cancel),
            WriteOutcome::Confirmed(())
        ));
        release.send(()).unwrap();
        crate::wait_until(&mut host, |cx| Activity::global(cx).read(cx).ops.is_empty());
        assert!(cancelled.load(Ordering::SeqCst));
        assert_eq!(host.read(|cx| cx.global::<TestWrite>().started), 1);
        cx.executor().advance_clock(blocking::FRAME);
        cx.run_until_parked();
        cx.read(|cx| {
            assert!(
                Activity::global(cx)
                    .read(cx)
                    .host_ops(scope.id())
                    .unwrap()
                    .1
                    .is_empty()
            );
        });
    }

    fn boot(cx: &mut TestAppContext, sb: Sandbox) -> tempfile::TempDir {
        cx.update(|cx| crate::init(Arc::new(sb.state), cx));
        crate::wait_until(cx, |cx| {
            crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
        });
        sb.dir
    }

    fn history(sb: &Sandbox, count: usize) -> PathBuf {
        sb.git(sb.dir.path(), &["init", "-q", "repo"]);
        let repo = sb.path("repo");
        let mut import = String::new();
        for n in 1..=count {
            let subject = format!("host {n}");
            writeln!(
                import,
                "commit refs/heads/main\nmark :{n}\ncommitter Test <t@e> {} +0000\ndata {}\n{subject}",
                1_000_000_000 + n,
                subject.len()
            )
            .unwrap();
            if n > 1 {
                writeln!(import, "from :{}", n - 1).unwrap();
            }
            import.push('\n');
        }
        runner::run(
            &sb.state.env(),
            &repo,
            &["fast-import", "--quiet"],
            Kind::Write,
            Opts {
                input: Some(import.into_bytes()),
                ..Opts::default()
            },
        )
        .unwrap()
        .ok()
        .unwrap();
        repo
    }

    fn head() -> LogQuery {
        LogQuery {
            refs: LogRefs::Head,
            path: None,
            text: None,
            author: None,
        }
    }

    #[gpui::test]
    fn loopback_reads_the_host_and_streams_in_order(cx: &mut TestAppContext) {
        const COMMITS: usize = 503;
        let host = Sandbox::new();
        let repo = history(&host, COMMITS);
        let host_head = host.git(&repo, &["rev-parse", "HEAD"]);
        std::fs::write(repo.join("host.txt"), "host").unwrap();
        let mut host_cx = cx.new_app();
        let host_dir = boot(&mut host_cx, host);
        let scope = host_cx.update(|cx| Scope::loopback("host".into(), "workspace".into(), cx));

        let mut client = Sandbox::new();
        client.git(client.dir.path(), &["init", "-q", "repo"]);
        let client_repo = client.path("repo");
        let client_head = client.commit(&client_repo, "client.txt", "client", "client");
        client.state.env.get_mut().unwrap().vars.extend([
            (
                "GIT_DIR".into(),
                client_repo.join(".git").display().to_string(),
            ),
            ("GIT_WORK_TREE".into(), client_repo.display().to_string()),
        ]);
        let client_config = client.state.config_dir.clone();
        let _client = boot(cx, client);
        let repo = repo.display().to_string();

        cx.executor().allow_parking();
        let local = Scope::local("client".into());
        let status = cx.update(|cx| local.status(cx, repo.clone()));
        assert_eq!(
            cx.foreground_executor().block_test(status).unwrap().head,
            Some(client_head)
        );
        let status = cx.update(|cx| scope.status(cx, repo.clone()));
        let status = cx.foreground_executor().block_test(status).unwrap();
        assert_eq!(status.head, Some(host_head));
        assert_eq!(status.changes[0].path, "host.txt");

        let subjects = Rc::new(RefCell::new(Vec::new()));
        let sink = subjects.clone();
        let (_query, task) = cx.update(|cx| {
            scope.log(cx, repo.clone(), head(), move |batch, cx| {
                assert_eq!(crate::core(cx).config_dir, client_config);
                sink.borrow_mut()
                    .extend(batch.into_iter().map(|row| row.subject));
            })
        });
        assert!(!cx.foreground_executor().block_test(task).unwrap());
        let expected: Vec<_> = (1..=COMMITS).rev().map(|n| format!("host {n}")).collect();
        assert_eq!(*subjects.borrow(), expected);

        let (query, task) = cx.update(|cx| {
            scope.log(cx, repo, head(), |_, _| panic!("cancelled log emitted rows"))
        });
        drop(query);
        assert!(matches!(
            cx.foreground_executor().block_test(task),
            Err(Error::Cancelled)
        ));

        let missing = host_dir.path().join("missing").display().to_string();
        let (_query, task) = cx.update(|cx| {
            scope.log(cx, missing, head(), |_, _| {
                panic!("failed log emitted rows")
            })
        });
        assert!(matches!(
            cx.foreground_executor().block_test(task),
            Err(Error::Other(message)) if message.contains("missing")
        ));
    }

    #[gpui::test]
    fn dropping_a_started_query_sends_its_request_id(cx: &mut TestAppContext) {
        let (client, mut host) = Pipe::pair();
        let pipe = RefCell::new(Some(client));
        let scope = Scope::remote("host".into(), "workspace".into(), move || {
            std::future::ready(Ok(pipe.borrow_mut().take().unwrap()))
        });
        let (query, task) = cx.update(|cx| scope.log(cx, "repo".into(), head(), |_, _| {}));
        let foreground = cx.foreground_executor();
        let request = foreground.block_test(host.rx.next()).unwrap();
        assert!(matches!(
            decode::<Request>(&request).unwrap(),
            Request::Start { id, workspace, cancelled: false, .. }
                if id == query.id && workspace == "workspace"
        ));
        let id = query.id;
        drop(query);
        let cancel = foreground.block_test(host.rx.next()).unwrap();
        check_cancel(&cancel, id).unwrap();
        let reply = Response {
            id,
            reply: Reply::Cancelled,
        };
        foreground
            .block_test(host.tx.send(encode(&reply).unwrap()))
            .unwrap();
        assert!(matches!(foreground.block_test(task), Err(Error::Cancelled)));
    }

    #[test]
    fn frames_require_one_complete_payload() {
        let mut bytes = encode(&Request::Cancel { id: 7 }).unwrap();
        check_cancel(&bytes, 7).unwrap();
        assert!(check_cancel(&bytes, 8).is_err());
        assert!(decode::<Request>(&bytes[..bytes.len() - 1]).is_err());
        bytes.push(0);
        assert!(decode::<Request>(&bytes).is_err());
    }
}
