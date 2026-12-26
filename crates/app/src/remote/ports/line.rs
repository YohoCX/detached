//! One port as a machine and its forwards know it, in words.

use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;

use kernel::ports::{Owner, Port};
use kernel::proc::State;
use kit::Tone;

use super::page::Act;
use super::{ForwardState, ForwardView};
use crate::processes::stands;

#[derive(Clone, Default)]
pub(super) struct Line {
    pub port: u16,
    /// It is on another machine, so it opens here only when forwarded.
    pub far: bool,
    pub info: Option<Port>,
    /// The name of the repository whose process listens.
    pub repo: String,
    pub forward: Option<ForwardView>,
}

/// The ports of a machine; `forwards` are none on this one, where nothing needs them. The forwarded
/// come first, then those of processes, of terminals and the rest. `names` are of repositories, by
/// their paths.
pub(super) fn combined(
    ports: Vec<Port>,
    forwards: Option<Vec<ForwardView>>,
    names: &HashMap<String, String>,
) -> Vec<Line> {
    let mut lines: BTreeMap<u16, Line> = BTreeMap::new();
    let far = forwards.is_some();
    for info in ports {
        let line = lines.entry(info.port).or_default();
        if let Owner::Process { repo, .. } = &info.owner {
            line.repo = names.get(repo).unwrap_or(repo).clone();
        }
        line.info = Some(info);
    }
    for forward in forwards.into_iter().flatten() {
        let line = lines.entry(forward.remote).or_default();
        line.forward = Some(forward);
    }
    let lines = lines
        .into_iter()
        .map(|(port, line)| Line { port, far, ..line });
    let mut lines: Vec<_> = lines.collect();
    lines.sort_by_key(|line| match &line.info {
        _ if line.forward.is_some() => 0,
        Some(p) if !p.forwardable => 4,
        Some(p) => match p.owner {
            Owner::Process { .. } => 1,
            Owner::Terminal { .. } => 2,
            Owner::Other => 3,
        },
        None => 4,
    });
    lines
}

impl Line {
    /// It listens where a forward cannot reach it.
    pub fn shut(&self) -> bool {
        self.far && self.forward.is_none() && self.info.as_ref().is_some_and(|p| !p.forwardable)
    }

    /// Forwarded, or of a process or a terminal of the app.
    pub fn own(&self) -> bool {
        let other = |p: &Port| p.owner == Owner::Other;
        self.forward.is_some() || !self.info.as_ref().is_some_and(other)
    }

    /// Where it listens, and the number of its program.
    pub fn cells(&self) -> [String; 2] {
        let info = self.info.as_ref();
        let pid = info.and_then(|p| p.pid).map(|pid| format!("pid {pid}"));
        [
            info.map(|p| p.addr.to_string()).unwrap_or_default(),
            pid.unwrap_or_default(),
        ]
    }

    pub fn local(&self) -> u16 {
        self.forward.as_ref().map_or(self.port, |f| f.local)
    }

    pub fn title(&self) -> String {
        match &self.forward {
            Some(f) => format!("localhost:{} → :{}", f.local, self.port),
            None => format!(":{}", self.port),
        }
    }

    pub fn owner(&self) -> String {
        let Some(info) = &self.info else {
            return "Nothing listens there now".into();
        };
        match &info.owner {
            Owner::Process {
                workspace, name, ..
            } => {
                let place = [&self.repo, workspace].map(String::as_str);
                let place = place.into_iter().filter(|p| !p.is_empty());
                let words: Vec<_> = std::iter::once(name.as_str()).chain(place).collect();
                words.join(" · ")
            }
            Owner::Terminal { title } => format!("Terminal · {title}"),
            Owner::Other => info
                .command
                .clone()
                .unwrap_or_else(|| "Another program".into()),
        }
    }

    /// Where it opens on this computer.
    pub fn url(&self) -> Option<String> {
        if self.far {
            let forward = self.forward.as_ref()?;
            let bound = matches!(
                forward.state,
                ForwardState::Listening | ForwardState::Offline
            );
            return bound.then(|| format!("http://localhost:{}", forward.local));
        }
        let own = self.info.as_ref().filter(|p| !p.forwardable);
        let host = match own.map(|p| p.addr) {
            Some(IpAddr::V4(ip)) => ip.to_string(),
            Some(IpAddr::V6(ip)) => format!("[{ip}]"),
            None => "localhost".into(),
        };
        Some(format!("http://{host}:{}", self.port))
    }

