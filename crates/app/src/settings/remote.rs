//! Settings › Remote: host-scoped remote access, relay list, path diagnostics, devices and guarded host actions.

use std::collections::BTreeMap;
use std::time::Duration;

use detached_core::error::Error;
use detached_remote::{OwnedRelay, PathKind, RelayUrl, Relays};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, ClipboardItem, Context, Entity, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, Role, StatefulInteractiveElement,
    Styled, Subscription, Task, WeakEntity, Window, div, prelude::FluentBuilder, px,
};
use kernel::activity::Activity;
use kernel::calls::{HostUpdateTarget, Scope, SettingsEdit, WriteOutcome};
use kernel::remote::devices::{self, Access, Command, Devices};
use kernel::remote::{HostInfo, LinkState, NetEndpoint, Version};
use kernel::settings::Settings;
use kernel::update::{self, HostAction, HostStatus};
use kernel::workspace::Workspace;
use kernel::{blocking, core};

use crate::remote::pair::{
    InviteTarget, default_device_name, default_host_name, error_line, fingerprint_pills,
    section_label, sheet_header, short_id, show_single, this_device_label,
};
use crate::remote::setup::{fastest_public_ms, parse_relay_code};
use crate::remote::{
    self, HostView, Hosts, PathInfo, RELAY_BLOCK, RelayProbe, client_id, client_network,
    fingerprint_for, host_for, host_key_id, live_path, live_route, probe_relay, relay_display_name,
    set_start_at_login,
};
use crate::shell;
use ui::key_hints::HintClick;
use ui::overlay::{Kind, Layer};
use ui::page::{button, card, item, labeled, layout, primary};
use ui::theme::mono;
use ui::{self, Signal, space, text, theme};

const DANGER_ID: &str = "remote.danger";
const ADD_SERVER_ID: &str = "remote.addServer";
const NET_CHECK_ID: &str = "remote.netCheck";
const SHEET_WIDTH: gpui_kit::Pixels = px(540.);
const DANGER_WIDTH: gpui_kit::Pixels = px(440.);

pub fn page(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| RemotePage::new(window, cx)).into()
}

