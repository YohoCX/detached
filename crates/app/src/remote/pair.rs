//! Pairing sheets: Connect to a host (Use Case 2) and Invite / Confirm device (Use Case 3).

mod confirm;
mod connect;
mod invite;
mod qr;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use detached_core::error::{Error, Result};
use detached_remote::{EndpointAddr, EndpointId, Link, RelayUrl, Relays, Roster, TransportAddr};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, AsyncApp, Bounds, Entity, Global, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, fill,
    point, px, size,
};
use kernel::activity::{Activity, Level, Notice, ToastAction};
use kernel::calls::{Pipe, WriteOutcome};
use kernel::remote::Remote;
use kernel::remote::devices::{self, AdmissionGrant, Command, Invite, InviteRoutes, Knock, Reply};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kernel::{blocking, core};

use self::confirm::ConfirmSheet;
use self::connect::ConnectSheet;
use self::invite::InviteSheet;
use super::{RELAY_BLOCK, host, host_key_id, roster_of};
use crate::window;
use kit::Tone;
use kit::basis::{body, row};
use kit::controls::Button;
use kit::fmt::count;
use kit::patterns::{Sheet, said, sheet};
use kit::theme::colors;
use kit::tokens::{radius, space};

pub const CONNECT_ID: &str = "remote.connect";
pub const INVITE_ID: &str = "remote.invite";
pub const CONFIRM_ID: &str = "remote.confirm";
/// Its name among what notices open.
const KNOCK: &str = "knock";
pub use detached_core::remote::{INVITE_PREFIX, Invitation};
pub use qr::QrMatrix;

const INVITE_LIFETIME: Duration = Duration::from_secs(300);

type PipeOpener = Rc<dyn Fn(&Invitation) -> Result<Pipe>>;

#[derive(Default)]
struct PairConfig {
    pipe_opener: Option<PipeOpener>,
    /// The code typed into a sheet that was closed.
    typed: Option<(connect::Way, String)>,
}

impl Global for PairConfig {}

pub fn set_pipe_opener(opener: impl Fn(&Invitation) -> Result<Pipe> + 'static, cx: &mut App) {
    cx.default_global::<PairConfig>().pipe_opener = Some(Rc::new(opener));
}

fn pipe_opener(cx: &App) -> Option<PipeOpener> {
    cx.try_global::<PairConfig>()?.pipe_opener.clone()
}

fn endpoint_addr(invitation: &Invitation) -> Option<EndpointAddr> {
    let id: EndpointId = invitation.host.parse().ok()?;
    let mut addr = EndpointAddr::new(id);
    for relay in &invitation.relays {
        if let Ok(url) = relay.parse::<RelayUrl>() {
            addr = addr.with_relay_url(url);
        }
    }
    for ip in &invitation.addrs {
        if let Ok(sock) = ip.parse::<SocketAddr>() {
            addr = addr.with_ip_addr(sock);
        }
    }
    Some(addr)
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
    if window::afloat(window, cx) == Some(CONNECT_ID) {
        return window::sink(window, cx);
    }
    let view = cx.new(|cx| ConnectSheet::new(window, cx));
    window::float(CONNECT_ID, view, window, cx);
}

pub fn open_invite(window: &mut Window, cx: &mut App) {
    let target = match super::active_host(cx) {
        Some(host) => InviteTarget::Remote {
            name: host.name,
            host_id: host.id,
            workspace: host.scope.workspace,
            remote: host.remote,
        },
        None => own(cx),
    };
    open_invite_for(target, window, cx);
}

pub fn open_invite_for(target: InviteTarget, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| InviteSheet::new(target, window, cx));
    window::float(INVITE_ID, view, window, cx);
}

pub fn open_confirm(target: InviteTarget, knock: Knock, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| ConfirmSheet::new(target, knock, window, cx));
    window::float(CONFIRM_ID, view, window, cx);
}

