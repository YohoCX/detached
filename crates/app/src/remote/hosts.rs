//! The machines this one is paired with: their record, and what is saved of it.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex as SyncMutex};

use detached_remote::{EndpointAddr, PathKind};
use futures::channel::oneshot;
use gpui_kit::{App, Context, Entity, Subscription};
use kernel::calls::{Machine, ScopeId};
use kernel::remote::devices::Access;
use kernel::remote::{LinkState, Remote};
use kernel::settings::Settings;
use kernel::waiting::{Kind as WaitKind, Waiting};
use kernel::workspace::Workspace;
use kernel::{blocking, chat as kernel_chat, core, proc};
use kit::fmt::count;
use serde::{Deserialize, Serialize};

use super::{
    GlobalHosts, HostView, Hosts, LastWork, PathInfo, client_fingerprint, live_path,
    transport_path, update_relays,
};

pub(super) const HOSTS_BLOCK: &str = "remote_hosts";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct SavedHost {
    pub(super) name: String,
    pub(super) addr: EndpointAddr,
    pub(super) workspace: String,
    pub(super) last_seen_at: Option<i64>,
    #[serde(default)]
    pub(super) workspaces: Vec<(String, String)>,
    #[serde(default)]
    pub(super) forwards: Vec<(u16, u16)>,
}

pub(super) type SavedHosts = BTreeMap<String, SavedHost>;
pub(super) type HostEdits = BTreeMap<String, Option<SavedHost>>;

#[derive(Default)]
pub(super) struct HostSaves {
    pending: Arc<SyncMutex<Option<HostEdits>>>,
    pub(super) done: Option<oneshot::Receiver<()>>,
}

pub(super) struct HostRecord {
    pub(super) name: String,
    pub(super) addr: Option<EndpointAddr>,
    /// Of the workspace opened last; it speaks for the machine.
    pub(super) remote: Entity<Remote>,
    pub(super) last_state: LinkState,
    /// One to each workspace of the machine, `remote` among them, with its last seen state.
    pub(super) links: Vec<(Entity<Remote>, LinkState, Subscription)>,
    pub(super) path_override: Option<PathInfo>,
    pub(super) route_override: Option<String>,
    pub(super) last_seen_at: Option<i64>,
    pub(super) last_work: Vec<LastWork>,
    pub(super) revoked_at: Option<i64>,
    pub(super) workspaces: Vec<(String, String)>,
    pub(super) forwards: Vec<(u16, u16)>,
    pub(super) settings_sub: Option<Subscription>,
    /// When its missions were last read for the time it is off.
    recorded_at: i64,
}

pub(super) fn host_workspaces(scope: &ScopeId, cx: &App) -> Option<Vec<(String, String)>> {
    Settings::in_scope(cx, scope).map(|s| {
        s.workspaces
            .iter()
            .map(|w| (w.id.clone(), w.name.clone()))
            .collect()
    })
}

impl HostRecord {
    pub(super) fn saved(&self, cx: &App) -> Option<SavedHost> {
        let addr = self.addr.clone()?;
        Some(SavedHost {
            name: self.name.clone(),
            addr,
            workspace: self.remote.read(cx).scope().id().workspace.clone(),
            last_seen_at: self.last_seen_at,
            workspaces: self.workspaces.clone(),
            forwards: self.forwards.clone(),
        })
    }

    fn refresh_contact(&mut self, cx: &App) {
        let now = cx.background_executor().now();
        let clock = crate::util::now();
        let mut online = None;
        for (link, _, _) in &self.links {
            let remote = link.read(cx);
            if let Some(seen) = remote.last_seen() {
                let age = now.saturating_duration_since(seen);
                let seen = clock.saturating_sub(age.as_secs() as i64);
                self.last_seen_at = self.last_seen_at.max(Some(seen));
            }
            if online.is_none() && remote.state() == &LinkState::Online {
                online = Some(remote.scope().id().clone());
            }
        }
        if let Some(scope) = online
            && let Some(addr) = &mut self.addr
        {
            update_relays(addr, &scope, cx);
            if let Some(path) = transport_path(addr.id, cx)
                && path.kind == PathKind::Direct
                && path.route.is_ip()
                && !addr.addrs.contains(&path.route)
            {
                addr.addrs.retain(|a| !a.is_ip());
                addr.addrs.insert(path.route);
            }
        }
    }