pub fn open_network_check(window: &mut Window, cx: &mut App) {
    let scope = Workspace::get(cx).scope().clone();
    let host_name = host_for(scope.id(), cx)
        .map(|h| h.name)
        .unwrap_or_else(default_host_name);
    open_net_check_for(scope, host_name, None, window, cx);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RestartPhase {
    Idle,
    Requested,
    Disconnected,
}

struct RemotePage {
    scope: Scope,
    host_name: String,
    local_host_id: Option<String>,
    info: Option<HostInfo>,
    update_status: Option<(HostUpdateTarget, HostStatus)>,
    update_busy: bool,
    why_open: bool,
    tty_open: bool,
    key_copied: bool,
    busy: bool,
    restarting: RestartPhase,
    was_online: bool,
    relay_changed: bool,
    start_at_login: Option<bool>,
    feedback: Option<(String, bool)>,
    _info_task: Option<Task<()>>,
    _update_task: Option<Task<()>>,
    _action_task: Option<Task<()>>,
    _copied_task: Option<Task<()>>,
    _scope_subs: Vec<Subscription>,
    _global_subs: Vec<Subscription>,
}

impl RemotePage {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let handle = window.window_handle();
        let weak = cx.weak_entity();
        let dev_sub = devices::observe(cx, move |cx| {
            let weak = weak.clone();
            cx.defer(move |cx| {
                _ = handle.update(cx, |_, _, cx| {
                    _ = weak.update(cx, |_, cx| cx.notify());
                });
            });
        });
        let hosts = Hosts::global(cx);
        let global_subs = vec![
            Workspace::observe(cx, Self::follow),
            cx.observe(&hosts, |this, _, cx| this.on_host_change(cx)),
            cx.observe(&Settings::global(cx), |_, _, cx| cx.notify()),
            dev_sub,
        ];
        let scope = Workspace::get(cx).scope().clone();
        let mut page = Self {
            scope,
            host_name: default_host_name(),
            local_host_id: None,
            info: None,
            update_status: None,
            update_busy: false,
            why_open: false,
            tty_open: false,
            key_copied: false,
            busy: false,
            restarting: RestartPhase::Idle,
            was_online: false,
            relay_changed: false,
            start_at_login: cx.is_test().then_some(false),
            feedback: None,
            _info_task: None,
            _update_task: None,
            _action_task: None,
            _copied_task: None,
            _scope_subs: Vec::new(),
            _global_subs: global_subs,
        };
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if page.start_at_login.is_none() {
            #[cfg(target_os = "linux")]
            let login = blocking::run(cx, crate::owner::service::starts_at_login);
            #[cfg(target_os = "macos")]
            let login = blocking::run(cx, detached_core::launchd::starts_at_login);
            kernel::spawn_entity(cx, async move |this, cx| {
                let result = login.await;
                _ = this.update(cx, |this, cx| {
                    match result {
                        Ok(enabled) => this.start_at_login = Some(enabled),
                        Err(e) => this.feedback = Some((e.to_string(), true)),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        let data_dir = core(cx).data_dir.clone();
        let load_key = blocking::run(cx, move || host_key_id(&data_dir));
        kernel::spawn_entity(cx, async move |this, cx| {
            if let Ok(id) = load_key.await {
                _ = this.update(cx, |this, cx| {
                    this.local_host_id = Some(id);
                    cx.notify();
                });
            }
        })
        .detach();
        page.bind_scope(cx);
        page
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let next = Workspace::get(cx).scope().clone();
        if self.scope.id() == next.id() {
            return;
        }
        self.scope = next;
        self.why_open = false;
        self.restarting = RestartPhase::Idle;
        self.relay_changed = false;
        self.feedback = None;
        self.bind_scope(cx);
        cx.notify();
    }

    fn bind_scope(&mut self, cx: &mut Context<Self>) {
        self._scope_subs.clear();
        self.info = None;
        self.update_status = None;
        if let Some(host) = self.active_host(cx) {
            self.host_name = host.name;
            self.was_online = host.state == LinkState::Online;
            self._scope_subs
                .push(cx.observe(&host.remote, |this, _, cx| this.on_host_change(cx)));
            if let Some(settings) = Settings::entity_in(cx, self.scope.id()) {
                self._scope_subs
                    .push(cx.observe(&settings, |_, _, cx| cx.notify()));
            }
        } else {
            self.host_name = default_host_name();
            self.was_online = true;
            // Ensure the host authority file is loaded for the local Settings view.
            let load = devices::local(cx, Command::List);
            kernel::spawn_entity(cx, async move |this, cx| {
                if load.await.is_ok() {
                    _ = this.update(cx, |_, cx| cx.notify());
                }
            })
            .detach();
        }
        self.refresh_info(cx);
        self.check_update(cx);
    }

    fn on_host_change(&mut self, cx: &mut Context<Self>) {
        if let Some(host) = self.active_host(cx) {
            self.host_name = host.name;
            let online = host.state == LinkState::Online;
            if !online && self.restarting == RestartPhase::Requested {
                self.restarting = RestartPhase::Disconnected;
            }
            if online && !self.was_online {
                if self.restarting == RestartPhase::Disconnected {
                    self.restarting = RestartPhase::Idle;
                    self.feedback = Some((format!("{} is back", self.host_name), false));
                }
                self.refresh_info(cx);
                self.check_update(cx);
            }
            self.was_online = online;
            if self._scope_subs.len() < 2
                && let Some(settings) = Settings::entity_in(cx, self.scope.id())
            {
                self._scope_subs
                    .push(cx.observe(&settings, |_, _, cx| cx.notify()));
            }
        }
        cx.notify();
    }

    fn active_host(&self, cx: &App) -> Option<HostView> {
        host_for(self.scope.id(), cx)
    }

    fn devices(&self, cx: &App) -> Option<Devices> {
        if let Some(host) = self.active_host(cx) {
            host.remote.read(cx).devices().cloned()
        } else {
            devices::snapshot(cx)
        }
    }

    fn relays(&self, cx: &App) -> Relays {
        Settings::in_scope(cx, self.scope.id())
            .and_then(|s| s.block::<Relays>(RELAY_BLOCK))
            .unwrap_or_default()
    }

    fn host_id(&self, cx: &App) -> Option<String> {
        if let Some(host) = self.active_host(cx) {
            return Some(host.id);
        }
        self.info
            .as_ref()
            .and_then(|i| i.endpoint_id.clone())
            .or_else(|| self.local_host_id.clone())
    }

    fn invite_target(&self, cx: &App) -> InviteTarget {
        if let Some(host) = self.active_host(cx) {
            InviteTarget::Remote {
                name: host.name,
                host_id: host.id,
                workspace: host.scope.workspace,
                remote: host.remote,
            }
        } else {
            InviteTarget::Local {
                name: self.host_name.clone(),
                host_id: self.host_id(cx),
                workspace: Workspace::get(cx).local_id().workspace.clone(),
            }
        }
    }

    fn can_write(&self, cx: &App) -> bool {
        if self.busy {
            return false;
        }
        self.active_host(cx)
            .is_none_or(|h| h.state == LinkState::Online)
    }

    fn refresh_info(&mut self, cx: &mut Context<Self>) {
        if let Some(host) = self.active_host(cx)
            && host.state != LinkState::Online
        {
            return;
        }
        let scope = self.scope.clone();
        let target_id = scope.id().clone();
        let query = scope.remote_info(cx);
        self._info_task = Some(cx.spawn(async move |this, cx| {
            if let Ok(info) = query.await {
                _ = this.update(cx, |this, cx| {
                    if this.scope.id() == &target_id {
                        this.info = Some(info);
                        cx.notify();
                    }
                });
            }
        }));
    }

    fn check_update(&mut self, cx: &mut Context<Self>) {
        if self.scope.id().is_local() && !update::serving_host(cx) {
            self.update_status = None;
            self.update_busy = false;
            return;
        }
        if let Some(host) = self.active_host(cx)
            && host.state != LinkState::Online
        {
            return;
        }
        self.update_busy = true;
        let scope = self.scope.clone();
        let target_id = scope.id().clone();
        let checked = scope.check_host_update(cx);
        self._update_task = Some(cx.spawn(async move |this, cx| {
            let result = checked.await;
            _ = this.update(cx, |this, cx| {
                if this.scope.id() != &target_id {
                    return;
                }
                this.update_busy = false;
                if let Ok(status) = result {
                    this.update_status = Some(status);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn save_relays(&mut self, relays: Relays, notice: String, cx: &mut Context<Self>) {
        if !self.can_write(cx) {
            return;
        }
        let Ok(value) = serde_json::to_value(&relays) else {
            self.feedback = Some(("Could not serialize relay settings.".into(), true));
            cx.notify();
            return;
        };
        let has_offline = self
            .devices(cx)
            .is_some_and(|d| d.paired.keys().any(|id| !d.online.contains(id)));
        self.busy = true;
        self.feedback = None;
        let scope = self.scope.clone();
        let save = scope.edit_settings(cx, SettingsEdit::RemoteRelays(value));
        self._action_task = Some(cx.spawn(async move |this, cx| {
            let result = save.await;
            _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(_) => {
                        this.relay_changed = has_offline;
                        this.feedback = Some((notice, false));
                    }
                    Err(err) => {
                        this.feedback = Some((err.to_string(), true));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn set_enabled_local(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.feedback = None;
        let task = devices::local(cx, Command::SetEnabled(enabled));
        self._action_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(_) => {
                        let msg = if enabled {
                            "Remote access turned on"
                        } else {
                            "Remote access turned off"
                        };
                        this.feedback = Some((msg.into(), false));
                    }
                    Err(err) => this.feedback = Some((err.to_string(), true)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn toggle_start_at_login(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(current) = self.start_at_login else {
            return;
        };
        let next = !current;
        self.busy = true;
        self.feedback = None;
        let task = set_start_at_login(next, cx);
        self._action_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(()) => {
                        this.start_at_login = Some(next);
                        let msg = if next {
                            "Start at login enabled"
                        } else {
                            "Start at login disabled"
                        };
                        this.feedback = Some((msg.into(), false));
                    }
                    Err(err) => this.feedback = Some((err.to_string(), true)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn run_danger(&mut self, action: DangerAction, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.feedback = None;
        match action {
            DangerAction::TurnOff => {
                let remote = self.active_host(cx).map(|h| h.remote);
                let host_name = self.host_name.clone();
                self._action_task = Some(cx.spawn(async move |this, cx| {
                    let result = match remote {
                        Some(remote) => {
                            let task = cx.update(|cx| {
                                remote.read(cx).manage(Command::SetEnabled(false), cx)
                            });
                            outcome_unit(task.await)
                        }
                        None => cx
                            .update(|cx| devices::local(cx, Command::SetEnabled(false)))
                            .await
                            .map(|_| ()),
                    };
                    _ = this.update(cx, |this, cx| {
                        this.busy = false;
                        match result {
                            Ok(()) => {
                                this.feedback = Some((
                                    format!("Remote access turned off on {host_name}"),
                                    false,
                                ));
                            }
                            Err(err) => this.feedback = Some((err.to_string(), true)),
                        }
                        cx.notify();
                    });
                }));
            }
            DangerAction::Revoke {
                endpoint,
                name,
                is_self,
            } => {
                let host = self.active_host(cx);
                self._action_task = Some(cx.spawn(async move |this, cx| {
                    let forget = host.as_ref().filter(|_| is_self).map(|h| h.id.clone());
                    let cmd = Command::Revoke { endpoint };
                    let result = match host {
                        Some(host) => {
                            let task = cx.update(|cx| host.remote.read(cx).manage(cmd, cx));
                            outcome_unit(task.await)
                        }
                        None => cx.update(|cx| devices::local(cx, cmd)).await.map(|_| ()),
                    };
                    if result.is_ok()
                        && let Some(id) = forget
                    {
                        cx.update(|cx| remote::forget_saved_host(&id, cx));
                    }
                    _ = this.update(cx, |this, cx| {
                        this.busy = false;
                        match result {
                            Ok(()) => {
                                let msg = format!("Revoked {name}");
                                Activity::global(cx)
                                    .update(cx, |a, cx| a.say(msg.clone(), false, cx));
                                this.feedback = Some((msg, false));
                            }
                            Err(err) => this.feedback = Some((err.to_string(), true)),
                        }
                        cx.notify();
                    });
                }));
            }
            DangerAction::Host { target, action } => {
                let is_update = matches!(action, HostAction::Install { .. });
                self.restarting = RestartPhase::Requested;
                self.feedback = Some((
                    if is_update {
                        format!("Updating {}…", self.host_name)
                    } else {
                        format!("Restarting {}…", self.host_name)
                    },
                    false,
                ));
                let host_name = self.host_name.clone();
                let is_remote = !self.scope.id().is_local();
                let done = target.confirm(cx, action);
                self._action_task = Some(cx.spawn(async move |this, cx| {
                    let result = done.await;
                    _ = this.update(cx, |this, cx| {
                        this.busy = false;
                        match result {
                            WriteOutcome::Confirmed(()) => {
                                this.update_status = None;
                                if is_remote {
                                    let msg = if is_update {
                                        format!("Updating {host_name} — reconnecting when systemd returns")
                                    } else {
                                        format!("Restarting {host_name} — reconnecting automatically")
                                    };
                                    this.feedback = Some((msg, false));
                                } else {
                                    this.restarting = RestartPhase::Idle;
                                    this.feedback = Some(("Host restart requested".into(), false));
                                }
                            }
                            WriteOutcome::Refused(Error::Cancelled) => {
                                this.restarting = RestartPhase::Idle;
                                this.feedback = Some(("Host action cancelled".into(), false));
                            }
                            WriteOutcome::Refused(err) => {
                                this.restarting = RestartPhase::Idle;
                                this.feedback = Some((err.to_string(), true));
                            }
                            WriteOutcome::Unknown => {
                                this.update_status = None;
                                this.feedback = Some((
                                    format!(
                                        "{host_name} disconnected before confirming — reconnecting automatically"
                                    ),
                                    false,
                                ));
                            }
                        }
                        cx.notify();
                    });
                }));
            }
        }
        cx.notify();
    }

    fn open_danger(&self, action: DangerAction, window: &mut Window, cx: &mut Context<Self>) {
        let host_name = self.host_name.clone();
        let is_remote = !self.scope.id().is_local();
        let page = cx.weak_entity();
        open_danger_sheet(action, host_name, is_remote, page, window, cx);
    }

    fn open_add_server(&self, window: &mut Window, cx: &mut Context<Self>) {
        let scope = self.scope.clone();
        let host_name = self.host_name.clone();
        let relays = self.relays(cx);
        let page = cx.weak_entity();
        open_add_server_sheet(scope, host_name, relays, Some(page), window, cx);
    }

    fn open_net_check(&self, window: &mut Window, cx: &mut Context<Self>) {
        let scope = self.scope.clone();
        let host_name = self.host_name.clone();
        let page = cx.weak_entity();
        open_net_check_for(scope, host_name, Some(page), window, cx);
    }

    fn copy_host_key(&mut self, key: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(key));
        self.key_copied = true;
        self._copied_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            _ = this.update(cx, |this, cx| {
                this.key_copied = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn merged_latencies(&self, cx: &App) -> BTreeMap<String, Option<u32>> {
        let mut map = client_network(cx).relay_latencies;
        if let Some(info) = &self.info {
            for (url, ms) in &info.network.relay_latencies {
                map.entry(url.clone()).or_insert(*ms);
            }
        }
        map
    }
}

impl Render for RemotePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let active = self.active_host(cx);
        let is_remote = active.is_some();
        let devices = self.devices(cx);
        let enabled = devices.as_ref().map(|d| d.enabled).unwrap_or_else(|| {
            active
                .as_ref()
                .is_some_and(|h| h.state == LinkState::Online)
        });
        let relays = self.relays(cx);
        let latencies = self.merged_latencies(cx);
        let can_write = self.can_write(cx);
        let host_id = self.host_id(cx);
        let host_version = self
            .info
            .as_ref()
            .map(|i| i.version.clone())
            .filter(|v| !v.is_empty())
            .or_else(|| self.update_status.as_ref().map(|(_, s)| s.version.clone()))
            .unwrap_or_else(|| Version::current().build);

        let header_action: Option<AnyElement> = if let Some(host) = &active {
            let meta = host.chip_meta();
            let chip_text = format!("{} · {meta}", host.name);
            Some(
                ui::signal_pill(
                    "settings.remote.scopeChip",
                    host.signal(),
                    chip_text.clone(),
                    cx,
                )
                .test_support()
                .aria_label(chip_text)
                .into_any_element(),
            )
        } else {
            Some(
                primary(
                    "settings.remote.setup",
                    if enabled {
                        "Review remote setup…"
                    } else {
                        "Set up remote…"
                    },
                    true,
                    cx,
                    |_, w, cx| {
                        remote::open_setup(w, cx);
                    },
                )
                .into_any_element(),
            )
        };

        let about = if is_remote {
            format!(
                "Editing {} from {}. Every paired client has full equal access.",
                self.host_name,
                default_device_name()
            )
        } else {
            "Reach this computer from your other devices while agents and secrets stay here.".into()
        };

        // 1. Access status & toggle card
        let (access_signal, access_label) = match active.as_ref().map(|h| &h.state) {
            Some(LinkState::Online) => (Signal::Ready, "On"),
            Some(LinkState::Connecting) => (Signal::Pulse, "Connecting…"),
            Some(LinkState::Reconnecting) => (Signal::Wait, "Reconnecting…"),
            Some(LinkState::Down) => (Signal::Fail, "Down"),
            Some(LinkState::Refused(Access::Revoked)) => (Signal::Fail, "Revoked"),
            Some(LinkState::Refused(Access::Off)) => (Signal::Neutral, "Off"),
            Some(LinkState::Refused(Access::Unknown)) => (Signal::Fail, "Not paired"),
            Some(LinkState::Incompatible { .. }) => (Signal::Fail, "Version mismatch"),
            None if enabled => (Signal::Ready, "On"),
            None => (Signal::Neutral, "Off"),
        };
        let remote_switch = ui::page::toggle_when(
            "settings.remote.toggle",
            enabled,
            can_write,
            "Remote access",
            window,
            cx,
            move |this, window, cx| {
                if !this.can_write(cx) {
                    return;
                }
                if enabled {
                    this.open_danger(DangerAction::TurnOff, window, cx);
                } else if this.scope.id().is_local() {
                    this.set_enabled_local(true, cx);
                }
            },
        );
        let mut access_rows: Vec<AnyElement> = vec![
            item(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(space::SM)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("Remote access on {}", self.host_name)),
                    )
                    .child(
                        ui::signal_pill("settings.remote.status", access_signal, access_label, cx)
                            .test_support()
                            .aria_label(access_label),
                    ),
                Some(
                    if cfg!(target_os = "linux") {
                        "Windowless host process under `systemd --user`."
                    } else {
                        "Paired devices connect while Detached runs here."
                    }
                    .into(),
                ),
                cx,
            )
            .child(remote_switch)
            .into_any_element(),
        ];
        if self.scope.id().is_local()
            && let Some(enabled) = self.start_at_login
        {
            let login_switch = ui::page::toggle_when(
                "settings.remote.startAtLogin",
                enabled,
                !self.busy,
                "Start at login",
                window,
                cx,
                |this, _, cx| this.toggle_start_at_login(cx),
            );
            access_rows.push(
                item(
                    "Start at login",
                    Some(
                        if cfg!(target_os = "macos") {
                            "Launch a windowless host at your next Mac login. To start it now, quit Detached and run detached-cli host start."
                        } else {
                            "Also enables linger (`loginctl enable-linger`) so Detached runs after reboot without a graphical login."
                        }.into(),
                    ),
                    cx,
                )
                .child(login_switch)
                .into_any_element(),
            );
        }
        let access_card = card(None, None, access_rows, cx);

        // 2. Host identity + Connection now (side by side)
        let fp_text = host_id
            .as_deref()
            .map(|id| fingerprint_for(id).join(" · "))
            .unwrap_or_else(|| "key unavailable".into());
        let short_key = host_id
            .as_deref()
            .map(short_id)
            .unwrap_or_else(|| "pending".into());
        let copy_label = if self.key_copied {
            "Copied"
        } else {
            "Copy key"
        };
        let copy_key_id = host_id.clone();
        let fp_tip = fp_text.clone();
        let local_net = client_network(cx);
        let host_net = self.info.as_ref().map(|i| &i.network);
        let (path_signal, path_text, why_text) =
            describe_path(active.as_ref(), &local_net, host_net, cx);
        let why_label = if self.why_open { "Hide" } else { "Why?" };
        let host_grid = if !enabled && !is_remote {
            let id_row = item(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(space::SM)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.host_name.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(format!("v{host_version}")),
                    )
                    .child(
                        div()
                            .id("settings.remote.hostFingerprint")
                            .test_support()
                            .aria_label(fp_text.clone())
                            .tooltip(move |window, cx| {
                                Tooltip::new(fp_tip.clone()).build(window, cx)
                            })
                            .min_w_0()
                            .truncate()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(fp_text),
                    ),
                None,
                cx,
            )
            .id("settings.remote.identity")
            .test_support()
            .child({
                let no_key = copy_key_id.is_none();
                ui::disabled(
                    ui::quiet_button("settings.remote.copyKey", copy_label, cx)
                        .justify_center()
                        .min_w(ui::theme::remote::copy_key_min())
                        .role(Role::Button)
                        .aria_label(copy_label)
                        .when(no_key, |b| b.opacity(0.5))
                        .on_hint_click(cx.listener(move |this, _, _, cx| {
                            if let Some(key) = &copy_key_id {
                                this.copy_host_key(key.clone(), cx);
                            }
                        })),
                    no_key,
                )
                .test_support()
            });
            let conn_row = div()
                .id("settings.remote.connection")
                .test_support()
                .flex()
                .flex_col()
                .child(
                    item(
                        div()
                            .id("settings.remote.path")
                            .test_support()
                            .aria_label(path_text.clone())
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap(space::SM)
                            .text_size(text::small())
                            .text_color(t.fg)
                            .child(ui::signal_dot(path_signal, cx))
                            .child(div().min_w_0().truncate().child(path_text)),
                        None,
                        cx,
                    )
                    .child(
                        ui::quiet_button("settings.remote.whyToggle", why_label, cx)
                            .justify_center()
                            .min_w(ui::theme::remote::why_min())
                            .test_support()
                            .role(Role::Button)
                            .aria_label(why_label)
                            .on_hint_click(cx.listener(|this, _, _, cx| {
                                this.why_open = !this.why_open;
                                cx.notify();
                            })),
                    )
                    .child(button(
                        "settings.remote.testNetwork",
                        "Test network…",
                        true,
                        cx,
                        |this, w, cx| this.open_net_check(w, cx),
                    )),
                )
                .when(self.why_open, |d| {
                    d.child(
                        div().px(space::LG).pb(space::SM).child(
                            ui::card_inset(div(), cx)
                                .id("settings.remote.whyBox")
                                .test_support()
                                .aria_label(why_text.clone())
                                .p(space::MD)
                                .text_size(text::label())
                                .text_color(t.muted)
                                .child(why_text),
                        ),
                    )
                });
            card(
                None,
                None,
                [id_row.into_any_element(), conn_row.into_any_element()],
                cx,
            )
        } else {
            let identity_box = ui::card(div(), cx)
                .id("settings.remote.identity")
                .test_support()
                .flex_1()
                .min_w_0()
                .p(space::MD)
                .flex()
                .flex_col()
                .gap(space::SM)
                .child(section_label("Host identity", cx))
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .justify_between()
                        .gap(space::SM)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(text::body())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.fg)
                                .child(self.host_name.clone()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .font_family(mono(cx))
                                .text_size(text::label())
                                .text_color(t.muted)
                                .child(format!("v{host_version}")),
                        ),
                )
                .child(
                    ui::card_inset(div(), cx)
                        .px(space::MD)
                        .py(space::XS)
                        .flex()
                        .min_w_0()
                        .items_center()
                        .justify_between()
                        .gap(space::SM)
                        .child(
                            div()
                                .id("settings.remote.hostFingerprint")
                                .test_support()
                                .aria_label(fp_text.clone())
                                .tooltip(move |window, cx| {
                                    Tooltip::new(fp_tip.clone()).build(window, cx)
                                })
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(mono(cx))
                                .text_size(text::label())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.fg)
                                .child(fp_text),
                        )
                        .child({
                            let no_key = copy_key_id.is_none();
                            ui::disabled(
                                ui::quiet_button("settings.remote.copyKey", copy_label, cx)
                                    .justify_center()
                                    .min_w(ui::theme::remote::copy_key_min())
                                    .role(Role::Button)
                                    .aria_label(copy_label)
                                    .when(no_key, |b| b.opacity(0.5))
                                    .on_hint_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(key) = &copy_key_id {
                                            this.copy_host_key(key.clone(), cx);
                                        }
                                    })),
                                no_key,
                            )
                            .test_support()
                        }),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_family(mono(cx))
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(format!("iroh endpoint ed25519 · {short_key}")),
                );

            let connection_box = ui::card(div(), cx)
                .id("settings.remote.connection")
                .test_support()
                .flex_1()
                .min_w_0()
                .p(space::MD)
                .flex()
                .flex_col()
                .gap(space::SM)
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .justify_between()
                        .gap(space::SM)
                        .child(section_label("Connection now", cx))
                        .child(button(
                            "settings.remote.testNetwork",
                            "Test network…",
                            true,
                            cx,
                            |this, w, cx| this.open_net_check(w, cx),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .justify_between()
                        .gap(space::SM)
                        .child(
                            div()
                                .id("settings.remote.path")
                                .test_support()
                                .aria_label(path_text.clone())
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(space::SM)
                                .text_size(text::body())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.fg)
                                .child(ui::signal_dot(path_signal, cx))
                                .child(div().flex_1().min_w_0().truncate().child(path_text)),
                        )
                        .child(
                            ui::quiet_button("settings.remote.whyToggle", why_label, cx)
                                .justify_center()
                                .min_w(ui::theme::remote::why_min())
                                .test_support()
                                .role(Role::Button)
                                .aria_label(why_label)
                                .on_hint_click(cx.listener(|this, _, _, cx| {
                                    this.why_open = !this.why_open;
                                    cx.notify();
                                })),
                        ),
                )
                .when(self.why_open, |d| {
                    d.child(
                        ui::card_inset(div(), cx)
                            .id("settings.remote.whyBox")
                            .test_support()
                            .aria_label(why_text.clone())
                            .p(space::MD)
                            .flex()
                            .flex_col()
                            .gap(space::XS)
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(why_text),
                    )
                });

            div()
                .flex()
                .min_w_0()
                .gap(space::MD)
                .items_stretch()
                .child(identity_box)
                .child(connection_box)
        };

        // 3. Relays list card
        let active_relay_count = relays.owned.len() + usize::from(relays.public);
        let live_relay = active.as_ref().and_then(|host| {
            let path = live_path(&host.id, cx)?;
            if host.state == LinkState::Online && path.kind == PathKind::Relayed {
                live_route(&host.id, cx).filter(|route| route.parse::<RelayUrl>().is_ok())
            } else {
                None
            }
        });
        let paired_count = devices.as_ref().map_or(0, |d| d.paired.len());
        let mut relay_rows: Vec<AnyElement> = Vec::new();
        for (i, owned) in relays.owned.iter().enumerate() {
            let url_str = owned.url.to_string();
            let host = relay_display_name(&url_str);
            let fp = fingerprint_for(&owned.id.to_string()).join(" · ");
            let used = live_relay.as_deref() == Some(url_str.as_str());
            let measured = match latencies.get(&url_str) {
                Some(Some(ms)) => format!("Reachable · {ms} ms"),
                Some(None) => "Unreachable in the last check".into(),
                None => "Not measured".into(),
            };
            let live = if used { " · Current connection" } else { "" };
            let detail = format!(
                "{fp} · Configured · {measured}{live} · {paired_count} device{} allowed",
                if paired_count == 1 { "" } else { "s" }
            );
            let remove_url = owned.url.clone();
            let remove_name = host.clone();
            let host_tip = host.clone();
            let next_relays = Relays {
                public: relays.public,
                owned: relays
                    .owned
                    .iter()
                    .filter(|r| r.url != remove_url)
                    .cloned()
                    .collect(),
            };
            relay_rows.push(
                item(
                    div()
                        .id(("settings.remote.relay.owned", i))
                        .test_support()
                        .aria_label(format!("{host} · {detail}"))
                        .tooltip(move |window, cx| Tooltip::new(host_tip.clone()).build(window, cx))
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(space::SM)
                        .child(ui::signal_dot(
                            if used { Signal::Ready } else { Signal::Neutral },
                            cx,
                        ))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_family(mono(cx))
                                .text_size(text::small())
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(host),
                        ),
                    Some(detail.into()),
                    cx,
                )
                .child(button(
                    ("settings.remote.relay.remove", i),
                    "Remove",
                    can_write,
                    cx,
                    move |this, _, cx| {
                        this.save_relays(
                            next_relays.clone(),
                            format!("Removed {remove_name} from relay list"),
                            cx,
                        );
                    },
                ))
                .into_any_element(),
            );
        }

        let pub_ms = fastest_public_ms(&relays, &latencies);
        let public_in_use = relays.public
            && live_relay
                .as_deref()
                .is_some_and(|url| !relays.owned.iter().any(|r| r.url.as_str() == url));
        let pub_detail = if !relays.public {
            "Off · switch on for public n0 relays".into()
        } else {
            let live = if public_in_use {
                " · Current connection"
            } else {
                ""
            };
            match pub_ms {
                Some(ms) => format!("Enabled · Reachable · {ms} ms{live}"),
                None => format!("Enabled · No reachable public relay measured{live}"),
            }
        };
        let toggled_relays = Relays {
            public: !relays.public,
            owned: relays.owned.clone(),
        };
        let pub_switch = ui::page::toggle_when(
            "settings.remote.relay.publicSwitch",
            relays.public,
            can_write,
            "Public relays (n0)",
            window,
            cx,
            move |this, _, cx| {
                let msg = if toggled_relays.public {
                    "Public relays (n0) turned on"
                } else {
                    "Public relays (n0) turned off"
                };
                this.save_relays(toggled_relays.clone(), msg.into(), cx);
            },
        );
        relay_rows.push(
            item(
                div()
                    .id("settings.remote.relay.public")
                    .test_support()
                    .aria_label(format!("Public relays (n0) · {pub_detail}"))
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .child(ui::signal_dot(
                        if public_in_use {
                            Signal::Ready
                        } else {
                            Signal::Neutral
                        },
                        cx,
                    ))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Public relays (n0)"),
                    ),
                Some(pub_detail.into()),
                cx,
            )
            .child(pub_switch)
            .into_any_element(),
        );

        let relay_footer = (active_relay_count == 0).then(|| {
            "All relays are off — direct links only (same network or public IP). Turn Public relays on or add a server for anywhere access.".into()
        });
        if self.relay_changed {
            relay_rows.push(
                item(
                    labeled(
                        "settings.remote.relayWarning",
                        "Offline devices keep the previous relay list until they reconnect. If you removed an old server, they may need a direct reconnect or a fresh invitation.",
                    )
                    .text_size(text::small())
                    .text_color(t.warning),
                    None,
                    cx,
                )
                .into_any_element(),
            );
        }
        let relay_header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .px(space::XXS)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Relays"))
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(format!("{active_relay_count} configured")),
                    ),
            )
            .child(button(
                "settings.remote.addServer",
                "Add server…",
                can_write,
                cx,
                |this, w, cx| this.open_add_server(w, cx),
            ));
        if let Some(route) = &live_relay {
            relay_rows.insert(
                0,
                item(
                    format!("Current connection via {}", relay_display_name(route)),
                    None,
                    cx,
                )
                .into_any_element(),
            );
        }
        if latencies.is_empty() {
            relay_rows.push(
                item("Relay availability has not been measured", None, cx)
                    .child(button(
                        "settings.remote.relay.checkNetwork",
                        "Test network",
                        true,
                        cx,
                        |this, window, cx| this.open_net_check(window, cx),
                    ))
                    .into_any_element(),
            );
        }
        let relays_section = div()
            .id("settings.remote.relays")
            .test_support()
            .flex()
            .flex_col()
            .child(relay_header)
            .child(card(None, relay_footer, relay_rows, cx));

        // 4. Paired devices section
        let my_id = client_id(cx);
        let now = crate::util::now();
        let mut device_rows: Vec<AnyElement> = Vec::new();
        if let Some(devices) = &devices {
            for (i, knock) in devices.pending.iter().enumerate() {
                let fp = fingerprint_for(&knock.endpoint).join(" · ");
                let knock_clone = knock.clone();
                device_rows.push(
                    item(
                        div()
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap(space::SM)
                            .child(ui::signal_dot(Signal::Wait, cx))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(knock.name.clone()),
                            )
                            .child(ui::signal_pill(
                                ("settings.remote.pending.status", i),
                                Signal::Wait,
                                "Knocking",
                                cx,
                            )),
                        Some(format!("{fp} · awaiting approval").into()),
                        cx,
                    )
                    .child(primary(
                        ("settings.remote.pending.review", i),
                        "Review…",
                        can_write,
                        cx,
                        move |this, w, cx| {
                            crate::remote::pair::open_confirm(
                                this.invite_target(cx),
                                knock_clone.clone(),
                                w,
                                cx,
                            );
                        },
                    ))
                    .into_any_element(),
                );
            }
            for (i, (endpoint, name)) in devices.paired.iter().enumerate() {
                let is_self = is_remote && my_id.as_deref() == Some(endpoint.as_str());
                let is_online = is_self
                    && active
                        .as_ref()
                        .is_some_and(|h| h.state == LinkState::Online)
                    || devices.online.contains(endpoint);
                let fp = fingerprint_for(endpoint).join(" · ");
                let seen = if is_online {
                    "active now".to_owned()
                } else if let Some(ts) = devices.last_seen.get(endpoint) {
                    format!("last seen {}", crate::util::ago_text(*ts, now))
                } else {
                    "paired".to_owned()
                };
                let path_part = if is_self {
                    active.as_ref().and_then(|h| self_path_meta(h, cx))
                } else {
                    None
                };
                let meta = match path_part {
                    Some(p) => format!("{fp} · {seen} · {p}"),
                    None => format!("{fp} · {seen}"),
                };
                let revoke_ep = endpoint.clone();
                let revoke_name = name.clone();
                let row_head = div()
                    .id(("settings.remote.device", i))
                    .test_support()
                    .aria_label(format!("{name} · {meta}"))
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(space::SM)
                    .child(ui::signal_dot(
                        if is_online {
                            Signal::Ready
                        } else {
                            Signal::Neutral
                        },
                        cx,
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name.clone()),
                    )
                    .when(is_self, |d| {
                        d.child(
                            ui::signal_pill(
                                ("settings.remote.device.thisDevice", i),
                                Signal::Neutral,
                                "This device",
                                cx,
                            )
                            .test_support()
                            .aria_label("This device"),
                        )
                    });
                let revoke_btn = if is_self {
                    ui::page::danger_when(
                        ("settings.remote.device.revoke", i),
                        "Revoke",
                        can_write,
                        cx,
                        move |this, w, cx| {
                            if this.can_write(cx) {
                                this.open_danger(
                                    DangerAction::Revoke {
                                        endpoint: revoke_ep.clone(),
                                        name: revoke_name.clone(),
                                        is_self: true,
                                    },
                                    w,
                                    cx,
                                );
                            }
                        },
                    )
                } else {
                    button(
                        ("settings.remote.device.revoke", i),
                        "Revoke",
                        can_write,
                        cx,
                        move |this, w, cx| {
                            this.open_danger(
                                DangerAction::Revoke {
                                    endpoint: revoke_ep.clone(),
                                    name: revoke_name.clone(),
                                    is_self: false,
                                },
                                w,
                                cx,
                            );
                        },
                    )
                };
                device_rows.push(
                    item(row_head, Some(meta.into()), cx)
                        .child(revoke_btn)
                        .into_any_element(),
                );
            }
        }
        if device_rows.is_empty() {
            device_rows.push(
                item(
                    labeled(
                        "settings.remote.devices.empty",
                        "No paired devices yet. Invite a device or run detached-cli pair on the host.",
                    )
                    .text_size(text::small())
                    .text_color(t.muted),
                    None,
                    cx,
                )
                .into_any_element(),
            );
        }
        let devices_header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .px(space::XXS)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("Paired devices · {paired_count}")),
            )
            .child(primary(
                "settings.remote.invite",
                "Invite device",
                enabled && can_write,
                cx,
                |this, w, cx| {
                    crate::remote::pair::open_invite_for(this.invite_target(cx), w, cx);
                },
            ));
        let devices_section = div()
            .id("settings.remote.devices")
            .test_support()
            .flex()
            .flex_col()
            .child(devices_header)
            .child(card(None, None, device_rows, cx));

        // 5. Recovery on host TTY (collapsed behind a disclosure row)
        let tty_head = ui::pressable("settings.remote.tty")
            .test_support()
            .role(Role::Button)
            .aria_expanded(self.tty_open)
            .aria_label("Recovery on host TTY")
            .flex()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .min_h(ui::theme::settings::ROW_MIN_H)
            .px(space::LG)
            .py(space::SM)
            .on_hint_click(cx.listener(|this, _, _, cx| {
                this.tty_open = !this.tty_open;
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .child(ui::tree::chevron(self.tty_open))
                    .child(section_label("Recovery on host TTY", cx)),
            )
            .child(
                div()
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child("Works without any paired device"),
            );
        let tty_card = ui::card(div(), cx)
            .flex()
            .flex_col()
            .child(tty_head)
            .when(self.tty_open, |d| {
                d.child(
                    div().px(space::LG).pb(space::MD).child(
                        ui::card_inset(div(), cx)
                            .id("settings.remote.tty.commands")
                            .test_support()
                            .aria_label("detached-cli devices · detached-cli pair · detached-cli revoke <device> · detached-cli remote on")
                            .px(space::MD)
                            .py(space::SM)
                            .flex()
                            .flex_wrap()
                            .gap(space::MD)
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.fg)
                            .child("detached-cli devices")
                            .child(div().text_color(t.muted).child("·"))
                            .child("detached-cli pair")
                            .child(div().text_color(t.muted).child("·"))
                            .child("detached-cli revoke <device>")
                            .child(div().text_color(t.muted).child("·"))
                            .child("detached-cli remote on"),
                    ),
                )
            });

        // 6. Host actions (Update, Restart, Turn remote off)
        let host_service = is_remote || update::serving_host(cx);
        let mut action_rows: Vec<AnyElement> = Vec::new();
        if host_service {
            let status = self.update_status.as_ref().map(|(_, s)| s);
            let offer = status
                .and_then(|s| s.offer.as_ref().ok()?.as_ref())
                .cloned();
            let update_detail = match (status, self.update_busy) {
                (_, true) => "Checking signed release feed…".into(),
                (Some(s), false) => match &s.offer {
                    Ok(Some(v)) => format!(
                        "Installs Detached {v} on {} and restarts detached.service under systemd.",
                        self.host_name
                    ),
                    Ok(None) => format!("{} is up to date (v{}).", self.host_name, s.version),
                    Err(e) => e.clone(),
                },
                (None, false) => format!(
                    "Installs updates on {} and restarts detached.service under systemd.",
                    self.host_name
                ),
            };
            let update_target = self.update_status.as_ref().map(|(t, _)| t.clone());
            let mut update_row = item(
                div()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Update host"))
                    .when_some(offer.clone(), |d, v| {
                        d.child(ui::signal_pill(
                            "settings.remote.update.pill",
                            Signal::Ready,
                            format!("{v} available"),
                            cx,
                        ))
                    }),
                Some(update_detail.clone().into()),
                cx,
            )
            .id("settings.remote.updateStatus")
            .test_support()
            .aria_description(update_detail);
            if let (Some(target), Some(version)) = (update_target.clone(), offer) {
                update_row = update_row.child(button(
                    "settings.remote.update",
                    "Update host…",
                    can_write && !self.update_busy,
                    cx,
                    move |this, w, cx| {
                        this.open_danger(
                            DangerAction::Host {
                                target: target.clone(),
                                action: HostAction::Install {
                                    version: version.clone(),
                                },
                            },
                            w,
                            cx,
                        );
                    },
                ));
            }
            update_row = update_row.child(button(
                "settings.remote.checkUpdate",
                "Check",
                can_write && !self.update_busy,
                cx,
                |this, _, cx| this.check_update(cx),
            ));
            action_rows.push(update_row.into_any_element());

            let restart_detail = if is_remote {
                format!(
                    "Restarts `detached.service` on {}. Cuts {} off until systemd brings it back.",
                    self.host_name,
                    this_device_label()
                )
            } else {
                "Restarts `detached.service` and closes active turns and host terminal tabs.".into()
            };
            action_rows.push(
                item(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Restart host"),
                    Some(restart_detail.into()),
                    cx,
                )
                .child(button(
                    "settings.remote.restart",
                    "Restart host…",
                    can_write && update_target.is_some(),
                    cx,
                    move |this, w, cx| {
                        if let Some(target) = &update_target {
                            this.open_danger(
                                DangerAction::Host {
                                    target: target.clone(),
                                    action: HostAction::Restart,
                                },
                                w,
                                cx,
                            );
                        }
                    },
                ))
                .into_any_element(),
            );
        }
        if enabled {
            let off_detail = if is_remote {
                format!(
                    "Stops remote listeners on {}. Cuts {} off until re-enabled at home.",
                    self.host_name,
                    this_device_label()
                )
            } else {
                "Stops remote listeners on this host and disconnects paired devices.".into()
            };
            action_rows.push(
                item(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Turn remote off"),
                    Some(off_detail.into()),
                    cx,
                )
                .child(ui::page::danger_when(
                    "settings.remote.off",
                    "Turn remote off…",
                    can_write,
                    cx,
                    |this, w, cx| {
                        if this.can_write(cx) {
                            this.open_danger(DangerAction::TurnOff, w, cx);
                        }
                    },
                ))
                .into_any_element(),
            );
        }
        let actions_card = (!action_rows.is_empty()).then(|| {
            div()
                .id("settings.remote.actions")
                .test_support()
                .child(card(Some("Host actions"), None, action_rows, cx))
        });

        let feedback_el = self.feedback.as_ref().map(|(msg, is_err)| {
            labeled("settings.remote.feedback", msg.clone())
                .text_size(text::small())
                .text_color(if *is_err { t.error } else { t.muted })
        });

        layout("settings.remote", "Remote", about, header_action, cx)
            .child(access_card)
            .child(host_grid)
            .child(relays_section)
            .child(devices_section)
            .child(tty_card)
            .children(actions_card)
            .children(feedback_el)
    }
}

#[derive(Clone)]
enum DangerAction {
    TurnOff,
    Revoke {
        endpoint: String,
        name: String,
        is_self: bool,
    },
    Host {
        target: HostUpdateTarget,
        action: HostAction,
    },
}

fn open_danger_sheet(
    action: DangerAction,
    host_name: String,
    is_remote: bool,
    page: WeakEntity<RemotePage>,
    window: &mut Window,
    cx: &mut App,
) {
    let this_dev = default_device_name();
    let (signal, title, lead, detail, confirm_label, is_destructive): (
        Signal,
        String,
        String,
        String,
        &'static str,
        bool,
    ) = match &action {
        DangerAction::TurnOff => (
            Signal::Fail,
            format!("Turn remote off on {host_name}?"),
            if is_remote {
                format!(
                    "This stops remote connections immediately and cuts {this_dev} off right now."
                )
            } else {
                "This stops remote listeners immediately and disconnects all paired devices.".into()
            },
            "You will need the home window or host TTY (detached-cli remote on) to turn remote back on.".into(),
            "Turn remote off",
            true,
        ),
        DangerAction::Revoke {
            endpoint,
            name,
            is_self,
        } => {
            let fp = fingerprint_for(endpoint).join(" · ");
            if *is_self {
                (
                    Signal::Fail,
                    format!("Revoke {name} (this device)?"),
                    format!(
                        "Revoking this device cuts {name} off immediately and drops this workspace to the revoked state."
                    ),
                    format!(
                        "Key ({fp}) will be rejected. You will need a new invitation from another paired device or detached-cli pair on {host_name} to reconnect."
                    ),
                    "Revoke this device",
                    true,
                )
            } else {
                (
                    Signal::Wait,
                    format!("Revoke {name}?"),
                    format!(
                        "Closes active links from {name} immediately and removes its key ({fp}) from {host_name} and its relay allowlists."
                    ),
                    "Broadcasts revocation to every paired device. Recovery on the host TTY (detached-cli) always remains available.".into(),
                    "Revoke device",
                    true,
                )
            }
        }
        DangerAction::Host {
            action: HostAction::Install { version },
            ..
        } => (
            Signal::Wait,
            format!("Update {host_name} to Detached {version}?"),
            if is_remote {
                format!(
                    "Installing {version} restarts detached.service and cuts {this_dev} off until systemd brings {host_name} back."
                )
            } else {
                format!("Installing {version} closes this window and restarts detached.service.")
            },
            "Active turns and host terminal sessions end. This device will reconnect automatically once the host returns.".into(),
            "Update & restart host",
            false,
        ),
        DangerAction::Host {
            action: HostAction::Restart,
            ..
        } => (
            Signal::Wait,
            format!("Restart {host_name}?"),
            if is_remote {
                format!(
                    "Restarting detached.service cuts {this_dev} off until systemd starts {host_name} again."
                )
            } else {
                "Restarting detached.service closes this window and ends active turns and host terminal sessions.".into()
            },
            "Unfinished turns stop and open host terminal tabs close on process restart.".into(),
            "Restart host",
            false,
        ),
    };

    let header_title = title.clone();
    let footer_action = action.clone();
    let footer_page = page.clone();
    let layer = Layer::new(DANGER_ID, title, Kind::sheet(DANGER_WIDTH), move |_, cx| {
        let t = theme(cx);
        div()
            .id("remote.danger.sheet")
            .test_support()
            .p(space::XL)
            .child(
                ui::card(div(), cx)
                    .p(space::LG)
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .child(
                        div()
                            .id("remote.danger.lead")
                            .test_support()
                            .aria_label(lead.clone())
                            .text_size(text::body())
                            .text_color(t.fg)
                            .child(lead.clone()),
                    )
                    .child(
                        div()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child(detail.clone()),
                    ),
            )
            .into_any_element()
    })
    .footer(move |_, cx| {
        let action = footer_action.clone();
        let page = footer_page.clone();
        let confirm = if is_destructive {
            ui::danger_button("remote.danger.confirm", confirm_label, cx)
        } else {
            ui::primary_button("remote.danger.confirm", confirm_label, cx)
        };
        div()
            .px(space::XL)
            .py(space::LG)
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .child(
                ui::quiet_button("remote.danger.cancel", "Cancel", cx)
                    .test_support()
                    .role(Role::Button)
                    .aria_label("Cancel")
                    .on_hint_click(|_, w, cx| shell::close_overlay(w, cx)),
            )
            .child(
                confirm
                    .test_support()
                    .role(Role::Button)
                    .aria_label(confirm_label)
                    .on_hint_click(move |_, w, cx| {
                        shell::close_overlay(w, cx);
                        _ = page.update(cx, |p, cx| p.run_danger(action.clone(), cx));
                    }),
            )
            .into_any_element()
    })
    .primary(move |w, cx| {
        shell::close_overlay(w, cx);
        _ = page.update(cx, |p, cx| p.run_danger(action.clone(), cx));
    })
    .header(move |_, cx| sheet_header(Some(signal), header_title.clone(), String::new(), None, cx));
    show_single(layer, window, cx);
}

enum AddServerState {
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

struct AddServerSheet {
    scope: Scope,
    host_name: String,
    relays: Relays,
    page: Option<WeakEntity<RemotePage>>,
    input: Entity<InputState>,
    state: AddServerState,
    _task: Option<Task<()>>,
    _sub: Subscription,
}

impl AddServerSheet {
    fn new(
        scope: Scope,
        host_name: String,
        relays: Relays,
        page: Option<WeakEntity<RemotePage>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("dtch-srv-1:your-server.example.dev:…")
        });
        let sub = cx.subscribe(&input, |this, _, e: &InputEvent, cx| match e {
            InputEvent::PressEnter { .. } => this.check(cx),
            InputEvent::Change if !matches!(this.state, AddServerState::Idle) => {
                this.state = AddServerState::Idle;
                cx.notify();
            }
            _ => {}
        });
        Self {
            scope,
            host_name,
            relays,
            page,
            input,
            state: AddServerState::Idle,
            _task: None,
            _sub: sub,
        }
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        let raw = self.input.read(cx).value().to_string();
        let (domain, url, code) = match parse_relay_code(&raw) {
            Ok(parsed) => parsed,
            Err(err) => {
                self.state = AddServerState::Failed(err.to_string());
                cx.notify();
                return;
            }
        };
        self.state = AddServerState::Checking(domain.clone());
        let probe = probe_relay(url.clone(), cx);
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = probe.await;
            _ = this.update(cx, |this, cx| {
                this.state = match result {
                    Ok(probe) => AddServerState::Checked {
                        domain,
                        url,
                        code,
                        probe,
                    },
                    Err(err) => AddServerState::Failed(err.to_string()),
                };
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn enroll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let AddServerState::Checked {
            domain,
            url,
            code,
            probe,
        } = &self.state
        else {
            return;
        };
        let (domain, url, code, probe) = (domain.clone(), url.clone(), code.clone(), probe.clone());
        let mut next = self.relays.clone();
        if !next.owned.iter().any(|r| r.url == url) {
            next.owned.push(OwnedRelay {
                url: url.clone(),
                id: probe.id,
            });
        }
        let Ok(value) = serde_json::to_value(&next) else {
            self.state = AddServerState::Failed("Could not serialize relay settings.".into());
            cx.notify();
            return;
        };
        self.state = AddServerState::Enrolling(domain.clone());
        let scope = self.scope.clone();
        let enroll = scope.enroll_relay(cx, url.to_string(), probe.id.to_string(), code);
        let page = self.page.clone();
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            if let Err(err) = enroll.await {
                _ = this.update_in(cx, |this, _, cx| {
                    this.state = AddServerState::Failed(err.to_string());
                    cx.notify();
                });
                return;
            }
            let save =
                cx.update(|_, cx| scope.edit_settings(cx, SettingsEdit::RemoteRelays(value)));
            let result = match save {
                Ok(task) => task.await,
                Err(_) => return,
            };
            _ = this.update_in(cx, |this, window, cx| match result {
                Ok(_) => {
                    if let Some(page) = &page {
                        _ = page.update(cx, |p, cx| {
                            p.feedback = Some((
                                format!("Added {domain} ({} ms) to relay list", probe.latency_ms),
                                false,
                            ));
                            p.refresh_info(cx);
                            cx.notify();
                        });
                    }
                    shell::close_overlay(window, cx);
                }
                Err(err) => {
                    this.state = AddServerState::Failed(err.to_string());
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }
}

impl Render for AddServerSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let can_add = matches!(self.state, AddServerState::Checked { .. });
        let status: AnyElement = match &self.state {
            AddServerState::Idle => div()
                .text_size(text::small())
                .text_color(t.muted)
                .child("Paste the one-time code printed by detached-server and click Check to verify its four-word fingerprint.")
                .into_any_element(),
            AddServerState::Checking(domain) => div()
                .flex()
                .items_center()
                .gap(space::SM)
                .text_size(text::small())
                .text_color(t.muted)
                .child(ui::signal_dot(Signal::Pulse, cx))
                .child(format!("Checking {domain}…"))
                .into_any_element(),
            AddServerState::Enrolling(domain) => div()
                .flex()
                .items_center()
                .gap(space::SM)
                .text_size(text::small())
                .text_color(t.muted)
                .child(ui::signal_dot(Signal::Pulse, cx))
                .child(format!("Enrolling {} with {domain}…", self.host_name))
                .into_any_element(),
            AddServerState::Checked { domain, probe, .. } => {
                let fp_label = probe.fingerprint.join(" · ");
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
                        "remote.addServer.fingerprint",
                        &probe.fingerprint,
                        &fp_label,
                        cx,
                    ))
                    .child(
                        div()
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(format!(
                                "Closed to strangers: only {} and its paired devices can use this relay.",
                                self.host_name
                            )),
                    )
                    .into_any_element()
            }
            AddServerState::Failed(err) => error_line("remote.addServer.error", err.clone(), cx),
        };

        let body = div()
            .p(space::XL)
            .flex()
            .flex_col()
            .gap(space::LG)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .child(section_label("One-time code from detached-server", cx))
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
                                    .child(ui::input(&self.input, cx).id("remote.addServer.code")),
                            )
                            .child(
                                ui::button("remote.addServer.check", "Check", cx)
                                    .test_support()
                                    .role(Role::Button)
                                    .aria_label("Check")
                                    .on_hint_click(cx.listener(|this, _, _, cx| this.check(cx))),
                            ),
                    ),
            )
            .child(ui::card(div(), cx).p(space::LG).child(status));
        let footer = div()
            .px(space::XL)
            .py(space::LG)
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .child(
                ui::quiet_button("remote.addServer.cancel", "Cancel", cx)
                    .test_support()
                    .role(Role::Button)
                    .aria_label("Cancel")
                    .on_hint_click(|_, w, cx| shell::close_overlay(w, cx)),
            )
            .child(
                ui::disabled(
                    ui::primary_button("remote.addServer.confirm", "Add server", cx)
                        .role(Role::Button)
                        .aria_label("Add server")
                        .when(!can_add, |b| b.opacity(0.5))
                        .on_hint_click(cx.listener(|this, _, w, cx| this.enroll(w, cx))),
                    !can_add,
                )
                .test_support(),
            )
            .into_any_element();
        ui::pinned(body, footer, cx)
            .id("remote.addServer.sheet")
            .test_support()
    }
}

fn open_add_server_sheet(
    scope: Scope,
    host_name: String,
    relays: Relays,
    page: Option<WeakEntity<RemotePage>>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| AddServerSheet::new(scope, host_name.clone(), relays, page, window, cx));
    let body = view.clone();
    let primary_view = view.clone();
    let layer = Layer::new(
        ADD_SERVER_ID,
        "Add a relay server",
        Kind::sheet(SHEET_WIDTH),
        move |_, _| body.clone().into_any_element(),
    )
    .fixed()
    .primary(move |w, cx| primary_view.update(cx, |this, cx| this.enroll(w, cx)))
    .watch(&view)
    .header(move |_, cx| {
        sheet_header(
            None,
            "Add a relay server".into(),
            format!("Pair an own detached-server with {host_name}"),
            None,
            cx,
        )
    });
    show_single(layer, window, cx);
}

#[derive(Clone, Copy)]
enum NetCheckProgress {
    Measuring,
    TryingDirect,
}

struct NetCheckSheet {
    scope: Scope,
    host_name: String,
    page: Option<WeakEntity<RemotePage>>,
    progress: Option<NetCheckProgress>,
    local: Option<NetEndpoint>,
    host: Option<NetEndpoint>,
    direct: Option<String>,
    error: Option<String>,
    _task: Option<Task<()>>,
}

impl NetCheckSheet {
    fn new(
        scope: Scope,
        host_name: String,
        page: Option<WeakEntity<RemotePage>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut sheet = Self {
            scope,
            host_name,
            page,
            progress: None,
            local: None,
            host: None,
            direct: None,
            error: None,
            _task: None,
        };
        sheet.run(cx);
        sheet
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        if self.progress.is_some() {
            return;
        }
        self.progress = Some(NetCheckProgress::Measuring);
        self.error = None;
        self.direct = None;
        let local_scope = self.scope.id().is_local();
        let local = (!local_scope).then(|| {
            let relays = Settings::in_scope(cx, self.scope.id())
                .and_then(|s| s.block::<Relays>(RELAY_BLOCK))
                .unwrap_or_default();
            remote::check_client_network(relays, cx)
        });
        let host = self.scope.check_network(cx);
        self._task = Some(cx.spawn(async move |this, cx| {
            let (local, host) = futures::join!(
                async {
                    match local {
                        Some(check) => Some(check.await),
                        None => None,
                    }
                },
                host,
            );
            let mut errors = Vec::new();
            if let Some(Err(err)) = &local {
                errors.push(format!("This device: {err}"));
            }
            if let Err(err) = &host {
                errors.push(format!("Host: {err}"));
            }
            let direct = this.update(cx, |this, cx| {
                this.host = host.ok();
                this.local = match local {
                    Some(result) => result.ok(),
                    None => this.host.clone(),
                };
                let host = host_for(this.scope.id(), cx)?;
                if host.state == LinkState::Online
                    && live_path(&host.id, cx)
                        .or(host.path)
                        .is_some_and(|p| p.kind == PathKind::Relayed)
                {
                    this.progress = Some(NetCheckProgress::TryingDirect);
                    cx.notify();
                    return Some(remote::try_direct(&host.id, cx));
                }
                None
            });
            let mut tried = None;
            if let Ok(Some(direct)) = direct {
                match direct.await {
                    Ok(line) => tried = Some(line),
                    Err(err) => errors.push(format!("Direct path: {err}")),
                }
            }
            _ = this.update(cx, |this, cx| {
                this.progress = None;
                this.direct = tried;
                this.error = (!errors.is_empty()).then(|| errors.join("\n"));
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for NetCheckSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let active = host_for(self.scope.id(), cx);
        let relays = Settings::in_scope(cx, self.scope.id())
            .and_then(|s| s.block::<Relays>(RELAY_BLOCK))
            .unwrap_or_default();
        let mut latencies = self
            .local
            .as_ref()
            .map(|net| net.relay_latencies.clone())
            .unwrap_or_default();
        if let Some(host_net) = &self.host {
            for (url, ms) in &host_net.relay_latencies {
                let local = latencies.entry(url.clone()).or_default();
                *local = local.or(*ms);
            }
        }
        let public_route = active.as_ref().and_then(|host| {
            let path = live_path(&host.id, cx).or_else(|| host.path.clone())?;
            let url = live_route(&host.id, cx)?;
            (host.state == LinkState::Online
                && path.kind == PathKind::Relayed
                && !relays.owned.iter().any(|relay| relay.url.as_str() == url))
            .then_some((url, path.latency_ms))
        });
        let (verdict_signal, verdict_title, verdict_detail, suggest_relay) =
            network_verdict(active.as_ref(), self.local.as_ref(), self.host.as_ref(), cx);
        let unavailable = (
            "Unavailable",
            Signal::Neutral,
            "Could not measure NAT or UDP",
        );
        let (local_udp, local_sig, local_nat) =
            self.local.as_ref().map_or(unavailable, nat_summary);
        let (host_udp, host_sig, host_nat) = self.host.as_ref().map_or(unavailable, nat_summary);
        let fastest = fastest_relay_url(&relays, &latencies);
        let mut relay_rows: Vec<AnyElement> = Vec::new();
        for (i, owned) in relays.owned.iter().enumerate() {
            let url_str = owned.url.to_string();
            let host = relay_display_name(&url_str);
            let is_fast = fastest.as_deref() == Some(url_str.as_str());
            let ms = match latencies.get(&url_str).and_then(|m| *m) {
                Some(ms) => format!("{ms} ms"),
                None => "not measured".into(),
            };
            let role = if is_fast {
                "fastest measured"
            } else {
                "configured"
            };
            let text_line = format!("{host} · {ms} · {role}");
            relay_rows.push(
                ui::card_inset(div(), cx)
                    .id(("remote.netCheck.relay", i))
                    .test_support()
                    .aria_label(text_line.clone())
                    .px(space::MD)
                    .py(space::SM)
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .child(ui::signal_dot(
                        if is_fast {
                            Signal::Ready
                        } else {
                            Signal::Neutral
                        },
                        cx,
                    ))
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.fg)
                            .child(text_line),
                    )
                    .into_any_element(),
            );
        }
        if relays.public {
            let (text_line, signal) = if let Some((url, rtt)) = public_route {
                let ms = match (latencies.get(&url).copied().flatten(), rtt) {
                    (Some(ms), _) => format!("{ms} ms"),
                    (None, Some(ms)) => format!("{ms} ms link RTT"),
                    (None, None) => "not measured".into(),
                };
                let host = relay_display_name(&url);
                (
                    format!("Public relays (n0) · {host} · {ms} · in use"),
                    Signal::Ready,
                )
            } else if let Some(ms) = fastest_public_ms(&relays, &latencies) {
                let is_fast = fastest
                    .as_ref()
                    .is_some_and(|url| !relays.owned.iter().any(|relay| relay.url.as_str() == url));
                let (role, signal) = if is_fast {
                    ("fastest measured", Signal::Ready)
                } else {
                    ("enabled", Signal::Neutral)
                };
                (format!("Public relays (n0) · {ms} ms · {role}"), signal)
            } else {
                ("Public relays (n0) · not measured".into(), Signal::Neutral)
            };
            relay_rows.push(
                ui::card_inset(div(), cx)
                    .id("remote.netCheck.relay.public")
                    .test_support()
                    .aria_label(text_line.clone())
                    .px(space::MD)
                    .py(space::SM)
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .child(ui::signal_dot(signal, cx))
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.fg)
                            .child(text_line),
                    )
                    .into_any_element(),
            );
        }
        if relay_rows.is_empty() {
            relay_rows.push(
                div()
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child("No relays configured (direct only).")
                    .into_any_element(),
            );
        }

        let body: AnyElement = if let Some(progress) = self.progress {
            let (title, detail) = match progress {
                NetCheckProgress::Measuring => (
                    "Measuring the network…",
                    "Checking UDP, NAT behavior and relay latency.",
                ),
                NetCheckProgress::TryingDirect => (
                    "Trying a direct path…",
                    "Testing direct UDP while the relay carries traffic.",
                ),
            };
            ui::card(div(), cx)
                .id("remote.netCheck.progress")
                .test_support()
                .aria_label(title)
                .p(space::LG)
                .flex()
                .flex_col()
                .gap(space::SM)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::SM)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.fg)
                        .child(ui::signal_dot(Signal::Pulse, cx))
                        .child(title),
                )
                .child(
                    div()
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child(detail),
                )
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap(space::MD)
                .child(
                    ui::card(div(), cx)
                        .id("remote.netCheck.verdict")
                        .test_support()
                        .aria_label(format!("{verdict_title} {verdict_detail}"))
                        .p(space::LG)
                        .flex()
                        .flex_col()
                        .gap(space::XS)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(space::SM)
                                .text_size(text::body())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.fg)
                                .child(ui::signal_dot(verdict_signal, cx))
                                .child(verdict_title),
                        )
                        .child(
                            div()
                                .text_size(text::small())
                                .text_color(t.muted)
                                .child(verdict_detail),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .gap(space::MD)
                        .child(diag_card(
                            "remote.netCheck.local",
                            "This device",
                            default_device_name(),
                            local_udp,
                            local_sig,
                            local_nat,
                            cx,
                        ))
                        .child(diag_card(
                            "remote.netCheck.host",
                            "Host",
                            self.host_name.clone(),
                            host_udp,
                            host_sig,
                            host_nat,
                            cx,
                        )),
                )
                .child(
                    ui::card(div(), cx)
                        .id("remote.netCheck.relays")
                        .test_support()
                        .p(space::LG)
                        .flex()
                        .flex_col()
                        .gap(space::SM)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(section_label("Relay latencies", cx))
                                .child(
                                    div()
                                        .font_family(mono(cx))
                                        .text_size(text::label())
                                        .text_color(t.muted)
                                        .child("TCP 443 · fastest used"),
                                ),
                        )
                        .children(relay_rows),
                )
                .when_some(self.direct.clone(), |d, line| {
                    d.child(
                        div()
                            .id("remote.netCheck.direct")
                            .test_support()
                            .aria_label(line.clone())
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(line),
                    )
                })
                .when_some(self.error.clone(), |d, err| {
                    d.child(error_line("remote.netCheck.error", err, cx))
                })
                .into_any_element()
        };

        let scope = self.scope.clone();
        let host_name = self.host_name.clone();
        let page = self.page.clone();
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
                    .child(
                        ui::disabled(
                            ui::quiet_button("remote.netCheck.rerun", "Run again", cx)
                                .role(Role::Button)
                                .aria_label("Run again")
                                .when(self.progress.is_some(), |b| b.opacity(0.5))
                                .on_hint_click(cx.listener(|this, _, _, cx| this.run(cx))),
                            self.progress.is_some(),
                        )
                        .test_support(),
                    )
                    .when(suggest_relay && self.progress.is_none(), |d| {
                        d.child(
                            ui::button("remote.netCheck.addServer", "Add server…", cx)
                                .test_support()
                                .role(Role::Button)
                                .aria_label("Add server")
                                .on_hint_click(move |_, w, cx| {
                                    let relays = Settings::in_scope(cx, scope.id())
                                        .and_then(|s| s.block::<Relays>(RELAY_BLOCK))
                                        .unwrap_or_default();
                                    open_add_server_sheet(
                                        scope.clone(),
                                        host_name.clone(),
                                        relays,
                                        page.clone(),
                                        w,
                                        cx,
                                    );
                                }),
                        )
                    }),
            )
            .child(
                ui::primary_button("remote.netCheck.close", "Done", cx)
                    .test_support()
                    .role(Role::Button)
                    .aria_label("Done")
                    .on_hint_click(|_, w, cx| shell::close_overlay(w, cx)),
            )
            .into_any_element();
        ui::pinned(div().p(space::XL).child(body), footer, cx)
            .id("remote.netCheck.sheet")
            .test_support()
    }
}

