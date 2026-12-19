//! Pairing sheets: Connect to a host (Use Case 2) and Invite / Confirm device (Use Case 3).

use std::collections::HashSet;
use std::net::SocketAddr;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use detached_core::error::{Error, Result};
use detached_remote::{
    EndpointAddr, EndpointId, Link, OwnedRelay, PathKind, RelayGrant, RelayUrl, Relays,
    TransportAddr,
};
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext, AsyncApp, Bounds, ClipboardItem, Context, Entity,
    FontWeight, Global, InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, canvas, div, fill, point,
    prelude::FluentBuilder, px, size,
};
use kernel::activity::Activity;
use kernel::calls::{Pipe, ScopeId, WriteOutcome};
use kernel::remote::devices::{
    self, AdmissionGrant, Command, Invite, InviteRoutes, InviteStatus, Knock, Reply,
};
use kernel::remote::{LinkState, Remote, knock};
use kernel::settings::Settings;
use kernel::waiting::Waiting;
use kernel::workspace::Workspace;
use kernel::{blocking, core};
use serde::{Deserialize, Serialize};

use super::{
    PathInfo, RELAY_BLOCK, client, client_fingerprint, connect, fingerprint_for, host, host_key,
    live_path, open, remember_host, switch_to_host,
};
use crate::keymap;
use crate::shell;
use ui::key_hints::HintClick;
use ui::overlay::{Kind, Layer};
use ui::theme::mono;
use ui::{self, Signal, radius, space, text, theme};

pub const CONNECT_ID: &str = "remote.connect";
pub const INVITE_ID: &str = "remote.invite";
pub const CONFIRM_ID: &str = "remote.confirm";
pub const INVITE_PREFIX: &str = "dtch-inv-1:";

const SHEET_WIDTH: gpui_kit::Pixels = px(540.);
const INVITE_LIFETIME: Duration = Duration::from_secs(300);

type PipeOpener = Rc<dyn Fn(&Invitation) -> Result<Pipe>>;

#[derive(Default)]
struct PairConfig {
    pipe_opener: Option<PipeOpener>,
}

impl Global for PairConfig {}

pub fn set_pipe_opener(opener: impl Fn(&Invitation) -> Result<Pipe> + 'static, cx: &mut App) {
    cx.default_global::<PairConfig>().pipe_opener = Some(Rc::new(opener));
}

pub fn clear_pipe_opener(cx: &mut App) {
    if cx.has_global::<PairConfig>() {
        cx.global_mut::<PairConfig>().pipe_opener = None;
    }
}

fn pipe_opener(cx: &App) -> Option<PipeOpener> {
    cx.try_global::<PairConfig>()?.pipe_opener.clone()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invitation {
    #[serde(rename = "n")]
    pub name: String,
    #[serde(rename = "h")]
    pub host: String,
    #[serde(rename = "c")]
    pub code: String,
    #[serde(rename = "w", default, skip_serializing_if = "String::is_empty")]
    pub workspace: String,
    #[serde(rename = "r", default, skip_serializing_if = "Vec::is_empty")]
    pub relays: Vec<String>,
    #[serde(rename = "a", default, skip_serializing_if = "Vec::is_empty")]
    pub addrs: Vec<String>,
    #[serde(rename = "g", default, skip_serializing_if = "Vec::is_empty")]
    pub grants: Vec<AdmissionGrant>,
    #[serde(rename = "e", default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
}

impl Invitation {
    pub fn encode(&self) -> Result<String> {
        let json = serde_json::to_vec(self)?;
        Ok(format!("{INVITE_PREFIX}{}", b64url_encode(&json)))
    }

    pub fn decode(raw: &str) -> Result<Self> {
        let compact: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
        if compact.is_empty() {
            return Err(Error::Other("Paste an invitation code to continue.".into()));
        }
        let body = compact
            .strip_prefix(INVITE_PREFIX)
            .ok_or_else(|| Error::Other("Invitation code must start with dtch-inv-1:".into()))?;
        let bytes = b64url_decode(body.trim_end_matches('='))
            .ok_or_else(|| Error::Other("Invitation code is corrupted.".into()))?;
        let mut inv: Self = serde_json::from_slice(&bytes)
            .map_err(|_| Error::Other("Invitation code could not be decoded.".into()))?;
        inv.host = inv.host.trim().to_owned();
        inv.code = inv.code.trim().to_owned();
        inv.name = inv.name.trim().to_owned();
        if inv.host.is_empty() || inv.code.is_empty() {
            return Err(Error::Other(
                "Invitation code is missing host or pairing token.".into(),
            ));
        }
        if inv.name.is_empty() {
            inv.name = inv.host.clone();
        }
        Ok(inv)
    }

    pub fn fingerprint(&self) -> [String; 4] {
        fingerprint_for(&self.host)
    }

    pub fn endpoint_short(&self) -> String {
        short_id(&self.host)
    }

    pub fn route_label(&self) -> String {
        if let Some(url) = self.relays.first() {
            return url
                .strip_prefix("https://")
                .or_else(|| url.strip_prefix("http://"))
                .unwrap_or(url)
                .trim_end_matches('/')
                .to_owned();
        }
        if let Some(addr) = self.addrs.first() {
            return addr.clone();
        }
        "Direct / local".into()
    }

    pub fn endpoint_addr(&self) -> Option<EndpointAddr> {
        let id: EndpointId = self.host.parse().ok()?;
        let mut addr = EndpointAddr::new(id);
        for relay in &self.relays {
            if let Ok(url) = relay.parse::<RelayUrl>() {
                addr = addr.with_relay_url(url);
            }
        }
        for ip in &self.addrs {
            if let Ok(sock) = ip.parse::<SocketAddr>() {
                addr = addr.with_ip_addr(sock);
            }
        }
        Some(addr)
    }
}

#[derive(Clone)]
pub enum InviteTarget {
    Local {
        name: String,
        host_id: Option<String>,
        workspace: String,
    },
    Remote {
        name: String,
        host_id: String,
        workspace: String,
        remote: Entity<Remote>,
    },
}

impl InviteTarget {
    fn name(&self) -> &str {
        match self {
            Self::Local { name, .. } | Self::Remote { name, .. } => name,
        }
    }
}

pub fn open_connect(window: &mut Window, cx: &mut App) {
    if shell::overlay_active(window, cx).as_deref() == Some(CONNECT_ID) {
        shell::close_overlay(window, cx);
        return;
    }
    let view = cx.new(|cx| ConnectSheet::new(window, cx));
    let header_view = view.clone();
    let body_view = view.clone();
    let layer = Layer::new(
        CONNECT_ID,
        "Connect to a host",
        Kind::sheet(SHEET_WIDTH),
        move |_, _| body_view.clone().into_any_element(),
    )
    .fixed()
    .trigger_key("secondary-shift-c")
    .watch(&view)
    .header(move |_, cx| header_view.read(cx).render_header(cx));
    show_single(layer, window, cx);
}

pub fn open_invite(window: &mut Window, cx: &mut App) {
    let target = match super::active_host(cx) {
        Some(host) => InviteTarget::Remote {
            name: host.name,
            host_id: host.id,
            workspace: host.scope.workspace,
            remote: host.remote,
        },
        None => InviteTarget::Local {
            name: default_host_name(),
            host_id: None,
            workspace: Workspace::get(cx).local_id().workspace.clone(),
        },
    };
    open_invite_for(target, window, cx);
}

pub fn open_invite_for(target: InviteTarget, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| InviteSheet::new(target, window, cx));
    let header_view = view.clone();
    let body_view = view.clone();
    let layer = Layer::new(
        INVITE_ID,
        "Invite a new device",
        Kind::sheet(SHEET_WIDTH),
        move |_, _| body_view.clone().into_any_element(),
    )
    .fixed()
    .watch(&view)
    .header(move |_, cx| header_view.read(cx).render_header(cx));
    show_single(layer, window, cx);
}

pub fn open_confirm(target: InviteTarget, knock: Knock, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| ConfirmSheet::new(target, knock, window, cx));
    let header_view = view.clone();
    let body_view = view.clone();
    let primary_view = view.clone();
    let layer = Layer::new(
        CONFIRM_ID,
        "Confirm new device",
        Kind::sheet(SHEET_WIDTH),
        move |_, _| body_view.clone().into_any_element(),
    )
    .fixed()
    .primary(move |w, cx| primary_view.update(cx, |this, cx| this.decide(true, w, cx)))
    .watch(&view)
    .header(move |_, cx| header_view.read(cx).render_header(cx));
    show_single(layer, window, cx);
}

pub(crate) fn show_single(layer: Layer, window: &mut Window, cx: &mut App) {
    if shell::overlay_active(window, cx).is_some() {
        shell::replace_overlay(layer, window, cx);
    } else {
        shell::open_overlay(layer, window, cx);
    }
}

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

