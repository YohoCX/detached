use std::cell::RefCell;
use std::future::{Future, pending};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::types::{LogQuery, LogRow, RepoStatus, WorkingLineCounts};
use futures::channel::mpsc;
use futures::future::{Either, LocalBoxFuture, select};
use futures::{FutureExt, SinkExt, Stream, StreamExt, pin_mut, stream};
use gpui::{App, AsyncApp, Task};
use serde::{Deserialize, Serialize};

use crate::blocking::{self, QueryId};
use crate::proc;
use crate::remote::{Connection, Gate, Ticket, Version, within};
use crate::secrets::EnvEdit;
use crate::sharing::{Sharing, SharingEdit};

mod chat;
mod council;
mod dispatch;
mod files;
mod forge;
mod git;
mod history;
mod host;
mod jira;
pub(crate) mod pages;
mod pty;
mod repos;
mod review;
mod serve;
mod settings;
mod wire;
mod worksets;

pub use chat::{
    ArchiveHistory, AskAnswer, Attachment, ChatAction, ChatQuery, ChatRef, EARLIER, Earlier, GONE,
    HistoryEdit, IMAGE_MAX, OpenChat, Start, TEXT_MAX, TabChat,
};
pub use council::{CouncilAction, CouncilRef};
pub use detached_core::git::diff::TextWrite;
pub use detached_core::types::Folders;
use dispatch::{StreamOutput, dispatch, dispatch_write, keep};
pub use files::{
    FileData, FileRead, FileSettingsEdit, FileSource, FileStamp, OpenedFile, PreviewDocs,
};
pub use forge::{
    ForgeEdit, ForgeRead, ForgeView, MrComparison, MrDetail, PipelineHosts, PipelineRunOptions,
};
pub use git::{SyncOp, WorktreeEdit, WorktreeRecipe};
pub use history::{CommitComparison, CommitView, EMPTY_TREE, FindMatch};
pub use host::HostUpdateTarget;
pub use jira::{JiraBoards, JiraEdit, JiraIssueDetail, JiraRead, JiraView};
pub use pty::{AttachError, HostedPty, PtyInput, PtyLink};
pub use repos::{
    BranchEdit, BranchResult, CLONE, OwnCommits, WorkspaceEdit, clone_path, edit_workspaces,
};
pub use review::{FindingRef, FixAction};
pub use serve::{serve, serve_local};
pub use settings::{SettingsEdit, SettingsPage};
use wire::{BUFFER, payload, response};
pub use wire::{Call, MAX_FRAME, Pipe};
pub(crate) use wire::{
    Reply, Request, Response, closed, decode, decode_apart, encode, invalid, send,
};
pub(crate) use worksets::WorksetReply;
pub use worksets::{
    EditSession, InspectWorktrees, ProvisionPreview, RunWorkset, WorksetQuery, WorksetRun,
};

/// Why something is off for a host that runs an older Detached.
pub const OLDER: &str = "Detached on that machine is older and cannot do this. Update it there.";
const BATCH_ITEMS: usize = 512;
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
const ACK_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Debug)]
pub enum WriteOutcome<T> {
    Confirmed(T),
    Refused(Error),
    Unknown,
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

    pub fn draft_key(&self, path: PathBuf) -> detached_core::drafts::Key {
        detached_core::drafts::Key::new(self.ui_key("file.draft", &[]), path, self.is_local())
    }

    pub fn ui_key(&self, prefix: &str, tail: &[&str]) -> String {
        match &self.machine {
            Machine::Local => [prefix, &self.workspace]
                .into_iter()
                .chain(tail.iter().copied())
                .collect::<Vec<_>>()
                .join("."),
            Machine::Host(host) => {
                format!(
                    "remote.{prefix}.{}",
                    serde_json::json!([host, self.workspace, tail])
                )
            }
        }
    }

    /// What the keys of `ui_key` for all that lies under `head` begin with.
    pub(crate) fn ui_prefix(&self, prefix: &str, head: &str) -> String {
        let key = self.ui_key(prefix, &[head, ""]);
        key.strip_suffix(r#"""]]"#).unwrap_or(&key).to_owned()
    }
}

#[derive(Clone)]
pub struct Scope {
    id: ScopeId,
    link: Link,
    gate: Option<Gate>,
    /// What its machine is called; its copies share it.
    name: Rc<RefCell<String>>,
}

impl Scope {
    pub fn local(workspace: String) -> Self {
        Self {
            id: ScopeId::local(workspace),
            link: Link::Local,
            gate: None,
            name: Rc::default(),
        }
    }

