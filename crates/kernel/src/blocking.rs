//! Core blocks, some calls for minutes, so it runs on a pool of plain threads, never on GPUI's executors.

use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread;
use std::time::Duration;

use detached_core::state::AppState;
use futures::channel::{mpsc as chan, oneshot};
use futures::future::AbortHandle;
use futures::{FutureExt, StreamExt};
use gpui::{App, Task};

type Job = Box<dyn FnOnce() + Send>;

/// Enough for fetch all's parallelism next to statuses, logs and finds.
pub const THREADS: usize = 16;
pub const FRAME: Duration = Duration::from_millis(16);

pub(crate) fn submit(job: Job) {
    static POOL: OnceLock<mpsc::Sender<Job>> = OnceLock::new();
    let pool = POOL.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        for i in 0..THREADS {
            let rx = rx.clone();
            thread::Builder::new()
                .name(format!("core-{i}"))
                .spawn(move || {
                    loop {
                        // Its own statement, so the lock is released before the job runs.
                        let job = rx.lock().unwrap().recv();
                        match job {
                            Ok(job) => job(),
                            Err(_) => return,
                        }
                    }
                })
                .expect("cannot start the core threads");
        }
        tx
    });
    // The pool lives as long as the process, so sending cannot fail.
    let _ = pool.send(job);
}

/// Runs `f` on the pool; the task resolves on the UI thread with its result, after asking the
/// settings snapshot to reload if `f` changed settings. A panic in `f` resumes there.
pub fn run<R: Send + 'static>(cx: &App, f: impl FnOnce() -> R + Send + 'static) -> Task<R> {
    let (tx, rx) = oneshot::channel();
    let closed = cx
        .try_global::<crate::AppLifetime>()
        .map(|life| life.closed.clone());
    submit(Box::new(move || {
        let _ = tx.send(panic::catch_unwind(AssertUnwindSafe(f)));
    }));
    cx.spawn(async move |cx| {
        let r = match rx.await {
            Ok(Ok(r)) => r,
            Ok(Err(p)) => panic::resume_unwind(p),
            Err(_) => unreachable!("a job always answers"),
        };
        if closed.is_none_or(|closed| closed.now_or_never().is_none()) {
            cx.update(crate::settings::refresh);
        }
        r
    })
}

/// Runs `f` on the pool with a sink; what it sends reaches `on_batch` on the UI thread, at most one batch a
/// frame. The task resolves with `f`'s result after the last batch; dropping it stops the batches.
pub fn stream<T: Send + 'static, R: Send + 'static>(
    cx: &App,
    f: impl FnOnce(&(dyn Fn(T) + Sync)) -> R + Send + 'static,
    mut on_batch: impl FnMut(Vec<T>, &mut App) + 'static,
) -> Task<R> {
    let (tx, mut rx) = chan::unbounded();
    let closed = cx
        .try_global::<crate::AppLifetime>()
        .map(|life| life.closed.clone());
    let done = run(cx, move || {
        f(&move |item| {
            let _ = tx.unbounded_send(item);
        })
    });
    cx.spawn(async move |cx| {
        while let Some(first) = rx.next().await {
            if closed
                .as_ref()
                .is_some_and(|closed| closed.clone().now_or_never().is_some())
            {
                break;
            }
            let mut batch = vec![first];
            let mut ended = false;
            loop {
                match rx.next().now_or_never() {
                    Some(Some(item)) => batch.push(item),
                    Some(None) => {
                        ended = true;
                        break;
                    }
                    None => break,
                }
            }
            cx.update(|cx| on_batch(batch, cx));
            if ended {
                break;
            }
            cx.background_executor().timer(FRAME).await;
        }
        done.await
    })
}

enum QueryTarget {
    Local(Arc<AppState>, Option<AbortHandle>),
    Remote(Mutex<Option<oneshot::Sender<()>>>),
}

/// Dropping the handle cancels its local operation or remote request.
pub struct QueryId {
    pub id: u64,
    target: QueryTarget,
}

impl QueryId {
    pub fn new(cx: &App) -> Self {
        Self::local(cx, None)
    }

    pub(crate) fn local(cx: &App, wake: Option<AbortHandle>) -> Self {
        let core = crate::core(cx).clone();
        Self {
            id: core.ops.id(),
            target: QueryTarget::Local(core, wake),
        }
    }

    pub(crate) fn registered(id: u64, cx: &App) -> Self {
        Self {
            id,
            target: QueryTarget::Local(crate::core(cx).clone(), None),
        }
    }

    pub(crate) fn remote(id: u64) -> (Self, oneshot::Receiver<()>) {
        let (tx, rx) = oneshot::channel();
        let query = Self {
            id,
            target: QueryTarget::Remote(Mutex::new(Some(tx))),
        };
        (query, rx)
    }