    /// Reads its missions every ten minutes, so that History has them while the machine is off.
    fn record(&mut self, remote: &Entity<Remote>, cx: &App) {
        let now = crate::util::now();
        if now - self.recorded_at >= 600 {
            self.recorded_at = now;
            kernel::session::missions_of(remote.read(cx).scope(), cx).detach();
        }
    }

    /// What waits and runs in all of its workspaces.
    fn work(&self, cx: &App) -> Vec<LastWork> {
        let links = self.links.iter();
        links
            .flat_map(|(link, _, _)| collect_work(link.read(cx).scope().id(), cx))
            .collect()
    }

    pub(super) fn tell_name(&self, cx: &App) {
        for (link, _, _) in &self.links {
            link.read(cx).scope().call_machine(&self.name);
        }
    }

    fn hold(&mut self, id: &str, remote: Entity<Remote>, cx: &mut Context<Hosts>) {
        if self.links.iter().all(|(link, _, _)| link != &remote) {
            let state = remote.read(cx).state().clone();
            let id = id.to_owned();
            let sub = cx.observe(&remote, move |hosts, remote, cx| {
                hosts.on_remote(&id, remote, cx);
            });
            self.links.push((remote, state, sub));
        }
    }

    /// Links each workspace the machine has and lets go of those it no longer has. An open one
    /// that it never told of stays.
    fn link_workspaces(&mut self, id: &str, cx: &mut Context<Hosts>) {
        let scope = self.remote.read(cx).scope().clone();
        let now = host_workspaces(scope.id(), cx).unwrap_or_else(|| self.workspaces.clone());
        let before = std::mem::replace(&mut self.workspaces, now);
        if self.workspaces.is_empty() && before.is_empty() {
            return;
        }
        for (workspace, _) in self.workspaces.clone() {
            let link = Remote::workspace(&scope, workspace, cx);
            self.hold(id, link, cx);
        }
        let open: Vec<_> = Workspace::all(cx).map(|w| w.scope_id().clone()).collect();
        let has = |list: &[(String, String)], scope: &ScopeId| {
            list.iter().any(|(id, _)| *id == scope.workspace)
        };
        let mut gone = Vec::new();
        self.links.retain(|(link, _, _)| {
            let scope = link.read(cx).scope().id();
            let stays =
                has(&self.workspaces, scope) || open.contains(scope) && !has(&before, scope);
            if !stays {
                gone.push(scope.clone());
            }
            // The machine itself is still reached over one link when it has no workspace left.
            stays || self.workspaces.is_empty() && *link == self.remote
        });
        if gone.contains(scope.id())
            && let Some((link, _, _)) = self.links.first()
        {
            self.remote = link.clone();
            self.last_state = self.remote.read(cx).state().clone();
        }
        for scope in gone {
            if self.remote.read(cx).scope().id() != &scope {
                Remote::forget(&scope, cx);
            }
            Workspace::remove_scope(&scope, cx);
        }
    }

    fn observe_settings(&mut self, id: &str, scope: &ScopeId, cx: &mut Context<Hosts>) {
        if self.settings_sub.is_none()
            && let Some(settings) = Settings::entity_in(cx, scope)
        {
            let id = id.to_owned();
            self.settings_sub = Some(cx.observe(&settings, move |hosts, _, cx| {
                hosts.on_settings(&id, cx);
            }));
        }
    }
}

impl Hosts {
    pub(super) fn save(&mut self, id: String, host: Option<SavedHost>, cx: &mut Context<Self>) {
        if core(cx).get_settings().invalid::<SavedHosts>(HOSTS_BLOCK) {
            return;
        }
        {
            let mut pending = self.saves.pending.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(edits) = pending.as_mut() {
                edits.insert(id, host);
                return;
            }
            *pending = Some(BTreeMap::from([(id, host)]));
        }
        let state = core(cx).clone();
        let pending = self.saves.pending.clone();
        let (done, wait) = oneshot::channel();
        self.saves.done = Some(wait);
        let save = blocking::save(cx, move || {
            let mut result = Ok(());
            loop {
                let edits = {
                    let mut pending = pending.lock().unwrap_or_else(|e| e.into_inner());
                    match pending.as_mut() {
                        Some(edits) if !edits.is_empty() => std::mem::take(edits),
                        _ => {
                            *pending = None;
                            break;
                        }
                    }
                };
                if let Err(error) = state.change_block::<SavedHosts>(HOSTS_BLOCK, |hosts| {
                    for (id, host) in edits {
                        match host {
                            Some(host) => _ = hosts.insert(id, host),
                            None => _ = hosts.remove(&id),
                        }
                    }
                }) {
                    result = Err(error);
                }
            }
            _ = done.send(());
            result
        });
        kernel::spawn(cx, async move |cx| {
            if let Err(error) = save.await {
                cx.update(|cx| {
                    kernel::activity::say(format!("Could not save paired hosts: {error}"), true, cx)
                });
            }
        })
        .detach();
    }