fn open_net_check_for(
    scope: Scope,
    host_name: String,
    page: Option<WeakEntity<RemotePage>>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| NetCheckSheet::new(scope, host_name.clone(), page, cx));
    let body = view.clone();
    let subtitle = format!("{} ↔ {host_name}", default_device_name());
    let layer = Layer::new(
        NET_CHECK_ID,
        "Network check",
        Kind::sheet(px(560.)),
        move |_, _| body.clone().into_any_element(),
    )
    .fixed()
    .watch(&view)
    .header(move |_, cx| sheet_header(None, "Network check".into(), subtitle.clone(), None, cx));
    show_single(layer, window, cx);
}

fn diag_card(
    id: &'static str,
    heading: &'static str,
    name: String,
    udp_label: &'static str,
    udp_signal: Signal,
    nat_text: &'static str,
    cx: &App,
) -> impl IntoElement {
    let t = theme(cx);
    ui::card(div(), cx)
        .id(id)
        .test_support()
        .aria_label(format!("{heading}: {udp_label} · {nat_text}"))
        .flex_1()
        .min_w_0()
        .p(space::LG)
        .flex()
        .flex_col()
        .gap(space::XS)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(space::SM)
                .child(section_label(heading, cx))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::XS)
                        .text_size(text::label())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.fg)
                        .child(ui::signal_dot(udp_signal, cx))
                        .child(udp_label),
                ),
        )
        .child(
            div()
                .text_size(text::small())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.fg)
                .child(name),
        )
        .child(
            div()
                .text_size(text::label())
                .text_color(t.muted)
                .child(nat_text),
        )
}

