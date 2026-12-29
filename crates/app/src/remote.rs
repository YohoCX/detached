mod api;
mod host_update;
mod hosts;
mod machines;
mod nat;
mod network;
pub mod pair;
pub mod ports;
mod register;
mod state;

pub use api::*;

use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;

use detached_core::error::{Error, Result};
use detached_remote::{
    BytePipe, EndpointAddr, EndpointId, Incoming, Link, NetworkReport, OwnedRelay, RelayUrl,
    Relays, Roster, SecretKey, TransportAddr,
};
use futures::StreamExt;
use futures::channel::mpsc;
use futures::future::{Either, select};
use futures::lock::Mutex;
use gpui_kit::{App, Entity, Global, Task};
use kernel::calls::{self, Pipe, ScopeId};
use kernel::remote::{HostInfo, NetEndpoint, Version, devices};
use kernel::settings::Settings;
use kernel::{blocking, core};

struct GlobalHosts(Entity<Hosts>);

impl Global for GlobalHosts {}

pub fn register(cx: &mut App) -> Vec<crate::actions::Registration> {
    register::register(cx)
}

fn transport_path(peer: EndpointId, cx: &App) -> Option<detached_remote::Path> {
    let transport = cx.try_global::<Transport>()?;
    let guard = transport.client.try_lock()?;
    guard.as_ref()?.path(peer)
}

type RelayProbeFn = Rc<dyn Fn(RelayUrl) -> Result<RelayProbe>>;
type StartLoginFn = Rc<dyn Fn(bool) -> Result<()>>;
type NetworkCheckFn = Rc<dyn Fn(&App) -> Task<Result<NetEndpoint>>>;
type DirectCheckFn = Rc<dyn Fn(&str, &App) -> Task<Result<String>>>;

#[derive(Default)]
struct RemoteHooks {
    relay_probe: Option<RelayProbeFn>,
    client_network: Option<NetEndpoint>,
    network_check: Option<NetworkCheckFn>,
    direct_check: Option<DirectCheckFn>,
    start_at_login: Option<StartLoginFn>,
}

impl Global for RemoteHooks {}

fn net_endpoint(report: NetworkReport, link: &Link) -> NetEndpoint {
    NetEndpoint {
        udp_v4: report.udp_v4,
        udp_v6: report.udp_v6,
        mapping_varies_v4: report.mapping_varies_v4,
        mapping_varies_v6: report.mapping_varies_v6,
        preferred_relay: report.preferred_relay,
        relay_latencies: report.relay_latencies,
        relay_errors: link.relay_errors(),
    }
}

fn check_network(link: Task<Result<Link>>, relays: Relays, cx: &App) -> Task<Result<NetEndpoint>> {
    cx.spawn(async move |_| {
        let link = link.await?;
        let report = link.check_network(relays).await.map_err(other)?;
        Ok(net_endpoint(report, &link))
    })
}

#[derive(Default)]
struct Transport {
    client: Rc<Mutex<Option<Link>>>,
    host: Rc<Mutex<Option<Link>>>,
}

impl Global for Transport {}