/// Compares the words with the device that wants in here.
fn compare(knock: &str, window: &mut Window, cx: &mut App) {
    let pending = devices::snapshot(cx).map(|d| d.pending).unwrap_or_default();
    // Told again when it is closed without an answer.
    cx.default_global::<Told>().0.remove(knock);
    if let Some(knock) = pending.into_iter().find(|k| k.id == knock) {
        open_confirm(own(cx), knock, window, cx);
    }
}

fn own(cx: &App) -> InviteTarget {
    InviteTarget::Local {
        name: own_name(),
        host_id: None,
        workspace: Workspace::get(cx).local_id().workspace.clone(),
    }
}

/// The notices of devices that wait for an answer.
#[derive(Default)]
struct Told(HashMap<String, u64>);

impl Global for Told {}

pub(super) fn watch_knocks(cx: &mut App) {
    crate::notices::opens(KNOCK, compare, cx);
    devices::observe(cx, tell_of_knocks).detach();
}

/// Tells of a device that waits for an answer while no sheet asks it.
fn tell_of_knocks(cx: &mut App) {
    let waits = devices::snapshot(cx).map(|d| d.pending).unwrap_or_default();
    let mut told = std::mem::take(&mut cx.default_global::<Told>().0);
    told.retain(|id, notice| {
        let on = waits.iter().any(|knock| knock.id == *id);
        if !on {
            Activity::global(cx).update(cx, |a, cx| a.dismiss(*notice, cx));
        }
        on
    });
    if !window::is_afloat(INVITE_ID, cx) && !window::is_afloat(CONFIRM_ID, cx) {
        for knock in waits {
            told.entry(knock.id.clone()).or_insert_with(|| {
                let open = ToastAction::Open {
                    what: KNOCK,
                    of: knock.id,
                };
                let notice = Notice {
                    level: Level::Warn,
                    title: format!("{} wants in", knock.name),
                    action: Some(("Compare".into(), open)),
                    ..Notice::default()
                };
                kernel::activity::notify(notice, cx)
            });
        }
    }
    cx.default_global::<Told>().0 = told;
}

fn relay_urls(relays: &Relays) -> Vec<String> {
    relays
        .urls()
        .unwrap_or_default()
        .into_iter()
        .map(|url| url.to_string())
        .collect()
}

pub(super) async fn sync_invite_routes(
    link: &Link,
    config: &Relays,
    roster: Option<Roster>,
    revision: u64,
    ttl: Duration,
) -> InviteRoutes {
    if let Some(roster) = roster {
        let _ = link.sync_roster_now(config.owned.clone(), roster).await;
    }
    invite_routes(link, config, revision, ttl)
}

fn invite_routes(link: &Link, config: &Relays, revision: u64, ttl: Duration) -> InviteRoutes {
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
    let expires_at = SystemTime::now() + ttl.min(INVITE_LIFETIME);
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
    let (relays_cfg, roster, data_dir) = cx.update(|cx| {
        let relays = Settings::global(cx)
            .read(cx)
            .block::<Relays>(RELAY_BLOCK)
            .unwrap_or_default();
        let roster = devices::snapshot(cx).map(|d| roster_of(&d));
        (relays, roster, core(cx).data_dir.clone())
    });
    let revision = roster.as_ref().map_or(0, |r| r.revision);
    let (resolved_id, routes) = if let Ok(link) = cx.update(|cx| host(cx)).await {
        let ttl = invite.ttl.map_or(INVITE_LIFETIME, Duration::from_secs);
        (
            link.id().to_string(),
            sync_invite_routes(&link, &relays_cfg, roster, revision, ttl).await,
        )
    } else {
        let id = match host_id {
            Some(id) => id,
            None => {
                cx.update(|cx| blocking::run(cx, move || host_key_id(&data_dir)))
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
        ttl: invite.ttl,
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
                ttl: invite.ttl,
            };
            (invite, inv)
        }
    };
    let encoded = invitation.encode()?;
    let qr = qr::encode(encoded.as_bytes()).ok();
    Ok((invite, encoded, qr, invitation.host))
}

