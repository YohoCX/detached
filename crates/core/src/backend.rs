//! The seam between a session and the protocol its provider speaks: one trait and a session's
//! types, in a session's terms. No flag, field or frame of a protocol is named here.

use std::collections::BTreeMap;
use std::hash::{BuildHasher, RandomState};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::adapters::Provider;
use crate::error::{Error, Result};
use crate::skills::Skill;
use crate::state::AppState;

/// A provider's selectable backend.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Name {
    Acp,
    Direct,
    Codex,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Auto,
    Edits,
    Plan,
    Ask,
    Full,
}

impl Mode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Mode::Auto => "auto",
            Mode::Edits => "edits",
            Mode::Plan => "plan",
            Mode::Ask => "ask",
            Mode::Full => "full",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Mode::Auto => "Auto",
            Mode::Edits => "Edits",
            Mode::Plan => "Plan",
            Mode::Ask => "Manual",
            Mode::Full => "Full access",
        }
    }

    /// Accepts canonical ids and legacy provider wire ids saved before unification.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "auto" | "agent" => Some(Mode::Auto),
            "edits" | "acceptEdits" | "accept-edits" | "workspace-write" => Some(Mode::Edits),
            "plan" => Some(Mode::Plan),
            "ask" | "default" | "read-only" => Some(Mode::Ask),
            "full" | "bypassPermissions" | "agent-full-access" => Some(Mode::Full),
            _ => None,
        }
    }
}

pub fn effort_label(effort: &str) -> String {
    match effort {
        "minimal" => "Minimal".into(),
        "low" => "Low".into(),
        "medium" => "Medium".into(),
        "high" => "High".into(),
        "xhigh" => "Extra".into(),
        "max" => "Max".into(),
        other => {
            let mut chars = other.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().to_string() + chars.as_str()
            })
        }
    }
}

pub fn tool_label(kind: &str) -> &str {
    match kind {
        "execute" | "Bash" => "Run",
        "read" | "Read" => "Read",
        "edit" | "Edit" | "MultiEdit" => "Edit",
        "Write" => "Write",
        "delete" => "Delete",
        "move" => "Move",
        "search" | "Grep" | "Glob" | "WebSearch" => "Search",
        "fetch" | "WebFetch" => "Fetch",
        "think" => "Think",
        "plan" => "Plan",
        "other" => "Tool",
        other => other,
    }
}

/// Claude's backend: the user's own `claude`, one per session.
pub fn direct() -> &'static dyn Backend {
    crate::claude::backend()
}

/// Codex's direct backend on the user's CLI.
pub fn codex() -> &'static dyn Backend {
    crate::codex::backend()
}

pub mod codex_isolation {
    pub use crate::codex::isolation::{codex_home, isolate};
}

pub fn probe_dir() -> Result<tempfile::TempDir> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Ok(tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()?)
    }
    #[cfg(not(unix))]
    Ok(tempfile::tempdir()?)
}

/// A backend: it opens sessions, each with its one stream of events.
pub trait Backend: Send + Sync {
    fn caps(&self) -> Caps {
        Caps::default()
    }
    fn caps_for(&self, _provider: &Provider) -> Caps {
        self.caps()
    }
    /// Opens a new session; its events go to `events`, `Opened` first.
    fn open(&self, core: &AppState, spec: &Spec, events: Events) -> Result<Box<dyn Session>>;
    /// Opens the past session `id`; its history comes as the updates after `Opened`.
    fn resume(
        &self,
        core: &AppState,
        spec: &Spec,
        id: &str,
        events: Events,
    ) -> Result<Box<dyn Session>>;
    /// The past sessions in the spec's folder, newest first.
    fn past(&self, _core: &AppState, _spec: &Spec) -> Result<Vec<Past>> {
        Err(Error::Other("This agent lists no past sessions.".into()))
    }
    fn archive_past(
        &self,
        core: &AppState,
        provider: &'static Provider,
        folders: &[String],
    ) -> History {
        let mut history = History::default();
        for folder in folders {
            match self.past(core, &Spec::new(provider, folder, Kind::Chat)) {
                Ok(chats) => history.chats.extend(chats.into_iter().map(|mut chat| {
                    chat.cwd = Some(folder.clone());
                    chat
                })),
                Err(error) => history.errors.push(format!("{folder}: {error}")),
            }
        }
        history
    }
    fn transcript(&self, _core: &AppState, _spec: &Spec, _id: &str) -> Result<Vec<Update>> {
        Err(Error::Other(
            "This agent cannot read a past transcript.".into(),
        ))
    }
    /// Removes the past session `id`.
    fn delete(&self, _core: &AppState, _spec: &Spec, _id: &str) -> Result<()> {
        Err(Error::Other("This agent deletes no past sessions.".into()))
    }
    /// Whether an untrusted participant's shell runs sandboxed in the distro `wsl`, or here: its
    /// write to its own folder is denied. `Probe::Failed` says what the agent did instead.
    fn probe(&self, _core: &AppState, _wsl: Option<&str>) -> Result<Probe> {
        Err(Error::Other("This agent has no sandbox probe.".into()))
    }

