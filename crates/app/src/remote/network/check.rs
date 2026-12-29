//! Measures the way out of here and says it in words.

use std::collections::BTreeMap;

use detached_core::error::{Error, Result};
use detached_remote::{EndpointId, PathKind, Relays};
use gpui_kit::{
    App, AppContext, Context, Entity, IntoElement, ParentElement, Render, Task, Window,
};
use kernel::calls::Scope;
use kernel::remote::{LinkState, NetEndpoint};
use kit::Tone;
use kit::basis::{row, small, spinner};
use kit::patterns::{said, setting, settings};

use super::relays;
use crate::remote::{
    self, HostView, PathInfo, RemoteHooks, Transport, host_for, live_path, live_route, other,
    relay_display_name,
};
use crate::util::LOCAL_NAME;

pub(super) struct Check {
    scope: Scope,
    /// What it is busy with.
    busy: Option<&'static str>,
    here: Option<NetEndpoint>,
    there: Option<NetEndpoint>,
    faults: Vec<String>,
    _task: Option<Task<()>>,
}

pub(super) fn check(scope: Scope, cx: &mut App) -> Entity<Check> {
    cx.new(|cx| {
        let mut check = Check {
            scope,
            busy: None,
            here: None,
            there: None,
            faults: vec![],
            _task: None,
        };
        check.run(cx);
        check
    })
}

impl Check {
    fn run(&mut self, cx: &mut Context<Self>) {
        self.busy = Some("Measuring");
        let mine = !self.scope.id().is_local();
        let here = mine.then(|| remote::check_client_network(relays(&self.scope, cx), cx));
        let there = self.scope.check_network(cx);
        self._task = Some(cx.spawn(async move |this, cx| {
            let here = async {
                match here {
                    Some(check) => Some(check.await),
                    None => None,
                }
            };
            let (here, there) = futures::join!(here, there);
            let direct = this.update(cx, |this, cx| {
                match (here, there) {
                    (Some(here), there) => {
                        this.here = this.kept(here, LOCAL_NAME);
                        this.there = this.kept(there, "The other one");
                    }
                    (None, there) => this.here = this.kept(there, LOCAL_NAME),
                }
                let host = host_for(this.scope.id(), cx)?;
                let relayed = path(&host, cx).is_some_and(|p| p.kind == PathKind::Relayed);
                relayed.then(|| {
                    this.busy = Some("Trying the direct way");
                    cx.notify();
                    try_direct(&host.id, cx)
                })
            });
            if let Ok(Some(direct)) = direct {
                let direct = direct.await;
                _ = this.update(cx, |this, _| this.kept(direct, "The direct way"));
            }
            _ = this.update(cx, |this, cx| {
                this.busy = None;
                cx.notify();
            });
        }));
    }

    fn kept<T>(&mut self, got: detached_core::error::Result<T>, of: &str) -> Option<T> {
        got.map_err(|e| self.faults.push(format!("{of}: {e}"))).ok()
    }

    fn net(&self) -> Option<&NetEndpoint> {
        match self.scope.id().is_local() {
            true => self.here.as_ref(),
            false => self.there.as_ref(),
        }
    }

    fn latencies(&self) -> BTreeMap<String, u32> {
        self.net()
            .into_iter()
            .flat_map(|net| &net.relay_latencies)
            .filter_map(|(url, ms)| Some((url.clone(), (*ms)?)))
            .collect()
    }

    fn relay_errors(&self) -> BTreeMap<String, String> {
        self.net()
            .map(|net| net.relay_errors.clone())
            .unwrap_or_default()
    }
}

impl Render for Check {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let faults = (self.faults.iter().enumerate())
            .map(|(n, e)| said(("network.check.fault", n), e.clone(), Tone::Bad));
        if let Some(busy) = self.busy {
            let line = row()
                .child(spinner(Tone::Runs.color(cx)))
                .child(small(busy));
            return settings().child(line);
        }
        let host = host_for(self.scope.id(), cx);
        let (title, detail, tone) = verdict(
            self.scope.id().is_local(),
            host.as_ref(),
            self.here.as_ref(),
            self.there.as_ref(),
            cx,
        );
        let ways = [
            Some(("network.check.here", LOCAL_NAME.to_owned(), &self.here)),
            host.map(|h| ("network.check.there", h.name, &self.there)),
        ];
        let ways = ways.into_iter().flatten().filter_map(|(id, name, net)| {
            Some(setting((id, 0usize), name).says(id, way_out(net.as_ref()?)))
        });
        let relays = speeds_with(
            &relays(&self.scope, cx),
            &self.latencies(),
            &self.relay_errors(),
        );
        let relays = relays
            .into_iter()
            .enumerate()
            .map(|(n, (name, line, tone))| {
                setting(("network.check.relay.row", n), name)
                    .says(("network.check.relay", n), line)
                    .tone(tone)
            });
        settings()
            .child(
                setting("network.verdict.row", title)
                    .says("network.verdict", detail)
                    .tone(tone),
            )
            .children(ways)
            .children(relays)
            .children(faults)
    }
}

