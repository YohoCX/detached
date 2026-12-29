//! How a paired machine is doing, in the words shown everywhere.

use detached_remote::PathKind;
use gpui_kit::Entity;
use kernel::calls::ScopeId;
use kernel::remote::devices::Access;
use kernel::remote::{LinkState, Remote};
use kit::Tone;

use crate::util::{ago_text, now};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathInfo {
    pub kind: PathKind,
    pub latency_ms: Option<u32>,
}

impl PathInfo {
    pub fn line(&self) -> String {
        let way = match self.kind {
            PathKind::Relayed => "Through a relay",
            _ => "Direct",
        };
        match self.latency_ms {
            Some(ms) => format!("{way}, {ms} ms"),
            None => way.into(),
        }
    }

    pub fn short(&self) -> String {
        let way = match self.kind {
            PathKind::Relayed => "via relay",
            _ => "direct",
        };
        match self.latency_ms {
            Some(ms) => format!("{way} {ms} ms"),
            None => way.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LastWork {
    pub title: String,
    pub detail: String,
}

#[derive(Clone, Debug)]
pub struct HostView {
    pub id: String,
    pub name: String,
    pub scope: ScopeId,
    pub remote: Entity<Remote>,
    pub state: LinkState,
    pub attempt: u32,
    pub dial_error: Option<String>,
    pub path: Option<PathInfo>,
    pub last_seen_at: Option<i64>,
    pub last_work: Vec<LastWork>,
    pub revoked_at: Option<i64>,
    pub fingerprint: [String; 4],
    pub browse_cached: bool,
    pub workspaces: Vec<(String, String)>,
}

impl HostView {
    /// Dial error that arose on this computer (key store, local socket), rather than no answer.
    pub fn local_error(&self) -> Option<&str> {
        let err = self.dial_error.as_deref()?;
        const LOCAL: [&str; 4] = [
            "Keychain:",
            "Credential store",
            "Local network error:",
            "Remote transport is unavailable",
        ];
        LOCAL.iter().any(|p| err.starts_with(p)).then_some(err)
    }

    /// How the link is, such as `Online · via relay 48 ms`: for a row, a line, a tip.
    pub fn link_line(&self) -> String {
        match &self.state {
            LinkState::Online => match &self.path {
                Some(path) => format!("Online · {}", path.short()),
                None => "Online".into(),
            },
            LinkState::Connecting => "Connecting…".into(),
            LinkState::Reconnecting => match self.attempt {
                0 | 1 => "Reconnecting…".into(),
                n => format!("Reconnecting, try {n}…"),
            },
            LinkState::Down => match self.local_error() {
                Some(err) => err.to_owned(),
                None => match self.last_seen_at {
                    Some(ts) => format!("Offline · seen {}", ago_text(ts, now())),
                    None => "Offline".into(),
                },
            },
            LinkState::Refused(Access::Revoked) => "Revoked".into(),
            LinkState::Refused(Access::Off) => "Remote off".into(),
            LinkState::Refused(Access::Unknown) => "Not paired".into(),
            LinkState::Refused(Access::Gone) => "Workspace deleted".into(),
            LinkState::Incompatible { .. } => "Version mismatch".into(),
        }
    }

    /// `link_line` said in full, with what to do about it.
    pub fn link_says(&self) -> String {
        match &self.state {
            LinkState::Online => (self.path.as_ref()).map_or("Online".into(), PathInfo::line),
            LinkState::Connecting => "Connecting".into(),
            LinkState::Reconnecting => match self.attempt {
                0 | 1 => "The link broke. Connecting again".into(),
                n => format!("The link broke. Connecting again, try {n}"),
            },
            LinkState::Down => match self.local_error() {
                Some(err) => format!("This computer could not start the connection: {err}"),
                None => match self.last_seen_at {
                    Some(at) => format!("Does not answer. It was here {}", ago_text(at, now())),
                    None => "Does not answer. Check that it is on and online".into(),
                },
            },
            LinkState::Refused(Access::Revoked) => "It has shut this computer out".into(),
            LinkState::Refused(Access::Off) => {
                "It lets nobody in now. Turn that on in its Settings, Network".into()
            }
            LinkState::Refused(Access::Unknown) => "It does not know this computer".into(),
            LinkState::Refused(Access::Gone) => "This workspace was deleted there".into(),
            LinkState::Incompatible { client, host } => {
                let older = match host.protocol.cmp(&client.protocol) {
                    std::cmp::Ordering::Less => format!(" ({} is older)", self.name),
                    std::cmp::Ordering::Greater => " (this computer is older)".into(),
                    std::cmp::Ordering::Equal => String::new(),
                };
                format!("It has another version of Detached. Update both{older}")
            }
        }
    }

    pub fn tone(&self) -> Tone {
        match self.state {
            LinkState::Online => Tone::Good,
            LinkState::Connecting => Tone::Runs,
            LinkState::Reconnecting => Tone::Waits,
            _ => Tone::Bad,
        }
    }

    pub fn shows_banner(&self) -> bool {
        matches!(self.state, LinkState::Connecting | LinkState::Reconnecting)
            || (self.state == LinkState::Down && self.browse_cached)
    }

    pub fn blocks_workspace(&self) -> bool {
        matches!(
            self.state,
            LinkState::Refused(_) | LinkState::Incompatible { .. }
        ) || (self.state == LinkState::Down && !self.browse_cached)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_says_its_way_and_how_long_it_takes() {
        let path = |kind, latency_ms| PathInfo { kind, latency_ms };
        let direct = path(PathKind::Direct, Some(9));
        assert_eq!(
            (direct.line(), direct.short()),
            ("Direct, 9 ms".into(), "direct 9 ms".into())
        );
        let relayed = path(PathKind::Relayed, Some(48));
        assert_eq!(relayed.line(), "Through a relay, 48 ms");
        assert_eq!(relayed.short(), "via relay 48 ms");
        assert_eq!(path(PathKind::Relayed, None).short(), "via relay");
    }
}
