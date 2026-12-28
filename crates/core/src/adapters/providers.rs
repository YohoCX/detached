use semver::Version;

use super::Config;
use crate::backend;
use crate::error::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Launch {
    Direct,
    AcpAdapter {
        name: &'static str,
        cli_var: &'static str,
    },
    AcpCli {
        args: &'static [&'static str],
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepoTrust {
    /// Skips untrusted repo settings and runs with user settings until trusted.
    IsolateUntrusted,
    /// Self-loads repo settings, so a chat runs only once the repo is trusted.
    RequireTrust,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeletePolicy {
    Remove,
    KeepExternal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FullMode {
    Wire(&'static str),
    CliFlag(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostToolMatch {
    None,
    InputServer,
    NamePrefix,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModeSpec {
    pub mode: backend::Mode,
    pub wire: &'static str,
    pub about: &'static str,
}

pub struct Provider {
    pub id: &'static str,
    pub name: &'static str,
    pub short_name: &'static str,
    pub launch: Launch,
    pub repo_trust: RepoTrust,
    pub delete: DeletePolicy,
    pub cli: &'static str,
    /// A floor; the catalog entry in use may raise it.
    pub min_cli: Version,
    /// Run in a terminal tab, the CLI's name first.
    pub login: &'static [&'static str],
    /// The vendor's installer as typed in a shell: Unix, then Windows.
    pub installer: [&'static str; 2],
    /// Passed from the app's env when set: the login, cloud and proxy variables the provider
    /// documents.
    pub env: &'static [&'static str],
    /// The files a session loads only once their items are trusted, as globs from a tree's root.
    pub trust: &'static [&'static str],
    pub modes: &'static [ModeSpec],
    pub full: FullMode,
    pub host_tool: HostToolMatch,
    /// Default API host probed on port 443 when no custom base URL env var is set.
    pub api_host: &'static str,
    /// Env vars whose URL overrides `api_host` for reachability probes.
    pub api_url_env: &'static [&'static str],
    /// Untrusted Council sandboxes deny the shared temp root rather than per-peer dirs.
    pub shared_sandbox_tmp: bool,
    /// Provider-specific copy when `repo_trust` is `IsolateUntrusted`.
    pub untrusted_note: Option<&'static str>,
    pub(crate) tool_kind: Option<fn(&str) -> Option<backend::ToolKind>>,
}

impl Provider {
    pub const fn backend(&self) -> backend::Name {
        match self.launch {
            Launch::Direct => backend::Name::Direct,
            Launch::AcpAdapter { .. } | Launch::AcpCli { .. } => backend::Name::Acp,
        }
    }

    pub const fn adapter(&self) -> Option<&'static str> {
        match self.launch {
            Launch::AcpAdapter { name, .. } => Some(name),
            Launch::Direct | Launch::AcpCli { .. } => None,
        }
    }

    pub const fn has_adapter(&self) -> bool {
        self.adapter().is_some()
    }

    /// The optional ACP adapter name when a provider also has a direct backend toggle.
    pub fn alt_adapter(&self) -> Option<&'static str> {
        if self.id == CODEX.id {
            self.adapter()
        } else {
            None
        }
    }

    pub const fn cli_var(&self) -> Option<&'static str> {
        match self.launch {
            Launch::AcpAdapter { cli_var, .. } => Some(cli_var),
            Launch::Direct | Launch::AcpCli { .. } => None,
        }
    }

    pub const fn full_flag(&self) -> Option<&'static str> {
        match self.full {
            FullMode::CliFlag(flag) => Some(flag),
            FullMode::Wire(_) => None,
        }
    }

    pub fn parse_mode(&self, s: &str) -> Option<backend::Mode> {
        backend::Mode::parse(s)
            .or_else(|| self.modes.iter().find(|m| m.wire == s).map(|m| m.mode))
            .or_else(|| {
                matches!(self.full, FullMode::Wire(w) if w == s).then_some(backend::Mode::Full)
            })
    }

    pub fn parse_tool_kind(&self, raw: &str) -> Option<backend::ToolKind> {
        self.tool_kind.and_then(|parse| parse(raw))
    }

    pub fn mode(&self, id: &str) -> Option<&'static ModeSpec> {
        let want = self.parse_mode(id)?;
        self.modes.iter().find(|m| m.mode == want)
    }

    /// The mode it works in when asked for `mode`: that one, else the nearest stricter one it has.
    /// Any agent never asks in a `trusted` repository.
    pub fn works_in(&self, mode: &str, trusted: bool) -> backend::Mode {
        use backend::Mode::{Ask, Auto, Edits, Full, Plan};
        let asked = self.parse_mode(mode).unwrap_or(Ask);
        let has =
            |m: &backend::Mode| self.modes.iter().any(|s| s.mode == *m) || (*m == Full && trusted);
        [Full, Auto, Edits, Plan, Ask]
            .into_iter()
            .skip_while(|m| *m != asked)
            .find(has)
            .unwrap_or(Ask)
    }

    pub fn wire_mode(&self, id: &str) -> Option<&'static str> {
        let want = self.parse_mode(id)?;
        if let Some(m) = self.modes.iter().find(|m| m.mode == want) {
            return Some(m.wire);
        }
        match (want, self.full) {
            (backend::Mode::Full, FullMode::Wire(wire)) => Some(wire),
            _ => None,
        }
    }

    pub fn canonical_mode(&self, wire: &str) -> String {
        self.parse_mode(wire)
            .map_or_else(|| wire.into(), |m| m.as_str().into())
    }

    pub fn untrusted_policy(&self) -> String {
        match self.untrusted_note {
            Some(note) => note.into(),
            None => format!(
                "{} loads them itself, so it runs here only once you trust them.",
                self.name
            ),
        }
    }

    pub fn out_of_extra_usage(&self) -> String {
        format!(
            "{} is out of extra usage: the plan's limit is reached, and what was paid for beyond it \
             has run out. Add more, or go on with `{}` in a terminal tab, which keeps to the plan.",
            self.name, self.cli
        )
    }
}

