use std::path::PathBuf;

use crate::error::{Error, Result};
use crate::os;
use crate::paths::{self, IDENTIFIER};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tiers {
    pub config: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
}

impl Tiers {
    pub fn detect() -> Result<Self> {
        let config = paths::override_dir("DETACHED_CONFIG_DIR")?;
        let data = paths::override_dir("DETACHED_DATA_DIR")?;
        let cache = paths::override_dir("DETACHED_CACHE_DIR")?;
        let mut tiers = Self::overrides(|key| match key {
            "DETACHED_CONFIG_DIR" => config.clone(),
            "DETACHED_DATA_DIR" => data.clone(),
            _ => cache.clone(),
        });
        if tiers.config.as_os_str().is_empty() {
            tiers.config = paths::config_dir()?;
            if tiers.data.as_os_str().is_empty() {
                tiers.data = data_dir().ok_or_else(|| Error::Other("No data directory".into()))?;
            }
            if tiers.cache.as_os_str().is_empty() {
                tiers.cache =
                    cache_dir().ok_or_else(|| Error::Other("No cache directory".into()))?;
            }
        }
        Ok(tiers)
    }

    pub(crate) fn overrides(get: impl Fn(&str) -> Option<PathBuf>) -> Self {
        let config = get("DETACHED_CONFIG_DIR").unwrap_or_default();
        Self {
            data: get("DETACHED_DATA_DIR").unwrap_or_else(|| {
                if config.as_os_str().is_empty() {
                    PathBuf::new()
                } else {
                    config.join("data")
                }
            }),
            cache: get("DETACHED_CACHE_DIR").unwrap_or_else(|| {
                if config.as_os_str().is_empty() {
                    PathBuf::new()
                } else {
                    config.join("cache")
                }
            }),
            config,
        }
    }
}

fn data_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    return os::data_dir().map(|p| p.join(IDENTIFIER).join("data"));
    #[cfg(not(target_os = "macos"))]
    os::data_local_dir().map(|p| p.join(IDENTIFIER))
}

fn cache_dir() -> Option<PathBuf> {
    let base = os::cache_dir()?.join(IDENTIFIER);
    Some(if cfg!(windows) {
        base.join("cache")
    } else {
        base
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::*;
    use crate::git::testutil::Sandbox;
    use crate::store::RepoStore;

    fn put(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn overrides_keep_config_itself_and_split_the_sandbox_tiers() {
        let sb = Sandbox::new();
        let tiers = Tiers::overrides(|k| (k == "DETACHED_CONFIG_DIR").then(|| sb.path("config")));
        assert_eq!(tiers.config, sb.path("config"));
        assert_eq!(tiers.data, sb.path("config/data"));
        assert_eq!(tiers.cache, sb.path("config/cache"));
        for (k, folder) in [
            ("DETACHED_CONFIG_DIR", "config"),
            ("DETACHED_DATA_DIR", "data"),
            ("DETACHED_CACHE_DIR", "cache"),
        ] {
            assert_eq!(
                sb.state
                    .env()
                    .vars
                    .iter()
                    .find(|(key, _)| key == k)
                    .unwrap()
                    .1,
                sb.path(folder).display().to_string()
            );
        }
        assert_eq!(
            (
                sb.state.config_dir.clone(),
                sb.state.data_dir.clone(),
                sb.state.cache_dir.clone()
            ),
            (sb.path("config"), sb.path("data"), sb.path("cache"))
        );
        put(&sb.path("config/settings.json"), "{}");
        put(&sb.path("config/plugins/existing"), "keep");
        let _ = RepoStore::open(&sb.state, &sb.clone_pair("repo")).unwrap();
        assert_eq!(
            fs::read(sb.path("config/plugins/existing")).unwrap(),
            b"keep"
        );
        assert_eq!(fs::read(sb.path("config/settings.json")).unwrap(), b"{}");
    }

    #[test]
    fn config_override_is_the_folder_itself() {
        const CHILD: &str = "DETACHED_STORAGE_TEST";
        if let Some(root) = std::env::var_os(CHILD) {
            let root = PathBuf::from(root);
            assert_eq!(paths::config_dir().unwrap(), root.join("config"));
            assert_eq!(
                Tiers::detect().unwrap(),
                Tiers {
                    config: root.join("config"),
                    data: root.join("data"),
                    cache: root.join("cache")
                }
            );
            return;
        }
        let sb = Sandbox::new();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "store::tiers::tests::config_override_is_the_folder_itself",
            ])
            .env(CHILD, sb.dir.path())
            .env("DETACHED_CONFIG_DIR", sb.path("config"))
            .env("DETACHED_DATA_DIR", sb.path("data"))
            .env("DETACHED_CACHE_DIR", sb.path("cache"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn empty_overrides_are_errors() {
        const CHILD: &str = "DETACHED_EMPTY_OVERRIDE_TEST";
        if let Ok(key) = std::env::var(CHILD) {
            assert!(Tiers::detect().is_err());
            if key == "DETACHED_CONFIG_DIR" {
                assert!(paths::config_dir().is_err());
            }
            return;
        }
        let sb = Sandbox::new();
        for key in [
            "DETACHED_CONFIG_DIR",
            "DETACHED_DATA_DIR",
            "DETACHED_CACHE_DIR",
        ] {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "store::tiers::tests::empty_overrides_are_errors"])
                .env(CHILD, key)
                .env("DETACHED_CONFIG_DIR", sb.path("config"))
                .env_remove("DETACHED_DATA_DIR")
                .env_remove("DETACHED_CACHE_DIR")
                .env(key, "")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    #[test]
    fn os_tiers_use_the_existing_identifier() {
        assert_eq!(IDENTIFIER, "com.w-devs.detached");
        let cache = os::cache_dir().unwrap().join(IDENTIFIER);
        assert_eq!(
            cache_dir().unwrap(),
            if cfg!(windows) {
                cache.join("cache")
            } else {
                cache
            }
        );
        #[cfg(target_os = "macos")]
        assert_eq!(
            data_dir().unwrap(),
            os::config_dir().unwrap().join(IDENTIFIER).join("data")
        );
        #[cfg(not(target_os = "macos"))]
        assert_eq!(
            data_dir().unwrap(),
            os::data_local_dir().unwrap().join(IDENTIFIER)
        );
        #[cfg(target_os = "linux")]
        {
            let sb = Sandbox::new();
            assert_eq!(
                crate::paths::in_base(&sb.path("xdg-config")),
                sb.path("xdg-config").join(IDENTIFIER)
            );
            assert_eq!(os::data_dir(), os::data_local_dir());
        }
    }
}