    pub fn remote<F>(host: String, workspace: String, open: impl Fn() -> F + 'static) -> Self
    where
        F: Future<Output = Result<Pipe>> + 'static,
    {
        Self {
            name: Rc::new(RefCell::new(host.clone())),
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
        crate::spawn(host, async move |cx| {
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

    /// Tells what its machine is called.
    pub fn call_machine(&self, name: &str) {
        name.clone_into(&mut self.name.borrow_mut());
    }

    pub fn called(&self) -> String {
        self.name.borrow().clone()
    }

    pub(crate) fn away(&self) -> Error {
        Error::Other(format!("{} cannot be reached now", self.called()))
    }

    pub(crate) fn with_gate(mut self, gate: Gate) -> Self {
        self.gate = Some(gate);
        self
    }

    pub(crate) fn for_workspace(&self, workspace: String) -> Self {
        let mut scope = self.clone();
        scope.id.workspace = workspace;
        scope.gate = None;
        scope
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
                    .ok_or_else(|| self.away())
            })
            .transpose()
    }

    pub fn is_connected(&self) -> bool {
        self.connection().is_ok()
    }

    /// The host runs a Detached before 0.11.3. What came later is refused call by call, see `known`.
    pub fn is_older(&self) -> bool {
        self.host_level() < 1
    }

    pub(crate) fn host_level(&self) -> u32 {
        self.connection()
            .ok()
            .flatten()
            .map_or(Version::current().level, |c| c.version.level)
    }

    /// The version of Detached on this scope's machine; this one's while that is not known.
    pub fn app_version(&self) -> detached_core::adapters::Version {
        let connection = self.connection().ok().flatten();
        connection
            .and_then(|c| c.version.build.parse().ok())
            .unwrap_or_else(detached_core::adapters::app_version)
    }

    pub(crate) fn stamp(&self) -> Option<Option<Ticket>> {
        self.connection()
            .ok()
            .map(|connection| connection.map(|c| c.ticket))
    }

    pub fn status(&self, cx: &App, repo: String) -> Task<Result<RepoStatus>> {
        self.query(cx, Call::Status { repo }, |reply| match reply {
            Reply::Status(status) => Ok(status),
            _ => Err(invalid()),
        })
    }

    pub fn docs(&self, cx: &App, repo: String) -> Task<Result<detached_core::docs::Docs>> {
        self.query(cx, Call::Docs { repo }, |reply| match reply {
            Reply::Docs(docs) => Ok(docs),
            _ => Err(invalid()),
        })
    }

    pub(crate) fn compare_line_counts(
        &self,
        cx: &App,
        repo: String,
        base: Option<String>,
    ) -> Task<Result<WorkingLineCounts>> {
        self.query(
            cx,
            Call::WorkingLineCounts { repo, base },
            |reply| match reply {
                Reply::WorkingLineCounts(counts) => Ok(counts),
                _ => Err(invalid()),
            },
        )
    }

    pub fn env_overrides(
        &self,
        cx: &App,
        checkout: String,
    ) -> Task<Result<[detached_core::secrets::Profiles; 2]>> {
        self.query(cx, Call::EnvOverrides { checkout }, |reply| match reply {
            Reply::EnvOverrides(layers) => Ok(layers),
            _ => Err(invalid()),
        })
    }

    pub fn secret_hosts(
        &self,
        cx: &App,
        repo: Option<String>,
    ) -> Task<Result<Vec<detached_core::plugins::host::SecretHost>>> {
        self.query(cx, Call::SecretHosts { repo }, |reply| match reply {
            Reply::SecretHosts(hosts) => Ok(hosts),
            _ => Err(invalid()),
        })
    }

    pub fn edit_env(&self, cx: &App, edit: EnvEdit) -> Task<Result<()>> {
        self.edit(cx, Call::EditEnv(edit), written)
    }

    pub fn process_definitions(
        &self,
        cx: &App,
        repo: String,
    ) -> Task<Result<Vec<detached_core::processes::Entry>>> {
        self.query(cx, Call::ProcessDefinitions { repo }, |reply| match reply {
            Reply::ProcessDefinitions(mut entries) => {
                for entry in &mut entries {
                    if let Ok(def) = &mut entry.def {
                        def.name.clone_from(&entry.name);
                    }
                }
                Ok(entries)
            }
            _ => Err(invalid()),
        })
    }

    pub(crate) fn check_scripts(
        &self,
        cx: &App,
        repo: String,
    ) -> Task<Result<Vec<detached_core::processes::scripts::Candidate>>> {
        self.query(cx, Call::CheckScripts { repo }, |reply| match reply {
            Reply::CheckScripts(scripts) => Ok(scripts),
            _ => Err(invalid()),
        })
    }

    pub(crate) fn process_log(
        &self,
        cx: &App,
        repo: String,
        name: String,
        since: Option<u64>,
    ) -> Task<Result<proc::LogReply>> {
        let since = since.filter(|_| self.host_level() >= 2);
        self.query(
            cx,
            Call::ProcessLog { repo, name, since },
            |reply| match reply {
                Reply::ProcessLog(lines) => Ok(lines),
                _ => Err(invalid()),
            },
        )
    }

    pub fn edit_process(&self, cx: &App, repo: String, edit: proc::Edit) -> Task<Result<()>> {
        self.edit(cx, Call::EditProcess { repo, edit }, written)
    }

    pub fn read_sharing(&self, cx: &App, repo: String) -> Task<Result<Sharing>> {
        self.query(cx, Call::ReadSharing { repo }, |reply| match reply {
            Reply::Sharing(data) => Ok(data),
            _ => Err(invalid()),
        })
    }

    pub fn work_history(
        &self,
        cx: &App,
    ) -> Task<Result<Vec<detached_core::sessions::finish::Record>>> {
        self.query(cx, Call::WorkHistory, |reply| match reply {
            Reply::WorkHistory(history) => Ok(history),
            _ => Err(invalid()),
        })
    }

    pub fn edit_finish(
        &self,
        cx: &App,
        edit: detached_core::sessions::finish::Edit,
    ) -> Task<Result<detached_core::sessions::finish::Record>> {
        if matches!(edit, detached_core::sessions::finish::Edit::Drop { .. }) && self.is_older() {
            return Task::ready(Err(Error::Other(
                "This host keeps the stopped finish. Update Detached on the host.".into(),
            )));
        }
        self.edit(cx, Call::EditFinish(edit), |reply| match reply {
            Reply::FinishRecord(record) => Ok(record),
            _ => Err(invalid()),
        })
    }

    pub fn stop_finish_agent(&self, cx: &App, session: String, entry: String) -> Task<Result<()>> {
        self.edit(cx, Call::StopFinishAgent { session, entry }, written)
    }

    pub fn report_manifest(
        &self,
        cx: &App,
        report: detached_core::report::Source,
    ) -> Task<Result<detached_core::report::Manifest>> {
        self.query(cx, Call::ReportManifest(report), |reply| match reply {
            Reply::ReportManifest(report) => Ok(report),
            _ => Err(invalid()),
        })
    }

    pub fn report_chunk(
        &self,
        cx: &App,
        report: detached_core::report::Source,
        part: detached_core::report::Part,
        offset: u64,
    ) -> Task<Result<Vec<u8>>> {
        self.query(
            cx,
            Call::ReportChunk {
                report,
                part,
                offset,
            },
            |reply| match reply {
                Reply::ReportChunk(chunk) => Ok(chunk),
                _ => Err(invalid()),
            },
        )
    }

    pub fn preview_sharing(
        &self,
        cx: &App,
        repo: String,
        item: detached_core::store::Item,
    ) -> Task<Result<detached_core::store::ItemPreview>> {
        self.query(
            cx,
            Call::PreviewSharing { repo, item },
            |reply| match reply {
                Reply::SharingPreview(preview) => Ok(preview),
                _ => Err(invalid()),
            },
        )
    }

    pub fn edit_sharing(&self, cx: &App, edit: SharingEdit) -> Task<Result<()>> {
        self.edit(cx, Call::EditSharing(edit), written)
    }

    /// Refuses what the host could not take, before `text` goes to it.
    pub(crate) fn check_plugin_files(&self, text: &str) -> Result<()> {
        detached_core::plugins::files::check_text_size(text)?;
        if let Some(connection) = self.connection()?
            && !connection.version.plugin_files
        {
            return Err(Error::Other(
                "This host does not know plugins for files. Update Detached on the host.".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn query<T: 'static>(
        &self,
        cx: &App,
        call: Call,
        result: impl FnOnce(Reply) -> Result<T> + 'static,
    ) -> Task<Result<T>> {
        let (query, reply) = self.invoke::<()>(cx, call, |_| None, |_, _| {});
        cx.spawn(async move |_| {
            let _query = query;
            result(reply.await?)
        })
    }

    pub(crate) fn query_cancellable<T: 'static>(
        &self,
        cx: &App,
        call: Call,
        result: impl FnOnce(Reply) -> Result<T> + 'static,
    ) -> (QueryId, Task<Result<T>>) {
        let (query, reply) = self.invoke::<()>(cx, call, |_| None, |_, _| {});
        let task = cx.spawn(async move |_| result(reply.await?));
        (query, task)
    }

    pub fn log(
        &self,
        cx: &App,
        repo: String,
        query: LogQuery,
        on_batch: impl FnMut(Vec<LogRow>, &mut App) + 'static,
    ) -> (QueryId, Task<Result<bool>>) {
        self.stream(
            cx,
            Call::Log { repo, query },
            |reply| match reply {
                Reply::Rows(rows) => Some(std::mem::take(rows)),
                _ => None,
            },
            on_batch,
        )
    }

    fn stream<T: 'static>(
        &self,
        cx: &App,
        call: Call,
        chunk: fn(&mut Reply) -> Option<Vec<T>>,
        on_batch: impl FnMut(Vec<T>, &mut App) + 'static,
    ) -> (QueryId, Task<Result<bool>>) {
        let (query, reply) = self.invoke(cx, call, chunk, on_batch);
        let task = cx.spawn(async move |_| match reply.await? {
            Reply::StreamDone { truncated } => Ok(truncated),
            _ => Err(invalid()),
        });
        (query, task)
    }

    fn invoke<T: 'static>(
        &self,
        cx: &App,
        call: Call,
        chunk: fn(&mut Reply) -> Option<Vec<T>>,
        on_batch: impl FnMut(Vec<T>, &mut App) + 'static,
    ) -> (QueryId, Task<Result<Reply>>) {
        if self.id.is_local() {
            let (op, replies) = dispatch(cx, &self.id, call, false);
            let task = crate::spawn_or(
                cx,
                || Err(crate::app_closed()),
                async move |cx| receive(cx, replies.map(Ok), chunk, on_batch).await,
            );
            return (op, task);
        }
        let scope = self.clone();
        let connection = self.connection();
        let id = request_id();
        let (query, mut cancel) = QueryId::remote(id);
        let task = crate::spawn_or(
            cx,
            || Err(crate::app_closed()),
            async move |cx| {
                let connection = connection?;
                known(&call, connection.as_ref())?;
                let run = async {
                    let mut pipe = within(cx, OPEN_TIMEOUT, scope.open()).await?;
                    let cancelled = matches!(cancel.try_recv(), Ok(Some(())));
                    let transcript = matches!(call, Call::ChatQuery(ChatQuery::Transcript { .. }));
                    let request = scope.request(id, call, cancelled, connection.as_ref());
                    within(cx, OPEN_TIMEOUT, pipe.send(&request)).await?;
                    let Pipe { mut tx, rx } = pipe;
                    let control = async move {
                        if !cancelled && cancel.await.is_ok() {
                            let _ = tx.send(encode(&Request::Cancel { id })?).await;
                        }
                        pending().await
                    };
                    let cx = &*cx;
                    let replies = stream::unfold(rx, |mut rx| async move {
                        let frame = rx.next().await?;
                        let reply = if transcript {
                            pages::read(frame, &mut rx, cx).await
                        } else {
                            decode_apart(frame, cx).await
                        };
                        Some((reply.and_then(|r| response(id, r)), rx))
                    });
                    let read = receive(cx, replies, chunk, on_batch);
                    pin_mut!(read, control);
                    select(read, control).await.factor_first().0
                };
                let done = until_disconnect(connection.as_ref(), run).await;
                done.unwrap_or_else(|_| Err(scope.away()))
            },
        );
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
            call: Box::new(call),
            cancelled,
        }
    }

    fn write_call<T: 'static>(
        &self,
        cx: &App,
        boot: Option<&str>,
        call: Call,
        result: impl FnOnce(Reply) -> Result<T> + 'static,
    ) -> Task<WriteOutcome<T>> {
        if self.id.is_local() && boot.is_none() {
            let scope = self.id.clone();
            let begun = keep(call, &scope, cx);
            return crate::spawn_or(
                cx,
                || WriteOutcome::Unknown,
                async move |cx| {
                    let done = begun.unwrap_or_else(|call| {
                        cx.update(|cx| dispatch_write(*call, &scope, false, cx))
                    });
                    match done.await.and_then(result) {
                        Ok(value) => WriteOutcome::Confirmed(value),
                        Err(error) => WriteOutcome::Refused(error),
                    }
                },
            );
        }
        let connection = match self.connection() {
            Ok(Some(connection)) if boot.is_none_or(|boot| connection.ticket.boot == boot) => {
                connection
            }
            _ => return Task::ready(WriteOutcome::Refused(self.away())),
        };
        if let Err(error) = known(&call, Some(&connection)) {
            return Task::ready(WriteOutcome::Refused(error));
        }
        let scope = self.clone();
        crate::spawn_or(
            cx,
            || WriteOutcome::Unknown,
            async move |cx| {
                let open = within(cx, OPEN_TIMEOUT, scope.open());
                let mut pipe = match until_disconnect(Some(&connection), open)
                    .await
                    .unwrap_or_else(|_| Err(scope.away()))
                {
                    Ok(pipe) => pipe,
                    Err(error) => return WriteOutcome::Refused(error),
                };
                let id = request_id();
                let request = scope.request(id, call, false, Some(&connection));
                let frame = match encode(&request) {
                    Ok(frame) => frame,
                    Err(error) => return WriteOutcome::Refused(error),
                };
                let run = async {
                    let first = within(cx, ACK_TIMEOUT, async {
                        pipe.tx.send(frame).await.map_err(|_| closed())?;
                        response(id, pipe.recv().await?)
                    })
                    .await?;
                    match first {
                        Reply::Accepted => response(id, pipe.recv().await?),
                        reply => Ok(reply),
                    }
                };
                match until_disconnect(Some(&connection), run).await {
                    Ok(Ok(Reply::Refused(message))) => WriteOutcome::Refused(Error::said(message)),
                    Ok(Ok(Reply::ProcessExists(name))) => {
                        WriteOutcome::Refused(Error::ProcessExists(name))
                    }
                    Ok(Ok(Reply::DirtyWorktree(error))) => {
                        WriteOutcome::Refused(Error::DirtyWorktree(error))
                    }
                    Ok(Ok(Reply::PartialWorktreeRemoval(error))) => {
                        WriteOutcome::Refused(Error::PartialWorktreeRemoval(error))
                    }
                    Ok(Ok(Reply::Cancelled)) => WriteOutcome::Refused(Error::Cancelled),
                    Ok(Ok(reply)) => {
                        result(reply).map_or(WriteOutcome::Unknown, WriteOutcome::Confirmed)
                    }
                    _ => WriteOutcome::Unknown,
                }
            },
        )
    }

    pub(crate) fn edit<T: 'static>(
        &self,
        cx: &App,
        call: Call,
        decode: impl FnOnce(Reply) -> Result<T> + 'static,
    ) -> Task<Result<T>> {
        let done = self.write_call(cx, None, call, decode);
        cx.spawn(async move |_| match done.await {
            WriteOutcome::Confirmed(value) => Ok(value),
            WriteOutcome::Refused(error) => Err(error),
            WriteOutcome::Unknown => {
                Err(Error::Other("The host did not confirm the outcome".into()))
            }
        })
    }
}

/// Refuses a call that the host would not understand.
fn known(call: &Call, connection: Option<&Connection>) -> Result<()> {
    match connection.is_some_and(|c| c.version.level < call.level()) {
        true => Err(Error::Other(OLDER.into())),
        false => Ok(()),
    }
}

pub(crate) fn written(reply: Reply) -> Result<()> {
    match reply {
        Reply::Written => Ok(()),
        _ => Err(invalid()),
    }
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
            Either::Left(_) => Err(closed()),
            Either::Right((result, _)) => Ok(result),
        }
    } else {
        Ok(task.await)
    }
}

