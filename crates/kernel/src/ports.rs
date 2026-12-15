//! Listening TCP ports on a machine, mapped to running processes and terminals.

use std::collections::{BTreeMap, HashMap};
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::time::Duration;

use detached_core::error::Result;
use detached_core::os::ProcessSnapshot;
use detached_core::os::ports::Listener;
use gpui::{App, Entity};
use serde::{Deserialize, Serialize};

use crate::calls::Scope;
use crate::proc::{self, LocalRun};
use crate::pty::Ptys;
use crate::resource::{self, Policy, Resource};
use crate::settings::Settings;
use crate::workspace::Workspace;

const POLL: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Owner {
    Process {
        workspace: String,
        repo: String,
        name: String,
        ready: bool,
    },
    Terminal {
        title: String,
    },
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Port {
    pub port: u16,
    pub addr: IpAddr,
    pub pid: Option<u32>,
    pub command: Option<String>,
    pub owner: Owner,
    pub forwardable: bool,
}

/// Listening ports on `scope`'s machine; polls every 3 s while an interest is held.
pub fn listening(cx: &mut App, scope: Scope) -> Entity<Resource<Vec<Port>>> {
    resource::named_for_view(
        cx,
        scope,
        "ports".into(),
        Policy {
            fresh_for: Some(Duration::ZERO),
            poll: Some((POLL, |_| true)),
        },
        vec![],
        |scope, cx| scope.ports(cx),
    )
}

pub(crate) struct Snapshot {
    procs: Vec<LocalRun>,
    ptys: Ptys,
}

impl Snapshot {
    pub(crate) fn capture(cx: &App) -> Self {
        let procs = proc::running_local(cx)
            .into_iter()
            .map(|mut run| {
                run.workspace = workspace_for(cx, &run.repo, &run.workspace);
                run
            })
            .collect();
        Self {
            procs,
            ptys: Ptys::get(cx),
        }
    }

    pub(crate) fn collect(self) -> Result<Vec<Port>> {
        let listeners = detached_core::os::ports::listening()?;
        let self_pid = std::process::id();
        let has_pid = listeners
            .iter()
            .any(|l| l.pid.is_some_and(|p| p != self_pid));
        let mut owners = HashMap::new();
        if has_pid {
            let terminals = self.ptys.live_terminals();
            if !terminals.is_empty() || !self.procs.is_empty() {
                let table = ProcessSnapshot::read();
                for (pid, title) in terminals {
                    let owner = Owner::Terminal { title };
                    for member in table.tree(pid) {
                        owners.insert(member, owner.clone());
                    }
                }
                for run in self.procs {
                    let owner = Owner::Process {
                        workspace: run.workspace,
                        repo: run.repo,
                        name: run.name,
                        ready: run.ready,
                    };
                    for member in table.tree(run.pid) {
                        owners.insert(member, owner.clone());
                    }
                }
            }
        }
        Ok(resolve(listeners, self_pid, &owners))
    }
}

fn workspace_for(cx: &App, repo: &str, hint: &str) -> String {
    let settings = Settings::get(cx);
    let ws = Workspace::get(cx);
    let path = Path::new(repo);
    let find = |id: &str| settings.workspaces.iter().find(|w| w.id == id);
    if !hint.is_empty()
        && let Some(w) = find(hint)
        && (ws.local_has(hint, repo) || w.folders.iter().any(|f| path.starts_with(f)))
    {
        return w.name.clone();
    }
    if let Some(id) = ws.local_workspace_of(repo)
        && let Some(w) = find(id)
    {
        return w.name.clone();
    }
    if !hint.is_empty()
        && let Some(w) = find(hint)
    {
        return w.name.clone();
    }
    settings
        .workspaces
        .iter()
        .filter_map(|w| {
            w.folders
                .iter()
                .filter(|f| path.starts_with(f))
                .map(|f| (f.len(), w.name.as_str()))
                .max_by_key(|(len, _)| *len)
        })
        .max_by_key(|(len, _)| *len)
        .map(|(_, name)| name.to_owned())
        .unwrap_or_default()
}

fn is_forwardable(addr: IpAddr) -> bool {
    let v4_ok = |v4: Ipv4Addr| v4 == Ipv4Addr::LOCALHOST || v4.is_unspecified();
    match addr {
        IpAddr::V4(v4) => v4_ok(v4),
        IpAddr::V6(v6) => {
            v6.is_loopback() || v6.is_unspecified() || v6.to_ipv4_mapped().is_some_and(v4_ok)
        }
    }
}

fn rank(port: &Port) -> (bool, bool, bool, bool) {
    (
        port.forwardable,
        !matches!(port.owner, Owner::Other),
        port.pid.is_some(),
        port.addr.is_ipv4(),
    )
}

fn resolve(listeners: Vec<Listener>, self_pid: u32, owners: &HashMap<u32, Owner>) -> Vec<Port> {
    let mut by_port: BTreeMap<u16, Port> = BTreeMap::new();
    for l in listeners {
        if l.pid == Some(self_pid) {
            continue;
        }
        let owner = l
            .pid
            .and_then(|pid| owners.get(&pid))
            .cloned()
            .unwrap_or(Owner::Other);
        let candidate = Port {
            port: l.port,
            addr: l.addr,
            pid: l.pid,
            command: l.command,
            owner,
            forwardable: is_forwardable(l.addr),
        };
        by_port
            .entry(candidate.port)
            .and_modify(|existing| {
                if rank(&candidate) > rank(existing) {
                    *existing = candidate.clone();
                }
            })
            .or_insert(candidate);
    }
    by_port.into_values().collect()
}

#[cfg(test)]
mod tests {
    use std::net::Ipv6Addr;

    use super::*;

    fn listener(port: u16, addr: &str, pid: Option<u32>) -> Listener {
        Listener {
            port,
            addr: addr.parse().unwrap(),
            pid,
            command: pid.map(|_| "srv".into()),
        }
    }

    #[test]
    fn resolve_drops_own_pid_and_marks_lan_only_not_forwardable() {
        let mut owners = HashMap::new();
        owners.insert(
            200,
            Owner::Process {
                workspace: "Home".into(),
                repo: "/repo".into(),
                name: "web".into(),
                ready: true,
            },
        );
        owners.insert(
            300,
            Owner::Terminal {
                title: "api".into(),
            },
        );

        let ports = resolve(
            vec![
                listener(1111, "127.0.0.1", Some(100)),
                listener(53, "127.0.0.53", Some(400)),
                listener(54, "::ffff:127.0.0.53", Some(400)),
                listener(80, "127.0.0.1", Some(200)),
                listener(3000, "0.0.0.0", Some(300)),
                listener(3001, "::", None),
                listener(3002, "::ffff:127.0.0.1", Some(400)),
                listener(3003, "::ffff:192.168.1.5", Some(400)),
                listener(5432, "192.168.1.5", Some(500)),
                listener(5433, "192.168.1.5", Some(200)),
                listener(5433, "127.0.0.1", Some(200)),
                listener(5433, "::1", Some(200)),
            ],
            100,
            &owners,
        );

        assert!(!ports.iter().any(|p| p.port == 1111), "own pid dropped");
        let by = |port| ports.iter().find(|p| p.port == port).unwrap();
        assert!(!by(53).forwardable);
        assert!(!by(54).forwardable);
        assert!(by(80).forwardable);
        assert!(matches!(&by(80).owner, Owner::Process { name, ready: true, .. } if name == "web"));
        assert!(by(3000).forwardable);
        assert_eq!(
            by(3000).owner,
            Owner::Terminal {
                title: "api".into()
            }
        );
        assert!(by(3001).forwardable);
        assert_eq!(by(3001).owner, Owner::Other);
        assert!(by(3002).forwardable);
        assert!(!by(3003).forwardable);
        assert!(!by(5432).forwardable);
        assert_eq!(by(5432).addr, IpAddr::V4(Ipv4Addr::new(192, 168, 1, 5)));
        // Dual-stack + LAN on one port prefers the IPv4 loopback binding and stays forwardable.
        assert!(by(5433).forwardable);
        assert_eq!(by(5433).addr, IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_ne!(by(5433).addr, IpAddr::V6(Ipv6Addr::LOCALHOST));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[gpui::test]
    fn call_ports_over_loopback_lists_fake_process_with_owner(cx: &mut gpui::TestAppContext) {
        use std::net::TcpListener;
        use std::sync::Arc;

        use detached_core::git::testutil::Sandbox;
        use detached_core::processes::{self, Definition};

        use crate::remote::{LinkState, Remote};
        use crate::resource::Interest;

        let _client = crate::boot(cx);
        let mut host = cx.new_app();
        let sb = Sandbox::new();
        let checkout = sb.clone_pair("api");
        let repo = checkout.display().to_string();
        let (workspace, _) =
            detached_core::api::add_folder_in(&sb.state, None, repo.clone()).unwrap();
        let ws_name = sb.state.get_settings().workspaces[0].name.clone();
        let fake = detached_core::testutil::fake_pg();
        let def = Definition {
            name: "web".into(),
            command: format!("'{}' listen", fake.display()),
            ready: Some("^listening".into()),
            ..Default::default()
        };
        processes::save(&sb.state, &checkout, &def).unwrap();

        host.update(|cx| crate::init(Arc::new(sb.state), cx));
        crate::wait_until(&mut host, |cx| {
            crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
        });
        let started = host.update(|cx| proc::start(cx, &repo, "web", false));
        host.foreground_executor().block_test(started).unwrap();
        crate::wait_until(&mut host, |cx| {
            proc::get(cx, &repo, "web").is_some_and(|p| p.read(cx).ready)
        });
        let port: u16 = host.read(|cx| {
            proc::get(cx, &repo, "web")
                .unwrap()
                .read(cx)
                .log
                .iter()
                .find_map(|line| line.trim().strip_prefix("listening ")?.parse().ok())
                .expect("listening line in log")
        });
        // A socket owned by this process itself must be excluded.
        let own = TcpListener::bind("127.0.0.1:0").unwrap();
        let own_port = own.local_addr().unwrap().port();

        let remote = host.read(|server| {
            cx.update(|cx| Remote::loopback("home".into(), workspace.clone(), server, cx))
        });
        crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
        let scope = cx.read(|cx| remote.read(cx).scope().clone());
        let resource = cx.update(|cx| listening(cx, scope));
        let held = cx.update(|cx| Interest::new(resource.clone(), cx));
        crate::wait_until(cx, |cx| {
            held.loaded(cx).and_then(|r| r.value.as_ref()).is_some()
        });

        let listed = cx.read(|cx| resource.read(cx).value.clone().unwrap());
        assert!(!listed.iter().any(|p| p.port == own_port));
        let found = listed
            .iter()
            .find(|p| p.port == port)
            .expect("fake process port listed");
        assert!(found.forwardable);
        assert_eq!(found.addr, IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(
            found.owner,
            Owner::Process {
                workspace: ws_name,
                repo: repo.clone(),
                name: "web".into(),
                ready: true,
            }
        );

        let stopped = host.update(|cx| proc::stop(cx, &repo, "web", false));
        host.foreground_executor().block_test(stopped).unwrap();
        // Polled resource picks up the stopped process on the next 3 s tick while held.
        cx.executor().advance_clock(POLL);
        crate::wait_until(cx, |cx| {
            resource
                .read(cx)
                .value
                .as_ref()
                .is_some_and(|v| !v.iter().any(|p| p.port == port))
        });
        drop(held);
        let at_before = cx.read(|cx| resource.read(cx).at);
        cx.executor().advance_clock(POLL * 2);
        cx.run_until_parked();
        assert_eq!(cx.read(|cx| resource.read(cx).at), at_before);
    }
}
