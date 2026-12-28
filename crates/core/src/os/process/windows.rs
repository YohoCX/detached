use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};

/// Each process with its parent.
pub(super) struct Snapshot(Vec<(u32, u32)>);

impl Snapshot {
    pub(super) fn read() -> Self {
        let mut pairs = Vec::new();
        // SAFETY: the snapshot is closed once, and `entry` says its own size.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return Self(pairs);
            }
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = size_of_val(&entry) as u32;
            let mut more = Process32FirstW(snapshot, &mut entry);
            while more != 0 {
                pairs.push((entry.th32ProcessID, entry.th32ParentProcessID));
                more = Process32NextW(snapshot, &mut entry);
            }
            CloseHandle(snapshot);
        }
        Self(pairs)
    }

    pub(super) fn tree(&self, pid: u32) -> Vec<u32> {
        let known = self.0.iter().any(|(child, _)| *child == pid);
        let mut tree = Vec::from_iter(known.then_some(pid));
        let mut at = 0;
        while let Some(&parent) = tree.get(at) {
            for &(child, of) in &self.0 {
                if of == parent && !tree.contains(&child) {
                    tree.push(child);
                }
            }
            at += 1;
        }
        tree
    }
}

#[test]
fn a_snapshot_holds_a_child_of_this_process() {
    let mut child = std::process::Command::new("ping")
        .args(["-n", "60", "127.0.0.1"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let tree = Snapshot::read().tree(std::process::id());
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(tree.contains(&std::process::id()) && tree.contains(&child.id()));
}
