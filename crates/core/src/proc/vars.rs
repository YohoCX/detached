//! What a process of an agent gets of the app's environment and the login shell's.

use std::ffi::OsString;

use crate::env::Env;

/// What every agent process gets when set: what a shell, a CLI and their toolchains need.
pub const ALLOWED: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TERM",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TMPDIR",
    "TMP",
    "TEMP",
    "SSH_AUTH_SOCK",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "XDG_RUNTIME_DIR",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "USERPROFILE",
    "USERNAME",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "SYSTEMROOT",
    "SYSTEMDRIVE",
    "WINDIR",
    "COMSPEC",
    "PATHEXT",
];

/// The way to the network, which every agent process gets too.
pub const NETWORK: &[&str] = &[
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "https_proxy",
    "http_proxy",
    "all_proxy",
    "no_proxy",
    "NODE_EXTRA_CA_CERTS",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
];

/// `ALLOWED`, `NETWORK` and `extra`, each only when `get` has it.
pub fn env(extra: &[&str], get: impl Fn(&str) -> Option<OsString>) -> Vec<(String, OsString)> {
    let names = ALLOWED.iter().chain(NETWORK).chain(extra);
    names
        .filter_map(|k| Some((k.to_string(), get(k)?)))
        .collect()
}

/// The app's env as an agent's parent: PATH from the login shell, core's variables over the
/// process's own, and what only the login shell sets last.
pub fn parent(env: &Env) -> impl Fn(&str) -> Option<OsString> + '_ {
    move |k| match k {
        "PATH" => Some(env.path.clone().into()),
        _ => {
            if let Some(display) = &env.display
                && let Some((_, v)) = display.vars().into_iter().find(|(n, _)| *n == k)
            {
                return v.map(Into::into);
            }
            (env.vars.iter().find(|(n, _)| n == k))
                .map(|(_, v)| v.into())
                .or_else(|| std::env::var_os(k))
                .or_else(|| login(env, k).map(Into::into))
        }
    }
}

/// An API key alone would move a subscriber to paying by use.
pub(super) fn login<'a>(env: &'a Env, name: &str) -> Option<&'a str> {
    let get = |name| {
        let mut set = env.login.iter().filter(|(k, v)| k == name && !v.is_empty());
        set.next().map(|(_, v)| v.as_str())
    };
    get(name).filter(|_| name != "ANTHROPIC_API_KEY" || get("ANTHROPIC_BASE_URL").is_some())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::adapters::{CLAUDE, CODEX, Provider};

    #[test]
    fn the_env_holds_only_allowed_names_and_the_extra_ones_that_are_set() {
        let parent = |k: &str| match k {
            "HOME" | "PATH" | "ANTHROPIC_BASE_URL" | "AWS_SECRET_ACCESS_KEY" | "GITHUB_TOKEN" => {
                Some(OsString::from(format!("{k}-value")))
            }
            _ => None,
        };
        let env = env(&["ANTHROPIC_BASE_URL", "ANTHROPIC_API_KEY"], parent);
        let names: Vec<_> = env.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(names, ["PATH", "HOME", "ANTHROPIC_BASE_URL"]);
        assert_eq!(env[2].1, "ANTHROPIC_BASE_URL-value");
    }

    #[test]
    fn the_parent_takes_path_from_the_login_shell_and_core_vars_first() {
        let env = Env {
            path: "/login/bin".into(),
            vars: vec![("HOME".into(), "/sandbox/home".into())],
            ..Default::default()
        };
        let get = parent(&env);
        assert_eq!(get("PATH").unwrap(), "/login/bin");
        assert_eq!(get("HOME").unwrap(), "/sandbox/home");
        assert_eq!(get("DETACHED_NEVER_SET_ANYWHERE"), None);
    }

    #[test]
    fn display_env_overrides_display_variables_for_agents() {
        let env = Env {
            path: "/bin".into(),
            vars: vec![("DISPLAY".into(), ":99".into())],
            display: Some(crate::owner::DisplayEnv {
                wayland_display: Some("wayland-1".into()),
                x11_display: None,
                xdg_runtime_dir: Some("/run/user/1000".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let get = parent(&env);
        assert_eq!(get("WAYLAND_DISPLAY").unwrap(), "wayland-1");
        assert_eq!(get("XDG_RUNTIME_DIR").unwrap(), "/run/user/1000");
        assert_eq!(get("DISPLAY"), None);
        let built = super::env(&[], get);
        let find = |k: &str| {
            built
                .iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.as_os_str())
        };
        assert_eq!(
            find("WAYLAND_DISPLAY"),
            Some(std::ffi::OsStr::new("wayland-1"))
        );
        assert_eq!(
            find("XDG_RUNTIME_DIR"),
            Some(std::ffi::OsStr::new("/run/user/1000"))
        );
        assert_eq!(find("DISPLAY"), None);
    }

    #[test]
    fn an_agent_gets_what_only_the_login_shell_sets_and_an_api_key_only_with_its_address() {
        let agent = |login: &[&str], vars: &[&str]| {
            let set = |names: &[&str], by: &str| -> Vec<(String, String)> {
                names.iter().map(|k| (k.to_string(), by.into())).collect()
            };
            let env = Env {
                vars: set(vars, "app"),
                login: Arc::new(set(login, "login")),
                ..Default::default()
            };
            move |provider: &Provider, name: &str| {
                let all = super::env(provider.env, parent(&env));
                let found = all.into_iter().find(|(k, _)| k == name);
                found.map(|(_, v)| v.into_string().unwrap())
            }
        };
        let login = [
            "CLAUDE_CONFIG_DIR",
            "NODE_EXTRA_CA_CERTS",
            "all_proxy",
            "ANTHROPIC_API_KEY",
        ];
        let got = agent(&login, &[]);
        assert_eq!(got(&CLAUDE, "CLAUDE_CONFIG_DIR").unwrap(), "login");
        for provider in [&CLAUDE, &CODEX] {
            assert_eq!(got(provider, "NODE_EXTRA_CA_CERTS").unwrap(), "login");
            assert_eq!(got(provider, "all_proxy").unwrap(), "login");
        }
        assert_eq!(got(&CLAUDE, "ANTHROPIC_API_KEY"), None);

        let got = agent(&["ANTHROPIC_API_KEY", "ANTHROPIC_BASE_URL"], &[]);
        assert_eq!(got(&CLAUDE, "ANTHROPIC_API_KEY").unwrap(), "login");
        let got = agent(&login, &["CLAUDE_CONFIG_DIR", "ANTHROPIC_API_KEY"]);
        assert_eq!(got(&CLAUDE, "CLAUDE_CONFIG_DIR").unwrap(), "app");
        assert_eq!(got(&CLAUDE, "ANTHROPIC_API_KEY").unwrap(), "app");
    }
}
