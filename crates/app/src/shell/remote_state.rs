//! What the window says while the machine it works on is away: a band while the link comes back, a
//! page in place of the work when it cannot.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div,
};
use kernel::remote::devices::Access;
use kernel::remote::{LinkState, Version};
use kit::Tone;
use kit::basis::{column, row, small};
use kit::controls::{Button, button};
use kit::patterns::{banner, list_row, page, section};
use kit::tokens::space;

use crate::remote::pair::words_shown;
use crate::remote::{self, HostView};
use crate::util::{self, LOCAL_NAME};

const SWITCH_LOCAL: &str = if cfg!(target_os = "macos") {
    "Work on this Mac"
} else {
    "Work on this computer"
};

pub(super) fn link_banner(host: &HostView) -> Option<AnyElement> {
    if !host.shows_banner() {
        return None;
    }
    let name = &host.name;
    let (tone, text) = match &host.state {
        LinkState::Connecting => (
            Tone::Runs,
            format!("Connecting to {name}. Its missions and terminals come next."),
        ),
        LinkState::Reconnecting => {
            let text =
                format!("Reconnecting to {name}. Chats and changes can be read, sending waits.");
            (Tone::Waits, text)
        }
        LinkState::Down => (
            Tone::Bad,
            match host.local_error() {
                Some(err) => format!(
                    "This computer could not connect to {name}: {err}. Chats and changes can be read, sending waits."
                ),
                None => {
                    format!("{name} is unreachable. Chats and changes can be read, sending waits.")
                }
            },
        ),
        _ => return None,
    };
    let mut band = banner("shell.linkBanner", text).tone(tone);
    if host.state == LinkState::Down {
        let id = host.id.clone();
        let details = button("shell.linkBanner.details", "Show status").quiet();
        band = band
            .button(details.on_click(move |_, _, cx| remote::set_browse_cached(&id, false, cx)));
    }
    if host.state != LinkState::Connecting {
        band = band.button(retry("shell.linkBanner.retry", host));
    }
    let band = div().flex_none().p(space::SM).child(band);
    Some(band.into_any_element())
}

pub(super) fn blocking_view(host: &HostView, cx: &App) -> Option<AnyElement> {
    if !host.blocks_workspace() {
        return None;
    }
    match &host.state {
        LinkState::Down => Some(down(host)),
        LinkState::Refused(Access::Revoked) => Some(revoked(host, cx)),
        LinkState::Refused(access) => Some(refused(host, *access, cx)),
        LinkState::Incompatible { client, host: its } => Some(incompatible(host, client, its)),
        _ => None,
    }
}

fn down(host: &HostView) -> AnyElement {
    let (title, line) = match host.local_error() {
        Some(err) => (
            format!("Could not connect to {}", host.name),
            format!("This computer could not start the connection: {err}"),
        ),
        None => {
            let seen = host.last_seen_at.map_or(String::new(), |ts| {
                let path = host.path.as_ref().map(|path| format!(", {}", path.short()));
                let ago = util::ago_text(ts, util::now());
                format!("Last seen {ago}{}. ", path.unwrap_or_default())
            });
            (
                format!("{} is unreachable", host.name),
                format!(
                    "{seen}The link comes back by itself once {} is awake and online.",
                    host.name
                ),
            )
        }
    };
    let id = host.id.clone();
    let acts = vec![
        retry("shell.hostDown.retry", host).main(),
        button("shell.hostDown.cached", "Read saved chats")
            .on_click(move |_, _, cx| remote::set_browse_cached(&id, true, cx)),
        switch("shell.hostDown.switch"),
    ];
    let work = (!host.last_work.is_empty()).then(|| {
        let said = |w: &remote::LastWork| format!("{} · {}", w.title, w.detail);
        let summary: Vec<_> = host.last_work.iter().map(said).collect();
        let rows = (host.last_work.iter().enumerate()).map(|(i, w)| {
            list_row(("shell.hostDown.workRow", i), w.title.clone()).aside(w.detail.clone())
        });
        group(
            "shell.hostDown.work",
            summary.join("; "),
            section("running", "What was running there").rows(rows),
        )
    });
    state_page(
        "shell.hostDown",
        title,
        ("shell.hostDown.lastSeen", line),
        acts,
        work,
    )
}