struct ConnectSheet {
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
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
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
        let Some(addr) = invitation.endpoint_addr() else {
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

    fn render_header(&self, cx: &App) -> AnyElement {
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

impl Render for ConnectSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let now = cx.background_executor().now();
        let (body, footer): (AnyElement, AnyElement) = match &self.step {
            ConnectStep::Paste => {
                let words = client_fingerprint(cx);
                let fp_label = words.join(" · ");
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(space::LG)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(space::SM)
                            .child(section_label("Invitation code", cx))
                            .child(
                                div()
                                    .font_family(mono(cx))
                                    .child(ui::input(&self.code_input, cx).id("remote.connect.code")),
                            )
                            .when_some(self.error.clone(), |d, err| {
                                d.child(error_line("remote.connect.error", err, cx))
                            }),
                    )
                    .child(
                        ui::card(div(), cx)
                            .p(space::LG)
                            .flex()
                            .flex_col()
                            .gap(space::SM)
                            .child(
                                div()
                                    .text_size(text::body())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child("Where to get an invitation"),
                            )
                            .child(
                                div()
                                    .text_size(text::small())
                                    .text_color(t.muted)
                                    .child("On any paired device open Settings › Remote › Invite device, or on the home machine's terminal run detached-cli pair."),
                            )
                            .child(
                                ui::card_inset(div(), cx)
                                    .mt(space::XS)
                                    .px(space::MD)
                                    .py(space::SM)
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(space::MD)
                                    .child(section_label(this_device_label(), cx))
                                    .child(
                                        div()
                                            .id("remote.connect.fingerprint")
                                            .test_support()
                                            .aria_label(fp_label.clone())
                                            .font_family(mono(cx))
                                            .text_size(text::label())
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.fg)
                                            .child(fp_label),
                                    ),
                            ),
                    )
                    .into_any_element();
                let footer = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(space::MD)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(ui::kbd("Esc", cx))
                            .child("cancel"),
                    )
                    .child(
                        ui::primary_button("remote.connect.continue", "Continue", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Continue")
                            .on_hint_click(cx.listener(|this, _, _, cx| {
                                this.decode_and_continue(cx);
                            })),
                    )
                    .into_any_element();
                (body, footer)
            }
            ConnectStep::Verify {
                invitation,
                deadline,
            } => {
                let host_fp = invitation.fingerprint();
                let host_fp_label = host_fp.join(" · ");
                let expired = deadline.is_some_and(|deadline| deadline <= now);
                let expiry = deadline.map(|d| {
                    if expired {
                        "Invitation expired".into()
                    } else {
                        format_countdown(d.saturating_duration_since(now))
                    }
                });
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(space::LG)
                    .child(
                        ui::card(div(), cx)
                            .p(space::LG)
                            .flex()
                            .flex_col()
                            .gap(space::MD)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(space::MD)
                                    .child(
                                        div()
                                            .id("remote.connect.hostName")
                                            .test_support()
                                            .aria_label(invitation.name.clone())
                                            .text_size(text::title())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.fg)
                                            .child(invitation.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .id("remote.connect.route")
                                            .test_support()
                                            .aria_label(invitation.route_label())
                                            .font_family(mono(cx))
                                            .text_size(text::label())
                                            .text_color(t.muted)
                                            .child(invitation.route_label()),
                                    ),
                            )
                            .child(section_label("Host key fingerprint", cx))
                            .child(fingerprint_pills(
                                "remote.connect.hostFingerprint",
                                &host_fp,
                                &host_fp_label,
                                cx,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(space::MD)
                                    .font_family(mono(cx))
                                    .text_size(text::label())
                                    .text_color(t.muted)
                                    .child(format!(
                                        "iroh endpoint ed25519 · {}",
                                        invitation.endpoint_short()
                                    ))
                                    .when_some(expiry, |d, exp| {
                                        d.child(
                                            div()
                                                .id("remote.connect.expiry")
                                                .test_support()
                                                .aria_label(exp.clone())
                                                .child(exp),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(space::SM)
                            .child(section_label(device_name_prompt(), cx))
                            .child(ui::input(&self.name_input, cx).id("remote.connect.name"))
                            .when_some(self.error.clone(), |d, err| {
                                d.child(error_line("remote.connect.error", err, cx))
                            }),
                    )
                    .into_any_element();
                let footer = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(space::MD)
                    .child(
                        ui::quiet_button("remote.connect.back", "← Back", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Back")
                            .on_hint_click(cx.listener(|this, _, _, cx| this.back_to_paste(cx))),
                    )
                    .child(if expired {
                        ui::primary_button("remote.connect.newInvite", "Enter new invitation", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Enter new invitation")
                            .on_hint_click(cx.listener(|this, _, window, cx| {
                                this.replace_invitation(window, cx)
                            }))
                    } else {
                        ui::primary_button("remote.connect.knock", "Send pairing request", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Send pairing request")
                            .on_hint_click(cx.listener(|this, _, _, cx| this.start_knock(cx)))
                    })
                    .into_any_element();
                (body, footer)
            }
            ConnectStep::Waiting {
                invitation,
                deadline,
                status,
                ..
            } => {
                let client_fp = client_fingerprint(cx).join(" · ");
                let host_fp = invitation.fingerprint().join(" · ");
                match status {
                    WaitStatus::Knocking => {
                        let exp = deadline
                            .map(|d| format_countdown(d.saturating_duration_since(now)))
                            .unwrap_or_else(|| "waiting…".into());
                        let body = div()
                            .flex()
                            .flex_col()
                            .gap(space::LG)
                            .child(
                                ui::card(div(), cx)
                                    .p(space::LG)
                                    .flex()
                                    .flex_col()
                                    .gap(space::MD)
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(space::MD)
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(space::MD)
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.fg)
                                                    .child(ui::signal_dot(Signal::Pulse, cx))
                                                    .child(format!(
                                                        "Knocking on {}",
                                                        invitation.name
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .id("remote.connect.expiry")
                                                    .test_support()
                                                    .aria_label(exp.clone())
                                                    .font_family(mono(cx))
                                                    .text_size(text::label())
                                                    .text_color(t.muted)
                                                    .child(exp),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(text::small())
                                            .text_color(t.muted)
                                            .child("Confirm the four words below match the prompt on your home window, phone, or host TTY:"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .gap(space::MD)
                                            .child(fingerprint_compare_card(
                                                "remote.connect.fingerprint",
                                                this_device_label(),
                                                client_fp,
                                                cx,
                                            ))
                                            .child(fingerprint_compare_card(
                                                "remote.connect.hostFingerprint",
                                                invitation.name.clone(),
                                                host_fp,
                                                cx,
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(text::label())
                                    .text_color(t.muted)
                                    .child("Every other paired client will also be notified once approved."),
                            )
                            .into_any_element();
                        let footer = div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(space::MD)
                            .child(
                                ui::quiet_button("remote.connect.cancel", "Cancel request", cx)
                                    .test_support()
                                    .role(Role::Button)
                                    .aria_label("Cancel request")
                                    .on_hint_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_knock(cx);
                                    })),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(space::SM)
                                    .text_size(text::label())
                                    .text_color(t.muted)
                                    .child(ui::kbd("Esc", cx))
                                    .child("close"),
                            )
                            .into_any_element();
                        (body, footer)
                    }
                    WaitStatus::Syncing => {
                        let body = ui::card(div(), cx)
                            .p(space::LG)
                            .flex()
                            .items_center()
                            .gap(space::MD)
                            .child(ui::signal_dot(Signal::Pulse, cx))
                            .child(
                                div()
                                    .text_size(text::body())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(format!("Approved — syncing {}…", invitation.name)),
                            )
                            .into_any_element();
                        let footer = div()
                            .flex()
                            .justify_end()
                            .child(
                                ui::quiet_button("remote.connect.close", "Close", cx)
                                    .test_support()
                                    .role(Role::Button)
                                    .aria_label("Close")
                                    .on_hint_click(|_, window, cx| {
                                        shell::close_overlay(window, cx)
                                    }),
                            )
                            .into_any_element();
                        (body, footer)
                    }
                    WaitStatus::Failed { heading, detail } => {
                        let body = ui::card(div(), cx)
                            .p(space::LG)
                            .flex()
                            .flex_col()
                            .gap(space::SM)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(space::MD)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(ui::signal_dot(Signal::Fail, cx))
                                    .child(*heading),
                            )
                            .child(
                                div()
                                    .id("remote.connect.error")
                                    .test_support()
                                    .aria_label(detail.clone())
                                    .text_size(text::small())
                                    .text_color(t.muted)
                                    .child(detail.clone()),
                            )
                            .into_any_element();
                        let expired = *heading == "Invitation expired";
                        let footer = div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(space::MD)
                            .child(
                                ui::button("remote.connect.close", "Close", cx)
                                    .test_support()
                                    .role(Role::Button)
                                    .aria_label("Close")
                                    .on_hint_click(|_, window, cx| {
                                        shell::close_overlay(window, cx)
                                    }),
                            )
                            .child(if expired {
                                ui::primary_button(
                                    "remote.connect.newInvite",
                                    "Enter new invitation",
                                    cx,
                                )
                                .test_support()
                                .role(Role::Button)
                                .aria_label("Enter new invitation")
                                .on_hint_click(cx.listener(
                                    |this, _, window, cx| this.replace_invitation(window, cx),
                                ))
                            } else {
                                ui::quiet_button("remote.connect.back", "Try another code", cx)
                                    .test_support()
                                    .role(Role::Button)
                                    .aria_label("Try another code")
                                    .on_hint_click(cx.listener(|this, _, window, cx| {
                                        this.replace_invitation(window, cx)
                                    }))
                            })
                            .into_any_element();
                        (body, footer)
                    }
                }
            }
            ConnectStep::Connected {
                invitation, remote, ..
            } => {
                let scope = remote.read(cx).scope().id().clone();
                let summary = synced_summary(&scope, cx);
                let (path_left, path_right) = path_summary(&invitation.host, cx);
                let chord = keymap::chord_for("workspace.switch", cx);
                let open_label = format!("Open {}", invitation.name);
                let target_remote = remote.clone();
                let body = ui::card(div(), cx)
                    .p(space::LG)
                    .flex()
                    .flex_col()
                    .gap(space::MD)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::MD)
                            .text_size(text::title())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(ui::signal_dot(Signal::Ready, cx))
                            .child("Paired & live"),
                    )
                    .child(
                        div()
                            .id("remote.connect.synced")
                            .test_support()
                            .aria_label(summary.clone())
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child(summary),
                    )
                    .child(
                        ui::card_inset(div(), cx)
                            .px(space::MD)
                            .py(space::SM)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(space::MD)
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.fg)
                            .child(path_left)
                            .child(div().text_color(t.muted).child(path_right)),
                    )
                    .into_any_element();
                let footer = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(space::MD)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child("Added to Workspace switcher")
                            .when(!chord.is_empty(), |d| d.child(ui::kbd(chord, cx))),
                    )
                    .child(
                        ui::primary_button("remote.connect.open", open_label.clone(), cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label(open_label)
                            .on_hint_click(move |_, window, cx| {
                                switch_to_host(target_remote.clone(), cx);
                                shell::close_overlay(window, cx);
                            }),
                    )
                    .into_any_element();
                (body, footer)
            }
        };

        ui::pinned(
            div().p(space::XL).child(body),
            div()
                .px(space::XL)
                .py(space::LG)
                .child(footer)
                .into_any_element(),
            cx,
        )
        .id("remote.connect.sheet")
        .test_support()
    }
}

enum InviteState {
    Loading,
    Ready {
        code: String,
        encoded: String,
        qr: Option<QrMatrix>,
        host_id: String,
        deadline: Instant,
    },
    Expired {
        host_id: String,
    },
    Error(String),
}

struct InviteSheet {
    target: InviteTarget,
    window: AnyWindowHandle,
    state: InviteState,
    copied: bool,
    baseline_knocks: HashSet<String>,
    transitioned: bool,
    _issue_task: Option<Task<()>>,
    _tick_task: Option<Task<()>>,
    _copied_task: Option<Task<()>>,
    _watch: Subscription,
}

impl InviteSheet {
    fn new(target: InviteTarget, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let handle = window.window_handle();
        let watch = match &target {
            InviteTarget::Local { .. } => {
                let weak = cx.weak_entity();
                devices::observe(cx, move |cx| {
                    let weak = weak.clone();
                    cx.defer(move |cx| {
                        _ = handle.update(cx, |_, window, cx| {
                            _ = weak.update(cx, |this, cx| this.check_knock(window, cx));
                        });
                    });
                })
            }
            InviteTarget::Remote { remote, .. } => {
                cx.observe_in(remote, window, |this, _, window, cx| {
                    this.check_knock(window, cx);
                })
            }
        };
        let mut sheet = Self {
            target,
            window: handle,
            state: InviteState::Loading,
            copied: false,
            baseline_knocks: HashSet::new(),
            transitioned: false,
            _issue_task: None,
            _tick_task: None,
            _copied_task: None,
            _watch: watch,
        };
        sheet.issue(cx);
        sheet
    }

    fn issue(&mut self, cx: &mut Context<Self>) {
        self.state = InviteState::Loading;
        self.copied = false;
        self.transitioned = false;
        self._tick_task = None;
        self._copied_task = None;
        self.baseline_knocks = match &self.target {
            InviteTarget::Local { .. } => HashSet::new(),
            InviteTarget::Remote { remote, .. } => remote
                .read(cx)
                .devices()
                .map(|d| d.pending.iter().map(|k| k.id.clone()).collect())
                .unwrap_or_default(),
        };
        let target = self.target.clone();
        let handle = self.window;
        self._issue_task = Some(cx.spawn(async move |this, cx| {
            let built = build_invitation(&target, cx).await;
            let ready = this
                .update(cx, |this, cx| {
                    let ok = match built {
                        Ok((invite, encoded, qr, host_id)) => {
                            let deadline = deadline_from(invite.expires_at, cx);
                            this.state = InviteState::Ready {
                                code: invite.code,
                                encoded,
                                qr,
                                host_id,
                                deadline,
                            };
                            this.start_tick(cx);
                            true
                        }
                        Err(err) => {
                            this.state = InviteState::Error(err.to_string());
                            false
                        }
                    };
                    cx.notify();
                    ok
                })
                .unwrap_or(false);
            if ready {
                cx.update(|cx| {
                    _ = handle.update(cx, |_, window, cx| {
                        _ = this.update(cx, |this, cx| this.check_knock(window, cx));
                    });
                });
            }
        }));
        cx.notify();
    }

    fn start_tick(&mut self, cx: &mut Context<Self>) {
        self._tick_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let wait = this
                    .update(cx, |this, cx| {
                        let now = cx.background_executor().now();
                        match &this.state {
                            InviteState::Ready {
                                deadline, host_id, ..
                            } => {
                                let rem = deadline.saturating_duration_since(now);
                                if rem.is_zero() {
                                    this.state = InviteState::Expired {
                                        host_id: host_id.clone(),
                                    };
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

    fn check_knock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.transitioned {
            return;
        }
        let InviteState::Ready { code, host_id, .. } = &self.state else {
            return;
        };
        let code = code.clone();
        let host_id = host_id.clone();
        match &self.target {
            InviteTarget::Local { .. } => match devices::invite_status(cx, &code) {
                Ok(InviteStatus::Pending(knock)) => self.transition_to_confirm(knock, window, cx),
                Ok(InviteStatus::Repaired(_)) => {
                    self.transitioned = true;
                    self._tick_task = None;
                    window.defer(cx, |window, cx| {
                        if shell::overlay_active(window, cx).as_deref() == Some(INVITE_ID) {
                            shell::close_overlay(window, cx);
                        }
                    });
                }
                Ok(InviteStatus::Waiting | InviteStatus::Refused(_)) => {}
                Err(_) => {
                    self._tick_task = None;
                    self.state = InviteState::Expired { host_id };
                    cx.notify();
                }
            },
            InviteTarget::Remote { remote, .. } => {
                let r = remote.read(cx);
                if let Some(devices) = r.devices() {
                    if !devices.enabled {
                        self._tick_task = None;
                        self.state = InviteState::Error("Remote access was turned off.".into());
                        cx.notify();
                        return;
                    }
                    if let Some(knock) = devices
                        .pending
                        .iter()
                        .find(|k| !self.baseline_knocks.contains(&k.id))
                        .cloned()
                    {
                        self.transition_to_confirm(knock, window, cx);
                    }
                } else if matches!(r.state(), LinkState::Refused(_) | LinkState::Down) {
                    self._tick_task = None;
                    self.state = InviteState::Error("Lost connection to the host.".into());
                    cx.notify();
                }
            }
        }
    }

    fn transition_to_confirm(&mut self, knock: Knock, window: &mut Window, cx: &mut Context<Self>) {
        self.transitioned = true;
        self._tick_task = None;
        let target = self.target.clone();
        window.defer(cx, move |window, cx| {
            if shell::overlay_active(window, cx).as_deref() == Some(INVITE_ID) {
                open_confirm(target, knock, window, cx);
            }
        });
    }

    fn copy_code(&mut self, cx: &mut Context<Self>) {
        let InviteState::Ready { encoded, .. } = &self.state else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(encoded.clone()));
        self.copied = true;
        self._copied_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            _ = this.update(cx, |this, cx| {
                this.copied = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn render_header(&self, cx: &App) -> AnyElement {
        let now = cx.background_executor().now();
        let name = self.target.name();
        let (signal, sub) = match &self.state {
            InviteState::Loading => (None, format!("Generating one-time invitation for {name}…")),
            InviteState::Ready { deadline, .. } => (
                None,
                format!(
                    "One-time invitation for {name} · {}",
                    format_countdown(deadline.saturating_duration_since(now))
                ),
            ),
            InviteState::Expired { .. } => {
                (Some(Signal::Fail), format!("Invitation for {name} expired"))
            }
            InviteState::Error(_) => (
                Some(Signal::Fail),
                format!("Could not create an invitation for {name}"),
            ),
        };
        sheet_header(
            signal,
            "Invite a new device".into(),
            sub,
            Some("remote.invite.expiry"),
            cx,
        )
    }
}

impl Render for InviteSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let body: AnyElement = match &self.state {
            InviteState::Loading => div()
                .h(px(160.))
                .flex()
                .child(ui::loading(cx))
                .into_any_element(),
            InviteState::Error(err) => ui::card(div(), cx)
                .p(space::LG)
                .flex()
                .flex_col()
                .gap(space::MD)
                .child(
                    div()
                        .id("remote.invite.error")
                        .test_support()
                        .aria_label(err.clone())
                        .text_size(text::body())
                        .text_color(t.error)
                        .child(err.clone()),
                )
                .child(
                    div().flex().child(
                        ui::button("remote.invite.regenerate", "Try again", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Try again")
                            .on_hint_click(cx.listener(|this, _, _, cx| this.issue(cx))),
                    ),
                )
                .into_any_element(),
            InviteState::Ready {
                encoded,
                qr,
                host_id,
                ..
            } => {
                let fp = fingerprint_for(host_id).join(" · ");
                let copy_label = if self.copied { "Copied" } else { "Copy code" };
                div()
                    .flex()
                    .flex_col()
                    .gap(space::LG)
                    .child(
                        div()
                            .flex()
                            .gap(space::LG)
                            .items_stretch()
                            .child(
                                ui::card(div(), cx)
                                    .flex_1()
                                    .min_w_0()
                                    .p(space::LG)
                                    .flex()
                                    .flex_col()
                                    .justify_between()
                                    .gap(space::MD)
                                    .child(section_label("Text code (for Mac / Linux)", cx))
                                    .child(
                                        ui::card_inset(div(), cx)
                                            .id("remote.invite.code")
                                            .test_support()
                                            .aria_label(encoded.clone())
                                            .p(space::MD)
                                            .overflow_hidden()
                                            .font_family(mono(cx))
                                            .text_size(text::label())
                                            .text_color(t.fg)
                                            .child(truncate_middle(encoded, 56)),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(space::SM)
                                            .child(
                                                ui::primary_button(
                                                    "remote.invite.copy",
                                                    copy_label,
                                                    cx,
                                                )
                                                .justify_center()
                                                .min_w(ui::theme::remote::copy_code_min())
                                                .test_support()
                                                .role(Role::Button)
                                                .aria_label(copy_label)
                                                .on_hint_click(cx.listener(|this, _, _, cx| {
                                                    this.copy_code(cx);
                                                })),
                                            )
                                            .child(
                                                ui::quiet_button(
                                                    "remote.invite.regenerate",
                                                    "Regenerate",
                                                    cx,
                                                )
                                                .test_support()
                                                .role(Role::Button)
                                                .aria_label("Regenerate")
                                                .on_hint_click(cx.listener(|this, _, _, cx| {
                                                    this.issue(cx);
                                                })),
                                            ),
                                    ),
                            )
                            .child(invite_qr_card("remote.invite.qr", qr.as_ref(), cx)),
                    )
                    .child(host_fingerprint_card(fp, cx))
                    .into_any_element()
            }
            InviteState::Expired { host_id } => {
                let fp = fingerprint_for(host_id).join(" · ");
                div()
                    .flex()
                    .flex_col()
                    .gap(space::LG)
                    .child(
                        ui::card(div(), cx)
                            .p(space::LG)
                            .flex()
                            .flex_col()
                            .gap(space::MD)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(space::MD)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(ui::signal_dot(Signal::Fail, cx))
                                    .child("Invitation expired"),
                            )
                            .child(
                                div()
                                    .id("remote.invite.error")
                                    .test_support()
                                    .aria_label("This one-time invitation expired after 5 minutes.")
                                    .text_size(text::small())
                                    .text_color(t.muted)
                                    .child("This one-time invitation expired after 5 minutes. Generate a fresh one to pair a device."),
                            )
                            .child(
                                div().flex().child(
                                    ui::primary_button(
                                        "remote.invite.regenerate",
                                        "Generate new invitation",
                                        cx,
                                    )
                                    .test_support()
                                    .role(Role::Button)
                                    .aria_label("Generate new invitation")
                                    .on_hint_click(cx.listener(|this, _, _, cx| {
                                        this.issue(cx);
                                    })),
                                ),
                            ),
                    )
                    .child(host_fingerprint_card(fp, cx))
                    .into_any_element()
            }
        };

        let footer = div()
            .px(space::XL)
            .py(space::LG)
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(ui::kbd("Esc", cx))
                    .child("close"),
            )
            .child(
                ui::quiet_button("remote.invite.close", "Close", cx)
                    .test_support()
                    .role(Role::Button)
                    .aria_label("Close")
                    .on_hint_click(|_, window, cx| shell::close_overlay(window, cx)),
            )
            .into_any_element();

        ui::pinned(div().p(space::XL).child(body), footer, cx)
            .id("remote.invite.sheet")
            .test_support()
    }
}

enum ConfirmStatus {
    Pending,
    Working,
    Expired,
    Resolved(&'static str),
    Error(String),
}

enum Decision {
    Local(Task<Result<Reply>>),
    Remote(Task<WriteOutcome<Reply>>),
}

struct ConfirmSheet {
    target: InviteTarget,
    knock: Knock,
    deadline: Instant,
    status: ConfirmStatus,
    _action_task: Option<Task<()>>,
    _tick_task: Option<Task<()>>,
    _watch: Subscription,
}

impl ConfirmSheet {
    fn new(
        target: InviteTarget,
        knock: Knock,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let deadline = deadline_from(knock.expires_at, cx);
        let handle = window.window_handle();
        let watch = match &target {
            InviteTarget::Local { .. } => {
                let weak = cx.weak_entity();
                devices::observe(cx, move |cx| {
                    let weak = weak.clone();
                    cx.defer(move |cx| {
                        _ = handle.update(cx, |_, _, cx| {
                            _ = weak.update(cx, |this, cx| this.sync_pending(cx));
                        });
                    });
                })
            }
            InviteTarget::Remote { remote, .. } => {
                cx.observe(remote, |this, _, cx| this.sync_pending(cx))
            }
        };
        let mut sheet = Self {
            target,
            knock,
            deadline,
            status: ConfirmStatus::Pending,
            _action_task: None,
            _tick_task: None,
            _watch: watch,
        };
        sheet.start_tick(cx);
        sheet
    }

    fn start_tick(&mut self, cx: &mut Context<Self>) {
        self._tick_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let wait = this
                    .update(cx, |this, cx| {
                        if !matches!(this.status, ConfirmStatus::Pending) {
                            return None;
                        }
                        let rem = this
                            .deadline
                            .saturating_duration_since(cx.background_executor().now());
                        if rem.is_zero() {
                            this.status = ConfirmStatus::Expired;
                            cx.notify();
                            None
                        } else {
                            cx.notify();
                            Some(rem.min(Duration::from_secs(1)))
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

    fn sync_pending(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.status, ConfirmStatus::Pending) {
            return;
        }
        let snapshot = match &self.target {
            InviteTarget::Local { .. } => devices::snapshot(cx),
            InviteTarget::Remote { remote, .. } => remote.read(cx).devices().cloned(),
        };
        let Some(devices) = snapshot else {
            return;
        };
        if devices.pending.iter().any(|k| k.id == self.knock.id) {
            return;
        }
        self._tick_task = None;
        if devices.paired.contains_key(&self.knock.endpoint) {
            self.status = ConfirmStatus::Resolved("Already approved on another device.");
        } else if cx.background_executor().now() >= self.deadline {
            self.status = ConfirmStatus::Expired;
        } else {
            self.status = ConfirmStatus::Resolved("Pairing request was already resolved.");
        }
        cx.notify();
    }

    fn decide(&mut self, approve: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.status, ConfirmStatus::Pending) {
            return;
        }
        self.status = ConfirmStatus::Working;
        self._tick_task = None;
        let knock_id = self.knock.id.clone();
        let device_name = self.knock.name.clone();
        let command = if approve {
            Command::Approve { knock: knock_id }
        } else {
            Command::Deny { knock: knock_id }
        };
        let pending = match &self.target {
            InviteTarget::Local { .. } => Decision::Local(devices::local(cx, command)),
            InviteTarget::Remote { remote, .. } => {
                Decision::Remote(remote.read(cx).manage(command, cx))
            }
        };
        self._action_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = match pending {
                Decision::Local(task) => task.await.map(|_| ()),
                Decision::Remote(task) => match task.await {
                    WriteOutcome::Confirmed(_) => Ok(()),
                    WriteOutcome::Refused(err) => Err(err),
                    WriteOutcome::Unknown => Err(Error::Other(
                        "Host reply was lost before confirmation.".into(),
                    )),
                },
            };
            _ = this.update_in(cx, |this, window, cx| match result {
                Ok(()) => {
                    let msg = if approve {
                        format!("Paired {device_name}")
                    } else {
                        format!("Denied {device_name}")
                    };
                    Activity::global(cx).update(cx, |a, cx| a.say(msg, false, cx));
                    shell::close_overlay(window, cx);
                }
                Err(err) => {
                    let text = err.to_string();
                    if text.to_ascii_lowercase().contains("expired") {
                        this.status = ConfirmStatus::Expired;
                    } else {
                        this.status = ConfirmStatus::Error(text);
                    }
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn render_header(&self, cx: &App) -> AnyElement {
        let now = cx.background_executor().now();
        let (signal, sub) = match &self.status {
            ConfirmStatus::Pending | ConfirmStatus::Working => (
                Some(Signal::Wait),
                format!(
                    "A device knocked using your one-time invitation · {}",
                    format_countdown(self.deadline.saturating_duration_since(now))
                ),
            ),
            ConfirmStatus::Expired => (
                Some(Signal::Fail),
                "This pairing request expired before confirmation".into(),
            ),
            ConfirmStatus::Resolved(msg) => (Some(Signal::Neutral), (*msg).into()),
            ConfirmStatus::Error(_) => (
                Some(Signal::Fail),
                "Could not confirm this pairing request".into(),
            ),
        };
        sheet_header(
            signal,
            "Confirm new device".into(),
            sub,
            Some("remote.confirm.expiry"),
            cx,
        )
    }
}

impl Render for ConfirmSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let fp = fingerprint_for(&self.knock.endpoint);
        let fp_label = fp.join(" · ");
        let host_name = self.target.name().to_owned();
        let access_copy = format!(
            "Full equal access: approving grants chats, git, files, Settings, pairing and revoking, and {host_name} terminal tabs. Confirm the four words match on {}.",
            self.knock.name
        );
        let active = matches!(self.status, ConfirmStatus::Pending);
        let working = matches!(self.status, ConfirmStatus::Working);
        let issue = match &self.status {
            ConfirmStatus::Expired => {
                Some("Invitation expired — generate a new invitation to pair.".to_owned())
            }
            ConfirmStatus::Resolved(msg) => Some((*msg).to_owned()),
            ConfirmStatus::Error(err) => Some(err.clone()),
            ConfirmStatus::Pending | ConfirmStatus::Working => None,
        };

        let footer: AnyElement = if active || working {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(space::MD)
                .child(
                    ui::disabled(
                        ui::quiet_button("remote.confirm.deny", "Deny", cx)
                            .role(Role::Button)
                            .aria_label("Deny")
                            .when(working, |b| b.opacity(0.5))
                            .on_hint_click(cx.listener(|this, _, window, cx| {
                                this.decide(false, window, cx);
                            })),
                        working,
                    )
                    .test_support(),
                )
                .child(
                    ui::disabled(
                        ui::primary_button("remote.confirm.approve", "Approve device", cx)
                            .role(Role::Button)
                            .aria_label("Approve device")
                            .when(working, |b| b.opacity(0.5))
                            .on_hint_click(cx.listener(|this, _, window, cx| {
                                this.decide(true, window, cx);
                            })),
                        working,
                    )
                    .test_support(),
                )
                .into_any_element()
        } else {
            let target = self.target.clone();
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(space::MD)
                .child(
                    ui::quiet_button("remote.confirm.newInvite", "New invitation", cx)
                        .test_support()
                        .role(Role::Button)
                        .aria_label("New invitation")
                        .on_hint_click(move |_, window, cx| {
                            open_invite_for(target.clone(), window, cx);
                        }),
                )
                .child(
                    ui::button("remote.confirm.close", "Close", cx)
                        .test_support()
                        .role(Role::Button)
                        .aria_label("Close")
                        .on_hint_click(|_, window, cx| shell::close_overlay(window, cx)),
                )
                .into_any_element()
        };

        let body = div()
            .p(space::XL)
            .flex()
            .flex_col()
            .gap(space::LG)
            .child(
                ui::card(div(), cx)
                    .p(space::LG)
                    .flex()
                    .flex_col()
                    .gap(space::MD)
                    .child(
                        div()
                            .id("remote.confirm.name")
                            .test_support()
                            .aria_label(self.knock.name.clone())
                            .text_size(text::title())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(self.knock.name.clone()),
                    )
                    .child(section_label("Device key fingerprint", cx))
                    .child(fingerprint_pills(
                        "remote.confirm.fingerprint",
                        &fp,
                        &fp_label,
                        cx,
                    ))
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(format!(
                                "iroh endpoint ed25519 · {}",
                                short_id(&self.knock.endpoint)
                            )),
                    ),
            )
            .child(
                ui::card(div(), cx)
                    .id("remote.confirm.access")
                    .test_support()
                    .aria_label(access_copy.clone())
                    .p(space::LG)
                    .text_size(text::small())
                    .text_color(t.fg)
                    .child(access_copy),
            )
            .when_some(issue, |d, err| {
                d.child(error_line("remote.confirm.error", err, cx))
            });

        ui::pinned(
            body,
            div()
                .px(space::XL)
                .py(space::LG)
                .child(footer)
                .into_any_element(),
            cx,
        )
        .id("remote.confirm.sheet")
        .test_support()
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
    let addr = invitation
        .endpoint_addr()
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

fn relay_urls(relays: &Relays) -> Vec<String> {
    relays
        .urls()
        .unwrap_or_default()
        .into_iter()
        .map(|url| url.to_string())
        .collect()
}

pub(super) fn invite_routes(
    link: &Link,
    config: &Relays,
    revision: u64,
    expires_at: SystemTime,
) -> InviteRoutes {
    let mut relays = Vec::new();
    let mut addrs = Vec::new();
    for addr in link.addr().addrs {
        match addr {
            TransportAddr::Relay(url) => relays.push(url.to_string()),
            TransportAddr::Ip(ip) => addrs.push(ip.to_string()),
            _ => {}
        }
    }
    for url in relay_urls(config) {
        if !relays.contains(&url) {
            relays.push(url);
        }
    }
    let grants = config
        .owned
        .iter()
        .filter_map(|relay| {
            let signed = link.grant(relay, revision, expires_at).ok()?;
            Some(AdmissionGrant {
                url: relay.url.to_string(),
                id: relay.id.to_string(),
                grant: serde_json::to_value(signed).ok()?,
            })
        })
        .collect();
    InviteRoutes {
        relays,
        addrs,
        grants,
    }
}

pub(crate) async fn local_invitation(
    name: String,
    host_id: Option<String>,
    workspace: String,
    cx: &AsyncApp,
) -> Result<(Invite, Invitation)> {
    let reply = cx.update(|cx| devices::local(cx, Command::Invite)).await?;
    let Reply::Invite(invite) = reply else {
        return Err(Error::Other(
            "Host returned an unexpected invite reply.".into(),
        ));
    };
    let (relays_cfg, revision, data_dir) = cx.update(|cx| {
        let relays = Settings::global(cx)
            .read(cx)
            .block::<Relays>(RELAY_BLOCK)
            .unwrap_or_default();
        let rev = devices::snapshot(cx).map_or(0, |d| d.revision);
        (relays, rev, core(cx).data_dir.clone())
    });
    let (resolved_id, routes) = if let Ok(link) = cx.update(|cx| host(cx)).await {
        (
            link.id().to_string(),
            invite_routes(&link, &relays_cfg, revision, invite.expires_at),
        )
    } else {
        let id = match host_id {
            Some(id) => id,
            None => {
                cx.update(|cx| {
                    blocking::run(cx, move || {
                        host_key(&data_dir).map(|k| k.public().to_string())
                    })
                })
                .await?
            }
        };
        (
            id,
            InviteRoutes {
                relays: relay_urls(&relays_cfg),
                addrs: vec![],
                grants: vec![],
            },
        )
    };
    let invitation = Invitation {
        name,
        host: resolved_id,
        code: invite.code.clone(),
        workspace,
        relays: routes.relays,
        addrs: routes.addrs,
        grants: routes.grants,
        expires_at: unix_secs(invite.expires_at),
    };
    Ok((invite, invitation))
}

pub(crate) async fn build_invitation(
    target: &InviteTarget,
    cx: &AsyncApp,
) -> Result<(Invite, String, Option<QrMatrix>, String)> {
    let (invite, invitation) = match target {
        InviteTarget::Local {
            name,
            host_id,
            workspace,
        } => local_invitation(name.clone(), host_id.clone(), workspace.clone(), cx).await?,
        InviteTarget::Remote {
            name,
            host_id,
            workspace,
            remote,
        } => {
            let outcome = cx
                .update(|cx| remote.read(cx).manage(Command::Invite, cx))
                .await;
            let mut invite = match outcome {
                WriteOutcome::Confirmed(Reply::Invite(invite)) => invite,
                WriteOutcome::Confirmed(_) => {
                    return Err(Error::Other(
                        "Host returned an unexpected invite reply.".into(),
                    ));
                }
                WriteOutcome::Refused(err) => return Err(err),
                WriteOutcome::Unknown => {
                    return Err(Error::Other(
                        "Host reply was lost before confirmation.".into(),
                    ));
                }
            };
            let routes = invite.routes.take().unwrap_or_else(|| InviteRoutes {
                relays: cx.update(|cx| {
                    let scope = remote.read(cx).scope().id();
                    Settings::in_scope(cx, scope)
                        .and_then(|s| s.block::<Relays>(RELAY_BLOCK))
                        .map_or_else(Vec::new, |r| relay_urls(&r))
                }),
                addrs: vec![],
                grants: vec![],
            });
            let inv = Invitation {
                name: name.clone(),
                host: host_id.clone(),
                code: invite.code.clone(),
                workspace: workspace.clone(),
                relays: routes.relays,
                addrs: routes.addrs,
                grants: routes.grants,
                expires_at: unix_secs(invite.expires_at),
            };
            (invite, inv)
        }
    };
    let encoded = invitation.encode()?;
    let qr = qr::encode(encoded.as_bytes()).ok();
    Ok((invite, encoded, qr, invitation.host))
}

pub(crate) fn sheet_header(
    signal: Option<Signal>,
    title: String,
    sub: String,
    sub_id: Option<&'static str>,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let sub_el: AnyElement = match sub_id {
        Some(id) => div()
            .id(id)
            .test_support()
            .aria_label(sub.clone())
            .truncate()
            .text_size(text::label())
            .text_color(t.muted)
            .child(sub)
            .into_any_element(),
        None => div()
            .truncate()
            .text_size(text::label())
            .text_color(t.muted)
            .child(sub)
            .into_any_element(),
    };
    div()
        .flex()
        .flex_col()
        .gap(space::XXS)
        .min_w_0()
        .child(
            div()
                .flex()
                .items_center()
                .gap(space::SM)
                .children(signal.map(|s| ui::signal_dot(s, cx)))
                .child(
                    div()
                        .truncate()
                        .text_size(text::title())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.fg)
                        .child(title.clone().test_text(title)),
                ),
        )
        .child(sub_el)
        .into_any_element()
}

pub(crate) fn section_label(label: impl Into<SharedString>, cx: &App) -> gpui_kit::Div {
    div()
        .text_size(text::label())
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme(cx).muted)
        .child(label.into())
}

pub(crate) fn error_line(id: &'static str, msg: String, cx: &App) -> AnyElement {
    div()
        .id(id)
        .test_support()
        .aria_label(msg.clone())
        .text_size(text::small())
        .text_color(theme(cx).error)
        .child(msg)
        .into_any_element()
}

pub(crate) fn fingerprint_pills(
    id: &'static str,
    words: &[String; 4],
    label: &str,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    div()
        .id(id)
        .test_support()
        .aria_label(label.to_owned())
        .flex()
        .flex_wrap()
        .gap(space::SM)
        .children(words.iter().cloned().map(|word| {
            ui::card_inset(div(), cx)
                .px(space::MD)
                .py(space::XS)
                .font_family(mono(cx))
                .text_size(text::small())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.fg)
                .child(word)
        }))
        .into_any_element()
}

fn fingerprint_compare_card(
    id: &'static str,
    heading: impl Into<SharedString>,
    words: String,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    ui::card_inset(div(), cx)
        .id(id)
        .test_support()
        .aria_label(words.clone())
        .flex_1()
        .min_w_0()
        .p(space::MD)
        .flex()
        .flex_col()
        .gap(space::XS)
        .child(section_label(heading, cx))
        .child(
            div()
                .font_family(mono(cx))
                .text_size(text::small())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.fg)
                .child(words),
        )
        .into_any_element()
}

fn host_fingerprint_card(fp: String, cx: &App) -> AnyElement {
    let t = theme(cx);
    ui::card(div(), cx)
        .p(space::LG)
        .flex()
        .flex_col()
        .gap(space::XS)
        .child(
            div()
                .text_size(text::small())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.fg)
                .child("Host fingerprint (for visual check)"),
        )
        .child(
            div()
                .id("remote.invite.fingerprint")
                .test_support()
                .aria_label(fp.clone())
                .font_family(mono(cx))
                .text_size(text::small())
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.fg)
                .child(fp),
        )
        .child(
            div()
                .text_size(text::label())
                .text_color(t.muted)
                .child("When the new device knocks, a confirmation sheet appears here with its name and four-word key."),
        )
        .into_any_element()
}

fn synced_summary(scope: &ScopeId, cx: &App) -> String {
    let ws = Workspace::get(cx);
    let (repos, _) = crate::util::repo_counts(ws.repos_in(scope));
    let sessions = ws.sessions_in(scope).len();
    let asks = Waiting::get(cx)
        .entries()
        .filter(|e| e.scope.as_ref() == Some(scope))
        .count();
    let mut parts = Vec::new();
    if repos > 0 {
        parts.push(count_word(repos, "repository", "repositories"));
    }
    if sessions > 0 {
        parts.push(count_word(sessions, "session", "sessions"));
    }
    if asks > 0 {
        parts.push(count_word(asks, "waiting ask", "waiting asks"));
    }
    if parts.is_empty() {
        "Synced host workspace.".into()
    } else {
        format!("Synced {}.", parts.join(", "))
    }
}

fn path_summary(host_id: &str, cx: &App) -> (String, String) {
    match live_path(host_id, cx) {
        Some(PathInfo {
            kind: PathKind::Relayed,
            latency_ms: Some(ms),
        }) => ("Path: Via relay".into(), format!("{ms} ms · encrypted E2E")),
        Some(PathInfo {
            kind: PathKind::Relayed,
            latency_ms: None,
        }) => ("Path: Via relay".into(), "encrypted E2E".into()),
        Some(PathInfo {
            latency_ms: Some(ms),
            ..
        }) => (
            "Path: Direct UDP".into(),
            format!("{ms} ms · encrypted E2E"),
        ),
        Some(_) => ("Path: Direct UDP".into(), "encrypted E2E".into()),
        None => ("Path: Live link".into(), "encrypted E2E".into()),
    }
}

fn count_word(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

pub(crate) fn deadline_from(expires_at: SystemTime, cx: &App) -> Instant {
    let remaining = expires_at
        .duration_since(SystemTime::now())
        .unwrap_or_default()
        .min(INVITE_LIFETIME);
    cx.background_executor().now() + remaining
}

fn unix_secs(time: SystemTime) -> Option<u64> {
    time.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
}

pub(crate) fn format_countdown(remaining: Duration) -> String {
    let secs = remaining.as_secs();
    format!("expires in {:02}:{:02}", secs / 60, secs % 60)
}

pub(crate) fn short_id(id: &str) -> String {
    let chars: Vec<char> = id.chars().collect();
    if chars.len() <= 14 {
        return id.to_owned();
    }
    let head: String = chars[..8].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}…{tail}")
}

pub(crate) fn truncate_middle(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        return s.to_owned();
    }
    let keep = max.saturating_sub(1) / 2;
    let head: String = chars[..keep].iter().collect();
    let tail: String = chars[chars.len() - keep..].iter().collect();
    format!("{head}…{tail}")
}

pub(crate) fn this_device_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "This Mac"
    } else {
        "This device"
    }
}

fn device_name_prompt() -> &'static str {
    if cfg!(target_os = "macos") {
        "Name for this Mac"
    } else {
        "Name for this device"
    }
}

pub(crate) fn default_device_name() -> String {
    detached_core::os::host_name().unwrap_or_else(|| {
        if cfg!(target_os = "macos") {
            "My Mac"
        } else {
            "This computer"
        }
        .into()
    })
}

pub(crate) fn default_host_name() -> String {
    detached_core::os::host_name().unwrap_or_else(|| "This computer".into())
}

pub use qr::QrMatrix;

pub fn qr_matrix(data: &[u8]) -> Result<QrMatrix> {
    qr::encode(data)
}

pub(crate) fn invite_qr_card(id: &'static str, qr: Option<&QrMatrix>, cx: &App) -> AnyElement {
    let card = ui::card(div(), cx)
        .w(px(152.))
        .flex_none()
        .p(space::LG)
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(space::SM)
        .text_size(text::label())
        .text_color(theme(cx).muted);
    match qr {
        Some(matrix) => card
            .child(qr::render(id, matrix.clone(), px(116.), cx))
            .child("Scan on phone")
            .into_any_element(),
        None => {
            let hint = "This invitation is too long for a QR code. Use Copy code to share it.";
            card.id(SharedString::from(format!("{id}Unavailable")))
                .test_support()
                .role(Role::Label)
                .aria_label(hint)
                .child(hint)
                .into_any_element()
        }
    }
}

/// ISO/IEC 18004 QR Code Model 2 (Byte mode, ECC Level L, Versions 1..=25) and quad renderer.
mod qr {
    use super::*;

    const QUIET: usize = 2;

    type Spec = (usize, usize, usize, usize);

    // (ec_per_block, g1_blocks, g1_data_cw, g2_blocks); g2_data_cw = g1_data_cw + 1.
    pub(super) const SPECS: [Spec; 25] = [
        (7, 1, 19, 0),
        (10, 1, 34, 0),
        (15, 1, 55, 0),
        (20, 1, 80, 0),
        (26, 1, 108, 0),
        (18, 2, 68, 0),
        (20, 2, 78, 0),
        (24, 2, 97, 0),
        (30, 2, 116, 0),
        (18, 2, 68, 2),
        (20, 4, 81, 0),
        (24, 2, 92, 2),
        (26, 4, 107, 0),
        (30, 3, 115, 1),
        (22, 5, 87, 1),
        (24, 5, 98, 1),
        (28, 1, 107, 5),
        (30, 5, 120, 1),
        (28, 3, 113, 4),
        (28, 3, 107, 5),
        (28, 4, 116, 4),
        (28, 2, 111, 7),
        (30, 4, 121, 5),
        (30, 6, 117, 4),
        (26, 8, 106, 4),
    ];

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct QrMatrix {
        pub size: usize,
        pub modules: Vec<bool>,
    }

    impl QrMatrix {
        pub fn get(&self, row: usize, col: usize) -> bool {
            self.modules[row * self.size + col]
        }
    }

    pub fn render(
        id: &'static str,
        matrix: QrMatrix,
        px_size: gpui_kit::Pixels,
        cx: &App,
    ) -> AnyElement {
        let t = theme(cx);
        let desc = format!("{}x{}", matrix.size, matrix.size);
        div()
            .id(id)
            .test_support()
            .aria_label("Invitation QR code")
            .aria_description(desc)
            .size(px_size)
            .rounded(radius::ITEM)
            .bg(t.card_inset)
            .overflow_hidden()
            .child(
                canvas(
                    |_, _, _| {},
                    move |b, _, window, cx| {
                        let fg = theme(cx).fg;
                        let total = (matrix.size + QUIET * 2) as f32;
                        let side = b.size.width.min(b.size.height);
                        let cell = side / total;
                        let ox = b.origin.x + (b.size.width - side) / 2.;
                        let oy = b.origin.y + (b.size.height - side) / 2.;
                        for r in 0..matrix.size {
                            let mut c = 0;
                            while c < matrix.size {
                                if !matrix.get(r, c) {
                                    c += 1;
                                    continue;
                                }
                                let start = c;
                                while c < matrix.size && matrix.get(r, c) {
                                    c += 1;
                                }
                                let x = ox + cell * (start + QUIET) as f32;
                                let y = oy + cell * (r + QUIET) as f32;
                                let w = cell * (c - start) as f32;
                                window
                                    .paint_quad(fill(Bounds::new(point(x, y), size(w, cell)), fg));
                            }
                        }
                    },
                )
                .size_full(),
            )
            .into_any_element()
    }

    pub fn encode(data: &[u8]) -> Result<QrMatrix> {
        let (version, spec) = pick_version(data.len())
            .ok_or_else(|| Error::Other("Invitation payload is too large for a QR code.".into()))?;
        let (ec_len, g1_blocks, g1_data, g2_blocks) = spec;
        let total_data = g1_blocks * g1_data + g2_blocks * (g1_data + 1);
        let codewords = encode_bytes(data, version, total_data);
        let stream = interleave(&codewords, ec_len, g1_blocks, g1_data, g2_blocks);

        let dim = version * 4 + 17;
        let mut base = vec![false; dim * dim];
        let mut func = vec![false; dim * dim];
        draw_function_patterns(version, dim, &mut base, &mut func);
        place_bits(&stream, dim, &mut base, &func);

        let mut best_modules = base.clone();
        let mut best_penalty = usize::MAX;
        for mask in 0..8u8 {
            let mut candidate = base.clone();
            apply_mask(mask, dim, &mut candidate, &func);
            draw_format(mask, dim, &mut candidate, &mut func);
            let score = penalty(dim, &candidate);
            if score < best_penalty {
                best_penalty = score;
                best_modules = candidate;
            }
        }
        Ok(QrMatrix {
            size: dim,
            modules: best_modules,
        })
    }

    fn pick_version(len: usize) -> Option<(usize, Spec)> {
        SPECS.iter().enumerate().find_map(|(i, &spec)| {
            let version = i + 1;
            let total_data = spec.1 * spec.2 + spec.3 * (spec.2 + 1);
            let count_bits = if version <= 9 { 8 } else { 16 };
            (4 + count_bits + len * 8 <= total_data * 8).then_some((version, spec))
        })
    }

    fn encode_bytes(data: &[u8], version: usize, total_data: usize) -> Vec<u8> {
        let count_bits = if version <= 9 { 8 } else { 16 };
        let cap = total_data * 8;
        let mut bits = Vec::with_capacity(cap);
        push_bits(&mut bits, 0b0100, 4);
        push_bits(&mut bits, data.len(), count_bits);
        for &b in data {
            push_bits(&mut bits, b as usize, 8);
        }
        bits.resize((bits.len() + 4).min(cap).next_multiple_of(8), false);
        let mut out = Vec::with_capacity(total_data);
        for chunk in bits.as_chunks::<8>().0 {
            out.push(
                chunk
                    .iter()
                    .fold(0u8, |acc, &bit| (acc << 1) | u8::from(bit)),
            );
        }
        let mut pad = 0usize;
        while out.len() < total_data {
            out.push(if pad.is_multiple_of(2) { 0xec } else { 0x11 });
            pad += 1;
        }
        out
    }

    fn push_bits(bits: &mut Vec<bool>, val: usize, len: usize) {
        for i in (0..len).rev() {
            bits.push(((val >> i) & 1) != 0);
        }
    }

    fn interleave(
        codewords: &[u8],
        ec_len: usize,
        g1_blocks: usize,
        g1_data: usize,
        g2_blocks: usize,
    ) -> Vec<u8> {
        let mut blocks = Vec::with_capacity(g1_blocks + g2_blocks);
        let mut at = 0;
        for _ in 0..g1_blocks {
            blocks.push(&codewords[at..at + g1_data]);
            at += g1_data;
        }
        for _ in 0..g2_blocks {
            blocks.push(&codewords[at..at + g1_data + 1]);
            at += g1_data + 1;
        }
        let poly = rs_generator(ec_len);
        let ecs: Vec<Vec<u8>> = blocks.iter().map(|b| rs_remainder(b, &poly)).collect();
        let mut stream = Vec::with_capacity(codewords.len() + blocks.len() * ec_len);
        for i in 0..=g1_data {
            for block in &blocks {
                if let Some(&b) = block.get(i) {
                    stream.push(b);
                }
            }
        }
        for i in 0..ec_len {
            for ec in &ecs {
                stream.push(ec[i]);
            }
        }
        stream
    }

    pub(super) fn gf_mul(mut a: u8, mut b: u8) -> u8 {
        let mut out = 0u8;
        for _ in 0..8 {
            if (b & 1) != 0 {
                out ^= a;
            }
            let hi = (a & 0x80) != 0;
            a <<= 1;
            if hi {
                a ^= 0x1d;
            }
            b >>= 1;
        }
        out
    }

    pub(super) fn rs_generator(degree: usize) -> Vec<u8> {
        let mut poly = vec![0u8; degree];
        poly[degree - 1] = 1;
        let mut root = 1u8;
        for _ in 0..degree {
            for j in 0..degree {
                poly[j] = gf_mul(poly[j], root);
                if j + 1 < degree {
                    poly[j] ^= poly[j + 1];
                }
            }
            root = gf_mul(root, 2);
        }
        poly
    }

    pub(super) fn rs_remainder(data: &[u8], poly: &[u8]) -> Vec<u8> {
        let mut rem = vec![0u8; poly.len()];
        for &byte in data {
            let factor = byte ^ rem[0];
            rem.rotate_left(1);
            rem[poly.len() - 1] = 0;
            for (r, &g) in rem.iter_mut().zip(poly) {
                *r ^= gf_mul(g, factor);
            }
        }
        rem
    }

    pub(super) fn alignment_centers(version: usize) -> Vec<usize> {
        if version == 1 {
            return Vec::new();
        }
        let n = version / 7 + 2;
        let last = version * 4 + 10;
        let step = ((version * 4 + 4).div_ceil(n - 1) + 1) & !1;
        let mut centers = vec![6];
        for i in (0..n - 1).rev() {
            centers.push(last - i * step);
        }
        centers
    }

    fn set_fn(dim: usize, r: usize, c: usize, dark: bool, m: &mut [bool], f: &mut [bool]) {
        let idx = r * dim + c;
        m[idx] = dark;
        f[idx] = true;
    }

    pub(super) fn draw_function_patterns(
        version: usize,
        dim: usize,
        m: &mut [bool],
        f: &mut [bool],
    ) {
        for i in 0..dim {
            set_fn(dim, 6, i, i.is_multiple_of(2), m, f);
            set_fn(dim, i, 6, i.is_multiple_of(2), m, f);
        }
        for (fr, fc) in [
            (0isize, 0isize),
            (0, dim as isize - 7),
            (dim as isize - 7, 0),
        ] {
            for dy in -1..=7isize {
                for dx in -1..=7isize {
                    let (r, c) = (fr + dy, fc + dx);
                    if r >= 0 && c >= 0 && (r as usize) < dim && (c as usize) < dim {
                        let dist = (dy - 3).abs().max((dx - 3).abs());
                        set_fn(dim, r as usize, c as usize, dist != 2 && dist != 4, m, f);
                    }
                }
            }
        }
        let centers = alignment_centers(version);
        if let (Some(&first), Some(&last)) = (centers.first(), centers.last()) {
            for &ar in &centers {
                for &ac in &centers {
                    if (ar == first && ac == first)
                        || (ar == first && ac == last)
                        || (ar == last && ac == first)
                    {
                        continue;
                    }
                    for dy in -2..=2isize {
                        for dx in -2..=2isize {
                            let dist = dy.abs().max(dx.abs());
                            set_fn(
                                dim,
                                (ar as isize + dy) as usize,
                                (ac as isize + dx) as usize,
                                dist != 1,
                                m,
                                f,
                            );
                        }
                    }
                }
            }
        }
        draw_format(0, dim, m, f);
        if version >= 7 {
            let bits = version_bits(version);
            for k in 0..18 {
                let dark = ((bits >> k) & 1) != 0;
                let a = k / 3;
                let b = dim - 11 + (k % 3);
                set_fn(dim, b, a, dark, m, f);
                set_fn(dim, a, b, dark, m, f);
            }
        }
    }

    pub(super) fn format_bits(mask: u8) -> u16 {
        // ECC Level L format indicator is 0b01.
        let data = (0b01u16 << 3) | u16::from(mask & 7);
        let mut rem = data << 10;
        for i in (0..5).rev() {
            if (rem >> (i + 10)) & 1 != 0 {
                rem ^= 0x537 << i;
            }
        }
        ((data << 10) | rem) ^ 0x5412
    }

    pub(super) fn version_bits(version: usize) -> u32 {
        let data = version as u32;
        let mut rem = data << 12;
        for i in (0..6).rev() {
            if (rem >> (i + 12)) & 1 != 0 {
                rem ^= 0x1f25 << i;
            }
        }
        (data << 12) | rem
    }

    fn draw_format(mask: u8, dim: usize, m: &mut [bool], f: &mut [bool]) {
        let bits = format_bits(mask);
        let bit = |i: usize| ((bits >> i) & 1) != 0;
        for i in 0..=5 {
            set_fn(dim, 8, i, bit(14 - i), m, f);
        }
        set_fn(dim, 8, 7, bit(8), m, f);
        set_fn(dim, 8, 8, bit(7), m, f);
        set_fn(dim, 7, 8, bit(6), m, f);
        for i in 0..6 {
            set_fn(dim, 5 - i, 8, bit(5 - i), m, f);
        }
        for i in 0..7 {
            set_fn(dim, dim - 1 - i, 8, bit(14 - i), m, f);
        }
        for i in 0..8 {
            set_fn(dim, 8, dim - 8 + i, bit(7 - i), m, f);
        }
        set_fn(dim, dim - 8, 8, true, m, f);
    }

    fn place_bits(stream: &[u8], dim: usize, m: &mut [bool], f: &[bool]) {
        let total_bits = stream.len() * 8;
        let mut bit_idx = 0usize;
        let mut right = dim as isize - 1;
        let mut upward = true;
        while right >= 1 {
            if right == 6 {
                right -= 1;
            }
            for step in 0..dim {
                let r = if upward { dim - 1 - step } else { step };
                for dx in 0..2 {
                    let c = (right - dx) as usize;
                    let idx = r * dim + c;
                    if !f[idx] {
                        let dark = if bit_idx < total_bits {
                            ((stream[bit_idx / 8] >> (7 - (bit_idx % 8))) & 1) != 0
                        } else {
                            false
                        };
                        m[idx] = dark;
                        bit_idx += 1;
                    }
                }
            }
            right -= 2;
            upward = !upward;
        }
    }

    fn mask_bit(mask: u8, r: usize, c: usize) -> bool {
        match mask {
            0 => (r + c).is_multiple_of(2),
            1 => r.is_multiple_of(2),
            2 => c.is_multiple_of(3),
            3 => (r + c).is_multiple_of(3),
            4 => (r / 2 + c / 3).is_multiple_of(2),
            5 => (r * c).is_multiple_of(2) && (r * c).is_multiple_of(3),
            6 => ((r * c) % 2 + (r * c) % 3).is_multiple_of(2),
            _ => ((r + c) % 2 + (r * c) % 3).is_multiple_of(2),
        }
    }

    fn apply_mask(mask: u8, dim: usize, m: &mut [bool], f: &[bool]) {
        for r in 0..dim {
            for c in 0..dim {
                let idx = r * dim + c;
                if !f[idx] && mask_bit(mask, r, c) {
                    m[idx] = !m[idx];
                }
            }
        }
    }

    fn penalty(dim: usize, m: &[bool]) -> usize {
        let mut score = 0;
        let at = |r: usize, c: usize| m[r * dim + c];

        for r in 0..dim {
            let mut run = 1usize;
            for c in 1..dim {
                if at(r, c) == at(r, c - 1) {
                    run += 1;
                } else {
                    if run >= 5 {
                        score += run - 2;
                    }
                    run = 1;
                }
            }
            if run >= 5 {
                score += run - 2;
            }
        }
        for c in 0..dim {
            let mut run = 1usize;
            for r in 1..dim {
                if at(r, c) == at(r - 1, c) {
                    run += 1;
                } else {
                    if run >= 5 {
                        score += run - 2;
                    }
                    run = 1;
                }
            }
            if run >= 5 {
                score += run - 2;
            }
        }

        for r in 0..dim - 1 {
            for c in 0..dim - 1 {
                let v = at(r, c);
                if at(r, c + 1) == v && at(r + 1, c) == v && at(r + 1, c + 1) == v {
                    score += 3;
                }
            }
        }

        const PAT_A: [bool; 11] = [
            true, false, true, true, true, false, true, false, false, false, false,
        ];
        const PAT_B: [bool; 11] = [
            false, false, false, false, true, false, true, true, true, false, true,
        ];
        for r in 0..dim {
            for c in 0..=dim.saturating_sub(11) {
                if (0..11).all(|k| at(r, c + k) == PAT_A[k])
                    || (0..11).all(|k| at(r, c + k) == PAT_B[k])
                {
                    score += 40;
                }
            }
        }
        for c in 0..dim {
            for r in 0..=dim.saturating_sub(11) {
                if (0..11).all(|k| at(r + k, c) == PAT_A[k])
                    || (0..11).all(|k| at(r + k, c) == PAT_B[k])
                {
                    score += 40;
                }
            }
        }

        let total = dim * dim;
        let dark = m.iter().filter(|&&v| v).count();
        score += ((dark * 20).abs_diff(total * 10) / total) * 10;
        score
    }
}

fn b64url_encode(input: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = *chunk.get(1).unwrap_or(&0) as usize;
        let b2 = *chunk.get(2).unwrap_or(&0) as usize;
        out.push(ALPHABET[b0 >> 2] as char);
        out.push(ALPHABET[((b0 & 0x03) << 4) | (b1 >> 4)] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[((b1 & 0x0f) << 2) | (b2 >> 6)] as char);
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[b2 & 0x3f] as char);
        }
    }
    out
}