fn install_inner(service: bool, cx: &mut App) {
    cx.set_global(Transport::default());
    restore_hosts(cx);
    kernel::remote::serve_info(
        move |cx| {
            let (endpoint_id, network) = cx
                .try_global::<Transport>()
                .and_then(|t| {
                    t.host.try_lock().and_then(|g| {
                        let link = g.as_ref()?;
                        let id = link.id().to_string();
                        Some((Some(id), net_endpoint(link.network_report(), link)))
                    })
                })
                .unwrap_or_default();
            HostInfo {
                endpoint_id,
                version: Version::current().build,
                service_active: service,
                network,
                ..HostInfo::default()
            }
        },
        cx,
    );
    kernel::remote::serve_network_check(
        |cx| {
            let relays = Settings::global(cx)
                .read(cx)
                .block::<Relays>(RELAY_BLOCK)
                .unwrap_or_default();
            let link = cx
                .global::<Transport>()
                .host
                .try_lock()
                .and_then(|g| g.clone())
                .map_or_else(|| client(cx), |link| Task::ready(Ok(link)));
            check_network(link, relays, cx)
        },
        cx,
    );
    devices::serve_invite_routes(
        |revision, ttl, cx| {
            let settings = Settings::global(cx).read(cx);
            let relays = settings.block::<Relays>(RELAY_BLOCK).unwrap_or_default();
            let roster = devices::snapshot(cx).map(|d| roster_of(&d));
            let link = host(cx);
            cx.spawn(async move |_| {
                let link = link.await.ok()?;
                Some(pair::sync_invite_routes(&link, &relays, roster, revision, ttl).await)
            })
        },
        cx,
    );
    kernel::remote::serve_relay_enroll(
        |url, id, code, cx| {
            let link = host(cx);
            cx.spawn(async move |_| {
                let url: RelayUrl = url.parse().map_err(other)?;
                let id: EndpointId = id.parse().map_err(other)?;
                let link = link.await?;
                link.enroll(OwnedRelay { url, id }, &code)
                    .await
                    .map_err(other)
            })
        },
        cx,
    );
    let (mut changed, mut changes) = mpsc::channel(1);
    let mut settings_changed = changed.clone();
    let roster = devices::observe(cx, move |_| _ = changed.try_send(()));
    let settings = cx.observe(&Settings::global(cx), move |_, _| {
        _ = settings_changed.try_send(());
    });
    let client_link = cx.global::<Transport>().client.clone();
    let load = devices::local(cx, devices::Command::List);
    kernel::spawn(cx, async move |cx| {
        let _observers = (roster, settings);
        if let Err(error) = load.await {
            cx.update(|cx| report(&error, cx));
        }
        let mut active: Option<(Relays, Roster)> = None;
        let mut client_relays: Option<Relays> = None;
        loop {
            let next = cx.update(|cx| {
                let settings = Settings::global(cx);
                let settings = settings.read(cx);
                let revision = settings.revision()?;
                let relays = settings.block::<Relays>(RELAY_BLOCK).unwrap_or_default();
                let roster = devices::snapshot(cx).map(|d| Roster {
                    revision: d.revision,
                    enabled: d.enabled,
                    devices: d.paired.keys().filter_map(|id| id.parse().ok()).collect(),
                });
                Some((relays, roster, revision))
            });
            if let Some((relays, roster, revision)) = next {
                sync_client(&client_link, &mut client_relays, &relays, cx).await;
                if let Some(roster) = roster
                    && !active
                        .as_ref()
                        .is_some_and(|(r, d)| r == &relays && d == &roster)
                    && (roster.enabled || !relays.owned.is_empty() || active.is_some())
                {
                    match cx.update(|cx| host(cx)).await {
                        Ok(link) => {
                            link.sync_roster(relays.owned.clone(), roster.clone());
                            if roster.enabled
                                && active
                                    .as_ref()
                                    .is_some_and(|(previous, _)| previous != &relays)
                            {
                                let delivery =
                                    cx.update(|cx| kernel::remote::wait_for_settings(revision, cx));
                                match select(delivery, changes.next()).await {
                                    Either::Left(_) => {}
                                    Either::Right((Some(()), _)) => continue,
                                    Either::Right((None, _)) => break,
                                }
                            }
                            let routes = if roster.enabled {
                                relays.clone()
                            } else {
                                no_relays()
                            };
                            match link.set_relays(routes).await {
                                Ok(()) => active = Some((relays, roster)),
                                Err(error) => cx.update(|cx| report(&other(error), cx)),
                            }
                        }
                        Err(error) => cx.update(|cx| report(&error, cx)),
                    }
                }
            }
            if changes.next().await.is_none() {
                break;
            }
        }
    })
    .detach();
}

