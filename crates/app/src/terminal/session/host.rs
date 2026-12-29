//! Hosted, broker and remote PTY follower loop for `Session`.

use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use detached_core::error::{Error, Result};
use futures::FutureExt;
use futures::channel::oneshot;
use gpui_kit::{App, AppContext, AsyncApp, Context, Entity, WeakEntity};
use kernel::calls::{AttachError, HostedPty, PtyInput, PtyLink, Scope, WriteOutcome};
use kernel::pty::{self, Control, Ptys, Shells};
use kernel::remote::{LinkState, Remote, devices::Access};

use super::super::font;
use super::super::ghostty::Term;
use super::super::shared;
use super::{Grid, Opened, Screen, Session, shell_name};

const INITIAL_SIZE_WAIT: Duration = Duration::from_millis(100);

#[derive(Default)]
pub(super) struct Hosted {
    pub(super) input: Option<PtyInput>,
    pub(super) leader: bool,
    /// What was typed before the shell first answered.
    pub(super) held: Option<Vec<u8>>,
    pub(super) wanted: Option<pty::Size>,
    pub(super) requested: Option<pty::Size>,
    pub(super) sized: Option<oneshot::Sender<()>>,
    pub(super) error: Option<String>,
    pub(super) older_omitted: bool,
    pub(super) force_resize: bool,
}

impl Session {
    /// A new shell in `cwd` on the machine of `scope`, or in its home, for the strip of `mission`.
    pub(in crate::terminal) fn open(
        cwd: Option<PathBuf>,
        scope: Scope,
        mission: Option<String>,
        cx: &mut App,
    ) -> io::Result<Entity<Self>> {
        let folder = cwd.clone();
        let opening = shared::opening(scope.id(), cx);
        Self::hosted(
            folder,
            scope.clone(),
            cx,
            async move |this, term, sized, cx| {
                let opened = ask(cwd, &scope, mission, cx).await;
                let pty = match opened {
                    Ok((cwd, pty)) => {
                        let wanted = this.update(cx, |s, cx| {
                            s.cwd = cwd;
                            s.opened(scope.clone(), pty.clone(), cx);
                            !s.ended
                        });
                        let wanted = matches!(wanted, Ok(true));
                        let ended =
                            (!wanted).then(|| cx.update(|cx| shared::end(&scope, pty.clone(), cx)));
                        if wanted {
                            let pty = pty.clone();
                            cx.update(|cx| shared::remember_opened(pty, cx));
                        }
                        drop(opening);
                        cx.update(shared::settled);
                        if let Some(ended) = ended {
                            return ended.await;
                        }
                        pty
                    }
                    Err(e) => {
                        let words = format!("Cannot start the shell: {e}");
                        drop(opening);
                        cx.update(|cx| {
                            kernel::activity::say(words, true, cx);
                            shared::settled(cx);
                        });
                        _ = this.update(cx, |s, cx| s.exited(true, cx));
                        return;
                    }
                };
                follow_host(this, term, scope, pty, sized, cx).await;
            },
        )
    }

    pub fn attach_hosted(
        cwd: PathBuf,
        scope: Scope,
        pty: HostedPty,
        cx: &mut App,
    ) -> io::Result<Entity<Self>> {
        let (route, terminal) = (scope.clone(), pty.clone());
        let follow = async move |this, term, sized, cx: &mut _| {
            follow_host(this, term, route, terminal, sized, cx).await;
        };
        let session = Self::hosted(Some(cwd), scope.clone(), cx, follow)?;
        session.update(cx, |s, cx| s.opened(scope, pty, cx));
        Ok(session)
    }

    fn hosted(
        cwd: Option<PathBuf>,
        scope: Scope,
        cx: &mut App,
        life: impl AsyncFnOnce(WeakEntity<Self>, Arc<Mutex<Term>>, oneshot::Receiver<()>, &mut AsyncApp)
        + 'static,
    ) -> io::Result<Entity<Self>> {
        let screen = Screen::new(None)?;
        Ok(cx.new(|cx| {
            if let Some(remote) = Remote::get(scope.id(), cx) {
                cx.observe(&remote, |session: &mut Self, remote, cx| {
                    if *remote.read(cx).state() == LinkState::Refused(Access::Revoked) {
                        session.exited(true, cx);
                    } else {
                        cx.notify();
                    }
                })
                .detach();
            }
            let term = screen.term.clone();
            let (sized_tx, sized) = oneshot::channel();
            let lifecycle = kernel::spawn_entity(cx, async move |this, cx| {
                life(this, term, sized, cx).await;
            });
            let cwd = cwd.unwrap_or_default();
            let mut session = Self::with_screen(screen, cwd, None, None, lifecycle, cx);
            if scope.id().is_local() {
                session.shell = shell_name();
            }
            session.hosted = Some(Hosted {
                sized: Some(sized_tx),
                held: Some(vec![]),
                ..Hosted::default()
            });
            session
        }))
    }