pub static CLAUDE: Provider = Provider {
    id: "claude",
    name: "Claude Agent",
    short_name: "Claude",
    launch: Launch::Direct,
    repo_trust: RepoTrust::IsolateUntrusted,
    delete: DeletePolicy::Remove,
    cli: "claude",
    min_cli: Version::new(2, 1, 322),
    login: &["claude", "/login"],
    installer: [
        "curl -fsSL https://claude.ai/install.sh | bash",
        "irm https://claude.ai/install.ps1 | iex",
    ],
    env: &[
        "CLAUDE_CONFIG_DIR",
        "CLAUDE_CODE_TMPDIR",
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_BASE_URL",
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_USE_VERTEX",
        "AWS_PROFILE",
        "AWS_REGION",
        "CLOUD_ML_REGION",
        "ANTHROPIC_VERTEX_PROJECT_ID",
        "CLAUDE_CODE_USE_FOUNDRY",
        "ANTHROPIC_FOUNDRY_RESOURCE",
        "ANTHROPIC_FOUNDRY_BASE_URL",
        "ANTHROPIC_FOUNDRY_API_KEY",
        "ANTHROPIC_FOUNDRY_AUTH_TOKEN",
        "HTTPS_PROXY",
        "NO_PROXY",
        "NODE_EXTRA_CA_CERTS",
    ],
    trust: &[
        ".claude/settings.json",
        ".claude/settings.local.json",
        ".claude/skills/*/SKILL.md",
        ".claude/commands/**",
        ".claude/agents/**",
        ".mcp.json",
    ],
    modes: &[
        ModeSpec {
            mode: backend::Mode::Auto,
            wire: "auto",
            about: "It allows or refuses each action by itself, and asks you when it can't tell",
        },
        ModeSpec {
            mode: backend::Mode::Edits,
            wire: "acceptEdits",
            about: "File edits run; other actions that need approval ask you",
        },
        ModeSpec {
            mode: backend::Mode::Plan,
            wire: "plan",
            about: "Explores and plans without changing files",
        },
        ModeSpec {
            mode: backend::Mode::Ask,
            wire: "default",
            about: "Anything that needs approval asks you",
        },
    ],
    full: FullMode::Wire("bypassPermissions"),
    host_tool: HostToolMatch::None,
    api_host: "api.anthropic.com",
    api_url_env: &["ANTHROPIC_BASE_URL", "ANTHROPIC_FOUNDRY_BASE_URL"],
    shared_sandbox_tmp: false,
    untrusted_note: Some(
        "Until you trust them, sessions here load only your own settings, so the repo's \
         CLAUDE.md and .claude are skipped too.",
    ),
    tool_kind: Some(crate::claude::tool::kind),
};

