//! What the agents of the mission use, read while it is looked at.

use detached_core::os::ProcessUsage;
use detached_core::sessions::MAIN;
use gpui_kit::{App, Context};
use kernel::resource::Interest;
use kernel::session::Session;
use kernel::session::resources::{Load, Usage};
use kernel::workset::load;
use kernel::workspace::Workspace;

use super::Team;

const NOT_KNOWN: &str = "CPU and memory not known";

impl Team {
    /// Called as it is drawn: a reading that finds the one before it never drawn is the last.
    pub(super) fn read_uses(&mut self, cx: &mut Context<Self>) {
        self.drawn = true;
        let w = Workspace::get(cx);
        let (scope, mission) = (w.scope().clone(), w.session_id().to_owned());
        if mission == MAIN || scope.is_older() {
            self.uses = None;
            return;
        }
        let of = (scope.id().clone(), mission);
        if self.uses.as_ref().is_some_and(|(now, _)| *now == of) {
            return;
        }
        let load = load::get(cx, scope, &of.1);
        let read = |this: &mut Self, cx: &mut Context<Self>| {
            let loading = |(_, load): &(_, Interest<Load>)| load.read(cx).loading();
            let done = !this.uses.as_ref().is_some_and(loading);
            if done && !std::mem::take(&mut this.drawn) {
                this.uses = None;
            }
        };
        self.uses = Some((of, Interest::observe_view(load, true, read, cx)));
    }

    pub(super) fn load(&self, agent: &Session, cx: &App) -> Option<String> {
        let Some((_, load)) = &self.uses else {
            // An older host tells it of those at work.
            return agent.resources(cx).as_ref().map(load_text);
        };
        let load = load.read(cx);
        let load = load.value.as_ref().filter(|_| load.error.is_none())?;
        load.of.get(agent.entry_id())?.as_ref().map(load_text)
    }

    /// What they use together, or that it is not known, and a word about it.
    pub(super) fn sum(&self, cx: &App) -> Option<(String, String)> {
        let not_known = |why: &str| Some((NOT_KNOWN.into(), why.into()));
        if Workspace::get(cx).scope().is_older() {
            return not_known("Update Detached on that machine to see what the mission uses");
        }
        let load = self.uses.as_ref()?.1.read(cx);
        if let Some(why) = &load.error {
            return not_known(why);
        }
        let load = load.value.as_ref()?;
        let Some(process) = load.all else {
            let none = load.of.is_empty();
            return not_known("The system does not tell what an agent uses").filter(|_| !none);
        };
        let shared = false;
        Some((
            load_text(&Usage { process, shared }),
            "All agents of the mission, those of its Councils too. What several of them share is counted once.".into(),
        ))
    }
}

fn load_text(load: &Usage) -> String {
    let ProcessUsage {
        cpu_percent,
        memory_bytes,
        partial,
        ..
    } = load.process;
    let memory = if memory_bytes == 0 && partial {
        "unavailable".into()
    } else {
        kit::fmt::human_bytes(memory_bytes)
    };
    let partial = if partial { "Partial · " } else { "" };
    let shared = if load.shared { "Shared · " } else { "" };
    let cpu = cpu_percent.map_or_else(String::new, |cpu| format!("CPU {cpu}% · "));
    format!("{partial}{shared}{cpu}Memory {memory}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_load_of_an_agent_is_told_with_its_flags() {
        let told = |cpu_percent, memory_bytes, partial, shared| {
            load_text(&Usage {
                process: ProcessUsage {
                    cpu_percent,
                    memory_bytes,
                    partial,
                },
                shared,
            })
        };
        assert_eq!(
            told(Some(42), 64 << 20, false, false),
            "CPU 42% · Memory 64.0 MB"
        );
        assert_eq!(
            told(None, 0, true, true),
            "Partial · Shared · Memory unavailable"
        );
        assert_eq!(
            told(Some(12), 3 << 29, false, false),
            "CPU 12% · Memory 1.5 GB"
        );
    }
}
