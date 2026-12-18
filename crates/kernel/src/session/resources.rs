use std::collections::{HashMap, HashSet};
use std::time::Duration;

use detached_core::os::{ProcessSampler, ProcessTree, ProcessUsage};
use gpui::{App, AppContext, Entity, Global, Task};

use super::{Session, all};
use crate::blocking;

const INTERVAL: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Usage {
    pub process: ProcessUsage,
    pub shared: bool,
}

#[derive(Default)]
pub struct Resources {
    usage: HashMap<ProcessTree, Usage>,
    poll: Option<Task<()>>,
}

struct Index(Entity<Resources>);

impl Global for Index {}

pub(super) fn init(cx: &mut App) {
    let resources = cx.new(|_| Resources::default());
    cx.set_global(Index(resources));
}

impl Resources {
    pub fn global(cx: &App) -> Entity<Self> {
        cx.global::<Index>().0.clone()
    }
}

impl Session {
    pub fn resources(&self, cx: &App) -> Option<Usage> {
        if !self.is_working() {
            return None;
        }
        if self.is_mirror() {
            return self.mirrored_resources;
        }
        let tree = self.process_tree()?;
        cx.global::<Index>().0.read(cx).usage.get(&tree).copied()
    }
}

pub(super) fn watch(cx: &mut App) {
    let resources = Resources::global(cx);
    if resources.read(cx).poll.is_some() {
        return;
    }
    resources.update(cx, |state, cx| {
        state.poll = Some(crate::spawn_entity(cx, async move |this, cx| {
            let mut sampler = ProcessSampler::default();
            loop {
                let roots = cx.update(|cx| {
                    all(cx)
                        .filter_map(|s| {
                            let s = s.read(cx);
                            s.process_tree().filter(|_| s.is_working())
                        })
                        .collect::<HashSet<_>>()
                });
                if roots.is_empty() {
                    this.update(cx, |state, cx| {
                        state.poll = None;
                        if !state.usage.is_empty() {
                            state.usage.clear();
                            cx.notify();
                        }
                    })
                    .ok();
                    return;
                }
                let job = cx.update(|cx| {
                    blocking::run(cx, move || {
                        let sample = sampler.sample(roots);
                        (sampler, sample)
                    })
                });
                let (next, sample) = job.await;
                sampler = next;
                let published = this.update(cx, |state, cx| {
                    let mut clients = HashMap::new();
                    for root in all(cx).filter_map(|s| s.read(cx).process_tree()) {
                        *clients.entry(root).or_insert(0) += 1;
                    }
                    let usage = sample
                        .into_iter()
                        .filter_map(|(root, process)| {
                            let shared = *clients.get(&root)? > 1;
                            Some((root, Usage { process, shared }))
                        })
                        .collect();
                    if state.usage != usage {
                        state.usage = usage;
                        cx.notify();
                    }
                });
                if published.is_err() {
                    return;
                }
                cx.background_executor().timer(INTERVAL).await;
            }
        }));
    });
}
