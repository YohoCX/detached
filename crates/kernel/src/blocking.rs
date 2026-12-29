//! Core blocks, some calls for minutes, so it runs on a pool of plain threads, never on GPUI's executors.

use std::collections::VecDeque;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use detached_core::state::AppState;
use futures::channel::{mpsc as chan, oneshot};
use futures::future::AbortHandle;
use futures::{FutureExt, StreamExt};
use gpui::{App, Global, Task};

type Job = Box<dyn FnOnce() + Send>;

/// Enough for fetch all's parallelism next to statuses, logs and finds.
pub const THREADS: usize = 16;
/// How many of them may wait for a forge at a time.
const ASKS: usize = 4;
pub const FRAME: Duration = Duration::from_millis(16);

struct PoolState {
    queue: VecDeque<Job>,
    /// Jobs that ask a forge; the newest goes first, as a click comes after the lists it was in.
    asks: Vec<Job>,
    asking: usize,
    live: usize,
    idle: usize,
    closed: bool,
}

struct Pool {
    inner: Arc<(Mutex<PoolState>, Condvar)>,
    threads: usize,
}

impl Global for Pool {}

/// Writes of the app's own files, one after another.
struct Saves(Arc<Pool>);

impl Global for Saves {}

/// Holds the quit until all is saved: GPUI's own wait is too short for a slow disk.
struct Saved(mpsc::Receiver<()>);

/// Of a disk that does not answer.
const SAVES: Duration = Duration::from_secs(20);

impl Drop for Saved {
    fn drop(&mut self) {
        let _ = self.0.recv_timeout(SAVES);
    }
}

impl PoolState {
    fn ready(&self) -> usize {
        self.queue.len() + self.asks.len().min(ASKS - self.asking)
    }

    /// The next job, and whether it asks a forge.
    fn next(&mut self) -> Option<(Job, bool)> {
        if let Some(job) = self.queue.pop_front() {
            return Some((job, false));
        }
        let job = (self.asking < ASKS).then(|| self.asks.pop()).flatten()?;
        self.asking += 1;
        Some((job, true))
    }
}

impl Pool {
    fn new(threads: usize) -> Self {
        Self {
            threads,
            inner: Arc::new((
                Mutex::new(PoolState {
                    queue: VecDeque::new(),
                    asks: Vec::new(),
                    asking: 0,
                    live: 0,
                    idle: 0,
                    closed: false,
                }),
                Condvar::new(),
            )),
        }
    }

    fn submit(&self, job: Job, ask: bool) {
        let (lock, cvar) = &*self.inner;
        let spawn = {
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            match ask {
                true => state.asks.push(job),
                false => state.queue.push_back(job),
            }
            if state.ready() > state.idle && state.live < self.threads {
                let id = state.live;
                state.live += 1;
                Some(id)
            } else {
                cvar.notify_one();
                None
            }
        };
        if let Some(i) = spawn {
            let inner = self.inner.clone();
            thread::Builder::new()
                .name(format!("core-{i}"))
                .spawn(move || worker(inner))
                .expect("cannot start the core threads");
        }
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.inner;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        state.closed = true;
        cvar.notify_all();
    }
}

fn worker(inner: Arc<(Mutex<PoolState>, Condvar)>) {
    let (lock, cvar) = &*inner;
    loop {
        let (job, ask) = {
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(next) = state.next() {
                    break next;
                }
                if state.closed {
                    return;
                }
                state.idle += 1;
                state = cvar.wait(state).unwrap_or_else(|e| e.into_inner());
                state.idle -= 1;
            }
        };
        job();
        if ask {
            lock.lock().unwrap_or_else(|e| e.into_inner()).asking -= 1;
        }
    }
}

pub(crate) fn init(cx: &mut App) {
    if !cx.has_global::<Pool>() {
        cx.set_global(Pool::new(THREADS));
        cx.set_global(Saves(Arc::new(Pool::new(1))));
        cx.on_app_quit(|cx| {
            let saves = cx.global::<Saves>().0.clone();
            // As it is first polled every other hook has sent its saves.
            async move {
                let (tx, rx) = oneshot::channel();
                let (done, saved) = mpsc::channel();
                let _saved = Saved(saved);
                let last = move || {
                    let _ = done.send(());
                    let _ = tx.send(());
                };
                saves.submit(Box::new(last), false);
                let _ = rx.await;
            }
        })
        .detach();
    }
}

