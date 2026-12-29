use std::net::{Ipv4Addr, Ipv6Addr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Poll};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use iroh::endpoint::{ConnectError, Connection, ConnectionError, RecvStream, SendStream};
use iroh::{EndpointAddr, EndpointId};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Handle;
use tokio::sync::{Semaphore, mpsc as queue, watch};
use tokio::task::JoinSet;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tokio_util::task::AbortOnDropHandle;

use crate::link::{DIAL, Incoming, Link};

pub(crate) const TCP_ALPN: &[u8] = b"detached/tcp/1";
const MAX_REASON: usize = 512;
const MAX_FORWARD_STREAMS: usize = 64;
const MAX_PENDING_HEADERS: usize = 256;
const NO_ALPN_ERROR: &str = "host build has no port forwarding";

pub struct TcpRequest {
    peer: EndpointId,
    port: u16,
    send: SendStream,
    recv: RecvStream,
    runtime: Handle,
}

impl TcpRequest {
    pub fn peer(&self) -> EndpointId {
        self.peer
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Dials the host's loopback on the link runtime; dropping the handle cuts the tunnel.
    pub fn accept(self) -> AbortOnDropHandle<()> {
        let Self {
            port,
            mut send,
            recv,
            runtime,
            ..
        } = self;
        AbortOnDropHandle::new(runtime.spawn(async move {
            let dialed = timeout(DIAL, dial_loopback(port)).await;
            let mut tcp = match dialed {
                Ok(Ok(tcp)) => tcp,
                Ok(Err(error)) => {
                    _ = write_status(&mut send, Err(&error.to_string())).await;
                    return;
                }
                Err(_) => {
                    _ = write_status(&mut send, Err("Timed out dialing loopback")).await;
                    return;
                }
            };
            _ = tcp.set_nodelay(true);
            if write_status(&mut send, Ok(())).await.is_err() {
                return;
            }
            let mut stream = QuicStream::new(recv, send);
            if copy_bidirectional(&mut tcp, &mut stream).await.is_ok() {
                stream.finished = true;
            }
        }))
    }

    pub fn refuse(self, reason: &str) {
        let mut send = self.send;
        let reason = reason.to_owned();
        self.runtime.spawn(async move {
            _ = write_status(&mut send, Err(&reason)).await;
        });
    }
}

pub struct Forward {
    pub local: u16,
    pub active: watch::Receiver<usize>,
    pub last_error: watch::Receiver<Option<String>>,
    stop: CancellationToken,
    task: AbortOnDropHandle<()>,
}

impl Forward {
    /// Stops accepting and waits until the local listening sockets are closed.
    pub async fn close(self) {
        self.stop.cancel();
        _ = self.task.await;
    }
}

struct ActiveGuard(watch::Sender<usize>);

impl ActiveGuard {
    fn new(tx: watch::Sender<usize>) -> Self {
        tx.send_modify(|n| *n += 1);
        Self(tx)
    }
}

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.send_modify(|n| *n = n.saturating_sub(1));
    }
}

impl Link {
    pub async fn forward(
        &self,
        host: Arc<Mutex<EndpointAddr>>,
        remote: u16,
        local: u16,
    ) -> Result<Forward> {
        ensure!(remote != 0, "Invalid remote port 0");
        let link = self.clone();
        self.spawn(async move {
            let (v4, v6, bound) = bind_loopback(local).await?;
            let (active_tx, active) = watch::channel(0);
            let (error_tx, last_error) = watch::channel(None);
            let permits = Arc::new(Semaphore::new(MAX_FORWARD_STREAMS));
            let stop = CancellationToken::new();
            let cancel = stop.clone();
            let task = AbortOnDropHandle::new(tokio::spawn(async move {
                let mut tasks = JoinSet::new();
                loop {
                    let permit = tokio::select! {
                        biased;
                        _ = cancel.cancelled() => break,
                        _ = tasks.join_next(), if !tasks.is_empty() => continue,
                        permit = permits.clone().acquire_owned() => match permit {
                            Ok(permit) => permit,
                            Err(_) => break,
                        },
                    };
                    let tcp = tokio::select! {
                        biased;
                        _ = cancel.cancelled() => break,
                        _ = tasks.join_next(), if !tasks.is_empty() => continue,
                        accepted = accept_pair(&v4, v6.as_ref()) => match accepted {
                            Ok(tcp) => tcp,
                            Err(_) => continue,
                        },
                    };
                    let link = link.clone();
                    let host = host.clone();
                    let active_tx = active_tx.clone();
                    let error_tx = error_tx.clone();
                    tasks.spawn(async move {
                        let _permit = permit;
                        proxy_client(link, host, remote, tcp, active_tx, error_tx).await;
                    });
                }
                drop((v4, v6));
                tasks.shutdown().await;
            }));
            Ok(Forward {
                local: bound,
                active,
                last_error,
                stop,
                task,
            })
        })
        .await
    }

