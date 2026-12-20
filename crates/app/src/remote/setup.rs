//! Guided first-time remote setup sheet (Use Case 11).

mod view;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use detached_core::error::{Error, Result};
use detached_remote::{OwnedRelay, RelayUrl, Relays, parse_enrollment_code};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    App, AppContext, ClipboardItem, Context, Entity, IntoElement, Subscription, Task, Window, px,
};
use kernel::calls::{Scope, SettingsEdit};
use kernel::remote::devices::{self, Command, InviteStatus, Knock};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kernel::{blocking, core};

use super::pair::{InviteTarget, QrMatrix, build_invitation, deadline_from, default_host_name};
use super::{
    RELAY_BLOCK, RelayProbe, client_network, host_key_id, probe_relay, set_start_at_login,
};
use crate::shell;
use ui::overlay::{Kind, Layer};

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
    crate::window::show_overlay(layer, window, cx);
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
                        kernel::activity::say(format!("Paired {name}"), false, cx);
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
