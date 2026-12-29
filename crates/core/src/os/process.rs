use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ProcessTree {
    pub(crate) pid: u32,
    pub(crate) started: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProcessUsage {
    pub cpu_percent: Option<u32>,
    pub memory_bytes: u64,
    #[serde(default)]
    pub partial: bool,
}

impl ProcessTree {
    pub(crate) fn new(pid: u32) -> Option<Self> {
        #[cfg(target_os = "linux")]
        return linux::read(pid, 0).and_then(|(_, p)| p.map(|p| p.id));
        #[cfg(target_os = "macos")]
        return mac::read(pid).map(|p| p.id);
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let _ = pid;
            None
        }
    }

    pub(crate) fn alive(self) -> bool {
        Self::new(self.pid) == Some(self)
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn descendants(self) -> impl Iterator<Item = Self> {
        #[cfg(target_os = "linux")]
        let tree = linux::Snapshot::read().tree(self);
        #[cfg(target_os = "macos")]
        let tree = mac::tree(self);
        tree.into_iter().skip(1).map(|p| p.id)
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn signal(self, signal: libc::c_int) {
        signal_verified(self.pid as libc::pid_t, signal, || self.alive());
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn signal_verified(
    pid: libc::pid_t,
    signal: libc::c_int,
    matches: impl FnOnce() -> bool,
) {
    #[cfg(target_os = "linux")]
    let fd = {
        use std::os::fd::FromRawFd as _;
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        (fd >= 0).then(|| unsafe { std::os::fd::OwnedFd::from_raw_fd(fd as i32) })
    };
    if !matches() {
        return;
    }
    #[cfg(target_os = "linux")]
    if let Some(fd) = fd {
        use std::os::fd::AsRawFd as _;
        unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                fd.as_raw_fd(),
                signal,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        };
        return;
    }
    unsafe { libc::kill(pid, signal) };
}

#[cfg(target_os = "macos")]
pub(crate) fn child_pids(pid: u32) -> Vec<u32> {
    mac::children(pid)
}

/// Process-table snapshot for resolving multiple root trees in one scan.
pub struct ProcessSnapshot {
    #[cfg(target_os = "linux")]
    linux: linux::Snapshot,
    #[cfg(windows)]
    windows: windows::Snapshot,
}

impl ProcessSnapshot {
    pub fn read() -> Self {
        Self {
            #[cfg(target_os = "linux")]
            linux: linux::Snapshot::read(),
            #[cfg(windows)]
            windows: windows::Snapshot::read(),
        }
    }

    /// `pid` and all of its live descendants in this snapshot.
    pub fn tree(&self, pid: u32) -> Vec<u32> {
        #[cfg(target_os = "linux")]
        return self.linux.tree_pids(pid);
        #[cfg(target_os = "macos")]
        return mac::read(pid)
            .map(|p| mac::tree(p.id).into_iter().map(|p| p.id.pid).collect())
            .unwrap_or_default();
        #[cfg(windows)]
        return self.windows.tree(pid);
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        {
            let _ = pid;
            Vec::new()
        }
    }
}

/// A sample older than this says nothing about now.
const STALE: Duration = Duration::from_secs(30);

#[derive(Default)]
pub struct ProcessSampler {
    previous: HashMap<ProcessTree, Sample>,
    all: Option<Sample>,
}

struct Sample {
    at: Instant,
    cpu: HashMap<ProcessTree, u64>,
}

#[derive(Clone, Copy)]
struct Process {
    id: ProcessTree,
    cpu: u64,
    memory: u64,
}

impl ProcessSampler {
    /// What each of `roots` uses, and all of them together with each process counted once.
    pub fn sample(
        &mut self,
        roots: HashSet<ProcessTree>,
    ) -> (HashMap<ProcessTree, ProcessUsage>, Option<ProcessUsage>) {
        let (mut previous, previous_all) = (std::mem::take(&mut self.previous), self.all.take());
        if roots.is_empty() {
            return Default::default();
        }
        let at = Instant::now();
        #[cfg(target_os = "linux")]
        let (tree, cpu_units) = {
            let system = linux::Snapshot::read();
            (move |root| system.accounting(root), linux::cpu_units())
        };
        #[cfg(target_os = "macos")]
        let (tree, cpu_units) = {
            let pids = mac::pids();
            (move |root| mac::accounting(root, &pids), mac::cpu_units())
        };
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let (tree, cpu_units) = (|_: ProcessTree| (Vec::<Process>::new(), false), 1.0);

        let mut each = HashMap::new();
        let (mut all, mut all_partial) = (HashMap::new(), false);
        for root in roots {
            let (processes, partial) = tree(root);
            if processes.is_empty() && !partial {
                continue;
            }
            all.extend(processes.iter().map(|p| (p.id, *p)));
            all_partial |= partial;
            let (usage, sample) =
                measure(at, (processes, partial), previous.remove(&root), cpu_units);
            self.previous.insert(root, sample);
            each.insert(root, usage);
        }
        if each.is_empty() {
            return Default::default();
        }
        let all = (all.into_values().collect(), all_partial);
        let (usage, sample) = measure(at, all, previous_all, cpu_units);
        self.all = Some(sample);
        (each, Some(usage))
    }
}

fn measure(
    at: Instant,
    (processes, unavailable): (Vec<Process>, bool),
    previous: Option<Sample>,
    cpu_units: f64,
) -> (ProcessUsage, Sample) {
    let memory_bytes = processes.iter().map(|p| p.memory).sum();
    let cpu = processes.into_iter().map(|p| (p.id, p.cpu)).collect();
    let sample = Sample { at, cpu };
    let previous = previous.filter(|prev| at.duration_since(prev.at) < STALE);
    let (cpu_percent, incomplete_cpu) =
        previous.map_or((None, false), |prev| sample.cpu_since(&prev, cpu_units));
    let usage = ProcessUsage {
        cpu_percent,
        memory_bytes,
        partial: unavailable || incomplete_cpu,
    };
    (usage, sample)
}

impl Sample {
    fn cpu_since(&self, previous: &Self, units: f64) -> (Option<u32>, bool) {
        let elapsed = self.at.duration_since(previous.at).as_secs_f64();
        if elapsed == 0.0 || units <= 0.0 {
            return (None, true);
        }
        let mut partial = previous.cpu.keys().any(|id| !self.cpu.contains_key(id));
        let mut cpu = 0;
        let mut measured = false;
        for (id, &now) in &self.cpu {
            if let Some(delta) = previous.cpu.get(id).and_then(|then| now.checked_sub(*then)) {
                cpu += delta;
                measured = true;
            } else {
                partial = true;
            }
        }
        (
            measured.then(|| (100.0 * cpu as f64 / (elapsed * units)).round() as u32),
            partial,
        )
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn tree<I: IntoIterator<Item = u32>>(
    root: ProcessTree,
    read: impl Fn(u32) -> Option<Process>,
    children: impl Fn(u32) -> I,
) -> Vec<Process> {
    let Some(head) = read(root.pid).filter(|p| p.id == root) else {
        return vec![];
    };
    let mut processes = vec![head];
    let mut seen = HashSet::from([root.pid]);
    let mut i = 0;
    while let Some(parent) = processes.get(i).copied() {
        processes.extend(
            children(parent.id.pid)
                .into_iter()
                .filter(|pid| seen.insert(*pid))
                .filter_map(&read)
                .filter(|p| p.id.started >= parent.id.started),
        );
        i += 1;
    }
    processes
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn accounting_tree<I: IntoIterator<Item = u32>>(
    root: ProcessTree,
    members: impl IntoIterator<Item = u32>,
    read: impl Fn(u32) -> Option<Process>,
    unavailable: impl Fn(u32) -> bool,
    children: impl Fn(u32) -> I,
) -> (Vec<Process>, bool) {
    let head = read(root.pid);
    if head.is_some_and(|p| p.id != root) || head.is_none() && !unavailable(root.pid) {
        return (vec![], false);
    }
    let mut pending = vec![(root.pid, root.started)];
    if head.is_some() {
        pending.extend(members.into_iter().map(|pid| (pid, root.started)));
    }
    let mut seen = HashSet::new();
    let mut found = vec![];
    let mut partial = false;
    while let Some((pid, earliest)) = pending.pop() {
        if !seen.insert(pid) {
            continue;
        }
        let process = if pid == root.pid { head } else { read(pid) };
        let earliest = match process {
            Some(process) if process.id.started >= earliest => {
                found.push(process);
                process.id.started
            }
            Some(_) => continue,
            None => {
                partial |= unavailable(pid);
                earliest
            }
        };
        pending.extend(children(pid).into_iter().map(|child| (child, earliest)));
    }
    (found, partial)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn owns_peer(pid: u32, session: Option<i32>, group: Option<i32>) -> bool {
    session.is_some_and(|sid| unsafe { libc::getsid(pid as i32) } == sid)
        || group.is_some_and(|pgid| unsafe { libc::getpgid(pid as i32) } == pgid)
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::environment;

#[cfg(target_os = "linux")]
mod linux {
    use super::*;

    pub(super) fn cpu_units() -> f64 {
        unsafe { libc::sysconf(libc::_SC_CLK_TCK) as f64 }
    }

    pub(super) struct Membership {
        parent: u32,
        group: u32,
        session: u32,
        zombie: bool,
    }

    pub(super) fn read(pid: u32, page_size: u64) -> Option<(Membership, Option<Process>)> {
        parse(
            pid,
            &std::fs::read(format!("/proc/{pid}/stat")).ok()?,
            page_size,
        )
    }

    fn parse(pid: u32, stat: &[u8], page_size: u64) -> Option<(Membership, Option<Process>)> {
        // The process name can contain spaces, closing parentheses and non-UTF-8 bytes.
        let fields = stat.rsplit(|&b| b == b')').next()?;
        let mut fields = std::str::from_utf8(fields).ok()?.split_ascii_whitespace();
        let zombie = matches!(fields.next()?, "Z" | "X");
        let parent = fields.next()?.parse().ok()?;
        let group = fields.next()?.parse().ok()?;
        let session = fields.next()?.parse().ok()?;
        let membership = Membership {
            parent,
            group,
            session,
            zombie,
        };
        let mut usage = || {
            if zombie {
                return None;
            }
            let user: u64 = fields.nth(7)?.parse().ok()?;
            let system: u64 = fields.next()?.parse().ok()?;
            let started = fields.nth(6)?.parse().ok()?;
            let pages: i64 = fields.nth(1)?.parse().ok()?;
            Some(Process {
                id: ProcessTree { pid, started },
                cpu: user + system,
                memory: pages.max(0) as u64 * page_size,
            })
        };
        Some((membership, usage()))
    }

    #[derive(Default)]
    pub(super) struct Snapshot {
        processes: HashMap<u32, Process>,
        children: HashMap<u32, Vec<u32>>,
        owners: HashMap<u32, Membership>,
        unread: HashSet<u32>,
        complete: bool,
    }

    impl Snapshot {
        pub(super) fn read() -> Self {
            let mut snapshot = Self::default();
            let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
            if page_size <= 0 {
                return snapshot;
            }
            let Ok(pids) = std::fs::read_dir("/proc") else {
                return snapshot;
            };
            snapshot.complete = true;
            let pids = pids
                .flatten()
                .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok());
            for pid in pids {
                if let Some((membership, process)) = read(pid, page_size as u64) {
                    if let Some(process) = process {
                        snapshot.processes.insert(pid, process);
                    } else if !membership.zombie {
                        snapshot.unread.insert(pid);
                    }
                    snapshot
                        .children
                        .entry(membership.parent)
                        .or_default()
                        .push(pid);
                    snapshot.owners.insert(pid, membership);
                } else {
                    snapshot.unread.insert(pid);
                }
            }
            snapshot
        }

        pub(super) fn tree(&self, root: ProcessTree) -> Vec<Process> {
            tree(
                root,
                |pid| self.processes.get(&pid).copied(),
                |pid| self.children.get(&pid).into_iter().flatten().copied(),
            )
        }

        pub(super) fn tree_pids(&self, pid: u32) -> Vec<u32> {
            self.processes
                .get(&pid)
                .map(|p| self.tree(p.id).into_iter().map(|p| p.id.pid).collect())
                .unwrap_or_default()
        }
    }

    impl Snapshot {
        pub(super) fn accounting(&self, root: ProcessTree) -> (Vec<Process>, bool) {
            if !self.complete {
                return (vec![], true);
            }
            let owner = self.owners.get(&root.pid);
            let session = owner.is_some_and(|entry| entry.session == root.pid);
            let group = owner.is_some_and(|entry| entry.group == root.pid);
            let members = self
                .owners
                .iter()
                .filter_map(|(&pid, owner)| {
                    (session && owner.session == root.pid || group && owner.group == root.pid)
                        .then_some(pid)
                })
                .chain(
                    self.unread
                        .iter()
                        .filter(|pid| !self.owners.contains_key(pid))
                        .filter(|&&pid| {
                            owns_peer(
                                pid,
                                session.then_some(root.pid as i32),
                                group.then_some(root.pid as i32),
                            )
                        })
                        .copied(),
                );
            accounting_tree(
                root,
                members,
                |pid| self.processes.get(&pid).copied(),
                |pid| self.unread.contains(&pid),
                |pid| self.children.get(&pid).into_iter().flatten().copied(),
            )
        }
    }

    #[test]
    #[cfg(test)]
    fn accounting_claims_an_owned_session_but_never_the_hosts_session() {
        let mut system = Snapshot {
            complete: true,
            ..Snapshot::default()
        };
        for (pid, parent, group, session) in [
            (1, 0, 1, 1),
            (2, 1, 2, 2),
            (3, 2, 2, 2),
            (4, 1, 4, 2),
            (5, 1, 1, 1),
            (6, 1, 1, 1),
        ] {
            system.owners.insert(
                pid,
                Membership {
                    parent,
                    group,
                    session,
                    zombie: false,
                },
            );
            system.children.entry(parent).or_default().push(pid);
            system.processes.insert(
                pid,
                Process {
                    id: ProcessTree {
                        pid,
                        started: u64::from(pid),
                    },
                    cpu: 0,
                    memory: 1,
                },
            );
        }
        let pids = |root| {
            system
                .accounting(system.processes[&root].id)
                .0
                .into_iter()
                .map(|p| p.id.pid)
                .collect::<HashSet<_>>()
        };
        assert_eq!(pids(2), HashSet::from([2, 3, 4]));
        assert_eq!(pids(5), HashSet::from([5]));
        assert!(
            !system
                .tree(system.processes[&2].id)
                .iter()
                .any(|p| p.id.pid == 4)
        );
    }

    #[cfg(test)]
    #[test]
    fn stat_parses_names_and_reads_only_the_process_counters() {
        let stat = b"8 (tool ) \xff) S 4 1 2 0 -1 0 40 200 0 0 21 5 11 12 0 0 1 0 678 1048576 23 0";
        let (owner, p) = parse(8, stat, 4096).unwrap();
        let p = p.unwrap();
        assert_eq!((owner.parent, owner.group, owner.session), (4, 1, 2));
        assert_eq!((p.id.started, p.cpu, p.memory), (678, 26, 23 * 4096));
        assert!(parse(8, b"8 (gone) S 4", 4096).is_none());
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;

    #[repr(C)]
    #[derive(Default)]
    struct MachTimebaseInfo {
        numer: u32,
        denom: u32,
    }

    unsafe extern "C" {
        fn mach_timebase_info(info: *mut MachTimebaseInfo) -> i32;
    }

    pub(super) fn cpu_units() -> f64 {
        let mut timebase = MachTimebaseInfo::default();
        // The CPU counters are in Mach ticks, with a different scale on Apple Silicon.
        if unsafe { mach_timebase_info(&mut timebase) } != 0 || timebase.numer == 0 {
            return 0.0;
        }
        1e9 * f64::from(timebase.denom) / f64::from(timebase.numer)
    }

    #[cfg(test)]
    #[test]
    fn cpu_units_is_positive() {
        assert!(cpu_units() > 0.0);
    }

    pub(super) fn read(pid: u32) -> Option<Process> {
        let mut info: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
        let status = unsafe {
            libc::proc_pid_rusage(pid as i32, libc::RUSAGE_INFO_V2, (&raw mut info).cast())
        };
        (status == 0 && info.ri_proc_exit_abstime == 0).then_some(Process {
            id: ProcessTree {
                pid,
                started: info.ri_proc_start_abstime,
            },
            cpu: info.ri_user_time + info.ri_system_time,
            memory: info.ri_phys_footprint,
        })
    }

    pub(super) fn pids() -> HashSet<u32> {
        list(|buffer, bytes| unsafe { libc::proc_listallpids(buffer, bytes) })
            .into_iter()
            .collect()
    }

    fn list(read: impl Fn(*mut libc::c_void, i32) -> i32) -> Vec<u32> {
        let mut pids = vec![0_i32; 32];
        loop {
            let bytes = size_of_val(pids.as_slice()) as i32;
            let count = read(pids.as_mut_ptr().cast(), bytes).max(0) as usize;
            if count < pids.len() {
                pids.truncate(count);
                return pids
                    .into_iter()
                    .filter(|pid| *pid > 0)
                    .map(|pid| pid as u32)
                    .collect();
            }
            pids.resize(pids.len() * 2, 0);
        }
    }

    pub(super) fn children(pid: u32) -> Vec<u32> {
        list(|buffer, bytes| unsafe { libc::proc_listchildpids(pid as i32, buffer, bytes) })
    }

    pub(super) fn tree(root: ProcessTree) -> Vec<Process> {
        super::tree(root, read, children)
    }

    pub(super) fn accounting(root: ProcessTree, pids: &HashSet<u32>) -> (Vec<Process>, bool) {
        let pid = root.pid as i32;
        let session = (unsafe { libc::getsid(pid) } == pid).then_some(pid);
        let group = (unsafe { libc::getpgid(pid) } == pid).then_some(pid);
        let members: HashMap<_, _> = pids
            .iter()
            .copied()
            .filter_map(|pid| {
                if pid == root.pid || !owns_peer(pid, session, group) {
                    return None;
                }
                let reading = read(pid);
                owns_peer(pid, session, group).then_some((pid, reading))
            })
            .collect();
        let (processes, partial) = accounting_tree(
            root,
            members.keys().copied(),
            |pid| members.get(&pid).copied().unwrap_or_else(|| read(pid)),
            |pid| pids.contains(&pid),
            children,
        );
        (processes, partial || pids.is_empty())
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;

    use super::*;

    fn id(pid: u32, started: u64) -> ProcessTree {
        ProcessTree { pid, started }
    }

    #[test]
    fn walks_descendants_and_refuses_a_reused_root() {
        let roots = [id(1, 1), id(2, 2), id(3, 3), id(4, 4)];
        let read = |pid: u32| {
            roots.get(pid.checked_sub(1)? as usize).map(|&id| Process {
                id,
                cpu: 0,
                memory: 1024,
            })
        };
        let children = |pid| match pid {
            1 => vec![2],
            2 => vec![3],
            _ => vec![],
        };
        let found = tree(roots[0], read, children);
        assert_eq!(found.iter().map(|p| p.id).collect::<Vec<_>>(), roots[..3]);
        assert!(tree(id(1, 0), read, children).is_empty());
    }

    #[test]
    fn accounting_includes_owned_members_and_walks_through_unavailable_parents() {
        let root = id(10, 100);
        let processes = [root, id(12, 121), id(13, 122), id(14, 123)];
        let read = |pid| {
            processes.iter().find(|p| p.pid == pid).map(|&id| Process {
                id,
                cpu: 0,
                memory: 1,
            })
        };
        let children = |pid| match pid {
            10 => vec![11, 12],
            11 => vec![13],
            _ => vec![],
        };
        let (found, partial) = accounting_tree(root, [12, 14, 14], read, |pid| pid == 11, children);
        assert!(partial);
        assert_eq!(found.len(), 4);
        assert_eq!(
            found.iter().map(|p| p.id).collect::<HashSet<_>>(),
            HashSet::from(processes)
        );
        assert!(
            accounting_tree(id(10, 99), [12, 14], read, |_| false, children)
                .0
                .is_empty()
        );
    }

    #[test]
    fn measurement_wire_defaults_to_complete_for_old_readers_and_writers() {
        let usage: ProcessUsage = serde_json::from_value(serde_json::json!({
            "cpu_percent": null, "memory_bytes": 4,
        }))
        .unwrap();
        assert_eq!(usage.cpu_percent, None);
        assert!(!usage.partial);
        #[derive(serde::Deserialize)]
        struct OldUsage {
            memory_bytes: u64,
        }
        let old: OldUsage = serde_json::from_value(serde_json::to_value(usage).unwrap()).unwrap();
        assert_eq!(old.memory_bytes, 4);
    }

    #[test]
    fn cpu_uses_matching_processes_and_can_exceed_one_core() {
        let root = id(1, 1);
        let at = Instant::now();
        let previous = Sample {
            at,
            cpu: HashMap::from([(root, 100), (id(2, 2), 30), (id(3, 3), 20)]),
        };
        let processes = [(root, 200), (id(2, 2), 80), (id(3, 4), 20)]
            .map(|(id, cpu)| Process {
                id,
                cpu,
                memory: 50,
            })
            .to_vec();
        let after = |secs, previous| {
            let at = at + Duration::from_secs(secs);
            measure(at, (processes.clone(), false), Some(previous), 100.0)
        };
        let (usage, sample) = after(1, previous);
        assert_eq!(usage.cpu_percent, Some(150));
        assert_eq!(usage.memory_bytes, 150);
        assert!(usage.partial);
        assert_eq!(after(3600, sample).0.cpu_percent, None);
    }

    #[test]
    fn accounts_for_a_reparented_process_in_the_roots_group() {
        let mut command = crate::os::shell("(sleep 30 & echo $!); echo ready; read -r line; :");
        let mut child = crate::os::group(&mut command)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let root = ProcessTree::new(child.id()).unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
        let pid = output.next().unwrap().unwrap().parse().unwrap();
        assert_eq!(output.next().unwrap().unwrap(), "ready");
        let orphan = ProcessTree::new(pid).unwrap();
        let was_descendant = root.descendants().any(|p| p == orphan);
        let mut sampler = ProcessSampler::default();
        let (usage, _) = sampler.sample(HashSet::from([root]));
        orphan.signal(libc::SIGTERM);
        drop(child.stdin.take());
        child.wait().unwrap();

        assert!(!was_descendant);
        assert!(sampler.previous[&root].cpu.contains_key(&orphan));
        assert!(usage[&root].memory_bytes > 0);
        assert_eq!(usage[&root].cpu_percent, None);
    }

    #[test]
    fn samples_a_live_root_and_its_child() {
        let mut child = crate::os::shell("sh -c 'echo $$; read -r line'; :")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let root = ProcessTree::new(child.id()).unwrap();
        let mut line = String::new();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        output.read_line(&mut line).unwrap();
        let descendant = ProcessTree::new(line.trim().parse().unwrap()).unwrap();
        let snap = ProcessSnapshot::read();
        let pids = snap.tree(root.pid);
        assert!(pids.contains(&root.pid));
        assert!(pids.contains(&descendant.pid));
        let mut sampler = ProcessSampler::default();
        let (usage, all) = sampler.sample(HashSet::from([root, descendant]));
        drop(child.stdin.take());
        child.wait().unwrap();
        assert_ne!(root, descendant);
        assert!(sampler.previous[&root].cpu.contains_key(&descendant));
        assert!(usage[&root].memory_bytes > 0);
        assert_eq!(usage[&root].cpu_percent, None);
        // The child is in both trees and counts once in the sum.
        let twice = usage[&root].memory_bytes + usage[&descendant].memory_bytes;
        assert!(all.unwrap().memory_bytes < twice);
        assert!(sampler.sample(HashSet::from([root])).0.is_empty());
    }
}