    fn reprobe(&self, core: &AppState, wsl: Option<&str>) -> Result<Probe> {
        self.probe(core, wsl)
    }
}

/// 256 bits from std's randomly keyed hasher, as hex.
pub fn random() -> String {
    (0..4u8)
        .map(|i| format!("{:016x}", RandomState::new().hash_one(i)))
        .collect()
}

/// The probe's answer: passed, or what the agent said instead.
#[derive(Clone, Debug, PartialEq)]
pub enum Probe {
    Passed,
    Failed(String),
}

/// A session open on its backend; dropped, it closes there and `Closed` follows.
pub trait Session: Send {
    fn process_tree(&self) -> Option<crate::os::ProcessTree>;

    /// Sends a prompt; its end comes as `Event::Ended`, after the turn's updates. An image the
    /// agent takes none of is refused.
    fn prompt(&self, prompt: &Prompt) -> Result<()>;
    fn prompt_in_mode(&self, prompt: &Prompt, _mode: Mode) -> Result<()> {
        self.prompt(prompt)
    }
    /// Offers another user message to the active turn. A true result transfers
    /// ownership of the acknowledgment. False or an error leaves delivery to the caller.
    fn steer(&self, _prompt: &Prompt, _ack: SteerAck) -> Result<bool> {
        Ok(false)
    }
    /// Ends the running turn and its foreground command.
    fn cancel(&self);
    /// Switches the model, effort or mode; a model the agent does not offer is refused.
    fn set(&self, setting: Setting) -> Result<()> {
        self.set_with_ack(setting, None)
    }
    /// Reports the result of this request, including whether it set the requested value.
    fn set_with_ack(&self, setting: Setting, ack: Option<SettingAck>) -> Result<()>;
    /// Releases a timed-out acknowledged setting so later requests can proceed.
    fn abandon_setting_ack(&self) {}
    /// Stops a running task.
    fn stop_task(&self, id: &str);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SteerOutcome {
    Accepted,
    Rejected,
    /// The connection could not confirm the outcome of a sent message.
    Unknown,
}

pub type SteerAck = Box<dyn FnOnce(SteerOutcome) + Send>;

pub type SettingAck = Box<dyn FnOnce(std::result::Result<(), String>) + Send>;

/// A prompt: its text and what goes with it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Prompt {
    pub text: String,
    pub parts: Vec<Part>,
    /// The parts' chips as the chat numbered them; the agent gets each name before its part.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chips: Vec<Chip>,
}

impl From<&str> for Prompt {
    fn from(text: &str) -> Self {
        text.to_string().into()
    }
}

impl From<String> for Prompt {
    fn from(text: String) -> Self {
        Prompt {
            text,
            ..Prompt::default()
        }
    }
}

impl Prompt {
    pub fn chips(&self) -> Vec<Chip> {
        match self.chips.is_empty() {
            true => self.parts.iter().map(Part::chip).collect(),
            false => self.chips.clone(),
        }
    }