fn outcome_unit<T>(outcome: WriteOutcome<T>) -> Result<(), Error> {
    match outcome {
        WriteOutcome::Confirmed(_) => Ok(()),
        WriteOutcome::Refused(err) => Err(err),
        WriteOutcome::Unknown => Err(Error::Other(
            "Host disconnected before confirming the change.".into(),
        )),
    }
}

fn self_path_meta(host: &HostView, cx: &App) -> Option<String> {
    if host.state != LinkState::Online {
        return None;
    }
    let path = host.path.as_ref()?;
    match path.kind {
        PathKind::Predicted => Some(match path.latency_ms {
            Some(ms) => format!("direct · predicted · {ms} ms"),
            None => "direct · predicted".into(),
        }),
        PathKind::Direct => Some(match path.latency_ms {
            Some(ms) => format!("direct · {ms} ms"),
            None => "direct".into(),
        }),
        PathKind::Relayed => {
            let via = live_route(&host.id, cx).map(|u| relay_display_name(&u));
            Some(match (via, path.latency_ms) {
                (Some(r), Some(ms)) => format!("relayed via {r} · {ms} ms"),
                (Some(r), None) => format!("relayed via {r}"),
                (None, Some(ms)) => format!("via relay · {ms} ms"),
                (None, None) => "via relay".into(),
            })
        }
    }
}