    /// What Enter does.
    pub fn main(&self) -> Option<(Act, &'static str)> {
        match self.forward.as_ref().map(|f| &f.state) {
            Some(ForwardState::Listening) => Some((Act::Open, "Open")),
            Some(ForwardState::Failed(_)) => Some((Act::Retry, "Try again")),
            Some(ForwardState::Starting | ForwardState::Offline) => None,
            None if self.shut() => None,
            None if self.far => Some((Act::Forward, "Forward")),
            None => Some((Act::Open, "Open")),
        }
    }

    pub fn state(&self) -> (Tone, String) {
        if let Some(forward) = &self.forward {
            return match &forward.state {
                ForwardState::Listening => (
                    Tone::Good,
                    match forward.active {
                        0 => "Forwarded".into(),
                        n => format!("Forwarded · {n} active"),
                    },
                ),
                ForwardState::Starting => (Tone::Runs, "Starting…".into()),
                ForwardState::Offline => (Tone::Waits, "Offline".into()),
                ForwardState::Failed(_) => (Tone::Bad, "Failed".into()),
            };
        }
        let Some(info) = &self.info else {
            return (Tone::Dim, String::new());
        };
        match &info.owner {
            _ if self.shut() => (Tone::Dim, "Cannot be forwarded".into()),
            Owner::Process { ready, .. } => stands(&State::Running, *ready),
            _ => (Tone::Dim, String::new()),
        }
    }

    /// What the row has no room for.
    pub fn facts(&self) -> Vec<(String, Tone)> {
        let mut facts = vec![];
        if let Some(info) = &self.info {
            if self.shut() {
                let why = format!("Listens on {} only, so it cannot be forwarded", info.addr);
                facts.push((why, Tone::Dim));
            }
            let command = info.command.clone();
            let command = command.filter(|_| info.owner != Owner::Other);
            facts.extend(command.map(|command| (command, Tone::Dim)));
        }
        let Some(forward) = &self.forward else {
            return facts;
        };
        match &forward.state {
            ForwardState::Failed(why) => facts.push((why.clone(), Tone::Bad)),
            ForwardState::Offline => facts.push((
                "The machine does not answer; the port works again when it does".into(),
                Tone::Waits,
            )),
            _ => {}
        }
        if !matches!(forward.state, ForwardState::Failed(_)) {
            facts.extend(forward.last_error.clone().map(|e| (e, Tone::Bad)));
        }
        facts
    }

    /// What the filter looks in, in small letters.
    pub fn words(&self) -> [String; 4] {
        let command = self.info.as_ref().and_then(|p| p.command.clone());
        [
            self.title(),
            self.owner(),
            self.state().1,
            command.unwrap_or_default(),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn port(port: u16, addr: &str, owner: Owner) -> Port {
        let addr: IpAddr = addr.parse().unwrap();
        Port {
            port,
            addr,
            pid: None,
            command: None,
            forwardable: addr.is_loopback() || addr.is_unspecified(),
            owner,
        }
    }

    #[test]
    fn a_far_port_opens_once_forwarded_and_one_out_of_reach_never() {
        let terminal = Owner::Terminal {
            title: "zsh".into(),
        };
        let ports = vec![
            port(5432, "192.168.1.5", Owner::Other),
            port(3000, "127.0.0.1", terminal),
            port(8080, "0.0.0.0", Owner::Other),
        ];
        let forward = ForwardView {
            host_id: "home".into(),
            remote: 8080,
            local: 8081,
            state: ForwardState::Listening,
            active: 0,
            last_error: None,
        };
        let lines = combined(ports.clone(), Some(vec![forward]), &HashMap::new());
        let shown: Vec<_> = lines
            .iter()
            .map(|l| (l.port, l.url(), l.main().map(|(_, words)| words)))
            .collect();
        assert_eq!(
            shown,
            [
                (8080, Some("http://localhost:8081".into()), Some("Open")),
                (3000, None, Some("Forward")),
                (5432, None, None),
            ]
        );
        let own: Vec<_> = lines.iter().filter(|l| l.own()).map(|l| l.port).collect();
        assert_eq!(
            own,
            [8080, 3000],
            "another program's port once it is forwarded"
        );
        let here = combined(ports, None, &HashMap::new());
        let shut = here.iter().find(|l| l.port == 5432).unwrap();
        assert_eq!(shut.url().unwrap(), "http://192.168.1.5:5432");
    }
}