fn b64url_decode(input: &str) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    if bytes.len() % 4 == 1 {
        return None;
    }
    let val = |b: u8| match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    };
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3 + 2);
    let chunks = bytes.chunks_exact(4);
    let rem = chunks.remainder();
    for chunk in chunks {
        let (a, b, c, d) = (
            val(chunk[0])?,
            val(chunk[1])?,
            val(chunk[2])?,
            val(chunk[3])?,
        );
        out.push((a << 2) | (b >> 4));
        out.push((b << 4) | (c >> 2));
        out.push((c << 6) | d);
    }
    match rem {
        [] => {}
        [c0, c1] => {
            let (a, b) = (val(*c0)?, val(*c1)?);
            if (b & 0x0f) != 0 {
                return None;
            }
            out.push((a << 2) | (b >> 4));
        }
        [c0, c1, c2] => {
            let (a, b, c) = (val(*c0)?, val(*c1)?, val(*c2)?);
            if (c & 0x03) != 0 {
                return None;
            }
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
        }
        _ => unreachable!(),
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invitation_round_trips_and_rejects_bad_inputs() {
        let key = detached_remote::SecretKey::generate().public();
        let inv = Invitation {
            name: "Home · linux".into(),
            host: key.to_string(),
            code: "abcd1234".repeat(8),
            workspace: "ws-1".into(),
            relays: vec!["https://relay.example.dev/".into()],
            addrs: vec!["127.0.0.1:4433".into()],
            grants: vec![],
            expires_at: Some(1_800_000_000),
        };
        let encoded = inv.encode().unwrap();
        assert!(encoded.starts_with(INVITE_PREFIX));
        let wrapped = format!("  {}\n  {} ", &encoded[..20], &encoded[20..]);
        let decoded = Invitation::decode(&wrapped).unwrap();
        assert_eq!(decoded, inv);
        assert_eq!(decoded.fingerprint(), fingerprint_for(&key.to_string()));
        assert_eq!(decoded.route_label(), "relay.example.dev");
        assert!(decoded.endpoint_addr().is_some());

        assert!(Invitation::decode("").is_err());
        assert!(Invitation::decode("not-an-invite").is_err());
        assert!(Invitation::decode("dtch-inv-1:%%%").is_err());
        let missing_code = format!(
            "{INVITE_PREFIX}{}",
            b64url_encode(br#"{"n":"Home","h":"abc","c":""}"#)
        );
        assert!(Invitation::decode(&missing_code).is_err());
    }

    #[test]
    fn b64url_round_trips_and_rejects_bad_inputs() {
        for raw in [
            &b""[..],
            b"f",
            b"fo",
            b"foo",
            b"foob",
            b"fooba",
            b"foobar",
            &[0xfb, 0xff, 0xfe, 0x00, 0x80],
        ] {
            let enc = b64url_encode(raw);
            assert!(!enc.contains(['+', '/', '=']), "{enc}");
            assert_eq!(b64url_decode(&enc).as_deref(), Some(raw));
        }
        assert_eq!(b64url_encode(&[0xfb, 0xff, 0xfe]), "-__-");
        for bad in ["A", "AB", "AAB", "Zm9v=", "+/8", "A$"] {
            assert_eq!(b64url_decode(bad), None, "{bad}");
        }
    }

    #[test]
    fn qr_matches_iso_18004_geometry_bch_and_reed_solomon() {
        assert_eq!(qr::format_bits(0), 0x77c4);
        assert_eq!(qr::version_bits(7), 0x07c94);

        for (idx, &(ec, g1, g1_data, g2)) in qr::SPECS.iter().enumerate() {
            let version = idx + 1;
            let dim = version * 4 + 17;
            let mut m = vec![false; dim * dim];
            let mut f = vec![false; dim * dim];
            qr::draw_function_patterns(version, dim, &mut m, &mut f);
            let free_cw = f.iter().filter(|&&used| !used).count() / 8;
            let expected_cw = g1 * (g1_data + ec) + g2 * (g1_data + 1 + ec);
            assert_eq!(free_cw, expected_cw, "v{version}");
        }

        let small = qr_matrix(b"a").unwrap();
        assert_eq!(small.size, 21);

        let data = b"dtch-inv-1:test-payload";
        let ec_len = 15;
        let poly = qr::rs_generator(ec_len);
        let rem = qr::rs_remainder(data, &poly);
        let mut root = 1u8;
        for _ in 0..ec_len {
            let mut acc = 0u8;
            for &b in data.iter().chain(&rem) {
                acc = qr::gf_mul(acc, root) ^ b;
            }
            assert_eq!(acc, 0, "RS codeword polynomial must vanish at root {root}");
            root = qr::gf_mul(root, 2);
        }

        let sample = format!("{INVITE_PREFIX}{}", "A".repeat(290));
        let matrix = qr_matrix(sample.as_bytes()).unwrap();
        assert!(
            matrix.size >= 57 && matrix.size <= 73,
            "got {}",
            matrix.size
        );
        assert!(matrix.get(3, 3));
        assert!(matrix.get(matrix.size - 8, 8));
        let other = qr_matrix(format!("{INVITE_PREFIX}{}", "B".repeat(290)).as_bytes()).unwrap();
        assert_ne!(matrix.modules, other.modules);
    }
}