    #[cfg(test)]
    pub(crate) async fn open_tcp(
        &self,
        addr: EndpointAddr,
        port: u16,
    ) -> Result<(SendStream, RecvStream)> {
        let link = self.clone();
        self.spawn(async move { link.open_tcp_on_runtime(addr, port).await })
            .await
    }

    async fn open_tcp_on_runtime(
        &self,
        addr: EndpointAddr,
        port: u16,
    ) -> Result<(SendStream, RecvStream)> {
        let (mut send, mut recv) = self.open_tcp_bi(addr).await?;
        let header = async {
            send.write_all(&port.to_be_bytes()).await?;
            read_status(&mut recv).await
        };
        // Wait past the host's loopback dial timeout so slow refusals arrive as status 1.
        if let Err(err) = timeout(self.header_timeout().saturating_mul(2), header)
            .await
            .context("Port tunnel header timed out")
            .and_then(|res| res)
        {
            _ = send.reset(0u32.into());
            _ = recv.stop(0u32.into());
            return Err(err);
        }
        Ok((send, recv))
    }

    async fn open_tcp_bi(&self, addr: EndpointAddr) -> Result<(SendStream, RecvStream)> {
        timeout(self.dial_timeout(), async {
            let peer = self.tcp_peer(addr.id);
            let cached = {
                let guard = peer.lock().await;
                guard
                    .as_ref()
                    .filter(|c| c.close_reason().is_none())
                    .cloned()
            };
            if let Some(conn) = &cached
                && let Ok(bi) = conn.open_bi().await
            {
                return Ok(bi);
            }
            let conn = {
                let mut guard = peer.lock().await;
                if let Some(conn) = guard.as_ref().filter(|c| {
                    c.close_reason().is_none()
                        && cached
                            .as_ref()
                            .is_none_or(|old| old.stable_id() != c.stable_id())
                }) {
                    conn.clone()
                } else {
                    let conn = self
                        .endpoint()
                        .connect(addr, TCP_ALPN)
                        .await
                        .map_err(map_connect_error)?;
                    *guard = Some(conn.clone());
                    conn
                }
            };
            Ok(conn.open_bi().await?)
        })
        .await
        .context("Timed out connecting to host for port forwarding")?
    }
}

async fn proxy_client(
    link: Link,
    host: Arc<Mutex<EndpointAddr>>,
    remote: u16,
    mut tcp: TcpStream,
    active_tx: watch::Sender<usize>,
    error_tx: watch::Sender<Option<String>>,
) {
    _ = tcp.set_nodelay(true);
    let addr = host.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let (send, recv) = match link.open_tcp_on_runtime(addr, remote).await {
        Ok(bi) => bi,
        Err(error) => {
            let _ = error_tx.send(Some(error.to_string()));
            return;
        }
    };
    if error_tx.borrow().is_some() {
        let _ = error_tx.send(None);
    }
    let _active = ActiveGuard::new(active_tx);
    let mut stream = QuicStream::new(recv, send);
    if copy_bidirectional(&mut tcp, &mut stream).await.is_ok() {
        stream.finished = true;
    }
}

fn port_in_use(err: &std::io::Error) -> bool {
    err.kind() == std::io::ErrorKind::AddrInUse
        || (cfg!(windows) && err.kind() == std::io::ErrorKind::PermissionDenied)
}

async fn bind_loopback(local: u16) -> std::io::Result<(TcpListener, Option<TcpListener>, u16)> {
    let try_port = |port| async move {
        let v4 = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
        let bound = v4.local_addr()?.port();
        match TcpListener::bind((Ipv6Addr::LOCALHOST, bound)).await {
            Ok(v6) => Ok((v4, Some(v6), bound)),
            Err(err) if port_in_use(&err) => Err(err),
            Err(_) => Ok((v4, None, bound)),
        }
    };
    if local != 0
        && let Ok(pair) = try_port(local).await
    {
        return Ok(pair);
    }
    for _ in 0..15 {
        match try_port(0).await {
            Ok(pair) => return Ok(pair),
            Err(err) if port_in_use(&err) => continue,
            Err(err) => return Err(err),
        }
    }
    try_port(0).await
}

async fn accept_pair(v4: &TcpListener, v6: Option<&TcpListener>) -> std::io::Result<TcpStream> {
    match v6 {
        Some(v6) => tokio::select! {
            res = v4.accept() => res.map(|(s, _)| s),
            res = v6.accept() => res.map(|(s, _)| s),
        },
        None => v4.accept().await.map(|(s, _)| s),
    }
}

