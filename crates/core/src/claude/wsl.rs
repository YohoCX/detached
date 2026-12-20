use std::ffi::OsString;
use std::path::Path;

use crate::backend::Spec;
use crate::error::{Error, Result};

fn is_windows_path(s: &str) -> bool {
    let b = s.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/'))
        || s.starts_with(r"\\")
}

/// `path` as the CLI sees it: Windows paths go through `wslpath -u` in a WSL distro.
pub(super) fn mounted(spec: &Spec, env: &[(String, OsString)], path: &Path) -> Result<String> {
    mounted_with(spec, path, |distro, raw| {
        let out = super::wsl(distro, env, None, r#"wslpath -u "$1""#, &[raw])?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    })
}

pub(super) fn mounted_with(
    spec: &Spec,
    path: &Path,
    translate: impl FnOnce(&str, &str) -> Result<String>,
) -> Result<String> {
    let raw = path.to_string_lossy();
    let Some(distro) = spec.wsl.as_deref() else {
        return Ok(raw.into_owned());
    };
    if !is_windows_path(&raw) {
        return Ok(raw.into_owned());
    }
    let win = if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        stripped.to_owned()
    } else {
        raw.into_owned()
    };
    let out = translate(distro, &win)?;
    let translated = out.trim_end_matches(['\r', '\n']);
    if translated.is_empty() {
        return Err(Error::Other(format!(
            "wslpath returned an empty path for {win} in {distro}"
        )));
    }
    Ok(translated.to_owned())
}
