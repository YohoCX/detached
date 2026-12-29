use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::Value;

use super::command::Scene;
use super::data::Begun;
use super::shell;
use super::{Danger, Kind, Record, Rules, process};
use crate::error::Result;
use crate::os::ProcessTree;
use crate::state::AppState;

/// Tells which acts of one chat's agent are the owner's to allow.
pub struct Guard {
    core: Arc<AppState>,
    pub made: Record,
    mark: String,
    agent: AtomicU32,
    /// By tool call: what it is about to make.
    begun: Mutex<HashMap<String, Begun>>,
    /// The tool calls that the owner allowed.
    passed: Mutex<HashSet<String>>,
}

/// A tool call as the guard reads it.
pub struct Act {
    pub script: Option<String>,
    pub dir: PathBuf,
    /// The files it reads, or writes when `writes`.
    pub files: Vec<PathBuf>,
    pub writes: bool,
}

impl Act {
    /// From a tool's input, whichever agent's; `dir` where the input names no folder.
    pub fn read(input: &Value, dir: &Path) -> Act {
        let field = |names: &[&str]| names.iter().find_map(|n| input[*n].as_str());
        let dir = field(&["cwd", "workdir"]).map_or(dir.into(), |cwd| dir.join(cwd));
        let words = |v: &Value| {
            let words = v.as_array()?.iter().filter_map(Value::as_str);
            Some(words.map(quoted).collect::<Vec<_>>().join(" "))
        };
        let changes = input["changes"].as_array().into_iter().flatten();
        let changed = changes.filter_map(|c| c["path"].as_str());
        let file = field(&["file_path", "notebook_path", "path"]);
        let files = changed.chain(file).map(|f| shell::path(&dir, f)).collect();
        let command = &input["command"];
        let edits = ["content", "new_string", "edits", "new_source", "changes"];
        Act {
            script: command
                .as_str()
                .map(String::from)
                .or_else(|| words(command)),
            files,
            writes: edits.iter().any(|k| !input[*k].is_null()),
            dir,
        }
    }
}

/// What the dangers say, in one line.
fn joined(dangers: &[Danger], text: fn(&Danger) -> &str) -> String {
    let mut texts: Vec<&str> = vec![];
    for text in dangers.iter().map(text) {
        if !texts.contains(&text) {
            texts.push(text);
        }
    }
    match texts.get(3..).map_or(0, <[_]>::len) {
        0 => texts.join("; "),
        more => format!("{}; and {more} more", texts[..3].join("; ")),
    }
}

fn quoted(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

impl Guard {
    /// `mark` names the mission on the programs that its chats start.
    pub fn new(core: Arc<AppState>, made: Record, mark: String) -> Guard {
        Guard {
            core,
            made,
            mark,
            agent: AtomicU32::new(0),
            begun: Mutex::default(),
            passed: Mutex::default(),
        }
    }

    /// The variable that marks what the chat starts as its own.
    pub fn mark(&self) -> (String, String) {
        (process::MARK.into(), self.mark.clone())
    }

    pub fn runs_as(&self, agent: ProcessTree) {
        self.agent.store(agent.pid, Ordering::Relaxed);
    }

    /// The mission started the program `pid`.
    pub fn started(&self, pid: u32) -> Result<()> {
        self.made.add(Kind::Process, process::key(pid))
    }

    /// Whether the mission started the program `pid`; reads the process table.
    pub fn owns(&self, pid: u32) -> bool {
        self.scene().owns(pid)
    }

    fn begun(&self) -> MutexGuard<'_, HashMap<String, Begun>> {
        self.begun.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn scene(&self) -> Scene<'_> {
        Scene {
            core: &self.core,
            made: &self.made,
            mark: &self.mark,
            secrets: Default::default(),
            agent: Some(self.agent.load(Ordering::Relaxed)).filter(|pid| *pid != 0),
        }
    }

    /// The owner allowed the call `id`: it does not ask again.
    pub fn pass(&self, id: &str) {
        self.passed().insert(id.into());
    }

    fn passed(&self) -> MutexGuard<'_, HashSet<String>> {
        self.passed.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Why the act may not be done at all; the owner is not asked.
    pub fn refuses(&self, act: &Act) -> Option<String> {
        let scene = self.scene();
        let mut files = act.files.iter().filter(|_| act.writes);
        let script = act.script.as_ref();
        (script.and_then(|script| scene.refuses(script, &act.dir)))
            .or_else(|| files.find_map(|file| scene.only_read(file)))
    }

    /// The dangers of the call `id` that the owner has not allowed, as one; blocks on git and the
    /// network.
    pub fn check(&self, id: &str, act: &Act) -> Option<Danger> {
        if self.passed().contains(id) {
            return None;
        }
        let scene = self.scene();
        let mut dangers = match &act.script {
            Some(script) => scene.dangers(script, &act.dir),
            None => vec![],
        };
        for danger in &mut dangers {
            danger.what = act.script.clone().unwrap_or_default();
        }
        dangers.extend(act.files.iter().filter_map(|file| {
            let danger = match act.writes {
                true => scene.written(file),
                false => scene.shown(file),
            };
            Some(danger?.what(file.to_string_lossy()))
        }));
        let rules = Rules::read(&self.core.get_settings());
        dangers.retain(|d| rules.asks(d));
        let title = joined(&dangers, |d| &d.title);
        // One part that is never allowed for good speaks for the whole call.
        if let Some(strict) = dangers.iter().position(|d| d.always.is_none()) {
            dangers[strict].why = joined(&dangers, |d| &d.why);
            dangers.swap(0, strict);
        }
        Some(dangers.into_iter().next()?.title(title))
    }

    pub fn knows(&self, id: &str) -> bool {
        self.begun().contains_key(id)
    }

    /// Notes what the call `id` is about to make.
    pub fn begin(&self, id: &str, act: &Act) {
        if let Some(script) = &act.script {
            let begun = self.scene().begin(script, &act.dir);
            self.begun().insert(id.into(), begun);
        }
    }

    /// The call `id` was denied and never ran.
    pub fn denied(&self, id: &str) {
        self.passed().remove(id);
        self.begun().remove(id);
    }

    /// The call `id` ended: what it made is the mission's own.
    pub fn ended(&self, id: &str, succeeded: bool) {
        self.passed().remove(id);
        let Some(begun) = self.begun().remove(id) else {
            return;
        };
        for (kind, name) in self.scene().made(begun, succeeded) {
            if let Err(e) = self.made.add(kind, name) {
                crate::logger::again("mission", format!("what the mission made: {e}"));
            }
        }
    }
}