pub static CODEX: Provider = Provider {
    id: "codex",
    name: "Codex",
    short_name: "Codex",
    launch: Launch::AcpAdapter {
        name: "codex-acp",
        cli_var: "CODEX_PATH",
    },
    repo_trust: RepoTrust::RequireTrust,
    delete: DeletePolicy::KeepExternal,
    cli: "codex",
    min_cli: Version::new(0, 166, 0),
    login: &["codex", "login"],
    installer: [
        "curl -fsSL https://chatgpt.com/codex/install.sh | sh",
        "irm https://chatgpt.com/codex/install.ps1 | iex",
    ],
    env: &["CODEX_HOME"],
    trust: &[".codex/**", ".agents/skills/*/SKILL.md"],
    modes: &[
        ModeSpec {
            mode: backend::Mode::Auto,
            wire: "agent",
            about: "Edits the workspace; asks only for actions detected as potentially unsafe",
        },
        ModeSpec {
            mode: backend::Mode::Edits,
            wire: "workspace-write",
            about: "Edits the workspace; asks before writing outside it or using the network",
        },
        ModeSpec {
            mode: backend::Mode::Ask,
            wire: "read-only",
            about: "Asks before editing files or using the network",
        },
        ModeSpec {
            mode: backend::Mode::Full,
            wire: "agent-full-access",
            about: "Any file and the network, without asking",
        },
    ],
    full: FullMode::Wire("agent-full-access"),
    host_tool: HostToolMatch::InputServer,
    api_host: "api.openai.com",
    api_url_env: &["OPENAI_BASE_URL"],
    shared_sandbox_tmp: true,
    untrusted_note: None,
    tool_kind: None,
};

pub static ANTIGRAVITY: Provider = Provider {
    id: "antigravity",
    name: "Antigravity",
    short_name: "Antigravity",
    launch: Launch::AcpCli { args: &["acp"] },
    repo_trust: RepoTrust::RequireTrust,
    delete: DeletePolicy::KeepExternal,
    cli: "agy",
    min_cli: Version::new(1, 5, 0),
    login: &["agy", "acp", "--login"],
    installer: [
        "curl -fsSL https://antigravity.google/cli/install.sh | bash",
        "irm https://antigravity.google/cli/install.ps1 | iex",
    ],
    env: &[
        "GEMINI_API_KEY",
        "GOOGLE_API_KEY",
        "GOOGLE_CLOUD_PROJECT",
        "GOOGLE_APPLICATION_CREDENTIALS",
        "HTTPS_PROXY",
        "NO_PROXY",
    ],
    trust: &[".agents/**", ".agent/**", "_agents/**", "_agent/**"],
    modes: &[
        ModeSpec {
            mode: backend::Mode::Auto,
            wire: "auto",
            about: "Approves edits and safe commands; asks before irreversible actions",
        },
        ModeSpec {
            mode: backend::Mode::Edits,
            wire: "accept-edits",
            about: "File edits in the workspace run; other actions ask you",
        },
        ModeSpec {
            mode: backend::Mode::Plan,
            wire: "plan",
            about: "Explores and plans without changing files",
        },
        ModeSpec {
            mode: backend::Mode::Ask,
            wire: "default",
            about: "Asks before edits and commands, per your permission settings",
        },
    ],
    full: FullMode::CliFlag("--dangerously-skip-permissions"),
    host_tool: HostToolMatch::NamePrefix,
    api_host: "generativelanguage.googleapis.com",
    api_url_env: &["GOOGLE_GEMINI_BASE_URL"],
    shared_sandbox_tmp: false,
    untrusted_note: None,
    tool_kind: None,
};

