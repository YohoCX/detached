//! Link-policy routing for markdown links in repo, loose, and agent views.

use detached_core::links::{self, LinkTarget, Refusal};
use gpui_kit::App;
use kernel::calls::Scope;
use kit::markdown::has_scheme;

use super::super::api::Links;

/// Splits an agent file link into its path/URL part and optional `#L<n>` or `:<n>` line number.
pub(super) fn split_agent_line(url: &str) -> (&str, Option<u32>) {
    let (url, anchor) = url.split_once('#').unwrap_or((url, ""));
    let line = anchor.strip_prefix('L').and_then(|n| n.parse().ok());
    let (url, suffix) = url
        .rsplit_once(':')
        .and_then(|(path, n)| n.parse().ok().map(|line| (path, Some(line))))
        .unwrap_or((url, None));
    (url, line.or(suffix))
}

/// Whether a Repo or Loose markdown link targets a scheme or network path handled by the link policy.
fn is_policy_link(url: &str) -> bool {
    has_scheme(url) || links::is_network_path(url.as_bytes())
}

/// Whether an Agent markdown link must go through the link policy instead of local file resolution.
#[cfg(test)]
pub(super) fn agent_uses_policy(url: &str) -> bool {
    agent_uses_policy_on(url, cfg!(windows))
}

pub(super) fn agent_uses_policy_on(url: &str, windows: bool) -> bool {
    if url.is_empty() {
        return false;
    }
    if matches!(
        links::policy_on(url, None, windows),
        Err(Refusal::Characters | Refusal::Encoding | Refusal::RemoteFile)
    ) {
        return true;
    }
    let (base, _) = split_agent_line(url);
    match links::policy_on(base, None, windows) {
        Ok(LinkTarget::Address(_))
        | Err(
            Refusal::Characters
            | Refusal::Encoding
            | Refusal::RemoteFile
            | Refusal::Scheme(_)
            | Refusal::NoHost
            | Refusal::NoRecipient,
        ) => true,
        Err(Refusal::RelativePath) => base
            .get(..5)
            .is_some_and(|s| s.eq_ignore_ascii_case("file:")),
        _ => false,
    }
}

/// Opens a markdown link when the link policy owns it.
pub(super) fn open_policy_link(scope: &Scope, links: &Links, url: &str, cx: &mut App) -> bool {
    let routed = match links {
        Links::Agent { .. } => agent_uses_policy_on(url, cfg!(windows) || !scope.id().is_local()),
        Links::Loose { .. } | Links::Repo { .. } => is_policy_link(url),
        Links::Forge { .. } => true,
    };
    if routed {
        super::super::open::open_link_in(scope, url, cx);
    }
    routed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_and_loose_route_file_drive_network_and_scheme_links_to_policy() {
        for url in [
            "file:///tmp/evil.command",
            "file:///tmp/notes.txt",
            "file://server/share/x",
            r"C:\evil.bat",
            "c:/notes.txt",
            r"\\server\share\x",
            r"/\server/share/x",
            "//server/share/x",
            r"\??\C:\x",
            "javascript:alert(1)",
            "mailto:a@example.invalid",
        ] {
            assert!(is_policy_link(url), "{url}");
        }
        for url in ["", "other.md", "../src/main.rs", "/LICENSE", "docs/a:b.md"] {
            assert!(!is_policy_link(url), "{url}");
        }
    }

    #[test]
    fn agent_routes_remote_bidi_and_non_file_schemes_to_policy_while_keeping_file_lines() {
        for url in [
            "javascript:alert(1)",
            "mailto:a@example.invalid",
            "mailto:",
            "ssh://host:22",
            "file://server/share/x",
            "file://server/share/x:10",
            "file://localhost//server/share/x",
            "file:///%2Fserver/share/x",
            "file:///%5Cserver/share/x",
            r"\\server\share\x",
            r"/\server/share/x",
            "//server/share/x",
            r"\??\C:\x",
            "file:///tmp/%E2%80%AEreport.pdf",
            "file:///tmp/%E2%80%AEreport.pdf:5",
            "/tmp/\u{202E}report.pdf",
            "docs/\u{202E}report.pdf",
            "README.md#L1\u{202E}",
            "file:///tmp/a%00b.pdf",
            "file:///tmp/%FF.pdf",
            "file:tmp/x",
        ] {
            assert!(agent_uses_policy(url), "{url:?}");
        }
        for url in [
            "",
            "Dockerfile:6",
            "README.md:10",
            "a%20b.txt:2",
            "docs/guide.md#L12",
            "../repo-outside.json",
            "group/web/shared.txt#L2",
            "file:///tmp/report.pdf",
            "file:///tmp/report.pdf#L4",
            "file:///tmp/report.pdf:5",
            "file://localhost/tmp/a.txt#L7",
            "/tmp/report.pdf",
        ] {
            assert!(!agent_uses_policy(url), "{url:?}");
        }
        assert_eq!(agent_uses_policy(r"C:\evil.bat"), !cfg!(windows));
        assert_eq!(agent_uses_policy("c:/notes.txt"), !cfg!(windows));
    }

    #[gpui_kit::test]
    fn remote_agent_links_allow_windows_drive_paths_while_local_policy_stays_host_os(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use std::sync::Arc;

        use detached_core::git::testutil::Sandbox;

        let Sandbox { dir: _dir, state } = Sandbox::new();
        cx.executor().allow_parking();
        cx.update(|cx| kernel::init(Arc::new(state), cx));
        let local = Scope::local("ws".into());
        let remote = Scope::remote("win".into(), "ws".into(), || {
            std::future::pending::<detached_core::error::Result<kernel::calls::Pipe>>()
        });
        let links = Links::Agent {
            folder: r"C:\work\app".into(),
            rev: None,
        };
        for url in [r"C:\work\app\src\main.rs:10", "c:/work/app/src/main.rs#L10"] {
            cx.update(|cx| {
                assert!(!open_policy_link(&remote, &links, url, cx), "{url}");
                assert_eq!(
                    open_policy_link(&local, &links, url, cx),
                    !cfg!(windows),
                    "{url}"
                );
            });
        }
        for refused in [
            "javascript:alert(1)",
            "file://server/share/x",
            r"\\server\share\x",
            "/tmp/\u{202E}report.pdf",
        ] {
            cx.update(|cx| {
                assert!(open_policy_link(&remote, &links, refused, cx), "{refused}");
            });
        }
    }
}
