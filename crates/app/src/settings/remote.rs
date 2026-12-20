//! Settings › Remote: host-scoped remote access, relay list, path diagnostics, devices and guarded host actions.

mod add_server;
mod danger;
mod net_check;
mod view;

use std::collections::BTreeMap;
use std::time::Duration;

use detached_core::error::Error;
use detached_remote::Relays;
use gpui_kit::{AnyView, App, AppContext, ClipboardItem, Context, Subscription, Task, Window};
use kernel::calls::{HostUpdateTarget, Scope, SettingsEdit, WriteOutcome};
use kernel::remote::devices::{self, Command, Devices};
use kernel::remote::{HostInfo, LinkState};
use kernel::settings::Settings;
use kernel::update::{self, HostAction, HostStatus};
use kernel::workspace::Workspace;
use kernel::{blocking, core};

use self::add_server::open_add_server_sheet;
use self::danger::{DangerAction, open_danger_sheet};
use self::net_check::open_net_check_for;
use crate::remote;
use crate::shell;

pub fn page(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| RemotePage::new(window, cx)).into()
}

pub fn open_network_check(window: &mut Window, cx: &mut App) {
    let scope = Workspace::get(cx).scope().clone();
    let host_name = remote::host_for(scope.id(), cx)
        .map(|h| h.name)
        .unwrap_or_else(remote::pair::default_host_name);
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
        let hosts = remote::Hosts::global(cx);
        let global_subs = vec![
            Workspace::observe(cx, Self::follow),
            cx.observe(&hosts, |this, _, cx| this.on_host_change(cx)),
            cx.observe(&Settings::global(cx), |_, _, cx| cx.notify()),
            dev_sub,
        ];
        let scope = Workspace::get(cx).scope().clone();
        let mut page = Self {
            scope,
            host_name: remote::pair::default_host_name(),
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
        let load_key = blocking::run(cx, move || remote::host_key_id(&data_dir));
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
            self.host_name = remote::pair::default_host_name();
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

    fn active_host(&self, cx: &App) -> Option<remote::HostView> {
        remote::host_for(self.scope.id(), cx)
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
            .and_then(|s| s.block::<Relays>(remote::RELAY_BLOCK))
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

    fn invite_target(&self, cx: &App) -> remote::pair::InviteTarget {
        if let Some(host) = self.active_host(cx) {
            remote::pair::InviteTarget::Remote {
                name: host.name,
                host_id: host.id,
                workspace: host.scope.workspace,
                remote: host.remote,
            }
        } else {
            remote::pair::InviteTarget::Local {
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
        let task = remote::set_start_at_login(next, cx);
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
                                kernel::activity::say(msg.clone(), false, cx);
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
        let mut map = remote::client_network(cx).relay_latencies;
        if let Some(info) = &self.info {
            for (url, ms) in &info.network.relay_latencies {
                map.entry(url.clone()).or_insert(*ms);
            }
        }
        map
    }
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
