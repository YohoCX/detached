//! What goes into a shell, in its order and within a bound.

use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Poll, Waker};

use detached_core::error::{Error, Result};
use futures::channel::oneshot;
use futures::future::poll_fn;

use super::{Control, Size, missing};

pub const INPUT_BYTES: usize = 256 * 1024;
pub(super) const REPLY_BYTES: usize = 64 * 1024;

#[derive(Default)]
struct BudgetInner {
    used: AtomicUsize,
    waiters: Mutex<Vec<Waker>>,
}

#[derive(Clone, Default)]
pub(crate) struct Budget(Arc<BudgetInner>);

pub(crate) struct Charge {
    budget: Budget,
    bytes: usize,
}

impl Budget {
    pub(crate) fn reserve(&self, bytes: usize, limit: usize) -> Result<Charge> {
        self.0
            .used
            .try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(bytes).filter(|&total| total <= limit)
            })
            .map_err(|_| {
                Error::Io(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "Terminal input queue is full",
                ))
            })?;
        Ok(Charge {
            budget: self.clone(),
            bytes,
        })
    }

    pub(crate) fn wake(&self) {
        let waiters = std::mem::take(&mut *self.0.waiters.lock().unwrap());
        for waker in waiters {
            waker.wake();
        }
    }

    pub(crate) async fn wait_room(&self, bytes: usize, limit: usize, stop: impl Fn() -> bool) {
        if bytes > limit {
            return;
        }
        let fits = || self.0.used.load(Ordering::Acquire).saturating_add(bytes) <= limit;
        poll_fn(|cx| {
            if fits() || stop() {
                return Poll::Ready(());
            }
            let mut waiters = self.0.waiters.lock().unwrap();
            // Re-check under the lock so a concurrent drop cannot wake before registration.
            if fits() || stop() {
                return Poll::Ready(());
            }
            if !waiters.iter().any(|w| w.will_wake(cx.waker())) {
                waiters.push(cx.waker().clone());
            }
            Poll::Pending
        })
        .await;
    }
}

impl Drop for Charge {
    fn drop(&mut self) {
        self.budget.0.used.fetch_sub(self.bytes, Ordering::AcqRel);
        self.budget.wake();
    }
}

pub(super) fn refusable(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::PermissionDenied
    )
}

type Output = Box<dyn FnMut(&[u8]) + Send>;
pub(super) type Resize = (Size, Option<oneshot::Sender<io::Result<()>>>);
pub(super) type Bytes = (Box<[u8]>, Charge);

#[derive(Default)]
struct Writes {
    input: VecDeque<Bytes>,
    replies: VecDeque<Bytes>,
    sizes: VecDeque<Resize>,
    closed: bool,
}

#[derive(Clone)]
pub struct Input {
    writes: Arc<(Mutex<Writes>, std::sync::Condvar)>,
    closed: Arc<AtomicBool>,
    input: Budget,
    replies: Budget,
}

impl Input {
    pub fn send(&self, control: Control) -> Result<()> {
        match control {
            Control::Input(bytes) => self.enqueue(bytes, false),
            Control::Resize(size) => self.resize(size, None),
            Control::TakeControl => {
                Err(Error::Other("Terminal control belongs to its host".into()))
            }
        }
    }

    pub fn reply(&self, bytes: Vec<u8>) -> Result<()> {
        self.enqueue(bytes, true)
    }

    pub async fn wait_room(&self, bytes: usize) {
        if bytes == 0 {
            return;
        }
        let need = bytes.max(64);
        let closed = || self.closed.load(Ordering::Acquire);
        self.input.wait_room(need, INPUT_BYTES, closed).await;
    }

    fn enqueue(&self, bytes: Vec<u8>, reply: bool) -> Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let (budget, limit) = if reply {
            (&self.replies, REPLY_BYTES)
        } else {
            (&self.input, INPUT_BYTES)
        };
        let charge = budget.reserve(bytes.len().max(64), limit)?;
        let (writes, wake) = &*self.writes;
        let mut writes = writes.lock().unwrap();
        if writes.closed {
            return Err(missing());
        }
        let queue = if reply {
            &mut writes.replies
        } else {
            &mut writes.input
        };
        queue.push_back((bytes.into_boxed_slice(), charge));
        wake.notify_all();
        Ok(())
    }

    pub(super) fn resize(
        &self,
        size: Size,
        ack: Option<oneshot::Sender<io::Result<()>>>,
    ) -> Result<()> {
        let (writes, wake) = &*self.writes;
        let mut writes = writes.lock().unwrap();
        if writes.closed {
            return Err(missing());
        }
        if writes.sizes.len() == 32 {
            return Err(
                io::Error::new(io::ErrorKind::WouldBlock, "Terminal resize queue is full").into(),
            );
        }
        writes.sizes.push_back((size, ack));
        wake.notify_all();
        Ok(())
    }

    pub(super) fn submit(
        &self,
        control: Control,
    ) -> Result<Option<oneshot::Receiver<io::Result<()>>>> {
        if let Control::Resize(size) = control {
            let (done, result) = oneshot::channel();
            self.resize(size, Some(done))?;
            return Ok(Some(result));
        }
        self.send(control)?;
        Ok(None)
    }

    pub(super) fn next_write(&self) -> Option<Bytes> {
        let (writes, wake) = &*self.writes;
        let mut writes = writes.lock().unwrap();
        loop {
            if writes.closed {
                return None;
            }
            if let Some(write) = writes
                .replies
                .pop_front()
                .or_else(|| writes.input.pop_front())
            {
                return Some(write);
            }
            writes = wake.wait(writes).unwrap();
        }
    }

    pub(super) fn next_size(&self) -> Option<Resize> {
        let (writes, wake) = &*self.writes;
        let mut writes = writes.lock().unwrap();
        loop {
            if writes.closed {
                return None;
            }
            if let Some(size) = writes.sizes.pop_front() {
                return Some(size);
            }
            writes = wake.wait(writes).unwrap();
        }
    }

    pub(super) fn close(&self) {
        self.closed.store(true, Ordering::Release);
        let (writes, wake) = &*self.writes;
        let dropped = std::mem::replace(
            &mut *writes.lock().unwrap(),
            Writes {
                closed: true,
                ..Writes::default()
            },
        );
        wake.notify_all();
        drop(dropped);
        self.input.wake();
    }
}

pub struct Io {
    pub(super) input: Input,
    pub(super) output: Option<Output>,
}

impl Io {
    pub fn new() -> Self {
        Self {
            input: Input {
                writes: Arc::default(),
                closed: Arc::new(AtomicBool::new(false)),
                input: Budget::default(),
                replies: Budget::default(),
            },
            output: None,
        }
    }

    pub fn on_output(&mut self, output: impl FnMut(&[u8]) + Send + 'static) {
        self.output = Some(Box::new(output));
    }

    pub fn input(&self) -> Input {
        self.input.clone()
    }
}

impl Default for Io {
    fn default() -> Self {
        Self::new()
    }
}