async fn sync_client(
    slot: &Mutex<Option<Link>>,
    current: &mut Option<Relays>,
    relays: &Relays,
    cx: &mut gpui_kit::AsyncApp,
) {
    if current.as_ref() != Some(relays)
        && let Some(link) = slot.lock().await.clone()
    {
        match link.set_relays(relays.clone()).await {
            Ok(()) => *current = Some(relays.clone()),
            Err(error) => cx.update(|cx| report(&other(error), cx)),
        }
    }
}

fn watch_blocks(cx: &mut App) {
    fn check(cx: &mut App) {
        Settings::check_block::<hosts::SavedHosts>(hosts::HOSTS_BLOCK, cx);
        Settings::check_block::<Relays>(RELAY_BLOCK, cx);
    }
    check(cx);
    cx.observe(&Settings::global(cx), |_, cx| check(cx))
        .detach();
}

fn roster_of(devices: &devices::Devices) -> Roster {
    Roster {
        revision: devices.revision,
        enabled: devices.enabled,
        devices: devices
            .paired
            .keys()
            .filter_map(|id| id.parse().ok())
            .collect(),
    }
}

fn free_udp_port() -> Option<u16> {
    let sock = std::net::UdpSocket::bind((std::net::Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    Some(sock.local_addr().ok()?.port())
}

fn host_key(data: &Path) -> Result<SecretKey> {
    let key = detached_core::remote::host_key(data, || SecretKey::generate().to_bytes())?;
    Ok(SecretKey::from_bytes(&key))
}

fn endpoint(serve: bool, cx: &App) -> Task<Result<Link>> {
    let Some(transport) = cx.try_global::<Transport>() else {
        return Task::ready(Err(Error::Other("Remote transport is unavailable".into())));
    };
    let link = if serve {
        transport.host.clone()
    } else {
        transport.client.clone()
    };
    let state = core(cx).clone();
    kernel::spawn_or(
        cx,
        || Err(kernel::app_closed()),
        async move |cx| {
            let mut link = link.lock().await;
            if let Some(link) = &*link {
                return Ok(link.clone());
            }
            let data_dir = state.data_dir.clone();
            let (key, saved_port, preferred, relays, saved_nat) = cx
                .update(|cx| {
                    blocking::run(cx, move || {
                        if serve {
                            let saved = detached_core::remote::host_port(&state.data_dir);
                            // pick one port upfront so first start binds IPv4 and IPv6 together
                            let preferred = saved.or_else(free_udp_port);
                            return Ok((
                                host_key(&state.data_dir)?,
                                saved,
                                preferred,
                                no_relays(),
                                BTreeMap::new(),
                            ));
                        }
                        let slot = format!("remote-endpoint:{}", state.data_dir.display());
                        let key = match state.tokens.get(&slot)? {
                            Some(raw) => serde_json::from_str(&raw).map_err(|e| {
                                Error::Other(format!("Credential store: invalid key ({e})"))
                            })?,
                            None => {
                                let key = SecretKey::generate();
                                state.tokens.set(&slot, &serde_json::to_string(&key)?)?;
                                key
                            }
                        };
                        let settings = state.get_settings();
                        let relays = settings.block::<Relays>(RELAY_BLOCK).unwrap_or_default();
                        Ok::<_, Error>((key, None, None, relays, nat::load(&state)))
                    })
                })
                .await?;
            let (started, mut incoming) = Link::bind_port(key, relays, calls::MAX_FRAME, preferred)
                .await
                .map_err(|e| Error::Other(format!("Local network error: {e:#}")))?;
            if serve
                && saved_port.is_none()
                && let Some(port) = started.bound_port()
            {
                let _ = cx
                    .update(|cx| {
                        blocking::run(cx, move || {
                            detached_core::remote::save_host_port(&data_dir, port)
                        })
                    })
                    .await;
            }
            if serve {
                let mut relay_sync = started.watch_relay_sync();
                cx.update(|cx| {
                    kernel::spawn(cx, async move |cx| {
                        while relay_sync.changed().await.is_ok() {
                            cx.update(|cx| {
                                Hosts::global(cx).update(cx, |_, cx| cx.notify());
                            });
                        }
                    })
                    .detach();
                    kernel::spawn(cx, async move |cx| {
                        while let Some(request) = incoming.recv().await {
                            match request {
                                Incoming::Pipe { peer, pipe: bytes } => {
                                    cx.update(|cx| {
                                        calls::serve(cx, pipe(bytes), peer.to_string()).detach();
                                    });
                                }
                                Incoming::Tcp(request) => {
                                    let peer = request.peer().to_string();
                                    let port = request.port();
                                    match cx.update(|cx| kernel::remote::admit_tcp(cx, &peer, port))
                                    {
                                        Ok(mut lost) => {
                                            let mut tunnel = request.accept();
                                            cx.spawn(async move |_| {
                                                _ = select(&mut tunnel, &mut lost).await;
                                            })
                                            .detach();
                                        }
                                        Err(error) => request.refuse(&error.to_string()),
                                    }
                                }
                            }
                        }
                    })
                    .detach();
                });
            }
            if !serve {
                cx.update(|cx| nat::attach(&started, saved_nat, cx));
                cx.update(|cx| set_client_id(started.id().to_string(), cx));
            }
            *link = Some(started.clone());
            Ok(started)
        },
    )
}

fn update_relays(addr: &mut EndpointAddr, scope: &ScopeId, cx: &App) {
    if let Some(urls) = Settings::in_scope(cx, scope)
        .and_then(|settings| settings.block::<Relays>(RELAY_BLOCK))
        .and_then(|relays| relays.urls().ok())
    {
        addr.addrs.retain(|addr| !addr.is_relay());
        addr.addrs
            .extend(urls.into_iter().map(TransportAddr::Relay));
    }
}

fn pipe(BytePipe { tx, rx }: BytePipe) -> Pipe {
    Pipe { tx, rx }
}

fn no_relays() -> Relays {
    Relays {
        public: false,
        owned: Vec::new(),
    }
}

fn other(error: impl std::fmt::Display) -> Error {
    // With what it came from, which `anyhow` leaves out otherwise.
    Error::Other(format!("{error:#}"))
}

fn report(error: &Error, cx: &mut App) {
    kernel::activity::say(format!("Remote transport: {error}"), true, cx);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;
    use gpui_kit::TestAppContext;

    use super::*;

    #[test]
    fn the_words_of_an_endpoint_are_those_of_its_key() {
        let key = SecretKey::generate().public();
        assert_eq!(
            fingerprint_for(&key.to_string()),
            detached_remote::RelayIdentity::new(key).fingerprint
        );
    }

    #[gpui_kit::test]
    fn host_reuses_its_udp_port_across_restart_and_falls_back_when_taken(cx: &mut TestAppContext) {
        let Sandbox { dir: _dir, state } = Sandbox::new();
        let state = Arc::new(state);
        cx.executor().allow_parking();
        cx.update(|cx| {
            kernel::init(state, cx);
            cx.set_global(Transport::default());
        });

        let first = cx
            .foreground_executor()
            .block_test(cx.update(|cx| host(cx)))
            .unwrap();
        let id = first.id();
        let port = first.bound_port().expect("host binds a local UDP socket");
        assert_ne!(port, 0);
        for addr in first.addr().addrs {
            if let TransportAddr::Ip(ip) = addr {
                assert_eq!(ip.port(), port);
            }
        }
        cx.update(|cx| cx.set_global(Transport::default()));
        cx.foreground_executor().block_test(first.close());
        drop(first);

        let restarted = cx
            .foreground_executor()
            .block_test(cx.update(|cx| host(cx)))
            .unwrap();
        assert_eq!(restarted.id(), id);
        assert_eq!(restarted.bound_port(), Some(port));

        cx.update(|cx| cx.set_global(Transport::default()));
        let second = cx
            .foreground_executor()
            .block_test(cx.update(|cx| host(cx)))
            .unwrap();
        assert_eq!(second.id(), id);
        assert_ne!(second.bound_port(), Some(port));

        cx.update(|cx| cx.set_global(Transport::default()));
        cx.foreground_executor().block_test(second.close());
        cx.foreground_executor().block_test(restarted.close());
        drop((second, restarted));

        let reclaimed = cx
            .foreground_executor()
            .block_test(cx.update(|cx| host(cx)))
            .unwrap();
        assert_eq!(reclaimed.bound_port(), Some(port));
        cx.update(|cx| cx.set_global(Transport::default()));
        cx.foreground_executor().block_test(reclaimed.close());
        cx.update(kernel::end);
    }

    #[gpui_kit::test]
    fn client_relays_follow_settings_changes(cx: &mut TestAppContext) {
        use std::time::{Duration, Instant};

        use kernel::calls::{Scope, SettingsEdit};

        let sb = Sandbox::new();
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        sb.state.set_block(RELAY_BLOCK, no_relays()).unwrap();
        let Sandbox { dir: _dir, state } = sb;
        cx.executor().allow_parking();
        cx.update(|cx| {
            kernel::init(Arc::new(state), cx);
            install_inner(false, cx);
        });
        kernel::wait_until(cx, |cx| {
            Settings::global(cx).read(cx).revision().is_some()
                && devices::snapshot(cx).is_some()
                && !kernel::invalidate::rescanning(cx)
        });
        let bind = cx.update(|cx| client(cx));
        let link = cx.foreground_executor().block_test(bind).unwrap();
        assert!(link.relay_latencies().is_empty());

        let set = |cx: &mut TestAppContext, relays: &Relays| {
            let value = serde_json::to_value(relays).unwrap();
            let task = cx.update(|cx| {
                Scope::local(ws.clone()).edit_settings(cx, SettingsEdit::RemoteRelays(value))
            });
            cx.foreground_executor().block_test(task).unwrap();
            kernel::wait_until(cx, |cx| {
                Settings::global(cx)
                    .read(cx)
                    .block::<Relays>(RELAY_BLOCK)
                    .as_ref()
                    == Some(relays)
            });
        };
        let wait_link = |cx: &mut TestAppContext, what: &str, ok: &dyn Fn() -> bool| {
            let start = Instant::now();
            while !ok() {
                assert!(
                    start.elapsed() < detached_core::testutil::scaled(Duration::from_secs(5)),
                    "{what}: {:?}",
                    link.relay_latencies()
                );
                let tick = cx.executor().timer(Duration::from_millis(10));
                cx.foreground_executor().block_test(tick);
                cx.run_until_parked();
            }
        };

        let public = Relays {
            public: true,
            owned: Vec::new(),
        };
        set(cx, &public);
        wait_link(cx, "client did not enable public relays", &|| {
            !link.relay_latencies().is_empty()
        });
        assert!(
            cx.read(|cx| cx.global::<Transport>().host.try_lock().unwrap().is_none()),
            "host should stay unbound while access is off and no private relay is set"
        );
        set(cx, &no_relays());
        wait_link(cx, "client did not clear public relays", &|| {
            link.relay_latencies().is_empty()
        });

        let url: RelayUrl = "https://127.0.0.1:1/".parse().unwrap();
        let owned = Relays {
            public: false,
            owned: vec![OwnedRelay {
                url: url.clone(),
                id: SecretKey::generate().public(),
            }],
        };
        set(cx, &owned);
        wait_link(cx, "client did not add private relay", &|| {
            link.relay_latencies().contains_key(&url)
        });
        set(cx, &no_relays());
        wait_link(cx, "client did not remove private relay", &|| {
            link.relay_latencies().is_empty()
        });
        cx.update(kernel::end);
    }
}