    fn opened(&mut self, scope: Scope, pty: HostedPty, cx: &mut Context<Self>) {
        if pty.is_local() {
            self.processes = Ptys::get(cx).processes(pty.id);
            self.durable_doc = pty.id.durable().then(|| pty.id.as_u64());
        }
        if self.durable_doc.is_some() {
            self.font_offset = font::load(self.durable_doc, &self.cwd, cx);
        }
        self.host_target = Some((scope, pty));
        self.learn_work(cx);
        cx.observe_global::<Shells>(Self::learn_work).detach();
        self.sync_memory(cx);
        cx.emit(Opened);
        cx.notify();
    }

    fn learn_work(&mut self, cx: &mut Context<Self>) {
        let told = |(scope, pty): &(Scope, _)| pty::told(scope.id(), pty, cx);
        self.work = self.host_target.as_ref().and_then(told);
        self.tell(cx);
    }

    /// Whether its machine has not said yet which shell it is.
    pub(in crate::terminal) fn opening(&self) -> bool {
        self.hosted.is_some() && self.host_target.is_none() && !self.ended
    }

    pub(super) fn clear_pending(&mut self) {
        self.pending_input.clear();
        self._drain_input = None;
    }

    pub(super) fn has_writer(&self) -> bool {
        !self.ended
            && (self.input.is_some()
                || self
                    .hosted
                    .as_ref()
                    .is_some_and(|hosted| hosted.leader && hosted.input.is_some()))
    }

    fn send_now(&mut self, bytes: Vec<u8>) -> Option<Result<()>> {
        let control = Control::Input(bytes);
        if let Some(input) = &self.input {
            Some(input.send(control))
        } else {
            self.hosted
                .as_mut()
                .filter(|hosted| hosted.leader)
                .and_then(|hosted| hosted.input.as_mut())
                .map(|input| input.try_send(control))
        }
    }

    pub(super) fn flush_or_drain(&mut self, cx: &mut Context<Self>) -> bool {
        match self.flush_pending(cx) {
            SendOutcome::Sent => true,
            SendOutcome::Full => {
                self.ensure_drain(cx);
                true
            }
            SendOutcome::Stopped => false,
        }
    }

    fn flush_pending(&mut self, cx: &mut Context<Self>) -> SendOutcome {
        while let Some(chunk) = self.pending_input.front() {
            match self.send_now(chunk.clone()) {
                Some(Ok(())) => {
                    self.pending_input.pop_front();
                }
                Some(Err(Error::Io(err))) if err.kind() == io::ErrorKind::WouldBlock => {
                    return SendOutcome::Full;
                }
                Some(Err(error)) => {
                    self.clear_pending();
                    kernel::activity::say(error.to_string(), true, cx);
                    return SendOutcome::Stopped;
                }
                None => {
                    self.clear_pending();
                    return SendOutcome::Stopped;
                }
            }
        }
        SendOutcome::Sent
    }

    fn ensure_drain(&mut self, cx: &mut Context<Self>) {
        if self._drain_input.is_some() || self.pending_input.is_empty() {
            return;
        }
        self._drain_input = Some(kernel::spawn_entity(cx, async move |this, cx| {
            loop {
                let wait = this.read_with(cx, |s, _| {
                    let bytes = s.pending_input.front()?.len();
                    if let Some(input) = &s.input {
                        Some(WaitTarget::Local(input.clone(), bytes))
                    } else {
                        s.hosted
                            .as_ref()
                            .filter(|hosted| hosted.leader)
                            .and_then(|hosted| hosted.input.clone())
                            .map(|input| WaitTarget::Hosted(input, bytes))
                    }
                });
                match wait {
                    Ok(Some(WaitTarget::Local(input, bytes))) => input.wait_room(bytes).await,
                    Ok(Some(WaitTarget::Hosted(input, bytes))) => input.wait_room(bytes).await,
                    _ => {
                        let _ = this.update(cx, |s, _| s.clear_pending());
                        return;
                    }
                }
                let more = this.update(cx, |s, cx| {
                    if s.ended {
                        s.clear_pending();
                        return false;
                    }
                    match s.flush_pending(cx) {
                        SendOutcome::Full => true,
                        SendOutcome::Sent | SendOutcome::Stopped => {
                            s._drain_input = None;
                            false
                        }
                    }
                });
                if !matches!(more, Ok(true)) {
                    return;
                }
            }
        }));
    }
}