pub(crate) fn submit(cx: &App, job: Job) {
    submit_as(cx, job, false);
}

fn submit_as(cx: &App, job: Job, ask: bool) {
    if let Some(pool) = cx.try_global::<Pool>() {
        pool.submit(job, ask);
    } else {
        static FALLBACK: OnceLock<Pool> = OnceLock::new();
        FALLBACK.get_or_init(|| Pool::new(THREADS)).submit(job, ask);
    }
}

#[cfg(any(test, feature = "testutil"))]
pub fn idle(cx: &App) -> bool {
    let idle = |pool: &Pool| {
        let state = pool.inner.0.lock().unwrap_or_else(|e| e.into_inner());
        state.queue.is_empty() && state.asks.is_empty() && state.idle == state.live
    };
    cx.try_global::<Pool>().is_none_or(idle)
        && cx.try_global::<Saves>().is_none_or(|saves| idle(&saves.0))
}

/// Runs `f` on the pool; the task resolves on the UI thread with its result, after asking the
/// settings snapshot to reload if `f` changed settings. A panic in `f` resumes there.
pub fn run<R: Send + 'static>(cx: &App, f: impl FnOnce() -> R + Send + 'static) -> Task<R> {
    run_as(cx, false, f)
}

/// `run`; what asks a forge goes a few at a time, so one that does not answer holds up only them.
pub(crate) fn run_as<R: Send + 'static>(
    cx: &App,
    ask: bool,
    f: impl FnOnce() -> R + Send + 'static,
) -> Task<R> {
    let (job, done) = job(cx, f);
    submit_as(cx, job, ask);
    done
}

/// How long to wait before what is typed is written: until the typing rests for `rest`, but no
/// longer than eight such after the `first` change that is not written yet.
pub fn until_rest(first: &mut Option<Instant>, rest: Duration, cx: &App) -> Duration {
    let now = cx.background_executor().now();
    let latest = *first.get_or_insert(now) + rest * 8;
    rest.min(latest.saturating_duration_since(now))
}

/// `run` for what the app keeps on disk: one at a time, in order, and the quit waits for all of it.
/// `f` waits for no other save.
pub fn save<R: Send + 'static>(cx: &App, f: impl FnOnce() -> R + Send + 'static) -> Task<R> {
    let (job, done) = job(cx, f);
    match cx.try_global::<Saves>() {
        Some(saves) => saves.0.submit(job, false),
        None => submit(cx, job),
    }
    done
}

fn job<R: Send + 'static>(cx: &App, f: impl FnOnce() -> R + Send + 'static) -> (Job, Task<R>) {
    let (tx, rx) = oneshot::channel();
    let life = crate::Lifetime::of(cx);
    let job = move || {
        let _ = tx.send(panic::catch_unwind(AssertUnwindSafe(f)));
    };
    let done = cx.spawn(async move |cx| {
        let r = match rx.await {
            Ok(Ok(r)) => r,
            Ok(Err(p)) => panic::resume_unwind(p),
            Err(_) => unreachable!("a job always answers"),
        };
        if !life.is_closed() {
            cx.update(crate::settings::refresh);
        }
        r
    });
    (Box::new(job), done)
}

