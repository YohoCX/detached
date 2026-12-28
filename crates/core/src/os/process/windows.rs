use std::ffi::c_void;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ,
};

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryInformationProcess(
        process: HANDLE,
        class: i32,
        info: *mut c_void,
        size: u32,
        written: *mut u32,
    ) -> i32;
}

/// The variables of the program `pid`, each ended by a zero.
pub(crate) fn environment(pid: u32) -> Option<String> {
    // SAFETY: the handle is closed once, and each buffer is as long as told.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid);
        if process.is_null() {
            return None;
        }
        let env = read_environment(process);
        CloseHandle(process);
        env
    }
}

unsafe fn read_environment(process: HANDLE) -> Option<String> {
    let read = |at: usize, into: *mut c_void, size: usize| {
        let ok = unsafe { ReadProcessMemory(process, at as _, into, size, null_mut()) };
        (ok != 0).then_some(())
    };
    let word = |at: usize| {
        let mut word = 0_usize;
        read(at, (&raw mut word).cast(), size_of::<usize>())?;
        Some(word)
    };
    let mut basic = [0_usize; 6];
    let (info, size) = ((&raw mut basic).cast(), size_of_val(&basic) as u32);
    if unsafe { NtQueryInformationProcess(process, 0, info, size, null_mut()) } < 0 {
        return None;
    }
    // Where 64-bit Windows keeps the start parameters, their variables and the size of those.
    let parameters = word(basic[1] + 0x20)?;
    let (at, size) = (word(parameters + 0x80)?, word(parameters + 0x3f0)?);
    let mut text = vec![0_u16; size.min(1 << 20) / 2];
    read(at, text.as_mut_ptr().cast(), text.len() * 2)?;
    Some(String::from_utf16_lossy(&text))
}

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
