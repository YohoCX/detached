use std::collections::{HashMap, HashSet};
use std::time::Instant;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ProcessTree {
    pub(crate) pid: u32,
    started: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProcessUsage {
    pub cpu_percent: Option<u32>,
    pub memory_bytes: u64,
}

impl ProcessTree {
    pub(crate) fn new(pid: u32) -> Option<Self> {
        #[cfg(target_os = "linux")]
        return linux::read(pid, 0).map(|(_, p)| p.id);
        #[cfg(target_os = "macos")]
        return mac::read(pid).map(|p| p.id);
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let _ = pid;
            None
        }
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
        if Self::new(self.pid) == Some(self) {
            unsafe { libc::kill(self.pid as i32, signal) };
        }
    }
}

#[derive(Default)]
pub struct ProcessSampler {
    previous: HashMap<ProcessTree, Sample>,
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
    pub fn sample(&mut self, roots: HashSet<ProcessTree>) -> HashMap<ProcessTree, ProcessUsage> {
        if roots.is_empty() {
            self.previous.clear();
            return HashMap::new();
        }
        let at = Instant::now();
        #[cfg(target_os = "linux")]
        let (tree, cpu_units) = {
            let system = linux::Snapshot::read();
            (move |root| system.tree(root), linux::cpu_units())
        };
        #[cfg(target_os = "macos")]
        let (tree, cpu_units) = (mac::tree, mac::cpu_units());
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let (tree, cpu_units) = (|_| Vec::new(), 1.0);

        let mut previous = std::mem::take(&mut self.previous);
        roots
            .into_iter()
            .filter_map(|root| {
                let processes = tree(root);
                if processes.is_empty() {
                    return None;
                }
                let usage = self.record(root, at, processes, previous.remove(&root), cpu_units);
                Some((root, usage))
            })
            .collect()
    }

    fn record(
        &mut self,
        root: ProcessTree,
        at: Instant,
        processes: Vec<Process>,
        previous: Option<Sample>,
        cpu_units: f64,
    ) -> ProcessUsage {
        let memory_bytes = processes.iter().map(|p| p.memory).sum();
        let cpu = processes.into_iter().map(|p| (p.id, p.cpu)).collect();
        let sample = Sample { at, cpu };
        let cpu_percent = previous.and_then(|prev| sample.cpu_since(&prev, cpu_units));
        self.previous.insert(root, sample);
        ProcessUsage {
            cpu_percent,
            memory_bytes,
        }
    }
}

impl Sample {
    fn cpu_since(&self, previous: &Self, units: f64) -> Option<u32> {
        let elapsed = self.at.duration_since(previous.at).as_secs_f64();
        if elapsed == 0.0 || units <= 0.0 {
            return None;
        }
        let cpu: u64 = self
            .cpu
            .iter()
            .filter_map(|(id, &now)| Some(now.saturating_sub(*previous.cpu.get(id)?)))
            .sum();
        Some((100.0 * cpu as f64 / (elapsed * units)).round() as u32)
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

#[cfg(target_os = "linux")]
mod linux {
    use super::*;

    pub(super) fn cpu_units() -> f64 {
        unsafe { libc::sysconf(libc::_SC_CLK_TCK) as f64 }
    }

    pub(super) fn read(pid: u32, page_size: u64) -> Option<(u32, Process)> {
        parse(
            pid,
            &std::fs::read(format!("/proc/{pid}/stat")).ok()?,
            page_size,
        )
    }

    fn parse(pid: u32, stat: &[u8], page_size: u64) -> Option<(u32, Process)> {
        // The process name can contain spaces, closing parentheses and non-UTF-8 bytes.
        let fields = stat.rsplit(|&b| b == b')').next()?;
        let mut fields = std::str::from_utf8(fields).ok()?.split_ascii_whitespace();
        if matches!(fields.next()?, "Z" | "X") {
            return None;
        }
        let parent = fields.next()?.parse().ok()?;
        let user: u64 = fields.nth(9)?.parse().ok()?;
        let system: u64 = fields.next()?.parse().ok()?;
        let started = fields.nth(6)?.parse().ok()?;
        let pages: i64 = fields.nth(1)?.parse().ok()?;
        Some((
            parent,
            Process {
                id: ProcessTree { pid, started },
                cpu: user + system,
                memory: pages.max(0) as u64 * page_size,
            },
        ))
    }

    #[derive(Default)]
    pub(super) struct Snapshot {
        processes: HashMap<u32, Process>,
        children: HashMap<u32, Vec<u32>>,
    }

    impl Snapshot {
        pub(super) fn read() -> Self {
            let mut snapshot = Self::default();
            let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
            if page_size <= 0 {
                return snapshot;
            }
            let pids = std::fs::read_dir("/proc")
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok());
            for pid in pids {
                if let Some((parent, process)) = read(pid, page_size as u64) {
                    snapshot.processes.insert(pid, process);
                    snapshot.children.entry(parent).or_default().push(pid);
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
    }

    #[cfg(test)]
    #[test]
    fn stat_parses_names_and_reads_only_the_process_counters() {
        let stat = b"8 (tool ) \xff) S 4 1 2 0 -1 0 40 200 0 0 21 5 11 12 0 0 1 0 678 1048576 23 0";
        let (parent, p) = parse(8, stat, 4096).unwrap();
        assert_eq!(
            (parent, p.id.started, p.cpu, p.memory),
            (4, 678, 26, 23 * 4096)
        );
        assert!(parse(8, b"8 (gone) S 4", 4096).is_none());
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use mach2::mach_time::{mach_timebase_info, mach_timebase_info_data_t};

    use super::*;

    pub(super) fn cpu_units() -> f64 {
        let mut timebase = mach_timebase_info_data_t::default();
        // The CPU counters are in Mach ticks, with a different scale on Apple Silicon.
        if unsafe { mach_timebase_info(&mut timebase) } != 0 || timebase.numer == 0 {
            return 0.0;
        }
        1e9 * f64::from(timebase.denom) / f64::from(timebase.numer)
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

    pub(super) fn tree(root: ProcessTree) -> Vec<Process> {
        super::tree(root, read, |pid| -> Vec<u32> {
            let mut pids = vec![0_i32; 16];
            loop {
                let bytes = size_of_val(pids.as_slice()) as i32;
                let count = unsafe {
                    libc::proc_listchildpids(pid as i32, pids.as_mut_ptr().cast(), bytes)
                }
                .max(0) as usize;
                if count < pids.len() {
                    pids.truncate(count);
                    return pids
                        .into_iter()
                        .filter(|&pid| pid > 0)
                        .map(|pid| pid as u32)
                        .collect();
                }
                pids.resize(pids.len() * 2, 0);
            }
        })
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    use std::time::Duration;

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
        let mut sampler = ProcessSampler::default();
        let usage = sampler.record(
            root,
            at + Duration::from_secs(1),
            processes,
            Some(previous),
            100.0,
        );
        assert_eq!(usage.cpu_percent, Some(150));
        assert_eq!(usage.memory_bytes, 150);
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
        let mut sampler = ProcessSampler::default();
        let usage = sampler.sample(HashSet::from([root]));
        drop(child.stdin.take());
        child.wait().unwrap();
        assert_ne!(root, descendant);
        assert!(sampler.previous[&root].cpu.contains_key(&descendant));
        assert!(usage[&root].memory_bytes > 0);
        assert_eq!(usage[&root].cpu_percent, None);
        assert!(sampler.sample(HashSet::from([root])).is_empty());
    }
}