fn path(host: &HostView, cx: &App) -> Option<PathInfo> {
    (host.state == LinkState::Online)
        .then(|| live_path(&host.id, cx).or_else(|| host.path.clone()))
        .flatten()
}

fn way_out(net: &NetEndpoint) -> &'static str {
    let varies = [net.mapping_varies_v4, net.mapping_varies_v6];
    match (net.udp_v4 || net.udp_v6, varies.contains(&Some(true))) {
        (false, _) => "Its network blocks direct traffic (UDP); relays work over port 443",
        (true, true) => "Open; its router changes the port for every address",
        (true, false) => "Open",
    }
}

/// Why the traffic goes through a relay.
fn why(here: &NetEndpoint, there: Option<&NetEndpoint>) -> &'static str {
    let open = |net: &NetEndpoint| net.udp_v4 || net.udp_v6;
    let varies = |net: &NetEndpoint| {
        net.mapping_varies_v4 == Some(true) || net.mapping_varies_v6 == Some(true)
    };
    match there {
        _ if !open(here) => "The network here blocks direct traffic",
        Some(there) if !open(there) => "The other network blocks direct traffic",
        Some(there) if varies(here) && varies(there) => {
            "Both routers change the port for every address"
        }
        _ => "The two could not reach each other directly",
    }
}

fn verdict(
    local: bool,
    host: Option<&HostView>,
    here: Option<&NetEndpoint>,
    there: Option<&NetEndpoint>,
    cx: &App,
) -> (String, String, Tone) {
    if !local {
        let Some(host) = host.filter(|h| h.state == LinkState::Online) else {
            return (
                "Not connected".into(),
                "Nothing can be measured until it answers".into(),
                Tone::Bad,
            );
        };
        if let Some(path) = path(host, cx) {
            let ms = path
                .latency_ms
                .map_or(String::new(), |ms| format!(", {ms} ms"));
            if path.kind != PathKind::Relayed {
                let detail = "Nothing stands between the two computers".into();
                return (format!("Direct{ms}"), detail, Tone::Dim);
            }
            let via = live_route(&host.id, cx).map_or("a relay".into(), |r| relay_display_name(&r));
            let why = here.map_or("The two could not reach each other directly", |here| {
                why(here, there)
            });
            let detail =
                format!("{why}. Traffic stays sealed. A relay of your own nearby is faster");
            return (format!("Through {via}{ms}"), detail, Tone::Dim);
        }
    }
    let net = if local { here } else { there };
    match net {
        None => (
            "Could not measure".into(),
            if local {
                "Check that this computer is online"
            } else {
                "Check that it is online"
            }
            .into(),
            Tone::Bad,
        ),
        Some(net) if net.udp_v4 || net.udp_v6 => (
            "Good".into(),
            if local {
                "Others reach this computer directly once they have met through a relay"
            } else {
                "Others reach it directly once they have met through a relay"
            }
            .into(),
            Tone::Dim,
        ),
        Some(_) => (
            "Relays only".into(),
            if local {
                "The network here blocks direct traffic"
            } else {
                "Its network blocks direct traffic"
            }
            .into(),
            Tone::Waits,
        ),
    }
}

#[cfg(test)]
fn speeds(relays: &Relays, latencies: &BTreeMap<String, u32>) -> Vec<(String, String)> {
    speeds_with(relays, latencies, &BTreeMap::new())
        .into_iter()
        .map(|(name, line, _)| (name, line))
        .collect()
}

