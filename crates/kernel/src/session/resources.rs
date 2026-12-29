use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use detached_core::os::{ProcessSampler, ProcessTree, ProcessUsage};
use gpui::{App, AppContext, Entity, Global, Task};
use serde::{Deserialize, Serialize};

use super::{Session, all};
use crate::blocking;

pub(crate) const INTERVAL: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub process: ProcessUsage,
    pub shared: bool,
}

/// What the agents of a mission use.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Load {
    /// By the agent's entry; none where the system does not tell.
    pub of: BTreeMap<String, Option<Usage>>,
    /// Of all of them, each process counted once.
    pub all: Option<ProcessUsage>,
}

/// By workspace and mission.
type Samplers = HashMap<(String, String), Arc<Mutex<ProcessSampler>>>;

#[derive(Default)]
pub(crate) struct Resources {
    usage: HashMap<ProcessTree, Usage>,
    poll: Option<Task<()>>,
    missions: RefCell<Samplers>,
}

struct Index(Entity<Resources>);

impl Global for Index {}

pub(super) fn init(cx: &mut App) {
    let resources = cx.new(|_| Resources::default());
    cx.set_global(Index(resources));
}

impl Resources {
    pub(crate) fn global(cx: &App) -> Entity<Self> {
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

/// How many sessions work through each process.
fn clients(cx: &App) -> HashMap<ProcessTree, usize> {
    let mut clients = HashMap::new();
    for root in all(cx).filter_map(|s| s.read(cx).process_tree()) {
        *clients.entry(root).or_default() += 1;
    }
    clients
}

fn usage(clients: &HashMap<ProcessTree, usize>, root: ProcessTree, process: ProcessUsage) -> Usage {
    let shared = clients.get(&root).is_some_and(|n| *n > 1);
    Usage { process, shared }
}

/// Reads what `agents`, all those of `mission`, use on this machine; runs off the main thread.
pub(crate) fn load(
    cx: &App,
    mission: (String, String),
    agents: &[Entity<Session>],
) -> impl FnOnce() -> Load + Send + use<> {
    let agents = agents.iter().filter_map(|session| {
        let session = session.read(cx);
        let open = session.open.as_ref()?;
        Some((session.entry_id.clone(), open.process_tree()))
    });
    let agents: Vec<_> = agents.collect();
    let clients = clients(cx);
    let live: HashSet<(String, String)> = all(cx)
        .filter_map(|s| {
            let s = s.read(cx);
            s.open.as_ref()?;
            s.who.workset.clone()
        })
        .collect();
    let resources = Resources::global(cx);
    let mut missions = resources.read(cx).missions.borrow_mut();
    missions.retain(|key, _| (*key == mission && !agents.is_empty()) || live.contains(key));
    let sampler = (!agents.is_empty()).then(|| missions.entry(mission).or_default().clone());
    drop(missions);
    move || {
        let Some(sampler) = sampler else {
            return Load::default();
        };
        let roots = agents.iter().filter_map(|(_, root)| *root).collect();
        let (each, all) = sampler.lock().unwrap().sample(roots);
        let known = |root| Some(usage(&clients, root, *each.get(&root)?));
        let of = agents.into_iter().filter_map(|(entry, root)| match root {
            Some(root) => Some((entry, Some(known(root)?))),
            None => Some((entry, None)),
        });
        Load {
            of: of.collect(),
            all,
        }
    }
}

/// Keeps what the working agents use in the feed of an older Detached, which cannot ask for it.
pub(crate) fn watch(cx: &mut App) {
    let resources = Resources::global(cx);
    if resources.read(cx).poll.is_some() || !crate::remote::feeds_older(cx) {
        return;
    }
    resources.update(cx, |state, cx| {
        state.poll = Some(crate::spawn_entity(cx, async move |this, cx| {
            let mut sampler = ProcessSampler::default();
            loop {
                let roots = cx.update(|cx| {
                    let older = crate::remote::feeds_older(cx);
                    all(cx)
                        .filter_map(|s| {
                            let s = s.read(cx);
                            s.process_tree().filter(|_| older && s.is_working())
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
                        let (sample, _) = sampler.sample(roots);
                        (sampler, sample)
                    })
                });
                let (next, sample) = job.await;
                sampler = next;
                let published = this.update(cx, |state, cx| {
                    let clients = clients(cx);
                    let usage = (sample.into_iter())
                        .filter(|(root, _)| clients.contains_key(root))
                        .map(|(root, process)| (root, usage(&clients, root, process)))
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

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn load_drops_samplers_of_missions_without_open_agents(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        cx.update(|cx| {
            let resources = Resources::global(cx);
            {
                let mut missions = resources.read(cx).missions.borrow_mut();
                missions.insert(("ws".into(), "gone".into()), Arc::default());
                missions.insert(("ws".into(), "idle".into()), Arc::default());
            }
            let read = load(cx, ("ws".into(), "other".into()), &[]);
            assert_eq!(read(), Load::default());
            assert!(resources.read(cx).missions.borrow().is_empty());
        });
    }
}
