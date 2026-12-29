//! Keeping what is not saved in a mission's tabs before the mission goes.

use std::path::PathBuf;

use detached_core::drafts::{Draft, Key};
use detached_core::error::{Error, Result};
use detached_core::sessions::MAIN;
use detached_core::sessions::finish::{Outcome, Record};
use gpui_kit::{App, AsyncWindowContext, Entity, Task, Window};
use kernel::activity::{Notice, ToastAction};
use kernel::calls::{Scope, ScopeId};
use kernel::doc::Doc;
use kernel::workspace::Workspace;

use crate::dock::{self, DocTab, remove_doc, unseen_files};
use crate::util::base_name;

pub(super) fn doc_id(doc: &Doc) -> String {
    serde_json::to_string(doc).unwrap_or_default()
}

/// A draft from before a restart, in a tab that was not on screen since.
#[derive(Clone)]
pub(in crate::sessions) struct Unseen {
    pub session: String,
    pub doc: Doc,
    pub file: PathBuf,
}

impl Unseen {
    pub fn name(&self) -> String {
        base_name(&self.file.to_string_lossy()).to_owned()
    }
}

pub(in crate::sessions) fn unseen(
    scope: &ScopeId,
    sessions: &[String],
    cx: &App,
) -> Task<Vec<Unseen>> {
    let files = sessions.iter().flat_map(|session| {
        let files = unseen_files(scope, session, cx).into_iter();
        files.map(|(doc, file)| (session.clone(), doc, scope.draft_key(file)))
    });
    let files: Vec<_> = files.collect();
    let data = kernel::core(cx).data_dir.clone();
    kernel::blocking::run(cx, move || {
        let files = files.into_iter();
        let drafts = files.filter(|(_, _, key)| key.load(&data).is_some());
        let unseen = |(session, doc, key): (_, _, Key)| Unseen {
            session,
            doc,
            file: key.file(),
        };
        drafts.map(unseen).collect()
    })
}

/// The tabs of `sessions` with text that is not saved.
pub(in crate::sessions) fn unsaved(
    scope: &ScopeId,
    sessions: impl Fn(&str) -> bool,
    cx: &App,
) -> Vec<Entity<DocTab>> {
    let mut tabs = dock::tabs_in(scope, cx);
    tabs.retain(|tab| {
        let tab = tab.read(cx);
        tab.session.as_deref().is_some_and(&sessions) && tab.unsaved(cx)
    });
    tabs
}

/// Saves the text of the tabs as drafts, which their files open with; answers those files.
pub(in crate::sessions) fn keep(
    tabs: &[Entity<DocTab>],
    cx: &mut App,
) -> Task<Result<Vec<PathBuf>>> {
    let draft = |tab: &Entity<DocTab>| {
        let tab = tab.read(cx);
        let draft = tab.draft(cx);
        draft.ok_or_else(|| Error::Other(format!("Save {} first.", tab.title(cx))))
    };
    let drafts = match tabs.iter().map(draft).collect::<Result<Vec<_>>>() {
        Ok(drafts) => drafts,
        Err(e) => return Task::ready(Err(e)),
    };
    for tab in tabs {
        tab.update(cx, |tab, _| tab.kept = true);
    }
    let data = kernel::core(cx).data_dir.clone();
    kernel::blocking::run(cx, move || {
        let save = |(key, draft): (Key, Draft)| key.save(&data, &draft).map(|()| key.file());
        drafts.into_iter().map(save).collect()
    })
}

/// Keeps what is not saved in the missions that an agent or another window ended.
pub(crate) fn keep_of_ended(window: &mut Window, cx: &mut App) {
    let w = Workspace::get(cx);
    let scope = w.scope().id();
    let ended = |id: &str| (w.sessions().iter()).any(|s| s.id == id && s.archived.is_some());
    let mut tabs = unsaved(scope, ended, cx);
    tabs.retain(|tab| !tab.read(cx).kept);
    if tabs.is_empty() {
        return;
    }
    let kept = keep(&tabs, cx);
    let done = window.spawn(cx, async move |cx| {
        let Ok(files) = kept.await else { return };
        _ = cx.update(|window, cx| {
            for tab in tabs {
                remove_doc(tab, window, cx);
            }
            files.into_iter().for_each(|file| say_kept(file, cx));
        });
    });
    done.detach();
}

pub(in crate::sessions) fn say_kept(file: PathBuf, cx: &mut App) {
    let path = file.display().to_string();
    let open = ToastAction::Doc {
        scope: Workspace::get(cx).scope().id().clone(),
        // Its own mission is over.
        session: MAIN.into(),
        doc: Doc::Loose(path.clone()),
    };
    let notice = Notice {
        title: format!("{} is kept as a draft", base_name(&path)),
        body: Some("It was not saved when its mission ended.".into()),
        action: Some(("Open".into(), open)),
        duration_ms: Some(0),
        ..Default::default()
    };
    kernel::activity::notify(notice, cx);
}

pub(in crate::sessions) fn close_tabs(
    scope: &ScopeId,
    session: &str,
    window: &mut Window,
    cx: &mut App,
) {
    for tab in dock::tabs_in(scope, cx) {
        if tab.read(cx).session.as_deref() == Some(session) {
            remove_doc(tab, window, cx);
        }
    }
}

/// Keeps what was typed since the step that saved the drafts; a file it did not list is to be
/// saved by hand.
pub(super) async fn ensure_current_drafts(
    scope: &Scope,
    session: &str,
    record: &Record,
    cx: &mut AsyncWindowContext,
) -> Result<()> {
    let kept = cx.update(|_, cx| {
        let tabs = unsaved(scope.id(), |id| id == session, cx);
        let new = tabs.iter().map(|tab| tab.read(cx)).find(|tab| {
            let key = format!("draft:{session}:{}", doc_id(&tab.doc));
            !matches!(record.results.get(&key), Some(Outcome::Confirmed(_)))
        });
        match new {
            Some(tab) => Task::ready(Err(Error::Other(format!(
                "{} has new unsaved changes. Save it before resuming.",
                tab.title(cx)
            )))),
            None => keep(&tabs, cx),
        }
    });
    kept.map_err(|_| Error::Cancelled)?.await.map(drop)
}
