use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::json;

use crate::backend;
use crate::error::{Error, Result};

pub(crate) const PROFILE: &str = "detached-reviewer";

/// Writes the review profile once when participants share the same deny paths.
pub fn isolate(cwd: &Path, deny: &[PathBuf]) -> Result<()> {
    static WRITE: Mutex<()> = Mutex::new(());
    let _held = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = cwd.join(".codex");
    if dir.symlink_metadata().is_ok_and(|m| !m.is_dir()) {
        return Err(Error::Other(format!("{} is not a folder", dir.display())));
    }
    std::fs::create_dir_all(&dir)?;
    let file = dir.join("config.toml");
    let mut toml = format!(
        "default_permissions = \"{PROFILE}\"\n[permissions.{PROFILE}]\nextends = \":read-only\"\n\
         [permissions.{PROFILE}.filesystem]\n"
    );
    for p in deny {
        // A JSON string is a TOML basic string.
        toml.push_str(&format!("{} = \"deny\"\n", json!(p.display().to_string())));
    }
    let ours = file.symlink_metadata().is_ok_and(|m| m.is_file())
        && std::fs::read(&file).is_ok_and(|b| b == toml.as_bytes());
    if ours {
        return Ok(());
    }
    let tmp = dir.join(format!("config.toml.{}", backend::random()));
    std::fs::File::create_new(&tmp)?.write_all(toml.as_bytes())?;
    Ok(std::fs::rename(tmp, file)?)
}

/// Gives a participant a private Codex home with the owner's login.
pub fn codex_home(tmp: &Path, owner: Option<&Path>) -> Result<PathBuf> {
    let home = tmp.join("codex-home");
    std::fs::create_dir_all(&home)?;
    let (auth, login) = (home.join("auth.json"), owner.map(|o| o.join("auth.json")));
    if let Some(login) = login.filter(|l| l.is_file())
        && auth.symlink_metadata().is_err()
    {
        #[cfg(unix)]
        std::os::unix::fs::symlink(login, &auth)?;
        #[cfg(not(unix))]
        std::fs::copy(login, &auth)?;
    }
    Ok(home)
}
