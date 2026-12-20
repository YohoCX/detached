mod view;

use std::time::{Duration, Instant, UNIX_EPOCH};

use detached_core::error::{Error, Result};
use detached_remote::{EndpointId, OwnedRelay, RelayGrant, RelayUrl};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    AnyElement, App, AppContext, AsyncApp, Context, Entity, Subscription, Task, Window,
};
use kernel::calls::Pipe;
use kernel::remote::{LinkState, Remote, knock};

use super::super::{client, connect, open, remember_host};
use super::{
    Invitation, PipeOpener, deadline_from, default_device_name, endpoint_addr, pipe_opener,
    sheet_header,
};
use ui::Signal;

enum ConnectStep {
    Paste,
    Verify {
        invitation: Box<Invitation>,
        deadline: Option<Instant>,
    },
    Waiting {
        invitation: Box<Invitation>,
        device_name: String,
        deadline: Option<Instant>,
        status: WaitStatus,
    },
    Connected {
        invitation: Box<Invitation>,
        device_name: String,
        remote: Entity<Remote>,
    },
}

enum WaitStatus {
    Knocking,
    Syncing,
    Failed {
        heading: &'static str,
        detail: String,
    },
}

pub(super) struct ConnectSheet {
    code_input: Entity<InputState>,
    name_input: Entity<InputState>,
    step: ConnectStep,
    error: Option<String>,
    _knock_task: Option<Task<()>>,
    _tick_task: Option<Task<()>>,
    _remote_sub: Option<Subscription>,
    _input_subs: Vec<Subscription>,
}