pub static PROVIDERS: [&Provider; 3] = [&CLAUDE, &CODEX, &ANTIGRAVITY];
pub static QUOTA_PROVIDERS: [&Provider; 3] = [&CLAUDE, &ANTIGRAVITY, &CODEX];

pub(crate) fn parse_tool_kind(raw: &str) -> Option<backend::ToolKind> {
    PROVIDERS.into_iter().find_map(|p| p.parse_tool_kind(raw))
}

pub const fn default_provider() -> &'static Provider {
    &CLAUDE
}

impl Config {
    /// The provider of `id`, or why it cannot work.
    pub fn on(&self, id: &str) -> Result<&'static Provider> {
        let provider = PROVIDERS.into_iter().find(|p| p.id == id);
        let provider = provider.ok_or_else(|| Error::Other(format!("No provider {id}.")))?;
        match self.shows(provider) {
            true => Ok(provider),
            false => Err(Error::Other(format!(
                "{} is off in Settings › Installed agents.",
                provider.name
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{Mode, ToolKind};

    #[test]
    fn an_agent_without_a_mode_takes_the_nearest_stricter_one() {
        let order = [Mode::Full, Mode::Auto, Mode::Edits, Mode::Plan, Mode::Ask];
        let at = |mode: Mode| order.iter().position(|m| *m == mode);
        for (p, trusted) in PROVIDERS.into_iter().flat_map(|p| [(p, true), (p, false)]) {
            for asked in order {
                let takes = p.works_in(asked.as_str(), trusted);
                assert!(at(takes) >= at(asked), "{}: {asked:?} to {takes:?}", p.id);
                let never_asks = asked == Mode::Full && trusted;
                if never_asks || p.mode(asked.as_str()).is_some() {
                    assert_eq!(takes, asked, "{}", p.id);
                }
            }
        }
        assert_eq!(CODEX.works_in("plan", true), Mode::Ask);
        assert_eq!(CLAUDE.works_in("full", false), Mode::Auto);
        assert_eq!(ANTIGRAVITY.works_in("full", false), Mode::Auto);
    }

    #[test]
    fn provider_wire_modes_and_tool_kinds_stay_on_providers() {
        for wire in [
            "agent",
            "acceptEdits",
            "accept-edits",
            "workspace-write",
            "default",
            "read-only",
            "bypassPermissions",
            "agent-full-access",
        ] {
            assert_eq!(Mode::parse(wire), None, "{wire}");
        }
        assert_eq!(CLAUDE.parse_mode("acceptEdits"), Some(Mode::Edits));
        assert_eq!(CLAUDE.parse_mode("default"), Some(Mode::Ask));
        assert_eq!(CLAUDE.parse_mode("bypassPermissions"), Some(Mode::Full));
        assert_eq!(CODEX.parse_mode("agent"), Some(Mode::Auto));
        assert_eq!(CODEX.parse_mode("workspace-write"), Some(Mode::Edits));
        assert_eq!(CODEX.parse_mode("read-only"), Some(Mode::Ask));
        assert_eq!(CODEX.parse_mode("agent-full-access"), Some(Mode::Full));
        assert_eq!(ANTIGRAVITY.parse_mode("accept-edits"), Some(Mode::Edits));
        assert_eq!(ANTIGRAVITY.parse_mode("default"), Some(Mode::Ask));
        assert_eq!(CLAUDE.parse_mode("workspace-write"), None);
        assert_eq!(CLAUDE.parse_tool_kind("Bash"), Some(ToolKind::Execute));
        assert_eq!(CODEX.parse_tool_kind("Bash"), None);
    }
}
