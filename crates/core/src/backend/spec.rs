//! What a session is asked to be when it opens.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use super::{Kind, Mode, Tools};
use crate::adapters::Provider;
use crate::asks::Guard;
use crate::chat_settings::SecondOpinion;
use crate::error::Result;
use crate::skills::Skill;
use crate::state::AppState;

pub const SESSION_CHAT_INSTRUCTIONS: &str = "Use this folder as scratch for this chat. You conduct: you decide, dispatch and check; workers read, change and test code. Start with the owner's current request and read detached_read { playbook(name: \"conductor\") } once; recipes are in { playbook(name: \"cookbook\") }. In Auto or Full routine work never asks: finish it. Ask, Edits and Plan keep the owner's confirmations, and a short list of dangerous acts asks the owner in every mode. Run servers and long builds with `proc`, not in your own shell. Put the mission's work on its list with `track`: Detached starts a worker for each task that is ready, and no plan needs an approval. Ask only for what the repos, tracker and docs do not answer, and decide the rest yourself. Keep your context small: read only what you act on. End a turn only when the work is done, you wait for a report, or you are blocked; never with an offer to continue.";

/// What an isolated session may not read or write, and its own temp dir.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sandbox {
    pub deny_read: Vec<PathBuf>,
    /// Besides its cwd, which it never writes.
    pub deny_write: Vec<PathBuf>,
    pub tmp: Option<PathBuf>,
}

/// The provider, model and effort an agent asks for a worker or plan; what it leaves out comes
/// from its own chat.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentChoice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

impl AgentChoice {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnowledgeRoot {
    pub name: String,
    pub path: String,
}

/// What a session wants, never how a protocol says it.
#[derive(Clone)]
pub struct Spec {
    pub provider: &'static Provider,
    /// The working directory of the conversation.
    pub repo: String,
    pub session_chat: bool,
    /// When a session chat has its work reviewed.
    pub second_opinion: SecondOpinion,
    pub extra_dirs: Vec<String>,
    pub session_repos: Vec<(String, String)>,
    pub knowledge: Vec<KnowledgeRoot>,
    pub kind: Kind,
    /// Whether the repo's trust items are trusted; the kernel sets it at each open.
    pub trusted: bool,
    pub mode: String,
    /// Runs Git without transports in this session's shell.
    pub local_git: bool,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Ignore unavailable choices in a new chat's preset.
    pub validate_choices: bool,
    pub open_deadline: Option<Instant>,
    pub temporary_dir: Option<Arc<tempfile::TempDir>>,
    /// Gives this session its own process and stays held until it has exited.
    pub exit_guard: Option<crate::proc::ExitGuard>,
    pub tools: Option<Tools>,
    /// The folder list's skills, of which a backend passes those that load and its agent does not
    /// read itself.
    pub skills: Vec<Skill>,
    /// The WSL distro the agent runs in; None runs it on this machine.
    pub wsl: Option<String>,
    /// Tells the acts that ask in every mode.
    pub guard: Option<Arc<Guard>>,
    /// The sandbox: an untrusted participant runs in one always, a verifier where the probe passed.
    pub sandbox: Option<Sandbox>,
}

impl Spec {
    /// A chat-like session in the provider's asking mode.
    pub fn new(provider: &'static Provider, repo: &str, kind: Kind) -> Spec {
        Spec {
            provider,
            repo: repo.into(),
            session_chat: false,
            second_opinion: SecondOpinion::Off,
            extra_dirs: vec![],
            session_repos: vec![],
            knowledge: vec![],
            kind,
            trusted: false,
            mode: Mode::Ask.as_str().into(),
            local_git: false,
            model: None,
            effort: None,
            validate_choices: false,
            open_deadline: None,
            temporary_dir: None,
            exit_guard: None,
            tools: None,
            skills: vec![],
            wsl: None,
            guard: None,
            sandbox: None,
        }
    }

    /// Marks what the agent starts as made by its mission.
    pub fn mark(&self, env: &mut Vec<(String, OsString)>) {
        if let Some(guard) = &self.guard {
            let (name, value) = guard.mark();
            env.push((name, value.into()));
        }
    }

    fn uses_agent_temp(&self) -> bool {
        self.trusted
            && self.kind == Kind::Chat
            && self.sandbox.is_none()
            && self.temporary_dir.is_none()
            && self.wsl.is_none()
    }

    pub fn instructions(&self) -> Option<String> {
        let mut parts = Vec::new();
        if self.session_chat {
            parts.push(SESSION_CHAT_INSTRUCTIONS.into());
            parts.extend(self.second_opinion.brief().map(String::from));
        }
        if !self.session_repos.is_empty() {
            let mut repos = String::from(
                "Session repositories (choose the ones you need; use detached_read for git status, diffs, and branches):",
            );
            for (name, path) in &self.session_repos {
                repos.push_str(&format!("\n- {name} ({path})"));
            }
            parts.push(repos);
        }
        if self.uses_agent_temp() {
            parts.push("Use TMPDIR for temporary files created by your commands.".into());
        }
        for k in &self.knowledge {
            parts.push(format!(
                "Knowledge base, read only: {} — {}",
                k.name, k.path
            ));
        }
        (!parts.is_empty()).then(|| parts.join("\n"))
    }

    /// Ordinary trusted local agents own their process scratch. Probes and sandboxed runs retain
    /// their supplied directories.
    pub fn agent_temp(
        &self,
        core: &AppState,
        env: &mut Vec<(String, OsString)>,
        claude: bool,
    ) -> Result<Option<crate::proc::AgentTemp>> {
        if !self.uses_agent_temp() {
            return Ok(None);
        }
        let mode = self.provider.parse_mode(&self.mode);
        crate::proc::toolchains(core, env, mode == Some(Mode::Full));
        let mut temp = crate::proc::AgentTemp::new(&core.data_dir, env, claude)?;
        if mode == Some(Mode::Auto) && !env.iter().any(|(key, _)| key == "GRADLE_USER_HOME") {
            let dirs: Vec<_> = if self.session_chat {
                self.extra_dirs.iter().map(String::as_str).collect()
            } else {
                vec![self.repo.as_str()]
            };
            if let Some(home) = crate::proc::scoped_gradle(core, &dirs)? {
                env.push(("GRADLE_USER_HOME".into(), home.clone().into()));
                temp.gradle_home = Some(home);
            }
        }
        Ok(Some(temp))
    }
}