impl ConnectSheet {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let code_input = cx.new(|cx| InputState::new(window, cx).placeholder("dtch-inv-1:…"));
        let name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Device name")
                .default_value(default_device_name())
        });
        let code_sub = cx.subscribe(&code_input, |this, _, e: &InputEvent, cx| match e {
            InputEvent::PressEnter { .. } => this.decode_and_continue(cx),
            InputEvent::Change if this.error.take().is_some() => cx.notify(),
            _ => {}
        });
        let name_sub = cx.subscribe(&name_input, |this, _, e: &InputEvent, cx| match e {
            InputEvent::PressEnter { .. } => this.start_knock(cx),
            InputEvent::Change if this.error.take().is_some() => cx.notify(),
            _ => {}
        });
        Self {
            code_input,
            name_input,
            step: ConnectStep::Paste,
            error: None,
            _knock_task: None,
            _tick_task: None,
            _remote_sub: None,
            _input_subs: vec![code_sub, name_sub],
        }
    }

    fn decode_and_continue(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.step, ConnectStep::Paste) {
            return;
        }
        let raw = self.code_input.read(cx).value().to_string();
        match Invitation::decode(&raw) {
            Ok(invitation) => {
                let deadline = invitation
                    .expires_at
                    .map(|secs| deadline_from(UNIX_EPOCH + Duration::from_secs(secs), cx));
                if deadline.is_some_and(|d| d <= cx.background_executor().now()) {
                    self.error = Some("Invitation has already expired.".into());
                    cx.notify();
                    return;
                }
                self.error = None;
                self.step = ConnectStep::Verify {
                    invitation: Box::new(invitation),
                    deadline,
                };
                if deadline.is_some() {
                    self.start_tick(cx);
                }
                cx.notify();
            }
            Err(err) => {
                self.error = Some(err.to_string());
                cx.notify();
            }
        }
    }

    fn back_to_paste(&mut self, cx: &mut Context<Self>) {
        self._knock_task = None;
        self._tick_task = None;
        self._remote_sub = None;
        self.error = None;
        self.step = ConnectStep::Paste;
        cx.notify();
    }

    fn replace_invitation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.back_to_paste(cx);
        self.code_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        let input = self.code_input.clone();
        window.defer(cx, move |window, cx| {
            input.update(cx, |input, cx| input.focus(window, cx))
        });
    }

    fn cancel_knock(&mut self, cx: &mut Context<Self>) {
        self._knock_task = None;
        self._remote_sub = None;
        let prev = std::mem::replace(&mut self.step, ConnectStep::Paste);
        if let ConnectStep::Waiting {
            invitation,
            deadline,
            ..
        } = prev
        {
            self.step = ConnectStep::Verify {
                invitation,
                deadline,
            };
            if deadline.is_some() {
                self.start_tick(cx);
            }
        }
        cx.notify();
    }

    fn start_knock(&mut self, cx: &mut Context<Self>) {
        let ConnectStep::Verify {
            invitation,
            deadline,
        } = &self.step
        else {
            return;
        };
        let invitation = (**invitation).clone();
        let deadline = *deadline;
        if deadline.is_some_and(|d| d <= cx.background_executor().now()) {
            self.error =
                Some("The invitation has expired. Enter a new invitation to continue.".into());
            cx.notify();
            return;
        }
        let device_name = self.name_input.read(cx).value().trim().to_owned();
        if device_name.is_empty() {
            self.error = Some("Enter a name for this device.".into());
            cx.notify();
            return;
        }
        if device_name.len() > 128 {
            self.error = Some("Device name must be 128 characters or fewer.".into());
            cx.notify();
            return;
        }
        self.error = None;
        self.step = ConnectStep::Waiting {
            invitation: Box::new(invitation.clone()),
            device_name: device_name.clone(),
            deadline,
            status: WaitStatus::Knocking,
        };
        if deadline.is_some() {
            self.start_tick(cx);
        }
        let opener = pipe_opener(cx);
        self._knock_task = Some(cx.spawn(async move |this, cx| {
            let pipe = match open_knock_pipe(&invitation, opener.clone(), cx).await {
                Ok(pipe) => pipe,
                Err(err) => {
                    _ = this.update(cx, |this, cx| this.fail_knock(&err.to_string(), cx));
                    return;
                }
            };
            let pairing = match knock(pipe, invitation.code.clone(), device_name.clone(), cx).await
            {
                Ok(pairing) => pairing,
                Err(err) => {
                    _ = this.update(cx, |this, cx| this.fail_knock(&err.to_string(), cx));
                    return;
                }
            };
            let expires_at = pairing.knock.expires_at;
            _ = this.update(cx, |this, cx| {
                let next = deadline_from(expires_at, cx);
                if let ConnectStep::Waiting { deadline, .. } = &mut this.step {
                    *deadline = Some(next);
                }
                this.start_tick(cx);
                cx.notify();
            });
            match pairing.wait().await {
                Ok(()) => {
                    _ = this.update(cx, |this, cx| {
                        this.on_approved(invitation, device_name, opener, cx);
                    });
                }
                Err(err) => {
                    _ = this.update(cx, |this, cx| this.fail_knock(&err.to_string(), cx));
                }
            }
        }));
        cx.notify();
    }

    fn on_approved(
        &mut self,
        invitation: Invitation,
        device_name: String,
        opener: Option<PipeOpener>,
        cx: &mut Context<Self>,
    ) {
        self._tick_task = None;
        let Some(addr) = endpoint_addr(&invitation) else {
            self.fail_knock("Host endpoint address is invalid.", cx);
            return;
        };
        let remote = match opener {
            Some(open_fn) => {
                let inv = invitation.clone();
                Remote::connect(
                    invitation.host.clone(),
                    invitation.workspace.clone(),
                    move || std::future::ready(open_fn(&inv)),
                    cx,
                )
            }
            None => connect(addr.clone(), invitation.workspace.clone(), cx),
        };
        remember_host(invitation.name.clone(), addr, remote.clone(), cx);
        if remote.read(cx).state() == &LinkState::Online {
            self.step = ConnectStep::Connected {
                invitation: Box::new(invitation),
                device_name,
                remote,
            };
            cx.notify();
            return;
        }
        self._remote_sub = Some(cx.observe(&remote, |this, remote, cx| {
            this.check_remote_sync(remote, cx);
        }));
        self.step = ConnectStep::Waiting {
            invitation: Box::new(invitation),
            device_name,
            deadline: None,
            status: WaitStatus::Syncing,
        };
        cx.notify();
    }

    fn check_remote_sync(&mut self, remote: Entity<Remote>, cx: &mut Context<Self>) {
        let state = remote.read(cx).state().clone();
        match state {
            LinkState::Online => {
                self._remote_sub = None;
                let prev = std::mem::replace(&mut self.step, ConnectStep::Paste);
                if let ConnectStep::Waiting {
                    invitation,
                    device_name,
                    ..
                } = prev
                {
                    self.step = ConnectStep::Connected {
                        invitation,
                        device_name,
                        remote,
                    };
                }
                cx.notify();
            }
            LinkState::Refused(access) => {
                self._remote_sub = None;
                self.fail_knock(&Error::from(access).to_string(), cx);
            }
            LinkState::Incompatible { client, host } => {
                self._remote_sub = None;
                self.fail_knock(
                    &format!(
                        "Version mismatch: client {} vs host {}",
                        client.build, host.build
                    ),
                    cx,
                );
            }
            LinkState::Down => {
                self._remote_sub = None;
                self.fail_knock("Approved, but could not sync the host workspace.", cx);
            }
            LinkState::Connecting | LinkState::Reconnecting => {}
        }
    }

    fn fail_knock(&mut self, detail: &str, cx: &mut Context<Self>) {
        self._knock_task = None;
        self._tick_task = None;
        let lower = detail.to_ascii_lowercase();
        let heading = if lower.contains("denied") {
            "Pairing denied"
        } else if lower.contains("expired") {
            "Invitation expired"
        } else {
            "Pairing failed"
        };
        if let ConnectStep::Waiting { status, .. } = &mut self.step {
            *status = WaitStatus::Failed {
                heading,
                detail: detail.to_owned(),
            };
            cx.notify();
        }
    }

    fn start_tick(&mut self, cx: &mut Context<Self>) {
        self._tick_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let wait = this
                    .update(cx, |this, cx| {
                        let now = cx.background_executor().now();
                        match &mut this.step {
                            ConnectStep::Verify {
                                deadline: Some(d), ..
                            } => {
                                let rem = d.saturating_duration_since(now);
                                cx.notify();
                                (!rem.is_zero()).then(|| rem.min(Duration::from_secs(1)))
                            }
                            ConnectStep::Waiting {
                                deadline: Some(d),
                                status: status @ WaitStatus::Knocking,
                                ..
                            } => {
                                let rem = d.saturating_duration_since(now);
                                if rem.is_zero() {
                                    *status = WaitStatus::Failed {
                                        heading: "Invitation expired",
                                        detail: "The one-time invitation expired before it was approved.".into(),
                                    };
                                    this._knock_task = None;
                                    cx.notify();
                                    None
                                } else {
                                    cx.notify();
                                    Some(rem.min(Duration::from_secs(1)))
                                }
                            }
                            _ => None,
                        }
                    })
                    .ok()
                    .flatten();
                let Some(delay) = wait else {
                    break;
                };
                cx.background_executor().timer(delay).await;
            }
        }));
    }

    pub(super) fn render_header(&self, cx: &App) -> AnyElement {
        let (signal, title, sub): (Option<Signal>, String, String) = match &self.step {
            ConnectStep::Paste => (
                None,
                "Connect to a host".into(),
                "Step 1 of 3 · Paste or type an invitation from any paired client".into(),
            ),
            ConnectStep::Verify {
                deadline: Some(deadline),
                ..
            } if *deadline <= cx.background_executor().now() => (
                Some(Signal::Fail),
                "Invitation expired".into(),
                "Enter a new invitation to continue with the same device name.".into(),
            ),
            ConnectStep::Verify { invitation, .. } => (
                None,
                "Verify host fingerprint".into(),
                format!(
                    "Step 2 of 3 · Confirm this matches {} before knocking",
                    invitation.name
                ),
            ),
            ConnectStep::Waiting {
                device_name,
                status,
                ..
            } => match status {
                WaitStatus::Knocking => (
                    None,
                    "Waiting for confirmation…".into(),
                    format!("Step 3 of 3 · Approve {device_name} on any paired device"),
                ),
                WaitStatus::Syncing => (
                    None,
                    "Syncing host workspace…".into(),
                    format!("Step 3 of 3 · {device_name} was approved"),
                ),
                WaitStatus::Failed { heading, .. } => (
                    Some(Signal::Fail),
                    (*heading).into(),
                    "Step 3 of 3 · Could not complete pairing".into(),
                ),
            },
            ConnectStep::Connected {
                invitation,
                device_name,
                ..
            } => (
                Some(Signal::Ready),
                format!("Connected to {}", invitation.name),
                format!("{device_name} is now paired with full access"),
            ),
        };
        sheet_header(signal, title, sub, None, cx)
    }
}

