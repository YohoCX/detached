//! Guided first-time remote setup sheet (Use Case 11).

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use detached_core::error::{Error, Result};
use detached_remote::{OwnedRelay, RelayUrl, Relays, parse_enrollment_code};
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, AppContext, ClipboardItem, Context, Entity, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, Window, div, prelude::FluentBuilder, px,
};
use kernel::activity::Activity;
use kernel::calls::{Scope, SettingsEdit};
use kernel::remote::devices::{self, Command, InviteStatus, Knock};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kernel::{blocking, core};

use super::pair::{
    InviteTarget, QrMatrix, build_invitation, deadline_from, default_host_name, error_line,
    fingerprint_pills, format_countdown, invite_qr_card, section_label, short_id, show_single,
    truncate_middle,
};
use super::{
    RELAY_BLOCK, RelayProbe, client_network, fingerprint_for, host_key_id, probe_relay,
    relay_display_name, set_start_at_login,
};
use crate::shell;
use ui::key_hints::HintClick;
use ui::overlay::{Kind, Layer};
use ui::theme::mono;
use ui::{self, Signal, radius, space, text, theme};

pub const SETUP_ID: &str = "remote.setup";
const SHEET_WIDTH: gpui_kit::Pixels = px(540.);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum InstallKind {
    Docker,
    Deb,
}

pub(crate) fn install_command(kind: InstallKind, domain: &str) -> String {
    let ver = env!("CARGO_PKG_VERSION");
    match kind {
        InstallKind::Docker => format!(
            "docker run -d --name detached-server --restart unless-stopped \
             --sysctl net.ipv4.ip_unprivileged_port_start=443 -p 443:443/tcp \
             -v detached-server:/var/lib/detached-server \"detached-server:{ver}\" --domain {domain}"
        ),
        InstallKind::Deb => format!(
            "sudo apt install ./Detached-server-{ver}-linux-amd64.deb && \
             sudo systemctl enable --now detached-server@{domain}.service"
        ),
    }
}

fn relay_domain(raw: &str) -> Option<String> {
    let domain = raw.trim().trim_end_matches('.');
    let valid = domain.len() <= 253
        && domain.contains('.')
        && domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == b'-')
        });
    valid.then(|| domain.to_ascii_lowercase())
}

pub(crate) fn parse_relay_code(raw: &str) -> Result<(String, RelayUrl, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Error::Other(
            "Paste the one-time code printed by detached-server.".into(),
        ));
    }
    let Some((domain, _)) = parse_enrollment_code(trimmed) else {
        return Err(Error::Other(
            "Code must look like dtch-srv-1:<domain>:<64 hex chars>.".into(),
        ));
    };
    let url: RelayUrl = format!("https://{domain}")
        .parse()
        .map_err(|_| Error::Other(format!("Invalid relay domain {domain:?}.")))?;
    Ok((domain.to_owned(), url, trimmed.to_owned()))
}

pub(crate) fn fastest_public_ms(
    relays: &Relays,
    latencies: &BTreeMap<String, Option<u32>>,
) -> Option<u32> {
    if !relays.public {
        return None;
    }
    let owned: Vec<_> = relays.owned.iter().map(|r| r.url.to_string()).collect();
    latencies
        .iter()
        .filter(|(url, _)| !owned.iter().any(|o| o == *url))
        .filter_map(|(_, ms)| *ms)
        .min()
}

