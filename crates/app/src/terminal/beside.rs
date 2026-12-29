//! A terminal that stands on a page for one command, not in a tab.

use std::io;
use std::path::PathBuf;

use detached_core::error::{Error, Result};
use gpui_kit::{App, Entity, Task};
use kernel::calls::{Scope, WriteOutcome};
use kernel::workspace::Workspace;

use super::api::{home, track_plugin};
use super::cells::Piece;
use super::links::collect;
use super::session::Session;

/// What a login prints for the person to use elsewhere.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Said {
    pub link: Option<String>,
    pub code: Option<String>,
}

/// A shell in the home folder with `line` typed into it.
pub(crate) fn beside(line: &str, cx: &mut App) -> io::Result<Entity<Session>> {
    let scope = Scope::local(Workspace::get(cx).local_id().workspace.clone());
    let session = Session::open(home().map(PathBuf::from), scope, None, cx)?;
    session.update(cx, |s, cx| s.write(format!("{line}\r").into_bytes(), cx));
    track_plugin(&session, cx);
    Ok(session)
}

/// The same on the host of `scope`, which knows the command of agent `id` itself.
pub(crate) fn beside_for_agent(
    scope: Scope,
    id: String,
    install: bool,
    cx: &mut App,
) -> Task<Result<Entity<Session>>> {
    kernel::spawn_or(
        cx,
        || Err(Error::Cancelled),
        async move |cx| {
            let cwd = PathBuf::from(cx.update(|cx| scope.folders(cx, None)).await?.path);
            let opened = cx.update(|cx| scope.open_agent_terminal(cx, cwd.clone(), id, install));
            let pty = match opened.await {
                WriteOutcome::Confirmed(pty) => pty,
                WriteOutcome::Refused(error) => return Err(error),
                WriteOutcome::Unknown => {
                    return Err(Error::Other(
                        "The host did not confirm whether the terminal opened".into(),
                    ));
                }
            };
            cx.update(
                |cx| match Session::attach_hosted(cwd, scope.clone(), pty.clone(), cx) {
                    Ok(session) => {
                        track_plugin(&session, cx);
                        Ok(session)
                    }
                    Err(error) => {
                        scope.close_pty(cx, &pty).detach();
                        Err(error.into())
                    }
                },
            )
        },
    )
}

/// "ABCD-1234", as a login shows a code to type on its page.
fn is_code(word: &str) -> bool {
    let part = |s: &str| {
        (4..=5).contains(&s.len())
            && (s.bytes()).all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    };
    word.split_once('-')
        .is_some_and(|(a, b)| part(a) && part(b))
}

impl Session {
    pub(crate) fn said(&self) -> Said {
        let term = super::lock(&self.term);
        let text = term.plain_text(false);
        let rows: Vec<_> = text.lines().map(|l| vec![Piece::plain(l.into())]).collect();
        let cols = u16::try_from(term.grid().cols).unwrap_or(u16::MAX);
        let links = collect(&rows, term.viewport_link_meta(), cols);
        Said {
            link: (links.into_iter().map(|l| l.target)).rfind(|l| l.starts_with("https://")),
            code: (text.split_whitespace().rfind(|w| is_code(w))).map(String::from),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::is_code;

    #[test]
    fn a_code_is_two_short_parts_in_capitals() {
        assert!(is_code("ABCD-1234") && is_code("WDJB-MJHTX"));
        assert!(!is_code("some-agent") && !is_code("2026-12-23") && !is_code("ABCD"));
    }
}