fn describe_path(
    active: Option<&HostView>,
    local_net: &NetEndpoint,
    host_net: Option<&NetEndpoint>,
    cx: &App,
) -> (Signal, String, String) {
    let Some(host) = active else {
        return (
            Signal::Ready,
            "Local socket · <1 ms".into(),
            "Connected directly on this machine over the local owner socket.".into(),
        );
    };
    if host.state != LinkState::Online {
        return (
            host.signal(),
            host.chip_meta(),
            "Waiting for an active link to measure direct or relayed path.".into(),
        );
    }
    let path = live_path(&host.id, cx).or_else(|| host.path.clone());
    let route = live_route(&host.id, cx).map(|u| relay_display_name(&u));
    match path {
        Some(PathInfo {
            kind: PathKind::Predicted,
            latency_ms,
        }) => {
            let label = match latency_ms {
                Some(ms) => format!("Direct · predicted port · {ms} ms"),
                None => "Direct · predicted port".into(),
            };
            let why = "This network changes the port for each address in a predictable pattern. The link started on a relay and upgraded to direct UDP in the background.";
            (Signal::Ready, label, why.into())
        }
        Some(PathInfo {
            kind: PathKind::Direct,
            latency_ms,
        }) => {
            let label = match latency_ms {
                Some(ms) => format!("Direct UDP · {ms} ms"),
                None => "Direct UDP".into(),
            };
            let why = "Direct peer-to-peer UDP connected cleanly between this device and the host. Traffic is encrypted end to end.";
            (Signal::Ready, label, why.into())
        }
        Some(PathInfo {
            kind: PathKind::Relayed,
            latency_ms,
        }) => {
            let via = route.as_deref().unwrap_or("relay");
            let label = match latency_ms {
                Some(ms) => format!("Relayed via {via} · {ms} ms"),
                None => format!("Relayed via {via}"),
            };
            let why = why_relayed(via, local_net, host_net);
            (Signal::Neutral, label, why)
        }
        None => (
            Signal::Ready,
            "Connected".into(),
            "Connected to the host. Run Test network to inspect NAT behavior and relay latencies."
                .into(),
        ),
    }
}

