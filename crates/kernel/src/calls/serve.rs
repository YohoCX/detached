use detached_core::error::{Error, Result};
use detached_core::logger;
use futures::channel::{mpsc, oneshot};
use futures::future::{Either, select};
use futures::{SinkExt, StreamExt, pin_mut};
use gpui::{App, AsyncApp, Task};
use serde_json::Value;

use super::council;
use super::dispatch::{dispatch, dispatch_write};
use super::pages;
use super::{
    Call, OFFLOAD_DECODE, OPEN_TIMEOUT, Pipe, Reply, Request, Response, ScopeId, closed, decode,
    encode, invalid, until_disconnect,
};
use crate::pty;
use crate::remote::devices;
use crate::remote::{self, Connection, Ticket, within};

/// The endpoint comes from the authenticated transport.
pub fn serve(cx: &App, pipe: Pipe, endpoint: String) -> Task<Result<()>> {
    serve_peer(cx, pipe, Some(endpoint))
}

pub fn serve_local(cx: &App, pipe: Pipe) -> Task<Result<()>> {
    serve_peer(cx, pipe, None)
}

fn serve_peer(cx: &App, pipe: Pipe, peer: Option<String>) -> Task<Result<()>> {
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| serve_request(cx, pipe, peer).await,
    )
}

/// What a call begins with; one that this version does not know is refused in words.
async fn opening(cx: &AsyncApp, pipe: &mut Pipe, peer: Option<&str>) -> Result<Option<Request>> {
    let frame = within(cx, OPEN_TIMEOUT, async {
        pipe.rx.next().await.ok_or_else(closed)
    })
    .await?;
    let parsed = if frame.len() <= OFFLOAD_DECODE {
        decode_opening(&frame)
    } else {
        cx.background_executor()
            .spawn(async move { decode_opening(&frame) })
            .await
    }?;
    match parsed {
        Ok(first) => Ok(Some(first)),
        Err((id, call)) => {
            let said = "This version of Detached does not do that.";
            let reply = refuse(&call, peer, said.into());
            within(cx, OPEN_TIMEOUT, pipe.send(&Response { id, reply })).await?;
            Ok(None)
        }
    }
}

fn decode_opening(frame: &[u8]) -> Result<std::result::Result<Request, (u64, Value)>> {
    match decode(frame) {
        Ok(first) => Ok(Ok(first)),
        Err(error) => {
            let start = &decode::<Value>(frame).unwrap_or_default()["start"];
            let id = start["id"].as_u64().ok_or(error)?;
            Ok(Err((id, start["call"].clone())))
        }
    }
}

fn refuse(call: &Value, peer: Option<&str>, message: String) -> Reply {
    let key = || call.as_object()?.keys().next().map(String::as_str);
    let name = call.as_str().or_else(key).unwrap_or("a call");
    // Who asks may be a stranger, and so may the name.
    let name: String = name.chars().take(40).collect();
    let peer = peer.unwrap_or("this machine");
    logger::again("call", format!("Refused {name} of {peer}: {message}"));
    Reply::Refused(message)
}

