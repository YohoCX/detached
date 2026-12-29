//! Doing what a finish says, one job at a time.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::host::Op;
use detached_core::sessions::finish::{Job, Record};
use gpui_kit::AsyncWindowContext;
use kernel::calls::{EditSession, Scope};
use kernel::doc::Doc;
use kernel::workspace::Workspace;

use super::drafts::{close_tabs, doc_id, ensure_current_drafts, keep, unsaved, unseen};
use super::plan::{agents, at_work};

pub(super) async fn execute(
    scope: &Scope,
    record: &Record,
    job: Job,
    kept: &mut BTreeSet<PathBuf>,
    cx: &mut AsyncWindowContext,
) -> Result<String> {
    match job {
        Job::Draft { session, doc, .. } => {
            let saved = cx.update(|_, cx| {
                let mut tabs = unsaved(scope.id(), |id| id == session, cx);
                tabs.retain(|tab| doc_id(&tab.read(cx).doc) == doc);
                (keep(&tabs, cx), unseen(scope.id(), &[session], cx))
            });
            let (saved, unseen) = saved.map_err(|_| Error::Cancelled)?;
            let mut files = saved.await?;
            let on_disk = unseen.await.into_iter().filter(|d| doc_id(&d.doc) == doc);
            files.extend(on_disk.map(|draft| draft.file));
            let any = !files.is_empty();
            kept.extend(files);
            Ok(match any {
                true => "Draft saved".into(),
                false => "No unsaved draft remains in this tab".into(),
            })
        }
        Job::Agent { session, entry, .. } => {
            let running = cx
                .update(|_, cx| {
                    agents(scope.id(), cx).into_iter().any(|a| {
                        let a = a.read(cx);
                        a.workspace() == scope.id() && a.entry_id() == entry && at_work(a)
                    })
                })
                .map_err(|_| Error::Cancelled)?;
            if !running {
                return Ok("Already idle".into());
            }
            cx.update(|_, cx| scope.stop_finish_agent(cx, session, entry.clone()))
                .map_err(|_| Error::Cancelled)?
                .await?;
            // An agent deaf to the stop loses its process within this time.
            for _ in 0..120 {
                let busy = cx
                    .update(|_, cx| {
                        agents(scope.id(), cx).into_iter().any(|a| {
                            let a = a.read(cx);
                            a.workspace() == scope.id() && a.entry_id() == entry && at_work(a)
                        })
                    })
                    .map_err(|_| Error::Cancelled)?;
                if !busy {
                    return Ok(detached_core::sessions::finish::AGENT_STOPPED_BY_OWNER.into());
                }
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
            }
            Err(Error::Other(
                "Stop requested. Resume when the agent is idle.".into(),
            ))
        }
        Job::Process { repo, name } => {
            let running = cx
                .update(|_, cx| {
                    kernel::proc::get_in(cx, scope.id(), &repo, &name)
                        .is_some_and(|p| p.read(cx).running())
                })
                .map_err(|_| Error::Cancelled)?;
            if !running {
                return Ok("Already stopped".into());
            }
            cx.update(|_, cx| {
                scope.edit_process(cx, repo, kernel::proc::Edit::Control { name, op: Op::Stop })
            })
            .map_err(|_| Error::Cancelled)?
            .await?;
            Ok("Stopped".into())
        }
        Job::Archive { session, .. } => {
            ensure_current_drafts(scope, &session, record, cx).await?;
            let open = cx
                .update(|_, cx| {
                    let mut sets = Workspace::get(cx).sessions_in(scope.id()).iter();
                    sets.any(|set| set.id == session && set.archived.is_none())
                })
                .map_err(|_| Error::Cancelled)?;
            if open {
                cx.update(|_, cx| scope.edit_session(cx, EditSession::Archive(session)))
                    .map_err(|_| Error::Cancelled)?
                    .await?;
            }
            Ok("Archived".into())
        }
        Job::Tabs { session } => {
            ensure_current_drafts(scope, &session, record, cx).await?;
            // What is written in its chats comes back with them.
            let goes = |doc: &Doc| !matches!(doc, Doc::Chat { .. });
            cx.update(|window, cx| close_tabs(scope.id(), &session, goes, window, cx))
                .map_err(|_| Error::Cancelled)?;
            Ok("Tabs closed".into())
        }
    }
}