fn why_relayed(via: &str, local: &NetEndpoint, host: Option<&NetEndpoint>) -> String {
    let local_udp = local.udp_v4 || local.udp_v6;
    let host_udp = host.map(|h| h.udp_v4 || h.udp_v6);
    if !local_udp {
        return format!(
            "UDP is blocked on this network, so Detached stays on the fastest relay ({via} over TCP 443, encrypted end to end)."
        );
    }
    if host_udp == Some(false) {
        return format!(
            "UDP is blocked on the host's network, so Detached stays on the fastest relay ({via} over TCP 443, encrypted end to end)."
        );
    }
    let local_varies =
        local.mapping_varies_v4 == Some(true) || local.mapping_varies_v6 == Some(true);
    let host_varies = host
        .is_some_and(|h| h.mapping_varies_v4 == Some(true) || h.mapping_varies_v6 == Some(true));
    if local_varies && host_varies {
        return format!(
            "Both networks change the port for every address, so direct punching could not connect. Detached stays on the fastest relay ({via} over TCP 443, encrypted end to end)."
        );
    }
    format!(
        "Direct UDP could not reach the host from this network, so Detached uses the fastest relay ({via} over TCP 443, encrypted end to end)."
    )
}

fn nat_summary(ep: &NetEndpoint) -> (&'static str, Signal, &'static str) {
    let udp = ep.udp_v4 || ep.udp_v6;
    if !udp {
        return (
            "UDP blocked",
            Signal::Wait,
            "Outbound UDP is blocked; TCP 443 is open",
        );
    }
    let varies = match (ep.mapping_varies_v4, ep.mapping_varies_v6) {
        (Some(v4), Some(v6)) => Some(v4 || v6),
        (Some(v), None) | (None, Some(v)) => Some(v),
        (None, None) => None,
    };
    match varies {
        Some(true) => (
            "UDP open",
            Signal::Ready,
            "Changes the port for every address, predictable",
        ),
        Some(false) => (
            "UDP open",
            Signal::Ready,
            "Keeps one port for every address",
        ),
        None => (
            "UDP open",
            Signal::Ready,
            "UDP open; port behavior not measured yet",
        ),
    }
}

