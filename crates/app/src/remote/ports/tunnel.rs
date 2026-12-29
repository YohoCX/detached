//! Port forward teardown serialization and live-metrics watching.

use std::collections::HashMap;
use std::pin::pin;

use detached_remote::Forward;
use futures::FutureExt;
use futures::channel::oneshot;
use futures::future::{Either, LocalBoxFuture, Shared, select};
use gpui_kit::{Context, Task};

use super::{ForwardState, Forwards};

pub(super) type Waiter = Shared<LocalBoxFuture<'static, ()>>;

/// Tracks local ports whose previous listener or in-flight bind is still closing.
#[derive(Default)]
pub(super) struct Closing {
    next: u64,
    ports: HashMap<u16, (u64, Waiter)>,
}

impl Closing {
    pub(super) fn wait(&self, port: u16) -> Option<Waiter> {
        self.ports.get(&port).map(|(_, w)| w.clone())
    }

    pub(super) fn track(
        &mut self,
        port: u16,
        done: impl Future<Output = ()> + 'static,
        cx: &mut Context<Forwards>,
    ) {
        self.next += 1;
        let id = self.next;
        let prev = self.ports.remove(&port).map(|(_, w)| w);
        let (tx, rx) = oneshot::channel();
        let waiter: Waiter = rx.map(|_| ()).boxed_local().shared();
        self.ports.insert(port, (id, waiter));
        kernel::spawn_entity(cx, async move |this, cx| {
            if let Some(prev) = prev {
                prev.await;
            }
            done.await;
            _ = tx.send(());
            this.update(cx, |this, _| {
                if this
                    .closing
                    .ports
                    .get(&port)
                    .is_some_and(|(cur, _)| *cur == id)
                {
                    this.closing.ports.remove(&port);
                }
            })
            .ok();
        })
        .detach();
    }
}

pub(super) fn watch(
    key: (String, u16),
    remote: u16,
    generation: u64,
    forward: &Forward,
    cx: &mut Context<Forwards>,
) -> Task<()> {
    let mut active_rx = forward.active.clone();
    let mut error_rx = forward.last_error.clone();
    kernel::spawn_entity(cx, async move |this, cx| {
        loop {
            let event = {
                let a = pin!(active_rx.changed());
                let e = pin!(error_rx.changed());
                match select(a, e).await {
                    Either::Left((Ok(()), _)) => Some(true),
                    Either::Right((Ok(()), _)) => Some(false),
                    _ => None,
                }
            };
            match event {
                Some(true) => {
                    let count = *active_rx.borrow();
                    let res = this.update(cx, |this, cx| {
                        if let Some(entry) = this.entries.get_mut(&key)
                            && entry.generation == generation
                        {
                            entry.active = count;
                            cx.notify();
                        }
                    });
                    if res.is_err() {
                        break;
                    }
                }
                Some(false) => {
                    let err = error_rx.borrow().clone();
                    let res = this.update(cx, |this, cx| {
                        let Some(entry) = this.entries.get_mut(&key) else {
                            return;
                        };
                        if entry.generation != generation {
                            return;
                        }
                        let changed = entry.last_error != err;
                        entry.last_error = err.clone();
                        if changed && let Some(msg) = err {
                            let text = if entry.state == ForwardState::Offline {
                                format!(
                                    "Forward localhost:{} → :{remote} is offline: {msg}",
                                    entry.local
                                )
                            } else {
                                format!("Forward localhost:{} → :{remote}: {msg}", entry.local)
                            };
                            kernel::activity::say(text, true, cx);
                        }
                        cx.notify();
                    });
                    if res.is_err() {
                        break;
                    }
                }
                None => break,
            }
        }
    })
}