/// Every relay in use with how fast it answers; the public ones as one, by the fastest.
fn speeds_with(
    relays: &Relays,
    latencies: &BTreeMap<String, u32>,
    errors: &BTreeMap<String, String>,
) -> Vec<(String, String, Tone)> {
    let owned = |url: &str| relays.owned.iter().any(|r| r.url.as_str() == url);
    let public = (latencies.iter())
        .filter(|(url, _)| !owned(url))
        .map(|(_, ms)| *ms)
        .min();
    let mut all: Vec<_> = (relays.owned.iter())
        .map(|r| {
            let url = r.url.as_str();
            (
                relay_display_name(url),
                latencies.get(url).copied(),
                errors.get(url).cloned(),
            )
        })
        .collect();
    if relays.public {
        all.push(("Public relays".into(), public, None));
    }
    let fastest = all
        .iter()
        .filter(|(_, _, err)| err.is_none())
        .filter_map(|(_, ms, _)| *ms)
        .min();
    let several = all.len() > 1;
    all.into_iter()
        .map(|(name, ms, err)| match err {
            Some(err) => {
                let line = match ms {
                    Some(ms) => format!("{ms} ms · {err}"),
                    None => err,
                };
                (name, line, Tone::Bad)
            }
            None => {
                let line = match ms {
                    None => "No answer".into(),
                    Some(ms) if several && Some(ms) == fastest => format!("{ms} ms, the fastest"),
                    Some(ms) => format!("{ms} ms"),
                };
                (name, line, Tone::Dim)
            }
        })
        .collect()
}

fn try_direct(host_id: &str, cx: &App) -> Task<Result<String>> {
    if let Some(check) = cx
        .try_global::<RemoteHooks>()
        .and_then(|h| h.direct_check.as_ref())
    {
        return check(host_id, cx);
    }
    let link = cx
        .try_global::<Transport>()
        .and_then(|t| t.client.try_lock()?.clone());
    let id = host_id.parse::<EndpointId>().map_err(other);
    cx.spawn(async move |_| {
        let link = link.ok_or_else(|| Error::Other("No live connection to the host".into()))?;
        link.try_direct(id?).await.map_err(other)
    })
}

#[cfg(test)]
mod tests {
    use detached_remote::{OwnedRelay, SecretKey};

    use super::*;

    #[test]
    fn the_reason_of_a_relay_names_the_side_that_blocks() {
        let blocked = NetEndpoint::default();
        let open = NetEndpoint {
            udp_v4: true,
            ..NetEndpoint::default()
        };
        let varies = NetEndpoint {
            mapping_varies_v4: Some(true),
            ..open.clone()
        };
        assert!(why(&blocked, None).contains("here blocks"));
        assert!(why(&open, Some(&blocked)).contains("other network"));
        assert!(why(&varies, Some(&varies)).contains("Both routers"));
        assert!(why(&open, Some(&open)).contains("could not reach"));
        assert_eq!(way_out(&open), "Open");
    }

    #[test]
    fn public_relays_count_as_one_and_only_when_on() {
        let mut relays = Relays {
            public: true,
            owned: vec![OwnedRelay {
                url: "https://relay.example.dev".parse().unwrap(),
                id: SecretKey::generate().public(),
            }],
        };
        let latencies = [
            ("https://relay.example.dev/".to_owned(), 18),
            ("https://one.example.org/".to_owned(), 270),
            ("https://two.example.org/".to_owned(), 190),
        ]
        .into();
        let lines = speeds(&relays, &latencies);
        assert_eq!(lines[0].1, "18 ms, the fastest");
        assert_eq!(lines[1], ("Public relays".into(), "190 ms".into()));
        relays.public = false;
        assert_eq!(speeds(&relays, &latencies).len(), 1);
    }

    #[test]
    fn a_refusing_own_relay_shows_its_error_and_is_not_fastest() {
        let url = "https://relay.example.dev/";
        let refused = "It does not know this computer any more, add it again";
        let relays = Relays {
            public: true,
            owned: vec![OwnedRelay {
                url: url.parse().unwrap(),
                id: SecretKey::generate().public(),
            }],
        };
        let latencies = [
            (url.to_owned(), 18),
            ("https://one.example.org/".to_owned(), 190),
        ]
        .into();
        let errors = [(url.to_owned(), refused.to_owned())].into();
        let lines = speeds_with(&relays, &latencies, &errors);
        assert_eq!(
            lines[0],
            (
                "relay.example.dev".into(),
                format!("18 ms · {refused}"),
                Tone::Bad
            )
        );
        assert_eq!(
            lines[1],
            (
                "Public relays".into(),
                "190 ms, the fastest".into(),
                Tone::Dim
            )
        );
    }
}
