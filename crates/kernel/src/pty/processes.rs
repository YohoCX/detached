//! Process-tree handles for live local PTYs.

use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};

use detached_core::os;

use super::{Id, Ptys};

impl Ptys {
    /// The local process session for `id` (broker-backed or in-process), if still live.
    pub fn processes(&self, id: Id) -> Option<Arc<os::Session>> {
        let state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        #[cfg(unix)]
        if let Some(run) = state.durable.get(&id) {
            return Some(run.processes.clone());
        }
        state
            .runs
            .get(&id)
            .filter(|run| !run.ended.load(Ordering::Acquire))
            .map(|run| run.processes.clone())
    }

    #[cfg(all(unix, any(test, feature = "testutil")))]
    pub fn broker_pid(&self, id: Id) -> Option<u32> {
        let broker = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .broker
            .clone()?;
        broker.metadata(id)?.broker_pid
    }
}