fn revoked(host: &HostView, cx: &App) -> AnyElement {
    let name = &host.name;
    let when = (host.revoked_at)
        .map(|ts| format!(" ({})", util::when(ts)))
        .unwrap_or_default();
    let line = format!(
        "{name} no longer lets this computer in{when}. Its chats and terminals are closed here, your own work is untouched. To come back, ask for a new code there."
    );
    state_page(
        "shell.hostRevoked",
        "Access was taken away",
        ("shell.hostRevoked.detail", line),
        vec![
            pair_again("shell.hostRevoked.pair"),
            switch("shell.hostRevoked.switch"),
            forget("shell.hostRevoked.remove", host),
        ],
        Some(own_words("shell.hostRevoked.fingerprint", host, cx)),
    )
}

fn refused(host: &HostView, access: Access, cx: &App) -> AnyElement {
    let name = &host.name;
    let id = "shell.hostRefused";
    let line = "shell.hostRefused.detail";
    let switch = switch("shell.hostRefused.switch");
    if access == Access::Off {
        let words =
            "Turn it on there in Settings, Network, or run detached-cli remote on in its terminal.";
        return state_page(
            id,
            format!("{name} lets no other computers in"),
            (line, words.into()),
            vec![retry("shell.hostRefused.retry", host).main(), switch],
            None,
        );
    }
    if access == Access::Gone {
        return state_page(
            id,
            "Workspace deleted",
            (line, format!("This workspace was deleted on {name}.")),
            vec![switch],
            None,
        );
    }
    state_page(
        id,
        format!("{name} does not know this computer"),
        (line, "Pair them with a code from that machine.".into()),
        vec![
            pair_again("shell.hostRefused.pair"),
            switch,
            forget("shell.hostRefused.remove", host),
        ],
        Some(own_words("shell.hostRefused.fingerprint", host, cx)),
    )
}

fn incompatible(host: &HostView, client: &Version, its: &Version) -> AnyElement {
    let version = |v: &Version| format!("{}, protocol {}", v.build, v.protocol);
    let (ours, theirs) = (version(client), version(its));
    let summary = format!("{LOCAL_NAME}: {ours}; {}: {theirs}", host.name);
    let rows = [
        list_row("ours", LOCAL_NAME).aside(ours),
        list_row("theirs", host.name.clone()).aside(theirs),
    ];
    state_page(
        "shell.hostIncompatible",
        format!("{} runs another version", host.name),
        (
            "shell.hostIncompatible.detail",
            "Update Detached on both, so that they understand each other.".into(),
        ),
        vec![
            retry("shell.hostIncompatible.retry", host).main(),
            switch("shell.hostIncompatible.switch"),
        ],
        Some(group(
            "shell.hostIncompatible.versions",
            summary,
            section("versions", "Versions").rows(rows),
        )),
    )
}

fn retry(id: &'static str, host: &HostView) -> Button {
    let host_id = host.id.clone();
    button(id, "Retry now").on_click(move |_, _, cx| remote::retry_host(&host_id, cx))
}

fn switch(id: &'static str) -> Button {
    button(id, SWITCH_LOCAL).on_click(|_, _, cx| remote::switch_to_local(cx))
}

fn pair_again(id: &'static str) -> Button {
    let again = button(id, "Pair again").main();
    again.on_click(|_, window, cx| remote::open_connect(window, cx))
}

fn forget(id: &'static str, host: &HostView) -> Button {
    let (host_id, name) = (host.id.clone(), host.name.clone());
    button(id, format!("Disconnect {name}…"))
        .quiet()
        .on_click(move |_, window, cx| remote::ask_to_remove(host_id.clone(), &name, window, cx))
}

/// The words the other machine knows this one by.
fn own_words(id: &'static str, host: &HostView, cx: &App) -> AnyElement {
    column()
        .gap(space::SM)
        .child(small("This computer's words").dim())
        .child(words_shown(id, &host.fingerprint, cx))
        .into_any_element()
}

fn group(id: &'static str, says: String, part: impl IntoElement) -> AnyElement {
    let group = div().id(id).test_support().aria_label(says);
    group.w_full().child(part).into_any_element()
}

fn state_page(
    id: &'static str,
    title: impl Into<SharedString>,
    (line_id, line): (&'static str, String),
    acts: Vec<Button>,
    more: Option<AnyElement>,
) -> AnyElement {
    let words = div()
        .id(line_id)
        .test_support()
        .aria_label(line.clone())
        .child(small(line).dim().wraps());
    page(id, title)
        .child(words)
        .child(row().flex_wrap().children(acts))
        .children(more)
        .into_any_element()
}