async fn open_knock_pipe(
    invitation: &Invitation,
    opener: Option<PipeOpener>,
    cx: &AsyncApp,
) -> Result<Pipe> {
    if let Some(open_fn) = opener {
        return open_fn(invitation);
    }
    let addr = endpoint_addr(invitation)
        .ok_or_else(|| Error::Other("Host endpoint ID is invalid.".into()))?;
    let link = cx.update(|cx| client(cx)).await?;
    let mut admitted = false;
    let mut admit_err = None;
    for entry in &invitation.grants {
        let Ok(url) = entry.url.parse::<RelayUrl>() else {
            continue;
        };
        let Ok(id) = entry.id.parse::<EndpointId>() else {
            continue;
        };
        let Ok(grant) = serde_json::from_value::<RelayGrant>(entry.grant.clone()) else {
            continue;
        };
        match link.admit(OwnedRelay { url, id }, addr.id, grant).await {
            Ok(()) => admitted = true,
            Err(err) => admit_err = Some(err),
        }
    }
    // An own relay can reject the grant when the device already has access.
    let pipe = open(&link, addr).await;
    if pipe.is_err()
        && !admitted
        && invitation.addrs.is_empty()
        && let Some(err) = admit_err
    {
        return Err(Error::Other(err.to_string()));
    }
    pipe
}
