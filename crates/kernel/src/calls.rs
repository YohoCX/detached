use std::future::{Future, pending};
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use detached_core::error::{Error, Result};
use detached_core::types::{LogEvent, LogQuery, LogRow, RepoStatus};
use detached_core::{api, state::AppState};
use futures::channel::mpsc;
use futures::future::{AbortHandle, AbortRegistration, Abortable, Either, LocalBoxFuture, select};
use futures::{FutureExt, SinkExt, Stream, StreamExt, pin_mut, stream};
use gpui::{App, AsyncApp, Task};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::blocking::{self, QueryId};

const BUFFER: usize = 4;
const MAX_FRAME: usize = 32 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Call {
    Status { repo: String },
    Log { repo: String, query: LogQuery },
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
}

impl Scope {
    pub fn local(workspace: String) -> Self {
        Self {
            id: ScopeId::local(workspace),
            link: Link::Local,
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
        }
    }

    pub fn loopback(machine: String, workspace: String, host: &App) -> Self {
        let (tx, mut rx) = mpsc::channel(BUFFER);
        host.spawn(async move |cx| {
            while let Some(pipe) = rx.next().await {
                cx.update(|cx| serve(cx, pipe)).detach();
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

    pub fn status(&self, cx: &App, repo: String) -> Task<Result<RepoStatus>> {
        let (query, reply) = self.invoke(cx, Call::Status { repo }, |_, _| {});
        cx.spawn(async move |_| {
            let _query = query;
            match reply.await? {
                Reply::Status(status) => Ok(status),
                _ => Err(invalid()),
            }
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
        let Link::Remote(open) = &self.link else {
            let (op, replies) = dispatch(cx, call, false);
            let task = cx.spawn(async move |cx| receive(cx, replies.map(Ok), on_batch).await);
            return (op, task);
        };
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let (query, mut cancel) = QueryId::remote(id);
        let (open, workspace) = (open.clone(), self.id.workspace.clone());
        let task = cx.spawn(async move |cx| {
            let Pipe { mut tx, rx } = open().await?;
            let cancelled = matches!(cancel.try_recv(), Ok(Some(())));
            let request = Request::Start {
                id,
                workspace,
                call,
                cancelled,
            };
            tx.send(encode(&request)?).await.map_err(|_| closed())?;
            let control = async move {
                if !cancelled && cancel.await.is_ok() {
                    let _ = tx.send(encode(&Request::Cancel { id })?).await;
                }
                pending().await
            };
            let replies = rx.map(|frame| {
                let Response { id: request, reply } = decode(&frame)?;
                if id != request {
                    return Err(invalid());
                }
                Ok(reply)
            });
            let read = receive(cx, replies, on_batch);
            pin_mut!(read, control);
            select(read, control).await.factor_first().0
        });
        (query, task)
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
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Request {
    Start {
        id: u64,
        workspace: String,
        call: Call,
        cancelled: bool,
    },
    Cancel {
        id: u64,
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
    Log { truncated: bool },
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

fn closed() -> Error {
    Error::Other("call pipe closed".into())
}

fn invalid() -> Error {
    Error::Other("invalid call frame".into())
}

fn encode(value: &impl Serialize) -> Result<Vec<u8>> {
    let mut bytes = vec![0; 4];
    serde_json::to_writer(&mut bytes, value)?;
    let len = bytes.len() - 4;
    if len > MAX_FRAME {
        return Err(Error::Other("call frame is too large".into()));
    }
    bytes[..4].copy_from_slice(&(len as u32).to_be_bytes());
    Ok(bytes)
}

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let (len, body) = bytes.split_first_chunk::<4>().ok_or_else(invalid)?;
    if body.len() != u32::from_be_bytes(*len) as usize || body.len() > MAX_FRAME {
        return Err(invalid());
    }
    serde_json::from_slice(body).map_err(|_| invalid())
}

/// Serve one request on the owning kernel.
pub fn serve(cx: &App, Pipe { mut tx, mut rx }: Pipe) -> Task<Result<()>> {
    cx.spawn(async move |cx| {
        let first = rx.next().await.ok_or_else(closed)?;
        let Request::Start {
            id,
            call,
            mut cancelled,
            ..
        } = decode(&first)?
        else {
            return Err(invalid());
        };
        match rx.try_recv() {
            Ok(frame) => {
                check_cancel(&frame, id)?;
                cancelled = true;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Closed) => return Err(closed()),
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
        select(control, send).await.factor_first().0
    })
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
    let (tx, rx) = mpsc::channel(BUFFER);
    let done = blocking::run(cx, move || {
        let result = if cancel.load(Ordering::SeqCst) {
            Err(Error::Cancelled)
        } else {
            match call {
                Call::Status { repo } => api::repo_status(&core, &repo).map(Reply::Status),
                Call::Log { repo, query } => log(&core, &repo, &query, id, tx, stop),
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
    use std::sync::Arc;

    use detached_core::git::runner::{self, Kind, Opts};
    use detached_core::git::testutil::Sandbox;
    use detached_core::types::LogRefs;
    use gpui::TestAppContext;

    use super::*;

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
                if id == query.id && workspace == "host"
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
