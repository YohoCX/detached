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

#[cfg(unix)]
pub fn ensure_private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};

    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let metadata = dir.symlink_metadata()?;
    if !metadata.is_dir() || metadata.mode() & 0o077 != 0 || metadata.uid() != super::euid() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "Invalid private directory",
        ));
    }
    Ok(())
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

    #[cfg(unix)]
    #[test]
    fn ensure_private_dir_creates_owner_only_and_rejects_bad_entries() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("private");
        ensure_private_dir(&dir).unwrap();
        ensure_private_dir(&dir).unwrap();
        assert_eq!(dir.symlink_metadata().unwrap().mode() & 0o777, 0o700);

        let link = base.path().join("link");
        symlink(&dir, &link).unwrap();
        assert_eq!(
            ensure_private_dir(&link).unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );

        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            ensure_private_dir(&dir).unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
    }
}
