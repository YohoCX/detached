//! Keeping what is not saved in a mission's tabs before the mission goes.

use std::collections::HashSet;
use std::path::PathBuf;

use detached_core::drafts::{Draft, Key};
use detached_core::error::{Error, Result};
use detached_core::sessions::MAIN;
use detached_core::sessions::finish::{Outcome, Record};
use gpui_kit::{App, AsyncWindowContext, Entity, Global, Task, Window};
use kernel::activity::{Notice, ToastAction};
use kernel::calls::{Scope, ScopeId};
use kernel::doc::Doc;
use kernel::workspace::Workspace;

use crate::dock::{DocTab, forget_session, remove_doc, tabs_in};
use crate::util::base_name;

pub(in crate::sessions) use crate::dock::{Unseen, unseen};

pub(super) fn doc_id(doc: &Doc) -> String {
    serde_json::to_string(doc).unwrap_or_default()
}

/// The tabs of `sessions` with text that is not saved.
pub(in crate::sessions) fn unsaved(
    scope: &ScopeId,
    sessions: impl Fn(&str) -> bool,
    cx: &App,
) -> Vec<Entity<DocTab>> {
    let mut tabs = tabs_in(scope, cx);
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
    let data = kernel::core(cx).data_dir.clone();
    let kept = kernel::blocking::save(cx, move || {
        let save = |(key, draft): (Key, Draft)| key.save(&data, &draft).map(|()| key.file());
        drafts.into_iter().map(save).collect::<Result<_>>()
    });
    let tabs = tabs.to_vec();
    kernel::spawn_or(
        cx,
        || Err(kernel::app_closed()),
        async move |cx| {
            let files = kept.await?;
            for tab in tabs {
                tab.update(cx, |tab, _| tab.kept = true);
            }
            Ok(files)
        },
    )
}

/// The missions that were not finished when last looked at.
#[derive(Default)]
struct Live(HashSet<(ScopeId, String)>);

impl Global for Live {}

/// Keeps what is not saved in the missions that an agent or another window ended.
pub(crate) fn keep_of_ended(window: &mut Window, cx: &mut App) {
    let w = Workspace::get(cx);
    let scope = w.scope().id().clone();
    let ids = |archived: bool| {
        let sets = w.sessions().iter();
        let sets = sets.filter(move |set| set.archived.is_some() == archived);
        sets.map(|set| set.id.clone()).collect::<Vec<_>>()
    };
    let (live, mut ended) = (ids(false), ids(true));
    let was = &mut cx.default_global::<Live>().0;
    ended.retain(|id| was.remove(&(scope.clone(), id.clone())));
    was.extend(live.into_iter().map(|id| (scope.clone(), id)));
    if ended.is_empty() {
        return;
    }
    let mut tabs = unsaved(&scope, |id| ended.iter().any(|e| e == id), cx);
    tabs.retain(|tab| !tab.read(cx).kept);
    let (kept, unseen) = (keep(&tabs, cx), unseen(&scope, &ended, cx));
    crate::spawn_window(window, cx, async move |cx| {
        let (kept, unseen) = (kept.await, unseen.await);
        _ = cx.update(|window, cx| {
            match kept {
                Ok(files) => {
                    for tab in tabs {
                        remove_doc(tab, window, cx);
                    }
                    files
                        .into_iter()
                        .for_each(|file| say_kept(&scope, file, cx));
                }
                Err(e) => {
                    let e = format!("Could not keep what is not saved in a finished mission: {e}");
                    kernel::activity::say(e, true, cx);
                }
            }
            for id in &ended {
                forget_session(&scope, id, cx);
            }
            unseen
                .into_iter()
                .for_each(|d| say_kept(&scope, d.file, cx));
        });
    })
    .detach();
}

pub(in crate::sessions) fn say_kept(scope: &ScopeId, file: PathBuf, cx: &mut App) {
    let path = file.display().to_string();
    let open = ToastAction::Doc {
        scope: scope.clone(),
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
    goes: impl Fn(&Doc) -> bool,
    window: &mut Window,
    cx: &mut App,
) {
    for tab in tabs_in(scope, cx) {
        let at = tab.read(cx);
        if at.session.as_deref() == Some(session) && goes(&at.doc) {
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