async fn serve_request(cx: &AsyncApp, mut pipe: Pipe, peer: Option<String>) -> Result<()> {
    let first = match opening(cx, &mut pipe, peer.as_deref()).await? {
        None => return Ok(()),
        Some(Request::Knock {
            version,
            code,
            name,
            both,
        }) => {
            let asks = remote::Asks {
                version,
                code,
                name,
                both,
            };
            return remote::serve_knock(pipe, peer, asks, cx).await;
        }
        Some(Request::Devices { version, command }) => {
            let reply = if version.compatible() {
                cx.update(|cx| devices::execute(cx, peer, command)).await
            } else {
                Err(invalid())
            };
            let reply = reply.map_err(|error| error.to_string());
            return within(cx, OPEN_TIMEOUT, pipe.send(&reply)).await;
        }
        Some(first) => first,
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
            snapshot_version,
            controls,
            size,
        } => {
            let attach = pty::Attach {
                workspace,
                id: pty,
                offset,
                snapshot_version,
                controls,
                size,
            };
            let (ok, peer) = (version.compatible(), peer.as_deref());
            return attach_pty(cx, pipe, attach, ok, &ticket, peer, check()).await;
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
    let local = peer.is_none() && ticket.is_none();
    let bound = connection.is_some();
    let refusal = match check() {
        Err(access) => Some(Error::from(access).to_string()),
        Ok(()) if !version.compatible() => Some("host protocol version differs".into()),
        Ok(()) => refused(&call, &scope, local, bound, cx),
    };
    if let Some(message) = refusal {
        let reply = refuse(&serde_json::to_value(&call)?, peer.as_deref(), message);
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
        let (scope, connection) = (&scope, connection.as_ref());
        return write(cx, Pipe { tx, rx }, id, *call, scope, connection).await;
    }
    let (op, replies) = cx.update(|cx| dispatch(cx, &scope, *call, cancelled));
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
            if matches!(reply, Reply::ChatTranscript(_)) {
                pages::send(&mut tx, Response { id, reply }, cx).await?;
                continue;
            }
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
}

/// Why `call` is refused of a caller let in: a `local` one needs no subscription to read.
fn refused(
    call: &Call,
    scope: &ScopeId,
    local: bool,
    subscribed: bool,
    cx: &AsyncApp,
) -> Option<String> {
    let reports = matches!(call, Call::ReportManifest(_) | Call::ReportChunk { .. });
    if !subscribed && (!local || call.is_write() || reports) {
        return Some("The link between the machines was renewed. Try again.".into());
    }
    match call {
        Call::CouncilHistory { repo, .. } | Call::PreviewSharing { repo, .. }
            if !cx.update(|cx| council::repo_in(scope, repo, cx)) =>
        {
            Some("Repository is outside this workspace".into())
        }
        _ => None,
    }
}

async fn write(
    cx: &AsyncApp,
    Pipe { mut tx, mut rx }: Pipe,
    id: u64,
    call: Call,
    scope: &ScopeId,
    connection: Option<&Connection>,
) -> Result<()> {
    let (ack, wait) = oneshot::channel();
    // The reply pipe can close before accepted work finishes.
    cx.update(|cx| {
        let work = dispatch_write(call, scope, true, cx);
        crate::spawn(cx, async move |_| {
            let _ = ack.send(work.await);
        })
        .detach();
    });
    let send = async {
        tx.send(encode(&Response {
            id,
            reply: Reply::Accepted,
        })?)
        .await
        .map_err(|_| closed())?;
        let reply = wait
            .await
            .map_err(|_| closed())?
            .unwrap_or_else(Reply::from);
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
    until_disconnect(connection, run).await?
}

async fn attach_pty(
    cx: &AsyncApp,
    mut pipe: Pipe,
    attach: pty::Attach,
    compatible: bool,
    ticket: &Ticket,
    peer: Option<&str>,
    access: std::result::Result<(), devices::Access>,
) -> Result<()> {
    if let Err(access) = access {
        let reply = Err::<(), _>(Error::from(access).to_string());
        return within(cx, OPEN_TIMEOUT, pipe.send(&reply)).await;
    }
    let scope = ScopeId::local(attach.workspace.clone());
    match cx.update(|cx| remote::host_connection(ticket, &scope, peer, cx)) {
        Some(connection) if compatible => {
            until_disconnect(Some(&connection), pty::serve(pipe, attach, cx)).await?
        }
        _ => Err(closed()),
    }
}

pub(super) fn check_cancel(frame: &[u8], id: u64) -> Result<()> {
    match decode(frame)? {
        Request::Cancel { id: request } if request == id => Ok(()),
        _ => Err(invalid()),
    }
}
