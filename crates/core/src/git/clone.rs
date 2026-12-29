//! Cloning a repository from a link into a folder.

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::git::runner::{Kind, Opts, run};
use crate::git::{ALLOW_PROTOCOL, arg};
use crate::state::{AppState, Cancel};

/// The folder a clone of `url` gets: the last part of its path without `.git`.
pub fn folder_of(url: &str) -> Option<&str> {
    let path = url.trim().trim_end_matches('/');
    let name = path.rsplit(['/', ':', '\\']).next()?;
    let name = name.strip_suffix(".git").unwrap_or(name);
    (path.len() > name.len() && !matches!(name, "" | "." | "..")).then_some(name)
}

/// Clones `url` into a new folder of `parent`; that folder's path.
pub(crate) fn clone(
    state: &AppState,
    url: &str,
    parent: &Path,
    cancel: &Cancel,
    progress: &(dyn Fn(&str) + Sync),
) -> Result<String> {
    let url = arg(url.trim())?;
    let name = folder_of(url).ok_or_else(|| Error::Other(format!("Not a link: {url}")))?;
    if !parent.is_absolute() {
        let folder = parent.display();
        return Err(Error::Other(format!("There is no folder {folder}")));
    }
    let to = parent.to_str().map_or_else(
        || parent.join(name),
        |p| PathBuf::from(crate::any_path::join(p, name)),
    );
    if to.exists() {
        return Err(Error::Other(format!("{} is there already", to.display())));
    }
    std::fs::create_dir_all(parent)?;
    let cred = crate::accounts::credentials(state, &to, &[url.to_owned()])?;
    let mut cred = cred.unwrap_or_default();
    cred.env
        .push((ALLOW_PROTOCOL.into(), "https:http:ssh:git:file".into()));
    let opts = Opts {
        cred: Some(&cred),
        cancel: Some(cancel),
        progress: Some(progress),
        ..Opts::default()
    };
    let args = ["clone", "--", url, name];
    run(&state.env(), parent, &args, Kind::Network, opts)?.ok()?;
    Ok(to.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;

    #[test]
    fn a_link_names_its_folder() {
        for (url, name) in [
            ("https://example.com/group/shop.git", Some("shop")),
            ("git@example.com:group/shop.git", Some("shop")),
            ("git@example.com:shop", Some("shop")),
            ("https://example.com/group/shop/", Some("shop")),
            ("shop", None),
            ("", None),
            ("https://example.com/..", None),
            ("https://example.com/.", None),
            ("https://example.com/.git", None),
            ("https://example.com/group/.github", Some(".github")),
            ("git@example.com:me/.dotfiles.git", Some(".dotfiles")),
        ] {
            assert_eq!(folder_of(url), name, "{url}");
        }
    }

    #[test]
    fn it_clones_beside_the_others_and_never_over_one() {
        let sb = Sandbox::new();
        let origin = sb.path("origin.git");
        std::fs::create_dir(&origin).unwrap();
        sb.git(&origin, &["init", "-q"]);
        sb.commit(&origin, "a.txt", "a", "first");
        let into = sb.dir.path().join("code");
        let url = format!("file://{}", origin.display());
        let go = || clone(&sb.state, &url, &into, &Cancel::default(), &|_| {});
        for parent in ["~/code", "code"] {
            let gone = clone(
                &sb.state,
                &url,
                Path::new(parent),
                &Cancel::default(),
                &|_| {},
            );
            assert_eq!(
                gone.unwrap_err().to_string(),
                format!("There is no folder {parent}")
            );
        }
        let path = go().unwrap();
        assert_eq!(Path::new(&path), into.join("origin"));
        assert!(into.join("origin/.git").exists());
        assert!(go().unwrap_err().to_string().contains("there already"));
    }

    #[test]
    fn a_link_cannot_be_an_option_or_run_a_command() {
        let sb = Sandbox::new();
        let into = sb.dir.path().join("code");
        for url in ["--upload-pack=touch /x", "ext::sh -c touch% /x/y"] {
            let done = clone(&sb.state, url, &into, &Cancel::default(), &|_| {});
            assert!(done.is_err(), "{url}");
        }
    }
}
