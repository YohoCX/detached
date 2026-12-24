//! What is asked, by what would be done: the words of its card and of its buttons.

use detached_core::backend::{Question, Tool, ToolKind};
use kernel::council::launch;
use kernel::session::Answer;

use super::super::format::{kind, title};
use super::Asked;
use crate::util::folder_name;
use kit::fmt::capitalize;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Tool,
    Questions,
    Council,
    Worktrees,
    Worker,
    Plan,
    /// A plan that stopped and would go on.
    Resume,
    Process,
    Finish,
    Tracker,
    Forge,
    Mission,
}

/// The buttons of an ask, by id and label; with no `yes` it can only be put aside.
pub(super) struct Answers {
    pub(super) yes: Option<(&'static str, &'static str)>,
    pub(super) always: Option<&'static str>,
    pub(super) no: (&'static str, &'static str),
}

/// What an agent says a command does.
fn description(tool: &Tool) -> Option<&str> {
    let said = tool.input.as_ref()?["description"].as_str()?;
    let said = said.lines().next()?.trim().trim_end_matches(['.', '?']);
    (!said.is_empty()).then_some(said)
}

impl Kind {
    pub(super) fn of(tool: &Tool, questions: &[Question]) -> Self {
        if !questions.is_empty() {
            return Kind::Questions;
        }
        let resumes = || {
            let input = tool.input.as_ref();
            input.is_some_and(|i| i["resume_reason"].is_string())
        };
        match tool.kind.as_deref() {
            Some(launch::KIND) => Kind::Council,
            Some(kernel::workset::assembly::KIND) => Kind::Worktrees,
            Some(kernel::session::work::KIND) => Kind::Worker,
            Some(kernel::session::plan_loop::KIND) if resumes() => Kind::Resume,
            Some(kernel::session::plan_loop::KIND) => Kind::Plan,
            Some(kernel::proc::DEFINE) => Kind::Process,
            Some(kernel::finish::KIND) => Kind::Finish,
            Some(kernel::jira::ACT_KIND) => Kind::Tracker,
            Some(kernel::forge::ACT_KIND) => Kind::Forge,
            Some("mission") => Kind::Mission,
            _ => Kind::Tool,
        }
    }

    /// Whether its terms are words, whose question says the title too, and not code.
    pub(super) fn is_prose(self) -> bool {
        use Kind::*;
        matches!(self, Worker | Plan | Resume | Finish | Tracker)
    }

    /// The question on the card.
    pub(super) fn title(self, tool: &Tool, questions: &[Question]) -> String {
        match self {
            Kind::Questions => match questions {
                [one] => one.question.clone(),
                many => format!("{} questions", many.len()),
            },
            Kind::Council => "Start a Council?".into(),
            Kind::Worktrees => "Add these worktrees?".into(),
            Kind::Worker => "Start a worker?".into(),
            Kind::Plan => "Start this plan?".into(),
            Kind::Resume => "Go on with the plan?".into(),
            Kind::Process => "Add this process?".into(),
            Kind::Finish => "Finish this mission?".into(),
            Kind::Tracker => format!("Update {}?", tracker(tool)),
            Kind::Forge => match title(tool) {
                t if t.is_empty() => "Do this in the merge request?".into(),
                t => format!("{}?", capitalize(&t)),
            },
            Kind::Mission => "Start on this mission?".into(),
            Kind::Tool => tool_question(tool),
        }
    }

    /// The same as a name, for lists and screen readers.
    pub(super) fn name(self, tool: &Tool, questions: &[Question]) -> String {
        match self {
            Kind::Questions if questions.len() > 1 => "Questions".into(),
            Kind::Questions => "Question".into(),
            Kind::Council => "Start Council".into(),
            Kind::Worktrees => "Add worktrees".into(),
            Kind::Worker => "Start worker".into(),
            Kind::Plan => "Start plan loop".into(),
            Kind::Resume => "Continue plan loop".into(),
            Kind::Process => "Define process".into(),
            Kind::Finish => "Finish mission".into(),
            Kind::Tracker => format!("Update {}", tracker(tool)),
            Kind::Forge => match title(tool) {
                t if t.is_empty() => "Run forge action".into(),
                t => capitalize(&t),
            },
            Kind::Mission => "Approve the mission".into(),
            Kind::Tool => format!("Allow {}", kind(tool)),
        }
    }

