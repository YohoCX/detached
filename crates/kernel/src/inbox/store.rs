use std::cell::{Cell, RefCell};
use std::rc::Rc;

use detached_core::error::{Error, Result};
use detached_core::inbox::{Saved, Store, WorkerOutcome};
use detached_core::logger;
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use gpui::{App, AppContext, AsyncApp, Entity, Global, Subscription, Task};

use crate::activity::Notice;
use crate::blocking;

use super::{
    Generation, Messages, Wake, has_report, problem, report_wake_suppressed, save_report, wake,
};

/// Coalesces worker activity disk writes so tool-call titles do not rewrite `messages.json` every step.
pub(super) const ACTIVITY_DEBOUNCE: std::time::Duration = std::time::Duration::from_secs(10);
pub(super) const STORE_CLOSED: &str = "The message store closed.";
pub(super) const LOAD_FAILED: &str = "Could not load messages: ";

type Edit = Box<dyn FnOnce(&mut Saved) -> Result<bool>>;

pub(super) struct Arrival {
    pub(super) to: String,
    pub(super) id: String,
    pub(super) why: Wake,
}

enum Req {
    Write(EditReq, oneshot::Sender<Result<()>>),
    Flush,
}

enum Commit {
    Unchanged,
    Saved,
    Deferred,
}

struct EditReq {
    edit: Edit,
    arrival: Option<Arrival>,
    generation: Option<Generation>,
    debounce: bool,
}

pub(super) struct GlobalMessages {
    pub(super) entity: Entity<Messages>,
    tx: mpsc::UnboundedSender<Req>,
    _quit: Subscription,
}

impl Global for GlobalMessages {}

pub(crate) fn init(cx: &mut App) {
    let m = cx.new(|_| Messages::default());
    let (tx, rx) = mpsc::unbounded::<Req>();
    let flush_tx = tx.clone();
    let dirty = Rc::new(Cell::new(false));
    let store_ref: Rc<RefCell<Option<Store>>> = Rc::new(RefCell::new(None));
    let (quit_m, quit_dirty, quit_store) = (m.clone(), dirty.clone(), store_ref.clone());
    let _quit = cx.on_app_quit(move |cx| {
        if quit_dirty.replace(false)
            && let Some(store) = quit_store.borrow().clone()
        {
            let saved = quit_m.read(cx).local.saved.clone();
            let write = move || {
                if let Err(e) = store.save(&saved) {
                    logger::warn("messages", format!("Could not save them: {e}"));
                }
            };
            blocking::save(cx, write).detach();
        }
        std::future::ready(())
    });
    cx.set_global(GlobalMessages {
        entity: m.clone(),
        tx,
        _quit,
    });
    super::prune::attach(cx, &m);
    let core = crate::core(cx).clone();
    let load = blocking::run(cx, move || {
        let store = Store::open(&core)?;
        let mut saved = store.load()?;
        let pruned = super::prune::saved(&core, &mut saved) | saved.prune_read();
        if pruned {
            store.save(&saved)?;
        }
        Ok::<_, Error>((saved, store))
    });
    crate::spawn(cx, async move |cx| {
        let store = match load.await {
            Ok((saved, store)) => {
                *store_ref.borrow_mut() = Some(store.clone());
                cx.update(|cx| {
                    let pending: Vec<_> = saved
                        .wake
                        .iter()
                        .filter(|id| has_report(&saved, id))
                        .cloned()
                        .collect();
                    for (worker, dispatch) in &saved.dispatches {
                        let (worker, dispatch) = (worker.clone(), dispatch.clone());
                        let core = crate::core(cx).clone();
                        crate::spawn(cx, async move |cx| {
                            let conductor = dispatch.conductor.clone();
                            let text = cx.update(|cx| {
                                let worker = worker.clone();
                                blocking::run(cx, move || dispatch.report(
                                    &core, &worker, "The worker was interrupted before it saved a final report; the cause is unknown.", detached_core::os::now(), true,
                                ))
                            }).await;
                            save_report(cx, &worker, &conductor, text, WorkerOutcome::Failed).await;
                            cx.update(|cx| crate::chat::open_conductor(cx, conductor));
                        }).detach();
                    }
                    for (run, active) in &saved.councils {
                        crate::council::live::recover_in(run.clone(), active.clone(), cx);
                    }
                    let watches = saved.watches.clone();
                    m.update(cx, |m, cx| {
                        m.local.saved = saved;
                        m.loaded = true;
                        cx.notify();
                    });
                    super::watch::restore(cx, watches);
                    for id in pending {
                        wake(cx, &id, Wake::Report);
                        crate::chat::open_conductor(cx, id);
                    }
                });
                Ok(store)
            }
            Err(e) => {
                let why = format!("{LOAD_FAILED}{e}");
                cx.update(|cx| {
                    m.update(cx, |m, _| m.loaded = true);
                    problem(cx, &why);
                });
                Err(why)
            }
        };
        run_writes(cx, &m, store, rx, flush_tx, dirty).await;
    })
    .detach();
}

