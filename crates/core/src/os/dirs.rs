use std::path::PathBuf;

pub fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        win::known_folder(windows_sys::Win32::UI::Shell::FOLDERID_Profile)
    }
    #[cfg(not(windows))]
    {
        std::env::home_dir()
    }
}

pub fn config_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        home_dir().map(|h| h.join("Library").join("Application Support"))
    }
    #[cfg(windows)]
    {
        win::known_folder(windows_sys::Win32::UI::Shell::FOLDERID_RoamingAppData)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        xdg("XDG_CONFIG_HOME", &[".config"])
    }
}

pub fn data_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        home_dir().map(|h| h.join("Library").join("Application Support"))
    }
    #[cfg(windows)]
    {
        win::known_folder(windows_sys::Win32::UI::Shell::FOLDERID_RoamingAppData)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        xdg("XDG_DATA_HOME", &[".local", "share"])
    }
}

pub fn data_local_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        home_dir().map(|h| h.join("Library").join("Application Support"))
    }
    #[cfg(windows)]
    {
        win::known_folder(windows_sys::Win32::UI::Shell::FOLDERID_LocalAppData)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        xdg("XDG_DATA_HOME", &[".local", "share"])
    }
}

pub fn cache_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        home_dir().map(|h| h.join("Library").join("Caches"))
    }
    #[cfg(windows)]
    {
        win::known_folder(windows_sys::Win32::UI::Shell::FOLDERID_LocalAppData)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        xdg("XDG_CACHE_HOME", &[".cache"])
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn xdg(var: &str, fallback: &[&str]) -> Option<PathBuf> {
    xdg_with(std::env::var_os(var), home_dir(), fallback)
}

#[cfg(any(not(any(target_os = "macos", windows)), test))]
fn xdg_with(
    env: Option<std::ffi::OsString>,
    home: Option<PathBuf>,
    fallback: &[&str],
) -> Option<PathBuf> {
    if let Some(dir) = env.map(PathBuf::from).filter(|p| p.is_absolute()) {
        return Some(dir);
    }
    let mut path = home?;
    for part in fallback {
        path.push(part);
    }
    Some(path)
}

#[cfg(windows)]
mod win {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;
    use std::ptr::null_mut;

    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::SHGetKnownFolderPath;
    use windows_sys::core::{GUID, PWSTR};

    pub(super) fn known_folder(id: GUID) -> Option<PathBuf> {
        let mut ptr: PWSTR = null_mut();
        let hr = unsafe { SHGetKnownFolderPath(&id, 0, null_mut(), &mut ptr) };
        let path = if hr == 0 && !ptr.is_null() {
            let len = unsafe { (0..).take_while(|&i| *ptr.add(i) != 0).count() };
            let wide = unsafe { std::slice::from_raw_parts(ptr, len) };
            Some(PathBuf::from(OsString::from_wide(wide)))
        } else {
            None
        };
        unsafe { CoTaskMemFree(ptr.cast()) };
        path
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;

    #[test]
    fn xdg_prefers_absolute_env_and_falls_back_to_home() {
        let abs = if cfg!(windows) {
            r"C:\xdg\custom"
        } else {
            "/xdg/custom"
        };
        let home = PathBuf::from(if cfg!(windows) {
            r"C:\Users\alice"
        } else {
            "/home/alice"
        });
        assert_eq!(
            xdg_with(Some(OsString::from(abs)), Some(home.clone()), &[".config"]),
            Some(PathBuf::from(abs))
        );
        assert_eq!(
            xdg_with(
                Some(OsString::from("relative/path")),
                Some(home.clone()),
                &[".config"]
            ),
            Some(home.join(".config"))
        );
        assert_eq!(
            xdg_with(Some(OsString::new()), Some(home.clone()), &[".cache"]),
            Some(home.join(".cache"))
        );
        assert_eq!(
            xdg_with(None, Some(home.clone()), &[".local", "share"]),
            Some(home.join(".local").join("share"))
        );
        assert_eq!(xdg_with(None, None, &[".config"]), None);
    }

    #[test]
    fn standard_os_directories_resolve_to_absolute_paths() {
        for dir in [
            home_dir(),
            config_dir(),
            data_dir(),
            data_local_dir(),
            cache_dir(),
        ] {
            let dir = dir.expect("standard OS directory should resolve");
            assert!(dir.is_absolute(), "{} should be absolute", dir.display());
        }
        #[cfg(not(windows))]
        assert_eq!(data_dir(), data_local_dir());
    }
}
