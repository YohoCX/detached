//! What goes into a shell, in its order and within a bound.

use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use detached_core::error::{Error, Result};
use futures::channel::oneshot;

use super::{Control, Size, missing};

pub const INPUT_BYTES: usize = 256 * 1024;
pub(super) const REPLY_BYTES: usize = 64 * 1024;

#[derive(Clone, Default)]
pub(crate) struct Budget(Arc<AtomicUsize>);

pub(crate) struct Charge {
    budget: Budget,
    bytes: usize,
}

impl Budget {
    pub(crate) fn reserve(&self, bytes: usize, limit: usize) -> Result<Charge> {
        self.0
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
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
}

impl Drop for Charge {
    fn drop(&mut self) {
        self.budget.0.fetch_sub(self.bytes, Ordering::Relaxed);
    }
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
        let (writes, wake) = &*self.writes;
        *writes.lock().unwrap() = Writes {
            closed: true,
            ..Writes::default()
        };
        wake.notify_all();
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