    fn on_settings(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(rec) = self.entries.get_mut(id).filter(|rec| {
            rec.revoked_at.is_none() && !matches!(rec.last_state, LinkState::Refused(_))
        }) else {
            return;
        };
        let previous = rec.saved(cx);
        let before = rec.workspaces.clone();
        rec.link_workspaces(id, cx);
        rec.refresh_contact(cx);
        let changed = rec.workspaces != before;
        let next = rec.saved(cx);
        if next != previous {
            self.save(id.to_owned(), next, cx);
        }
        if changed {
            cx.notify();
        }
    }

    fn checkpoint(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(rec) = self.entries.get_mut(id) else {
            return;
        };
        let Some(online) = rec
            .links
            .iter()
            .find(|(link, _, _)| link.read(cx).state() == &LinkState::Online)
            .map(|(link, _, _)| link.clone())
        else {
            return;
        };
        let previous = rec.saved(cx);
        if previous.is_none() {
            return;
        }
        rec.refresh_contact(cx);
        rec.record(&online, cx);
        let next = rec.saved(cx);
        if next != previous {
            self.save(id.to_owned(), next, cx);
        }
    }

    pub(super) fn checkpoint_all(&mut self, cx: &mut Context<Self>) {
        for id in self.order.clone() {
            self.checkpoint(&id, cx);
        }
    }

    fn on_remote(&mut self, host_id: &str, remote: Entity<Remote>, cx: &mut Context<Self>) {
        let state = remote.read(cx).state().clone();
        let scope = remote.read(cx).scope().id().clone();
        let Some(rec) = self.entries.get_mut(host_id) else {
            return;
        };
        let saved = rec.saved(cx);
        if state == LinkState::Online {
            rec.observe_settings(host_id, &scope, cx);
            rec.link_workspaces(host_id, cx);
        }
        let prev = rec
            .links
            .iter_mut()
            .find(|(link, _, _)| link == &remote)
            .map(|(_, prev, _)| std::mem::replace(prev, state.clone()))
            .unwrap_or_else(|| rec.last_state.clone());
        if rec.remote == remote {
            rec.last_state = state.clone();
        }
        if state == LinkState::Online || prev == LinkState::Online {
            rec.refresh_contact(cx);
        }
        match &state {
            LinkState::Online => {
                rec.revoked_at = None;
                rec.last_work = rec.work(cx);
                rec.record(&remote, cx);
                self.browse_cached.remove(host_id);
            }
            LinkState::Reconnecting | LinkState::Down => {
                if prev == LinkState::Online || rec.last_work.is_empty() {
                    rec.last_work = rec.work(cx);
                }
            }
            LinkState::Refused(Access::Revoked) => {
                rec.addr = None;
                rec.settings_sub = None;
                if prev != state && rec.revoked_at.is_none() {
                    rec.revoked_at = Some(crate::util::now());
                }
                rec.last_work.clear();
                rec.workspaces.clear();
                rec.forwards.clear();
                kernel::session::forget_missions_of(host_id.to_owned(), cx);
                self.browse_cached.remove(host_id);
            }
            _ => {}
        }
        let next = rec.saved(cx);
        if next != saved {
            self.save(host_id.to_owned(), next, cx);
        }
        cx.notify();
    }
}

