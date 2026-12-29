//! What a call of Detached's own tools does, in the words of the person who reads the chat.

use serde_json::{Map, Value};

use crate::backend::Tool;
use crate::host::{ACT, READ};
use crate::redact::REDACTED;

/// Where some agents put the call itself.
const WRAPS: [&str; 2] = ["Arguments", "arguments"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Own {
    /// `Finish`.
    pub verb: &'static str,
    /// `Finishing`.
    pub doing: &'static str,
    /// `the mission`.
    pub what: &'static str,
}

fn own(verb: &'static str, doing: &'static str, what: &'static str) -> Own {
    Own { verb, doing, what }
}

fn act(action: &str, args: &Value) -> Own {
    match action {
        "answer" => own("Answer", "Answering", "a worker"),
        "ask_lead" => own("Ask", "Asking", "the lead"),
        "assemble" => own("Set up", "Setting up", "the worktrees"),
        "council" => own("Start", "Starting", "a Council"),
        "define" => own("Set up", "Setting up", "a process"),
        "env" => own("Set", "Setting", "an environment"),
        "finish" | "finish_session" => own("Finish", "Finishing", "the mission"),
        "forge" => match args["op"].as_str().unwrap_or_default() {
            "open_mr" => own("Open", "Opening", "a merge request"),
            "set_draft" => own("Update", "Updating", "the merge request"),
            "close_mr" => own("Close", "Closing", "the merge request"),
            "reopen_mr" => own("Reopen", "Reopening", "the merge request"),
            "approve" => own("Approve", "Approving", "the merge request"),
            "merge" => own("Merge", "Merging", "the merge request"),
            "retry_job" => own("Run again", "Running again", "a job"),
            "run_pipeline" => own("Run", "Running", "a pipeline"),
            "cancel_pipeline" => own("Stop", "Stopping", "a pipeline"),
            _ => own("Write", "Writing", "in the merge request"),
        },
        "gate" => own("Run", "Running", "the check"),
        "jira" | "tracker" => own("Update", "Updating", "an issue"),
        "name" => own("Name", "Naming", "the mission"),
        "proc" => match args["op"].as_str().unwrap_or_default() {
            "stop" => own("Stop", "Stopping", "a process"),
            "restart" => own("Restart", "Restarting", "a process"),
            _ => own("Start", "Starting", "a process"),
        },
        "send" => own("Write", "Writing", "to another agent"),
        "title" => own("Name", "Naming", "the chat"),
        "track" => own("Update", "Updating", "the tasks"),
        "watch" => match args.get("stop").and_then(Value::as_str) {
            Some(_) => own("Stop", "Stopping", "a watch"),
            None => own("Watch", "Watching", "for a result"),
        },
        "work" => own("Start", "Starting", "a worker"),
        "done" | "report_step" => own("Report", "Reporting", "the result"),
        action if action.starts_with("report_") => own("Report", "Reporting", "a finding"),
        _ => own("Use", "Using", "Detached"),
    }
}

fn blank(args: &mut Map<String, Value>) {
    let open = ["name", "level", "repo", "unset", "delete"];
    for (name, value) in args {
        match value {
            _ if open.contains(&name.as_str()) => {}
            Value::Object(set) => set.values_mut().for_each(|v| *v = REDACTED.into()),
            value => *value = REDACTED.into(),
        }
    }
}

/// Blanks what an `env` call sets; some agents keep the call, or its arguments, as text.
fn hide(call: &mut Value) -> bool {
    if let Value::String(text) = call {
        let Ok(mut inner @ Value::Object(_)) = serde_json::from_str(text) else {
            return false;
        };
        let found = hide(&mut inner);
        if found {
            *text = inner.to_string();
        }
        return found;
    }
    if let Some(key) = WRAPS.into_iter().find(|key| !call[*key].is_null()) {
        return hide(&mut call[key]);
    }
    if call["action"] != "env" {
        return false;
    }
    match &mut call["args"] {
        Value::Object(args) => blank(args),
        args => *args = REDACTED.into(),
    }
    true
}

impl Tool {
    /// Itself with what an `env` call sets blanked: nothing may keep or show it.
    pub fn hidden(mut self) -> Self {
        if let Some(call) = &mut self.input {
            hide(call);
        }
        self
    }

    /// None for a tool that is not Detached's own. Each agent wraps the call in its own way.
    pub fn own(&self) -> Option<Own> {
        let input = self.input.as_ref().unwrap_or(&Value::Null);
        if input["command"].is_string() {
            return None;
        }
        let names = [self.kind.as_deref(), self.title.as_deref()];
        let names = names
            .into_iter()
            .chain([input["ToolName"].as_str(), input["tool"].as_str()]);
        let called = |tool| names.clone().flatten().any(|name| name.ends_with(tool));
        if called(READ) {
            return Some(own("Read", "Reading", "from Detached"));
        }
        let wrapped = WRAPS.map(|key| &input[key]);
        let call = wrapped.into_iter().find(|v| v.is_object()).unwrap_or(input);
        let action = call["action"].as_str().unwrap_or_default();
        called(ACT).then(|| act(action, &call["args"]))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_value_an_agent_sets_is_nowhere_in_its_call() {
        let args = json!({"name": "dev", "set": {"TOKEN": "a-secret"}, "unset": ["HOST"]});
        let call = json!({"action": "env", "args": args});
        let text = json!({"action": "env", "args": args.to_string()});
        let wrong = json!({"action": "env", "args": {"name": "dev", "TOKEN": "a-secret"}});
        let wrapped = json!({"ToolName": ACT, "Arguments": call});
        let written = json!(call.to_string());
        let both = json!({"ToolName": ACT, "Arguments": call.to_string()});
        for input in [call, text, wrong, wrapped, written, both] {
            let tool = Tool {
                input: Some(input),
                ..Tool::default()
            };
            let shown = tool.hidden().input.unwrap().to_string();
            assert!(
                !shown.contains("a-secret") && shown.contains(REDACTED),
                "{shown}"
            );
        }
        let act: crate::host::Act =
            serde_json::from_value(json!({"action": "env", "args": args})).unwrap();
        let written = format!("{act:?} {}", json!(act));
        assert!(
            !written.contains("a-secret") && written.contains("TOKEN"),
            "{written}"
        );
    }

    #[test]
    fn a_call_of_ours_reads_the_same_whichever_agent_makes_it() {
        let call = json!({"action": "finish_session", "args": {}});
        let lazy = json!({"ServerName": "detached-host-1", "ToolName": ACT, "Arguments": call});
        let made = [
            ("mcp__detached-host__detached_act", "", call.clone()),
            ("other", "detached_act", call.clone()),
            ("other", "Run mcp_detached-host-1_detached_act", call),
            ("execute", "MCP Tool detached_act", lazy),
        ];
        for (kind, title, input) in made {
            let tool = Tool {
                kind: Some(kind.into()),
                title: Some(title.into()),
                input: Some(input),
                ..Tool::default()
            };
            let said = tool.own().map(|o| (o.doing, o.what));
            assert_eq!(said, Some(("Finishing", "the mission")), "{kind} {title}");
        }
        let shell = Tool {
            kind: Some("Bash".into()),
            title: Some("echo detached_act".into()),
            input: Some(json!({"command": "echo detached_act"})),
            ..Tool::default()
        };
        assert_eq!(shell.own(), None);
    }
}
