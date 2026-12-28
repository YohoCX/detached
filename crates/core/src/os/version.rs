/// The system and its version, as far as it tells: `macOS 15.2`, `Ubuntu 24.04.1 LTS`.
pub fn version() -> String {
    #[cfg(target_os = "macos")]
    {
        let (mut buf, mut len) = ([0u8; 32], 32);
        let name = c"kern.osproductversion".as_ptr();
        // SAFETY: `buf` takes `len` bytes, and `len` is told back.
        let status = unsafe {
            libc::sysctlbyname(
                name,
                buf.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if status == 0 {
            let said = String::from_utf8_lossy(&buf[..len]);
            return format!("macOS {}", said.trim_end_matches('\0'));
        }
    }
    #[cfg(target_os = "linux")]
    if let Ok(about) = std::fs::read_to_string("/etc/os-release")
        && let Some(name) = about.lines().find_map(|l| l.strip_prefix("PRETTY_NAME="))
    {
        return name.trim_matches('"').into();
    }
    std::env::consts::OS.into()
}
