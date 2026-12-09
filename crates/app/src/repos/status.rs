use detached_core::types::RepoStatus;
use gpui_kit::App;
use kernel::remote::{LinkState, Remote};
use kernel::{invalidate, repo::Repo, workspace::Workspace};

#[derive(Clone, Copy)]
pub(crate) enum CheckoutStatus<'a> {
    Loading,
    Refreshing(&'a RepoStatus),
    Checked(&'a RepoStatus),
    Failed(&'a str),
    Offline(Option<&'a RepoStatus>),
}

impl<'a> CheckoutStatus<'a> {
    pub(crate) fn read(path: &str, cx: &'a App) -> Self {
        let result = Repo::get(cx, path).and_then(|r| r.status.as_ref());
        if !Workspace::get(cx).scope().is_connected() {
            return Self::Offline(result.and_then(|r| r.as_ref().ok()));
        }
        match (result, invalidate::status_loading(cx, path)) {
            (Some(Ok(s)), true) => Self::Refreshing(s),
            (Some(Ok(s)), false) => Self::Checked(s),
            (Some(Err(e)), false) => Self::Failed(e),
            _ => Self::Loading,
        }
    }

    pub(crate) fn value(self) -> Option<&'a RepoStatus> {
        match self {
            Self::Checked(s) | Self::Refreshing(s) => Some(s),
            Self::Offline(s) => s,
            _ => None,
        }
    }

    pub(crate) fn checked(self) -> Option<&'a RepoStatus> {
        match self {
            Self::Checked(s) => Some(s),
            _ => None,
        }
    }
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
