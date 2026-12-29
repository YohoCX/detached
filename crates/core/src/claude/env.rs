//! What the CLI's process has in its environment.

use std::ffi::OsString;

use crate::backend::Spec;
use crate::proc;
use crate::state::AppState;

const CONNECTORS: &str = "ENABLE_CLAUDEAI_MCP_SERVERS";
/// The names that hold a Windows path, which `WSLENV` translates for the distro.
const PATHS: &[&str] = &[
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_CODE_TMPDIR",
    "NODE_EXTRA_CA_CERTS",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
];

/// The CLI's env: the allowlist and the manifest's names; a distro gets the manifest's and the
/// network's alone, through `WSLENV`, and wsl.exe speaks UTF-8 instead of UTF-16.
pub(super) fn env(core: &AppState, spec: &Spec) -> Vec<(String, OsString)> {
    let p = spec.provider;
    let mut vars = proc::env(p.env, proc::parent(&core.env()));
    if spec.local_git {
        vars.push((crate::git::ALLOW_PROTOCOL.into(), OsString::new()));
    }
    spec.mark(&mut vars);
    if let Some(tmp) = spec.sandbox.as_ref().and_then(|s| s.tmp.clone()) {
        vars.retain(|(k, _)| k != "CLAUDE_CODE_TMPDIR");
        vars.push(("CLAUDE_CODE_TMPDIR".into(), tmp.into()));
    }
    // The account's claude.ai connectors are MCP servers too.
    vars.push((CONNECTORS.into(), "false".into()));
    const ADDITIONAL_INSTRUCTIONS: &str = "CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD";
    if !spec.extra_dirs.is_empty() {
        vars.retain(|(k, _)| k != ADDITIONAL_INSTRUCTIONS);
        vars.push((ADDITIONAL_INSTRUCTIONS.into(), "1".into()));
    }
    const SHORT_CACHE: &str = "FORCE_PROMPT_CACHING_5M";
    if spec.council {
        // Its turns follow each other at once, and an hour of cache costs more to write.
        vars.push((SHORT_CACHE.into(), "1".into()));
    }
    if spec.wsl.is_some() {
        let own = [CONNECTORS, ADDITIONAL_INSTRUCTIONS, SHORT_CACHE];
        let names = vars
            .iter()
            .filter(|(k, _)| (p.env.iter().chain(proc::NETWORK).chain(&own)).any(|n| n == k));
        let flag = |k: &str| if PATHS.contains(&k) { "up" } else { "u" };
        let names: Vec<String> = names.map(|(k, _)| format!("{k}/{}", flag(k))).collect();
        vars.push(("WSLENV".into(), names.join(":").into()));
        vars.push(("WSL_UTF8".into(), "1".into()));
    }
    vars
}