/// Runs `f` on the pool with a sink; what it sends reaches `on_batch` on the UI thread, at most one batch a
/// frame. The task resolves with `f`'s result after the last batch; dropping it stops the batches.
pub fn stream<T: Send + 'static, R: Send + 'static>(
    cx: &App,
    f: impl FnOnce(&(dyn Fn(T) + Sync)) -> R + Send + 'static,
    mut on_batch: impl FnMut(Vec<T>, &mut App) + 'static,
) -> Task<R> {
    let (tx, mut rx) = chan::unbounded();
    let life = crate::Lifetime::of(cx);
    let done = run(cx, move || {
        f(&move |item| {
            let _ = tx.unbounded_send(item);
        })
    });
    cx.spawn(async move |cx| {
        while let Some(first) = rx.next().await {
            if life.is_closed() {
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

    pub fn cancel(&self) {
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
    use std::sync::{Barrier, RwLock};
    use std::time::Instant;

    use futures::FutureExt;
    use gpui::TestAppContext;

    use super::*;

    /// Lets the test executor wait for the pool's real threads.
    fn finish<R: 'static>(cx: &mut TestAppContext, task: Task<R>) -> R {
        cx.executor().allow_parking();
        cx.foreground_executor().block_test(task)
    }

    #[gpui::test]
    fn runs_off_the_ui_thread_and_resumes_on_it(cx: &mut TestAppContext) {
        cx.update(init);
        let ui = thread::current().id();
        let task = cx.update(|cx| run(cx, move || thread::current().id()));
        assert_ne!(finish(cx, task), ui);
    }

    #[gpui::test]
    fn runs_sixteen_jobs_at_once(cx: &mut TestAppContext) {
        cx.update(init);
        let barrier = Arc::new(Barrier::new(THREADS));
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
    fn a_few_jobs_ask_a_forge_at_a_time_and_the_newest_goes_first(cx: &mut TestAppContext) {
        cx.update(init);
        let (began, order) = mpsc::channel();
        let gate = Arc::new(RwLock::new(()));
        let held = gate.write().unwrap();
        let jobs: Vec<_> = (0..THREADS * 2)
            .map(|n| {
                let (began, gate) = (began.clone(), gate.clone());
                cx.update(|cx| {
                    run_as(cx, true, move || {
                        began.send(n).unwrap();
                        drop(gate.read().unwrap());
                    })
                })
            })
            .collect();
        let limit = detached_core::testutil::scaled(Duration::from_secs(10));
        let first = (0..ASKS).map(|_| order.recv_timeout(limit).unwrap());
        assert_eq!(first.count(), ASKS);
        let local = cx.update(|cx| run(cx, || 42));
        assert_eq!(finish(cx, local), 42);
        assert!(order.try_recv().is_err(), "the others wait");
        drop(held);
        for job in jobs {
            finish(cx, job);
        }
        assert!(order.recv_timeout(limit).unwrap() >= THREADS);
        assert_eq!(order.try_iter().count(), THREADS * 2 - ASKS - 1);
    }

    #[gpui::test]
    fn saves_go_in_order_and_the_quit_waits_for_them(cx: &mut TestAppContext) {
        cx.update(init);
        let dir = tempfile::tempdir().unwrap();
        let (go, gate) = mpsc::channel::<()>();
        let file = dir.path().join("file");
        let write = |text: &'static str| {
            let file = file.clone();
            move || {
                (0..20).for_each(|_| detached_core::store::atomic(&file, text.as_bytes()).unwrap())
            }
        };
        let (first, second, last) = (write("first"), write("second"), write("last"));
        cx.update(|cx| {
            save(cx, move || {
                let _ = gate.recv();
                first();
            })
            .detach();
            save(cx, second).detach();
            let mut last = Some((go, last));
            cx.on_app_quit(move |cx| {
                let (go, last) = last.take().unwrap();
                save(cx, last).detach();
                drop(go);
                std::future::ready(())
            })
            .detach();
        });
        cx.update(|cx| cx.shutdown());
        assert_eq!(std::fs::read_to_string(file).unwrap(), "last");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[gpui::test]
    fn two_apps_have_independent_blocking_pools(cx: &mut TestAppContext) {
        cx.update(init);
        let mut other = cx.new_app();
        other.update(init);

        let ready = Arc::new(Barrier::new(THREADS + 1));
        let gate = Arc::new(RwLock::new(()));
        let held = gate.write().unwrap();
        let blocked: Vec<_> = (0..THREADS)
            .map(|_| {
                let (ready, gate) = (ready.clone(), gate.clone());
                cx.update(|cx| {
                    run(cx, move || {
                        ready.wait();
                        drop(gate.read().unwrap());
                    })
                })
            })
            .collect();
        ready.wait();

        let task = other.update(|cx| run(cx, || 42));
        assert_eq!(finish(&mut other, task), 42);

        drop(held);
        for task in blocked {
            finish(cx, task);
        }
    }

    #[gpui::test]
    fn streams_every_item_in_order_and_then_the_result(cx: &mut TestAppContext) {
        cx.update(init);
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
        cx.update(init);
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
        cx.update(init);
        let (alive, closed) = oneshot::channel();
        cx.update(|cx| {
            cx.set_global(crate::AppLifetime {
                _alive: Some(alive),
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
        ready_rx
            .recv_timeout(detached_core::testutil::scaled(Duration::from_secs(10)))
            .unwrap();
        cx.update(crate::end);
        go_tx.send(()).unwrap();
        assert_eq!(finish(cx, task), "done");
        assert_eq!(*seen.borrow(), 0);
    }
}
