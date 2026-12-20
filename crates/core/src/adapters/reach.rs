use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use super::Provider;
use crate::proc;
use crate::state::AppState;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

impl Provider {
    /// The `(host, port)` probed for this provider, honoring its base URL and proxy env vars.
    pub fn reach_target(&self, core: &AppState) -> (String, u16) {
        let env = core.env();
        let var = proc::parent(&env);
        let lookup = |key: &str| {
            var(key)
                .and_then(|v| v.into_string().ok())
                .and_then(|v| parse_host_port(&v))
        };
        if let Some(target) = self.api_url_env.iter().copied().find_map(lookup) {
            return target;
        }
        if let Some(target) = ["HTTPS_PROXY", "https_proxy"].into_iter().find_map(lookup) {
            return target;
        }
        (self.api_host.into(), 443)
    }

    /// Whether this provider's endpoint answers a TCP connection.
    pub fn reachable(&self, core: &AppState) -> bool {
        let (host, port) = self.reach_target(core);
        let addr = (host.as_str(), port)
            .to_socket_addrs()
            .ok()
            .and_then(|mut a| a.next());
        addr.is_some_and(|a| TcpStream::connect_timeout(&a, CONNECT_TIMEOUT).is_ok())
    }
}

fn parse_host_port(raw: &str) -> Option<(String, u16)> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let (rest, default_port) = if let Some(r) = raw.strip_prefix("https://") {
        (r, 443)
    } else if let Some(r) = raw.strip_prefix("http://") {
        (r, 80)
    } else if raw.contains("://") {
        return None;
    } else {
        (raw, 443)
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    if host_port.is_empty() {
        return None;
    }
    if let Some(after_open) = host_port.strip_prefix('[') {
        let (host, tail) = after_open.split_once(']')?;
        if host.is_empty() {
            return None;
        }
        let port = if tail.is_empty() {
            default_port
        } else {
            tail.strip_prefix(':')?.parse::<u16>().ok()?
        };
        return Some((host.into(), port));
    }
    if let Some((host, port)) = host_port.rsplit_once(':') {
        if host.is_empty() || host.contains(':') {
            return None;
        }
        return Some((host.into(), port.parse::<u16>().ok()?));
    }
    Some((host_port.into(), default_port))
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;
    use crate::adapters::{ANTIGRAVITY, CLAUDE, CODEX};
    use crate::git::testutil::Sandbox;

    #[test]
    fn parses_urls_and_host_ports_with_default_ports() {
        assert_eq!(
            parse_host_port("https://proxy.example.com/v1"),
            Some(("proxy.example.com".into(), 443))
        );
        assert_eq!(
            parse_host_port("https://proxy.example.com:8443/v1"),
            Some(("proxy.example.com".into(), 8443))
        );
        assert_eq!(
            parse_host_port("http://127.0.0.1:9"),
            Some(("127.0.0.1".into(), 9))
        );
        assert_eq!(
            parse_host_port("http://user:pass@proxy.local:3128"),
            Some(("proxy.local".into(), 3128))
        );
        assert_eq!(
            parse_host_port("http://[::1]:8080/api"),
            Some(("::1".into(), 8080))
        );
        assert_eq!(parse_host_port("https://[::1]"), Some(("::1".into(), 443)));
        assert_eq!(parse_host_port("ftp://example.com"), None);
        assert_eq!(parse_host_port(""), None);
        assert_eq!(parse_host_port("https://:443"), None);
    }

    #[test]
    fn reach_target_uses_provider_host_and_honors_base_url_and_proxy() {
        let sb = Sandbox::new();
        let clear = |core: &AppState, vars: &[(&str, &str)]| {
            let mut env = core.env.write().unwrap();
            env.login = std::sync::Arc::new(vec![]);
            for key in [
                "ANTHROPIC_BASE_URL",
                "ANTHROPIC_FOUNDRY_BASE_URL",
                "OPENAI_BASE_URL",
                "GOOGLE_GEMINI_BASE_URL",
                "HTTPS_PROXY",
                "https_proxy",
            ] {
                env.vars.retain(|(k, _)| k != key);
                env.vars.push((key.into(), String::new()));
            }
            for &(k, v) in vars {
                env.vars.retain(|(key, _)| key != k);
                env.vars.push((k.into(), v.into()));
            }
        };

        clear(&sb.state, &[]);
        assert_eq!(
            CLAUDE.reach_target(&sb.state),
            ("api.anthropic.com".into(), 443)
        );
        assert_eq!(
            CODEX.reach_target(&sb.state),
            ("api.openai.com".into(), 443)
        );
        assert_eq!(
            ANTIGRAVITY.reach_target(&sb.state),
            ("generativelanguage.googleapis.com".into(), 443)
        );

        clear(
            &sb.state,
            &[
                ("OPENAI_BASE_URL", "http://127.0.0.1:4123/v1"),
                ("HTTPS_PROXY", "http://corp.proxy:3128"),
            ],
        );
        assert_eq!(CODEX.reach_target(&sb.state), ("127.0.0.1".into(), 4123));
        assert_eq!(CLAUDE.reach_target(&sb.state), ("corp.proxy".into(), 3128));
    }

    #[test]
    fn reachable_connects_to_loopback_base_url_and_detects_closed_port() {
        let sb = Sandbox::new();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let open_port = listener.local_addr().unwrap().port();
        let closed = TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_port = closed.local_addr().unwrap().port();
        drop(closed);

        {
            let mut env = sb.state.env.write().unwrap();
            env.vars.retain(|(k, _)| k != "OPENAI_BASE_URL");
            env.vars.push((
                "OPENAI_BASE_URL".into(),
                format!("http://127.0.0.1:{open_port}"),
            ));
        }
        assert!(CODEX.reachable(&sb.state));

        {
            let mut env = sb.state.env.write().unwrap();
            env.vars.retain(|(k, _)| k != "OPENAI_BASE_URL");
            env.vars.push((
                "OPENAI_BASE_URL".into(),
                format!("http://127.0.0.1:{closed_port}"),
            ));
        }
        assert!(!CODEX.reachable(&sb.state));
        drop(listener);
    }
}