/// A pairing sheet with `sub`, how it stands, over its body.
pub(crate) fn sheet_page(
    id: &'static str,
    title: impl Into<SharedString>,
    sub: impl IntoElement,
    body: impl IntoElement,
    acts: Vec<Button>,
) -> Sheet {
    let page = sheet(id, title, |window, cx| window::sink(window, cx));
    acts.into_iter()
        .fold(page.child(sub).child(body), Sheet::act)
}

/// The words two people read to each other, large.
pub(crate) fn words_shown(id: &'static str, words: &[String; 4], cx: &App) -> impl IntoElement {
    row()
        .id(id)
        .test_support()
        .aria_label(words.join(" · "))
        .flex_wrap()
        .children(words.iter().cloned().map(|word| {
            div()
                .px(space::MD)
                .py(space::SM)
                .rounded(radius::TILE)
                .bg(colors(cx).code)
                .child(body(word).strong())
        }))
}

pub(crate) fn deadline_from(ttl: Option<u64>, expires_at: SystemTime, cx: &App) -> Instant {
    let remaining = match ttl {
        Some(secs) => Duration::from_secs(secs),
        None => expires_at
            .duration_since(SystemTime::now())
            .unwrap_or_default(),
    }
    .min(INVITE_LIFETIME);
    cx.background_executor().now() + remaining
}

fn unix_secs(time: SystemTime) -> Option<u64> {
    time.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
}

pub(crate) fn countdown(remaining: Duration) -> String {
    let secs = remaining.as_secs() as usize;
    let left = match secs > 60 {
        true => count(secs.div_ceil(60), "more minute", "more minutes"),
        false => count(secs, "more second", "more seconds"),
    };
    format!("The code works for {left}")
}

/// What this computer is called on others.
pub(crate) fn own_name() -> String {
    detached_core::os::host_name().unwrap_or_else(|| "My computer".into())
}

pub fn qr_matrix(data: &[u8]) -> Result<QrMatrix> {
    qr::encode(data)
}

pub(crate) fn qr_card(id: &'static str, qr: Option<&QrMatrix>, cx: &App) -> AnyElement {
    match qr {
        Some(matrix) => qr::render(id, matrix.clone(), px(116.), cx).into_any_element(),
        None => said(
            SharedString::from(format!("{id}Unavailable")),
            "Too long for a picture: copy it",
            Tone::Dim,
        )
        .into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::fingerprint_for;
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
            ttl: Some(300),
        };
        let encoded = inv.encode().unwrap();
        assert!(encoded.starts_with(INVITE_PREFIX));
        let wrapped = format!("  {}\n  {} ", &encoded[..20], &encoded[20..]);
        let decoded = Invitation::decode(&wrapped).unwrap();
        assert_eq!(decoded, inv);
        assert_eq!(decoded.fingerprint(), fingerprint_for(&key.to_string()));
        assert!(endpoint_addr(&decoded).is_some());

        assert!(Invitation::decode("").is_err());
        assert!(Invitation::decode("not-an-invite").is_err());
        assert!(Invitation::decode("dtch-inv-1:%%%").is_err());
        let missing_code = format!(
            "{INVITE_PREFIX}{}",
            detached_core::base64::encode_url_no_pad(br#"{"n":"Home","h":"abc","c":""}"#)
        );
        assert!(Invitation::decode(&missing_code).is_err());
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

    #[gpui_kit::test]
    fn deadline_from_uses_relative_ttl_under_clock_skew(cx: &mut gpui_kit::TestAppContext) {
        cx.read(|cx| {
            let now = cx.background_executor().now();
            let past = SystemTime::now() - Duration::from_secs(600);
            assert_eq!(
                deadline_from(Some(120), past, cx),
                now + Duration::from_secs(120)
            );
            assert_eq!(deadline_from(Some(900), past, cx), now + INVITE_LIFETIME);
            assert_eq!(deadline_from(None, past, cx), now);
        });
    }
}