pub fn open(window: &mut Window, cx: &mut App) {
    if shell::overlay_active(window, cx).as_deref() == Some(SETUP_ID) {
        shell::close_overlay(window, cx);
        return;
    }
    let view = cx.new(|cx| SetupSheet::new(window, cx));
    let header_view = view.clone();
    let body_view = view.clone();
    let layer = Layer::new(
        SETUP_ID,
        "Set up remote access",
        Kind::sheet(SHEET_WIDTH),
        move |_, _| body_view.clone().into_any_element(),
    )
    .fixed()
    .watch(&view)
    .header(move |_, cx| header_view.read(cx).render_header(cx));
    show_single(layer, window, cx);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SetupStep {
    Enable,
    Relays,
    OwnServer,
    Invite,
    Done,
}

enum ServerCheck {
    Idle,
    Checking(String),
    Checked {
        domain: String,
        url: RelayUrl,
        code: String,
        probe: RelayProbe,
    },
    Enrolling(String),
    Failed(String),
}

enum SetupInvite {
    Idle,
    Loading,
    Ready {
        code: String,
        encoded: String,
        qr: Option<QrMatrix>,
        host_id: String,
        deadline: Instant,
    },
    Knocking {
        knock: Knock,
        deadline: Instant,
        working: bool,
    },
    Expired,
    Error(String),
}

struct SetupSheet {
    step: SetupStep,
    host_name: String,
    host_id: Option<String>,
    start_at_login: bool,
    login_saved: Option<bool>,
    login_changed: bool,
    login_note: Option<String>,
    relays: Relays,
    latencies: BTreeMap<String, Option<u32>>,
    own_added: bool,
    install_kind: InstallKind,
    copied_install_kind: Option<InstallKind>,
    relay_domain: Entity<InputState>,
    server_input: Entity<InputState>,
    server_check: ServerCheck,
    invite: SetupInvite,
    invite_copied: bool,
    paired_device: Option<String>,
    busy: bool,
    error: Option<String>,
    _task: Option<Task<()>>,
    _tick_task: Option<Task<()>>,
    _copied_task: Option<Task<()>>,
    _watch: Subscription,
    _input_sub: Subscription,
    _domain_sub: Subscription,
}

impl SetupSheet {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let handle = window.window_handle();
        let enabled = devices::snapshot(cx).is_some_and(|state| state.enabled);
        let relays = Settings::global(cx)
            .read(cx)
            .block::<Relays>(RELAY_BLOCK)
            .unwrap_or_default();
        let relay_domain =
            cx.new(|cx| InputState::new(window, cx).placeholder("relay.example.com"));
        let domain_sub = cx.subscribe(
            &relay_domain,
            |this: &mut SetupSheet, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    this.copied_install_kind = None;
                    this.server_check = ServerCheck::Idle;
                    cx.notify();
                }
            },
        );
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if !cx.is_test() {
            #[cfg(target_os = "linux")]
            let login = blocking::run(cx, crate::owner::service::starts_at_login);
            #[cfg(target_os = "macos")]
            let login = blocking::run(cx, detached_core::launchd::starts_at_login);
            kernel::spawn_entity(cx, async move |this, cx| {
                if let Ok(saved) = login.await {
                    let _ = this.update(cx, |this: &mut SetupSheet, cx| {
                        if this.login_saved.is_none() && this.login_note.is_none() && !this.busy {
                            this.login_saved = Some(saved);
                            if !this.login_changed && (enabled || saved) {
                                this.start_at_login = saved;
                            }
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
        let server_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("dtch-srv-1:relay.example.dev:…"));
        let input_sub = cx.subscribe(&server_input, |this, _, e: &InputEvent, cx| match e {
            InputEvent::PressEnter { .. } => this.check_server(cx),
            InputEvent::Change if !matches!(this.server_check, ServerCheck::Idle) => {
                this.server_check = ServerCheck::Idle;
                cx.notify();
            }
            _ => {}
        });
        let weak = cx.weak_entity();
        let watch = devices::observe(cx, move |cx| {
            let weak = weak.clone();
            cx.defer(move |cx| {
                _ = handle.update(cx, |_, _, cx| {
                    _ = weak.update(cx, |this, cx| this.check_knock(cx));
                });
            });
        });

        let data_dir = core(cx).data_dir.clone();
        let load_key = blocking::run(cx, move || host_key_id(&data_dir));
        kernel::spawn_entity(cx, async move |this, cx| {
            if let Ok(id) = load_key.await {
                _ = this.update(cx, |this, cx| {
                    this.host_id = Some(id);
                    cx.notify();
                });
            }
        })
        .detach();

        let mut sheet = Self {
            step: if enabled {
                SetupStep::Relays
            } else {
                SetupStep::Enable
            },
            host_name: default_host_name(),
            host_id: None,
            start_at_login: cfg!(target_os = "linux"),
            login_saved: cx.is_test().then_some(false),
            login_changed: false,
            login_note: None,
            relays,
            latencies: BTreeMap::new(),
            own_added: false,
            install_kind: InstallKind::Docker,
            copied_install_kind: None,
            relay_domain,
            server_input,
            server_check: ServerCheck::Idle,
            invite: SetupInvite::Idle,
            invite_copied: false,
            paired_device: None,
            busy: false,
            error: None,
            _task: None,
            _tick_task: None,
            _copied_task: None,
            _watch: watch,
            _input_sub: input_sub,
            _domain_sub: domain_sub,
        };
        if enabled {
            sheet.measure_relays(cx);
        }
        sheet
    }

    fn local_scope(&self, cx: &App) -> Scope {
        Scope::local(Workspace::get(cx).local_id().workspace.clone())
    }

    fn finish_enable(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let enabled = devices::snapshot(cx).is_some_and(|state| state.enabled);
        if enabled && !self.login_changed {
            self.step = SetupStep::Relays;
            self.measure_relays(cx);
            cx.notify();
            return;
        }
        self.busy = true;
        self.error = None;
        self.login_note = None;
        let enable = (!enabled).then(|| devices::local(cx, Command::SetEnabled(true)));
        let start_login = self.start_at_login;
        let apply_login = cfg!(target_os = "linux")
            && (self.login_changed || start_login && self.login_saved != Some(true));
        self._task = Some(cx.spawn(async move |this, cx| {
            if let Some(enable) = enable
                && let Err(err) = enable.await
            {
                _ = this.update(cx, |this, cx| {
                    this.busy = false;
                    this.error = Some(err.to_string());
                    cx.notify();
                });
                return;
            }
            let login = if apply_login {
                Some(cx.update(|cx| set_start_at_login(start_login, cx)).await)
            } else {
                None
            };
            _ = this.update(cx, |this, cx| {
                this.busy = false;
                if let Some(login) = login {
                    match login {
                        Ok(()) => {
                            this.login_saved = Some(start_login);
                            this.login_changed = false;
                        }
                        Err(e) => this.login_note = Some(e.to_string()),
                    }
                }
                this.step = SetupStep::Relays;
                this.measure_relays(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn measure_relays(&mut self, cx: &mut Context<Self>) {
        let local = client_network(cx);
        if !local.relay_latencies.is_empty() {
            self.latencies = local.relay_latencies;
        }
        let scope = self.local_scope(cx);
        let info = scope.remote_info(cx);
        kernel::spawn_entity(cx, async move |this, cx| {
            if let Ok(info) = info.await {
                _ = this.update(cx, |this, cx| {
                    if let Some(id) = info.endpoint_id {
                        this.host_id = Some(id);
                    }
                    for (url, ms) in info.network.relay_latencies {
                        this.latencies.entry(url).or_insert(ms);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn test_relays(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let check = super::check_client_network(self.relays.clone(), cx);
        self.busy = true;
        self.error = None;
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = check.await;
            _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(report) => this.latencies = report.relay_latencies,
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn save_relays_and_invite(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Ok(value) = serde_json::to_value(&self.relays) else {
            self.error = Some("Could not serialize relay settings.".into());
            cx.notify();
            return;
        };
        self.busy = true;
        self.error = None;
        let scope = self.local_scope(cx);
        let save = scope.edit_settings(cx, SettingsEdit::RemoteRelays(value));
        self._task = Some(cx.spawn(async move |this, cx| match save.await {
            Ok(_) => {
                _ = this.update(cx, |this, cx| {
                    this.busy = false;
                    this.step = SetupStep::Invite;
                    this.issue_invite(cx);
                    cx.notify();
                });
            }
            Err(err) => {
                _ = this.update(cx, |this, cx| {
                    this.busy = false;
                    this.error = Some(err.to_string());
                    cx.notify();
                });
            }
        }));
        cx.notify();
    }

    fn check_server(&mut self, cx: &mut Context<Self>) {
        let raw = self.server_input.read(cx).value().to_string();
        let (domain, url, code) = match parse_relay_code(&raw) {
            Ok(parsed) => parsed,
            Err(err) => {
                self.server_check = ServerCheck::Failed(err.to_string());
                cx.notify();
                return;
            }
        };
        let selected = relay_domain(self.relay_domain.read(cx).value().as_ref());
        if !selected.is_some_and(|selected| selected.eq_ignore_ascii_case(&domain)) {
            self.server_check =
                ServerCheck::Failed("Enter the domain that issued this code.".into());
            cx.notify();
            return;
        }
        self.server_check = ServerCheck::Checking(domain.clone());
        let probe = probe_relay(url.clone(), cx);
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = probe.await;
            _ = this.update(cx, |this, cx| {
                this.server_check = match result {
                    Ok(probe) => ServerCheck::Checked {
                        domain,
                        url,
                        code,
                        probe,
                    },
                    Err(err) => ServerCheck::Failed(err.to_string()),
                };
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn pair_server(&mut self, cx: &mut Context<Self>) {
        let ServerCheck::Checked {
            domain,
            url,
            code,
            probe,
        } = &self.server_check
        else {
            return;
        };
        let domain = domain.clone();
        let url = url.clone();
        let code = code.clone();
        let probe = probe.clone();
        self.server_check = ServerCheck::Enrolling(domain.clone());
        let scope = self.local_scope(cx);
        let enroll = scope.enroll_relay(cx, url.to_string(), probe.id.to_string(), code);
        let mut next_relays = self.relays.clone();
        if !next_relays.owned.iter().any(|r| r.url == url) {
            next_relays.owned.push(OwnedRelay {
                url: url.clone(),
                id: probe.id,
            });
        }
        let Ok(value) = serde_json::to_value(&next_relays) else {
            self.server_check = ServerCheck::Failed("Could not serialize relay settings.".into());
            cx.notify();
            return;
        };
        self._task = Some(cx.spawn(async move |this, cx| {
            if let Err(err) = enroll.await {
                _ = this.update(cx, |this, cx| {
                    this.server_check = ServerCheck::Failed(err.to_string());
                    cx.notify();
                });
                return;
            }
            let save = cx.update(|cx| scope.edit_settings(cx, SettingsEdit::RemoteRelays(value)));
            match save.await {
                Ok(_) => {
                    _ = this.update(cx, |this, cx| {
                        this.relays = next_relays;
                        this.latencies
                            .insert(url.to_string(), Some(probe.latency_ms));
                        this.own_added = true;
                        this.server_check = ServerCheck::Idle;
                        this.step = SetupStep::Invite;
                        this.issue_invite(cx);
                        cx.notify();
                    });
                }
                Err(err) => {
                    _ = this.update(cx, |this, cx| {
                        this.server_check = ServerCheck::Failed(err.to_string());
                        cx.notify();
                    });
                }
            }
        }));
        cx.notify();
    }

    fn issue_invite(&mut self, cx: &mut Context<Self>) {
        self.invite = SetupInvite::Loading;
        self.invite_copied = false;
        self._tick_task = None;
        let target = InviteTarget::Local {
            name: self.host_name.clone(),
            host_id: self.host_id.clone(),
            workspace: Workspace::get(cx).local_id().workspace.clone(),
        };
        self._task = Some(cx.spawn(async move |this, cx| {
            let built = build_invitation(&target, cx).await;
            _ = this.update(cx, |this, cx| {
                match built {
                    Ok((invite, encoded, qr, host_id)) => {
                        let deadline = deadline_from(invite.expires_at, cx);
                        this.host_id = Some(host_id.clone());
                        this.invite = SetupInvite::Ready {
                            code: invite.code,
                            encoded,
                            qr,
                            host_id,
                            deadline,
                        };
                        this.start_tick(cx);
                        this.check_knock(cx);
                    }
                    Err(err) => {
                        this.invite = SetupInvite::Error(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn start_tick(&mut self, cx: &mut Context<Self>) {
        self._tick_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let wait = this
                    .update(cx, |this, cx| {
                        let now = cx.background_executor().now();
                        match &this.invite {
                            SetupInvite::Ready { deadline, .. }
                            | SetupInvite::Knocking { deadline, .. } => {
                                let rem = deadline.saturating_duration_since(now);
                                if rem.is_zero() {
                                    this.invite = SetupInvite::Expired;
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

    fn check_knock(&mut self, cx: &mut Context<Self>) {
        if self.step != SetupStep::Invite {
            return;
        }
        let SetupInvite::Ready { code, .. } = &self.invite else {
            return;
        };
        let code = code.clone();
        match devices::invite_status(cx, &code) {
            Ok(InviteStatus::Pending(knock)) => {
                let deadline = deadline_from(knock.expires_at, cx);
                self.invite = SetupInvite::Knocking {
                    knock,
                    deadline,
                    working: false,
                };
                self.start_tick(cx);
                cx.notify();
            }
            Ok(InviteStatus::Repaired(name)) => self.finish_pairing(name, cx),
            Ok(InviteStatus::Waiting | InviteStatus::Refused(_)) => {}
            Err(_) => {
                self._tick_task = None;
                self.invite = SetupInvite::Expired;
                cx.notify();
            }
        }
    }

    fn decide_knock(&mut self, approve: bool, cx: &mut Context<Self>) {
        let SetupInvite::Knocking { knock, working, .. } = &mut self.invite else {
            return;
        };
        if *working {
            return;
        }
        *working = true;
        let id = knock.id.clone();
        let name = knock.name.clone();
        let cmd = if approve {
            Command::Approve { knock: id }
        } else {
            Command::Deny { knock: id }
        };
        let task = devices::local(cx, cmd);
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            _ = this.update(cx, |this, cx| match result {
                Ok(_) => {
                    if approve {
                        Activity::global(cx).update(cx, |a, cx| {
                            a.say(format!("Paired {name}"), false, cx);
                        });
                        this.finish_pairing(name, cx);
                    } else {
                        this.issue_invite(cx);
                    }
                }
                Err(err) => {
                    this.invite = SetupInvite::Error(err.to_string());
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn finish_pairing(&mut self, name: String, cx: &mut Context<Self>) {
        self.paired_device = Some(name);
        self._tick_task = None;
        self.step = SetupStep::Done;
        cx.notify();
    }

    fn copy_text(&mut self, text: String, is_install: bool, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied_install_kind = is_install.then_some(self.install_kind);
        self.invite_copied = !is_install;
        self._copied_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            _ = this.update(cx, |this, cx| {
                this.copied_install_kind = None;
                this.invite_copied = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn render_dots(&self, cx: &App) -> AnyElement {
        let t = theme(cx);
        let steps: &[SetupStep] = if self.step == SetupStep::OwnServer || self.own_added {
            &[
                SetupStep::Enable,
                SetupStep::Relays,
                SetupStep::OwnServer,
                SetupStep::Invite,
                SetupStep::Done,
            ]
        } else {
            &[
                SetupStep::Enable,
                SetupStep::Relays,
                SetupStep::Invite,
                SetupStep::Done,
            ]
        };
        let active_idx = steps.iter().position(|s| *s == self.step).unwrap_or(0);
        div()
            .flex()
            .items_center()
            .gap(space::XS)
            .children(steps.iter().enumerate().map(|(i, _)| {
                let (w, color) = if i == active_idx {
                    (px(14.), t.fg)
                } else if i < active_idx {
                    (space::SM, t.ready_dot)
                } else {
                    (space::SM, t.line)
                };
                div().h(space::SM).w(w).rounded(radius::PILL).bg(color)
            }))
            .into_any_element()
    }

    fn render_header(&self, cx: &App) -> AnyElement {
        let now = cx.background_executor().now();
        let name = &self.host_name;
        let (signal, title, sub): (Option<Signal>, String, String) = match self.step {
            SetupStep::Enable => (
                None,
                if devices::snapshot(cx).is_some_and(|state| state.enabled) {
                    "Remote access is on"
                } else {
                    "Enable remote access"
                }
                .into(),
                format!("Let your other devices connect to {name}"),
            ),
            SetupStep::Relays => {
                if !self.relays.public && self.relays.owned.is_empty() {
                    (
                        None,
                        "Direct links only".into(),
                        "Connections need a reachable direct path.".into(),
                    )
                } else {
                    (
                        None,
                        "Relays configured".into(),
                        "A route is confirmed after a device connects.".into(),
                    )
                }
            }
            SetupStep::OwnServer => (
                None,
                "Add your own server (optional)".into(),
                "Install detached-server and paste its one-time code".into(),
            ),
            SetupStep::Invite => match &self.invite {
                SetupInvite::Ready { deadline, .. } => (
                    None,
                    "Invite your first device".into(),
                    format!(
                        "One-time invitation for {name} · {}",
                        format_countdown(deadline.saturating_duration_since(now))
                    ),
                ),
                SetupInvite::Knocking { deadline, .. } => (
                    Some(Signal::Wait),
                    "Confirm new device".into(),
                    format!(
                        "A device knocked · {}",
                        format_countdown(deadline.saturating_duration_since(now))
                    ),
                ),
                SetupInvite::Expired => (
                    Some(Signal::Fail),
                    "Invite your first device".into(),
                    "Invitation expired — generate a fresh one".into(),
                ),
                _ => (
                    None,
                    "Invite your first device".into(),
                    format!("One-time invitation for {name}"),
                ),
            },
            SetupStep::Done => (
                Some(Signal::Ready),
                "Remote access is on".into(),
                format!("{name} is ready to reach from your other devices"),
            ),
        };
        let t = theme(cx);
        div()
            .flex()
            .flex_col()
            .gap(space::XXS)
            .min_w_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::MD)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .children(signal.map(|s| ui::signal_dot(s, cx)))
                            .child(
                                div()
                                    .id("remote.setup.title")
                                    .test_support()
                                    .aria_label(title.clone())
                                    .truncate()
                                    .text_size(text::title())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(title),
                            ),
                    )
                    .child(self.render_dots(cx)),
            )
            .child(
                div()
                    .truncate()
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(sub),
            )
            .into_any_element()
    }

    fn relay_summary(&self) -> String {
        let mut parts: Vec<String> = self
            .relays
            .owned
            .iter()
            .map(|r| {
                let host = relay_display_name(r.url.as_str());
                match self.latencies.get(r.url.as_str()).and_then(|ms| *ms) {
                    Some(ms) => format!("{host} ({ms} ms)"),
                    None => host,
                }
            })
            .collect();
        if self.relays.public {
            let label = match fastest_public_ms(&self.relays, &self.latencies) {
                Some(ms) => format!("Public relays (n0 · {ms} ms)"),
                None => "Public relays (n0)".into(),
            };
            parts.push(label);
        }
        if parts.is_empty() {
            "Direct only (no relays)".into()
        } else {
            parts.join(" · ")
        }
    }
}

impl Render for SetupSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let (body, footer): (AnyElement, AnyElement) = match self.step {
            SetupStep::Enable => {
                let enabled = devices::snapshot(cx).is_some_and(|state| state.enabled);
                let enable_label = if enabled {
                    "Continue"
                } else {
                    "Enable remote access"
                };
                let fp = self
                    .host_id
                    .as_deref()
                    .map(|id| fingerprint_for(id).join(" · "))
                    .unwrap_or_else(|| "generating key…".into());
                let toggle = ui::page::toggle(
                    "remote.setup.startAtLogin",
                    self.start_at_login,
                    "Start at login",
                    window,
                    cx,
                )
                .on_hint_click(cx.listener(|this, _, _, cx| {
                    this.start_at_login = !this.start_at_login;
                    this.login_changed = true;
                    cx.notify();
                }));
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(space::LG)
                    .child(
                        div()
                            .text_size(text::body())
                            .text_color(t.fg)
                            .child("Enable remote access applies immediately. Closing before that leaves the current access setting in place. Closing during a later step leaves remote access on. Devices can connect after pairing."),
                    )
                    .when(cfg!(target_os = "macos"), |body| body.child(
                        "To run a windowless host at login, turn on Start at login in Settings › Remote."
                    ))
                    .when(!cfg!(target_os = "macos"), |body| body.child(
                        ui::card(div(), cx)
                            .p(space::LG)
                            .flex()
                            .flex_col()
                            .gap(space::MD)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(space::XXS)
                                    .child(
                                        div()
                                            .text_size(text::body())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.fg)
                                            .child("Keep running without a window"),
                                    )
                                    .child(
                                        div()
                                            .text_size(text::small())
                                            .text_color(t.muted)
                                            .child("Detached runs as a background service under systemd --user so your other devices stay connected when you close this window."),
                                    ),
                            )
                            .child(
                                ui::card_inset(div(), cx)
                                    .px(space::MD)
                                    .py(space::MD)
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(space::MD)
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .flex_1()
                                            .min_w_0()
                                            .gap(space::XXS)
                                            .child(
                                                div()
                                                    .text_size(text::small())
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.fg)
                                                    .child("Start at login"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(text::label())
                                                    .text_color(t.muted)
                                                    .child("Enables detached.service and loginctl enable-linger so the host runs after reboot without a graphical login."),
                                            ),
                                    )
                                    .child(toggle.flex_none()),
                            ),
                    ))
                    .child(
                        ui::card(div(), cx)
                            .p(space::LG)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(space::MD)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(space::XXS)
                                    .child(section_label("This host", cx))
                                    .child(
                                        div()
                                            .text_size(text::small())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.fg)
                                            .child(self.host_name.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .id("remote.setup.fingerprint")
                                    .test_support()
                                    .aria_label(fp.clone())
                                    .font_family(mono(cx))
                                    .text_size(text::label())
                                    .text_color(t.muted)
                                    .child(fp),
                            ),
                    )
                    .when_some(self.error.clone(), |d, err| {
                        d.child(error_line("remote.setup.error", err, cx))
                    })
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
                        ui::disabled(
                            ui::primary_button("remote.setup.next", enable_label, cx)
                                .role(Role::Button)
                                .aria_label(enable_label)
                                .when(self.busy, |b| b.opacity(0.5))
                                .on_hint_click(
                                    cx.listener(|this, _, _, cx| this.finish_enable(cx)),
                                ),
                            self.busy,
                        )
                        .test_support(),
                    )
                    .into_any_element();
                (body, footer)
            }
            SetupStep::Relays => {
                let pub_ms = fastest_public_ms(&self.relays, &self.latencies);
                let pub_meta = if !self.relays.public {
                    "off".to_owned()
                } else if let Some(ms) = pub_ms {
                    format!("enabled · reachable · {ms} ms")
                } else {
                    "enabled · reachability unconfirmed".to_owned()
                };
                let all_off = !self.relays.public && self.relays.owned.is_empty();
                let pub_switch = ui::page::toggle(
                    "remote.setup.publicSwitch",
                    self.relays.public,
                    "Public relays (n0)",
                    window,
                    cx,
                )
                .on_hint_click(cx.listener(|this, _, _, cx| {
                    this.relays.public = !this.relays.public;
                    cx.notify();
                }));
                let owned_rows: Vec<_> = self
                    .relays
                    .owned
                    .iter()
                    .enumerate()
                    .map(|(i, relay)| {
                        let host = relay_display_name(relay.url.as_str());
                        let meta = match self.latencies.get(relay.url.as_str()).and_then(|ms| *ms) {
                            Some(ms) => format!("{host} · configured · reachable · {ms} ms"),
                            None => format!("{host} · configured · reachability unconfirmed"),
                        };
                        ui::card_inset(div(), cx)
                            .id(("remote.setup.relay.owned", i))
                            .test_support()
                            .aria_label(meta.clone())
                            .px(space::MD)
                            .py(space::SM)
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap(space::SM)
                            .child(ui::signal_dot(Signal::Neutral, cx))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(mono(cx))
                                    .text_size(text::label())
                                    .text_color(t.fg)
                                    .child(meta),
                            )
                    })
                    .collect();
                let add_label = if self.relays.owned.is_empty() {
                    "Add your own server (optional)"
                } else {
                    "Add another own server (optional)"
                };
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
                                            .gap(space::SM)
                                            .text_size(text::body())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.fg)
                                            .child(ui::signal_dot(
                                                Signal::Neutral,
                                                cx,
                                            ))
                                            .child(if all_off {
                                                "Direct only (no relays)"
                                            } else if self.relays.public {
                                                "Public relays are on"
                                            } else {
                                                "Own relays configured"
                                            }),
                                    )
                                    .child(ui::signal_pill(
                                        "remote.setup.relay.pill",
                                        Signal::Neutral,
                                        if all_off { "Direct only" } else { "Configured" },
                                        cx,
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(text::small())
                                    .text_color(t.muted)
                                    .child(if all_off {
                                        "Connections need a reachable direct path."
                                    } else {
                                        "Connections can start through a reachable relay and switch to direct UDP when available."
                                    }),
                            )
                            .children(owned_rows)
                            .child(
                                ui::card_inset(div(), cx)
                                    .id("remote.setup.relay.public")
                                    .test_support()
                                    .aria_label(format!("Public relays (n0) · {pub_meta}"))
                                    .px(space::MD)
                                    .py(space::SM)
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(space::MD)
                                    .child(
                                        div()
                                            .flex()
                                            .flex_1()
                                            .min_w_0()
                                            .items_center()
                                            .gap(space::SM)
                                            .child(ui::signal_dot(Signal::Neutral, cx))
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .text_size(text::small())
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.fg)
                                                    .child("Public relays (n0)"),
                                            )
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .truncate()
                                                    .font_family(mono(cx))
                                                    .text_size(text::label())
                                                    .text_color(t.muted)
                                                    .child(format!("· {pub_meta}")),
                                            ),
                                    )
                                    .child(pub_switch),
                            ),
                    )
                    .when(!all_off, |d| {
                        d.child(
                            ui::button("remote.setup.testNetwork", "Test network…", cx)
                                .test_support()
                                .role(Role::Button)
                                .aria_label("Test network")
                                .on_hint_click(cx.listener(|this, _, _, cx| this.test_relays(cx))),
                        )
                    })
                    .child(
                        ui::card_button("remote.setup.addOwn", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label(add_label)
                            .w_full()
                            .p(space::LG)
                            .flex_col()
                            .items_start()
                            .gap(space::XS)
                            .on_hint_click(cx.listener(|this, _, _, cx| {
                                this.step = SetupStep::OwnServer;
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(space::MD)
                                    .child(
                                        div()
                                            .text_size(text::body())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.fg)
                                            .child(add_label),
                                    )
                                    .child(
                                        div()
                                            .font_family(mono(cx))
                                            .text_size(text::label())
                                            .text_color(t.muted)
                                            .child("detached-server →"),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(text::small())
                                    .text_color(t.muted)
                                    .child("Run detached-server on a VPS near you for faster relayed links or privacy. Adds to the list; public relays can stay as fallback."),
                            ),
                    )
                    .child(
                        div()
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child("Detached runs no central service; relays see ciphertext only. You can change relays anytime in Settings › Remote."),
                    )
                    .when_some(self.error.clone(), |d, err| {
                        d.child(error_line("remote.setup.error", err, cx))
                    })
                    .into_any_element();
                let footer = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(space::MD)
                    .child(
                        ui::quiet_button("remote.setup.back", "← Back", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Back")
                            .on_hint_click(cx.listener(|this, _, _, cx| {
                                this.step = SetupStep::Enable;
                                cx.notify();
                            })),
                    )
                    .child(
                        ui::disabled(
                            ui::primary_button("remote.setup.next", "Continue", cx)
                                .role(Role::Button)
                                .aria_label("Continue")
                                .when(self.busy, |b| b.opacity(0.5))
                                .on_hint_click(cx.listener(|this, _, _, cx| {
                                    this.save_relays_and_invite(cx);
                                })),
                            self.busy,
                        )
                        .test_support(),
                    )
                    .into_any_element();
                (body, footer)
            }
            SetupStep::OwnServer => {
                let domain = relay_domain(self.relay_domain.read(cx).value().as_ref());
                let cmd = domain
                    .as_deref()
                    .map(|domain| install_command(self.install_kind, domain));
                let copy_cmd = cmd.clone();
                let ver = env!("CARGO_PKG_VERSION");
                let package = match self.install_kind {
                    InstallKind::Docker => format!(
                        "Download Detached-server-{ver}-docker.tar.gz and import it with docker load -i before running this command."
                    ),
                    InstallKind::Deb => format!(
                        "Download Detached-server-{ver}-linux-amd64.deb and run the command in the download folder."
                    ),
                };
                let copy_label = if self.copied_install_kind == Some(self.install_kind) {
                    "Copied"
                } else {
                    "Copy"
                };
                let next_step = "Point the domain to this server and open TCP 443. The server prints the one-time code you need below.";
                let can_pair = matches!(self.server_check, ServerCheck::Checked { .. });
                let status_el: Option<AnyElement> = match &self.server_check {
                    ServerCheck::Idle => None,
                    ServerCheck::Checking(domain) => Some(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child(ui::signal_dot(Signal::Pulse, cx))
                            .child(format!("Checking {domain}…"))
                            .into_any_element(),
                    ),
                    ServerCheck::Enrolling(domain) => Some(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child(ui::signal_dot(Signal::Pulse, cx))
                            .child(format!("Enrolling host with {domain}…"))
                            .into_any_element(),
                    ),
                    ServerCheck::Checked { domain, probe, .. } => {
                        let fp_label = probe.fingerprint.join(" · ");
                        Some(
                            div()
                                .flex()
                                .flex_col()
                                .gap(space::SM)
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(space::SM)
                                        .text_size(text::small())
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.fg)
                                        .child(ui::signal_dot(Signal::Ready, cx))
                                        .child(format!("{domain} · {} ms · TLS", probe.latency_ms)),
                                )
                                .child(fingerprint_pills(
                                    "remote.setup.serverFingerprint",
                                    &probe.fingerprint,
                                    &fp_label,
                                    cx,
                                ))
                                .child(div().text_size(text::label()).text_color(t.muted).child(
                                    "Compare these four words with what detached-server printed.",
                                ))
                                .into_any_element(),
                        )
                    }
                    ServerCheck::Failed(err) => {
                        Some(error_line("remote.setup.error", err.clone(), cx))
                    }
                };
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(space::LG)
                    .child(
                        ui::card(div(), cx)
                            .p(space::LG)
                            .flex()
                            .flex_col()
                            .gap(space::SM)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(space::SM)
                                    .child(section_label("1. Install on your server", cx))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(space::XS)
                                            .child(
                                                ui::button(
                                                    "remote.setup.install.docker",
                                                    "Docker",
                                                    cx,
                                                )
                                                .test_support()
                                                .role(Role::Button)
                                                .aria_label("Docker")
                                                .when(
                                                    self.install_kind == InstallKind::Docker,
                                                    |b| b.border_color(t.selected_ring),
                                                )
                                                .on_hint_click(cx.listener(|this, _, _, cx| {
                                                    this.install_kind = InstallKind::Docker;
                                                    cx.notify();
                                                })),
                                            )
                                            .child(
                                                ui::button("remote.setup.install.deb", ".deb", cx)
                                                    .test_support()
                                                    .role(Role::Button)
                                                    .aria_label(".deb")
                                                    .when(
                                                        self.install_kind == InstallKind::Deb,
                                                        |b| b.border_color(t.selected_ring),
                                                    )
                                                    .on_hint_click(cx.listener(|this, _, _, cx| {
                                                        this.install_kind = InstallKind::Deb;
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                ui::disabled(
                                                    ui::quiet_button("remote.setup.install.copy", copy_label, cx)
                                                        .justify_center()
                                                        .min_w(ui::theme::remote::copy_min())
                                                        .role(Role::Button)
                                                        .aria_label(copy_label)
                                                        .when(cmd.is_none(), |b| b.opacity(0.45))
                                                        .when_some(copy_cmd, |b, cmd| {
                                                            b.on_hint_click(cx.listener(move |this, _, _, cx| {
                                                                this.copy_text(cmd.clone(), true, cx);
                                                            }))
                                                        }),
                                                    cmd.is_none(),
                                                )
                                                .test_support()
                                            ),
                                    ),
                            )
                            .child(section_label("Relay domain", cx))
                            .child(ui::input(&self.relay_domain, cx).id("remote.setup.install.domain")
                                .aria_label("Relay domain"))
                            .child(ui::quiet_button("remote.setup.install.releases", "Open release downloads", cx)
                                .on_hint_click(|_, _, cx| cx.open_url(detached_core::update::RELEASES)))
                            .child(div().text_size(text::label()).child(package.clone().test_text(package)))
                            .when_some(cmd, |d, cmd| {
                                d.child(ui::card_inset(div(), cx)
                                    .id("remote.setup.install.cmd")
                                    .test_support()
                                    .aria_label(cmd.clone())
                                    .p(space::MD)
                                    .font_family(mono(cx))
                                    .text_size(text::label())
                                    .text_color(t.fg)
                                    .child(cmd))
                            })
                            .child(
                                div()
                                    .text_size(text::label())
                                    .text_color(t.muted)
                                    .child(next_step.test_text(next_step)),
                            ),
                    )
                    .child(
                        ui::card(div(), cx)
                            .p(space::LG)
                            .flex()
                            .flex_col()
                            .gap(space::SM)
                            .child(section_label("2. Paste one-time code", cx))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(space::SM)
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .font_family(mono(cx))
                                            .child(
                                                ui::input(&self.server_input, cx)
                                                    .id("remote.setup.serverCode"),
                                            ),
                                    )
                                    .child(
                                        ui::button("remote.setup.serverCheck", "Check", cx)
                                            .test_support()
                                            .role(Role::Button)
                                            .aria_label("Check")
                                            .on_hint_click(cx.listener(|this, _, _, cx| {
                                                this.check_server(cx);
                                            })),
                                    ),
                            )
                            .children(status_el),
                    )
                    .child(
                        div()
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child("Closed to strangers: only this host's paired devices can use this server. This host keeps its allowlist synced automatically."),
                    )
                    .into_any_element();
                let footer = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(space::MD)
                    .child(
                        ui::quiet_button("remote.setup.back", "← Back", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Back")
                            .on_hint_click(cx.listener(|this, _, _, cx| {
                                this.step = SetupStep::Relays;
                                cx.notify();
                            })),
                    )
                    .child(
                        ui::disabled(
                            ui::primary_button("remote.setup.pairServer", "Add server", cx)
                                .role(Role::Button)
                                .aria_label("Add server")
                                .when(!can_pair, |b| b.opacity(0.5))
                                .on_hint_click(cx.listener(|this, _, _, cx| {
                                    this.pair_server(cx);
                                })),
                            !can_pair,
                        )
                        .test_support(),
                    )
                    .into_any_element();
                (body, footer)
            }
            SetupStep::Invite => {
                let body: AnyElement = match &self.invite {
                    SetupInvite::Idle | SetupInvite::Loading => div()
                        .h(px(160.))
                        .flex()
                        .child(ui::loading(cx))
                        .into_any_element(),
                    SetupInvite::Ready {
                        encoded,
                        qr,
                        host_id,
                        ..
                    } => {
                        let fp = fingerprint_for(host_id).join(" · ");
                        let encoded_copy = encoded.clone();
                        let copy_label = if self.invite_copied {
                            "Copied"
                        } else {
                            "Copy code"
                        };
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
                                                    .id("remote.setup.inviteCode")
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
                                                            "remote.setup.copyCode",
                                                            copy_label,
                                                            cx,
                                                        )
                                                        .justify_center()
                                                        .min_w(ui::theme::remote::copy_code_min())
                                                        .test_support()
                                                        .role(Role::Button)
                                                        .aria_label(copy_label)
                                                        .on_hint_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.copy_text(
                                                                    encoded_copy.clone(),
                                                                    false,
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                    )
                                                    .child(
                                                        ui::quiet_button(
                                                            "remote.setup.regenerate",
                                                            "Regenerate",
                                                            cx,
                                                        )
                                                        .test_support()
                                                        .role(Role::Button)
                                                        .aria_label("Regenerate")
                                                        .on_hint_click(cx.listener(|this, _, _, cx| {
                                                            this.issue_invite(cx);
                                                        })),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        invite_qr_card("remote.setup.qr", qr.as_ref(), cx),
                                    ),
                            )
                            .child(
                                ui::card(div(), cx)
                                    .p(space::LG)
                                    .flex()
                                    .flex_col()
                                    .gap(space::XS)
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
                                                    .gap(space::SM)
                                                    .text_size(text::body())
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.fg)
                                                    .child(ui::signal_dot(Signal::Pulse, cx))
                                                    .child("Waiting for a device"),
                                            )
                                            .child(
                                                div()
                                                    .font_family(mono(cx))
                                                    .text_size(text::label())
                                                    .text_color(t.muted)
                                                    .child(fp),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(text::label())
                                            .text_color(t.muted)
                                            .child("Paste the code on your laptop or scan the QR on your phone. Confirm its name and four-word key when it knocks."),
                                    ),
                            )
                            .into_any_element()
                    }
                    SetupInvite::Knocking { knock, working, .. } => {
                        let fp = fingerprint_for(&knock.endpoint);
                        let fp_label = fp.join(" · ");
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
                                            .id("remote.setup.knockName")
                                            .test_support()
                                            .aria_label(knock.name.clone())
                                            .text_size(text::title())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.fg)
                                            .child(knock.name.clone()),
                                    )
                                    .child(section_label("Device key fingerprint", cx))
                                    .child(fingerprint_pills(
                                        "remote.setup.knockFingerprint",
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
                                                short_id(&knock.endpoint)
                                            )),
                                    ),
                            )
                            .child(
                                ui::card(div(), cx)
                                    .p(space::LG)
                                    .text_size(text::small())
                                    .text_color(t.fg)
                                    .child(format!(
                                        "Full equal access: approving grants chats, git, files, Settings, pairing and revoking, and {} terminal tabs.",
                                        self.host_name
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .gap(space::SM)
                                    .child(
                                        ui::disabled(
                                            ui::quiet_button("remote.setup.deny", "Deny", cx)
                                                .role(Role::Button)
                                                .aria_label("Deny")
                                                .when(*working, |b| b.opacity(0.5))
                                                .on_hint_click(cx.listener(|this, _, _, cx| {
                                                    this.decide_knock(false, cx);
                                                })),
                                            *working,
                                        )
                                        .test_support(),
                                    )
                                    .child(
                                        ui::disabled(
                                            ui::primary_button(
                                                "remote.setup.approve",
                                                "Approve device",
                                                cx,
                                            )
                                            .role(Role::Button)
                                            .aria_label("Approve device")
                                            .when(*working, |b| b.opacity(0.5))
                                            .on_hint_click(cx.listener(|this, _, _, cx| {
                                                this.decide_knock(true, cx);
                                            })),
                                            *working,
                                        )
                                        .test_support(),
                                    ),
                            )
                            .into_any_element()
                    }
                    SetupInvite::Expired => ui::card(div(), cx)
                        .p(space::LG)
                        .flex()
                        .flex_col()
                        .gap(space::MD)
                        .child(
                            div()
                                .text_size(text::body())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.fg)
                                .child("Invitation expired"),
                        )
                        .child(
                            div()
                                .text_size(text::small())
                                .text_color(t.muted)
                                .child("Generate a fresh one-time invitation or skip for now."),
                        )
                        .child(
                            div().flex().child(
                                ui::primary_button(
                                    "remote.setup.regenerate",
                                    "Generate new invitation",
                                    cx,
                                )
                                .test_support()
                                .role(Role::Button)
                                .aria_label("Generate new invitation")
                                .on_hint_click(cx.listener(|this, _, _, cx| this.issue_invite(cx))),
                            ),
                        )
                        .into_any_element(),
                    SetupInvite::Error(err) => ui::card(div(), cx)
                        .p(space::LG)
                        .flex()
                        .flex_col()
                        .gap(space::MD)
                        .child(error_line("remote.setup.error", err.clone(), cx))
                        .child(
                            div().flex().child(
                                ui::button("remote.setup.regenerate", "Try again", cx)
                                    .test_support()
                                    .role(Role::Button)
                                    .aria_label("Try again")
                                    .on_hint_click(
                                        cx.listener(|this, _, _, cx| this.issue_invite(cx)),
                                    ),
                            ),
                        )
                        .into_any_element(),
                };
                let back_step = if self.own_added {
                    SetupStep::OwnServer
                } else {
                    SetupStep::Relays
                };
                let footer = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(space::MD)
                    .child(
                        ui::quiet_button("remote.setup.back", "← Back", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Back")
                            .on_hint_click(cx.listener(move |this, _, _, cx| {
                                this._tick_task = None;
                                this.step = back_step;
                                cx.notify();
                            })),
                    )
                    .child(
                        ui::quiet_button("remote.setup.skip", "Skip for now", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Skip for now")
                            .on_hint_click(cx.listener(|this, _, _, cx| {
                                this._tick_task = None;
                                this.step = SetupStep::Done;
                                cx.notify();
                            })),
                    )
                    .into_any_element();
                (body, footer)
            }
            SetupStep::Done => {
                let (access_signal, access_label) =
                    match devices::snapshot(cx).map(|state| state.enabled) {
                        Some(true) => (Signal::Ready, "remote on"),
                        Some(false) => (Signal::Neutral, "remote off"),
                        None => (Signal::Neutral, "access status unavailable"),
                    };
                let relay_summary = self.relay_summary();
                let login_summary = match (self.login_saved, &self.login_note) {
                    (Some(true), None) => "On".to_string(),
                    (Some(false), None) => "Off".to_string(),
                    (None, None) => "Status unavailable".to_string(),
                    (_, Some(error)) => format!("Could not confirm change: {error}"),
                };
                let devices_summary = devices::snapshot(cx).map_or_else(
                    || {
                        self.paired_device
                            .clone()
                            .unwrap_or_else(|| "Status unavailable".into())
                    },
                    |devices| match devices.paired.len() {
                        0 => "None yet — invite anytime".into(),
                        1 => format!(
                            "1 device paired · {}",
                            devices.paired.values().next().map_or("", String::as_str)
                        ),
                        n => format!("{n} devices paired"),
                    },
                );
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
                                    .child(ui::signal_pill(
                                        "remote.setup.access.pill",
                                        access_signal,
                                        format!("{} · {access_label}", self.host_name),
                                        cx,
                                    ))
                                    .child(
                                        div()
                                            .font_family(mono(cx))
                                            .text_size(text::label())
                                            .text_color(t.muted)
                                            .child(if cfg!(target_os = "macos") { "launchd" } else { "systemd --user" }),
                                    ),
                            )
                            .child(
                                ui::card_inset(div(), cx)
                                    .p(space::MD)
                                    .flex()
                                    .flex_col()
                                    .gap(space::XS)
                                    .child(summary_row(
                                        "remote.setup.summaryRelays",
                                        "Relays",
                                        relay_summary,
                                        cx,
                                    ))
                                    .child(summary_row(
                                        "remote.setup.summaryLogin",
                                        "Start at login",
                                        login_summary,
                                        cx,
                                    ))
                                    .child(summary_row(
                                        "remote.setup.summaryDevices",
                                        "Paired devices",
                                        devices_summary,
                                        cx,
                                    )),
                            ),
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
                                    .child("Manage anytime in Settings › Remote"),
                            )
                            .child(
                                div()
                                    .text_size(text::small())
                                    .text_color(t.muted)
                                    .child("Add your own servers, toggle public relays, run Test network, or invite devices in Settings › Remote."),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(space::SM)
                                    .child(
                                        ui::quiet_button(
                                            "remote.setup.openSettings",
                                            "Open Settings › Remote →",
                                            cx,
                                        )
                                        .test_support()
                                        .role(Role::Button)
                                        .aria_label("Open Settings › Remote")
                                        .on_hint_click(|_, window, cx| {
                                            shell::close_overlay(window, cx);
                                            crate::settings::open(cx, "remote");
                                        }),
                                    )
                                    .child(
                                        ui::quiet_button(
                                            "remote.setup.openNetCheck",
                                            "Test network →",
                                            cx,
                                        )
                                        .test_support()
                                        .role(Role::Button)
                                        .aria_label("Test network")
                                        .on_hint_click(|_, window, cx| {
                                            crate::settings::open_remote_network_check(window, cx);
                                        }),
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
                            .child("close"),
                    )
                    .child(
                        ui::primary_button("remote.setup.done", "Done", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Done")
                            .on_hint_click(|_, window, cx| shell::close_overlay(window, cx)),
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
        .id("remote.setup.sheet")
        .test_support()
    }
}

fn summary_row(id: &'static str, label: &'static str, value: String, cx: &App) -> impl IntoElement {
    let t = theme(cx);
    let tip = SharedString::from(value.clone());
    div()
        .id(id)
        .test_support()
        .aria_label(value.clone())
        .flex()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap(space::MD)
        .text_size(text::label())
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .child(div().flex_none().text_color(t.muted).child(label))
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_family(mono(cx))
                .text_color(t.fg)
                .child(value),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use detached_remote::enrollment_code;

    #[test]
    fn parse_relay_code_validates_format_and_builds_https_url() {
        let code = enrollment_code("tashkent.example.dev", &[0xab; 32]);
        let (domain, url, raw) = parse_relay_code(&format!("  {code} \n")).unwrap();
        assert_eq!(domain, "tashkent.example.dev");
        assert_eq!(url.as_str(), "https://tashkent.example.dev/");
        assert_eq!(raw, code);
        assert!(parse_relay_code("").is_err());
        assert!(parse_relay_code("dtch-srv-1:bad:not-hex").is_err());
    }

    #[test]
    fn fastest_public_ms_excludes_owned_relays_and_respects_public_toggle() {
        let own_url: RelayUrl = "https://tashkent.example.dev".parse().unwrap();
        let own_id = detached_remote::SecretKey::generate().public();
        let relays = Relays {
            public: true,
            owned: vec![OwnedRelay {
                url: own_url.clone(),
                id: own_id,
            }],
        };
        let latencies: BTreeMap<String, Option<u32>> = [
            (own_url.to_string(), Some(18)),
            (
                "https://euw1-1.relay.n0.iroh-canary.iroh.link/".into(),
                Some(270),
            ),
            (
                "https://use1-1.relay.n0.iroh-canary.iroh.link/".into(),
                Some(190),
            ),
        ]
        .into();
        assert_eq!(fastest_public_ms(&relays, &latencies), Some(190));
        let off = Relays {
            public: false,
            ..relays
        };
        assert_eq!(fastest_public_ms(&off, &latencies), None);
    }
}
