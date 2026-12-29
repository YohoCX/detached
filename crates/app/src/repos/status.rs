use detached_core::types::{InProgress, RepoStatus};
use gpui_kit::App;
use kernel::remote::{LinkState, Remote};
use kernel::{repo::Repo, workspace::Workspace};
use kit::Tone;
use kit::fmt::count;

#[derive(Clone, Copy)]
pub(crate) enum CheckoutStatus<'a> {
    Loading,
    /// The last loaded status, kept while a refresh runs so views do not flicker.
    Checked(&'a RepoStatus),
    Failed,
    Offline(Option<&'a RepoStatus>),
}

impl<'a> CheckoutStatus<'a> {
    pub(crate) fn read(path: &str, cx: &'a App) -> Self {
        let result = Repo::get(cx, path).and_then(|r| r.status.as_ref());
        if !Workspace::get(cx).scope().is_connected() {
            return Self::Offline(result.and_then(|r| r.as_ref().ok()));
        }
        match result {
            Some(Ok(s)) => Self::Checked(s),
            Some(Err(_)) => Self::Failed,
            None => Self::Loading,
        }
    }

    pub(crate) fn value(self) -> Option<&'a RepoStatus> {
        match self {
            Self::Checked(s) => Some(s),
            Self::Offline(s) => s,
            _ => None,
        }
    }
}

/// A merge or a rebase left in the middle.
pub(crate) fn unfinished(op: &InProgress) -> &'static str {
    match op {
        InProgress::Merge => "a merge is not finished",
        InProgress::Rebase => "a rebase is not finished",
        InProgress::CherryPick => "a cherry-pick is not finished",
        InProgress::Revert => "a revert is not finished",
        InProgress::Bisect => "a bisect is not finished",
    }
}

pub(crate) fn not_committed(files: usize) -> String {
    format!("{} not committed", count(files, "file", "files"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RemoteStand {
    None,
    NotPushed,
    Tracked { ahead: u32, behind: u32 },
}

/// How a branch stands to its server: tracked counts, never pushed, or nothing to push.
pub(crate) fn remote_stand(s: &RepoStatus) -> RemoteStand {
    if s.head.is_none() || s.branch.is_none() {
        return RemoteStand::None;
    }
    match (s.upstream.is_some() && !s.upstream_gone, s.unpushed) {
        (true, _) => RemoteStand::Tracked {
            ahead: s.ahead,
            behind: s.behind,
        },
        (false, true) => RemoteStand::NotPushed,
        (false, false) => RemoteStand::None,
    }
}

/// How a checkout stands, what stops it first: `a rebase is not finished`, `1 to pull`, `2 files not committed`.
pub(crate) fn stands(s: &RepoStatus) -> (Tone, Vec<String>) {
    let conflicts = s.changes.iter().filter(|c| c.conflicted).count();
    let changes = s.changes.len() - conflicts;
    let mut words = Vec::new();
    words.extend(s.in_progress.as_ref().map(|op| unfinished(op).into()));
    let tone = match (conflicts, &s.in_progress) {
        (1.., _) => Tone::Bad,
        (_, Some(_)) => Tone::Waits,
        _ => Tone::Dim,
    };
    if conflicts > 0 {
        let files = count(conflicts, "file has", "files have");
        words.push(format!("{files} conflicts"));
    }
    match remote_stand(s) {
        RemoteStand::Tracked { ahead, behind } => {
            for (commits, what) in [(behind, "to pull"), (ahead, "to push")] {
                if commits > 0 {
                    words.push(format!("{commits} {what}"));
                }
            }
        }
        RemoteStand::NotPushed => words.push("not pushed".into()),
        RemoteStand::None => {}
    }
    if changes > 0 {
        words.push(not_committed(changes));
    }
    if s.head.is_none() {
        words.push("no commits yet".into());
    }
    (tone, words)
}

pub(crate) fn listing_note(cx: &App) -> Option<&'static str> {
    let w = Workspace::get(cx);
    if w.loaded() {
        return None;
    }
    let connecting = Remote::get(w.scope().id(), cx)
        .is_some_and(|r| r.read(cx).state() == &LinkState::Connecting);
    Some(if w.scope().is_connected() || connecting {
        "Loading repositories…"
    } else {
        "Host offline"
    })
}
