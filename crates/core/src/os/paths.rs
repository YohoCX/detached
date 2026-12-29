//! Paths as the disk has them.

use std::path::{Component, Path, PathBuf};

#[cfg(any(windows, test))]
pub(super) fn strip_verbatim_drive(path: &Path) -> &Path {
    if let Some(s) = path.to_str().and_then(|s| s.strip_prefix(r"\\?\"))
        && let [drive, b':', ..] = s.as_bytes()
        && drive.is_ascii_alphabetic()
    {
        Path::new(s)
    } else {
        path
    }
}

/// `p` real, and on Windows without the `\\?\` that `canonicalize` adds to a drive path.
pub fn canonical(p: &Path) -> std::io::Result<PathBuf> {
    let p = p.canonicalize()?;
    #[cfg(windows)]
    {
        let stripped = strip_verbatim_drive(&p);
        if stripped.as_os_str() != p.as_os_str() {
            return Ok(stripped.to_path_buf());
        }
    }
    Ok(p)
}

/// Canonicalizes the deepest existing ancestor of `path` so removed paths still match symlinks.
pub fn real(path: &Path) -> PathBuf {
    for parent in path.ancestors() {
        if let Ok(real) = canonical(parent)
            && let Ok(remainder) = path.strip_prefix(parent)
        {
            return if remainder.as_os_str().is_empty() {
                real
            } else {
                lexical(&real.join(remainder))
            };
        }
    }
    lexical(path)
}

/// `path` without `.` and `..`, read from its text alone.
pub(crate) fn lexical(path: &Path) -> PathBuf {
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => drop(clean.pop()),
            Component::CurDir => {}
            part => clean.push(part),
        }
    }
    clean
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_verbatim_drive_strips_drive_prefix_only() {
        assert_eq!(
            strip_verbatim_drive(Path::new(r"\\?\C:\Users\alice\file.txt")),
            Path::new(r"C:\Users\alice\file.txt")
        );
        assert_eq!(
            strip_verbatim_drive(Path::new(r"\\?\UNC\server\share\file.txt")),
            Path::new(r"\\?\UNC\server\share\file.txt")
        );
        assert_eq!(
            strip_verbatim_drive(Path::new(r"C:\Users\alice\file.txt")),
            Path::new(r"C:\Users\alice\file.txt")
        );
        assert_eq!(
            strip_verbatim_drive(Path::new("/tmp/file.txt")),
            Path::new("/tmp/file.txt")
        );
    }
}
