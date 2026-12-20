//! Pairing sheets: Connect to a host (Use Case 2) and Invite / Confirm device (Use Case 3).

mod confirm;
mod connect;
mod invite;
mod qr;

use std::net::SocketAddr;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use detached_core::error::{Error, Result};
use detached_remote::{EndpointAddr, EndpointId, Link, RelayUrl, Relays, TransportAddr};
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::{
    AnyElement, App, AppContext, AsyncApp, Bounds, Entity, FontWeight, Global, InteractiveElement,
    IntoElement, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, Window,
    canvas, div, fill, point, px, size,
};
use kernel::calls::{Pipe, WriteOutcome};
use kernel::remote::Remote;
use kernel::remote::devices::{self, AdmissionGrant, Command, Invite, InviteRoutes, Knock, Reply};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kernel::{blocking, core};

use self::confirm::ConfirmSheet;
use self::connect::ConnectSheet;
use self::invite::InviteSheet;
use super::{RELAY_BLOCK, host, host_key};
use crate::shell;
use ui::overlay::{Kind, Layer};
use ui::theme::mono;
use ui::{self, Signal, radius, space, text, theme};

pub const CONNECT_ID: &str = "remote.connect";
pub const INVITE_ID: &str = "remote.invite";
pub const CONFIRM_ID: &str = "remote.confirm";
pub use detached_core::remote::{INVITE_PREFIX, Invitation};
pub use qr::QrMatrix;

const SHEET_WIDTH: gpui_kit::Pixels = px(540.);
const INVITE_LIFETIME: Duration = Duration::from_secs(300);

type PipeOpener = Rc<dyn Fn(&Invitation) -> Result<Pipe>>;

#[derive(Default)]
struct PairConfig {
    pipe_opener: Option<PipeOpener>,
}

impl Global for PairConfig {}

pub fn set_pipe_opener(opener: impl Fn(&Invitation) -> Result<Pipe> + 'static, cx: &mut App) {
    cx.default_global::<PairConfig>().pipe_opener = Some(Rc::new(opener));
}

pub fn clear_pipe_opener(cx: &mut App) {
    if cx.has_global::<PairConfig>() {
        cx.global_mut::<PairConfig>().pipe_opener = None;
    }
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
    if shell::overlay_active(window, cx).as_deref() == Some(CONNECT_ID) {
        shell::close_overlay(window, cx);
        return;
    }
    let view = cx.new(|cx| ConnectSheet::new(window, cx));
    let header_view = view.clone();
    let body_view = view.clone();
    let layer = Layer::new(
        CONNECT_ID,
        "Connect to a host",
        Kind::sheet(SHEET_WIDTH),
        move |_, _| body_view.clone().into_any_element(),
    )
    .fixed()
    .trigger_key("secondary-shift-c")
    .watch(&view)
    .header(move |_, cx| header_view.read(cx).render_header(cx));
    crate::window::show_overlay(layer, window, cx);
}

pub fn open_invite(window: &mut Window, cx: &mut App) {
    let target = match super::active_host(cx) {
        Some(host) => InviteTarget::Remote {
            name: host.name,
            host_id: host.id,
            workspace: host.scope.workspace,
            remote: host.remote,
        },
        None => InviteTarget::Local {
            name: default_host_name(),
            host_id: None,
            workspace: Workspace::get(cx).local_id().workspace.clone(),
        },
    };
    open_invite_for(target, window, cx);
}

pub fn open_invite_for(target: InviteTarget, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| InviteSheet::new(target, window, cx));
    let header_view = view.clone();
    let body_view = view.clone();
    let layer = Layer::new(
        INVITE_ID,
        "Invite a new device",
        Kind::sheet(SHEET_WIDTH),
        move |_, _| body_view.clone().into_any_element(),
    )
    .fixed()
    .watch(&view)
    .header(move |_, cx| header_view.read(cx).render_header(cx));
    crate::window::show_overlay(layer, window, cx);
}

pub fn open_confirm(target: InviteTarget, knock: Knock, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| ConfirmSheet::new(target, knock, window, cx));
    let header_view = view.clone();
    let body_view = view.clone();
    let primary_view = view.clone();
    let layer = Layer::new(
        CONFIRM_ID,
        "Confirm new device",
        Kind::sheet(SHEET_WIDTH),
        move |_, _| body_view.clone().into_any_element(),
    )
    .fixed()
    .primary(move |w, cx| primary_view.update(cx, |this, cx| this.decide(true, w, cx)))
    .watch(&view)
    .header(move |_, cx| header_view.read(cx).render_header(cx));
    crate::window::show_overlay(layer, window, cx);
}

fn relay_urls(relays: &Relays) -> Vec<String> {
    relays
        .urls()
        .unwrap_or_default()
        .into_iter()
        .map(|url| url.to_string())
        .collect()
}

pub(super) fn invite_routes(
    link: &Link,
    config: &Relays,
    revision: u64,
    expires_at: SystemTime,
) -> InviteRoutes {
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
    let (relays_cfg, revision, data_dir) = cx.update(|cx| {
        let relays = Settings::global(cx)
            .read(cx)
            .block::<Relays>(RELAY_BLOCK)
            .unwrap_or_default();
        let rev = devices::snapshot(cx).map_or(0, |d| d.revision);
        (relays, rev, core(cx).data_dir.clone())
    });
    let (resolved_id, routes) = if let Ok(link) = cx.update(|cx| host(cx)).await {
        (
            link.id().to_string(),
            invite_routes(&link, &relays_cfg, revision, invite.expires_at),
        )
    } else {
        let id = match host_id {
            Some(id) => id,
            None => {
                cx.update(|cx| {
                    blocking::run(cx, move || {
                        host_key(&data_dir).map(|k| k.public().to_string())
                    })
                })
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
            };
            (invite, inv)
        }
    };
    let encoded = invitation.encode()?;
    let qr = qr::encode(encoded.as_bytes()).ok();
    Ok((invite, encoded, qr, invitation.host))
}

