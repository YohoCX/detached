use std::fs;
use std::path::Path;

/// Whether `path` has more than one directory entry pointing at the same file.
pub fn is_hardlinked(path: &Path, meta: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        meta.nlink() > 1
    }
    #[cfg(windows)]
    {
        let _ = meta;
        windows::link_count(path).is_some_and(|n| n > 1)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, meta);
        false
    }
}

#[cfg(windows)]
mod windows {
    use std::fs::File;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;

    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };

    pub(super) fn link_count(path: &Path) -> Option<u32> {
        let file = File::open(path).ok()?;
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: `file` owns a valid handle and `info` is an initialized out-struct.
        let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &raw mut info) };
        (ok != 0).then_some(info.nNumberOfLinks)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::is_hardlinked;

    #[test]
    fn detects_hardlinks_and_single_links() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        let hard = dir.path().join("b.txt");
        fs::write(&file, "hello\n").unwrap();
        assert!(!is_hardlinked(&file, &fs::metadata(&file).unwrap()));

        fs::hard_link(&file, &hard).unwrap();
        assert!(is_hardlinked(&file, &fs::metadata(&file).unwrap()));
        assert!(is_hardlinked(&hard, &fs::metadata(&hard).unwrap()));

        fs::remove_file(&hard).unwrap();
        assert!(!is_hardlinked(&file, &fs::metadata(&file).unwrap()));
    }

    #[cfg(windows)]
    #[test]
    fn windows_link_count_tracks_hardlinks_and_missing_paths() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        let hard = dir.path().join("b.txt");
        assert_eq!(super::windows::link_count(&file), None);

        fs::write(&file, "hello\n").unwrap();
        assert_eq!(super::windows::link_count(&file), Some(1));

        fs::hard_link(&file, &hard).unwrap();
        assert_eq!(super::windows::link_count(&file), Some(2));
        assert_eq!(super::windows::link_count(&hard), Some(2));

        fs::remove_file(&hard).unwrap();
        assert_eq!(super::windows::link_count(&file), Some(1));
    }
}