pub(super) fn register_inner(
    name: String,
    remote: Entity<Remote>,
    saved: Option<SavedHost>,
    persist: bool,
    cx: &mut App,
) {
    let Machine::Host(host_id) = remote.read(cx).scope().id().machine.clone() else {
        return;
    };
    let hosts = Hosts::global(cx);
    hosts.update(cx, |hosts, cx| {
        let state = remote.read(cx).state().clone();
        let scope = remote.read(cx).scope().id().clone();
        let prev = hosts.entries.remove(&host_id);
        let addr = saved
            .as_ref()
            .map(|host| host.addr.clone())
            .or_else(|| prev.as_ref().and_then(|rec| rec.addr.clone()));
        let now = crate::util::now();
        let (
            path_override,
            route_override,
            last_seen_at,
            mut last_work,
            mut revoked_at,
            prev_workspaces,
            prev_forwards,
            links,
        ) = match prev {
            Some(p) => (
                p.path_override,
                p.route_override,
                p.last_seen_at,
                p.last_work,
                p.revoked_at,
                p.workspaces,
                p.forwards,
                p.links,
            ),
            None => Default::default(),
        };
        let saved_workspaces = saved
            .as_ref()
            .map(|h| h.workspaces.clone())
            .filter(|w| !w.is_empty());
        let workspaces = saved_workspaces.unwrap_or(prev_workspaces);
        let saved_forwards = saved
            .as_ref()
            .map(|h| h.forwards.clone())
            .filter(|f| !f.is_empty());
        let forwards = saved_forwards.unwrap_or(prev_forwards);
        let last_seen_at = last_seen_at.max(saved.and_then(|host| host.last_seen_at));
        if state == LinkState::Online {
            revoked_at = None;
            hosts.browse_cached.remove(&host_id);
        } else if state == LinkState::Refused(Access::Revoked) {
            revoked_at.get_or_insert(now);
            last_work.clear();
            hosts.browse_cached.remove(&host_id);
        }
        hosts.removed.remove(&host_id);
        if !hosts.order.contains(&host_id) {
            hosts.order.push(host_id.clone());
        }
        let mut rec = HostRecord {
            name,
            addr,
            remote: remote.clone(),
            last_state: state,
            links,
            path_override,
            route_override,
            last_seen_at,
            last_work,
            revoked_at,
            workspaces,
            forwards,
            settings_sub: None,
            recorded_at: 0,
        };
        rec.hold(&host_id, remote, cx);
        if rec.last_state == LinkState::Online {
            rec.refresh_contact(cx);
            rec.observe_settings(&host_id, &scope, cx);
        }
        rec.link_workspaces(&host_id, cx);
        if rec.last_state == LinkState::Online {
            rec.last_work = rec.work(cx);
        }
        rec.tell_name(cx);
        if persist && let Some(saved) = rec.saved(cx) {
            hosts.save(host_id.clone(), Some(saved), cx);
        }
        hosts.entries.insert(host_id, rec);
        cx.notify();
    });
}

pub(super) fn build_view(
    host_id: &str,
    name: String,
    remote: Entity<Remote>,
    rec: Option<&HostRecord>,
    cx: &App,
) -> HostView {
    let r = remote.read(cx);
    let scope = r.scope().id().clone();
    let state = r.state().clone();
    let attempt = r.attempt();
    let path = live_path(host_id, cx);
    let last_seen_at = rec.and_then(|rec| rec.last_seen_at);
    let revoked_at = rec.and_then(|rec| rec.revoked_at);
    let browse_cached = state == LinkState::Down
        && cx
            .try_global::<GlobalHosts>()
            .is_some_and(|g| g.0.read(cx).browse_cached.contains(host_id));
    let mut last_work = rec.map(|rec| rec.last_work.clone()).unwrap_or_default();
    if state == LinkState::Down && last_work.is_empty() {
        last_work = rec.map_or_else(|| collect_work(&scope, cx), |rec| rec.work(cx));
    }
    let workspaces = rec
        .map(|rec| rec.workspaces.clone())
        .filter(|w| !w.is_empty())
        .or_else(|| host_workspaces(&scope, cx))
        .unwrap_or_default();
    HostView {
        id: host_id.to_owned(),
        name,
        scope,
        remote,
        state,
        attempt,
        path,
        last_seen_at,
        last_work,
        revoked_at,
        fingerprint: client_fingerprint(cx),
        browse_cached,
        workspaces,
    }
}