pub(crate) fn sheet_header(
    signal: Option<Signal>,
    title: String,
    sub: String,
    sub_id: Option<&'static str>,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let sub_el: AnyElement = match sub_id {
        Some(id) => div()
            .id(id)
            .test_support()
            .aria_label(sub.clone())
            .truncate()
            .text_size(text::label())
            .text_color(t.muted)
            .child(sub)
            .into_any_element(),
        None => div()
            .truncate()
            .text_size(text::label())
            .text_color(t.muted)
            .child(sub)
            .into_any_element(),
    };
    div()
        .flex()
        .flex_col()
        .gap(space::XXS)
        .min_w_0()
        .child(
            div()
                .flex()
                .items_center()
                .gap(space::SM)
                .children(signal.map(|s| ui::signal_dot(s, cx)))
                .child(
                    div()
                        .truncate()
                        .text_size(text::title())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.fg)
                        .child(title.clone().test_text(title)),
                ),
        )
        .child(sub_el)
        .into_any_element()
}

pub(crate) fn sheet_footer(left: impl IntoElement, right: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(space::MD)
        .child(left)
        .child(right)
        .into_any_element()
}

pub(crate) fn esc_hint(label: &'static str, cx: &App) -> gpui_kit::Div {
    div()
        .flex()
        .items_center()
        .gap(space::SM)
        .text_size(text::label())
        .text_color(theme(cx).muted)
        .child(ui::kbd("Esc", cx))
        .child(label)
}

pub(crate) fn section_label(label: impl Into<SharedString>, cx: &App) -> gpui_kit::Div {
    div()
        .text_size(text::label())
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme(cx).muted)
        .child(label.into())
}

pub(crate) fn error_line(id: &'static str, msg: String, cx: &App) -> AnyElement {
    div()
        .id(id)
        .test_support()
        .aria_label(msg.clone())
        .text_size(text::small())
        .text_color(theme(cx).error)
        .child(msg)
        .into_any_element()
}

pub(crate) fn fingerprint_pills(
    id: &'static str,
    words: &[String; 4],
    label: &str,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    div()
        .id(id)
        .test_support()
        .aria_label(label.to_owned())
        .flex()
        .flex_wrap()
        .gap(space::SM)
        .children(words.iter().cloned().map(|word| {
            ui::card_inset(div(), cx)
                .px(space::MD)
                .py(space::XS)
                .font_family(mono(cx))
                .text_size(text::small())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.fg)
                .child(word)
        }))
        .into_any_element()
}

pub(crate) fn deadline_from(expires_at: SystemTime, cx: &App) -> Instant {
    let remaining = expires_at
        .duration_since(SystemTime::now())
        .unwrap_or_default()
        .min(INVITE_LIFETIME);
    cx.background_executor().now() + remaining
}

fn unix_secs(time: SystemTime) -> Option<u64> {
    time.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
}

pub(crate) fn format_countdown(remaining: Duration) -> String {
    let secs = remaining.as_secs();
    format!("expires in {:02}:{:02}", secs / 60, secs % 60)
}

pub(crate) fn short_id(id: &str) -> String {
    let chars: Vec<char> = id.chars().collect();
    if chars.len() <= 14 {
        return id.to_owned();
    }
    let head: String = chars[..8].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}…{tail}")
}

pub(crate) fn truncate_middle(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        return s.to_owned();
    }
    let keep = max.saturating_sub(1) / 2;
    let head: String = chars[..keep].iter().collect();
    let tail: String = chars[chars.len() - keep..].iter().collect();
    format!("{head}…{tail}")
}

pub(crate) fn this_device_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "This Mac"
    } else {
        "This device"
    }
}

pub(crate) fn default_device_name() -> String {
    detached_core::os::host_name().unwrap_or_else(|| {
        if cfg!(target_os = "macos") {
            "My Mac"
        } else {
            "This computer"
        }
        .into()
    })
}

pub(crate) fn default_host_name() -> String {
    detached_core::os::host_name().unwrap_or_else(|| "This computer".into())
}

pub fn qr_matrix(data: &[u8]) -> Result<QrMatrix> {
    qr::encode(data)
}

pub(crate) fn invite_qr_card(id: &'static str, qr: Option<&QrMatrix>, cx: &App) -> AnyElement {
    let card = ui::card(div(), cx)
        .w(px(152.))
        .flex_none()
        .p(space::LG)
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(space::SM)
        .text_size(text::label())
        .text_color(theme(cx).muted);
    match qr {
        Some(matrix) => card
            .child(qr::render(id, matrix.clone(), px(116.), cx))
            .child("Scan on phone")
            .into_any_element(),
        None => {
            let hint = "This invitation is too long for a QR code. Use Copy code to share it.";
            card.id(SharedString::from(format!("{id}Unavailable")))
                .test_support()
                .role(Role::Label)
                .aria_label(hint)
                .child(hint)
                .into_any_element()
        }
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
        };
        let encoded = inv.encode().unwrap();
        assert!(encoded.starts_with(INVITE_PREFIX));
        let wrapped = format!("  {}\n  {} ", &encoded[..20], &encoded[20..]);
        let decoded = Invitation::decode(&wrapped).unwrap();
        assert_eq!(decoded, inv);
        assert_eq!(decoded.fingerprint(), fingerprint_for(&key.to_string()));
        assert_eq!(decoded.route_label(), "relay.example.dev");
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
}
