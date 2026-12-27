//! Where managed worktrees go.

use std::path::{Path, PathBuf};

use crate::hash::sha256_hex;

/// Where `main`'s managed worktrees go: `<folder>/worktrees/<repo>` for a folder that holds repos,
/// `<data>/worktrees/<repo>-<hash>` for a folder that is the repo.
pub fn root(data: &Path, main: &Path, folder: &Path) -> PathBuf {
    match main.strip_prefix(folder) {
        Ok(rel) if !rel.as_os_str().is_empty() => folder.join("worktrees").join(rel),
        _ => {
            let hash = sha256_hex(main.as_os_str().as_encoded_bytes());
            let name = main.file_name().unwrap_or_default().to_string_lossy();
            data.join("worktrees")
                .join(format!("{name}-{}", &hash[..8]))
        }
    }
}

/// Where the worktree of `branch` goes, on Windows without the `/` of its name.
pub fn place(data: &Path, main: &Path, folder: &Path, branch: &str) -> PathBuf {
    root(data, main, folder).join(PathBuf::from_iter(branch.split('/')))
}