fn fastest_relay_url(relays: &Relays, latencies: &BTreeMap<String, Option<u32>>) -> Option<String> {
    latencies
        .iter()
        .filter_map(|(url, ms)| {
            let configured = relays.public || relays.owned.iter().any(|r| r.url.as_str() == url);
            ms.filter(|_| configured).map(|ms| (ms, url))
        })
        .min()
        .map(|(_, url)| url.clone())
}

fn network_verdict(
    active: Option<&HostView>,
    local: Option<&NetEndpoint>,
    host: Option<&NetEndpoint>,
    cx: &App,
) -> (Signal, String, String, bool) {
    if let Some(h) = active
        && h.state == LinkState::Online
        && let Some(path) = live_path(&h.id, cx).or_else(|| h.path.clone())
    {
        match path.kind {
            PathKind::Predicted => {
                let title = match path.latency_ms {
                    Some(ms) => format!("Direct with port prediction works: {ms} ms"),
                    None => "Direct with port prediction works".into(),
                };
                return (
                    Signal::Ready,
                    title,
                    "The current connection uses direct UDP with port prediction.".into(),
                    false,
                );
            }
            PathKind::Direct => {
                let title = match path.latency_ms {
                    Some(ms) => format!("Direct UDP works: {ms} ms"),
                    None => "Direct UDP works".into(),
                };
                return (
                    Signal::Ready,
                    title,
                    "Peer-to-peer UDP connected cleanly between both ends. Traffic is encrypted end to end."
                        .into(),
                    false,
                );
            }
            PathKind::Relayed => {
                let route = live_route(&h.id, cx)
                    .filter(|route| route.parse::<RelayUrl>().is_ok())
                    .map(|url| relay_display_name(&url));
                let via = route.as_deref().unwrap_or("a relay");
                let title = if local.is_some_and(|net| !net.udp_v4 && !net.udp_v6) {
                    format!("UDP is blocked here: using {via}.")
                } else {
                    match path.latency_ms {
                        Some(ms) => format!("Relayed via {via}: {ms} ms"),
                        None => format!("Relayed via {via}"),
                    }
                };
                let reason = local.map_or_else(
                    || "The connection is still using a relay. This device’s network measurement was unavailable.".into(),
                    |net| why_relayed(via, net, host),
                );
                let detail = format!("{reason} Add a relay near you for speed.");
                return (Signal::Neutral, title, detail, true);
            }
        }
    }
    let Some(local) = local else {
        return (
            Signal::Neutral,
            "Network measurement unavailable".into(),
            "Could not measure UDP or relay latency on this device.".into(),
            false,
        );
    };
    let local_udp = local.udp_v4 || local.udp_v6;
    if !local_udp {
        (
            Signal::Neutral,
            "UDP is blocked on this device".into(),
            "This check measured UDP availability. The connection has no observed route.".into(),
            true,
        )
    } else {
        (
            Signal::Ready,
            "UDP is open on this device".into(),
            "Links start on the fastest relay and upgrade to direct UDP automatically.".into(),
            false,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nat_and_relayed_explanations_stay_in_plain_words() {
        let blocked = NetEndpoint::default();
        let (udp, sig, nat) = nat_summary(&blocked);
        assert_eq!(udp, "UDP blocked");
        assert_eq!(sig, Signal::Wait);
        assert!(nat.contains("TCP 443"));
        let reason = why_relayed("tashkent.example.dev", &blocked, None);
        assert!(reason.contains("UDP is blocked on this network"));
        for jargon in ["RFC", "STUN", "cone", "symmetric"] {
            assert!(!reason.contains(jargon), "unexpected jargon: {jargon}");
            assert!(!nat.contains(jargon), "unexpected jargon: {jargon}");
        }

        let varying = NetEndpoint {
            udp_v4: true,
            mapping_varies_v4: Some(true),
            ..NetEndpoint::default()
        };
        let (udp, sig, nat) = nat_summary(&varying);
        assert_eq!(udp, "UDP open");
        assert_eq!(sig, Signal::Ready);
        assert!(nat.contains("changes the port") || nat.contains("Changes the port"));
        let both = why_relayed("tashkent.example.dev", &varying, Some(&varying));
        assert!(both.contains("Both networks change the port"));
    }
}
