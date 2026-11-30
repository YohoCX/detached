use std::rc::Rc;

use detached_core::error::{Error, Result};
use detached_remote::{BytePipe, EndpointAddr, Link, Relays, Roster, SecretKey, TransportAddr};
use futures::StreamExt;
use futures::channel::mpsc;
use futures::future::{Either, select};
use futures::lock::Mutex;
use gpui_kit::{App, Entity, Global, Task};
use kernel::activity::Activity;
use kernel::calls::{self, Machine, Pipe, ScopeId};
use kernel::remote::{Remote, devices};
use kernel::settings::Settings;
use kernel::{blocking, core};

pub const RELAY_BLOCK: &str = "remote_relays";

#[derive(Default)]
struct Transport {
    client: Rc<Mutex<Option<Link>>>,
    host: Rc<Mutex<Option<Link>>>,
}

impl Global for Transport {}

pub fn install(cx: &mut App) {
    cx.set_global(Transport::default());
    let (mut changed, mut changes) = mpsc::channel(1);
    let mut settings_changed = changed.clone();
    let roster = devices::observe(cx, move |_| _ = changed.try_send(()));
    let settings = cx.observe(&Settings::global(cx), move |_, _| {
        _ = settings_changed.try_send(());
    });
    let load = devices::local(cx, devices::Command::List);
    cx.spawn(async move |cx| {
        let _observers = (roster, settings);
        if let Err(error) = load.await {
            cx.update(|cx| report(&error, cx));
        }
        let mut active: Option<(Relays, Roster)> = None;
        loop {
            let next = cx.update(|cx| {
                let devices = devices::snapshot(cx)?;
                let settings = Settings::global(cx);
                let settings = settings.read(cx);
                let revision = settings.revision()?;
                let relays = settings.block::<Relays>(RELAY_BLOCK).unwrap_or_default();
                let roster = Roster {
                    revision: devices.revision,
                    enabled: devices.enabled,
                    devices: devices
                        .paired
                        .keys()
                        .filter_map(|id| id.parse().ok())
                        .collect(),
                };
                Some((relays, roster, revision))
            });
            if let Some((relays, roster, revision)) = next
                && !active.as_ref().is_some_and(|(r, d)| r == &relays && d == &roster)
                && (roster.enabled || !relays.owned.is_empty() || active.is_some())
            {
                match cx.update(|cx| host(cx)).await {
                    Ok(link) => {
                        link.sync_roster(relays.owned.clone(), roster.clone());
                        if roster.enabled
                            && active.as_ref().is_some_and(|(previous, _)| previous != &relays)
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
            if changes.next().await.is_none() {
                break;
            }
        }
    })
    .detach();
}

pub fn client(cx: &App) -> Task<Result<Link>> {
    endpoint(false, cx)
}

pub fn host(cx: &App) -> Task<Result<Link>> {
    endpoint(true, cx)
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
    cx.spawn(async move |cx| {
        let mut link = link.lock().await;
        if let Some(link) = &*link {
            return Ok(link.clone());
        }
        let (key, relays) = cx
            .update(|cx| {
                blocking::run(cx, move || {
                    if serve {
                        return Ok((host_key(&state.data_dir)?, no_relays()));
                    }
                    let slot = format!("remote-endpoint:{}", state.data_dir.display());
                    let key = match state.tokens.get(&slot)? {
                        Some(raw) => serde_json::from_str(&raw)?,
                        None => {
                            let key = SecretKey::generate();
                            state.tokens.set(&slot, &serde_json::to_string(&key)?)?;
                            key
                        }
                    };
                    let relays = detached_core::api::get_settings(&state)
                        .block::<Relays>(RELAY_BLOCK)
                        .unwrap_or_default();
                    Ok::<_, Error>((key, relays))
                })
            })
            .await?;
        let (started, mut incoming) = Link::bind(key, relays, calls::MAX_FRAME).await.map_err(other)?;
        if serve {
            cx.spawn(async move |cx| {
                while let Some(request) = incoming.recv().await {
                    cx.update(|cx| {
                        calls::serve(cx, pipe(request.pipe), request.peer.to_string()).detach();
                    });
                }
            })
            .detach();
        }
        *link = Some(started.clone());
        Ok(started)
    })
}

pub fn connect(addr: EndpointAddr, workspace: String, cx: &mut App) -> Entity<Remote> {
    let id = addr.id.to_string();
    let scope = ScopeId {
        machine: Machine::Host(id.clone()),
        workspace: workspace.clone(),
    };
    let app = cx.to_async();
    Remote::connect(
        id,
        workspace,
        move || {
            let addr = app.update(|cx| {
                let mut addr = addr.clone();
                if let Some(urls) = Settings::in_scope(cx, &scope)
                    .and_then(|settings| settings.block::<Relays>(RELAY_BLOCK))
                    .and_then(|relays| relays.urls().ok())
                {
                    addr.addrs.retain(|addr| !addr.is_relay());
                    addr.addrs.extend(urls.into_iter().map(TransportAddr::Relay));
                }
                addr
            });
            let link = app.update(|cx| client(cx));
            async move { open(&link.await?, addr).await }
        },
        cx,
    )
}

pub async fn open(link: &Link, addr: EndpointAddr) -> Result<Pipe> {
    link.open(addr).await.map(pipe).map_err(other)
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
    Error::Other(error.to_string())
}

fn report(error: &Error, cx: &mut App) {
    Activity::global(cx).update(cx, |activity, cx| {
        activity.say(&format!("Remote transport: {error}"), true, cx);
    });
}

fn host_key(data: &std::path::Path) -> Result<SecretKey> {
    use std::fs::{self, File};
    use std::io::{ErrorKind, Read, Write};

    let path = data.join("remote-endpoint.key");
    let read = |mut file: File| {
        let metadata = file.metadata()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            if metadata.permissions().mode() & 0o077 != 0 {
                return Err(Error::Other("Host endpoint key must be private".into()));
            }
        }
        if metadata.len() != 32 {
            return Err(Error::Other("Invalid host endpoint key".into()));
        }
        let mut bytes = [0; 32];
        file.read_exact(&mut bytes)?;
        Ok(SecretKey::from_bytes(&bytes))
    };
    match File::open(&path) {
        Ok(file) => return read(file),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }

    fs::create_dir_all(data)?;
    let key = SecretKey::generate();
    let mut temp = tempfile::NamedTempFile::new_in(data)?;
    temp.write_all(&key.to_bytes())?;
    temp.as_file().sync_all()?;
    match temp.persist_noclobber(&path) {
        Ok(_) => {
            File::open(data)?.sync_all()?;
            Ok(key)
        }
        Err(error) if error.error.kind() == ErrorKind::AlreadyExists => read(File::open(path)?),
        Err(error) => Err(error.error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_host_identity_survives_restart_and_a_damaged_key_is_refused() {
        let data = tempfile::tempdir().unwrap();
        let key = host_key(data.path()).unwrap();
        assert_eq!(host_key(data.path()).unwrap().public(), key.public());
        let path = data.path().join("remote-endpoint.key");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::fs::write(path, b"damaged").unwrap();
        assert!(host_key(data.path()).is_err());
    }
}