async fn receive<T>(
    cx: &AsyncApp,
    replies: impl Stream<Item = Result<Reply>>,
    chunk: fn(&mut Reply) -> Option<Vec<T>>,
    mut on_batch: impl FnMut(Vec<T>, &mut App),
) -> Result<Reply> {
    pin_mut!(replies);
    let mut next = replies.next().await;
    loop {
        let frame = cx.background_executor().timer(blocking::FRAME);
        pin_mut!(frame);
        let mut batch = Vec::new();
        let done = loop {
            let mut reply = match next.take() {
                Some(Ok(reply)) => reply,
                Some(Err(error)) => break Some(Err(error)),
                None => break Some(Err(closed())),
            };
            let Some(rows) = chunk(&mut reply) else {
                break Some(match reply {
                    Reply::Cancelled => Err(Error::Cancelled),
                    Reply::Refused(message) => Err(Error::said(message)),
                    reply => Ok(reply),
                });
            };
            batch.extend(rows);
            if batch.len() >= BATCH_ITEMS {
                (&mut frame).await;
                break None;
            }
            match select(&mut frame, replies.next()).await {
                Either::Left(_) => break None,
                Either::Right((reply, _)) => next = reply,
            }
        };
        if !batch.is_empty() {
            if done.is_some() {
                frame.await;
            }
            cx.update(|cx| on_batch(batch, cx));
        }
        if let Some(result) = done {
            return result;
        }
        next = replies.next().await;
    }
}

#[cfg(test)]
mod tests;
