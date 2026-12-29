//! Messages that a person's terminal sends for the conversations of its checkout.

#[cfg(unix)]
use detached_core::error::Result;
#[cfg(unix)]
use detached_core::{error::Error, host::SendAct};
use gpui::App;
#[cfg(unix)]
use gpui::Task;

#[cfg(unix)]
use super::{Messages, group, send_checked};
use crate::session::{self, State};

pub(super) struct Generation {
    pub(super) conversation: String,
    pub(super) runtime: String,
}

impl Generation {
    pub(super) fn matches(&self, cx: &App) -> bool {
        let current = shell_generation(cx, &self.conversation);
        current.as_deref() == Some(self.runtime.as_str())
    }
}

pub(super) fn shell_generation(cx: &App, id: &str) -> Option<String> {
    session::all(cx).find_map(|s| {
        let s = s.read(cx);
        (s.workspace().is_local()
            && s.id.as_deref() == Some(id)
            && !matches!(s.state, State::Ended(_)))
        .then_some(s.runtime_generation())
        .flatten()
        .map(String::from)
    })
}

#[cfg(unix)]
fn shell_senders(cx: &App, tab: u64) -> Result<Vec<String>> {
    let Some(place) = crate::pty::Ptys::get(cx).tab_place(tab) else {
        return Err(Error::Other(detached_core::owner::REFUSED.into()));
    };
    let cwd = detached_core::os::real(&place.cwd);
    let mission = place
        .session
        .as_deref()
        .filter(|id| *id != detached_core::sessions::MAIN);
    let mut ids: Vec<_> = session::all(cx)
        .filter_map(|s| {
            let s = s.read(cx);
            let same_repo = detached_core::os::real(std::path::Path::new(&s.spec.repo)) == cwd;
            let same_mission = mission.is_some_and(|id| {
                s.who
                    .workset
                    .as_ref()
                    .is_some_and(|(ws, set)| ws == &place.workspace && set == id)
            });
            if s.workspace().is_local()
                && s.workspace().workspace == place.workspace
                && (same_repo || same_mission)
                && s.who.can.contains(&"send")
                && s.runtime_generation().is_some()
                && !matches!(s.state, State::Ended(_))
            {
                s.id.clone()
            } else {
                None
            }
        })
        .collect();
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

#[cfg(unix)]
fn shell_sender(cx: &App, tab: u64, from: &str) -> Result<()> {
    if shell_senders(cx, tab)?.iter().any(|id| id == from) {
        return Ok(());
    }
    Err(Error::Other(
        "The sending conversation is not active in this terminal’s checkout".into(),
    ))
}

#[cfg(unix)]
pub fn shell_peers(
    cx: &App,
    tab: u64,
    from: Option<&str>,
) -> Result<Vec<detached_core::owner::PeerGroup>> {
    use detached_core::owner::{Peer, PeerGroup};
    let senders = if let Some(from) = from {
        shell_sender(cx, tab, from)?;
        vec![from.to_string()]
    } else {
        shell_senders(cx, tab)?
    };
    Ok(senders
        .into_iter()
        .map(|from| {
            let peers = group(&Messages::get(cx).saved, &from)
                .into_iter()
                .flat_map(|group| &group.members)
                .filter(|id| **id != from)
                .map(|id| Peer {
                    conversation: id.clone(),
                    generation: shell_generation(cx, id),
                })
                .collect();
            PeerGroup { from, peers }
        })
        .collect())
}

#[cfg(unix)]
pub fn shell_send(
    cx: &App,
    tab: u64,
    request: detached_core::owner::ShellMessage,
) -> Task<Result<String>> {
    if let Err(e) = shell_sender(cx, tab, &request.from) {
        return Task::ready(Err(e));
    }
    if request.text.trim().is_empty() || request.text.len() > 64 * 1024 {
        return Task::ready(Err(Error::Other(
            "A shell message needs 1 to 65536 bytes of text".into(),
        )));
    }
    let generation = request.generation.map(|runtime| Generation {
        conversation: request.to.clone(),
        runtime,
    });
    send_checked(
        cx,
        &request.from,
        &SendAct {
            to: request.to,
            text: request.text,
            reply_to: None,
        },
        generation,
    )
}