    /// The name the agent gets before part `i`, as a text of its own.
    pub fn label(&self, i: usize) -> Option<String> {
        self.chips.get(i).map(|c| format!("[{}]", c.name))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Part {
    Image {
        mime: String,
        #[serde(with = "image_bytes")]
        data: Vec<u8>,
    },
    /// A file by its path: with its text when it goes in whole, without when it goes as a link.
    File { path: PathBuf, text: Option<String> },
}

mod image_bytes {
    use super::{Engine as _, STANDARD};
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        STANDARD
            .decode(String::deserialize(deserializer)?)
            .map_err(D::Error::custom)
    }

    #[test]
    fn prompt_images_round_trip_as_base64() {
        let prompt = super::Prompt {
            text: "Describe the image".into(),
            parts: vec![super::Part::Image {
                mime: "image/png".into(),
                data: vec![0, 127, 255],
            }],
            ..Default::default()
        };
        let wire = serde_json::to_string(&prompt).unwrap();
        assert!(wire.contains(r#""data":"AH//""#));
        assert_eq!(
            serde_json::from_str::<super::Prompt>(&wire).unwrap(),
            prompt
        );
    }
}

/// What a prompt part leaves in the transcript: a name and how it went.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chip {
    pub name: String,
    pub kind: ChipKind,
    /// The copy kept in the chat's folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum ChipKind {
    Image,
    /// A file whose text went in.
    Text,
    /// A file that went by its path.
    Link,
}

pub fn base64(data: &[u8]) -> String {
    STANDARD.encode(data)
}

impl Chip {
    pub fn image(mime: &str) -> Chip {
        Chip {
            name: format!("image.{}", mime.rsplit('/').next().unwrap_or_default()),
            kind: ChipKind::Image,
            saved: None,
        }
    }

    /// The chat's name for its `n`th attachment: `Image n` or `File n · name`.
    pub fn numbered(&self, n: usize) -> String {
        match self.kind {
            ChipKind::Image => format!("Image {n}"),
            _ => format!("File {n} · {}", self.name),
        }
    }

    /// The chip under the name a `Prompt::label` gave it, when there was one.
    pub fn named(self, label: Option<String>) -> Chip {
        match label {
            Some(name) => Chip { name, ..self },
            None => self,
        }
    }

    /// The name inside a `Prompt::label`'s text.
    pub fn label_of(text: &str) -> Option<String> {
        let name = text.strip_prefix('[')?.strip_suffix(']')?;
        let n = name.strip_prefix("Image ").or_else(|| {
            let (n, _) = name.strip_prefix("File ")?.split_once(" · ")?;
            Some(n)
        })?;
        n.parse::<usize>().ok().map(|_| name.into())
    }
}

/// A path's file name, or the path when it has none.
pub fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

impl Part {
    pub fn chip(&self) -> Chip {
        match self {
            Part::Image { mime, .. } => Chip::image(mime),
            Part::File { path, text } => Chip {
                name: file_name(path),
                kind: if text.is_some() {
                    ChipKind::Text
                } else {
                    ChipKind::Link
                },
                saved: None,
            },
        }
    }

    /// The chip of a text `as_text` made, when it is exactly one.
    pub fn chip_of_text(text: &str) -> Option<Chip> {
        let chip = |path: &str, kind| {
            let name = file_name(Path::new(path));
            Some(Chip {
                name,
                kind,
                saved: None,
            })
        };
        if let Some(path) = text
            .strip_prefix("The file ")
            .and_then(|t| t.strip_suffix(" is attached by its path; read it when needed."))
        {
            return chip(path, ChipKind::Link);
        }
        let (path, _) = text
            .strip_prefix("File ")?
            .strip_suffix("\n```")?
            .split_once(":\n```\n")?;
        chip(path, ChipKind::Text)
    }

    /// What goes to an agent that has no block for the part; an image has none.
    pub fn as_text(&self) -> Option<String> {
        let Part::File { path, text } = self else {
            return None;
        };
        let path = path.display();
        Some(match text {
            Some(t) => format!("File {path}:\n```\n{t}\n```"),
            None => format!("The file {path} is attached by its path; read it when needed."),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Setting {
    Model(String),
    Effort(String),
    Mode(String),
}

/// The host's tools: an MCP request in, its response out.
pub type Tools = Arc<dyn Fn(Value) -> Value + Send + Sync>;

thread_local!(static END: std::cell::RefCell<Option<Arc<std::sync::atomic::AtomicBool>>> = const { std::cell::RefCell::new(None) });

/// Runs a tool call that a backend ends by setting `end`; the call sees it through `call_ended`.
pub fn with_end<R>(end: &Arc<std::sync::atomic::AtomicBool>, f: impl FnOnce() -> R) -> R {
    END.with(|e| *e.borrow_mut() = Some(end.clone()));
    f()
}

/// Whether the agent that made the running tool call is gone, so a call that waits can stop.
pub fn call_ended() -> bool {
    END.with(|e| {
        e.borrow()
            .as_ref()
            .is_some_and(|f| f.load(std::sync::atomic::Ordering::SeqCst))
    })
}

/// A session's stream: called in the order the agent sent each event, from a backend's thread.
pub type Events = Box<dyn FnMut(Event) + Send>;

/// The optional pieces a backend has, and the trust paths it blocks mid-turn.
#[derive(Clone, Debug, Default)]
pub struct Caps {
    pub limits: bool,
    pub stop_task: bool,
    pub steer: bool,
    pub blocks: &'static [&'static str],
}

/// What a session may load of the repo's and the user's settings; every kind has the host's MCP
/// server alone.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Kind {
    /// The chat, and a trusted subject's finders: the repo's settings once trusted.
    Chat,
    /// A trusted subject's verifier: the user's settings.
    Verifier,
    /// An untrusted subject's participant: no settings.
    Untrusted,
    /// One text turn in an empty directory.
    Draft,
}

pub const SESSION_CHAT_INSTRUCTIONS: &str = "Use this folder as scratch for this chat. You conduct: you decide, dispatch and check; workers read, change and test code. Start with the owner's current request and read detached_read { playbook(name: \"conductor\") } once; recipes are in { playbook(name: \"cookbook\") }. Auto or Full skips eligible action confirmations; Ask, Edits and Plan keep them. The owner approves the mission scope once, in every mode; after that, launch what it covers instead of proposing it. Ask only for what the repos, tracker and docs do not answer, and decide the rest yourself. Keep your context small: read only what you act on. End a turn only when the work is done, you wait for a report, or you are blocked; never with an offer to continue.";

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
            sandbox: None,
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
        env: &mut Vec<(String, std::ffi::OsString)>,
        claude: bool,
    ) -> Result<Option<crate::proc::AgentTemp>> {
        if !self.uses_agent_temp() {
            return Ok(None);
        }
        let mode = Mode::parse(&self.mode);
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

pub enum Event {
    Opened(Opened),
    Update(Update),
    Ask(Box<Ask>, Reply),
    /// A prompt's answer: the turn ended.
    Ended(std::result::Result<Turn, Failure>, TurnConfig),
    /// Closed, also by an exit the backend asked for: nothing more comes.
    Closed,
    /// The agent's process exited on its own: nothing more comes.
    Exited(Exit),
}

#[derive(Clone, Debug, Default)]
pub struct Opened {
    pub id: String,
    /// The agent's.
    pub version: String,
    pub config: Vec<Config>,
    /// What the user should know of this open, such as a CLI with known problems.
    pub note: Option<String>,
    pub models: Vec<Model>,
    /// None when the agent has yet to report commands.
    pub commands: Option<Vec<SlashCommand>>,
    pub account: Option<Account>,
    /// A resume whose history could not be read: it goes on without it.
    pub unread: bool,
    /// Whether the agent takes images in a prompt.
    pub images: bool,
}

/// Who the session runs as and what it draws from: "Claude Max", "Anthropic API", "Amazon Bedrock".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Account {
    pub plan: String,
    pub email: Option<String>,
}

/// A select config option and its current value: `mode`, `model`, `effort`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub id: String,
    pub value: String,
    pub values: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Update {
    /// User text, text and a thought come in chunks, each going on with the last item of its kind.
    User(String),
    /// What the last user message carried, as chips.
    Attached(Vec<Chip>),
    Text(String),
    Thought(String),
    /// A message ended: the next chunk starts a new item.
    Break,
    PastTurn(TurnConfig),
    /// The agent began a turn nobody prompted, as on a task notification; `Ended` closes it.
    TurnBegan,
    /// A tool call, or what changed of one, by `id`.
    Tool(Box<Tool>),
    /// Context fill by part, and the turn's cost in USD when known.
    Usage {
        used: u64,
        size: u64,
        cost: Option<f64>,
        parts: Vec<ContextPart>,
    },
    ActualModel(String),
    /// Final usage, including results that end in an error.
    TurnUsage {
        tokens: Option<(u64, u64)>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_read: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_write: Option<u64>,
        cost: Option<f64>,
    },
    Config(Vec<Config>),
    Mode(String),
    Commands(Vec<SlashCommand>),
    /// The tasks running now.
    Tasks(Vec<Task>),
    Limits {
        windows: Vec<Limit>,
        before_turn: bool,
    },
    /// The agent lacks this piece: it is gone for the session.
    Lacks(Piece),
    /// The agent saw its project config change: the host rechecks the tree's trust now.
    Trust,
    /// The agent refused a switch: what it said. The session keeps what it had.
    Refused(String),
    /// A line for the chat: something the host could not do; nothing else changed.
    Note(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Piece {
    Context,
    Limits,
    StopTask,
    Effort,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Tool {
    pub id: String,
    pub title: Option<String>,
    pub kind: Option<String>,
    /// `pending`, `in_progress`, `completed`, `failed` or `denied`, with the reason as its output.
    pub status: Option<String>,
    /// Shown, never read by the host.
    pub input: Option<Value>,
    pub output: Option<Value>,
    /// An edit's lines added and removed.
    pub lines: Option<(usize, usize)>,
}

/// The end of a tool call's output the feed keeps.
pub const TOOL_OUTPUT: usize = 64 * 1024;

/// The last `TOOL_OUTPUT` bytes of `s`, starting on a UTF-8 char boundary.
pub fn output_tail(s: &str) -> &str {
    if s.len() <= TOOL_OUTPUT {
        s
    } else {
        &s[s.ceil_char_boundary(s.len() - TOOL_OUTPUT)..]
    }
}

/// Appends `extra` to `buf` in place, keeping only the last `TOOL_OUTPUT` bytes.
fn push_output_tail(buf: &mut String, extra: &str) {
    if extra.len() >= TOOL_OUTPUT {
        buf.clear();
        buf.push_str(output_tail(extra));
        return;
    }
    buf.push_str(extra);
    if buf.len() > TOOL_OUTPUT {
        let cut = buf.ceil_char_boundary(buf.len() - TOOL_OUTPUT);
        buf.drain(..cut);
    }
}

impl Tool {
    pub fn output_text(&self) -> String {
        match &self.output {
            Some(Value::String(s)) => s.clone(),
            Some(v) => v.to_string(),
            None => String::new(),
        }
    }

    pub fn append_output(&mut self, delta: &str) {
        if let Some(Value::String(s)) = &mut self.output {
            push_output_tail(s, delta);
        } else {
            let mut s = self.output_text();
            push_output_tail(&mut s, delta);
            self.output = Some(Value::String(s));
        }
    }

    pub fn update(&mut self, tool: Self) {
        self.title = tool.title.or(self.title.take());
        self.kind = tool.kind.or(self.kind.take());
        self.status = tool.status.or(self.status.take());
        self.input = tool.input.or(self.input.take());
        self.output = tool.output.or(self.output.take());
        self.lines = tool.lines.or(self.lines.take());
    }
}

/// A permission request.
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub tool: Tool,
    /// What an "Always" rule matches, built by the backend from the whole call; None takes no rule.
    pub key: Option<String>,
    /// What an "Always" answer would allow, for the card; None when `key` is None.
    pub always: Option<String>,
    /// The options' names.
    pub options: Vec<String>,
    /// Questions for the user, answered by `Answer::Answers`.
    pub questions: Vec<Question>,
}

/// The host's answer: "Always" stays a host rule, so the agent hears `Allow`.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Allow,
    Reject,
    Cancel,
    /// Each question's picked labels.
    Answers(BTreeMap<String, String>),
}

/// Answers an ask once; dropped, it answers `Cancel`.
pub struct Reply(Option<Box<dyn FnOnce(Answer) + Send>>);

impl Reply {
    pub fn new(f: impl FnOnce(Answer) + Send + 'static) -> Reply {
        Reply(Some(Box::new(f)))
    }

    pub fn send(mut self, answer: Answer) {
        if let Some(f) = self.0.take() {
            f(answer);
        }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        if let Some(f) = self.0.take() {
            f(Answer::Cancel);
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Model {
    pub value: String,
    pub resolved: Option<String>,
    pub label: String,
    pub auto: bool,
    pub efforts: Vec<String>,
}

impl Model {
    pub fn matches(&self, id: &str) -> bool {
        self.value == id || self.resolved.as_deref() == Some(id)
    }

    pub fn find<'a>(models: &'a [Self], id: &str) -> Option<&'a Self> {
        models
            .iter()
            .filter(|m| m.matches(id))
            .min_by_key(|m| (m.value != id, m.value == "default"))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Question {
    pub question: String,
    pub header: String,
    pub multi: bool,
    pub options: Vec<Choice>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub label: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SlashCommand {
    pub name: String,
    pub description: String,
    pub hint: String,
}

/// A plan limit's window, as `/usage` shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Limit {
    /// "5h", "Week", or a model's weekly window by its name.
    pub name: String,
    /// Percent of the window used.
    pub used: f64,
    /// Milliseconds since the epoch.
    pub resets: Option<u64>,
    /// Milliseconds since the epoch when the provider reported this window.
    pub read_at: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextPart {
    pub name: String,
    pub tokens: u64,
}

#[derive(Default, Serialize, Deserialize)]
pub struct History {
    pub chats: Vec<Past>,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Past {
    pub id: String,
    pub title: String,
    /// Milliseconds since the epoch.
    pub modified: u64,
    pub cwd: Option<String>,
    /// "archived" once archived.
    pub tag: Option<String>,
    pub model: Option<String>,
    /// The provider's id, which a resume takes.
    pub provider: String,
    /// Set only for chats Detached can prove it created.
    pub owned: bool,
}

impl Past {
    pub fn archived(&self) -> bool {
        self.tag.as_deref() == Some("archived")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    EndTurn,
    MaxTokens,
    MaxTurnRequests,
    Refusal,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Turn {
    pub stop: StopReason,
    /// Input and output tokens, when the agent says.
    pub tokens: Option<(u64, u64)>,
    pub cache_read: Option<u64>,
    pub cache_write: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TurnConfig {
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// A turn that failed: what the agent said, and the cause where the host acts on it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Failure {
    pub text: String,
    pub cause: Option<Cause>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Cause {
    UsageLimitExceeded,
    OutOfExtraUsage,
    /// The rejected window's reset in milliseconds since the epoch.
    RateLimited {
        resets: u64,
    },
    /// The provider's API was overloaded, failed on its side, timed out or was unreachable: a retry can work.
    Transient,
}

/// Whether an API failure passes: its HTTP status and error type where the agent gives them,
/// else its text. A status or type that is not transient decides alone.
pub fn transient(status: Option<u64>, kind: Option<&str>, text: &str) -> bool {
    match (status, kind) {
        (Some(s), _) => s == 408 || (500..600).contains(&s) && s != 501,
        (_, Some(k)) => matches!(k, "overloaded_error" | "api_error" | "timeout_error"),
        _ => {
            let t = text.to_lowercase();
            [
                "overloaded",
                "connection error",
                "unable to connect",
                "request timed out",
            ]
            .iter()
            .chain(&[
                "stream idle timeout",
                "etimedout",
                "econnreset",
                "internal server error",
            ])
            .any(|p| t.contains(p))
                || t.contains("api error: 5") && !t.contains("api error: 501")
        }
    }
}

/// Whether an API failure text reports a rate or quota limit.
pub fn quota_limited(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    [
        "rate limit",
        "rate_limit",
        "usage limit",
        "resource_exhausted",
        "quota exceeded",
        "quota_exceeded",
        "429",
    ]
    .iter()
    .any(|part| t.contains(part))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Exit {
    pub code: Option<i32>,
    /// The end of its stderr.
    pub stderr: String,
}

#[cfg(test)]
mod tests {
    use super::{quota_limited, transient};

    #[test]
    fn a_status_or_type_decides_before_the_text() {
        assert!(transient(Some(529), None, ""));
        assert!(transient(Some(408), Some("invalid_request_error"), ""));
        assert!(!transient(
            Some(401),
            Some("overloaded_error"),
            "Overloaded"
        ));
        assert!(!transient(Some(501), None, "API Error: 501"));
        assert!(transient(None, Some("overloaded_error"), ""));
        assert!(!transient(
            None,
            Some("authentication_error"),
            "connection error"
        ));
        assert!(transient(
            None,
            None,
            "API Error: 500 Internal server error"
        ));
        assert!(transient(None, None, "API Error: Connection error."));
        assert!(!transient(None, None, "Prompt is too long"));
        assert!(!transient(None, None, "Invalid API key"));
        assert!(quota_limited("RESOURCE_EXHAUSTED: try later"));
        assert!(quota_limited("error: quota_exceeded"));
        assert!(quota_limited("HTTP 429 Too Many Requests"));
        assert!(!quota_limited("Invalid API key"));
    }

    #[test]
    fn auto_gradle_scope_is_shared_by_worktrees_but_not_other_repositories() {
        let sb = crate::git::testutil::Sandbox::new();
        let core = &sb.state;
        let repo = sb.clone_pair("main");
        let linked = sb.path("linked");
        sb.git(
            &repo,
            &[
                "worktree",
                "add",
                "--detach",
                linked.to_str().unwrap(),
                "HEAD",
            ],
        );
        let other = sb.clone_pair("different");
        let mut env = core.env.write().unwrap();
        env.vars.retain(|(key, _)| key != "GRADLE_USER_HOME");
        env.vars.push(("GRADLE_USER_HOME".into(), String::new()));
        env.login = std::sync::Arc::new(vec![]);
        drop(env);
        let auto = |repo: &std::path::Path| {
            let mut spec = super::Spec::new(
                &crate::adapters::CODEX,
                repo.to_str().unwrap(),
                super::Kind::Chat,
            );
            spec.trusted = true;
            spec.mode = super::Mode::Auto.as_str().into();
            spec
        };
        let open = |spec: &super::Spec| spec.agent_temp(core, &mut vec![], false).unwrap().unwrap();
        let first = open(&auto(&repo));
        let second = open(&auto(&linked));
        let different = open(&auto(&other));
        assert_ne!(first.path(), second.path());
        let cache = first.writable_gradle_home().unwrap().to_path_buf();
        assert_eq!(Some(cache.as_path()), second.writable_gradle_home());
        assert_ne!(Some(cache.as_path()), different.writable_gradle_home());
        assert!(
            cache.starts_with(
                crate::os::canonical(&core.cache_dir)
                    .unwrap()
                    .join("gradle-auto")
            )
        );
        std::fs::write(cache.join("download"), "fixture").unwrap();
        drop(first);
        assert_eq!(
            std::fs::read_to_string(cache.join("download")).unwrap(),
            "fixture"
        );
        let mut room = auto(&sb.path("chat"));
        room.session_chat = true;
        room.extra_dirs = vec![linked.to_str().unwrap().into()];
        assert_eq!(Some(cache.as_path()), open(&room).writable_gradle_home());
        room.trusted = false;
        assert!(room.agent_temp(core, &mut vec![], false).unwrap().is_none());
    }

    #[test]
    fn trusted_chat_toolchain_env_preserves_owner_paths_without_creating_a_cache() {
        let sandbox = crate::git::testutil::Sandbox::new();
        let core = &sandbox.state;
        let home = sandbox.path("home");
        std::fs::create_dir_all(&home).unwrap();
        let mut env = core.env.write().unwrap();
        env.vars.retain(|(key, _)| key != "HOME");
        env.vars.extend([
            ("HOME".into(), home.to_string_lossy().into_owned()),
            ("GRADLE_USER_HOME".into(), String::new()),
            ("ANDROID_HOME".into(), "/sdk".into()),
            ("JAVA_HOME".into(), String::new()),
        ]);
        env.login = std::sync::Arc::new(vec![("JAVA_HOME".into(), "/jdk".into())]);
        drop(env);
        for provider in [&crate::adapters::CODEX, &crate::adapters::CLAUDE] {
            let mut spec = super::Spec::new(provider, "/checkout", super::Kind::Chat);
            let mut vars = vec![];
            assert!(spec.agent_temp(core, &mut vars, false).unwrap().is_none());
            assert!(vars.is_empty());
            spec.trusted = true;
            spec.mode = super::Mode::Auto.as_str().into();
            let _auto = spec.agent_temp(core, &mut vars, false).unwrap().unwrap();
            assert!(!vars.iter().any(|(key, _)| key == "GRADLE_USER_HOME"));
            spec.mode = super::Mode::Full.as_str().into();
            let _full = spec.agent_temp(core, &mut vars, false).unwrap().unwrap();
            let get = |name: &str| {
                vars.iter()
                    .find(|(k, _)| k == name)
                    .map(|(_, v)| v.as_os_str())
            };
            assert_eq!(get("JAVA_HOME"), Some(std::ffi::OsStr::new("/jdk")));
            assert_eq!(get("ANDROID_HOME"), Some(std::ffi::OsStr::new("/sdk")));
            let cache = core.cache_dir.join("gradle");
            assert_eq!(get("GRADLE_USER_HOME"), Some(cache.as_os_str()));
            assert!(!cache.exists());
            spec.kind = super::Kind::Verifier;
            assert!(spec.agent_temp(core, &mut vec![], false).unwrap().is_none());
        }
        std::fs::create_dir(home.join(".gradle")).unwrap();
        let mut vars = vec![];
        crate::proc::toolchains(core, &mut vars, true);
        assert!(!vars.iter().any(|(key, _)| key == "GRADLE_USER_HOME"));
    }

    use std::path::{Path, PathBuf};

    const WORDS: &[&str] = &[
        "control_request",
        "can_use_tool",
        "stream-json",
        "sdkMcpServers",
        "settingSources",
        "_meta",
        "configOptions",
    ];

    fn crates() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
    }

    #[test]
    fn a_probe_uses_a_private_directory() {
        #[cfg(unix)]
        if std::env::var_os("DETACHED_TEST_PROBE_UMASK").is_none() {
            let out = std::process::Command::new("sh")
                .args(["-c", "umask 000; exec \"$@\"", "sh"])
                .arg(std::env::current_exe().unwrap())
                .args([
                    "backend::tests::a_probe_uses_a_private_directory",
                    "--exact",
                    "--nocapture",
                ])
                .env("DETACHED_TEST_PROBE_UMASK", "1")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stdout)
            );
            return;
        }
        let dir = super::probe_dir().unwrap();
        assert!(dir.path().is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                dir.path().metadata().unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
    }

    /// The protocol words in the files under `dir`, tests aside.
    fn leaks(dir: &Path) -> Vec<String> {
        let mut found = vec![];
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let path = e.path();
            if e.file_name() == "tests" || e.file_name() == "tests.rs" {
                continue;
            }
            if path.is_dir() {
                found.extend(leaks(&path));
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            // Whole words only: `symlink_metadata` is no `_meta`.
            let ident = |c: char| c.is_alphanumeric() || c == '_';
            let words = WORDS.iter().filter(|w| {
                text.match_indices(*w).any(|(at, _)| {
                    !text[..at].ends_with(ident) && !text[at + w.len()..].starts_with(ident)
                })
            });
            found.extend(words.map(|w| format!("{}: {w}", path.display())));
        }
        found
    }

    #[test]
    fn no_protocol_word_is_named_above_the_seam() {
        for dir in ["kernel/src", "ui/src", "render/src", "app/src"] {
            assert_eq!(leaks(&crates().join(dir)), Vec::<String>::new());
        }
        let planted = tempfile::tempdir().unwrap();
        let tests = planted.path().join("tests");
        std::fs::create_dir(&tests).unwrap();
        std::fs::write(tests.join("real.rs"), "_meta").unwrap();
        std::fs::write(planted.path().join("tests.rs"), "_meta").unwrap();
        std::fs::write(planted.path().join("view.rs"), "// settingSources").unwrap();
        assert_eq!(leaks(planted.path()).len(), 1);
    }

    #[test]
    fn the_app_does_not_depend_on_the_acp_crate() {
        for manifest in ["ui/Cargo.toml", "render/Cargo.toml", "app/Cargo.toml"] {
            let toml = std::fs::read_to_string(crates().join(manifest)).unwrap();
            assert!(
                !toml.contains("detached-acp") && !toml.contains("../acp"),
                "{manifest}"
            );
        }
    }

    #[test]
    fn modes_efforts_and_tool_labels_unify_across_providers() {
        use super::{Mode, effort_label, tool_label};
        use crate::adapters::{ANTIGRAVITY, CLAUDE, CODEX};

        for (raw, want) in [
            ("auto", Mode::Auto),
            ("agent", Mode::Auto),
            ("edits", Mode::Edits),
            ("acceptEdits", Mode::Edits),
            ("accept-edits", Mode::Edits),
            ("workspace-write", Mode::Edits),
            ("plan", Mode::Plan),
            ("ask", Mode::Ask),
            ("default", Mode::Ask),
            ("read-only", Mode::Ask),
            ("full", Mode::Full),
            ("bypassPermissions", Mode::Full),
            ("agent-full-access", Mode::Full),
        ] {
            assert_eq!(Mode::parse(raw), Some(want), "{raw}");
        }
        assert_eq!(Mode::Auto.label(), "Auto");
        assert_eq!(Mode::Edits.label(), "Edits");
        assert_eq!(Mode::Plan.label(), "Plan");
        assert_eq!(Mode::Ask.label(), "Manual");
        assert_eq!(Mode::Full.label(), "Full access");

        assert_eq!(CLAUDE.wire_mode("edits"), Some("acceptEdits"));
        assert_eq!(CODEX.wire_mode("edits"), Some("workspace-write"));
        assert_eq!(ANTIGRAVITY.wire_mode("edits"), Some("accept-edits"));
        assert_eq!(CLAUDE.wire_mode("ask"), Some("default"));
        assert_eq!(CODEX.wire_mode("ask"), Some("read-only"));
        assert_eq!(ANTIGRAVITY.wire_mode("ask"), Some("default"));
        assert_eq!(ANTIGRAVITY.wire_mode("full"), None);
        assert_eq!(
            ANTIGRAVITY.full_flag(),
            Some("--dangerously-skip-permissions")
        );
        assert_eq!(CLAUDE.wire_mode("full"), Some("bypassPermissions"));
        assert_eq!(CODEX.wire_mode("full"), Some("agent-full-access"));
        assert_eq!(CODEX.canonical_mode("agent"), "auto");
        assert_eq!(ANTIGRAVITY.canonical_mode("accept-edits"), "edits");

        assert_eq!(effort_label("low"), "Low");
        assert_eq!(effort_label("xhigh"), "Extra");
        assert_eq!(effort_label("max"), "Max");

        assert_eq!(tool_label("Bash"), "Run");
        assert_eq!(tool_label("execute"), "Run");
        assert_eq!(tool_label("Edit"), "Edit");
        assert_eq!(tool_label("edit"), "Edit");
        assert_eq!(tool_label("Read"), "Read");
        assert_eq!(tool_label("read"), "Read");
    }

    #[test]
    fn instructions_list_session_repos_when_present() {
        use super::{Kind, Spec};
        use crate::adapters::CLAUDE;

        let mut spec = Spec::new(&CLAUDE, "/work", Kind::Chat);
        assert_eq!(spec.instructions(), None);
        spec.session_repos = vec![
            ("api".into(), "/work/api".into()),
            ("web".into(), "/work/web".into()),
        ];
        let text = spec.instructions().unwrap();
        assert!(text.contains("- api (/work/api)"));
        assert!(text.contains("- web (/work/web)"));
        assert!(text.contains("detached_read"));
    }

    #[test]
    fn tool_output_tail_keeps_last_64k_on_char_boundary() {
        let mut tool = super::Tool::default();
        tool.append_output("HEAD");
        // 3-byte UTF-8 chars straddling the 64 KiB boundary.
        let mid = "€".repeat(super::TOOL_OUTPUT / 3 + 10);
        tool.append_output(&mid);
        tool.append_output("TAIL");
        let text = tool.output_text();
        assert!(text.len() <= super::TOOL_OUTPUT);
        assert!(text.len() >= super::TOOL_OUTPUT - 2);
        assert!(text.ends_with("TAIL"));
        assert!(!text.contains("HEAD"));

        let huge = format!("START{}END", "é".repeat(super::TOOL_OUTPUT));
        let tail = super::output_tail(&huge);
        assert!(tail.len() <= super::TOOL_OUTPUT);
        assert!(tail.ends_with("END"));
        assert!(!tail.contains("START"));
    }
}