pub(crate) async fn accept_tcp(
    connection: Connection,
    incoming: queue::Sender<Incoming>,
    header_timeout: Duration,
) {
    let peer = connection.remote_id();
    let runtime = Handle::current();
    let mut headers = JoinSet::new();
    loop {
        tokio::select! {
            _ = incoming.closed() => break,
            _ = headers.join_next(), if !headers.is_empty() => {}
            stream = connection.accept_bi() => {
                let Ok((mut send, mut recv)) = stream else { break };
                if headers.len() >= MAX_PENDING_HEADERS {
                    _ = send.reset(0u32.into());
                    _ = recv.stop(0u32.into());
                    continue;
                }
                let incoming = incoming.clone();
                let runtime = runtime.clone();
                headers.spawn(async move {
                    let Ok(Ok(port)) = timeout(header_timeout, read_port(&mut recv)).await else {
                        _ = send.reset(0u32.into());
                        _ = recv.stop(0u32.into());
                        return;
                    };
                    let req = TcpRequest {
                        peer,
                        port,
                        send,
                        recv,
                        runtime,
                    };
                    let _ = incoming.send(Incoming::Tcp(req)).await;
                });
            }
        }
    }
}

async fn dial_loopback(port: u16) -> std::io::Result<TcpStream> {
    if port == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Invalid port 0",
        ));
    }
    let v4 = TcpStream::connect((Ipv4Addr::LOCALHOST, port));
    let v6 = TcpStream::connect((Ipv6Addr::LOCALHOST, port));
    tokio::pin!(v4, v6);
    tokio::select! {
        res = &mut v4 => match res {
            Ok(stream) => Ok(stream),
            Err(v4_err) => v6.await.map_err(|_| v4_err),
        },
        res = &mut v6 => match res {
            Ok(stream) => Ok(stream),
            Err(_) => v4.await,
        },
    }
}

async fn read_port(recv: &mut RecvStream) -> Result<u16> {
    let mut buf = [0u8; 2];
    recv.read_exact(&mut buf).await?;
    let port = u16::from_be_bytes(buf);
    ensure!(port != 0, "Invalid port 0");
    Ok(port)
}

async fn write_status(send: &mut SendStream, status: std::result::Result<(), &str>) -> Result<()> {
    let write = async {
        match status {
            Ok(()) => send.write_all(&[0]).await?,
            Err(reason) => {
                let reason = truncate_utf8(reason, MAX_REASON);
                let len = u16::try_from(reason.len()).unwrap_or(u16::MAX);
                let mut buf = Vec::with_capacity(3 + reason.len());
                buf.push(1);
                buf.extend_from_slice(&len.to_be_bytes());
                buf.extend_from_slice(reason.as_bytes());
                send.write_all(&buf).await?;
                let _ = send.finish();
            }
        }
        Ok(())
    };
    match timeout(DIAL, write).await {
        Ok(res) => res,
        Err(_) => {
            _ = send.reset(0u32.into());
            bail!("Timed out writing port tunnel status");
        }
    }
}

async fn read_status(recv: &mut RecvStream) -> Result<()> {
    let mut status = [0u8; 1];
    recv.read_exact(&mut status).await?;
    match status[0] {
        0 => Ok(()),
        1 => {
            let mut len_buf = [0u8; 2];
            recv.read_exact(&mut len_buf).await?;
            let len = usize::from(u16::from_be_bytes(len_buf));
            ensure!(len <= MAX_REASON, "Port tunnel error reason is too large");
            let mut reason = vec![0u8; len];
            recv.read_exact(&mut reason).await?;
            let reason = String::from_utf8(reason).context("Invalid port tunnel error reason")?;
            bail!("{reason}");
        }
        other => bail!("Unexpected port tunnel status {other}"),
    }
}

fn truncate_utf8(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn map_connect_error(error: ConnectError) -> anyhow::Error {
    if is_missing_alpn(&error) {
        return anyhow!("{NO_ALPN_ERROR}");
    }
    error.into()
}

fn is_missing_alpn(error: &ConnectError) -> bool {
    // RFC 9001 CRYPTO_ERROR (0x100) + TLS alert 120 (no_application_protocol).
    const NO_APPLICATION_PROTOCOL: u64 = 0x178;
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(err) = cur {
        if let Some(conn) = err.downcast_ref::<ConnectionError>() {
            match conn {
                ConnectionError::ConnectionClosed(close)
                    if u64::from(close.error_code) == NO_APPLICATION_PROTOCOL =>
                {
                    return true;
                }
                ConnectionError::TransportError(transport)
                    if u64::from(transport.code) == NO_APPLICATION_PROTOCOL =>
                {
                    return true;
                }
                _ => {}
            }
        }
        cur = err.source();
    }
    false
}

/// Resets the QUIC stream if dropped before bidirectional copy finishes cleanly.
struct QuicStream {
    recv: RecvStream,
    send: SendStream,
    finished: bool,
}

impl QuicStream {
    fn new(recv: RecvStream, send: SendStream) -> Self {
        Self {
            recv,
            send,
            finished: false,
        }
    }
}

impl Drop for QuicStream {
    fn drop(&mut self) {
        if !self.finished {
            _ = self.send.reset(0u32.into());
            _ = self.recv.stop(0u32.into());
        }
    }
}

impl AsyncRead for QuicStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.recv).poll_read(cx, buf)
    }
}

impl AsyncWrite for QuicStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        AsyncWrite::poll_write(Pin::new(&mut self.send), cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.send).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.send).poll_shutdown(cx)
    }
}
