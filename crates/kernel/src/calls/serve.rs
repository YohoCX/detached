use detached_core::error::{Error, Result};
use futures::channel::{mpsc, oneshot};
use futures::future::{Either, select};
use futures::{SinkExt, StreamExt, pin_mut};
use gpui::{App, AsyncApp, Task};

use super::council;
use super::dispatch::{dispatch, dispatch_write};
use super::pages;
use super::{
    Call, OPEN_TIMEOUT, Pipe, Reply, Request, Response, ScopeId, closed, decode, encode, invalid,
    offline, until_disconnect,
};
use crate::pty;
use crate::remote::devices;
use crate::remote::{self, Ticket, within};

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

async fn serve_request(cx: &AsyncApp, mut pipe: Pipe, peer: Option<String>) -> Result<()> {
    let first = within(cx, OPEN_TIMEOUT, pipe.recv()).await?;
    let first = match first {
        Request::Knock {
            version,
            code,
            name,
            both,
        } => {
            let asks = remote::Asks {
                version,
                code,
                name,
                both,
            };
            return remote::serve_knock(pipe, peer, asks, cx).await;
        }
        Request::Devices { version, command } => {
            let reply = if version.compatible() {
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
    let refusal = if let Err(access) = check() {
        Some(Error::from(access).to_string())
    } else if !version.compatible() {
        Some("host protocol version differs".into())
    } else if (peer.is_some()
        || ticket.is_some()
        || call.is_write()
        || matches!(
            call.as_ref(),
            Call::ReportManifest(_) | Call::ReportChunk { .. }
        ))
        && connection.is_none()
    {
        Some("host workspace subscription expired".into())
    } else if let Call::CouncilHistory { repo, .. } | Call::PreviewSharing { repo, .. } =
        call.as_ref()
        && !cx.update(|cx| council::repo_in(&scope, repo, cx))
    {
        Some("Repository is outside this workspace".into())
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
        let (ack, wait) = oneshot::channel();
        // The reply pipe can close before accepted work finishes.
        cx.update(|cx| {
            let work = dispatch_write(*call, &scope, true, cx);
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
        return until_disconnect(connection.as_ref(), run).await?;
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
                pages::send(&mut tx, &Response { id, reply }, cx).await?;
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
        _ => Err(offline()),
    }
}

pub(super) fn check_cancel(frame: &[u8], id: u64) -> Result<()> {
    match decode(frame)? {
        Request::Cancel { id: request } if request == id => Ok(()),
        _ => Err(invalid()),
    }
}
