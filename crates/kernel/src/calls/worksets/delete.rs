use std::path::{Path, PathBuf};

use detached_core::backend::{Kind, Spec};
use detached_core::error::{Error, Result};
use detached_core::sessions;
use gpui::{App, AsyncApp, Task};

use super::WorksetReply;
use crate::activity::Activity;
use crate::calls::{Reply, ScopeId};
use crate::workspace::Workspace;
use crate::{chat, session, workset};

async fn stop_session_work(scope: &ScopeId, ws: &str, id: &str, cx: &mut AsyncApp) -> Result<()> {
    let paths: Vec<PathBuf> = cx.update(|cx| {
        Workspace::get(cx)
            .sessions_in(scope)
            .iter()
            .find(|s| s.id == id)
            .into_iter()
            .flat_map(|s| &s.members)
            .filter(|m| m.claims_path())
            .map(|m| PathBuf::from(&m.path))
            .collect()
    });
    let roots: Vec<(PathBuf, PathBuf)> = if paths.is_empty() {
        vec![]
    } else {
        cx.update(|cx| {
            crate::blocking::run(cx, move || {
                paths
                    .into_iter()
                    .map(|path| {
                        let real = detached_core::os::real(&path);
                        (path, real)
                    })
                    .collect()
            })
        })
        .await
    };
    let (mut closing, under) = cx.update(|cx| {
        session::plan::stop_mission(cx, id);
        let mut closing = Vec::new();
        let chats: Vec<_> = chat::all(scope, cx)
            .filter(|c| c.read(cx).owned_by(ws, id))
            .cloned()
            .collect();
        for c in &chats {
            closing.extend(c.read(cx).session_ids(cx));
            // Its tab closes too, so what waits stays with the conversation.
            if let Some(said) = c.read(cx).conversation(cx).map(str::to_owned) {
                c.update(cx, |c, cx| c.put_by(&said, cx));
            }
            chat::close(c, cx);
        }
        (closing, chat::close_under_task(scope, roots.clone(), cx))
    });
    closing.extend(under.await);
    cx.update(|cx| {
        let live: Vec<_> = session::all(cx)
            .filter(|s| {
                let s = s.read(cx);
                s.who
                    .workset
                    .as_ref()
                    .is_some_and(|(w, i)| w == ws && i == id)
                    || roots.iter().any(|(r, real_r)| {
                        let p = Path::new(&s.spec.repo);
                        p.starts_with(r) || p.starts_with(real_r)
                    })
            })
            .collect();
        for s in live {
            if let Some(sid) = s.read(cx).id.clone() {
                closing.push(sid);
            }
            s.update(cx, |s, cx| s.end(cx));
        }
    });
    session::wait_closed(&closing, cx).await
}

/// Each session in turn: stops open work, removes clean worktrees and merged branches, then chats and record.
pub(super) fn delete_sessions(
    scope: ScopeId,
    ids: Vec<String>,
    cx: &mut App,
) -> Task<Result<Reply>> {
    let core = crate::core(cx).clone();
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let mut failed = None;
            for id in ids {
                let (ws, core) = (scope.workspace.clone(), core.clone());
                let step = async {
                    // In History its chats keep what waits in their queues, should the mission stay.
                    let (w, i, c) = (ws.clone(), id.clone(), core.clone());
                    let archived = cx.update(|cx| {
                        crate::blocking::run(cx, move || {
                            let live = sessions::get(&c, &w, &i)?.archived.is_none();
                            live.then(|| sessions::archive(&c, &w, &i)).transpose()
                        })
                    });
                    if let Some(set) = archived.await? {
                        cx.update(|cx| workset::publish(&scope, Some(&set), cx));
                    }
                    stop_session_work(&scope, &ws, &id, cx).await?;
                    let (w, i) = (ws.clone(), id.clone());
                    let left = cx
                        .update(|cx| {
                            Activity::global(cx).update(cx, |a, cx| {
                                a.run_op_in(
                                    scope.clone(),
                                    "",
                                    "Delete session",
                                    move |core, op, _| {
                                        core.op(op, |cancel| {
                                            sessions::delete_checkouts(core, &w, &i, cancel)
                                        })
                                    },
                                    cx,
                                )
                            })
                        })
                        .await?;
                    if left.keeps_record() {
                        return Ok(());
                    }
                    let chats = cx.update(|cx| chat::owned_by(&ws, &id, cx));
                    for (chat_id, provider, cwd) in chats {
                        let spec = Spec::new(provider, &cwd, Kind::Chat);
                        cx.update(|cx| session::delete(spec, chat_id, cx)).await?;
                    }
                    let (w, i) = (ws.clone(), id.clone());
                    cx.update(|cx| {
                        crate::blocking::run(cx, move || sessions::delete_record(&core, &w, &i))
                    })
                    .await?;
                    cx.update(|cx| chat::forget_mission(&scope, &id, cx));
                    Ok(())
                };
                if let Err(e) = step.await {
                    let cancelled = matches!(e, Error::Cancelled);
                    failed.get_or_insert(e);
                    if cancelled {
                        break;
                    }
                }
            }
            cx.update(|cx| {
                workset::publish(&scope, None, cx);
                session::history_changed(cx);
            });
            failed.map_or(Ok(Reply::Workset(WorksetReply::Saved(None))), Err)
        },
    )
}