fn collect_work(scope: &ScopeId, cx: &App) -> Vec<LastWork> {
    let mut out = Vec::new();
    for entry in Waiting::get(cx)
        .entries()
        .filter(|e| e.scope.as_ref() == Some(scope))
    {
        let (title, detail) = match &entry.kind {
            WaitKind::Ask {
                title, question, ..
            } => {
                let kind = if *question { "question" } else { "ask" };
                (title.clone(), format!("{kind} waiting"))
            }
            WaitKind::Fix { title, .. } => (title.clone(), "fix ready".into()),
            WaitKind::Council { count, .. } => (
                Workspace::get(cx).name_of_in(scope, &entry.repo).to_owned(),
                kit::fmt::count(*count, "finding", "findings"),
            ),
        };
        out.push(LastWork { title, detail });
    }
    for chat in kernel_chat::all(scope, cx) {
        let c = chat.read(cx);
        if c.state(cx) != kernel_chat::State::Working {
            continue;
        }
        let title = c.topic(cx).map_or_else(
            || Workspace::get(cx).name_of_in(scope, &c.repo).to_owned(),
            crate::util::first_line,
        );
        out.push(LastWork {
            title,
            detail: "running turn".into(),
        });
    }
    let term_titles = crate::terminal::hosted_titles(scope, cx);
    if !term_titles.is_empty() {
        out.push(LastWork {
            title: count(term_titles.len(), "host terminal tab", "host terminal tabs"),
            detail: term_titles
                .into_iter()
                .take(3)
                .collect::<Vec<_>>()
                .join(", "),
        });
    }
    for p in proc::all_in(cx, scope) {
        let p = p.read(cx);
        if matches!(p.state, proc::State::Running | proc::State::Starting) {
            out.push(LastWork {
                title: p.name.clone(),
                detail: "process running".into(),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use detached_remote::SecretKey;

    use super::*;

    #[test]
    fn paired_hosts_round_trip_in_settings() {
        use detached_core::git::testutil::Sandbox;
        use detached_core::settings::Settings;

        let sb = Sandbox::new();
        let addr = EndpointAddr::new(SecretKey::generate().public())
            .with_relay_url("https://relay.example.dev".parse().unwrap())
            .with_ip_addr("192.0.2.1:4571".parse().unwrap())
            .with_ip_addr("[2001:db8::1]:4571".parse().unwrap());
        let id = addr.id.to_string();
        let host = SavedHost {
            name: "Home".into(),
            workspace: "dev".into(),
            addr: addr.clone(),
            last_seen_at: Some(1_800_000_000),
            workspaces: vec![("dev".into(), "Dev".into()), ("ops".into(), "Ops".into())],
            forwards: vec![(5432, 5433), (5173, 5173)],
        };
        sb.state.set_block("future_settings", "retained").unwrap();
        sb.state
            .change_block::<SavedHosts>(HOSTS_BLOCK, |hosts| {
                hosts.insert(id.clone(), host.clone());
            })
            .unwrap();
        let reloaded = Settings::load(&sb.state.config_dir);
        assert_eq!(
            reloaded.block::<SavedHosts>(HOSTS_BLOCK).unwrap(),
            BTreeMap::from([(id, host)])
        );
        // Old saves without `workspaces` or `forwards` still load with empty defaults.
        let legacy: SavedHost = serde_json::from_value(serde_json::json!({
            "name": "Legacy",
            "addr": addr,
            "workspace": "dev",
            "last_seen_at": null
        }))
        .unwrap();
        assert!(legacy.workspaces.is_empty());
        assert!(legacy.forwards.is_empty());
        assert_eq!(
            reloaded.block::<String>("future_settings").as_deref(),
            Some("retained")
        );
    }

    #[gpui_kit::test]
    fn sibling_workspace_revocation_clears_host_state(cx: &mut gpui_kit::TestAppContext) {
        use detached_core::git::testutil::Sandbox;
        use kernel::calls::Pipe;
        use kernel::remote::devices;

        let (client_sb, host_sb) = (Sandbox::new(), Sandbox::new());
        let ws1 = host_sb.state.save_workspace("Dev".into(), None).unwrap();
        let ws2 = host_sb.state.save_workspace("Ops".into(), None).unwrap();
        std::fs::create_dir_all(&host_sb.state.data_dir).unwrap();
        std::fs::write(
            host_sb.state.data_dir.join("remote-devices.json"),
            r#"{"enabled":true,"revision":1,"paired":{},"revoked":["peer"]}"#,
        )
        .unwrap();

        let (
            Sandbox {
                dir: _hd,
                state: hs,
            },
            Sandbox {
                dir: _cd,
                state: cs,
            },
        ) = (host_sb, client_sb);
        let host = cx.new_app();
        host.executor().allow_parking();
        host.update(|cx| kernel::init(Arc::new(hs), cx));
        let loaded = host.update(|cx| devices::local(cx, devices::Command::List));
        host.foreground_executor().block_test(loaded).unwrap();

        cx.update(|cx| kernel::init(Arc::new(cs), cx));
        kernel::wait_until(cx, |cx| !kernel::invalidate::rescanning(cx));

        let addr = EndpointAddr::new(SecretKey::generate().public());
        let host_id = addr.id.to_string();
        let saved = SavedHost {
            name: "Home".into(),
            addr,
            workspace: ws1.clone(),
            last_seen_at: Some(1_800_000_000),
            workspaces: vec![(ws1.clone(), "Default".into())],
            forwards: vec![(5432, 5433)],
        };
        let primary = cx.update(|cx| {
            let remote = Remote::connect(
                host_id.clone(),
                ws1.clone(),
                || std::future::ready(Err(detached_core::error::Error::Other("offline".into()))),
                cx,
            );
            register_inner("Home".into(), remote.clone(), Some(saved), false, cx);
            remote
        });
        let hosts = cx.update(Hosts::global);
        hosts.update(cx, |hosts, _| {
            let rec = hosts.entries.get_mut(&host_id).unwrap();
            rec.workspaces.push((ws2.clone(), "Ops".into()));
            rec.last_work.push(LastWork {
                title: "Send letters".into(),
                detail: "running turn".into(),
            });
        });

        let host_async = host.read(|cx| cx.to_async());
        let sibling = cx.update(|cx| {
            let remote = Remote::connect(
                host_id.clone(),
                ws2.clone(),
                move || {
                    let host_async = host_async.clone();
                    async move {
                        let (client, server) = Pipe::pair();
                        host_async.update(|cx| {
                            kernel::calls::serve(cx, server, "peer".into()).detach();
                        });
                        Ok(client)
                    }
                },
                cx,
            );
            hosts.update(cx, |hosts, cx| {
                hosts
                    .entries
                    .get_mut(&host_id)
                    .unwrap()
                    .hold(&host_id, remote.clone(), cx);
            });
            remote
        });

        kernel::wait_until(cx, |cx| {
            sibling.read(cx).state() == &LinkState::Refused(Access::Revoked)
        });
        cx.read(|cx| {
            assert_ne!(
                primary.read(cx).state(),
                &LinkState::Refused(Access::Revoked)
            );
            let rec = &hosts.read(cx).entries[&host_id];
            assert!(rec.addr.is_none());
            assert!(rec.revoked_at.is_some());
            assert!(rec.last_work.is_empty());
            assert!(rec.workspaces.is_empty());
            assert!(rec.forwards.is_empty());
        });
        cx.update(kernel::end);
        host.update(kernel::end);
    }

    #[gpui_kit::test]
    fn malformed_remote_blocks_warn_and_keep_saved_hosts(cx: &mut gpui_kit::TestAppContext) {
        use detached_core::git::testutil::Sandbox;
        use detached_core::settings::Settings as CoreSettings;
        use kernel::activity::Activity;

        let Sandbox { dir: _dir, state } = Sandbox::new();
        let file = state.config_dir.join("settings.json");
        let broken = serde_json::json!({
            HOSTS_BLOCK: "broken",
            crate::remote::RELAY_BLOCK: "broken",
        });
        std::fs::create_dir_all(&state.config_dir).unwrap();
        std::fs::write(&file, broken.to_string()).unwrap();
        let state = detached_core::state::AppState::new(
            state.config_dir.clone(),
            CoreSettings::load(&state.config_dir),
            state.env(),
            state.tokens.clone(),
        );
        cx.update(|cx| {
            kernel::init(Arc::new(state), cx);
            crate::remote::install(false, cx);
        });
        kernel::wait_until(cx, Settings::ready);
        cx.run_until_parked();
        cx.read(|cx| {
            let titles: Vec<_> = Activity::global(cx)
                .read(cx)
                .notices
                .iter()
                .map(|n| n.title.as_str())
                .collect();
            for name in [HOSTS_BLOCK, crate::remote::RELAY_BLOCK] {
                let want = format!("Could not read \"{name}\" in settings.json");
                assert_eq!(
                    titles.iter().filter(|t| **t == want).count(),
                    1,
                    "{titles:?}"
                );
            }
        });

        let addr = EndpointAddr::new(SecretKey::generate().public());
        let id = addr.id.to_string();
        let done = cx.update(|cx| {
            let remote = Remote::connect(
                id,
                "ws".into(),
                || std::future::ready(Err(detached_core::error::Error::Other("off".into()))),
                cx,
            );
            crate::remote::remember_host("Home".into(), addr, remote, cx);
            Hosts::global(cx).update(cx, |hosts, _| hosts.saves.done.take())
        });
        if let Some(done) = done {
            cx.foreground_executor().block_test(done).ok();
        }
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(saved[HOSTS_BLOCK], "broken");
        cx.update(kernel::end);
    }
}