enum SendOutcome {
    Sent,
    Full,
    Stopped,
}

enum WaitTarget {
    Local(pty::Input, usize),
    Hosted(PtyInput, usize),
}

struct BatchState {
    next: u64,
    grid: Grid,
    title: Option<String>,
    cwd: Option<PathBuf>,
    running: Option<bool>,
    command: Option<String>,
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
            pty::Event::Ready { next: cursor, host } => {
                next = cursor;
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
        command: term.shell_command(),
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
    s.set_title(state.title);
    if let Some(cwd) = state.cwd {
        s.cwd = cwd;
    }
    s.shell_running = state.running;
    s.shell_command = state.command;
    s.tell(cx);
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
        let force = leader && hosted.wanted.is_some() && std::mem::take(&mut hosted.force_resize);
        if let Some(wanted) = hosted.wanted
            && (force || hosted.requested != Some(wanted))
            && let Some(input) = &mut hosted.input
        {
            if force
                && wanted.cols > 1
                && state.grid
                    == (Grid {
                        cols: wanted.cols.into(),
                        rows: wanted.rows.into(),
                    })
            {
                let _ = input.try_send(Control::Resize(pty::Size {
                    cols: wanted.cols - 1,
                    ..wanted
                }));
            }
            if input.try_send(Control::Resize(wanted)).is_ok() {
                hosted.requested = Some(wanted);
            }
        }
        if let Some(held) = hosted.held.take() {
            if leader {
                s.write(held, cx);
            } else if !held.is_empty() {
                kernel::activity::say("Not sent: another window controls this terminal", true, cx);
            }
        }
        if !leader {
            s.clear_pending();
        }
    }
    if state.exited {
        s.exited(true, cx);
    }
    if state.ready || state.exited || state.leader.is_some() {
        cx.notify();
    } else {
        s.redraw_on_frame(cx);
    }
}

/// Asks the machine of `scope` for a shell in `cwd`, or in its home.
async fn ask(
    cwd: Option<PathBuf>,
    scope: &Scope,
    mission: Option<String>,
    cx: &mut AsyncApp,
) -> Result<(PathBuf, HostedPty)> {
    let cwd = match cwd {
        Some(cwd) => cwd,
        None => cx.update(|cx| scope.folders(cx, None)).await?.path.into(),
    };
    let opened = cx.update(|cx| scope.open_pty(cx, cwd.clone(), mission));
    match opened.await {
        WriteOutcome::Confirmed(pty) => Ok((cwd, pty)),
        WriteOutcome::Refused(error) => Err(error),
        WriteOutcome::Unknown => Err(Error::Other(
            "The host did not confirm whether the terminal opened".into(),
        )),
    }
}

async fn follow_host(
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
    let mut from_kept = false;
    loop {
        let Ok(Some(attach_size)) = this.read_with(cx, |s, _| {
            (!s.ended).then(|| s.hosted.as_ref().and_then(|h| h.wanted))
        }) else {
            return;
        };
        let attach = cx.update(|cx| {
            if from_kept {
                scope.attach_pty_from_kept(cx, &pty, offset, attach_size)
            } else {
                scope.attach_pty_sized(cx, &pty, offset, attach_size)
            }
        });
        match attach.await {
            Ok(mut link) => {
                if from_kept {
                    let _ = this.update(cx, |s, cx| {
                        if let Some(hosted) = &mut s.hosted {
                            hosted.older_omitted = true;
                            hosted.force_resize = true;
                        }
                        cx.notify();
                    });
                }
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
                                s.fail_hosted(format!("Cannot restore host terminal: {error}"), cx);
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
                    if ready {
                        from_kept = false;
                    }
                    replaying &= !ready;
                }
            }
            Err(AttachError::Unavailable(error)) => {
                if !from_kept && error == pty::HISTORY_UNAVAILABLE {
                    from_kept = true;
                    continue;
                }
                let _ = this.update(cx, |s, cx| {
                    s.fail_hosted(error, cx);
                });
                return;
            }
            Err(AttachError::Disconnected) => {}
        }
        let keep = this.update(cx, |s, cx| {
            if s.ended {
                return false;
            }
            if let Some(hosted) = &mut s.hosted {
                hosted.input = None;
                hosted.leader = false;
                hosted.requested = None;
            }
            s.clear_pending();
            cx.notify();
            true
        });
        if !matches!(keep, Ok(true)) {
            return;
        }
        cx.background_executor().timer(Duration::from_secs(1)).await;
    }
}
