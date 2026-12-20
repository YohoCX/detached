//! Hosted, broker and remote PTY follower loop for `Session`.

use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt;
use futures::channel::oneshot;
use gpui_kit::{AsyncApp, Context, WeakEntity};
use kernel::calls::{AttachError, HostedPty, PtyLink, Scope};
use kernel::pty::{self, Control};

use super::super::ghostty::Term;
use super::{Grid, Session};

const INITIAL_SIZE_WAIT: Duration = Duration::from_millis(100);

struct BatchState {
    next: u64,
    grid: Grid,
    title: Option<String>,
    cwd: Option<PathBuf>,
    running: Option<bool>,
    ready: bool,
    ready_host: bool,
    exited: bool,
    refusal: Option<String>,
    leader: Option<bool>,
}

fn apply_batch(
    term: &Mutex<Term>,
    batch: Vec<pty::Event>,
    mut next: u64,
    replaying: bool,
) -> io::Result<BatchState> {
    let mut refusal = None;
    let mut leader = None;
    let (mut ready, mut ready_host, mut exited) = (false, false, false);
    let mut term = super::super::lock(term);
    for event in batch {
        match event {
            pty::Event::Changed { offset, change } => {
                term.apply(&change, replaying && !ready);
                next = offset + 1;
            }
            pty::Event::Snapshot {
                next: cursor,
                size,
                bytes,
            } => {
                term.restore(&bytes, size)?;
                next = cursor;
            }
            pty::Event::Ready { host, .. } => {
                if let Some(host) = host {
                    term.set_hostname(host);
                    ready_host = true;
                }
                ready = true;
            }
            pty::Event::Exited => exited = true,
            pty::Event::InputRefused(error) => refusal = Some(error),
            pty::Event::Leader(owns) => leader = Some(owns),
        }
    }
    Ok(BatchState {
        next,
        grid: term.grid(),
        title: term.title(),
        cwd: term.cwd().cloned(),
        running: term.shell_running(),
        ready,
        ready_host,
        exited,
        refusal,
        leader,
    })
}

fn apply_state(
    s: &mut Session,
    state: BatchState,
    link: &PtyLink,
    attach_size: Option<pty::Size>,
    saw_host: bool,
    cx: &mut Context<Session>,
) {
    s.grid = state.grid;
    s.title = state.title;
    if let Some(cwd) = state.cwd {
        s.cwd = cwd;
    }
    s.shell_running = state.running;
    if let Some(error) = state.refusal {
        kernel::activity::say(error, true, cx);
    }
    if let Some(hosted) = &mut s.hosted
        && let Some(leader) = state
            .leader
            .or_else(|| (state.ready && !link.reports_leader()).then_some(true))
    {
        let first_ready = hosted.input.is_none();
        hosted.input = link.input();
        hosted.leader = leader;
        let accepted = first_ready
            && attach_size.is_some_and(|size| {
                if leader {
                    state.grid
                        == Grid {
                            cols: size.cols.into(),
                            rows: size.rows.into(),
                        }
                } else {
                    saw_host
                }
            });
        hosted.requested = if accepted { attach_size } else { None };
        if let Some(wanted) = hosted.wanted
            && hosted.requested != Some(wanted)
            && let Some(input) = &mut hosted.input
            && input.try_send(Control::Resize(wanted)).is_ok()
        {
            hosted.requested = Some(wanted);
        }
    }
    if state.exited {
        s.exited(cx);
    }
    if state.ready || state.exited || state.leader.is_some() {
        cx.notify();
    } else {
        s.redraw_on_frame(cx);
    }
}

pub(super) async fn follow_host(
    this: WeakEntity<Session>,
    term: Arc<Mutex<Term>>,
    scope: Scope,
    pty: HostedPty,
    sized: oneshot::Receiver<()>,
    cx: &mut AsyncApp,
) {
    let deadline = cx.background_executor().timer(INITIAL_SIZE_WAIT);
    let _ = futures::future::select(sized, deadline).await;
    let mut offset = 0;
    loop {
        let Ok(attach_size) = this.read_with(cx, |s, _| s.hosted.as_ref().and_then(|h| h.wanted))
        else {
            return;
        };
        let attach = cx.update(|cx| scope.attach_pty_sized(cx, &pty, offset, attach_size));
        match attach.await {
            Ok(mut link) => {
                let mut replaying = true;
                let mut saw_host = false;
                while let Ok(first) = link.recv().await {
                    let mut batch = vec![first];
                    while batch.len() < 16 {
                        let Some(Ok(event)) = link.recv().now_or_never() else {
                            break;
                        };
                        batch.push(event);
                    }
                    let term = term.clone();
                    let restored = cx
                        .background_executor()
                        .spawn(async move { apply_batch(&term, batch, offset, replaying) })
                        .await;
                    let state = match restored {
                        Ok(state) => state,
                        Err(error) => {
                            let _ = this.update(cx, |s, cx| {
                                if let Some(hosted) = &mut s.hosted {
                                    hosted.error =
                                        Some(format!("Cannot restore host terminal: {error}"));
                                }
                                cx.notify();
                            });
                            return;
                        }
                    };
                    offset = state.next;
                    saw_host |= state.ready_host;
                    let (ready, exited) = (state.ready, state.exited);
                    let shown = this.update(cx, |s, cx| {
                        apply_state(s, state, &link, attach_size, saw_host, cx);
                    });
                    if shown.is_err() || exited {
                        return;
                    }
                    replaying &= !ready;
                }
            }
            Err(AttachError::Unavailable(error)) => {
                let _ = this.update(cx, |s, cx| {
                    if let Some(hosted) = &mut s.hosted {
                        hosted.error = Some(error);
                    }
                    cx.notify();
                });
                return;
            }
            Err(AttachError::Disconnected) => {}
        }
        let shown = this.update(cx, |s, cx| {
            if let Some(hosted) = &mut s.hosted {
                hosted.input = None;
                hosted.leader = false;
                hosted.requested = None;
            }
            cx.notify();
        });
        if shown.is_err() {
            return;
        }
        cx.background_executor().timer(Duration::from_secs(1)).await;
    }
}
