//! Doing what a finish says, one job at a time.

use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::host::Op;
use detached_core::sessions::finish::{Job, Record};
use gpui_kit::AsyncWindowContext;
use kernel::calls::{EditSession, Scope};
use kernel::session;
use kernel::workspace::Workspace;

use super::drafts::{ensure_current_drafts, tab_id};
use super::plan::agents;
use crate::dock;

pub(super) async fn execute(
    scope: &Scope,
    record: &Record,
    job: Job,
    cx: &mut AsyncWindowContext,
) -> Result<String> {
    match job {
        Job::Draft { session, doc, .. } => {
            let draft = cx
                .update(|_, cx| {
                    let tab = dock::tabs_in(scope.id(), cx).into_iter().find(|tab| {
                        let tab = tab.read(cx);
                        tab.session.as_ref() == Some(&session)
                            && tab_id(tab) == doc
                            && tab.unsaved(cx)
                    });
                    tab.map(|tab| {
                        tab.read(cx).draft(cx).ok_or_else(|| {
                            Error::Other("Return to this tab and save it before continuing.".into())
                        })
                    })
                    .transpose()
                })
                .map_err(|_| Error::Cancelled)??;
            if let Some((key, draft)) = draft {
                cx.update(|_, cx| {
                    let data = kernel::core(cx).data_dir.clone();
                    kernel::blocking::run(cx, move || key.save(&data, &draft))
                })
                .map_err(|_| Error::Cancelled)?
                .await?;
                return Ok("Draft saved".into());
            }
            Ok("No unsaved draft remains in this tab".into())
        }
        Job::Agent { session, entry, .. } => {
            let running = cx
                .update(|_, cx| {
                    agents(scope.id(), cx).into_iter().any(|a| {
                        let a = a.read(cx);
                        a.workspace() == scope.id()
                            && a.entry_id() == entry
                            && (a.busy()
                                || a.id.as_ref().is_some_and(|id| {
                                    session::plan_loop::plans(scope.id(), cx)
                                        .any(|p| &p.conductor == id)
                                }))
                    })
                })
                .map_err(|_| Error::Cancelled)?;
            if !running {
                return Ok("Already idle".into());
            }
            cx.update(|_, cx| scope.stop_finish_agent(cx, session, entry.clone()))
                .map_err(|_| Error::Cancelled)?
                .await?;
            // Give the observed run time to acknowledge the stop before archiving.
            for _ in 0..20 {
                let busy = cx
                    .update(|_, cx| {
                        agents(scope.id(), cx).into_iter().any(|a| {
                            let a = a.read(cx);
                            a.workspace() == scope.id() && a.entry_id() == entry && a.busy()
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
            let archived = cx
                .update(|_, cx| {
                    Workspace::get(cx)
                        .sessions_in(scope.id())
                        .iter()
                        .any(|set| set.id == session && set.archived.is_some())
                })
                .map_err(|_| Error::Cancelled)?;
            if !archived {
                cx.update(|_, cx| scope.edit_session(cx, EditSession::Archive(session)))
                    .map_err(|_| Error::Cancelled)?
                    .await?;
            }
            Ok("Archived".into())
        }
        Job::Tabs { session } => {
            ensure_current_drafts(scope, &session, record, cx).await?;
            cx.update(|window, cx| {
                let tabs = dock::tabs_in(scope.id(), cx);
                for tab in tabs {
                    if tab.read(cx).session.as_ref() == Some(&session) {
                        dock::remove_doc(tab, window, cx);
                    }
                }
            })
            .map_err(|_| Error::Cancelled)?;
            Ok("Tabs closed".into())
        }
    }
}