async fn run_writes(
    cx: &mut AsyncApp,
    m: &Entity<Messages>,
    store: std::result::Result<Store, String>,
    mut rx: mpsc::UnboundedReceiver<Req>,
    flush_tx: mpsc::UnboundedSender<Req>,
    dirty: Rc<Cell<bool>>,
) {
    let mut flush: Option<Task<()>> = None;
    while let Some(req) = rx.next().await {
        match req {
            Req::Flush => {
                flush = None;
                if let Ok(store) = &store
                    && dirty.replace(false)
                {
                    let saved = cx.update(|cx| m.read(cx).local.saved.clone());
                    let store = store.clone();
                    let done = cx.update(|cx| blocking::save(cx, move || store.save(&saved)));
                    if let Err(e) = done.await {
                        dirty.set(true);
                        cx.update(|cx| problem(cx, &format!("Could not save messages: {e}")));
                    }
                }
            }
            Req::Write(req, reply) => {
                let result = match &store {
                    Ok(store) => match commit(cx, m, store, req, &dirty).await {
                        Ok(Commit::Unchanged) => Ok(()),
                        Ok(Commit::Saved) => {
                            flush = None;
                            Ok(())
                        }
                        Ok(Commit::Deferred) => {
                            dirty.set(true);
                            if flush.is_none() {
                                let tx = flush_tx.clone();
                                flush = Some(cx.update(|cx| {
                                    crate::spawn(cx, async move |cx| {
                                        cx.background_executor().timer(ACTIVITY_DEBOUNCE).await;
                                        let _ = tx.unbounded_send(Req::Flush);
                                    })
                                }));
                            }
                            Ok(())
                        }
                        Err(e) => Err(e),
                    },
                    Err(why) => Err(Error::Other(why.clone())),
                };
                let _ = reply.send(result);
            }
        }
    }
}

async fn commit(
    cx: &mut AsyncApp,
    m: &Entity<Messages>,
    store: &Store,
    req: EditReq,
    dirty: &Cell<bool>,
) -> Result<Commit> {
    let EditReq {
        edit,
        arrival,
        generation,
        debounce,
    } = req;
    let mut saved = cx.update(|cx| {
        if generation
            .as_ref()
            .is_some_and(|expected| !expected.matches(cx))
        {
            return Err(Error::Other(
                "The receiving conversation’s runtime changed".into(),
            ));
        }
        Ok(m.read(cx).local.saved.clone())
    })?;
    if !edit(&mut saved)? {
        return Ok(Commit::Unchanged);
    }
    if debounce {
        cx.update(|cx| {
            m.update(cx, |m, cx| {
                m.local.saved = saved;
                cx.notify();
            });
        });
        return Ok(Commit::Deferred);
    }
    // It holds what was put off, and the quit writes nothing older after it.
    let put_off = dirty.replace(false);
    let store = store.clone();
    let done = cx.update(|cx| {
        blocking::save(cx, move || {
            store.save(&saved)?;
            Ok::<_, Error>(saved)
        })
    });
    let saved = done.await.inspect_err(|_| dirty.set(put_off))?;
    cx.update(|cx| {
        m.update(cx, |m, cx| {
            m.local.saved = saved;
            cx.notify();
        });
        if let Some(Arrival { to, id, why }) = arrival
            && generation
                .as_ref()
                .is_none_or(|expected| expected.matches(cx))
        {
            if why == Wake::Report {
                let title = if id.starts_with("council:") {
                    match id.contains(":paused") {
                        true => "Council paused",
                        false => "Council result received",
                    }
                } else if id.starts_with("ask:") {
                    "Worker asked the lead"
                } else {
                    "Worker report received"
                };
                crate::activity::notify(
                    Notice {
                        title: title.into(),
                        ..Notice::default()
                    },
                    cx,
                );
            }
            let suppressed = why == Wake::Report
                && m.read(cx)
                    .local
                    .inbox(&to)
                    .iter()
                    .find(|message| message.id == id)
                    .is_some_and(report_wake_suppressed);
            if !suppressed {
                wake(cx, &to, why);
            }
        }
    });
    Ok(Commit::Saved)
}

pub(super) fn write(
    cx: &App,
    edit: impl FnOnce(&mut Saved) -> Result<bool> + 'static,
    arrival: Option<Arrival>,
) -> Task<Result<()>> {
    write_with(cx, edit, arrival, None, false)
}

pub(super) fn write_checked(
    cx: &App,
    edit: impl FnOnce(&mut Saved) -> Result<bool> + 'static,
    arrival: Option<Arrival>,
    generation: Option<Generation>,
) -> Task<Result<()>> {
    write_with(cx, edit, arrival, generation, false)
}

pub(super) fn write_debounced(
    cx: &App,
    edit: impl FnOnce(&mut Saved) -> Result<bool> + 'static,
) -> Task<Result<()>> {
    write_with(cx, edit, None, None, true)
}

fn write_with(
    cx: &App,
    edit: impl FnOnce(&mut Saved) -> Result<bool> + 'static,
    arrival: Option<Arrival>,
    generation: Option<Generation>,
    debounce: bool,
) -> Task<Result<()>> {
    let (reply, done) = oneshot::channel();
    let _ = cx.global::<GlobalMessages>().tx.unbounded_send(Req::Write(
        EditReq {
            edit: Box::new(edit),
            arrival,
            generation,
            debounce,
        },
        reply,
    ));
    cx.spawn(async move |_| done.await.map_err(|_| Error::Other(STORE_CLOSED.into()))?)
}

pub(crate) fn ready(cx: &App) -> Task<()> {
    if Messages::global(cx).read(cx).loaded {
        return Task::ready(());
    }
    written(cx)
}

/// Once every change asked for so far is made.
pub(crate) fn written(cx: &App) -> Task<()> {
    let done = write(cx, |_| Ok(false), None);
    cx.spawn(async move |_| _ = done.await)
}

pub(super) fn save_in_background(cx: &App, done: Task<Result<()>>) {
    crate::spawn(cx, async move |cx| {
        if let Err(e) = done.await {
            cx.update(|cx| problem(cx, &format!("Could not save messages: {e}")));
        }
    })
    .detach();
}