    pub(crate) fn cancel(&self) {
        match &self.target {
            QueryTarget::Local(core, wake) => {
                core.ops.cancel(self.id);
                if let Some(wake) = wake {
                    wake.abort();
                }
            }
            QueryTarget::Remote(tx) => {
                if let Some(tx) = tx.lock().unwrap().take() {
                    let _ = tx.send(());
                }
            }
        }
    }
}

impl Drop for QueryId {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Instant;

    use gpui::TestAppContext;

    use super::*;

    /// Lets the test executor wait for the pool's real threads.
    fn finish<R: 'static>(cx: &mut TestAppContext, task: Task<R>) -> R {
        cx.executor().allow_parking();
        cx.foreground_executor().block_test(task)
    }

    #[gpui::test]
    fn runs_off_the_ui_thread_and_resumes_on_it(cx: &mut TestAppContext) {
        let ui = thread::current().id();
        let task = cx.update(|cx| run(cx, move || thread::current().id()));
        assert_ne!(finish(cx, task), ui);
    }

    #[gpui::test]
    fn runs_sixteen_jobs_at_once(cx: &mut TestAppContext) {
        let barrier = Arc::new(std::sync::Barrier::new(THREADS));
        let tasks: Vec<_> = (0..THREADS)
            .map(|_| {
                let b = barrier.clone();
                cx.update(|cx| run(cx, move || b.wait().is_leader()))
            })
            .collect();
        let leaders = tasks.into_iter().map(|t| finish(cx, t)).filter(|l| *l);
        assert_eq!(leaders.count(), 1);
    }

    #[gpui::test]
    fn streams_every_item_in_order_and_then_the_result(cx: &mut TestAppContext) {
        let got = Rc::new(RefCell::new(vec![]));
        let sink = got.clone();
        let start = Instant::now();
        let task = cx.update(|cx| {
            stream(
                cx,
                |send| {
                    (0..1000).for_each(send);
                    "done"
                },
                move |batch, _| sink.borrow_mut().push(batch),
            )
        });
        assert_eq!(finish(cx, task), "done");
        let batches = got.borrow();
        let items: Vec<i32> = batches.iter().flatten().copied().collect();
        assert_eq!(items, (0..1000).collect::<Vec<_>>());
        assert!(batches.len() < 1000, "items come in batches");
        assert!(start.elapsed() < detached_core::testutil::scaled(Duration::from_secs(10)));
    }

    #[gpui::test]
    #[should_panic(expected = "core bug")]
    fn a_panic_in_the_job_resumes_on_the_ui_thread(cx: &mut TestAppContext) {
        let task = cx.update(|cx| run(cx, || -> () { panic!("core bug") }));
        finish(cx, task);
    }

    #[gpui::test]
    fn a_dropped_query_id_cancels_its_query(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let (query, other) = cx.update(|cx| (QueryId::new(cx), QueryId::new(cx)));
        let core = cx.update(|cx| crate::core(cx).clone());
        let cancelled = |id| core.ops.start(id).load(std::sync::atomic::Ordering::SeqCst);
        let id = query.id;
        drop(query);
        assert!(cancelled(id));
        assert!(!cancelled(other.id));
    }

    #[gpui::test]
    fn stream_stops_batches_after_app_lifetime_closes(cx: &mut TestAppContext) {
        let (alive, closed) = oneshot::channel();
        cx.update(|cx| {
            cx.set_global(crate::AppLifetime {
                _alive: alive,
                closed: closed.shared(),
            });
        });
        let (ready_tx, ready_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel();
        let seen = Rc::new(RefCell::new(0usize));
        let count = seen.clone();
        let task = cx.update(|cx| {
            stream(
                cx,
                move |send| {
                    let _ = ready_tx.send(());
                    let _ = go_rx.recv();
                    send(1);
                    "done"
                },
                move |batch, _| *count.borrow_mut() += batch.len(),
            )
        });
        ready_rx.recv().unwrap();
        cx.update(|cx| cx.remove_global::<crate::AppLifetime>());
        go_tx.send(()).unwrap();
        assert_eq!(finish(cx, task), "done");
        assert_eq!(*seen.borrow(), 0);
    }

    #[gpui::test]
    fn spawn_runs_without_app_lifetime(cx: &mut TestAppContext) {
        let ran = Rc::new(RefCell::new(false));
        let flag = ran.clone();
        let task = cx.update(|cx| {
            crate::spawn(cx, async move |_| {
                *flag.borrow_mut() = true;
            })
        });
        finish(cx, task);
        assert!(*ran.borrow());
    }
}