    pub(super) fn answers(self, tool: &Tool) -> Answers {
        let of = |yes, always, no| Answers {
            yes: Some(yes),
            always,
            no: (no, "Not now"),
        };
        match self {
            Kind::Council => {
                let blocked = tool.input.as_ref().and_then(|i| i["blocked"].as_bool());
                let start = ("chat.council.start", "Start");
                Answers {
                    yes: (blocked != Some(true)).then_some(start),
                    always: Some("chat.council.always"),
                    no: ("chat.council.decline", "Not now"),
                }
            }
            Kind::Worktrees => of(
                ("chat.assemble", "Add worktrees"),
                None,
                "chat.assemble.decline",
            ),
            Kind::Worker => of(("chat.work.start", "Start"), None, "chat.work.decline"),
            Kind::Plan => of(("chat.loop.start", "Start"), None, "chat.loop.decline"),
            Kind::Resume => of(("chat.loop.resume", "Go on"), None, "chat.loop.decline"),
            Kind::Tracker => of(("chat.jira.approve", "Update"), None, "chat.jira.decline"),
            Kind::Mission => of(("chat.allow", "Start"), Some("chat.always"), "chat.deny"),
            _ => of(
                ("chat.allow", "Allow once"),
                Some("chat.always"),
                "chat.deny",
            ),
        }
    }

    /// The answer once it is given, and what it was about.
    pub(super) fn answered(self, asked: Asked<'_>, title: &str) -> (&'static str, String) {
        let asks = self == Kind::Questions;
        let words = match asked.answer {
            Answer::Once if asks => "You answered",
            Answer::Once => "You allowed",
            Answer::Always => "You always allow",
            Answer::Auto => "Allowed by itself",
            Answer::Rejected if asks => "You skipped",
            Answer::Rejected => "You said no to",
            Answer::Gone | Answer::Waiting => "Not answered",
        };
        let first = title.lines().next().unwrap_or_default().trim_end();
        let of = |what: &str| match first {
            "" => what.to_owned(),
            first => format!("{what}: {first}"),
        };
        let what = match self {
            Kind::Tool if first.is_empty() => kind(asked.tool),
            Kind::Tool | Kind::Forge => first.to_owned(),
            Kind::Questions => match asked.questions {
                [one] => one.question.clone(),
                many => format!("{} questions", many.len()),
            },
            Kind::Council => of("a Council"),
            Kind::Worktrees => "worktrees for the mission".into(),
            Kind::Worker => "a worker".into(),
            Kind::Plan => "the plan".into(),
            Kind::Resume => "going on with the plan".into(),
            Kind::Process => of("a process"),
            Kind::Finish => "finishing the mission".into(),
            Kind::Tracker => format!("a change in {}", tracker(asked.tool)),
            Kind::Mission => "the mission".into(),
        };
        (words, what)
    }

    /// How it was answered, in words.
    pub(super) fn state(self, asked: Asked<'_>) -> String {
        let starts = self == Kind::Council;
        let refuses = matches!(self, Kind::Council | Kind::Worktrees | Kind::Tracker);
        let state = match asked.answer {
            Answer::Waiting => "waiting",
            Answer::Once if self == Kind::Questions => "answered",
            Answer::Once if starts => "started",
            Answer::Always if starts => {
                "started; agents start a Council without asking from now on"
            }
            Answer::Rejected if refuses => "declined",
            Answer::Once => "allowed",
            Answer::Always => "always allowed",
            Answer::Rejected => "denied",
            Answer::Gone => "no answer",
            Answer::Auto => "allowed automatically",
        };
        if self != Kind::Process {
            return state.into();
        }
        let receipt = asked.tool.output.as_ref();
        let source = match asked.answer {
            Answer::Once | Answer::Always => "Allowed by the owner".into(),
            Answer::Rejected => "Declined by the owner".into(),
            Answer::Auto => receipt
                .and_then(|r| r["mode"].as_str())
                .map_or_else(|| state.into(), |mode| format!("Allowed by {mode} mode")),
            _ => state.to_owned(),
        };
        let at = receipt.and_then(|r| r["at"].as_i64());
        let result = receipt.and_then(|r| r["result"].as_str());
        [
            Some(source),
            at.map(crate::util::when),
            result.map(Into::into),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
    }
}

fn tracker(tool: &Tool) -> &str {
    let input = tool.input.as_ref();
    input.and_then(|i| i["tracker"].as_str()).unwrap_or("Jira")
}

fn tool_question(tool: &Tool) -> String {
    let file = tool
        .file_path()
        .map(|(path, _)| folder_name(path).to_owned());
    let on = |verb: &str| match &file {
        Some(name) => format!("{} {name}?", capitalize(verb)),
        None => format!("{} a file?", capitalize(verb)),
    };
    match tool.tool_kind() {
        Some(ToolKind::Execute) => match description(tool) {
            Some(said) => format!("{}?", capitalize(said)),
            None => "Run this command?".into(),
        },
        Some(ToolKind::Read) => on("read"),
        Some(kind) if kind.edits() => on("edit"),
        Some(ToolKind::Write) => on("write"),
        Some(ToolKind::Delete) => on("delete"),
        Some(ToolKind::Move) => on("move"),
        Some(ToolKind::Fetch) => "Open this page?".into(),
        Some(ToolKind::Search) => "Search for this?".into(),
        _ => format!("Use {}?", kind(tool)),
    }
}
