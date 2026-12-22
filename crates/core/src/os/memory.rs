#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Memory {
    Enough,
    Low,
    Out,
}

/// How the machine's memory stands: the pressure macOS reports, elsewhere the part still free.
#[cfg(target_os = "macos")]
pub fn memory() -> Memory {
    let mut level: libc::c_int = 0;
    let mut len = size_of_val(&level);
    // SAFETY: writes at most `len` bytes into the `level` we own.
    unsafe {
        libc::sysctlbyname(
            c"kern.memorystatus_vm_pressure_level".as_ptr(),
            (&raw mut level).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        );
    }
    match level {
        4.. => Memory::Out,
        2 | 3 => Memory::Low,
        _ => Memory::Enough,
    }
}

#[cfg(not(target_os = "macos"))]
pub fn memory() -> Memory {
    match free_percent() {
        Some(0..5) => Memory::Out,
        Some(5..10) => Memory::Low,
        _ => Memory::Enough,
    }
}

#[cfg(target_os = "linux")]
fn free_percent() -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let of = |name: &str| -> Option<u64> {
        let line = info.lines().find_map(|l| l.strip_prefix(name))?;
        line.split_whitespace().next()?.parse().ok()
    };
    (of("MemAvailable:")? * 100).checked_div(of("MemTotal:")?)
}

#[cfg(windows)]
fn free_percent() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut state = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: fills the struct we own, whose length it was told.
    let read = unsafe { GlobalMemoryStatusEx(&mut state) } != 0;
    read.then(|| 100u64.saturating_sub(state.dwMemoryLoad.into()))
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn free_percent() -> Option<u64> {
    None
}
